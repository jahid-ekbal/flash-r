use crate::net::http::{HttpClient, url_encode};
use flash_r_common::config::Config;
use flash_r_common::library::WallpaperEntry;
use flash_r_common::media_types::MediaKind;
use flash_r_common::paths::AppPaths;
use std::time::Duration;

pub fn fetch_listing(
    cfg: &Config,
    paths: &AppPaths,
    query: &str,
    limit: usize,
) -> Result<Vec<WallpaperEntry>, String> {
    if cfg.pexels_api_key.trim().is_empty() {
        return Err(
            "Pexels API key not configured. Set it via `flash-r config set pexels_api_key <KEY>` or Settings -> Pexels API."
                .to_string(),
        );
    }
    let per_page = limit.clamp(6, 80);
    let url = if query.trim().is_empty() {
        format!("https://api.pexels.com/videos/popular?per_page={per_page}&min_width=1280")
    } else {
        format!(
            "https://api.pexels.com/videos/search?per_page={per_page}&orientation=landscape&query={}",
            url_encode(query.trim())
        )
    };

    let client = HttpClient::new()?;
    let raw = client.get_string_cached(
        &url,
        &[("Authorization", cfg.pexels_api_key.trim())],
        &paths.cache_dir,
        Duration::from_secs(10 * 60),
        4 * 1024 * 1024,
    )?;
    parse_pexels_json(&raw, cfg.quality.max_width())
}

pub fn parse_pexels_json(raw: &str, max_width: u32) -> Result<Vec<WallpaperEntry>, String> {
    let val: serde_json::Value = serde_json::from_str(raw).map_err(|e| e.to_string())?;
    let videos = val
        .get("videos")
        .and_then(|v| v.as_array())
        .ok_or("Unexpected Pexels API response format")?;

    let mut out = Vec::new();
    for v in videos {
        let id = v.get("id").and_then(|x| x.as_u64()).unwrap_or(0);
        let author = v
            .get("user")
            .and_then(|u| u.get("name"))
            .and_then(|x| x.as_str())
            .unwrap_or("Pexels")
            .to_string();
        let preview_url = v
            .get("image")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_string();
        let files = v.get("video_files").and_then(|x| x.as_array());
        let Some(best) = files.and_then(|arr| {
            arr.iter()
                .filter(|f| f.get("file_type").and_then(|t| t.as_str()) == Some("video/mp4"))
                .filter_map(|f| {
                    let w = f.get("width").and_then(|x| x.as_u64()).unwrap_or(0) as u32;
                    let h = f.get("height").and_then(|x| x.as_u64()).unwrap_or(0) as u32;
                    let link = f.get("link").and_then(|x| x.as_str())?;
                    Some((w, h, link))
                })
                .filter(|(w, _, _)| *w <= max_width || max_width == 0)
                .max_by_key(|(w, _, _)| *w)
                .or_else(|| {
                    arr.iter().find_map(|f| {
                        let w = f.get("width").and_then(|x| x.as_u64()).unwrap_or(0) as u32;
                        let h = f.get("height").and_then(|x| x.as_u64()).unwrap_or(0) as u32;
                        let link = f.get("link").and_then(|x| x.as_str())?;
                        Some((w, h, link))
                    })
                })
        }) else {
            continue;
        };

        out.push(WallpaperEntry {
            id: format!("px-{id}"),
            title: format!("Pexels #{id} by {author}"),
            author,
            kind: MediaKind::Video,
            source: "pexels".to_string(),
            local: false,
            local_path: String::new(),
            preview_url,
            preview_video_url: best.2.to_string(),
            download_url: best.2.to_string(),
            resolution: format!("{}x{}", best.0, best.1),
            size_mb: 0.0,
            tags: vec!["pexels".to_string()],
        });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_pexels_fixture() {
        let raw = r#"{
          "videos": [{
            "id": 123,
            "user": {"name": "Alice"},
            "image": "https://img/p.jpg",
            "video_files": [
              {"file_type": "video/mp4", "width": 1280, "height": 720, "link": "https://v/720.mp4"},
              {"file_type": "video/mp4", "width": 1920, "height": 1080, "link": "https://v/1080.mp4"},
              {"file_type": "video/mp4", "width": 3840, "height": 2160, "link": "https://v/4k.mp4"}
            ]
          }]
        }"#;
        let list = parse_pexels_json(raw, 1920).unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].resolution, "1920x1080");
        assert_eq!(list[0].download_url, "https://v/1080.mp4");
    }
}
