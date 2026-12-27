use crate::{CLI_EXE_NAME, ENGINE_EXE_NAME, PORTABLE_FLAG_NAME, VIDEO_EXE_NAME};
use std::path::{Path, PathBuf};

/// Resolved storage directories for Flash-R (hybrid portable/installed layout).
#[derive(Debug, Clone)]
pub struct AppPaths {
    pub portable: bool,
    pub exe_dir: PathBuf,
    pub config_dir: PathBuf,
    pub data_dir: PathBuf,
    pub wallpapers_dir: PathBuf,
    pub cache_dir: PathBuf,
    pub logs_dir: PathBuf,
}

impl AppPaths {
    pub fn resolve(force_portable: bool) -> Self {
        let exe_dir = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(Path::to_path_buf))
            .unwrap_or_else(|| PathBuf::from("."));

        let portable = force_portable || exe_dir.join(PORTABLE_FLAG_NAME).exists();
        if portable {
            Self::from_roots(true, exe_dir.clone(), exe_dir.clone(), exe_dir)
        } else {
            let appdata = std::env::var_os("APPDATA")
                .map(PathBuf::from)
                .unwrap_or_else(|| exe_dir.clone())
                .join("Flash-R");
            let local_appdata = std::env::var_os("LOCALAPPDATA")
                .map(PathBuf::from)
                .unwrap_or_else(|| appdata.clone())
                .join("Flash-R");
            Self::from_roots(false, exe_dir, appdata, local_appdata)
        }
    }

    pub fn from_roots(
        portable: bool,
        exe_dir: PathBuf,
        config_dir: PathBuf,
        data_dir: PathBuf,
    ) -> Self {
        let wallpapers_dir = data_dir.join("wallpapers");
        let cache_dir = data_dir.join("cache");
        let logs_dir = data_dir.join("logs");
        Self {
            portable,
            exe_dir,
            config_dir,
            data_dir,
            wallpapers_dir,
            cache_dir,
            logs_dir,
        }
    }

    pub fn config_file(&self) -> PathBuf {
        self.config_dir.join("config.json")
    }

    pub fn library_file(&self) -> PathBuf {
        self.config_dir.join("library.json")
    }

    pub fn log_file(&self, stem: &str) -> PathBuf {
        self.logs_dir.join(format!("{stem}.log"))
    }

    pub fn engine_exe(&self) -> PathBuf {
        self.exe_dir.join(ENGINE_EXE_NAME)
    }

    pub fn video_exe(&self) -> PathBuf {
        self.exe_dir.join(VIDEO_EXE_NAME)
    }

    pub fn cli_exe(&self) -> PathBuf {
        self.exe_dir.join(CLI_EXE_NAME)
    }

    pub fn ensure_dirs(&self) -> std::io::Result<()> {
        for dir in [
            &self.config_dir,
            &self.data_dir,
            &self.wallpapers_dir,
            &self.cache_dir,
            &self.logs_dir,
        ] {
            std::fs::create_dir_all(dir)?;
        }
        Ok(())
    }
}

/// Sanitize a string into a safe ASCII filename slug.
pub fn sanitize_slug(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut prev_dash = false;
    for ch in input.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if !prev_dash && !out.is_empty() {
            out.push('-');
            prev_dash = true;
        }
    }
    let trimmed = out.trim_matches('-').to_string();
    if trimmed.is_empty() {
        "wallpaper".to_string()
    } else if trimmed.len() > 72 {
        trimmed[..72].trim_end_matches('-').to_string()
    } else {
        trimmed
    }
}

/// Write bytes atomically via sibling `.tmp` file + `sync_all()` + rename.
pub fn atomic_write(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension(format!(
        "{}.tmp",
        path.extension().and_then(|e| e.to_str()).unwrap_or("dat")
    ));
    {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
    }
    std::fs::rename(&tmp, path).or_else(|_| {
        // Fallback when overwriting across filesystems or transient Windows handle lock
        if path.exists() {
            let _ = std::fs::remove_file(path);
        }
        std::fs::rename(&tmp, path)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_slug_handles_symbols_and_unicode() {
        assert_eq!(sanitize_slug("My Cool: Wallpaper!! (4K)"), "my-cool-wallpaper-4k");
        assert_eq!(sanitize_slug("!!!"), "wallpaper");
    }

    #[test]
    fn hybrid_paths_separate_portable_and_installed() {
        let p = AppPaths::from_roots(
            true,
            PathBuf::from("C:/Portable"),
            PathBuf::from("C:/Portable"),
            PathBuf::from("C:/Portable"),
        );
        assert_eq!(p.config_file(), PathBuf::from("C:/Portable/config.json"));
        assert_eq!(p.wallpapers_dir, PathBuf::from("C:/Portable/wallpapers"));

        let i = AppPaths::from_roots(
            false,
            PathBuf::from("C:/ProgramFiles/Flash-R"),
            PathBuf::from("C:/AppData/Flash-R"),
            PathBuf::from("C:/LocalAppData/Flash-R"),
        );
        assert_eq!(i.config_file(), PathBuf::from("C:/AppData/Flash-R/config.json"));
        assert_eq!(i.wallpapers_dir, PathBuf::from("C:/LocalAppData/Flash-R/wallpapers"));
    }

    #[test]
    fn atomic_write_creates_and_overwrites() {
        let dir = std::env::temp_dir().join(format!("flash_r_test_atomic_{}", std::process::id()));
        let file = dir.join("cfg.json");
        atomic_write(&file, b"{\"a\":1}").unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "{\"a\":1}");
        atomic_write(&file, b"{\"a\":2}").unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "{\"a\":2}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
