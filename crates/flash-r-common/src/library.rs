use crate::media_types::{MediaKind, classify_media_file};
use crate::paths::{AppPaths, atomic_write, sanitize_slug};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WallpaperEntry {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub author: String,
    #[serde(default = "default_video_kind")]
    pub kind: MediaKind,
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub local: bool,
    #[serde(default)]
    pub local_path: String,
    #[serde(default)]
    pub preview_url: String,
    #[serde(default)]
    pub preview_video_url: String,
    #[serde(default)]
    pub download_url: String,
    #[serde(default)]
    pub resolution: String,
    #[serde(default)]
    pub size_mb: f64,
    #[serde(default)]
    pub tags: Vec<String>,
}

fn default_video_kind() -> MediaKind {
    MediaKind::Video
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LibraryFile {
    pub version: u32,
    pub wallpapers: Vec<WallpaperEntry>,
}

impl Default for LibraryFile {
    fn default() -> Self {
        Self {
            version: 1,
            wallpapers: Vec::new(),
        }
    }
}

impl LibraryFile {
    pub fn load(paths: &AppPaths) -> Self {
        let Ok(raw) = std::fs::read_to_string(paths.library_file()) else {
            return Self::default();
        };
        serde_json::from_str(&raw).unwrap_or_default()
    }

    pub fn save(&self, paths: &AppPaths) -> std::io::Result<()> {
        let data = serde_json::to_vec_pretty(self)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
        atomic_write(&paths.library_file(), &data)
    }

    /// Merge `library.json` entries with any compatible media files found in `wallpapers_dir`.
    pub fn scan_combined(&self, paths: &AppPaths) -> Vec<WallpaperEntry> {
        let mut out: Vec<WallpaperEntry> = Vec::new();
        let mut seen_paths: Vec<String> = Vec::new();

        for e in &self.wallpapers {
            if !e.local_path.is_empty() && Path::new(&e.local_path).exists() {
                seen_paths.push(e.local_path.to_ascii_lowercase());
                out.push(e.clone());
            }
        }

        if let Ok(rd) = std::fs::read_dir(&paths.wallpapers_dir) {
            for ent in rd.flatten() {
                let path = ent.path();
                if !path.is_file() {
                    continue;
                }
                let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
                if name.to_ascii_lowercase().contains(".opt.") {
                    continue;
                }
                let Some(kind) = classify_media_file(&path) else {
                    continue;
                };
                let full = path.to_string_lossy().to_string();
                if seen_paths.contains(&full.to_ascii_lowercase()) {
                    continue;
                }
                let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("wallpaper");
                let size_mb = ent.metadata().map(|m| m.len() as f64 / (1024.0 * 1024.0)).unwrap_or(0.0);
                out.push(WallpaperEntry {
                    id: sanitize_slug(stem),
                    title: prettify_title(stem),
                    author: "saved".to_string(),
                    kind,
                    source: "local".to_string(),
                    local: true,
                    local_path: full,
                    preview_url: String::new(),
                    preview_video_url: String::new(),
                    download_url: String::new(),
                    resolution: String::new(),
                    size_mb,
                    tags: Vec::new(),
                });
            }
        }

        out.sort_by(|a, b| a.title.to_ascii_lowercase().cmp(&b.title.to_ascii_lowercase()));
        out
    }

    pub fn upsert(&mut self, entry: WallpaperEntry) {
        if let Some(existing) = self.wallpapers.iter_mut().find(|x| {
            x.id == entry.id || (!entry.local_path.is_empty() && x.local_path.eq_ignore_ascii_case(&entry.local_path))
        }) {
            *existing = entry;
        } else {
            self.wallpapers.push(entry);
        }
    }
}

/// Import a single media file or a `project.json` wallpaper folder (strictly playable video/image/anim;
/// never parses proprietary `.pkg` archives or DRM content).
pub fn import_path(paths: &AppPaths, src: &Path) -> Result<WallpaperEntry, String> {
    paths.ensure_dirs().map_err(|e| e.to_string())?;
    if src.is_dir() {
        return import_project_folder(paths, src);
    }
    if !src.exists() {
        return Err(format!("Path does not exist: {}", src.display()));
    }
    let kind = classify_media_file(src)
        .ok_or_else(|| format!("Unsupported media file type: {}", src.display()))?;
    let stem = src.file_stem().and_then(|s| s.to_str()).unwrap_or("wallpaper");
    let ext = src.extension().and_then(|s| s.to_str()).unwrap_or("mp4").to_ascii_lowercase();
    let slug = sanitize_slug(stem);
    let dest = unique_dest(&paths.wallpapers_dir, &format!("local-{slug}"), &ext);
    std::fs::copy(src, &dest).map_err(|e| format!("Copy failed: {e}"))?;
    let size_mb = std::fs::metadata(&dest)
        .map(|m| m.len() as f64 / (1024.0 * 1024.0))
        .unwrap_or(0.0);

    let entry = WallpaperEntry {
        id: format!("local-{slug}"),
        title: prettify_title(stem),
        author: "import".to_string(),
        kind,
        source: "local".to_string(),
        local: true,
        local_path: dest.to_string_lossy().to_string(),
        preview_url: String::new(),
        preview_video_url: String::new(),
        download_url: String::new(),
        resolution: String::new(),
        size_mb,
        tags: Vec::new(),
    };
    let mut lib = LibraryFile::load(paths);
    lib.upsert(entry.clone());
    lib.save(paths).map_err(|e| e.to_string())?;
    Ok(entry)
}

pub fn import_project_folder(paths: &AppPaths, folder: &Path) -> Result<WallpaperEntry, String> {
    let proj_path = folder.join("project.json");
    let (title, file_rel, tags) = if proj_path.exists() {
        let raw = std::fs::read_to_string(&proj_path).map_err(|e| e.to_string())?;
        let val: serde_json::Value = serde_json::from_str(&raw).map_err(|e| e.to_string())?;
        let title = val.get("title").and_then(|v| v.as_str()).unwrap_or("Wallpaper").to_string();
        let file = val.get("file").and_then(|v| v.as_str()).unwrap_or("").to_string();
        let tags = val
            .get("tags")
            .and_then(|v| v.as_array())
            .map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect())
            .unwrap_or_default();
        (title, file, tags)
    } else {
        let fallback_name = folder.file_name().and_then(|s| s.to_str()).unwrap_or("wallpaper");
        (prettify_title(fallback_name), String::new(), Vec::new())
    };

    let media_path = if !file_rel.is_empty() {
        let candidate = folder.join(&file_rel);
        if candidate.is_file() && classify_media_file(&candidate).is_some() {
            candidate
        } else {
            return Err(format!(
                "Folder project references '{}' which is not a directly playable video/image/animation (proprietary .pkg scenes are not supported).",
                file_rel
            ));
        }
    } else {
        find_first_media(folder)
            .ok_or_else(|| "No directly playable video/image/animation found in folder.".to_string())?
    };

    let mut entry = import_path(paths, &media_path)?;
    entry.title = title;
    entry.tags = tags;
    entry.source = "folder-import".to_string();
    let mut lib = LibraryFile::load(paths);
    lib.upsert(entry.clone());
    lib.save(paths).map_err(|e| e.to_string())?;
    Ok(entry)
}

pub fn find_first_media(dir: &Path) -> Option<PathBuf> {
    let rd = std::fs::read_dir(dir).ok()?;
    for ent in rd.flatten() {
        let p = ent.path();
        if p.is_file() && classify_media_file(&p).is_some() {
            let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("").to_ascii_lowercase();
            if name.starts_with("preview.") {
                continue;
            }
            return Some(p);
        }
    }
    None
}

pub fn delete_entry(paths: &AppPaths, id_or_path: &str) -> Result<(), String> {
    let mut lib = LibraryFile::load(paths);
    let combined = lib.scan_combined(paths);
    let target = combined
        .into_iter()
        .find(|e| e.id.eq_ignore_ascii_case(id_or_path) || e.local_path.eq_ignore_ascii_case(id_or_path))
        .ok_or_else(|| format!("Wallpaper not found: {id_or_path}"))?;

    if !target.local_path.is_empty() && Path::new(&target.local_path).exists() {
        let _ = std::fs::remove_file(&target.local_path);
        let opt = Path::new(&target.local_path).with_extension("opt.mp4");
        if opt.exists() {
            let _ = std::fs::remove_file(opt);
        }
    }
    lib.wallpapers.retain(|e| {
        !e.id.eq_ignore_ascii_case(&target.id)
            && !e.local_path.eq_ignore_ascii_case(&target.local_path)
    });
    lib.save(paths).map_err(|e| e.to_string())
}

fn unique_dest(dir: &Path, stem: &str, ext: &str) -> PathBuf {
    let first = dir.join(format!("{stem}.{ext}"));
    if !first.exists() {
        return first;
    }
    for n in 2..1000 {
        let cand = dir.join(format!("{stem}-{n}.{ext}"));
        if !cand.exists() {
            return cand;
        }
    }
    dir.join(format!("{stem}-{}.{ext}", std::process::id()))
}

pub fn prettify_title(raw: &str) -> String {
    let cleaned = raw
        .trim_start_matches("local-")
        .trim_start_matches("mw-")
        .trim_start_matches("px-")
        .trim_start_matches("sw-")
        .replace(['-', '_'], " ");
    cleaned
        .split_whitespace()
        .map(|w| {
            let mut ch = w.chars();
            match ch.next() {
                Some(first) => format!("{}{}", first.to_uppercase(), ch.as_str()),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prettify_cleans_prefixes_and_dashes() {
        assert_eq!(prettify_title("local-neon_city_night"), "Neon City Night");
    }

    #[test]
    fn scan_is_case_insensitive_and_skips_opt() {
        let dir = std::env::temp_dir().join(format!("flash_r_lib_{}", std::process::id()));
        let paths = AppPaths::from_roots(true, dir.clone(), dir.clone(), dir.clone());
        paths.ensure_dirs().unwrap();
        std::fs::write(paths.wallpapers_dir.join("Rain.MP4"), b"dummy").unwrap();
        std::fs::write(paths.wallpapers_dir.join("Rain.opt.mp4"), b"dummy").unwrap();
        std::fs::write(paths.wallpapers_dir.join("Forest.PNG"), b"dummy").unwrap();
        let lib = LibraryFile::default();
        let items = lib.scan_combined(&paths);
        assert_eq!(items.len(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
