use flash_r_common::config::QualityProfile;
use flash_r_common::media_types::VIDEO_EXTENSIONS;
use flash_r_common::to_wide;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_ContainerFormatPng, GUID_WICPixelFormat32bppBGRA,
    IWICImagingFactory, WICBitmapCacheOnDemand, WICBitmapEncoderNoCache,
};
use windows::Win32::Media::MediaFoundation::{
    IMFMediaType, IMFSinkWriter, IMFSourceReader, MF_MT_AVG_BITRATE, MF_MT_DEFAULT_STRIDE,
    MF_MT_FRAME_RATE, MF_MT_FRAME_SIZE, MF_MT_INTERLACE_MODE, MF_MT_MAJOR_TYPE,
    MF_MT_MPEG2_PROFILE, MF_MT_PIXEL_ASPECT_RATIO, MF_MT_SUBTYPE,
    MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, MF_SOURCE_READER_ANY_STREAM,
    MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, MF_SOURCE_READER_FIRST_AUDIO_STREAM,
    MF_SOURCE_READER_FIRST_VIDEO_STREAM, MF_VERSION, MFAudioFormat_AAC, MFCreateAttributes,
    MFCreateMediaType, MFCreateSinkWriterFromURL, MFCreateSourceReaderFromURL,
    MFMediaType_Audio, MFMediaType_Video, MFShutdown, MFStartup, MFVideoFormat_H264,
    MFVideoFormat_NV12, MFVideoFormat_RGB32, MFVideoInterlace_Progressive,
    eAVEncH264VProfile_High, eAVEncH264VProfile_Main,
};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
};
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

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct OptMeta {
    pub profile: String,
    pub height: u32,
    pub fps: u32,
    pub bitrate: u32,
    pub source_size: u64,
}

/// Resolve `.opt.mp4` or `.poster.png` back to its untouched original source video if present.
pub fn find_original_source(path: &Path) -> PathBuf {
    let fname = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    let lower = fname.to_ascii_lowercase();
    let base_stem = if let Some(idx) = lower.find(".opt.") {
        &fname[..idx]
    } else if let Some(idx) = lower.find(".poster.") {
        &fname[..idx]
    } else {
        return path.to_path_buf();
    };
    if let Some(parent) = path.parent() {
        for ext in VIDEO_EXTENSIONS {
            let cand = parent.join(format!("{base_stem}.{ext}"));
            if cand.exists() {
                return cand;
            }
        }
    }
    path.to_path_buf()
}

pub fn opt_paths_for(source: &Path) -> (PathBuf, PathBuf, PathBuf) {
    let stem = source.file_stem().and_then(|s| s.to_str()).unwrap_or("video");
    let opt_mp4 = source.with_file_name(format!("{stem}.opt.mp4"));
    let opt_meta = source.with_file_name(format!("{stem}.opt.meta.json"));
    let poster_png = source.with_file_name(format!("{stem}.poster.png"));
    (opt_mp4, opt_meta, poster_png)
}

pub fn opt_temp_path_for(source: &Path) -> PathBuf {
    let stem = source.file_stem().and_then(|s| s.to_str()).unwrap_or("video");
    source.with_file_name(format!("{stem}.opt.tmp.mp4"))
}

fn replace_opt_file(tmp_path: &Path, output_path: &Path) -> Result<(), String> {
    if std::fs::rename(tmp_path, output_path).is_ok() {
        return Ok(());
    }
    // Active video helper holds a read handle without FILE_SHARE_DELETE on Windows.
    if flash_r_common::ipc::is_engine_running() {
        let _ = flash_r_common::ipc::stop_engine();
    }
    let mut last_err = String::new();
    for _ in 0..15 {
        if std::fs::rename(tmp_path, output_path).is_ok() {
            return Ok(());
        }
        let _ = std::fs::remove_file(output_path);
        match std::fs::rename(tmp_path, output_path) {
            Ok(()) => return Ok(()),
            Err(e) => {
                last_err = e.to_string();
                std::thread::sleep(std::time::Duration::from_millis(150));
            }
        }
    }
    let _ = std::fs::remove_file(tmp_path);
    Err(format!(
        "Failed to replace {} with transcoded file: {last_err}",
        output_path.display()
    ))
}

pub fn meta_matches_profile(meta: &OptMeta, profile: QualityProfile, source_size: u64) -> bool {
    meta.profile == profile.id()
        && meta.height == profile.target_height()
        && meta.fps == profile.target_fps()
        && meta.bitrate == profile.encode_bitrate()
        && meta.source_size == source_size
}

/// Probe `(width, height, estimated_bitrate_bps)` quickly using Media Foundation.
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
        // Read duration (100ns units) if available for accurate bitrate estimation.
        let est_br = if avg_br > 0 {
            avg_br
        } else {
            let dur_sec = if let Ok(var) = reader.GetPresentationAttribute(
                windows::Win32::Media::MediaFoundation::MF_SOURCE_READER_MEDIASOURCE.0 as u32,
                &windows::Win32::Media::MediaFoundation::MF_PD_DURATION,
            ) {
                let ticks = i64::try_from(&var).unwrap_or(0);
                (ticks as f64 / 10_000_000.0).max(1.0)
            } else {
                15.0
            };
            ((file_len as f64 * 8.0) / dur_sec) as u64
        };
        let _ = MFShutdown();
        Some((w, h, est_br))
    }
}

/// Unified profile resolver:
/// - `Original` -> untouched source file
/// - `Static` -> extracts crisp native PNG poster (`<stem>.poster.png`)
/// - Video profiles -> plays source untouched if within height & passthrough bitrate;
///   otherwise reuses valid `<stem>.opt.mp4` matching `<stem>.opt.meta.json`, or overwrites it cleanly.
pub fn resolve_media_for_profile<F>(
    input_path: &Path,
    profile: QualityProfile,
    drop_audio: bool,
    on_progress: F,
) -> PathBuf
where
    F: FnMut(u8),
{
    let fallback = find_original_source(input_path);
    resolve_media_for_profile_checked(input_path, profile, drop_audio, on_progress)
        .unwrap_or(fallback)
}

pub fn resolve_media_for_profile_checked<F>(
    input_path: &Path,
    profile: QualityProfile,
    drop_audio: bool,
    on_progress: F,
) -> Result<PathBuf, String>
where
    F: FnMut(u8),
{
    let source = find_original_source(input_path);
    if profile == QualityProfile::Original {
        return Ok(source);
    }

    let (opt_mp4, opt_meta, poster_png) = opt_paths_for(&source);
    let source_size = std::fs::metadata(&source).map(|m| m.len()).unwrap_or(0);

    if profile == QualityProfile::Static {
        if poster_png.exists() && std::fs::metadata(&poster_png).map(|m| m.len() > 10_000).unwrap_or(false) {
            return Ok(poster_png);
        }
        extract_poster_png(&source, &poster_png)?;
        return Ok(poster_png);
    }

    // Check if source already satisfies the profile without wasting quality on re-encoding.
    if let Some((_w, h, est_br)) = probe_video_info(&source)
        && h <= profile.target_height()
        && est_br <= profile.passthrough_max_bitrate()
    {
        return Ok(source);
    }

    // Reuse existing single-file `.opt.mp4` only if its metadata matches the exact requested profile.
    if opt_mp4.exists()
        && opt_meta.exists()
        && let Ok(raw) = std::fs::read_to_string(&opt_meta)
        && let Ok(meta) = serde_json::from_str::<OptMeta>(&raw)
        && meta_matches_profile(&meta, profile, source_size)
    {
        return Ok(opt_mp4);
    }

    let res = optimize_video_for_profile(&source, profile, drop_audio, on_progress)?;
    let meta = OptMeta {
        profile: profile.id().to_string(),
        height: profile.target_height(),
        fps: profile.target_fps(),
        bitrate: profile.encode_bitrate(),
        source_size,
    };
    if let Ok(json) = serde_json::to_vec_pretty(&meta) {
        let _ = std::fs::write(&opt_meta, json);
    }
    Ok(res.output_path)
}

pub fn optimize_video<F>(
    input_path: &Path,
    target_height: u32,
    on_progress: F,
) -> Result<TranscodeResult, String>
where
    F: FnMut(u8),
{
    let profile = if target_height <= 360 {
        QualityProfile::P360F25
    } else if target_height <= 480 {
        QualityProfile::P480F25
    } else if target_height <= 720 {
        QualityProfile::P720F30
    } else if target_height <= 1080 {
        QualityProfile::P1080F30
    } else if target_height <= 1440 {
        QualityProfile::P2kF30
    } else {
        QualityProfile::P4kF30
    };
    let source = find_original_source(input_path);
    let (_opt_mp4, opt_meta, _) = opt_paths_for(&source);
    let source_size = std::fs::metadata(&source).map(|m| m.len()).unwrap_or(0);
    let res = optimize_video_for_profile(&source, profile, false, on_progress)?;
    let meta = OptMeta {
        profile: profile.id().to_string(),
        height: profile.target_height(),
        fps: profile.target_fps(),
        bitrate: profile.encode_bitrate(),
        source_size,
    };
    if let Ok(json) = serde_json::to_vec_pretty(&meta) {
        let _ = std::fs::write(&opt_meta, json);
    }
    Ok(res)
}

pub fn optimize_video_for_profile<F>(
    input_path: &Path,
    profile: QualityProfile,
    drop_audio: bool,
    mut on_progress: F,
) -> Result<TranscodeResult, String>
where
    F: FnMut(u8),
{
    let source = find_original_source(input_path);
    if !source.exists() {
        return Err(format!("Input file missing: {}", source.display()));
    }
    let target_height = profile.target_height().max(360);
    let target_fps = profile.target_fps();
    let bitrate = profile.encode_bitrate().max(800_000);
    let use_high = profile.use_high_h264();

    let (output_path, _, _) = opt_paths_for(&source);
    let tmp_path = opt_temp_path_for(&source);
    let _ = std::fs::remove_file(&tmp_path);
    let in_w_str = to_wide(&source.to_string_lossy());
    let out_w_str = to_wide(&tmp_path.to_string_lossy());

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
        let out_fps = (src_fps.min(target_fps as f64).round() as u32).clamp(15, 60);

        let out_h = target_height.min(in_h).max(240) & !1;
        let out_w = ((in_w as u64 * out_h as u64 / in_h.max(1) as u64) as u32).max(2) & !1;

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
        let h264_prof = if use_high {
            eAVEncH264VProfile_High.0 as u32
        } else {
            eAVEncH264VProfile_Main.0 as u32
        };
        let _ = out_vtype.SetUINT32(&MF_MT_MPEG2_PROFILE, h264_prof);
        out_vtype
            .SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pack_u64_pair(1, 1))
            .map_err(|e| e.to_string())?;
        out_vtype
            .SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)
            .map_err(|e| e.to_string())?;

        let v_stream = writer
            .AddStream(&out_vtype)
            .map_err(|e| format!("AddStream video failed: {e}"))?;
        writer
            .SetInputMediaType(v_stream, &actual_in_v, None)
            .map_err(|e| format!("SetInputMediaType video failed: {e}"))?;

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

        let mut actual_v_idx: Option<u32> = None;
        let mut actual_a_idx: Option<u32> = None;
        for i in 0..8u32 {
            if let Ok(mt) = reader.GetNativeMediaType(i, 0)
                && let Ok(major) = mt.GetGUID(&MF_MT_MAJOR_TYPE)
            {
                if major == MFMediaType_Video && actual_v_idx.is_none() {
                    actual_v_idx = Some(i);
                } else if major == MFMediaType_Audio && actual_a_idx.is_none() {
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
            if (flags & 0x0000_0020) != 0
                && let Ok(new_v) = reader.GetCurrentMediaType(v_reader_idx)
            {
                let _ = writer.SetInputMediaType(v_stream, &new_v, None);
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
            let _ = std::fs::remove_file(&tmp_path);
            let _ = MFShutdown();
            return Err(format!(
                "Transcode wrote zero video frames{}",
                first_write_err.map(|e| format!(": {e}")).unwrap_or_default()
            ));
        }

        if let Err(e) = writer.Finalize() {
            let _ = std::fs::remove_file(&tmp_path);
            let _ = MFShutdown();
            return Err(format!("Finalize failed: {e}"));
        }
        drop(writer);
        drop(reader);
        let _ = MFShutdown();
        on_progress(100);

        let bytes = std::fs::metadata(&tmp_path).map(|m| m.len()).unwrap_or(0);
        if bytes == 0 {
            let _ = std::fs::remove_file(&tmp_path);
            return Err("Transcode produced empty file.".to_string());
        }
        replace_opt_file(&tmp_path, &output_path)?;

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

/// Extract a crisp native-resolution static PNG poster frame from a video for the `static` profile.
pub fn extract_poster_png(input_path: &Path, output_png: &Path) -> Result<(), String> {
    let in_w = to_wide(&input_path.to_string_lossy());
    let out_w = to_wide(&output_png.to_string_lossy());
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        MFStartup(MF_VERSION, 0).map_err(|e| e.to_string())?;

        let mut reader_attrs = None;
        let _ = MFCreateAttributes(&mut reader_attrs, 1);
        if let Some(ref a) = reader_attrs {
            let _ = a.SetUINT32(&MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, 1);
        }
        let reader: IMFSourceReader = MFCreateSourceReaderFromURL(PCWSTR(in_w.as_ptr()), reader_attrs.as_ref())
            .map_err(|e| format!("Poster open failed: {e}"))?;
        let rgb: IMFMediaType = MFCreateMediaType().map_err(|e| e.to_string())?;
        rgb.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video).map_err(|e| e.to_string())?;
        rgb.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32).map_err(|e| e.to_string())?;
        reader
            .SetCurrentMediaType(MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32, None, &rgb)
            .map_err(|e| e.to_string())?;
        let cur = reader
            .GetCurrentMediaType(MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32)
            .map_err(|e| e.to_string())?;
        let (w, h) = unpack_u64_pair(cur.GetUINT64(&MF_MT_FRAME_SIZE).unwrap_or((1920u64 << 32) | 1080));
        let raw_stride = cur.GetUINT32(&MF_MT_DEFAULT_STRIDE).unwrap_or(w * 4) as i32;
        let bottom_up = raw_stride < 0;
        let src_stride = raw_stride.unsigned_abs().max(w * 4) as usize;

        let mut flags = 0u32;
        let mut sample = None;
        reader
            .ReadSample(
                MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32,
                0,
                None,
                Some(&mut flags),
                None,
                Some(&mut sample),
            )
            .map_err(|e| e.to_string())?;
        let sample = sample.ok_or("No frame read for poster")?;
        let buf = sample.ConvertToContiguousBuffer().map_err(|e| e.to_string())?;
        let mut ptr = std::ptr::null_mut();
        let mut len = 0u32;
        buf.Lock(&mut ptr, None, Some(&mut len)).map_err(|e| e.to_string())?;
        let raw = std::slice::from_raw_parts(ptr, len as usize);

        let dst_stride = (w * 4) as usize;
        let mut topdown = vec![0u8; dst_stride * (h as usize)];
        for y in 0..(h as usize) {
            let sy = if bottom_up { (h as usize) - 1 - y } else { y };
            let si = sy * src_stride;
            let di = y * dst_stride;
            if si + dst_stride <= raw.len() {
                topdown[di..di + dst_stride].copy_from_slice(&raw[si..si + dst_stride]);
                // Force opaque alpha so PNG displays cleanly as desktop wallpaper.
                for px in topdown[di..di + dst_stride].chunks_exact_mut(4) {
                    px[3] = 255;
                }
            }
        }
        let _ = buf.Unlock();
        let _ = MFShutdown();

        // Save PNG via WIC.
        let factory: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)
                .map_err(|e| e.to_string())?;
        let bitmap = factory
            .CreateBitmapFromMemory(w, h, &GUID_WICPixelFormat32bppBGRA, dst_stride as u32, &topdown)
            .map_err(|e| e.to_string())?;
        let _ = std::fs::remove_file(output_png);
        let stream = factory.CreateStream().map_err(|e| e.to_string())?;
        stream
            .InitializeFromFilename(PCWSTR(out_w.as_ptr()), 0x4000_0000 /* GENERIC_WRITE */)
            .map_err(|e| e.to_string())?;
        let encoder = factory
            .CreateEncoder(&GUID_ContainerFormatPng, std::ptr::null())
            .map_err(|e| e.to_string())?;
        encoder.Initialize(&stream, WICBitmapEncoderNoCache).map_err(|e| e.to_string())?;
        let mut frame = None;
        encoder.CreateNewFrame(&mut frame, &mut None).map_err(|e| e.to_string())?;
        let frame = frame.ok_or("WIC frame null")?;
        frame.Initialize(None).map_err(|e| e.to_string())?;
        frame.SetSize(w, h).map_err(|e| e.to_string())?;
        let mut fmt = GUID_WICPixelFormat32bppBGRA;
        frame.SetPixelFormat(&mut fmt).map_err(|e| e.to_string())?;
        frame.WriteSource(&bitmap, std::ptr::null()).map_err(|e| e.to_string())?;
        frame.Commit().map_err(|e| e.to_string())?;
        encoder.Commit().map_err(|e| e.to_string())?;
        let _ = WICBitmapCacheOnDemand;
        Ok(())
    }
}

fn pack_u64_pair(hi: u32, lo: u32) -> u64 {
    ((hi as u64) << 32) | (lo as u64)
}

fn unpack_u64_pair(v: u64) -> (u32, u32) {
    ((v >> 32) as u32, (v & 0xFFFF_FFFF) as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn meta_detects_profile_switch_stale_cache() {
        let meta = OptMeta {
            profile: "480p25".to_string(),
            height: 480,
            fps: 25,
            bitrate: 1_500_000,
            source_size: 25_000_000,
        };
        assert!(meta_matches_profile(&meta, QualityProfile::P480F25, 25_000_000));
        assert!(!meta_matches_profile(&meta, QualityProfile::P1080F30, 25_000_000));
        assert!(!meta_matches_profile(&meta, QualityProfile::P480F25, 99));
    }

    #[test]
    fn find_original_resolves_opt_and_poster() {
        let dir = std::env::temp_dir().join(format!("flash_r_orig_test_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let orig = dir.join("dragon.mp4");
        let opt = dir.join("dragon.opt.mp4");
        let poster = dir.join("dragon.poster.png");
        std::fs::write(&orig, b"orig").unwrap();
        std::fs::write(&opt, b"opt").unwrap();
        std::fs::write(&poster, b"png").unwrap();
        assert_eq!(find_original_source(&opt), orig);
        assert_eq!(find_original_source(&poster), orig);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn temp_opt_path_preserves_mp4_extension_and_replaces() {
        let dir = std::env::temp_dir().join(format!("flash_r_tmp_test_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join("scene.mp4");
        let (out, _, _) = opt_paths_for(&src);
        let tmp = opt_temp_path_for(&src);
        assert!(tmp.to_string_lossy().ends_with(".opt.tmp.mp4"));
        std::fs::write(&out, b"old").unwrap();
        std::fs::write(&tmp, b"new-transcode").unwrap();
        replace_opt_file(&tmp, &out).unwrap();
        assert_eq!(std::fs::read(&out).unwrap(), b"new-transcode");
        assert!(!tmp.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
