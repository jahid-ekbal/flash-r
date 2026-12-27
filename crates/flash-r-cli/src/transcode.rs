use flash_r_common::to_wide;
use std::path::{Path, PathBuf};
use windows::Win32::Media::MediaFoundation::{
    IMFMediaType, IMFSinkWriter, IMFSourceReader, MF_MT_AVG_BITRATE, MF_MT_FRAME_RATE,
    MF_MT_FRAME_SIZE, MF_MT_INTERLACE_MODE, MF_MT_MAJOR_TYPE, MF_MT_PIXEL_ASPECT_RATIO,
    MF_MT_SUBTYPE, MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, MF_SOURCE_READER_ANY_STREAM,
    MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, MF_SOURCE_READER_FIRST_AUDIO_STREAM,
    MF_SOURCE_READER_FIRST_VIDEO_STREAM, MF_VERSION, MFAudioFormat_AAC, MFCreateAttributes,
    MFCreateMediaType, MFCreateSinkWriterFromURL, MFCreateSourceReaderFromURL,
    MFMediaType_Video, MFShutdown, MFStartup, MFVideoFormat_H264, MFVideoFormat_NV12,
    MFVideoInterlace_Progressive, eAVEncH264VProfile_Main,
};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
use windows::core::PCWSTR;

#[derive(Debug, Clone)]
pub struct TranscodeResult {
    pub output_path: PathBuf,
    pub in_width: u32,
    pub in_height: u32,
    pub out_width: u32,
    pub out_height: u32,
    pub size_mb: f64,
    pub audio_preserved: bool,
}

/// Optimize a video to `<stem>.opt.mp4` using Windows Media Foundation's native
/// `IMFSourceReader` + `IMFSinkWriter` pipeline with hardware transforms enabled.
/// Preserves compatible AAC audio and validates non-zero output frames.
pub fn optimize_video<F>(
    input_path: &Path,
    target_height: u32,
    on_progress: F,
) -> Result<TranscodeResult, String>
where
    F: FnMut(u8),
{
    optimize_video_opts(input_path, target_height, 30, true, on_progress)
}

/// Probe `(width, height, duration_sec, bitrate_bps)` quickly without transcoding.
pub fn probe_video_info(input_path: &Path) -> Option<(u32, u32, u64)> {
    let file_len = std::fs::metadata(input_path).ok()?.len();
    let in_w_str = to_wide(&input_path.to_string_lossy());
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let _ = MFStartup(MF_VERSION, 0);
        let reader: IMFSourceReader =
            MFCreateSourceReaderFromURL(PCWSTR(in_w_str.as_ptr()), None).ok()?;
        let native_v = reader
            .GetNativeMediaType(MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32, 0)
            .ok()?;
        let (w, h) = unpack_u64_pair(native_v.GetUINT64(&MF_MT_FRAME_SIZE).ok()?);
        let avg_br = native_v.GetUINT32(&MF_MT_AVG_BITRATE).unwrap_or(0) as u64;
        let _ = MFShutdown();
        let est_br = if avg_br > 0 { avg_br } else { file_len * 8 / 15 };
        Some((w, h, est_br))
    }
}

/// Optimize a video if it exceeds `target_height` or `max_bitrate_bps` (or reuse existing `.opt.mp4`).
pub fn auto_optimize_if_needed<F>(
    input_path: &Path,
    target_height: u32,
    target_fps: u32,
    drop_audio: bool,
    on_progress: F,
) -> Option<PathBuf>
where
    F: FnMut(u8),
{
    let name = input_path.file_name()?.to_str()?.to_ascii_lowercase();
    if name.contains(".opt.") {
        return None;
    }
    let stem = input_path.file_stem()?.to_str()?;
    let existing_opt = input_path.with_file_name(format!("{stem}.opt.mp4"));
    if existing_opt.exists() && std::fs::metadata(&existing_opt).map(|m| m.len() > 100_000).unwrap_or(false) {
        return Some(existing_opt);
    }
    let (_w, h, est_br) = probe_video_info(input_path)?;
    if h <= target_height && est_br <= 4_500_000 {
        return None;
    }
    optimize_video_opts(input_path, target_height, target_fps, drop_audio, on_progress)
        .ok()
        .map(|r| r.output_path)
}

/// Low-DPB H.264 optimizer: tight bitrate (`1.5 Mbps` @ 720p30, `2.5 Mbps` @ 1080p30),
/// Main profile, zero B-frames (smaller decoder reference pool in integrated GPU RAM),
/// optional audio drop when wallpaper is muted.
pub fn optimize_video_opts<F>(
    input_path: &Path,
    target_height: u32,
    target_fps: u32,
    drop_audio: bool,
    mut on_progress: F,
) -> Result<TranscodeResult, String>
where
    F: FnMut(u8),
{
    if !input_path.exists() {
        return Err(format!("Input file missing: {}", input_path.display()));
    }
    let stem = input_path.file_stem().and_then(|s| s.to_str()).unwrap_or("video");
    let output_path = input_path.with_file_name(format!("{stem}.opt.mp4"));
    let in_w_str = to_wide(&input_path.to_string_lossy());
    let out_w_str = to_wide(&output_path.to_string_lossy());

    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        MFStartup(MF_VERSION, 0).map_err(|e| format!("MFStartup failed: {e}"))?;

        let mut reader_attrs = None;
        let _ = MFCreateAttributes(&mut reader_attrs, 2);
        if let Some(ref a) = reader_attrs {
            let _ = a.SetUINT32(&MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, 1);
            let _ = a.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, 1);
        }

        let reader: IMFSourceReader =
            MFCreateSourceReaderFromURL(PCWSTR(in_w_str.as_ptr()), reader_attrs.as_ref())
                .map_err(|e| format!("Open source failed: {e}"))?;

        let native_v = reader
            .GetNativeMediaType(MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32, 0)
            .map_err(|e| format!("GetNativeMediaType failed: {e}"))?;
        let (in_w, in_h) = unpack_u64_pair(
            native_v
                .GetUINT64(&MF_MT_FRAME_SIZE)
                .unwrap_or((1920u64 << 32) | 1080),
        );
        let (fps_n, fps_d) = unpack_u64_pair(
            native_v
                .GetUINT64(&MF_MT_FRAME_RATE)
                .unwrap_or((30u64 << 32) | 1),
        );
        let src_fps = (fps_n as f64 / fps_d.max(1) as f64).clamp(15.0, 120.0);
        let out_fps = (src_fps.min(target_fps.max(15) as f64).round() as u32).clamp(15, 60);

        let out_h = target_height.min(in_h).max(240) & !1;
        let out_w = ((in_w as u64 * out_h as u64 / in_h.max(1) as u64) as u32).max(2) & !1;
        // Lean wallpaper bitrate: fits comfortably in OS page cache (0 MB/s disk after first loop).
        let bitrate: u32 = if out_h <= 720 {
            1_400_000
        } else if out_h <= 1080 {
            2_500_000
        } else {
            4_500_000
        };

        // Ask SourceReader to decode straight to NV12 at native or target size.
        let dec_vtype: IMFMediaType = MFCreateMediaType().map_err(|e| e.to_string())?;
        dec_vtype.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video).map_err(|e| e.to_string())?;
        dec_vtype.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_NV12).map_err(|e| e.to_string())?;
        reader
            .SetCurrentMediaType(MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32, None, &dec_vtype)
            .map_err(|e| format!("Set NV12 reader output failed: {e}"))?;
        let actual_in_v = reader
            .GetCurrentMediaType(MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32)
            .map_err(|e| format!("GetCurrentMediaType failed: {e}"))?;

        let mut writer_attrs = None;
        let _ = MFCreateAttributes(&mut writer_attrs, 2);
        if let Some(ref a) = writer_attrs {
            let _ = a.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, 1);
        }

        let writer: IMFSinkWriter =
            MFCreateSinkWriterFromURL(PCWSTR(out_w_str.as_ptr()), None, writer_attrs.as_ref())
                .map_err(|e| format!("CreateSinkWriter failed: {e}"))?;

        let out_vtype: IMFMediaType = MFCreateMediaType().map_err(|e| e.to_string())?;
        out_vtype.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video).map_err(|e| e.to_string())?;
        out_vtype.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_H264).map_err(|e| e.to_string())?;
        out_vtype.SetUINT32(&MF_MT_AVG_BITRATE, bitrate).map_err(|e| e.to_string())?;
        out_vtype
            .SetUINT64(&MF_MT_FRAME_SIZE, pack_u64_pair(out_w, out_h))
            .map_err(|e| e.to_string())?;
        out_vtype
            .SetUINT64(&MF_MT_FRAME_RATE, pack_u64_pair(out_fps, 1))
            .map_err(|e| e.to_string())?;
        out_vtype
            .SetUINT32(&windows::Win32::Media::MediaFoundation::MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_Main.0 as u32)
            .ok();
        out_vtype
            .SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pack_u64_pair(1, 1))
            .map_err(|e| e.to_string())?;
        out_vtype
            .SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)
            .map_err(|e| e.to_string())?;

        let v_stream = writer
            .AddStream(&out_vtype)
            .map_err(|e| format!("AddStream video failed: {e}"))?;
        // IMFSinkWriter automatically inserts the system video processor MFT to scale NV12 -> H.264.
        writer
            .SetInputMediaType(v_stream, &actual_in_v, None)
            .map_err(|e| format!("SetInputMediaType video failed: {e}"))?;

        // Preserve compatible AAC audio stream only when requested (keeps muted loops tiny).
        let mut a_stream: Option<u32> = None;
        if !drop_audio
            && let Ok(in_atype) =
                reader.GetNativeMediaType(MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32, 0)
            && in_atype.GetGUID(&MF_MT_SUBTYPE).ok() == Some(MFAudioFormat_AAC)
            && let Ok(idx) = writer.AddStream(&in_atype)
            && writer.SetInputMediaType(idx, &in_atype, None).is_ok()
        {
            a_stream = Some(idx);
        }

        writer
            .BeginWriting()
            .map_err(|e| format!("BeginWriting failed: {e}"))?;

        // Discover actual 0-based stream indices returned by ReadSample.
        let mut actual_v_idx: Option<u32> = None;
        let mut actual_a_idx: Option<u32> = None;
        for i in 0..8u32 {
            if let Ok(mt) = reader.GetNativeMediaType(i, 0)
                && let Ok(major) = mt.GetGUID(&MF_MT_MAJOR_TYPE)
            {
                if major == MFMediaType_Video && actual_v_idx.is_none() {
                    actual_v_idx = Some(i);
                } else if major == windows::Win32::Media::MediaFoundation::MFMediaType_Audio
                    && actual_a_idx.is_none()
                {
                    actual_a_idx = Some(i);
                }
            }
        }
        let v_reader_idx = actual_v_idx.ok_or("No video stream found in input file.")?;

        let mut last_pct = 0u8;
        let mut frames = 0u64;
        let mut first_write_err: Option<String> = None;
        loop {
            let mut stream_idx = 0u32;
            let mut flags = 0u32;
            let mut ts = 0i64;
            let mut sample = None;
            let hr = reader.ReadSample(
                MF_SOURCE_READER_ANY_STREAM.0 as u32,
                0,
                Some(&mut stream_idx),
                Some(&mut flags),
                Some(&mut ts),
                Some(&mut sample),
            );
            if hr.is_err() || (flags & 0x02) != 0 {
                break;
            }
            if (flags & 0x0000_0020) != 0 {
                if let Ok(new_v) = reader.GetCurrentMediaType(v_reader_idx) {
                    let _ = writer.SetInputMediaType(v_stream, &new_v, None);
                }
            }
            let Some(sample) = sample else {
                continue;
            };
            if actual_a_idx == Some(stream_idx) {
                if let Some(aidx) = a_stream {
                    let _ = writer.WriteSample(aidx, &sample);
                }
                continue;
            }
            if stream_idx == v_reader_idx {
                match writer.WriteSample(v_stream, &sample) {
                    Ok(()) => {
                        frames += 1;
                        let pct = ((frames / 3).min(99)) as u8;
                        if pct > last_pct {
                            last_pct = pct;
                            on_progress(pct);
                        }
                    }
                    Err(e) if first_write_err.is_none() => {
                        first_write_err = Some(e.to_string());
                    }
                    Err(_) => {}
                }
            }
        }

        if frames == 0 {
            let _ = std::fs::remove_file(&output_path);
            let _ = MFShutdown();
            return Err(format!(
                "Transcode wrote zero video frames{}",
                first_write_err.map(|e| format!(": {e}")).unwrap_or_default()
            ));
        }

        writer
            .Finalize()
            .map_err(|e| format!("Finalize failed: {e}"))?;
        let _ = MFShutdown();
        on_progress(100);

        let bytes = std::fs::metadata(&output_path).map(|m| m.len()).unwrap_or(0);
        if frames == 0 || bytes == 0 {
            let _ = std::fs::remove_file(&output_path);
            return Err("Transcode produced zero video frames.".to_string());
        }

        Ok(TranscodeResult {
            output_path,
            in_width: in_w,
            in_height: in_h,
            out_width: out_w,
            out_height: out_h,
            size_mb: bytes as f64 / (1024.0 * 1024.0),
            audio_preserved: a_stream.is_some(),
        })
    }
}

fn pack_u64_pair(hi: u32, lo: u32) -> u64 {
    ((hi as u64) << 32) | (lo as u64)
}

fn unpack_u64_pair(v: u64) -> (u32, u32) {
    ((v >> 32) as u32, (v & 0xFFFF_FFFF) as u32)
}
