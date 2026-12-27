use flash_r_common::log;
use flash_r_common::media_types::{ScalingMode, compute_draw_rect, parse_hex_color};
use std::fs::File;
use std::io::BufReader;
use std::path::Path;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateSolidBrush, DIB_RGB_COLORS, FillRect, GetDC,
    HALFTONE, ReleaseDC, STRETCH_DELETESCANS, SetStretchBltMode, StretchDIBits,
};

/// Single-frame streaming animated image player (GIF, APNG, Animated WebP).
/// Never caches all RGBA frames in RAM — decodes one frame at a time and paints directly.
pub struct AnimPlayer {
    path: String,
    kind: AnimKind,
    width: u32,
    height: u32,
    canvas_bgra: Vec<u8>,
    frame_index: usize,
    next_frame_at: Instant,
    finished_once: bool,
    warned_error: bool,
}

#[derive(Clone, Copy)]
enum AnimKind {
    Gif,
    Apng,
    Webp,
}

impl AnimPlayer {
    pub fn open(path: &str, start_frame: usize) -> Result<Self, String> {
        let p = Path::new(path);
        let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
        let kind = match ext.as_str() {
            "gif" => AnimKind::Gif,
            "webp" => AnimKind::Webp,
            _ => AnimKind::Apng,
        };
        let mut player = Self {
            path: path.to_string(),
            kind,
            width: 1,
            height: 1,
            canvas_bgra: Vec::new(),
            frame_index: 0,
            next_frame_at: Instant::now(),
            finished_once: false,
            warned_error: false,
        };
        // Read initial frame to establish dimensions.
        let delay = player.decode_next_frame()?;
        player.next_frame_at = Instant::now() + delay;
        // Fast-forward up to saved frame index after deep-sleep resume.
        let target = start_frame.min(300);
        for _ in 0..target {
            if let Ok(d) = player.decode_next_frame() {
                player.next_frame_at = Instant::now() + d;
            } else {
                break;
            }
        }
        Ok(player)
    }

    pub fn current_frame(&self) -> usize {
        self.frame_index
    }

    /// Advance if due and paint directly to `hwnd`. Returns suggested sleep duration.
    pub fn tick_and_paint(
        &mut self,
        hwnd: HWND,
        dst_w: i32,
        dst_h: i32,
        scaling: ScalingMode,
        letterbox_hex: &str,
        speed: f64,
    ) -> Duration {
        let now = Instant::now();
        if now >= self.next_frame_at {
            match self.decode_next_frame() {
                Ok(raw_delay) => {
                    self.warned_error = false;
                    let scaled_ms = (raw_delay.as_secs_f64() * 1000.0 / speed.max(0.25))
                        .clamp(16.0, 2000.0) as u64;
                    self.next_frame_at = now + Duration::from_millis(scaled_ms);
                    self.paint(hwnd, dst_w, dst_h, scaling, letterbox_hex);
                }
                Err(e) => {
                    if !self.warned_error {
                        self.warned_error = true;
                        log::warn(&format!("Animated frame decode warning ({}): {e}", self.path));
                    }
                    self.next_frame_at = now + Duration::from_millis(500);
                    return Duration::from_millis(500);
                }
            }
        }
        self.next_frame_at
            .saturating_duration_since(Instant::now())
            .clamp(Duration::from_millis(12), Duration::from_millis(250))
    }

    pub fn paint(
        &self,
        hwnd: HWND,
        dst_w: i32,
        dst_h: i32,
        scaling: ScalingMode,
        letterbox_hex: &str,
    ) {
        if self.canvas_bgra.is_empty() || self.width == 0 || self.height == 0 {
            return;
        }
        let rect = compute_draw_rect(self.width, self.height, dst_w, dst_h, scaling);
        let (br, bg, bb) = parse_hex_color(letterbox_hex);
        let colorref = (br as u32) | ((bg as u32) << 8) | ((bb as u32) << 16);

        unsafe {
            let hdc = GetDC(Some(hwnd));
            if hdc.0.is_null() {
                return;
            }
            if scaling == ScalingMode::Contain || scaling == ScalingMode::Center {
                let brush = CreateSolidBrush(windows::Win32::Foundation::COLORREF(colorref));
                let full = RECT {
                    left: 0,
                    top: 0,
                    right: dst_w,
                    bottom: dst_h,
                };
                let _ = FillRect(hdc, &full, brush);
                let _ = windows::Win32::Graphics::Gdi::DeleteObject(brush.into());
            }

            let bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: self.width as i32,
                    biHeight: -(self.height as i32), // top-down
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let _ = SetStretchBltMode(hdc, if dst_w >= self.width as i32 { HALFTONE } else { STRETCH_DELETESCANS });
            let _ = StretchDIBits(
                hdc,
                rect.left,
                rect.top,
                rect.width(),
                rect.height(),
                0,
                0,
                self.width as i32,
                self.height as i32,
                Some(self.canvas_bgra.as_ptr().cast()),
                &bmi,
                DIB_RGB_COLORS,
                windows::Win32::Graphics::Gdi::SRCCOPY,
            );
            let _ = ReleaseDC(Some(hwnd), hdc);
        }
    }

    fn decode_next_frame(&mut self) -> Result<Duration, String> {
        match self.kind {
            AnimKind::Gif => self.decode_gif_frame(),
            AnimKind::Apng => self.decode_apng_frame(),
            AnimKind::Webp => self.decode_webp_frame(),
        }
    }

    fn decode_gif_frame(&mut self) -> Result<Duration, String> {
        let mut opts = gif::DecodeOptions::new();
        opts.set_color_output(gif::ColorOutput::RGBA);
        let file = File::open(&self.path).map_err(|e| e.to_string())?;
        let mut dec = opts.read_info(BufReader::new(file)).map_err(|e| e.to_string())?;
        let cw = dec.width() as u32;
        let ch = dec.height() as u32;
        let needed = (cw as usize) * (ch as usize) * 4;
        if self.canvas_bgra.len() != needed {
            self.canvas_bgra.resize(needed, 0);
            self.width = cw;
            self.height = ch;
        }

        let target = self.frame_index;
        let mut idx = 0usize;
        let mut last_delay = Duration::from_millis(80);
        let mut found = false;

        while let Some(frame) = dec.read_next_frame().map_err(|e| e.to_string())? {
            let fw = frame.width as usize;
            let fh = frame.height as usize;
            let left = frame.left as usize;
            let top = frame.top as usize;
            let src = &frame.buffer;
            for y in 0..fh {
                let dy = top + y;
                if dy >= ch as usize {
                    break;
                }
                for x in 0..fw {
                    let dx = left + x;
                    if dx >= cw as usize {
                        break;
                    }
                    let si = (y * fw + x) * 4;
                    let di = (dy * cw as usize + dx) * 4;
                    if si + 3 < src.len() && di + 3 < self.canvas_bgra.len() && src[si + 3] > 0 {
                        // RGBA -> BGRA for GDI
                        self.canvas_bgra[di] = src[si + 2];
                        self.canvas_bgra[di + 1] = src[si + 1];
                        self.canvas_bgra[di + 2] = src[si];
                        self.canvas_bgra[di + 3] = src[si + 3];
                    }
                }
            }
            let d_ms = (frame.delay as u64).max(2) * 10;
            last_delay = Duration::from_millis(d_ms);
            if idx == target {
                self.frame_index = target + 1;
                found = true;
                break;
            }
            idx += 1;
        }

        if !found {
            self.frame_index = if self.finished_once { 1 } else { 0 };
            self.finished_once = true;
        }
        Ok(last_delay)
    }

    fn decode_apng_frame(&mut self) -> Result<Duration, String> {
        let file = File::open(&self.path).map_err(|e| e.to_string())?;
        let mut decoder = png::Decoder::new(BufReader::new(file));
        decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
        let mut reader = decoder.read_info().map_err(|e| e.to_string())?;
        let info = reader.info();
        let w = info.width;
        let h = info.height;
        let mut buf = vec![0u8; reader.output_buffer_size()];
        let out_info = reader.next_frame(&mut buf).map_err(|e| e.to_string())?;
        self.width = w;
        self.height = h;
        let needed = (w as usize) * (h as usize) * 4;
        self.canvas_bgra.resize(needed, 0);

        match out_info.color_type {
            png::ColorType::Rgba => {
                for (dst, src) in self.canvas_bgra.chunks_exact_mut(4).zip(buf[..out_info.buffer_size()].chunks_exact(4)) {
                    dst[0] = src[2];
                    dst[1] = src[1];
                    dst[2] = src[0];
                    dst[3] = src[3];
                }
            }
            png::ColorType::Rgb => {
                for (dst, src) in self.canvas_bgra.chunks_exact_mut(4).zip(buf[..out_info.buffer_size()].chunks_exact(3)) {
                    dst[0] = src[2];
                    dst[1] = src[1];
                    dst[2] = src[0];
                    dst[3] = 255;
                }
            }
            _ => {}
        }
        self.frame_index = self.frame_index.wrapping_add(1);
        Ok(Duration::from_millis(66))
    }

    fn decode_webp_frame(&mut self) -> Result<Duration, String> {
        let file = File::open(&self.path).map_err(|e| e.to_string())?;
        let mut dec = image_webp::WebPDecoder::new(BufReader::new(file)).map_err(|e| e.to_string())?;
        let (w, h) = dec.dimensions();
        let has_alpha = dec.has_alpha();
        let mut buf = vec![0u8; dec.output_buffer_size().unwrap_or((w as usize) * (h as usize) * 4)];
        dec.read_image(&mut buf).map_err(|e| e.to_string())?;

        self.width = w;
        self.height = h;
        self.canvas_bgra.resize((w as usize) * (h as usize) * 4, 255);
        let step = if has_alpha { 4 } else { 3 };
        for (dst, src) in self.canvas_bgra.chunks_exact_mut(4).zip(buf.chunks_exact(step)) {
            dst[0] = src[2];
            dst[1] = src[1];
            dst[2] = src[0];
            dst[3] = if has_alpha { src[3] } else { 255 };
        }
        self.frame_index = self.frame_index.wrapping_add(1);
        Ok(Duration::from_millis(80))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn streams_multiframe_gif_without_errors() {
        let dir = std::env::temp_dir().join(format!("flash_r_gif_test_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let gif_path = dir.join("anim.gif");
        {
            let file = File::create(&gif_path).unwrap();
            let mut enc = gif::Encoder::new(file, 4, 4, &[255, 179, 0, 16, 18, 22]).unwrap();
            enc.set_repeat(gif::Repeat::Infinite).unwrap();
            let mut f1 = gif::Frame::from_indexed_pixels(4, 4, vec![0; 16], None);
            f1.delay = 5;
            let mut f2 = gif::Frame::from_indexed_pixels(4, 4, vec![1; 16], None);
            f2.delay = 5;
            enc.write_frame(&f1).unwrap();
            enc.write_frame(&f2).unwrap();
        }
        let mut player = AnimPlayer::open(&gif_path.to_string_lossy(), 0).unwrap();
        assert_eq!(player.width, 4);
        assert_eq!(player.height, 4);
        let d = player.decode_next_frame().unwrap();
        assert_eq!(d, Duration::from_millis(50));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
