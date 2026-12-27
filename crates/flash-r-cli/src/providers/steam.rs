use crate::net::http::{HttpClient, html_decode, url_encode};
use flash_r_common::library::{WallpaperEntry, find_first_media, prettify_title};
use flash_r_common::media_types::{MediaKind, classify_media_file};
use flash_r_common::paths::AppPaths;
use flash_r_common::{from_wide_null, to_wide};
use std::path::{Path, PathBuf};
use std::time::Duration;
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_READ, REG_SZ, RegCloseKey, RegOpenKeyExW, RegQueryValueExW,
};
use windows::core::PCWSTR;

/// Combine local installed Steam Workshop (appid 431960) directly playable video/image items
/// with public Workshop HTML preview MP4 listings. Never extracts `.pkg` or bypasses DRM.
pub fn fetch_listing(
    paths: &AppPaths,
    query: &str,
    limit: usize,
) -> Result<Vec<WallpaperEntry>, String> {
    let mut out = scan_local_steam_workshop(query);
    if out.len() >= limit {
        out.truncate(limit);
        return Ok(out);
    }

    let client = HttpClient::new()?;
    let url = if query.trim().is_empty() {
        "https://steamcommunity.com/workshop/browse/?appid=431960&browsesort=trend&section=readytouseitems&actualsort=trend".to_string()
    } else {
        format!(
            "https://steamcommunity.com/workshop/browse/?appid=431960&searchtext={}&browsesort=textsearch&section=readytouseitems",
            url_encode(query.trim())
        )
    };
    if let Ok(html) = client.get_string_cached(&url, &[], &paths.cache_dir, Duration::from_secs(10 * 60), 2 * 1024 * 1024) {
        let remote = parse_workshop_html(&html, limit.saturating_sub(out.len()));
        out.extend(remote);
    }
    Ok(out)
}

/// Detect Steam libraries and return directly playable video/image/animated items from `content\431960`.
pub fn scan_local_steam_workshop(query: &str) -> Vec<WallpaperEntry> {
    let q = query.trim().to_ascii_lowercase();
    let mut out = Vec::new();
    for root in detect_steam_libraries() {
        let workshop = root.join("steamapps").join("workshop").join("content").join("431960");
        let Ok(rd) = std::fs::read_dir(&workshop) else {
            continue;
        };
        for ent in rd.flatten() {
            let dir = ent.path();
            if !dir.is_dir() {
                continue;
            }
            let item_id = dir.file_name().and_then(|s| s.to_str()).unwrap_or("").to_string();
            let proj = dir.join("project.json");
            let (title, file_rel, tags) = if proj.exists() {
                if let Ok(raw) = std::fs::read_to_string(&proj)
                    && let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw)
                {
                    let t = val.get("title").and_then(|v| v.as_str()).unwrap_or(&item_id).to_string();
                    let f = val.get("file").and_then(|v| v.as_str()).unwrap_or("").to_string();
                    let tg = val
                        .get("tags")
                        .and_then(|v| v.as_array())
                        .map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect())
                        .unwrap_or_default();
                    (t, f, tg)
                } else {
                    (prettify_title(&item_id), String::new(), Vec::new())
                }
            } else {
                (prettify_title(&item_id), String::new(), Vec::new())
            };

            let media = if !file_rel.is_empty() {
                let c = dir.join(&file_rel);
                if c.is_file() && classify_media_file(&c).is_some() {
                    Some(c)
                } else {
                    None
                }
            } else {
                find_first_media(&dir)
            };

            let Some(media_path) = media else {
                continue;
            };
            if !q.is_empty() && !title.to_ascii_lowercase().contains(&q) {
                continue;
            }
            let kind = classify_media_file(&media_path).unwrap_or(MediaKind::Video);
            let size_mb = std::fs::metadata(&media_path)
                .map(|m| m.len() as f64 / (1024.0 * 1024.0))
                .unwrap_or(0.0);
            out.push(WallpaperEntry {
                id: format!("sw-local-{item_id}"),
                title,
                author: "Steam Local".to_string(),
                kind,
                source: "steam".to_string(),
                local: true,
                local_path: media_path.to_string_lossy().to_string(),
                preview_url: String::new(),
                preview_video_url: String::new(),
                download_url: String::new(),
                resolution: String::new(),
                size_mb,
                tags,
            });
        }
    }
    out
}

pub fn parse_workshop_html(html: &str, limit: usize) -> Vec<WallpaperEntry> {
    let mut out = Vec::new();
    let needle = "sharedfiles/filedetails/?id=";
    let mut pos = 0usize;
    let mut seen = std::collections::HashSet::new();

    while out.len() < limit {
        let Some(rel) = html[pos..].find(needle) else {
            break;
        };
        let id_start = pos + rel + needle.len();
        let id: String = html[id_start..].chars().take_while(|c| c.is_ascii_digit()).collect();
        pos = id_start + id.len();
        if id.is_empty() || !seen.insert(id.clone()) {
            continue;
        }
        let ctx = &html[pos.saturating_sub(200)..html.len().min(pos + 600)];
        let preview = extract_attr(ctx, "src=\"")
            .map(|u| html_decode(&u))
            .unwrap_or_default();
        let title = extract_attr(ctx, "alt=\"")
            .map(|t| html_decode(&t))
            .filter(|t| !t.trim().is_empty())
            .unwrap_or_else(|| format!("Workshop #{id}"));

        out.push(WallpaperEntry {
            id: format!("sw-{id}"),
            title,
            author: "Steam Workshop".to_string(),
            kind: MediaKind::Video,
            source: "steam".to_string(),
            local: false,
            local_path: String::new(),
            preview_url: preview,
            preview_video_url: String::new(),
            download_url: format!("https://steamcommunity.com/sharedfiles/filedetails/?id={id}"),
            resolution: String::new(),
            size_mb: 0.0,
            tags: vec!["steam".to_string()],
        });
    }
    out
}

pub fn resolve(paths: &AppPaths, entry: &mut WallpaperEntry) -> Result<(), String> {
    if entry.local || !entry.download_url.contains("steamcommunity.com") {
        return Ok(());
    }
    let client = HttpClient::new()?;
    let html = client.get_string_cached(
        &entry.download_url,
        &[],
        &paths.cache_dir,
        Duration::from_secs(30 * 60),
        2 * 1024 * 1024,
    )?;
    for marker in [
        "data-mp4-hd-source=\"",
        "data-mp4-source=\"",
        "og:video:secure_url\" content=\"",
        "og:video\" content=\"",
    ] {
        if let Some(u) = extract_attr(&html, marker)
            && u.starts_with("https://")
        {
            let clean = html_decode(&u);
            entry.preview_video_url = clean.clone();
            entry.download_url = clean;
            return Ok(());
        }
    }
    Err("No public preview MP4 found for this Workshop item (scene/non-video items are not supported).".to_string())
}

fn extract_attr(s: &str, needle: &str) -> Option<String> {
    let i = s.find(needle)? + needle.len();
    let end = s[i..].find('"')?;
    Some(s[i..i + end].to_string())
}

pub fn parse_library_folders_vdf(text: &str) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for line in text.lines() {
        let Some(pos) = line.find("\"path\"") else {
            continue;
        };
        let rest = &line[pos + 6..];
        let mut parts = rest.split('"');
        let _ws = parts.next();
        if let Some(val) = parts.next() {
            let p = val.replace("\\\\", "\\");
            if !p.is_empty() {
                out.push(PathBuf::from(p));
            }
        }
    }
    out
}

fn detect_steam_libraries() -> Vec<PathBuf> {
    let mut libs = Vec::new();
    let key = to_wide("Software\\Valve\\Steam");
    let val = to_wide("SteamPath");
    let steam_root = unsafe {
        let mut hkey = HKEY::default();
        if RegOpenKeyExW(HKEY_CURRENT_USER, PCWSTR(key.as_ptr()), Some(0), KEY_READ, &mut hkey).is_ok() {
            let mut buf = vec![0u8; 2048];
            let mut sz = buf.len() as u32;
            let mut kind = REG_SZ;
            let ok = RegQueryValueExW(
                hkey,
                PCWSTR(val.as_ptr()),
                None,
                Some(&mut kind),
                Some(buf.as_mut_ptr()),
                Some(&mut sz),
            )
            .is_ok();
            let _ = RegCloseKey(hkey);
            if ok && sz >= 2 {
                let u16s = std::slice::from_raw_parts(buf.as_ptr().cast::<u16>(), sz as usize / 2);
                Some(PathBuf::from(from_wide_null(u16s)))
            } else {
                None
            }
        } else {
            None
        }
    };

    if let Some(root) = steam_root {
        let vdf = root.join("steamapps").join("libraryfolders.vdf");
        if let Ok(text) = std::fs::read_to_string(&vdf) {
            libs.extend(parse_library_folders_vdf(&text));
        }
        if !libs.iter().any(|p| p == &root) {
            libs.push(root);
        }
    }
    let default_root = Path::new("C:\\Program Files (x86)\\Steam").to_path_buf();
    if default_root.exists() && !libs.iter().any(|p| p == &default_root) {
        libs.push(default_root);
    }
    libs
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_vdf_library_paths() {
        let vdf = r#"
        "libraryfolders"
        {
            "0" { "path" "C:\\Program Files (x86)\\Steam" }
            "1" { "path" "D:\\SteamLibrary" }
        }"#;
        let libs = parse_library_folders_vdf(vdf);
        assert_eq!(libs.len(), 2);
        assert_eq!(libs[1], PathBuf::from("D:\\SteamLibrary"));
    }
}
