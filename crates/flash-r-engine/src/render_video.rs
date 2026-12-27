use flash_r_common::log;
use flash_r_common::media_types::{ScalingMode, compute_draw_rect, parse_hex_color};
use flash_r_common::to_wide;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{HANDLE, HWND, RECT};
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP, D3D_FEATURE_LEVEL_10_0,
    D3D_FEATURE_LEVEL_10_1, D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_11_1,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_CREATE_DEVICE_VIDEO_SUPPORT, D3D11_SDK_VERSION,
    D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Multithread, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_ALPHA_MODE_IGNORE, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    DXGI_SCALING_STRETCH, DXGI_SWAP_CHAIN_DESC1, DXGI_SWAP_CHAIN_FLAG_FRAME_LATENCY_WAITABLE_OBJECT,
    DXGI_SWAP_EFFECT_DISCARD, DXGI_SWAP_EFFECT_FLIP_DISCARD, DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
    DXGI_USAGE_RENDER_TARGET_OUTPUT, IDXGIDevice, IDXGIFactory2, IDXGISwapChain1, IDXGISwapChain2,
};
use windows::Win32::Media::MediaFoundation::{
    CLSID_MFMediaEngineClassFactory, IMFMediaEngine, IMFMediaEngineClassFactory,
    IMFMediaEngineNotify, IMFMediaEngineNotify_Impl, IMFDXGIDeviceManager,
    MF_MEDIA_ENGINE_DXGI_MANAGER, MF_MEDIA_ENGINE_EVENT_ENDED, MF_MEDIA_ENGINE_EVENT_ERROR,
    MF_MEDIA_ENGINE_VIDEO_OUTPUT_FORMAT, MFARGB, MFCreateAttributes, MFCreateDXGIDeviceManager,
    MFVideoNormalizedRect, MFStartup, MF_VERSION, MF_MEDIA_ENGINE_CALLBACK,
};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::System::Threading::WaitForSingleObject;
use windows::core::{BSTR, Interface, implement};

pub struct SharedD3D {
    pub device: ID3D11Device,
    pub _context: ID3D11DeviceContext,
    pub dxgi_manager: IMFDXGIDeviceManager,
    pub _reset_token: u32,
}

impl SharedD3D {
    pub fn init() -> Result<Self, String> {
        unsafe {
            MFStartup(MF_VERSION, 0).map_err(|e| format!("MFStartup failed: {e}"))?;

            let flags = D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT;
            let levels_hi = [D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0];
            let levels_lo = [
                D3D_FEATURE_LEVEL_11_1,
                D3D_FEATURE_LEVEL_11_0,
                D3D_FEATURE_LEVEL_10_1,
                D3D_FEATURE_LEVEL_10_0,
            ];

            let mut device = None;
            let mut context = None;
            let ok = D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
                windows::Win32::Foundation::HMODULE::default(),
                flags,
                Some(&levels_hi),
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )
            .or_else(|_| {
                D3D11CreateDevice(
                    None,
                    D3D_DRIVER_TYPE_HARDWARE,
                    windows::Win32::Foundation::HMODULE::default(),
                    flags,
                    Some(&levels_lo),
                    D3D11_SDK_VERSION,
                    Some(&mut device),
                    None,
                    Some(&mut context),
                )
            })
            .or_else(|_| {
                D3D11CreateDevice(
                    None,
                    D3D_DRIVER_TYPE_WARP,
                    windows::Win32::Foundation::HMODULE::default(),
                    D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                    Some(&levels_lo),
                    D3D11_SDK_VERSION,
                    Some(&mut device),
                    None,
                    Some(&mut context),
                )
            });
            ok.map_err(|e| format!("D3D11CreateDevice failed: {e}"))?;

            let device = device.ok_or("D3D11 device was null")?;
            let context = context.ok_or("D3D11 context was null")?;
            if let Ok(mt) = device.cast::<ID3D11Multithread>() {
                let _ = mt.SetMultithreadProtected(true);
            }

            let mut reset_token = 0u32;
            let mut dxgi_manager = None;
            MFCreateDXGIDeviceManager(&mut reset_token, &mut dxgi_manager)
                .map_err(|e| format!("MFCreateDXGIDeviceManager failed: {e}"))?;
            let dxgi_manager = dxgi_manager.ok_or("DXGI manager was null")?;
            dxgi_manager
                .ResetDevice(&device, reset_token)
                .map_err(|e| format!("DXGI manager ResetDevice failed: {e}"))?;

            log::info("Initialized shared D3D11 + DXGI Media Foundation device manager.");
            Ok(Self {
                device,
                _context: context,
                dxgi_manager,
                _reset_token: reset_token,
            })
        }
    }
}

#[implement(IMFMediaEngineNotify)]
struct EngineNotify {
    ended: Arc<AtomicBool>,
    errored: Arc<AtomicBool>,
}

impl IMFMediaEngineNotify_Impl for EngineNotify_Impl {
    fn EventNotify(
        &self,
        event: u32,
        _param1: usize,
        _param2: u32,
    ) -> windows::core::Result<()> {
        if event == MF_MEDIA_ENGINE_EVENT_ENDED.0 as u32 {
            self.ended.store(true, Ordering::Release);
        } else if event == MF_MEDIA_ENGINE_EVENT_ERROR.0 as u32 {
            self.errored.store(true, Ordering::Release);
        }
        Ok(())
    }
}

/// Hardware-accelerated video player using `IMFMediaEngine` + waitable DXGI Flip SwapChain.
/// Supports deep-sleep teardown with exact timestamp (`pts`) resume and aspect-ratio scaling.
pub struct VideoPlayer {
    engine: IMFMediaEngine,
    swapchain: IDXGISwapChain1,
    waitable_obj: Option<HANDLE>,
    ended: Arc<AtomicBool>,
    errored: Arc<AtomicBool>,
    src_w: u32,
    src_h: u32,
    dst_w: u32,
    dst_h: u32,
    last_pts: i64,
    last_present: Instant,
    saved_pts_sec: f64,
    seek_pending: Option<f64>,
    media_path: String,
}

impl VideoPlayer {
    pub fn open(
        d3d: &SharedD3D,
        hwnd: HWND,
        width: u32,
        height: u32,
        media_path: &str,
        muted: bool,
        volume: f32,
        speed: f64,
        resume_pts_sec: f64,
    ) -> Result<Self, String> {
        let w = width.max(1);
        let h = height.max(1);
        let (swapchain, waitable_obj) = create_swapchain(&d3d.device, hwnd, w, h)?;

        let ended = Arc::new(AtomicBool::new(false));
        let errored = Arc::new(AtomicBool::new(false));
        let notify: IMFMediaEngineNotify = EngineNotify {
            ended: ended.clone(),
            errored: errored.clone(),
        }
        .into();

        let engine = unsafe {
            let mut attrs = None;
            MFCreateAttributes(&mut attrs, 4).map_err(|e| format!("MFCreateAttributes failed: {e}"))?;
            let attrs = attrs.ok_or("Attributes null")?;
            attrs
                .SetUnknown(&MF_MEDIA_ENGINE_DXGI_MANAGER, &d3d.dxgi_manager)
                .map_err(|e| format!("Set DXGI manager failed: {e}"))?;
            attrs
                .SetUnknown(&MF_MEDIA_ENGINE_CALLBACK, &notify)
                .map_err(|e| format!("Set callback failed: {e}"))?;
            attrs
                .SetUINT32(&MF_MEDIA_ENGINE_VIDEO_OUTPUT_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM.0 as u32)
                .map_err(|e| format!("Set output format failed: {e}"))?;

            let factory: IMFMediaEngineClassFactory =
                CoCreateInstance(&CLSID_MFMediaEngineClassFactory, None, CLSCTX_INPROC_SERVER)
                    .map_err(|e| format!("MFMediaEngineClassFactory failed: {e}"))?;
            factory
                .CreateInstance(0, &attrs)
                .map_err(|e| format!("IMFMediaEngine CreateInstance failed: {e}"))?
        };

        let uri = path_to_file_uri(media_path);
        unsafe {
            let _ = engine.SetLoop(true);
            let _ = engine.SetMuted(muted);
            let _ = engine.SetVolume(if muted { 0.0 } else { volume.clamp(0.0, 1.0) as f64 });
            let _ = engine.SetPlaybackRate(speed.clamp(0.25, 4.0));
            engine
                .SetSource(&BSTR::from(uri))
                .map_err(|e| format!("SetSource failed: {e}"))?;
            let _ = engine.Play();
        }

        Ok(Self {
            engine,
            swapchain,
            waitable_obj,
            ended,
            errored,
            src_w: 0,
            src_h: 0,
            dst_w: w,
            dst_h: h,
            last_pts: i64::MIN,
            last_present: Instant::now() - Duration::from_secs(1),
            saved_pts_sec: resume_pts_sec,
            seek_pending: if resume_pts_sec > 0.2 {
                Some(resume_pts_sec)
            } else {
                None
            },
            media_path: media_path.to_string(),
        })
    }

    #[allow(dead_code)]
    pub fn media_path(&self) -> &str {
        &self.media_path
    }

    pub fn position_sec(&self) -> f64 {
        unsafe { self.engine.GetCurrentTime() }
    }

    pub fn set_muted(&self, muted: bool, volume: f32) {
        unsafe {
            let _ = self.engine.SetMuted(muted);
            let _ = self.engine.SetVolume(if muted { 0.0 } else { volume.clamp(0.0, 1.0) as f64 });
        }
    }

    pub fn set_speed(&self, speed: f64) {
        unsafe {
            let _ = self.engine.SetPlaybackRate(speed.clamp(0.25, 4.0));
        }
    }

    pub fn set_paused(&self, paused: bool) {
        unsafe {
            if paused {
                let _ = self.engine.Pause();
            } else {
                let _ = self.engine.Play();
            }
        }
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        let w = width.max(1);
        let h = height.max(1);
        if w == self.dst_w && h == self.dst_h {
            return;
        }
        unsafe {
            let flags = if self.waitable_obj.is_some() {
                DXGI_SWAP_CHAIN_FLAG_FRAME_LATENCY_WAITABLE_OBJECT.0 as u32
            } else {
                0
            };
            if self
                .swapchain
                .ResizeBuffers(0, w, h, DXGI_FORMAT_B8G8R8A8_UNORM, windows::Win32::Graphics::Dxgi::DXGI_SWAP_CHAIN_FLAG(flags as i32))
                .is_ok()
            {
                self.dst_w = w;
                self.dst_h = h;
                self.last_pts = i64::MIN;
            }
        }
    }

    /// Wait efficiently for next swapchain slot (no busy-poll!) and render frame if a new PTS is ready.
    pub fn tick(
        &mut self,
        scaling: ScalingMode,
        letterbox_hex: &str,
        target_fps: u32,
    ) -> bool {
        if self.ended.swap(false, Ordering::AcqRel) {
            unsafe {
                let _ = self.engine.SetCurrentTime(0.0);
                let _ = self.engine.Play();
            }
        }
        if self.errored.swap(false, Ordering::AcqRel) {
            log::warn(&format!("Media engine error signaled for {}", self.media_path));
        }

        if let Some(target_sec) = self.seek_pending {
            unsafe {
                if self.engine.GetReadyState() >= 2 {
                    let _ = self.engine.SetCurrentTime(target_sec);
                    self.seek_pending = None;
                }
            }
        }

        let min_interval = Duration::from_micros(1_000_000 / target_fps.clamp(15, 120) as u64);
        let since_last = self.last_present.elapsed();
        if since_last < min_interval {
            std::thread::sleep((min_interval - since_last).min(Duration::from_millis(16)));
            return false;
        }

        if let Some(wait_h) = self.waitable_obj {
            let wait_ms = (1000 / target_fps.max(15)).clamp(8, 33);
            unsafe {
                let _ = WaitForSingleObject(wait_h, wait_ms);
            }
        }

        let Ok(pts) = (unsafe { self.engine.OnVideoStreamTick() }) else {
            return false;
        };
        if pts == self.last_pts {
            return false;
        }
        self.last_pts = pts;

        if self.src_w == 0 || self.src_h == 0 {
            let (mut sw, mut sh) = (0u32, 0u32);
            if unsafe { self.engine.GetNativeVideoSize(Some(&mut sw), Some(&mut sh)).is_ok() }
                && sw > 0
                && sh > 0
            {
                self.src_w = sw;
                self.src_h = sh;
            }
        }

        let draw = compute_draw_rect(
            self.src_w,
            self.src_h,
            self.dst_w as i32,
            self.dst_h as i32,
            scaling,
        );
        let (r, g, b) = parse_hex_color(letterbox_hex);
        let src_rect = MFVideoNormalizedRect {
            left: 0.0,
            top: 0.0,
            right: 1.0,
            bottom: 1.0,
        };
        let dst_rect = RECT {
            left: draw.left,
            top: draw.top,
            right: draw.right,
            bottom: draw.bottom,
        };
        let border = MFARGB {
            rgbBlue: b,
            rgbGreen: g,
            rgbRed: r,
            rgbAlpha: 255,
        };

        unsafe {
            let Ok(surface) = self.swapchain.GetBuffer::<ID3D11Texture2D>(0) else {
                return false;
            };
            if self
                .engine
                .TransferVideoFrame(&surface, Some(&src_rect), &dst_rect, Some(&border))
                .is_ok()
            {
                let _ = self.swapchain.Present(1, windows::Win32::Graphics::Dxgi::DXGI_PRESENT(0));
                self.last_present = Instant::now();
                self.saved_pts_sec = self.engine.GetCurrentTime();
                return true;
            }
        }
        false
    }

    pub fn shutdown(self) -> f64 {
        let pos = self.position_sec();
        unsafe {
            let _ = self.engine.Pause();
            let _ = self.engine.Shutdown();
        }
        if let Some(h) = self.waitable_obj {
            unsafe {
                let _ = windows::Win32::Foundation::CloseHandle(h);
            }
        }
        if pos > 0.0 { pos } else { self.saved_pts_sec }
    }
}

fn create_swapchain(
    device: &ID3D11Device,
    hwnd: HWND,
    width: u32,
    height: u32,
) -> Result<(IDXGISwapChain1, Option<HANDLE>), String> {
    unsafe {
        let dxgi_dev: IDXGIDevice = device
            .cast()
            .map_err(|e| format!("Cast IDXGIDevice failed: {e}"))?;
        let adapter = dxgi_dev
            .GetAdapter()
            .map_err(|e| format!("GetAdapter failed: {e}"))?;
        let factory: IDXGIFactory2 = adapter
            .GetParent()
            .map_err(|e| format!("GetParent IDXGIFactory2 failed: {e}"))?;

        let flip_waitable = DXGI_SWAP_CHAIN_DESC1 {
            Width: width,
            Height: height,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            Stereo: false.into(),
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
            BufferCount: 2,
            Scaling: DXGI_SCALING_STRETCH,
            SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
            AlphaMode: DXGI_ALPHA_MODE_IGNORE,
            Flags: DXGI_SWAP_CHAIN_FLAG_FRAME_LATENCY_WAITABLE_OBJECT.0 as u32,
        };

        if let Ok(sc) = factory.CreateSwapChainForHwnd(device, hwnd, &flip_waitable, None, None) {
            let wait_h = sc.cast::<IDXGISwapChain2>().ok().and_then(|sc2| {
                let _ = sc2.SetMaximumFrameLatency(1);
                let h = sc2.GetFrameLatencyWaitableObject();
                if h.is_invalid() { None } else { Some(h) }
            });
            return Ok((sc, wait_h));
        }

        let seq_desc = DXGI_SWAP_CHAIN_DESC1 {
            SwapEffect: DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
            Flags: 0,
            ..flip_waitable
        };
        if let Ok(sc) = factory.CreateSwapChainForHwnd(device, hwnd, &seq_desc, None, None) {
            return Ok((sc, None));
        }

        let fallback = DXGI_SWAP_CHAIN_DESC1 {
            BufferCount: 1,
            SwapEffect: DXGI_SWAP_EFFECT_DISCARD,
            Flags: 0,
            ..flip_waitable
        };
        let sc = factory
            .CreateSwapChainForHwnd(device, hwnd, &fallback, None, None)
            .map_err(|e| format!("CreateSwapChainForHwnd failed: {e}"))?;
        let _ = to_wide("ok");
        Ok((sc, None))
    }
}

fn path_to_file_uri(path: &str) -> String {
    if path.contains("://") || path.to_ascii_lowercase().starts_with("file:") {
        return path.to_string();
    }
    let stripped = path.strip_prefix("\\\\?\\").unwrap_or(path);
    let normalized = stripped.replace('\\', "/");
    let mut encoded = String::with_capacity(normalized.len() + 16);
    for b in normalized.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' | b'/' | b':' => {
                encoded.push(b as char);
            }
            _ => encoded.push_str(&format!("%{b:02X}")),
        }
    }
    if encoded.starts_with("//") {
        format!("file:{encoded}")
    } else {
        format!("file:///{encoded}")
    }
}
