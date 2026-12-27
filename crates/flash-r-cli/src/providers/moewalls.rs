use crate::net::http::{HttpClient, html_decode, url_encode};
use flash_r_common::config::{Config, QualityPreset};
use flash_r_common::library::{WallpaperEntry, prettify_title};
use flash_r_common::media_types::MediaKind;
use flash_r_common::paths::AppPaths;
use std::collections::HashSet;
use std::time::Duration;

const CACHE_TTL: Duration = Duration::from_secs(10 * 60);

pub fn fetch_listing(
    paths: &AppPaths,
    category: &str,
    query: &str,
    limit: usize,
) -> Result<Vec<WallpaperEntry>, String> {
    let client = HttpClient::new()?;
    let mut seen = HashSet::new();
    let mut entries = Vec::new();
    let q_trim = query.trim();

    for page in 1..=20 {
        if entries.len() >= limit {
            break;
        }
        let url = if !q_trim.is_empty() {
            if page == 1 {
                format!("https://moewalls.com/?s={}", url_encode(q_trim))
            } else {
                format!("https://moewalls.com/page/{page}/?s={}", url_encode(q_trim))
            }
        } else if category.is_empty() {
            if page == 1 {
                "https://moewalls.com/".to_string()
            } else {
                format!("https://moewalls.com/page/{page}/")
            }
        } else if page == 1 {
            format!("https://moewalls.com/category/{category}/")
        } else {
            format!("https://moewalls.com/category/{category}/page/{page}/")
        };

        let html = match client.get_string_cached(&url, &[], &paths.cache_dir, CACHE_TTL, 2 * 1024 * 1024) {
            Ok(h) => h,
            Err(e) if !entries.is_empty() => {
                flash_r_common::log::warn(&format!("MoeWalls pagination ended at page {page}: {e}"));
                break;
            }
            Err(e) => return Err(e),
        };

        let page_items = parse_listing_html(&html, &mut seen, limit.saturating_sub(entries.len()));
        if page_items.is_empty() {
            // Early exit when page yields zero new wallpapers.
            break;
        }
        entries.extend(page_items);
    }

    Ok(entries)
}

pub fn parse_listing_html(
    html: &str,
    seen: &mut HashSet<String>,
    remaining: usize,
) -> Vec<WallpaperEntry> {
    let mut out = Vec::new();
    let needle = "href=\"https://moewalls.com/";
    let mut pos = 0usize;

    while out.len() < remaining {
        let Some(rel) = html[pos..].find(needle) else {
            break;
        };
        let start = pos + rel + 6; // skip `href="`
        let Some(end_rel) = html[start..].find('"') else {
            break;
        };
        let url = &html[start..start + end_rel];
        pos = start + end_rel;

        if !url.contains("-live-wallpaper/") {
            continue;
        }
        let slug = url
            .trim_end_matches('/')
            .rsplit('/')
            .next()
            .unwrap_or("")
            .trim_end_matches("-live-wallpaper");
        if slug.is_empty() || !seen.insert(slug.to_string()) {
            continue;
        }
        out.push(WallpaperEntry {
            id: format!("mw-{slug}"),
            title: prettify_title(slug),
            author: "MoeWalls".to_string(),
            kind: MediaKind::Video,
            source: "moewalls".to_string(),
            local: false,
            local_path: String::new(),
            preview_url: String::new(),
            preview_video_url: String::new(),
            download_url: url.to_string(),
            resolution: String::new(),
            size_mb: 0.0,
            tags: Vec::new(),
        });
    }
    out
}

pub fn resolve(cfg: &Config, paths: &AppPaths, entry: &mut WallpaperEntry) -> Result<(), String> {
    if entry.download_url.is_empty() || !entry.download_url.contains("moewalls.com") {
        return Ok(());
    }
    if entry.download_url.ends_with(".mp4") || entry.download_url.contains("download.php") {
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

    if let Some(t) = extract_meta(&html, "og:title") {
        let cleaned = html_decode(&t)
            .replace(" - MoeWalls", "")
            .replace(" Live Wallpaper", "");
        if !cleaned.trim().is_empty() {
            entry.title = cleaned.trim().to_string();
        }
    }
    if let Some(img) = extract_meta(&html, "og:image") {
        entry.preview_url = html_decode(&img);
    }
    if let (Some(w), Some(h)) = (
        extract_meta(&html, "og:image:width"),
        extract_meta(&html, "og:image:height"),
    ) {
        entry.resolution = format!("{w}x{h}");
    }
    if let Some(pidx) = html.find("/wp-content/uploads/preview/")
        && let Some(end) = html[pidx..].find(['"', '\'', '?'])
    {
        let rel = &html[pidx..pidx + end];
        entry.preview_video_url = if rel.starts_with("http") {
            rel.to_string()
        } else {
            format!("https://moewalls.com{rel}")
        };
    }

    let prefer_hd = cfg.low_end_mode || matches!(cfg.quality, QualityPreset::Low | QualityPreset::Medium);
    let mut resolved = String::new();
    if prefer_hd
        && let Some(i) = html.find("/dl/hd/")
        && let Some(url_start) = html[..i].rfind("https://")
        && let Some(url_end) = html[i..].find(['"', '\''])
    {
        resolved = html[url_start..i + url_end].to_string();
    }
    if resolved.is_empty()
        && let Some(id_pos) = html.find("id=\"moe-download\"")
        && let Some(du_pos) = html[id_pos..].find("data-url=\"")
    {
        let tok_start = id_pos + du_pos + 10;
        if let Some(tok_end) = html[tok_start..].find('"') {
            let token = &html[tok_start..tok_start + tok_end];
            if !token.is_empty() {
                // `data-url` is already percent-encoded by MoeWalls (e.g. trailing `%3D`); do not double-encode.
                resolved = format!("https://go.moewalls.com/download.php?video={token}");
            }
        }
    }
    if !resolved.is_empty() {
        entry.download_url = html_decode(&resolved);
    }
    Ok(())
}

fn extract_meta(html: &str, prop: &str) -> Option<String> {
    let needle = format!("property=\"{prop}\"");
    let pos = html.find(&needle)?;
    let slice = &html[pos..html.len().min(pos + 400)];
    let cpos = slice.find("content=\"")? + 9;
    let end = slice[cpos..].find('"')?;
    Some(slice[cpos..cpos + end].to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_moewalls_fixture_dedupes() {
        let html = r#"
            <a href="https://moewalls.com/anime/sunset-train-live-wallpaper/">A</a>
            <a href="https://moewalls.com/anime/sunset-train-live-wallpaper/">Dup</a>
            <a href="https://moewalls.com/games/cyber-neon-live-wallpaper/">B</a>
        "#;
        let mut seen = HashSet::new();
        let items = parse_listing_html(html, &mut seen, 10);
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].id, "mw-sunset-train");
        assert_eq!(items[1].title, "Cyber Neon");
    }
}
