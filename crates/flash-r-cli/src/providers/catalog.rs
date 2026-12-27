use crate::net::http::HttpClient;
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
    let raw = if !cfg.catalog_url.trim().is_empty() {
        let client = HttpClient::new()?;
        client.get_string_cached(
            cfg.catalog_url.trim(),
            &[],
            &paths.cache_dir,
            Duration::from_secs(10 * 60),
            2 * 1024 * 1024,
        )?
    } else {
        // Check bundled sample catalog next to exe or workspace assets/.
        let candidates = [
            paths.exe_dir.join("assets").join("catalog.sample.json"),
            paths.exe_dir.join("catalog.sample.json"),
            std::path::PathBuf::from("assets/catalog.sample.json"),
        ];
        if let Some(p) = candidates.into_iter().find(|p| p.exists()) {
            std::fs::read_to_string(p).map_err(|e| e.to_string())?
        } else {
            return Err("No custom catalogUrl configured. Set one via `flash-r config set catalog_url <URL>`.".to_string());
        }
    };
    parse_catalog_json(&raw, query, limit)
}

pub fn parse_catalog_json(raw: &str, query: &str, limit: usize) -> Result<Vec<WallpaperEntry>, String> {
    let val: serde_json::Value = serde_json::from_str(raw).map_err(|e| e.to_string())?;
    let arr = val
        .get("wallpapers")
        .and_then(|v| v.as_array())
        .ok_or("Catalog JSON missing 'wallpapers' array")?;

    let q = query.trim().to_ascii_lowercase();
    let mut out = Vec::new();
    for item in arr {
        let id = item.get("id").and_then(|v| v.as_str()).unwrap_or("").to_string();
        let title = item.get("title").and_then(|v| v.as_str()).unwrap_or(&id).to_string();
        let author = item.get("author").and_then(|v| v.as_str()).unwrap_or("catalog").to_string();
        let preview = item.get("preview").and_then(|v| v.as_str()).unwrap_or("").to_string();
        let url = item.get("url").and_then(|v| v.as_str()).unwrap_or("").to_string();
        let resolution = item.get("resolution").and_then(|v| v.as_str()).unwrap_or("").to_string();
        let size_mb = item.get("size_mb").and_then(|v| v.as_f64()).unwrap_or(0.0);
        let tags: Vec<String> = item
            .get("tags")
            .and_then(|v| v.as_array())
            .map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect())
            .unwrap_or_default();
        let kind = match item.get("kind").and_then(|v| v.as_str()).unwrap_or("video") {
            "image" => MediaKind::Image,
            "animated" => MediaKind::Animated,
            _ => MediaKind::Video,
        };
        if !q.is_empty()
            && !title.to_ascii_lowercase().contains(&q)
            && !tags.iter().any(|t| t.to_ascii_lowercase().contains(&q))
        {
            continue;
        }
        out.push(WallpaperEntry {
            id: if id.is_empty() { "cat-item".into() } else { id },
            title,
            author,
            kind,
            source: "catalog".to_string(),
            local: false,
            local_path: String::new(),
            preview_url: preview,
            preview_video_url: String::new(),
            download_url: url,
            resolution,
            size_mb,
            tags,
        });
        if out.len() >= limit {
            break;
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_filters_catalog_json() {
        let raw = r#"{"version":1,"wallpapers":[
          {"id":"a","title":"Golden Sunset","url":"https://x/a.mp4","tags":["sunset"]},
          {"id":"b","title":"Snow Peak","url":"https://x/b.mp4","tags":["winter"]}
        ]}"#;
        let items = parse_catalog_json(raw, "winter", 10).unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].id, "b");
    }
}
