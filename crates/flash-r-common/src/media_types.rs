use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum MediaKind {
    Image,
    Animated,
    Video,
}

impl MediaKind {
    pub fn label(self) -> &'static str {
        match self {
            MediaKind::Image => "image",
            MediaKind::Animated => "animated",
            MediaKind::Video => "video",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum ScalingMode {
    #[default]
    Cover,
    Contain,
    Stretch,
    Center,
}

impl ScalingMode {
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "cover" | "fill" => Some(Self::Cover),
            "contain" | "fit" => Some(Self::Contain),
            "stretch" => Some(Self::Stretch),
            "center" => Some(Self::Center),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Cover => "cover",
            Self::Contain => "contain",
            Self::Stretch => "stretch",
            Self::Center => "center",
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::Cover => Self::Contain,
            Self::Contain => Self::Stretch,
            Self::Stretch => Self::Center,
            Self::Center => Self::Cover,
        }
    }
}

/// Destination rectangle in target client pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DrawRect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl DrawRect {
    pub fn width(self) -> i32 {
        (self.right - self.left).max(1)
    }

    pub fn height(self) -> i32 {
        (self.bottom - self.top).max(1)
    }
}

/// Compute aspect-ratio-correct destination rectangle for the chosen scaling mode.
/// For `Cover`, returned bounds may extend past `[0..dst_w, 0..dst_h]` symmetrically so
/// GPU/video blitters crop evenly without stretching.
pub fn compute_draw_rect(
    src_w: u32,
    src_h: u32,
    dst_w: i32,
    dst_h: i32,
    mode: ScalingMode,
) -> DrawRect {
    let dst_w = dst_w.max(1);
    let dst_h = dst_h.max(1);
    if src_w == 0 || src_h == 0 || mode == ScalingMode::Stretch {
        return DrawRect {
            left: 0,
            top: 0,
            right: dst_w,
            bottom: dst_h,
        };
    }

    let sw = src_w as f64;
    let sh = src_h as f64;
    let dw = dst_w as f64;
    let dh = dst_h as f64;

    let (w, h) = match mode {
        ScalingMode::Cover => {
            let scale = (dw / sw).max(dh / sh);
            ((sw * scale).round() as i32, (sh * scale).round() as i32)
        }
        ScalingMode::Contain => {
            let scale = (dw / sw).min(dh / sh);
            ((sw * scale).round() as i32, (sh * scale).round() as i32)
        }
        ScalingMode::Center => {
            if sw > dw || sh > dh {
                let scale = (dw / sw).min(dh / sh);
                ((sw * scale).round() as i32, (sh * scale).round() as i32)
            } else {
                (src_w as i32, src_h as i32)
            }
        }
        ScalingMode::Stretch => (dst_w, dst_h),
    };

    let left = (dst_w - w) / 2;
    let top = (dst_h - h) / 2;
    DrawRect {
        left,
        top,
        right: left + w.max(1),
        bottom: top + h.max(1),
    }
}

pub const VIDEO_EXTENSIONS: &[&str] = &["mp4", "webm", "mov", "mkv", "m4v", "avi", "wmv"];
pub const IMAGE_EXTENSIONS: &[&str] = &["png", "jpg", "jpeg", "bmp", "webp"];
pub const ANIM_EXTENSIONS: &[&str] = &["gif", "apng", "webp"];

/// Classify a file path by extension. Note: `.webp` is treated as `Image` until inspected
/// for animation chunks so static WebP uses the ultra-cheap static path.
pub fn classify_extension(path: &Path) -> Option<MediaKind> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    match ext.as_str() {
        "mp4" | "webm" | "mov" | "mkv" | "m4v" | "avi" | "wmv" => Some(MediaKind::Video),
        "gif" | "apng" => Some(MediaKind::Animated),
        "png" | "jpg" | "jpeg" | "bmp" => Some(MediaKind::Image),
        "webp" => Some(if is_animated_webp(path) {
            MediaKind::Animated
        } else {
            MediaKind::Image
        }),
        _ => None,
    }
}

/// Fast header check: returns true if a file has WebP `ANIM` chunk or PNG `acTL` chunk.
pub fn is_animated_webp(path: &Path) -> bool {
    use std::io::Read;
    let Ok(mut f) = std::fs::File::open(path) else {
        return false;
    };
    let mut buf = [0u8; 64];
    let n = f.read(&mut buf).unwrap_or(0);
    if n < 24 || &buf[0..4] != b"RIFF" || &buf[8..12] != b"WEBP" {
        return false;
    }
    buf[12..n].windows(4).any(|w| w == b"ANIM")
}

/// Returns true for APNG files encoded with a `.png` extension.
pub fn is_apng(path: &Path) -> bool {
    use std::io::Read;
    let Ok(mut f) = std::fs::File::open(path) else {
        return false;
    };
    let mut buf = [0u8; 4096];
    let n = f.read(&mut buf).unwrap_or(0);
    if n < 16 || &buf[0..8] != b"\x89PNG\r\n\x1a\n" {
        return false;
    }
    buf[8..n].windows(4).any(|w| w == b"acTL")
}

/// Classify a file path inspecting WebP/PNG animation markers as well.
pub fn classify_media_file(path: &Path) -> Option<MediaKind> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    if ext == "png" && is_apng(path) {
        return Some(MediaKind::Animated);
    }
    classify_extension(path)
}

/// Parse `#RRGGBB` hex color into `(r, g, b)`.
pub fn parse_hex_color(s: &str) -> (u8, u8, u8) {
    let hex = s.trim().trim_start_matches('#');
    if hex.len() == 6
        && let (Ok(r), Ok(g), Ok(b)) = (
            u8::from_str_radix(&hex[0..2], 16),
            u8::from_str_radix(&hex[2..4], 16),
            u8::from_str_radix(&hex[4..6], 16),
        )
    {
        return (r, g, b);
    }
    (0, 0, 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scaling_cover_crops_wide_video_on_narrow_screen() {
        let r = compute_draw_rect(1920, 1080, 1280, 1024, ScalingMode::Cover);
        assert_eq!(r.height(), 1024);
        assert!(r.width() > 1280);
        assert_eq!(r.left, -r.right + 1280);
    }

    #[test]
    fn scaling_contain_letterboxes_ultrawide() {
        let r = compute_draw_rect(3440, 1440, 1920, 1080, ScalingMode::Contain);
        assert_eq!(r.width(), 1920);
        assert!(r.height() < 1080);
        assert!(r.top > 0);
    }

    #[test]
    fn scaling_center_preserves_small_image() {
        let r = compute_draw_rect(800, 600, 1920, 1080, ScalingMode::Center);
        assert_eq!(r.width(), 800);
        assert_eq!(r.height(), 600);
        assert_eq!(r.left, 560);
        assert_eq!(r.top, 240);
    }

    #[test]
    fn scaling_stretch_fills_exactly() {
        let r = compute_draw_rect(800, 600, 1920, 1080, ScalingMode::Stretch);
        assert_eq!(
            r,
            DrawRect {
                left: 0,
                top: 0,
                right: 1920,
                bottom: 1080
            }
        );
    }

    #[test]
    fn hex_color_parses_correctly() {
        assert_eq!(parse_hex_color("#FFB300"), (255, 179, 0));
        assert_eq!(parse_hex_color("invalid"), (0, 0, 0));
    }

    #[test]
    fn extension_classification_is_case_insensitive() {
        assert_eq!(classify_extension(Path::new("clip.MP4")), Some(MediaKind::Video));
        assert_eq!(classify_extension(Path::new("art.PNG")), Some(MediaKind::Image));
        assert_eq!(classify_extension(Path::new("loop.GIF")), Some(MediaKind::Animated));
        assert_eq!(classify_extension(Path::new("readme.txt")), None);
    }
}
