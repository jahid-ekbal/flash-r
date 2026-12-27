use crate::net::http::{HttpClient, sha256_file_hex};
use flash_r_common::ipc::stop_engine;
use flash_r_common::paths::AppPaths;
use flash_r_common::{APP_VERSION, CLI_EXE_NAME, ENGINE_EXE_NAME, VIDEO_EXE_NAME, to_wide};
use serde::{Deserialize, Serialize};
use std::path::Path;
use windows::Win32::Storage::FileSystem::{MOVEFILE_DELAY_UNTIL_REBOOT, MoveFileExW};
use windows::core::PCWSTR;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VersionManifest {
    pub version: String,
    #[serde(default)]
    pub notes_url: String,
    #[serde(default)]
    pub portable_zip_url: String,
    #[serde(default)]
    pub portable_zip_sha256: String,
    #[serde(default)]
    pub installer_url: String,
    #[serde(default)]
    pub installer_sha256: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateInfo {
    pub current_version: String,
    pub latest_version: String,
    pub update_available: bool,
    pub download_url: String,
    pub expected_sha256: String,
    pub notes_url: String,
    pub changelog: String,
}

pub fn cleanup_old_binaries(paths: &AppPaths) {
    for name in [CLI_EXE_NAME, ENGINE_EXE_NAME, VIDEO_EXE_NAME] {
        let old = paths.exe_dir.join(format!("{name}.old"));
        if old.exists() {
            let _ = std::fs::remove_file(old);
        }
    }
}

pub fn check_for_update(repo: &str) -> Result<UpdateInfo, String> {
    let client = HttpClient::new()?;
    let manifest_url = format!("https://raw.githubusercontent.com/{repo}/main/version.json");
    let raw = client.get_string(&manifest_url, &[("Accept", "application/json")], 128 * 1024)?;
    let manifest: VersionManifest = serde_json::from_str(&raw).map_err(|e| e.to_string())?;

    let latest = manifest.version.trim().trim_start_matches('v').to_string();
    let available = compare_semver(&latest, APP_VERSION) == std::cmp::Ordering::Greater;

    // Fetch clean changelog notes via GitHub Releases API JSON (no fragile HTML scraping).
    let mut changelog = String::new();
    let api_url = format!("https://api.github.com/repos/{repo}/releases/latest");
    if let Ok(api_raw) = client.get_string(&api_url, &[("Accept", "application/vnd.github+json")], 512 * 1024)
        && let Ok(val) = serde_json::from_str::<serde_json::Value>(&api_raw)
        && let Some(body) = val.get("body").and_then(|v| v.as_str())
    {
        changelog = body.to_string();
    }

    let dl = if !manifest.portable_zip_url.is_empty() {
        manifest.portable_zip_url
    } else {
        format!("https://github.com/{repo}/releases/download/v{latest}/flash-r-portable.zip")
    };
    let notes_url = if !manifest.notes_url.is_empty() {
        manifest.notes_url
    } else {
        format!("https://github.com/{repo}/releases/tag/v{latest}")
    };

    Ok(UpdateInfo {
        current_version: APP_VERSION.to_string(),
        latest_version: latest,
        update_available: available,
        download_url: dl,
        expected_sha256: manifest.portable_zip_sha256.trim().to_ascii_lowercase(),
        notes_url,
        changelog,
    })
}

/// Download release zip, verify SHA-256 (required when provided), and atomically swap
/// both `flash-r.exe` and `flash-r-engine.exe` with rollback on error.
pub fn apply_update<F>(paths: &AppPaths, info: &UpdateInfo, mut on_progress: F) -> Result<(), String>
where
    F: FnMut(u64, u64),
{
    if info.expected_sha256.is_empty() {
        return Err(
            "Update aborted: release manifest is missing portable_zip_sha256 integrity hash."
                .to_string(),
        );
    }
    let stage_dir = paths.cache_dir.join("update-stage");
    let _ = std::fs::remove_dir_all(&stage_dir);
    std::fs::create_dir_all(&stage_dir).map_err(|e| e.to_string())?;
    let zip_path = stage_dir.join("flash-r-update.zip");

    let client = HttpClient::new()?;
    client.download_file(&info.download_url, &zip_path, |got, total| on_progress(got, total))?;

    let actual = sha256_file_hex(&zip_path)?;
    if !actual.eq_ignore_ascii_case(&info.expected_sha256) {
        let _ = std::fs::remove_dir_all(&stage_dir);
        return Err(format!(
            "SHA-256 mismatch! Expected {}, got {}. Update rejected.",
            info.expected_sha256, actual
        ));
    }

    let extract_dir = stage_dir.join("files");
    std::fs::create_dir_all(&extract_dir).map_err(|e| e.to_string())?;
    extract_zip(&zip_path, &extract_dir)?;

    let new_cli = extract_dir.join(CLI_EXE_NAME);
    let new_eng = extract_dir.join(ENGINE_EXE_NAME);
    let new_vid = extract_dir.join(VIDEO_EXE_NAME);
    if !new_cli.exists() || !new_eng.exists() || !new_vid.exists() {
        let _ = std::fs::remove_dir_all(&stage_dir);
        return Err("Update archive is missing flash-r.exe, flash-r-engine.exe, or flash-r-video.exe.".to_string());
    }

    let _ = stop_engine();
    swap_with_rollback(&paths.exe_dir, &new_cli, &new_eng, &new_vid)?;
    let _ = std::fs::remove_dir_all(&stage_dir);
    Ok(())
}

fn swap_with_rollback(exe_dir: &Path, new_cli: &Path, new_eng: &Path, new_vid: &Path) -> Result<(), String> {
    let cli_dst = exe_dir.join(CLI_EXE_NAME);
    let eng_dst = exe_dir.join(ENGINE_EXE_NAME);
    let vid_dst = exe_dir.join(VIDEO_EXE_NAME);
    let cli_old = exe_dir.join(format!("{CLI_EXE_NAME}.old"));
    let eng_old = exe_dir.join(format!("{ENGINE_EXE_NAME}.old"));
    let vid_old = exe_dir.join(format!("{VIDEO_EXE_NAME}.old"));

    let _ = std::fs::remove_file(&cli_old);
    let _ = std::fs::remove_file(&eng_old);
    let _ = std::fs::remove_file(&vid_old);

    if cli_dst.exists() {
        std::fs::rename(&cli_dst, &cli_old).map_err(|e| format!("Backup cli failed: {e}"))?;
    }
    if eng_dst.exists()
        && let Err(e) = std::fs::rename(&eng_dst, &eng_old)
    {
        let _ = std::fs::rename(&cli_old, &cli_dst);
        return Err(format!("Backup engine failed: {e}"));
    }
    if vid_dst.exists()
        && let Err(e) = std::fs::rename(&vid_dst, &vid_old)
    {
        let _ = std::fs::rename(&cli_old, &cli_dst);
        let _ = std::fs::rename(&eng_old, &eng_dst);
        return Err(format!("Backup video helper failed: {e}"));
    }

    if let Err(e) = std::fs::copy(new_cli, &cli_dst)
        .and_then(|_| std::fs::copy(new_eng, &eng_dst))
        .and_then(|_| std::fs::copy(new_vid, &vid_dst))
    {
        let _ = std::fs::remove_file(&cli_dst);
        let _ = std::fs::remove_file(&eng_dst);
        let _ = std::fs::remove_file(&vid_dst);
        let _ = std::fs::rename(&cli_old, &cli_dst);
        let _ = std::fs::rename(&eng_old, &eng_dst);
        let _ = std::fs::rename(&vid_old, &vid_dst);
        return Err(format!("Swap failed (rolled back): {e}"));
    }

    for old in [&cli_old, &eng_old, &vid_old] {
        if old.exists() {
            let w = to_wide(&old.to_string_lossy());
            unsafe {
                let _ = MoveFileExW(PCWSTR(w.as_ptr()), PCWSTR::null(), MOVEFILE_DELAY_UNTIL_REBOOT);
            }
        }
    }
    Ok(())
}

fn extract_zip(zip_path: &Path, dest: &Path) -> Result<(), String> {
    let f = std::fs::File::open(zip_path).map_err(|e| e.to_string())?;
    let mut archive = zip::ZipArchive::new(f).map_err(|e| e.to_string())?;
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i).map_err(|e| e.to_string())?;
        let Some(name) = entry.enclosed_name() else {
            continue;
        };
        let out_path = dest.join(name);
        if entry.is_dir() {
            std::fs::create_dir_all(&out_path).map_err(|e| e.to_string())?;
        } else {
            if let Some(p) = out_path.parent() {
                std::fs::create_dir_all(p).map_err(|e| e.to_string())?;
            }
            let mut out = std::fs::File::create(&out_path).map_err(|e| e.to_string())?;
            std::io::copy(&mut entry, &mut out).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

pub fn compare_semver(a: &str, b: &str) -> std::cmp::Ordering {
    let parse = |s: &str| -> (u32, u32, u32) {
        let mut it = s.trim().trim_start_matches('v').split('.').map(|p| {
            p.chars()
                .take_while(|c| c.is_ascii_digit())
                .collect::<String>()
                .parse::<u32>()
                .unwrap_or(0)
        });
        (it.next().unwrap_or(0), it.next().unwrap_or(0), it.next().unwrap_or(0))
    };
    parse(a).cmp(&parse(b))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semver_ordering_works() {
        assert_eq!(compare_semver("0.2.0", "0.1.9"), std::cmp::Ordering::Greater);
        assert_eq!(compare_semver("v1.0.0", "1.0.0"), std::cmp::Ordering::Equal);
        assert_eq!(compare_semver("0.1.0", "0.2.0"), std::cmp::Ordering::Less);
    }
}
