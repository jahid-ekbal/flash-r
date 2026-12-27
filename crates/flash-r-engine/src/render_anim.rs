use flash_r_common::log;
use flash_r_common::media_types::{ScalingMode, compute_draw_rect, parse_hex_color};
use std::fs::File;
use std::io::BufReader;
use std::path::Path;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{COLORREF, HWND, RECT};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateSolidBrush, DIB_RGB_COLORS, DeleteObject, FillRect,
    GetDC, HALFTONE, ReleaseDC, SRCCOPY, STRETCH_DELETESCANS, SetStretchBltMode, StretchDIBits,
};

enum AnimDecoder {
    Gif(gif::Decoder<BufReader<File>>),
    Webp {
        dec: image_webp::WebPDecoder<BufReader<File>>,
        scratch: Vec<u8>,
        animated: bool,
    },
    Apng {
        reader: png::Reader<BufReader<File>>,
        scratch: Vec<u8>,
    },
    None,
}

/// Persistent single-frame streaming animated image player (GIF, APNG, Animated WebP).
/// Never caches all RGBA frames in RAM and avoids O(N²) file re-opening per frame.
pub struct AnimPlayer {
    path: String,
    kind: AnimKind,
    decoder: AnimDecoder,
    width: u32,
    height: u32,
    canvas_bgra: Vec<u8>,
    last_disposal: Option<(gif::DisposalMethod, usize, usize, usize, usize)>,
    frame_index: usize,
    next_frame_at: Instant,
    warned_error: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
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
            decoder: AnimDecoder::None,
            width: 1,
            height: 1,
            canvas_bgra: Vec::new(),
            last_disposal: None,
            frame_index: 0,
            next_frame_at: Instant::now(),
            warned_error: false,
        };
        player.open_decoder()?;
        let delay = player.decode_next_frame()?;
        player.next_frame_at = Instant::now() + delay;
        let target = start_frame.min(200);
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

    fn open_decoder(&mut self) -> Result<(), String> {
        self.last_disposal = None;
        self.frame_index = 0;
        match self.kind {
            AnimKind::Gif => {
                let mut opts = gif::DecodeOptions::new();
                opts.set_color_output(gif::ColorOutput::RGBA);
                let file = File::open(&self.path).map_err(|e| e.to_string())?;
                let dec = opts.read_info(BufReader::new(file)).map_err(|e| e.to_string())?;
                let cw = dec.width() as u32;
                let ch = dec.height() as u32;
                self.width = cw.max(1);
                self.height = ch.max(1);
                self.canvas_bgra.clear();
                self.canvas_bgra.resize((self.width as usize) * (self.height as usize) * 4, 0);
                self.decoder = AnimDecoder::Gif(dec);
            }
            AnimKind::Webp => {
                let file = File::open(&self.path).map_err(|e| e.to_string())?;
                let dec = image_webp::WebPDecoder::new(BufReader::new(file)).map_err(|e| e.to_string())?;
                let (w, h) = dec.dimensions();
                let animated = dec.is_animated();
                let sz = dec
                    .output_buffer_size()
                    .unwrap_or((w as usize) * (h as usize) * 4);
                self.width = w.max(1);
                self.height = h.max(1);
                self.canvas_bgra.resize((self.width as usize) * (self.height as usize) * 4, 255);
                self.decoder = AnimDecoder::Webp {
                    dec,
                    scratch: vec![0u8; sz],
                    animated,
                };
            }
            AnimKind::Apng => {
                let file = File::open(&self.path).map_err(|e| e.to_string())?;
                let mut decoder = png::Decoder::new(BufReader::new(file));
                decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
                let reader = decoder.read_info().map_err(|e| e.to_string())?;
                let info = reader.info();
                let w = info.width.max(1);
                let h = info.height.max(1);
                let sz = reader.output_buffer_size();
                self.width = w;
                self.height = h;
                self.canvas_bgra.resize((w as usize) * (h as usize) * 4, 0);
                self.decoder = AnimDecoder::Apng {
                    reader,
                    scratch: vec![0u8; sz],
                };
            }
        }
        Ok(())
    }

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
                let brush = CreateSolidBrush(COLORREF(colorref));
                let full = RECT {
                    left: 0,
                    top: 0,
                    right: dst_w,
                    bottom: dst_h,
                };
                let _ = FillRect(hdc, &full, brush);
                let _ = DeleteObject(brush.into());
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
            let _ = SetStretchBltMode(
                hdc,
                if dst_w >= self.width as i32 { HALFTONE } else { STRETCH_DELETESCANS },
            );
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
                SRCCOPY,
            );
            let _ = ReleaseDC(Some(hwnd), hdc);
        }
    }

    fn decode_next_frame(&mut self) -> Result<Duration, String> {
        let needs_reopen = match &mut self.decoder {
            AnimDecoder::Gif(dec) => {
                // Apply previous frame disposal if Background before drawing next frame.
                if let Some((gif::DisposalMethod::Background, left, top, fw, fh)) = self.last_disposal.take() {
                    let cw = self.width as usize;
                    let ch = self.height as usize;
                    for y in top..(top + fh).min(ch) {
                        for x in left..(left + fw).min(cw) {
                            let di = (y * cw + x) * 4;
                            self.canvas_bgra[di..di + 4].fill(0);
                        }
                    }
                }
                match dec.read_next_frame().map_err(|e| e.to_string())? {
                    Some(frame) => {
                        let cw = self.width as usize;
                        let ch = self.height as usize;
                        let fw = frame.width as usize;
                        let fh = frame.height as usize;
                        let left = frame.left as usize;
                        let top = frame.top as usize;
                        let src = &frame.buffer;
                        for y in 0..fh {
                            let dy = top + y;
                            if dy >= ch {
                                break;
                            }
                            for x in 0..fw {
                                let dx = left + x;
                                if dx >= cw {
                                    break;
                                }
                                let si = (y * fw + x) * 4;
                                let di = (dy * cw + dx) * 4;
                                if si + 3 < src.len() && di + 3 < self.canvas_bgra.len() && src[si + 3] > 0 {
                                    self.canvas_bgra[di] = src[si + 2];
                                    self.canvas_bgra[di + 1] = src[si + 1];
                                    self.canvas_bgra[di + 2] = src[si];
                                    self.canvas_bgra[di + 3] = src[si + 3];
                                }
                            }
                        }
                        self.last_disposal = Some((frame.dispose, left, top, fw, fh));
                        self.frame_index = self.frame_index.wrapping_add(1);
                        let d_ms = (frame.delay as u64).max(2) * 10;
                        return Ok(Duration::from_millis(d_ms));
                    }
                    None => true,
                }
            }
            AnimDecoder::Webp { dec, scratch, animated } => {
                let has_alpha = dec.has_alpha();
                if *animated {
                    match dec.read_frame(scratch) {
                        Ok(delay_ms) => {
                            copy_rgb_or_rgba_to_bgra(scratch, has_alpha, &mut self.canvas_bgra);
                            self.frame_index = self.frame_index.wrapping_add(1);
                            return Ok(Duration::from_millis(delay_ms.max(16) as u64));
                        }
                        Err(image_webp::DecodingError::NoMoreFrames) => {
                            dec.reset_animation();
                            self.frame_index = 0;
                            if let Ok(delay_ms) = dec.read_frame(scratch) {
                                copy_rgb_or_rgba_to_bgra(scratch, has_alpha, &mut self.canvas_bgra);
                                self.frame_index = 1;
                                return Ok(Duration::from_millis(delay_ms.max(16) as u64));
                            }
                            return Ok(Duration::from_millis(100));
                        }
                        Err(e) => return Err(e.to_string()),
                    }
                } else {
                    if self.frame_index == 0 {
                        dec.read_image(scratch).map_err(|e| e.to_string())?;
                        copy_rgb_or_rgba_to_bgra(scratch, has_alpha, &mut self.canvas_bgra);
                        self.frame_index = 1;
                    }
                    return Ok(Duration::from_millis(500));
                }
            }
            AnimDecoder::Apng { reader, scratch } => {
                match reader.next_frame(scratch) {
                    Ok(out_info) => {
                        let used = &scratch[..out_info.buffer_size()];
                        match out_info.color_type {
                            png::ColorType::Rgba => {
                                copy_rgb_or_rgba_to_bgra(used, true, &mut self.canvas_bgra);
                            }
                            png::ColorType::Rgb => {
                                copy_rgb_or_rgba_to_bgra(used, false, &mut self.canvas_bgra);
                            }
                            _ => {}
                        }
                        let delay_ms = reader
                            .info()
                            .frame_control()
                            .map(|fc| {
                                let den = fc.delay_den.max(100) as f64;
                                ((fc.delay_num as f64 / den) * 1000.0).clamp(16.0, 2000.0) as u64
                            })
                            .unwrap_or(66);
                        self.frame_index = self.frame_index.wrapping_add(1);
                        return Ok(Duration::from_millis(delay_ms));
                    }
                    Err(_) => true,
                }
            }
            AnimDecoder::None => true,
        };

        if needs_reopen {
            self.open_decoder()?;
            // Read frame 0 after looping around without infinite recursion.
            return match &mut self.decoder {
                AnimDecoder::Gif(dec) => {
                    if let Some(frame) = dec.read_next_frame().map_err(|e| e.to_string())? {
                        let cw = self.width as usize;
                        let ch = self.height as usize;
                        let fw = frame.width as usize;
                        let fh = frame.height as usize;
                        let left = frame.left as usize;
                        let top = frame.top as usize;
                        let src = &frame.buffer;
                        for y in 0..fh {
                            let dy = top + y;
                            if dy >= ch {
                                break;
                            }
                            for x in 0..fw {
                                let dx = left + x;
                                if dx >= cw {
                                    break;
                                }
                                let si = (y * fw + x) * 4;
                                let di = (dy * cw + dx) * 4;
                                if si + 3 < src.len() && di + 3 < self.canvas_bgra.len() {
                                    self.canvas_bgra[di] = src[si + 2];
                                    self.canvas_bgra[di + 1] = src[si + 1];
                                    self.canvas_bgra[di + 2] = src[si];
                                    self.canvas_bgra[di + 3] = src[si + 3];
                                }
                            }
                        }
                        self.last_disposal = Some((frame.dispose, left, top, fw, fh));
                        self.frame_index = 1;
                        Ok(Duration::from_millis((frame.delay as u64).max(2) * 10))
                    } else {
                        Ok(Duration::from_millis(100))
                    }
                }
                AnimDecoder::Apng { reader, scratch } => {
                    if let Ok(out_info) = reader.next_frame(scratch) {
                        let used = &scratch[..out_info.buffer_size()];
                        let has_alpha = matches!(out_info.color_type, png::ColorType::Rgba);
                        if matches!(out_info.color_type, png::ColorType::Rgba | png::ColorType::Rgb) {
                            copy_rgb_or_rgba_to_bgra(used, has_alpha, &mut self.canvas_bgra);
                        }
                        self.frame_index = 1;
                    }
                    Ok(Duration::from_millis(66))
                }
                _ => Ok(Duration::from_millis(100)),
            };
        }
        Ok(Duration::from_millis(80))
    }
}

fn copy_rgb_or_rgba_to_bgra(src: &[u8], has_alpha: bool, dst: &mut [u8]) {
    let step = if has_alpha { 4 } else { 3 };
    for (d, s) in dst.chunks_exact_mut(4).zip(src.chunks_exact(step)) {
        d[0] = s[2];
        d[1] = s[1];
        d[2] = s[0];
        d[3] = if has_alpha { s[3] } else { 255 };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn streams_multiframe_gif_with_looping() {
        let dir = std::env::temp_dir().join(format!("flash_r_gif_test_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let gif_path = dir.join("anim.gif");
        {
            let file = File::create(&gif_path).unwrap();
            let mut enc = gif::Encoder::new(file, 4, 4, &[255, 179, 0, 16, 18, 22]).unwrap();
            enc.set_repeat(gif::Repeat::Infinite).unwrap();
            let mut f1 = gif::Frame::from_indexed_pixels(4, 4, vec![0; 16], None);
            f1.delay = 5;
            f1.dispose = gif::DisposalMethod::Background;
            let mut f2 = gif::Frame::from_indexed_pixels(4, 4, vec![1; 16], None);
            f2.delay = 6;
            enc.write_frame(&f1).unwrap();
            enc.write_frame(&f2).unwrap();
        }
        let mut player = AnimPlayer::open(&gif_path.to_string_lossy(), 0).unwrap();
        assert_eq!(player.width, 4);
        assert_eq!(player.height, 4);
        // Frame 2
        assert_eq!(player.decode_next_frame().unwrap(), Duration::from_millis(60));
        // EOF loops seamlessly back to frame 1
        assert_eq!(player.decode_next_frame().unwrap(), Duration::from_millis(50));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn decodes_webp_frame_cleanly() {
        let dir = std::env::temp_dir().join(format!("flash_r_webp_test_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let wp_path = dir.join("one.webp");
        {
            let file = File::create(&wp_path).unwrap();
            let enc = image_webp::WebPEncoder::new(file);
            let pixels = vec![255u8, 179, 0, 255].repeat(4);
            enc.encode(&pixels, 2, 2, image_webp::ColorType::Rgba8).unwrap();
        }
        let mut player = AnimPlayer::open(&wp_path.to_string_lossy(), 0).unwrap();
        assert_eq!(player.width, 2);
        assert_eq!(player.height, 2);
        assert_eq!(player.canvas_bgra[0], 0);   // B
        assert_eq!(player.canvas_bgra[1], 179); // G
        assert_eq!(player.canvas_bgra[2], 255); // R
        let _ = player.decode_next_frame().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
