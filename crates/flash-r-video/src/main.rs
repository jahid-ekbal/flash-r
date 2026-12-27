#![windows_subsystem = "windows"]

use flash_r_common::media_types::{ScalingMode, compute_draw_rect, parse_hex_color};
use flash_r_common::to_wide;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{CloseHandle, HANDLE, HMODULE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP, D3D_FEATURE_LEVEL_10_0,
    D3D_FEATURE_LEVEL_10_1, D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_11_1,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_DECODER, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
    D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, D3D11_VIDEO_COLOR,
    D3D11_VIDEO_COLOR_0, D3D11_VIDEO_COLOR_RGBA, D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
    D3D11_VIDEO_PROCESSOR_CONTENT_DESC, D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC,
    D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0, D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC,
    D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0, D3D11_VIDEO_PROCESSOR_STREAM,
    D3D11_VIDEO_USAGE_PLAYBACK_NORMAL, D3D11_VPIV_DIMENSION_TEXTURE2D,
    D3D11_VPOV_DIMENSION_TEXTURE2D, D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext,
    ID3D11Multithread, ID3D11Texture2D, ID3D11VideoContext, ID3D11VideoDevice,
    ID3D11VideoProcessor, ID3D11VideoProcessorEnumerator,
};
use windows::Win32::Graphics::DirectComposition::{
    DCompositionCreateDevice, IDCompositionDevice, IDCompositionTarget, IDCompositionVisual,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_ALPHA_MODE_IGNORE, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_NV12, DXGI_RATIONAL,
    DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    DXGI_PRESENT, DXGI_SCALING_STRETCH, DXGI_SWAP_CHAIN_DESC1,
    DXGI_SWAP_CHAIN_FLAG_FRAME_LATENCY_WAITABLE_OBJECT, DXGI_SWAP_EFFECT_DISCARD,
    DXGI_SWAP_EFFECT_FLIP_DISCARD, DXGI_USAGE_RENDER_TARGET_OUTPUT, IDXGIDevice, IDXGIFactory2,
    IDXGISwapChain1, IDXGISwapChain2,
};
use windows::Win32::Graphics::Gdi::ScreenToClient;
use windows::Win32::Media::MediaFoundation::{
    IMFDXGIBuffer, IMFMediaType, IMFSample, IMFSourceReader, MF_LOW_LATENCY, MF_MT_FRAME_RATE,
    MF_MT_FRAME_SIZE, MF_MT_MAJOR_TYPE, MF_MT_SUBTYPE, MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS,
    MF_SOURCE_READER_D3D_MANAGER, MF_SOURCE_READER_FIRST_VIDEO_STREAM, MF_VERSION,
    MFCreateAttributes, MFCreateDXGIDeviceManager, MFCreateMediaType, MFCreateSourceReaderFromURL,
    MFMediaType_Video, MFShutdown, MFStartup, MFVideoFormat_NV12,
};
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Memory::{GetProcessHeap, HEAP_FLAGS, HeapCompact};
use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
use windows::Win32::System::Threading::{
    GetCurrentProcess, OpenEventW, OpenProcess, PROCESS_SYNCHRONIZE,
    SYNCHRONIZATION_ACCESS_RIGHTS, SetProcessWorkingSetSize, WaitForSingleObject,
};
use windows::Win32::UI::HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, HTTRANSPARENT, HWND_BOTTOM, MSG, PM_REMOVE,
    PeekMessageW, RegisterClassW, SWP_NOACTIVATE, SWP_SHOWWINDOW, SetWindowPos, TranslateMessage,
    DispatchMessageW, WNDCLASSW, WS_CHILD, WS_CLIPCHILDREN, WS_CLIPSIBLINGS, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_VISIBLE,
};
use windows::core::{GUID, Interface, PCWSTR};

struct Args {
    parent_hwnd: usize,
    parent_pid: u32,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    path: String,
    scaling: ScalingMode,
    bg_hex: String,
    target_fps: u32,
    speed: f64,
    resume_pts: f64,
    stop_event: String,
    pts_file: String,
}

fn parse_args() -> Option<Args> {
    let raw: Vec<String> = std::env::args().skip(1).collect();
    let get = |flag: &str| -> Option<String> {
        raw.windows(2).find(|w| w[0] == flag).map(|w| w[1].clone())
    };
    Some(Args {
        parent_hwnd: get("--parent")?.parse().ok()?,
        parent_pid: get("--parent-pid")?.parse().ok()?,
        x: get("--x").and_then(|v| v.parse().ok()).unwrap_or(0),
        y: get("--y").and_then(|v| v.parse().ok()).unwrap_or(0),
        w: get("--w").and_then(|v| v.parse().ok()).unwrap_or(1920).max(1),
        h: get("--h").and_then(|v| v.parse().ok()).unwrap_or(1080).max(1),
        path: get("--path")?,
        scaling: get("--scaling").and_then(|s| ScalingMode::parse(&s)).unwrap_or(ScalingMode::Cover),
        bg_hex: get("--bg").unwrap_or_else(|| "#000000".to_string()),
        target_fps: get("--fps").and_then(|v| v.parse().ok()).unwrap_or(30).clamp(15, 120),
        speed: get("--speed").and_then(|v| v.parse::<f64>().ok()).unwrap_or(1.0).clamp(0.25, 4.0),
        resume_pts: get("--resume-pts").and_then(|v| v.parse::<f64>().ok()).unwrap_or(0.0).max(0.0),
        stop_event: get("--stop-event")?,
        pts_file: get("--pts-file")?,
    })
}

unsafe extern "system" fn pane_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    const WM_NCHITTEST: u32 = 0x0084;
    if msg == WM_NCHITTEST {
        return LRESULT(HTTRANSPARENT as isize);
    }
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

fn create_video_pane(parent_hwnd: HWND, x: i32, y: i32, w: i32, h: i32) -> Option<HWND> {
    let cls = to_wide("FlashR_VideoPane");
    let title = to_wide("Flash-R Video");
    unsafe {
        let hinst = GetModuleHandleW(None).unwrap_or_default();
        let wc = WNDCLASSW {
            lpfnWndProc: Some(pane_proc),
            hInstance: hinst.into(),
            lpszClassName: PCWSTR(cls.as_ptr()),
            ..Default::default()
        };
        let _ = RegisterClassW(&wc);

        let mut pt = POINT { x, y };
        let _ = ScreenToClient(parent_hwnd, &mut pt);
        let hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            PCWSTR(cls.as_ptr()),
            PCWSTR(title.as_ptr()),
            WS_CHILD | WS_VISIBLE | WS_CLIPSIBLINGS | WS_CLIPCHILDREN,
            pt.x,
            pt.y,
            w,
            h,
            Some(parent_hwnd),
            None,
            Some(hinst.into()),
            None,
        )
        .ok()?;
        let _ = SetWindowPos(hwnd, Some(HWND_BOTTOM), pt.x, pt.y, w, h, SWP_NOACTIVATE | SWP_SHOWWINDOW);
        Some(hwnd)
    }
}

fn write_pts(pts_file: &str, pts_sec: f64) {
    let _ = std::fs::write(pts_file, format!("{pts_sec:.3}"));
}

fn main() {
    let Some(args) = parse_args() else {
        return;
    };

    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }

    let stop_w = to_wide(&args.stop_event);
    let stop_evt = unsafe {
        OpenEventW(SYNCHRONIZATION_ACCESS_RIGHTS(0x0010_0000), false, PCWSTR(stop_w.as_ptr())).ok()
    };
    let parent_proc = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, false, args.parent_pid).ok() };

    let should_stop = || -> bool {
        if let Some(h) = stop_evt
            && unsafe { WaitForSingleObject(h, 0).0 == 0 }
        {
            return true;
        }
        if let Some(p) = parent_proc
            && unsafe { WaitForSingleObject(p, 0).0 == 0 }
        {
            return true;
        }
        false
    };

    let parent_hwnd = HWND(args.parent_hwnd as *mut core::ffi::c_void);
    let Some(hwnd) = create_video_pane(parent_hwnd, args.x, args.y, args.w, args.h) else {
        return;
    };

    let final_pts = run_direct_reader(&args, hwnd, &should_stop).unwrap_or(args.resume_pts);
    write_pts(&args.pts_file, final_pts);

    unsafe {
        let _ = DestroyWindow(hwnd);
        if let Some(h) = stop_evt {
            let _ = CloseHandle(h);
        }
        if let Some(p) = parent_proc {
            let _ = CloseHandle(p);
        }
        CoUninitialize();
    }
}

/// Direct `IMFSourceReader` -> Hardware NV12 `ID3D11Texture2D` -> `ID3D11VideoProcessorBlt` -> Flip SwapChain.
/// Completely eliminates `MFMediaEngine.dll`, `Windows.Media.dll`, and WinRT media buffering!
fn run_direct_reader<F: Fn() -> bool>(
    args: &Args,
    hwnd: HWND,
    should_stop: &F,
) -> Result<f64, String> {
    unsafe {
        MFStartup(MF_VERSION, 0).map_err(|e| format!("MFStartup: {e}"))?;

        let (device, context, dxgi_mgr, _reset_tok) = init_d3d11_and_dxgi()?;
        let (swapchain, wait_h, _dcomp_keepalive, nv12_sc) =
            create_swapchain_prefer_nv12(&device, hwnd, args.w as u32, args.h as u32)?;

        let mut attrs = None;
        MFCreateAttributes(&mut attrs, 4).map_err(|e| e.to_string())?;
        let attrs = attrs.ok_or("MF attributes null")?;
        let _ = attrs.SetUnknown(&MF_SOURCE_READER_D3D_MANAGER, &dxgi_mgr);
        let _ = attrs.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, 1);
        let _ = attrs.SetUINT32(&MF_LOW_LATENCY, 1);

        let clean_path = args.path.strip_prefix("\\\\?\\").unwrap_or(&args.path);
        let path_w = to_wide(clean_path);
        let reader: IMFSourceReader =
            MFCreateSourceReaderFromURL(PCWSTR(path_w.as_ptr()), Some(&attrs))
                .map_err(|e| format!("MFCreateSourceReaderFromURL: {e}"))?;

        // Force direct hardware NV12 output (1.5 bytes/px — 2.7× smaller than BGRA!).
        let nv12: IMFMediaType = MFCreateMediaType().map_err(|e| e.to_string())?;
        nv12.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video).map_err(|e| e.to_string())?;
        nv12.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_NV12).map_err(|e| e.to_string())?;
        reader
            .SetCurrentMediaType(MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32, None, &nv12)
            .map_err(|e| format!("Set NV12 failed: {e}"))?;

        let cur = reader
            .GetCurrentMediaType(MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32)
            .map_err(|e| e.to_string())?;
        let (src_w, src_h) = unpack_u64(cur.GetUINT64(&MF_MT_FRAME_SIZE).unwrap_or((1920u64 << 32) | 1080));
        let (fps_n, fps_d) = unpack_u64(cur.GetUINT64(&MF_MT_FRAME_RATE).unwrap_or((30u64 << 32) | 1));
        let src_fps = (fps_n as f64 / fps_d.max(1) as f64).clamp(15.0, 120.0);
        let effective_fps = src_fps.min(args.target_fps as f64) * args.speed;
        let frame_interval = Duration::from_secs_f64((1.0 / effective_fps.max(1.0)).clamp(0.008, 0.25));

        if args.resume_pts > 0.2 {
            let pos_100ns = (args.resume_pts * 10_000_000.0) as i64;
            let pv = PROPVARIANT::from(pos_100ns);
            let _ = reader.SetCurrentPosition(&GUID::zeroed(), &pv);
        }

        let vdev: ID3D11VideoDevice = device.cast().map_err(|e| format!("ID3D11VideoDevice: {e}"))?;
        let vctx: ID3D11VideoContext = context.cast().map_err(|e| format!("ID3D11VideoContext: {e}"))?;

        let vp_desc = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
            InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
            InputFrameRate: DXGI_RATIONAL {
                Numerator: fps_n.max(1),
                Denominator: fps_d.max(1),
            },
            InputWidth: src_w.max(1),
            InputHeight: src_h.max(1),
            OutputFrameRate: DXGI_RATIONAL {
                Numerator: args.target_fps.max(15),
                Denominator: 1,
            },
            OutputWidth: args.w as u32,
            OutputHeight: args.h as u32,
            Usage: D3D11_VIDEO_USAGE_PLAYBACK_NORMAL,
        };
        let vp_enum: ID3D11VideoProcessorEnumerator = vdev
            .CreateVideoProcessorEnumerator(&vp_desc)
            .map_err(|e| format!("CreateVideoProcessorEnumerator: {e}"))?;
        let vp: ID3D11VideoProcessor = vdev
            .CreateVideoProcessor(&vp_enum, 0)
            .map_err(|e| format!("CreateVideoProcessor: {e}"))?;

        let draw = compute_draw_rect(src_w, src_h, args.w, args.h, args.scaling);
        let src_rect = RECT {
            left: 0,
            top: 0,
            right: src_w as i32,
            bottom: src_h as i32,
        };
        let dst_rect = RECT {
            left: draw.left,
            top: draw.top,
            right: draw.right,
            bottom: draw.bottom,
        };
        let full_rect = RECT {
            left: 0,
            top: 0,
            right: args.w,
            bottom: args.h,
        };
        let (br, bg, bb) = parse_hex_color(&args.bg_hex);
        let bg_color = D3D11_VIDEO_COLOR {
            Anonymous: D3D11_VIDEO_COLOR_0 {
                RGBA: D3D11_VIDEO_COLOR_RGBA {
                    R: br as f32 / 255.0,
                    G: bg as f32 / 255.0,
                    B: bb as f32 / 255.0,
                    A: 1.0,
                },
            },
        };
        vctx.VideoProcessorSetStreamSourceRect(&vp, 0, true, Some(&src_rect));
        vctx.VideoProcessorSetStreamDestRect(&vp, 0, true, Some(&dst_rect));
        vctx.VideoProcessorSetOutputTargetRect(&vp, true, Some(&full_rect));
        vctx.VideoProcessorSetOutputBackgroundColor(&vp, false, &bg_color);

        let backbuf: ID3D11Texture2D = swapchain.GetBuffer(0).map_err(|e| e.to_string())?;
        let out_view_desc = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
            ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
            Anonymous: D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0 {
                Texture2D: windows::Win32::Graphics::Direct3D11::D3D11_TEX2D_VPOV { MipSlice: 0 },
            },
        };
        let mut out_view = None;
        let (swapchain, wait_h, _dcomp_keepalive, backbuf, out_view) = if vdev
            .CreateVideoProcessorOutputView(&backbuf, &vp_enum, &out_view_desc, Some(&mut out_view))
            .is_ok()
            && let Some(ov) = out_view
        {
            (swapchain, wait_h, _dcomp_keepalive, backbuf, ov)
        } else if nv12_sc {
            // Driver declined NV12 VPOV -> fall back cleanly to proven BGRA flip swapchain.
            drop(backbuf);
            drop(swapchain);
            drop(_dcomp_keepalive);
            if let Some(h) = wait_h {
                let _ = CloseHandle(h);
            }
            let (bgra_sc, bgra_wait) = create_swapchain_bgra(&device, hwnd, args.w as u32, args.h as u32)?;
            let bgra_bb: ID3D11Texture2D = bgra_sc.GetBuffer(0).map_err(|e| e.to_string())?;
            let mut bgra_ov = None;
            vdev.CreateVideoProcessorOutputView(&bgra_bb, &vp_enum, &out_view_desc, Some(&mut bgra_ov))
                .map_err(|e| format!("CreateVideoProcessorOutputView BGRA fallback: {e}"))?;
            (bgra_sc, bgra_wait, None, bgra_bb, bgra_ov.ok_or("bgra out_view null")?)
        } else {
            return Err("CreateVideoProcessorOutputView failed".to_string());
        };
        let _ = backbuf;

        // Reusable CPU->GPU fallback NV12 texture if a frame lacks IMFDXGIBuffer.
        let mut fallback_tex: Option<ID3D11Texture2D> = None;
        let mut last_pts_sec = args.resume_pts;
        let mut clock_start = Instant::now();
        let mut pts_start = args.resume_pts;
        let mut last_present = Instant::now() - Duration::from_secs(1);
        let mut last_trim = Instant::now();
        let mut trimmed_once = false;
        let mut msg = MSG::default();

        while !should_stop() {
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }

            let mut flags = 0u32;
            let mut ts = 0i64;
            let mut sample: Option<IMFSample> = None;
            let hr = reader.ReadSample(
                MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32,
                0,
                None,
                Some(&mut flags),
                Some(&mut ts),
                Some(&mut sample),
            );
            if hr.is_err() {
                std::thread::sleep(Duration::from_millis(30));
                continue;
            }
            if (flags & 0x02) != 0 {
                // End of stream: loop seamlessly to 0s without recreating decoder!
                let zero = PROPVARIANT::from(0i64);
                let _ = reader.SetCurrentPosition(&GUID::zeroed(), &zero);
                last_pts_sec = 0.0;
                pts_start = 0.0;
                clock_start = Instant::now();
                continue;
            }
            let Some(sample) = sample else {
                continue;
            };
            last_pts_sec = (ts.max(0) as f64) / 10_000_000.0;

            // Real-time PTS pacing + target FPS cap (WaitForSingleObject alone returns immediately on 60/144Hz!).
            let media_elapsed = ((last_pts_sec - pts_start) / args.speed.max(0.25)).max(0.0);
            let wall_elapsed = clock_start.elapsed().as_secs_f64();
            if media_elapsed > wall_elapsed {
                let sleep_s = (media_elapsed - wall_elapsed).min(0.25);
                std::thread::sleep(Duration::from_secs_f64(sleep_s));
            }
            let since_present = last_present.elapsed();
            if since_present < frame_interval {
                // Drop excess frame cleanly when source FPS exceeds target FPS cap.
                continue;
            }
            if let Some(h) = wait_h {
                let _ = WaitForSingleObject(h, 16);
            }

            if let Some((tex, sub_idx)) = extract_nv12_texture(&sample, &device, &context, src_w, src_h, &mut fallback_tex) {
                let in_desc = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
                    FourCC: 0,
                    ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
                    Anonymous: D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0 {
                        Texture2D: windows::Win32::Graphics::Direct3D11::D3D11_TEX2D_VPIV {
                            MipSlice: 0,
                            ArraySlice: sub_idx,
                        },
                    },
                };
                let mut in_view = None;
                if vdev.CreateVideoProcessorInputView(&tex, &vp_enum, &in_desc, Some(&mut in_view)).is_ok()
                    && let Some(iv) = in_view
                {
                    let stream = [D3D11_VIDEO_PROCESSOR_STREAM {
                        Enable: true.into(),
                        pInputSurface: std::mem::ManuallyDrop::new(Some(iv)),
                        ..Default::default()
                    }];
                    let _ = vctx.VideoProcessorBlt(&vp, &out_view, 0, &stream);
                    let _ = std::mem::ManuallyDrop::into_inner(std::ptr::read(&stream[0].pInputSurface));
                    let _ = swapchain.Present(1, DXGI_PRESENT(0));
                    last_present = Instant::now();
                    if !trimmed_once {
                        trimmed_once = true;
                        last_trim = Instant::now();
                        trim_cold_pages();
                    } else if last_trim.elapsed() >= Duration::from_secs(4) {
                        last_trim = Instant::now();
                        // Gently shed cold driver/setup pages if working set grew above 12 MB.
                        let mut pmc = PROCESS_MEMORY_COUNTERS {
                            cb: std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
                            ..Default::default()
                        };
                        if GetProcessMemoryInfo(GetCurrentProcess(), &mut pmc, pmc.cb).is_ok()
                            && pmc.WorkingSetSize > 12 * 1024 * 1024
                        {
                            trim_cold_pages();
                        }
                    }
                }
            }
        }

        if let Some(h) = wait_h {
            let _ = CloseHandle(h);
        }
        let _ = MFShutdown();
        Ok(last_pts_sec)
    }
}

unsafe fn extract_nv12_texture(
    sample: &IMFSample,
    device: &ID3D11Device,
    context: &ID3D11DeviceContext,
    src_w: u32,
    src_h: u32,
    fallback_tex: &mut Option<ID3D11Texture2D>,
) -> Option<(ID3D11Texture2D, u32)> {
    unsafe {
        let buf = sample.GetBufferByIndex(0).ok()?;
        if let Ok(dxgi_buf) = buf.cast::<IMFDXGIBuffer>() {
            let sub_idx = dxgi_buf.GetSubresourceIndex().unwrap_or(0);
            let mut raw_tex: Option<ID3D11Texture2D> = None;
            if dxgi_buf.GetResource(&ID3D11Texture2D::IID, (&mut raw_tex as *mut Option<ID3D11Texture2D>).cast()).is_ok()
                && let Some(tex) = raw_tex
            {
                return Some((tex, sub_idx));
            }
        }

        // Software NV12 upload fallback
        let contig = sample.ConvertToContiguousBuffer().ok()?;
        let mut ptr = std::ptr::null_mut();
        let mut len = 0u32;
        contig.Lock(&mut ptr, None, Some(&mut len)).ok()?;
        let expected = (src_w as usize) * (src_h as usize) * 3 / 2;
        if (len as usize) < expected {
            let _ = contig.Unlock();
            return None;
        }
        if fallback_tex.is_none() {
            let desc = D3D11_TEXTURE2D_DESC {
                Width: src_w,
                Height: src_h,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_NV12,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: D3D11_BIND_DECODER.0 as u32,
                CPUAccessFlags: 0,
                MiscFlags: 0,
            };
            let mut tex = None;
            if device.CreateTexture2D(&desc, None, Some(&mut tex)).is_ok() {
                *fallback_tex = tex;
            }
        }
        if let Some(ref tex) = *fallback_tex {
            context.UpdateSubresource(tex, 0, None, ptr.cast(), src_w, 0);
        }
        let _ = contig.Unlock();
        fallback_tex.clone().map(|t| (t, 0))
    }
}

unsafe fn init_d3d11_and_dxgi() -> Result<(ID3D11Device, ID3D11DeviceContext, windows::Win32::Media::MediaFoundation::IMFDXGIDeviceManager, u32), String> {
    unsafe {
        let flags = D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT;
        let hi = [D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0];
        let lo = [D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_10_1, D3D_FEATURE_LEVEL_10_0];
        let mut device = None;
        let mut context = None;
        D3D11CreateDevice(None, D3D_DRIVER_TYPE_HARDWARE, HMODULE::default(), flags, Some(&hi), D3D11_SDK_VERSION, Some(&mut device), None, Some(&mut context))
            .or_else(|_| D3D11CreateDevice(None, D3D_DRIVER_TYPE_HARDWARE, HMODULE::default(), flags, Some(&lo), D3D11_SDK_VERSION, Some(&mut device), None, Some(&mut context)))
            .or_else(|_| D3D11CreateDevice(None, D3D_DRIVER_TYPE_WARP, HMODULE::default(), D3D11_CREATE_DEVICE_BGRA_SUPPORT, Some(&lo), D3D11_SDK_VERSION, Some(&mut device), None, Some(&mut context)))
            .map_err(|e| format!("D3D11CreateDevice: {e}"))?;
        let device = device.ok_or("D3D11 device null")?;
        let context = context.ok_or("D3D11 context null")?;
        if let Ok(mt) = device.cast::<ID3D11Multithread>() {
            let _ = mt.SetMultithreadProtected(true);
        }
        let mut token = 0u32;
        let mut mgr = None;
        MFCreateDXGIDeviceManager(&mut token, &mut mgr).map_err(|e| e.to_string())?;
        let mgr = mgr.ok_or("DXGI manager null")?;
        mgr.ResetDevice(&device, token).map_err(|e| e.to_string())?;
        Ok((device, context, mgr, token))
    }
}

struct DCompKeepAlive {
    _dev: IDCompositionDevice,
    _target: IDCompositionTarget,
    _visual: IDCompositionVisual,
}

/// Probe DirectComposition + NV12 hardware overlay swapchain (2.7× smaller video surface than BGRA).
/// Falls back transparently to standard BGRA Flip SwapChain if the driver declines NV12 composition.
unsafe fn create_swapchain_prefer_nv12(
    device: &ID3D11Device,
    hwnd: HWND,
    width: u32,
    height: u32,
) -> Result<(IDXGISwapChain1, Option<HANDLE>, Option<DCompKeepAlive>, bool), String> {
    unsafe {
        let dxgi_dev: IDXGIDevice = device.cast().map_err(|e| e.to_string())?;
        let adapter = dxgi_dev.GetAdapter().map_err(|e| e.to_string())?;
        let factory: IDXGIFactory2 = adapter.GetParent().map_err(|e| e.to_string())?;

        // DirectComposition + NV12 probe (requires even dimensions).
        if width % 2 == 0 && height % 2 == 0 {
            let nv12_desc = DXGI_SWAP_CHAIN_DESC1 {
                Width: width,
                Height: height,
                Format: DXGI_FORMAT_NV12,
                Stereo: false.into(),
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                BufferCount: 2,
                Scaling: DXGI_SCALING_STRETCH,
                SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
                AlphaMode: DXGI_ALPHA_MODE_IGNORE,
                Flags: DXGI_SWAP_CHAIN_FLAG_FRAME_LATENCY_WAITABLE_OBJECT.0 as u32,
            };
            if let Ok(dcomp) = DCompositionCreateDevice::<_, IDCompositionDevice>(&dxgi_dev)
                && let Ok(sc) = factory.CreateSwapChainForComposition(device, &nv12_desc, None)
                && let Ok(target) = dcomp.CreateTargetForHwnd(hwnd, true)
                && let Ok(visual) = dcomp.CreateVisual()
                && visual.SetContent(&sc).is_ok()
                && target.SetRoot(&visual).is_ok()
                && dcomp.Commit().is_ok()
            {
                let wait_h = sc.cast::<IDXGISwapChain2>().ok().and_then(|sc2| {
                    let _ = sc2.SetMaximumFrameLatency(1);
                    let h = sc2.GetFrameLatencyWaitableObject();
                    if h.is_invalid() { None } else { Some(h) }
                });
                return Ok((
                    sc,
                    wait_h,
                    Some(DCompKeepAlive {
                        _dev: dcomp,
                        _target: target,
                        _visual: visual,
                    }),
                    true,
                ));
            }
        }

        let (sc, wait_h) = create_swapchain_bgra(device, hwnd, width, height)?;
        Ok((sc, wait_h, None, false))
    }
}

unsafe fn create_swapchain_bgra(
    device: &ID3D11Device,
    hwnd: HWND,
    width: u32,
    height: u32,
) -> Result<(IDXGISwapChain1, Option<HANDLE>), String> {
    unsafe {
        let dxgi_dev: IDXGIDevice = device.cast().map_err(|e| e.to_string())?;
        let adapter = dxgi_dev.GetAdapter().map_err(|e| e.to_string())?;
        let factory: IDXGIFactory2 = adapter.GetParent().map_err(|e| e.to_string())?;
        let flip = DXGI_SWAP_CHAIN_DESC1 {
            Width: width,
            Height: height,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            Stereo: false.into(),
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
            BufferCount: 2,
            Scaling: DXGI_SCALING_STRETCH,
            SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
            AlphaMode: DXGI_ALPHA_MODE_IGNORE,
            Flags: DXGI_SWAP_CHAIN_FLAG_FRAME_LATENCY_WAITABLE_OBJECT.0 as u32,
        };
        if let Ok(sc) = factory.CreateSwapChainForHwnd(device, hwnd, &flip, None, None) {
            let wait_h = sc.cast::<IDXGISwapChain2>().ok().and_then(|sc2| {
                let _ = sc2.SetMaximumFrameLatency(1);
                let h = sc2.GetFrameLatencyWaitableObject();
                if h.is_invalid() { None } else { Some(h) }
            });
            return Ok((sc, wait_h));
        }
        let fb = DXGI_SWAP_CHAIN_DESC1 {
            BufferCount: 1,
            SwapEffect: DXGI_SWAP_EFFECT_DISCARD,
            Flags: 0,
            ..flip
        };
        let sc = factory.CreateSwapChainForHwnd(device, hwnd, &fb, None, None).map_err(|e| e.to_string())?;
        Ok((sc, None))
    }
}

fn trim_cold_pages() {
    unsafe {
        let _ = HeapCompact(GetProcessHeap().unwrap_or_default(), HEAP_FLAGS(0));
        let _ = SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX);
    }
}

fn unpack_u64(v: u64) -> (u32, u32) {
    ((v >> 32) as u32, (v & 0xFFFF_FFFF) as u32)
}
