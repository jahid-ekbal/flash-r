use crate::net::http::HttpClient;
use crate::tui::terminal::{Frame, Key, TerminalGuard};
use crate::tui::theme::Theme;
use flash_r_common::library::WallpaperEntry;
use flash_r_common::media_types::MediaKind;
use flash_r_common::to_wide;
use std::path::Path;
use std::time::{Duration, Instant};
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppBGRA, IWICImagingFactory,
    WICBitmapDitherTypeNone, WICBitmapInterpolationModeHighQualityCubic,
    WICBitmapPaletteTypeCustom, WICDecodeMetadataCacheOnDemand,
};
use windows::Win32::Media::MediaFoundation::{
    IMFMediaType, IMFSourceReader, MF_MT_DEFAULT_STRIDE, MF_MT_FRAME_SIZE, MF_MT_MAJOR_TYPE,
    MF_MT_SUBTYPE, MF_SOURCE_READER_FIRST_VIDEO_STREAM, MF_VERSION, MFCreateMediaType,
    MFCreateSourceReaderFromURL, MFMediaType_Video, MFShutdown, MFStartup, MFVideoFormat_RGB32,
};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
};
use windows::core::PCWSTR;

/// Render TrueColor Unicode half-block (`▀`) image or live video preview directly inside the terminal.
pub fn preview_entry(term: &TerminalGuard, theme: Theme, entry: &WallpaperEntry) {
    let (cols, rows) = term.size();
    let max_w = cols.saturating_sub(4).max(24) as u32;
    let max_h_px = (rows.saturating_sub(8).max(8) * 2) as u32;

    if !entry.local_path.is_empty() && Path::new(&entry.local_path).exists() {
        if entry.kind == MediaKind::Video {
            let _ = preview_video_live(term, theme, &entry.title, &entry.local_path, max_w, max_h_px);
            return;
        }
        if let Ok(bytes) = std::fs::read(&entry.local_path)
            && show_image_bytes(term, theme, &entry.title, &bytes, max_w, max_h_px).is_ok()
        {
            return;
        }
    }

    if !entry.preview_video_url.is_empty()
        && preview_video_live(term, theme, &entry.title, &entry.preview_video_url, max_w, max_h_px)
            .is_ok()
    {
        return;
    }

    if !entry.preview_url.is_empty()
        && let Ok(client) = HttpClient::new()
        && let Ok((200..=299, bytes)) = client.get_bytes(&entry.preview_url, &[], 4 * 1024 * 1024)
        && show_image_bytes(term, theme, &entry.title, &bytes, max_w, max_h_px).is_ok()
    {
        return;
    }

    crate::tui::dialogs::show_message(
        term,
        theme,
        "Preview Unavailable",
        &[format!("No local media or preview asset found for '{}'.", entry.title)],
    );
}

pub fn show_image_bytes(
    term: &TerminalGuard,
    theme: Theme,
    title: &str,
    bytes: &[u8],
    max_w: u32,
    max_h_px: u32,
) -> Result<(), String> {
    let (w, h, bgra) = decode_image_wic(bytes, max_w, max_h_px)?;
    let mut f = Frame::new();
    f.line(&format!(
        "{}{}  Preview: {} ({}×{}){}  {}[any key to close]{}",
        theme.bold(),
        theme.gold(),
        title,
        w,
        h,
        theme.reset(),
        theme.dim(),
        theme.reset()
    ));
    f.blank();
    append_half_block(&mut f, &bgra, w as usize, h as usize, false);
    term.present(f.as_str());
    let _ = term.read_key();
    Ok(())
}

/// Live in-console video preview via Media Foundation `IMFSourceReader` -> TrueColor half-block ANSI.
pub fn preview_video_live(
    term: &TerminalGuard,
    theme: Theme,
    title: &str,
    source: &str,
    max_w: u32,
    max_h_px: u32,
) -> Result<(), String> {
    let url_w = to_wide(source);
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        MFStartup(MF_VERSION, 0).map_err(|e| e.to_string())?;

        let reader: IMFSourceReader = MFCreateSourceReaderFromURL(PCWSTR(url_w.as_ptr()), None)
            .map_err(|e| format!("SourceReader failed: {e}"))?;
        let rgb_type: IMFMediaType = MFCreateMediaType().map_err(|e| e.to_string())?;
        rgb_type.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video).map_err(|e| e.to_string())?;
        rgb_type.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32).map_err(|e| e.to_string())?;
        reader
            .SetCurrentMediaType(MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32, None, &rgb_type)
            .map_err(|e| format!("RGB32 decode unsupported: {e}"))?;

        let cur = reader
            .GetCurrentMediaType(MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32)
            .map_err(|e| e.to_string())?;
        let packed = cur.GetUINT64(&MF_MT_FRAME_SIZE).unwrap_or((640u64 << 32) | 360);
        let src_w = ((packed >> 32) as u32).max(1) as usize;
        let src_h = ((packed & 0xFFFF_FFFF) as u32).max(1) as usize;
        let raw_stride = cur.GetUINT32(&MF_MT_DEFAULT_STRIDE).unwrap_or((src_w * 4) as u32) as i32;
        let bottom_up = raw_stride < 0;
        let stride = raw_stride.unsigned_abs().max((src_w * 4) as u32) as usize;

        let scale = ((max_w as f64) / (src_w as f64)).min((max_h_px as f64) / (src_h as f64)).min(1.0);
        let dst_w = ((src_w as f64 * scale) as usize).max(8);
        let dst_h = ((src_h as f64 * scale) as usize).max(8) & !1;
        let mut scaled = vec![0u8; dst_w * dst_h * 4];

        let mut last = Instant::now() - Duration::from_secs(1);
        let frame_budget = Duration::from_millis(66); // ~15 FPS preview keeps console snappy

        loop {
            if let Some(k) = term.poll_key() {
                if matches!(k, Key::Char('o') | Key::Char('O')) {
                    let op = to_wide("open");
                    let _ = windows::Win32::UI::Shell::ShellExecuteW(
                        None,
                        PCWSTR(op.as_ptr()),
                        PCWSTR(url_w.as_ptr()),
                        PCWSTR::null(),
                        PCWSTR::null(),
                        windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL,
                    );
                }
                if matches!(k, Key::Esc | Key::Enter | Key::Space | Key::Char(_)) {
                    break;
                }
            }
            let mut flags = 0u32;
            let mut sample = None;
            if reader
                .ReadSample(
                    MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32,
                    0,
                    None,
                    Some(&mut flags),
                    None,
                    Some(&mut sample),
                )
                .is_err()
                || (flags & 0x02) != 0
            {
                break;
            }
            let Some(sample) = sample else {
                continue;
            };
            let Ok(buf) = sample.ConvertToContiguousBuffer() else {
                continue;
            };
            let mut ptr = std::ptr::null_mut();
            let mut cur_len = 0u32;
            if buf.Lock(&mut ptr, None, Some(&mut cur_len)).is_err() {
                continue;
            }
            let raw = std::slice::from_raw_parts(ptr, cur_len as usize);
            for dy in 0..dst_h {
                let sy = (dy * src_h / dst_h).min(src_h - 1);
                let mem_y = if bottom_up { src_h - 1 - sy } else { sy };
                for dx in 0..dst_w {
                    let sx = (dx * src_w / dst_w).min(src_w - 1);
                    let si = mem_y * stride + sx * 4;
                    let di = (dy * dst_w + dx) * 4;
                    if si + 3 < raw.len() {
                        scaled[di..di + 4].copy_from_slice(&raw[si..si + 4]);
                    }
                }
            }
            let _ = buf.Unlock();

            let mut f = Frame::new();
            f.line(&format!(
                "{}{}  Live Preview: {}{}  {}[any key to stop · O open external]{}",
                theme.bold(),
                theme.gold(),
                title,
                theme.reset(),
                theme.dim(),
                theme.reset()
            ));
            f.blank();
            append_half_block(&mut f, &scaled, dst_w, dst_h, false);
            term.present(f.as_str());

            let elapsed = last.elapsed();
            if elapsed < frame_budget {
                std::thread::sleep(frame_budget - elapsed);
            }
            last = Instant::now();
        }
        let _ = MFShutdown();
    }
    Ok(())
}

fn decode_image_wic(bytes: &[u8], max_w: u32, max_h_px: u32) -> Result<(u32, u32, Vec<u8>), String> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let factory: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)
                .map_err(|e| e.to_string())?;
        let stream = factory.CreateStream().map_err(|e| e.to_string())?;
        stream.InitializeFromMemory(bytes).map_err(|e| e.to_string())?;
        let decoder = factory
            .CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand)
            .map_err(|e| e.to_string())?;
        let frame = decoder.GetFrame(0).map_err(|e| e.to_string())?;
        let (mut sw, mut sh) = (0u32, 0u32);
        frame.GetSize(&mut sw, &mut sh).map_err(|e| e.to_string())?;
        let scale = ((max_w as f64) / (sw.max(1) as f64)).min((max_h_px as f64) / (sh.max(1) as f64)).min(1.0);
        let dw = ((sw as f64 * scale).round() as u32).max(2);
        let dh = (((sh as f64 * scale).round() as u32).max(2)) & !1;

        let scaler = factory.CreateBitmapScaler().map_err(|e| e.to_string())?;
        scaler
            .Initialize(&frame, dw, dh, WICBitmapInterpolationModeHighQualityCubic)
            .map_err(|e| e.to_string())?;
        let conv = factory.CreateFormatConverter().map_err(|e| e.to_string())?;
        conv.Initialize(
            &scaler,
            &GUID_WICPixelFormat32bppBGRA,
            WICBitmapDitherTypeNone,
            None,
            0.0,
            WICBitmapPaletteTypeCustom,
        )
        .map_err(|e| e.to_string())?;

        let mut buf = vec![0u8; (dw as usize) * (dh as usize) * 4];
        let stride = dw * 4;
        conv.CopyPixels(std::ptr::null(), stride, &mut buf).map_err(|e| e.to_string())?;
        Ok((dw, dh, buf))
    }
}

fn append_half_block(f: &mut Frame, bgra: &[u8], w: usize, h: usize, _flip: bool) {
    let mut row = String::with_capacity(w * 24 + 16);
    for y in (0..h.saturating_sub(1)).step_by(2) {
        row.clear();
        row.push_str("  ");
        for x in 0..w {
            let i1 = (y * w + x) * 4;
            let i2 = ((y + 1) * w + x) * 4;
            let (b1, g1, r1) = (bgra[i1], bgra[i1 + 1], bgra[i1 + 2]);
            let (b2, g2, r2) = (bgra[i2], bgra[i2 + 1], bgra[i2 + 2]);
            row.push_str(&format!("\x1b[38;2;{r1};{g1};{b1};48;2;{r2};{g2};{b2}m▀"));
        }
        row.push_str("\x1b[0m");
        f.line(&row);
    }
}
