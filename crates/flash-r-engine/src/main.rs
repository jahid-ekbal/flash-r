#![windows_subsystem = "windows"]

mod desktop;
mod ipc_server;
mod memory;
mod occlusion;
mod render_anim;
mod render_static;
mod tray;

use desktop::{DesktopHost, destroy_pane};
use flash_r_common::config::{AutoPauseMode, Config, LayoutMode};
use flash_r_common::ipc::{
    ENGINE_MUTEX_NAME, EngineStatus, IpcRequest, IpcResponse, MonitorStatus,
    create_reload_event, create_stop_event,
};
use flash_r_common::log;
use flash_r_common::media_types::{MediaKind, ScalingMode, classify_media_file};
use flash_r_common::monitors::{MonitorInfo, enumerate_monitors, virtual_screen_rect};
use flash_r_common::paths::AppPaths;
use flash_r_common::to_wide;
use ipc_server::spawn_ipc_server;
use occlusion::evaluate_occlusion;
use render_anim::AnimPlayer;
use render_static::{apply_static_on_monitor, apply_static_span_or_clone};
use std::collections::HashSet;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::{Child, Command};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tray::{
    CMD_EXIT, CMD_OPEN_CLI, CMD_PAUSE_FOCUSED, CMD_PAUSE_FS_ONLY, CMD_PAUSE_MAX_FS,
    CMD_PAUSE_NEVER, CMD_TOGGLE_MUTE, CMD_TOGGLE_PAUSE, TrayIcon, WM_TRAY_ICON,
};
use windows::Win32::Foundation::{
    CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE, HWND, LPARAM, LRESULT, WPARAM,
};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::RemoteDesktop::{
    NOTIFY_FOR_THIS_SESSION, WTSRegisterSessionNotification, WTSUnRegisterSessionNotification,
};
use windows::Win32::System::Threading::{
    CreateEventW, CreateMutexW, ResetEvent, SetEvent, WaitForSingleObject,
};
use windows::Win32::UI::HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, HWND_MESSAGE, MSG, PM_REMOVE, PeekMessageW,
    RegisterClassW, RegisterWindowMessageW, SW_SHOWNORMAL, TranslateMessage, WM_DISPLAYCHANGE,
    WM_DPICHANGED, WM_LBUTTONDBLCLK, WM_RBUTTONUP, WM_WTSSESSION_CHANGE, WNDCLASSW,
    WTS_REMOTE_CONNECT, WTS_REMOTE_DISCONNECT, WTS_SESSION_LOCK, WTS_SESSION_UNLOCK,
};
use windows::core::PCWSTR;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

static FLAG_DISPLAY_CHANGED: AtomicBool = AtomicBool::new(false);
static FLAG_TASKBAR_CREATED: AtomicBool = AtomicBool::new(false);
static FLAG_SESSION_LOCKED: AtomicBool = AtomicBool::new(false);
static FLAG_TRAY_DBLCLK: AtomicBool = AtomicBool::new(false);
static FLAG_TRAY_MENU: AtomicBool = AtomicBool::new(false);
static mut TASKBAR_CREATED_MSG: u32 = 0;

struct VideoHelper {
    child: Child,
    pid: u32,
    stop_event: HANDLE,
    pts_file: std::path::PathBuf,
}

impl VideoHelper {
    #[allow(clippy::too_many_arguments)]
    fn spawn(
        helper_exe: &Path,
        parent_hwnd: HWND,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        media_path: &str,
        scaling: ScalingMode,
        bg_hex: &str,
        fps: u32,
        speed: f64,
        resume_pts: f64,
        slot_id: usize,
    ) -> Result<Self, String> {
        if !helper_exe.exists() {
            return Err(format!("Video helper missing at {}", helper_exe.display()));
        }
        let own_pid = std::process::id();
        let stop_name = format!("Local\\FlashR_VStop_{own_pid}_{slot_id}");
        let stop_w = to_wide(&stop_name);
        let stop_event = unsafe {
            let h = CreateEventW(None, true, false, PCWSTR(stop_w.as_ptr()))
                .map_err(|e| format!("CreateEventW failed: {e}"))?;
            let _ = ResetEvent(h);
            h
        };
        let pts_file = std::env::temp_dir().join(format!("flashr_pts_{own_pid}_{slot_id}.txt"));
        let _ = std::fs::remove_file(&pts_file);

        let child = Command::new(helper_exe)
            .creation_flags(CREATE_NO_WINDOW)
            .args([
                "--parent", &(parent_hwnd.0 as usize).to_string(),
                "--parent-pid", &own_pid.to_string(),
                "--x", &x.to_string(),
                "--y", &y.to_string(),
                "--w", &w.to_string(),
                "--h", &h.to_string(),
                "--path", media_path,
                "--scaling", scaling.as_str(),
                "--bg", bg_hex,
                "--fps", &fps.to_string(),
                "--speed", &format!("{speed:.3}"),
                "--resume-pts", &format!("{resume_pts:.3}"),
                "--stop-event", &stop_name,
                "--pts-file", &pts_file.to_string_lossy(),
            ])
            .spawn()
            .map_err(|e| format!("Failed spawning flash-r-video: {e}"))?;
        let pid = child.id();
        Ok(Self {
            child,
            pid,
            stop_event,
            pts_file,
        })
    }

    fn is_alive(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }

    fn stop_and_get_pts(mut self) -> f64 {
        unsafe {
            let _ = SetEvent(self.stop_event);
        }
        let deadline = Instant::now() + Duration::from_millis(1200);
        while Instant::now() < deadline {
            if matches!(self.child.try_wait(), Ok(Some(_))) {
                break;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        if matches!(self.child.try_wait(), Ok(None)) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
        unsafe {
            let _ = CloseHandle(self.stop_event);
        }
        let pts = std::fs::read_to_string(&self.pts_file)
            .ok()
            .and_then(|s| s.trim().parse::<f64>().ok())
            .unwrap_or(0.0);
        let _ = std::fs::remove_file(&self.pts_file);
        pts
    }
}

enum ActiveMedia {
    None,
    Anim(AnimPlayer),
    Video(VideoHelper),
}

struct MonitorPane {
    slot_id: usize,
    key: String,
    hwnd: Option<HWND>,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    dpi: u32,
    media_path: String,
    kind: Option<MediaKind>,
    media: ActiveMedia,
    occluded: bool,
    occluded_since: Option<Instant>,
    deep_sleep: bool,
    saved_pts_sec: f64,
    saved_frame: usize,
    manual_paused: bool,
}

impl MonitorPane {
    fn unload_to_sleep(&mut self) {
        match std::mem::replace(&mut self.media, ActiveMedia::None) {
            ActiveMedia::Video(vh) => {
                let pts = vh.stop_and_get_pts();
                if pts > 0.0 {
                    self.saved_pts_sec = pts;
                }
            }
            ActiveMedia::Anim(a) => {
                self.saved_frame = a.current_frame();
            }
            ActiveMedia::None => {}
        }
        self.deep_sleep = true;
        memory::trim_working_set_once();
    }

    fn destroy(mut self) {
        self.unload_to_sleep();
        if let Some(h) = self.hwnd.take() {
            destroy_pane(h);
        }
    }
}

struct Engine {
    paths: AppPaths,
    cfg: Config,
    host: DesktopHost,
    monitors: Vec<MonitorInfo>,
    panes: Vec<MonitorPane>,
    next_slot: usize,
    manual_paused: bool,
    muted: bool,
    volume: f32,
    speed: f64,
    last_occlusion_check: Instant,
    on_battery: bool,
}

impl Engine {
    fn new(paths: AppPaths) -> Result<Self, String> {
        let cfg = Config::load(&paths);
        let host = DesktopHost::attach()?;
        let monitors = enumerate_monitors();
        let mut engine = Self {
            paths,
            muted: cfg.mute_by_default,
            volume: cfg.volume,
            speed: cfg.playback_speed,
            cfg,
            host,
            monitors,
            panes: Vec::new(),
            next_slot: 1,
            manual_paused: false,
            last_occlusion_check: Instant::now() - Duration::from_secs(10),
            on_battery: false,
        };
        engine.rebuild_panes();
        memory::trim_working_set_once();
        Ok(engine)
    }

    fn clear_panes(&mut self) {
        for p in self.panes.drain(..) {
            p.destroy();
        }
    }

    fn rebuild_panes(&mut self) {
        self.clear_panes();
        self.monitors = enumerate_monitors();

        match self.cfg.mode {
            LayoutMode::PerMonitor if !self.cfg.monitors.is_empty() => {
                let mons = self.monitors.clone();
                let mut any = false;
                for m in &mons {
                    if let Some(media) = self.cfg.monitors.get(&m.device)
                        && !media.is_empty()
                        && Path::new(media).exists()
                    {
                        any = true;
                        self.add_pane(
                            m.device.clone(),
                            m.left,
                            m.top,
                            m.width(),
                            m.height(),
                            m.dpi,
                            media.clone(),
                            Some((m.index - 1) as u32),
                        );
                    }
                }
                if !any && !self.cfg.current_media_path.is_empty() {
                    let v = virtual_screen_rect();
                    self.add_pane(
                        "span".to_string(),
                        v.left,
                        v.top,
                        v.width,
                        v.height,
                        96,
                        self.cfg.current_media_path.clone(),
                        None,
                    );
                }
            }
            LayoutMode::Clone if !self.cfg.current_media_path.is_empty() => {
                let media = self.cfg.current_media_path.clone();
                if matches!(classify_media_file(Path::new(&media)), Some(MediaKind::Image)) {
                    let _ = apply_static_span_or_clone(&media, self.cfg.scaling, false);
                    memory::trim_working_set_once();
                    return;
                }
                let mons = self.monitors.clone();
                for m in &mons {
                    self.add_pane(
                        m.device.clone(),
                        m.left,
                        m.top,
                        m.width(),
                        m.height(),
                        m.dpi,
                        media.clone(),
                        Some((m.index - 1) as u32),
                    );
                }
            }
            _ => {
                if !self.cfg.current_media_path.is_empty()
                    && Path::new(&self.cfg.current_media_path).exists()
                {
                    let media = self.cfg.current_media_path.clone();
                    if matches!(classify_media_file(Path::new(&media)), Some(MediaKind::Image)) {
                        let _ = apply_static_span_or_clone(&media, self.cfg.scaling, self.monitors.len() > 1);
                        memory::trim_working_set_once();
                        return;
                    }
                    let v = virtual_screen_rect();
                    self.add_pane(
                        "span".to_string(),
                        v.left,
                        v.top,
                        v.width,
                        v.height,
                        96,
                        media,
                        None,
                    );
                }
            }
        }
        memory::trim_working_set_once();
    }

    #[allow(clippy::too_many_arguments)]
    fn add_pane(
        &mut self,
        key: String,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        dpi: u32,
        media_path: String,
        monitor_idx: Option<u32>,
    ) {
        let kind = classify_media_file(Path::new(&media_path));
        if kind == Some(MediaKind::Image) {
            let res = if let Some(idx) = monitor_idx {
                apply_static_on_monitor(idx, &media_path, self.cfg.scaling)
            } else {
                apply_static_span_or_clone(&media_path, self.cfg.scaling, self.monitors.len() > 1)
            };
            if let Err(e) = res {
                log::warn(&format!("Static wallpaper error: {e}"));
            }
            return;
        }

        let hwnd = if kind == Some(MediaKind::Animated) {
            match self.host.create_pane(x, y, w, h) {
                Ok(h) => Some(h),
                Err(e) => {
                    log::err(&e);
                    return;
                }
            }
        } else {
            None // Video helper creates its own minimal child HWND under host_hwnd.
        };

        let slot_id = self.next_slot;
        self.next_slot += 1;

        let pane = MonitorPane {
            slot_id,
            key,
            hwnd,
            x,
            y,
            w,
            h,
            dpi,
            media_path,
            kind,
            media: ActiveMedia::None,
            occluded: false,
            occluded_since: None,
            deep_sleep: true, // Loaded only if currently unoccluded on first tick!
            saved_pts_sec: 0.0,
            saved_frame: 0,
            manual_paused: false,
        };
        self.panes.push(pane);
    }

    fn load_pane_media(&mut self, pane: &mut MonitorPane) {
        match pane.kind {
            Some(MediaKind::Video) => {
                let helper_exe = self.paths.video_exe();
                match VideoHelper::spawn(
                    &helper_exe,
                    self.host.host_hwnd,
                    pane.x,
                    pane.y,
                    pane.w,
                    pane.h,
                    &pane.media_path,
                    self.cfg.scaling,
                    &self.cfg.letterbox_color,
                    self.cfg.target_fps,
                    self.speed,
                    pane.saved_pts_sec,
                    pane.slot_id,
                ) {
                    Ok(vh) => {
                        log::info(&format!(
                            "Spawned video helper PID {} on '{}' (resume={:.2}s)",
                            vh.pid, pane.key, pane.saved_pts_sec
                        ));
                        pane.media = ActiveMedia::Video(vh);
                        pane.deep_sleep = false;
                    }
                    Err(e) => log::err(&format!("Video helper spawn failed: {e}")),
                }
            }
            Some(MediaKind::Animated) => match AnimPlayer::open(&pane.media_path, pane.saved_frame) {
                Ok(a) => {
                    pane.media = ActiveMedia::Anim(a);
                    pane.deep_sleep = false;
                    log::info(&format!(
                        "Loaded animated image on '{}' (frame={}): {}",
                        pane.key, pane.saved_frame, pane.media_path
                    ));
                }
                Err(e) => log::err(&format!("Anim open failed ({}): {e}", pane.media_path)),
            },
            _ => {}
        }
    }

    fn reload_config(&mut self) {
        self.cfg = Config::load(&self.paths);
        self.muted = self.cfg.mute_by_default;
        self.volume = self.cfg.volume;
        self.speed = self.cfg.playback_speed;
        self.rebuild_panes();
        self.last_occlusion_check = Instant::now() - Duration::from_secs(10);
    }

    fn handle_display_change(&mut self) {
        self.monitors = enumerate_monitors();
        self.rebuild_panes();
    }

    fn reattach_explorer(&mut self) {
        self.clear_panes();
        self.host.restore_icon_styles();
        if let Ok(new_host) = DesktopHost::attach() {
            self.host = new_host;
            self.rebuild_panes();
        }
    }

    fn build_status(&self) -> EngineStatus {
        let (priv_b, ws_b, peak_b) = memory::current_memory_stats();
        let mut helper_pids = Vec::new();
        let monitors = self
            .panes
            .iter()
            .map(|p| {
                if let ActiveMedia::Video(vh) = &p.media {
                    helper_pids.push(vh.pid);
                }
                MonitorStatus {
                    device: p.key.clone(),
                    width: p.w,
                    height: p.h,
                    dpi: p.dpi,
                    media_path: p.media_path.clone(),
                    media_kind: p.kind.map(|k| k.label()).unwrap_or("unknown").to_string(),
                    paused: p.manual_paused || self.manual_paused || p.occluded,
                    occluded: p.occluded,
                    deep_sleep: p.deep_sleep,
                    position_sec: p.saved_pts_sec,
                    fps: self.cfg.target_fps as f32,
                }
            })
            .collect();

        EngineStatus {
            running: true,
            pid: std::process::id(),
            mode: self.cfg.mode.as_str().to_string(),
            scaling: self.cfg.scaling.as_str().to_string(),
            auto_pause_mode: self.cfg.auto_pause_mode.as_str().to_string(),
            manual_paused: self.manual_paused,
            muted: self.muted,
            volume: self.volume,
            speed: self.speed,
            private_bytes: priv_b,
            working_set_bytes: ws_b,
            peak_working_set_bytes: peak_b,
            helper_pids,
            on_battery: self.on_battery,
            session_locked_or_rdp: FLAG_SESSION_LOCKED.load(Ordering::Acquire),
            monitors,
        }
    }

    fn handle_ipc(&mut self, req: IpcRequest, stop_flag: &AtomicBool) -> IpcResponse {
        match req {
            IpcRequest::Status => IpcResponse::with_status(self.build_status()),
            IpcRequest::Pause { monitor } => {
                if let Some(id) = monitor {
                    for p in &mut self.panes {
                        if p.key.eq_ignore_ascii_case(&id) {
                            p.manual_paused = true;
                            p.unload_to_sleep();
                        }
                    }
                } else {
                    self.manual_paused = true;
                    for p in &mut self.panes {
                        p.unload_to_sleep();
                    }
                }
                IpcResponse::ok("paused")
            }
            IpcRequest::Resume { monitor } => {
                if let Some(id) = monitor {
                    for p in &mut self.panes {
                        if p.key.eq_ignore_ascii_case(&id) {
                            p.manual_paused = false;
                        }
                    }
                } else {
                    self.manual_paused = false;
                }
                self.last_occlusion_check = Instant::now() - Duration::from_secs(10);
                IpcResponse::ok("resumed")
            }
            IpcRequest::Toggle { monitor } => {
                let target_pause = if let Some(ref id) = monitor {
                    !self
                        .panes
                        .iter()
                        .find(|p| p.key.eq_ignore_ascii_case(id))
                        .map(|p| p.manual_paused)
                        .unwrap_or(self.manual_paused)
                } else {
                    !self.manual_paused
                };
                self.handle_ipc(
                    if target_pause {
                        IpcRequest::Pause { monitor }
                    } else {
                        IpcRequest::Resume { monitor }
                    },
                    stop_flag,
                )
            }
            IpcRequest::SetMute { muted } => {
                self.muted = muted;
                self.cfg.mute_by_default = muted;
                let _ = self.cfg.save(&self.paths);
                IpcResponse::ok(if muted { "muted" } else { "unmuted" })
            }
            IpcRequest::SetVolume { volume } => {
                self.volume = volume.clamp(0.0, 1.0);
                self.cfg.volume = self.volume;
                let _ = self.cfg.save(&self.paths);
                IpcResponse::ok(format!("volume={:.0}%", self.volume * 100.0))
            }
            IpcRequest::SetSpeed { speed } => {
                self.speed = speed.clamp(0.25, 4.0);
                self.cfg.playback_speed = self.speed;
                let _ = self.cfg.save(&self.paths);
                self.reload_config();
                IpcResponse::ok(format!("speed={:.2}x", self.speed))
            }
            IpcRequest::SetAutoPause { mode } => {
                self.cfg.set_auto_pause_mode(mode);
                let _ = self.cfg.save(&self.paths);
                self.last_occlusion_check = Instant::now() - Duration::from_secs(10);
                IpcResponse::ok(format!("auto-pause={}", mode.as_str()))
            }
            IpcRequest::Reload => {
                self.reload_config();
                IpcResponse::ok("reloaded")
            }
            IpcRequest::Stop => {
                stop_flag.store(true, Ordering::Release);
                IpcResponse::ok("stopping")
            }
        }
    }

    fn tick(&mut self) -> Duration {
        let now = Instant::now();
        let poll_interval = Duration::from_millis(self.cfg.occlusion_poll_ms as u64);
        if now.duration_since(self.last_occlusion_check) >= poll_interval {
            self.last_occlusion_check = now;
            let locked = FLAG_SESSION_LOCKED.load(Ordering::Acquire);
            let snap = evaluate_occlusion(&self.cfg, &self.monitors, self.manual_paused, locked);
            self.on_battery = snap.on_battery;

            let occluded_devs: HashSet<String> = self
                .monitors
                .iter()
                .enumerate()
                .filter(|(i, _)| snap.monitor_occluded.get(*i).copied().unwrap_or(false))
                .map(|(_, m)| m.device.clone())
                .collect();

            let any_monitor_free = snap.monitor_occluded.iter().any(|&x| !x);
            let deep_ms = self.cfg.deep_sleep_ms();
            let mut to_wake = Vec::new();

            for i in 0..self.panes.len() {
                let occ = if self.panes[i].key == "span" {
                    self.manual_paused || !any_monitor_free
                } else {
                    self.manual_paused
                        || self.panes[i].manual_paused
                        || occluded_devs.contains(&self.panes[i].key)
                };
                if occ {
                    if !self.panes[i].occluded {
                        self.panes[i].occluded = true;
                        self.panes[i].occluded_since = Some(now);
                    }
                    if !self.panes[i].deep_sleep
                        && (self.manual_paused
                            || self.panes[i].manual_paused
                            || self.panes[i]
                                .occluded_since
                                .map(|s| now.duration_since(s).as_millis() as u64 >= deep_ms)
                                .unwrap_or(false))
                    {
                        self.panes[i].unload_to_sleep();
                    }
                } else {
                    self.panes[i].occluded = false;
                    self.panes[i].occluded_since = None;
                    let dead_video = if let ActiveMedia::Video(vh) = &mut self.panes[i].media {
                        !vh.is_alive()
                    } else {
                        false
                    };
                    if dead_video {
                        self.panes[i].unload_to_sleep();
                    }
                    if self.panes[i].deep_sleep {
                        to_wake.push(i);
                    }
                }
            }

            for i in to_wake.into_iter().rev() {
                let mut pane = self.panes.swap_remove(i);
                self.load_pane_media(&mut pane);
                self.panes.push(pane);
            }
        }

        let mut next_sleep = Duration::from_millis(200);
        let scaling = self.cfg.scaling;
        let bg = self.cfg.letterbox_color.clone();
        let speed = self.speed;

        for p in &mut self.panes {
            if p.occluded || p.manual_paused || self.manual_paused || p.deep_sleep {
                continue;
            }
            if let ActiveMedia::Anim(a) = &mut p.media
                && let Some(hwnd) = p.hwnd
            {
                let wait = a.tick_and_paint(hwnd, p.w, p.h, scaling, &bg, speed);
                next_sleep = next_sleep.min(wait);
            }
        }
        next_sleep
    }
}

fn create_message_window() -> HWND {
    unsafe {
        let cls = to_wide("FlashR_TrayMsgWnd");
        let hinst = GetModuleHandleW(None).unwrap_or_default();
        let wc = WNDCLASSW {
            lpfnWndProc: Some(msg_wnd_proc),
            hInstance: hinst.into(),
            lpszClassName: PCWSTR(cls.as_ptr()),
            ..Default::default()
        };
        let _ = RegisterClassW(&wc);
        let tb = to_wide("TaskbarCreated");
        TASKBAR_CREATED_MSG = RegisterWindowMessageW(PCWSTR(tb.as_ptr()));

        let title = to_wide("FlashR Tray");
        CreateWindowExW(
            Default::default(),
            PCWSTR(cls.as_ptr()),
            PCWSTR(title.as_ptr()),
            Default::default(),
            0,
            0,
            0,
            0,
            Some(HWND_MESSAGE),
            None,
            Some(hinst.into()),
            None,
        )
        .unwrap_or_default()
    }
}

unsafe extern "system" fn msg_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    unsafe {
        if msg == TASKBAR_CREATED_MSG && TASKBAR_CREATED_MSG != 0 {
            FLAG_TASKBAR_CREATED.store(true, Ordering::Release);
            return LRESULT(0);
        }
        match msg {
            WM_DISPLAYCHANGE | WM_DPICHANGED => {
                FLAG_DISPLAY_CHANGED.store(true, Ordering::Release);
            }
            WM_WTSSESSION_CHANGE => match wparam.0 as u32 {
                WTS_SESSION_LOCK | WTS_REMOTE_CONNECT => {
                    FLAG_SESSION_LOCKED.store(true, Ordering::Release);
                }
                WTS_SESSION_UNLOCK | WTS_REMOTE_DISCONNECT => {
                    FLAG_SESSION_LOCKED.store(false, Ordering::Release);
                }
                _ => {}
            },
            WM_TRAY_ICON => {
                let ev = (lparam.0 & 0xFFFF) as u32;
                if ev == WM_LBUTTONDBLCLK {
                    FLAG_TRAY_DBLCLK.store(true, Ordering::Release);
                } else if ev == WM_RBUTTONUP {
                    FLAG_TRAY_MENU.store(true, Ordering::Release);
                }
                return LRESULT(0);
            }
            _ => {}
        }
        DefWindowProcW(hwnd, msg, wparam, lparam)
    }
}

fn open_cli_ui(paths: &AppPaths) {
    let cli = paths.cli_exe();
    if !cli.exists() {
        return;
    }
    let op = to_wide("open");
    let exe_w: Vec<u16> = cli.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
    let args = if paths.portable { to_wide("--portable") } else { to_wide("") };
    let dir_w: Vec<u16> = paths.exe_dir.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
    unsafe {
        let _ = ShellExecuteW(
            None,
            PCWSTR(op.as_ptr()),
            PCWSTR(exe_w.as_ptr()),
            PCWSTR(args.as_ptr()),
            PCWSTR(dir_w.as_ptr()),
            SW_SHOWNORMAL,
        );
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let force_portable = args.iter().any(|a| a == "--portable");
    let paths = AppPaths::resolve(force_portable);
    let _ = paths.ensure_dirs();
    log::init(&paths, "engine");
    log::info(&format!(
        "Starting flash-r-engine v{} (light daemon, portable={})",
        flash_r_common::APP_VERSION,
        paths.portable
    ));

    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }

    let mutex_name = to_wide(ENGINE_MUTEX_NAME);
    let mutex = unsafe { CreateMutexW(None, true, PCWSTR(mutex_name.as_ptr())) };
    let Ok(mutex) = mutex else {
        log::err("Failed to create engine mutex");
        return;
    };
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        log::info("Another flash-r-engine instance is already running; exiting.");
        unsafe {
            let _ = CloseHandle(mutex);
        }
        return;
    }

    let stop_evt = create_stop_event();
    let reload_evt = create_reload_event();
    let msg_hwnd = create_message_window();
    unsafe {
        let _ = WTSRegisterSessionNotification(msg_hwnd, NOTIFY_FOR_THIS_SESSION);
    }
    let mut tray = TrayIcon::create(msg_hwnd);
    let stop_flag = Arc::new(AtomicBool::new(false));
    let ipc_rx = spawn_ipc_server(stop_flag.clone());

    let mut engine = match Engine::new(paths.clone()) {
        Ok(e) => e,
        Err(e) => {
            log::err(&format!("Engine init failed: {e}"));
            unsafe {
                let _ = WTSUnRegisterSessionNotification(msg_hwnd);
                let _ = CloseHandle(mutex);
                CoUninitialize();
            }
            return;
        }
    };

    let mut msg = MSG::default();
    while !stop_flag.load(Ordering::Acquire) {
        unsafe {
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }

        if let Some(h) = stop_evt
            && unsafe { WaitForSingleObject(h, 0).0 == 0 }
        {
            stop_flag.store(true, Ordering::Release);
            break;
        }
        if let Some(h) = reload_evt
            && unsafe { WaitForSingleObject(h, 0).0 == 0 }
        {
            engine.reload_config();
        }

        if FLAG_TASKBAR_CREATED.swap(false, Ordering::AcqRel) {
            log::info("Explorer taskbar recreated; reattaching desktop host and tray icon.");
            engine.reattach_explorer();
            tray.recreate();
        }
        if FLAG_DISPLAY_CHANGED.swap(false, Ordering::AcqRel) {
            engine.handle_display_change();
        }
        if FLAG_TRAY_DBLCLK.swap(false, Ordering::AcqRel) {
            open_cli_ui(&paths);
        }
        if FLAG_TRAY_MENU.swap(false, Ordering::AcqRel) {
            match tray.show_menu(engine.manual_paused, engine.muted, engine.cfg.auto_pause_mode) {
                CMD_OPEN_CLI => open_cli_ui(&paths),
                CMD_TOGGLE_PAUSE => {
                    let _ = engine.handle_ipc(IpcRequest::Toggle { monitor: None }, &stop_flag);
                }
                CMD_TOGGLE_MUTE => {
                    let next = !engine.muted;
                    let _ = engine.handle_ipc(IpcRequest::SetMute { muted: next }, &stop_flag);
                }
                CMD_PAUSE_MAX_FS => {
                    let _ = engine.handle_ipc(
                        IpcRequest::SetAutoPause {
                            mode: AutoPauseMode::MaximizedFullscreen,
                        },
                        &stop_flag,
                    );
                }
                CMD_PAUSE_FS_ONLY => {
                    let _ = engine.handle_ipc(
                        IpcRequest::SetAutoPause {
                            mode: AutoPauseMode::FullscreenOnly,
                        },
                        &stop_flag,
                    );
                }
                CMD_PAUSE_FOCUSED => {
                    let _ = engine.handle_ipc(
                        IpcRequest::SetAutoPause {
                            mode: AutoPauseMode::ForegroundFocused,
                        },
                        &stop_flag,
                    );
                }
                CMD_PAUSE_NEVER => {
                    let _ = engine.handle_ipc(
                        IpcRequest::SetAutoPause {
                            mode: AutoPauseMode::Never,
                        },
                        &stop_flag,
                    );
                }
                CMD_EXIT => {
                    stop_flag.store(true, Ordering::Release);
                    break;
                }
                _ => {}
            }
        }

        while let Ok(env) = ipc_rx.try_recv() {
            let resp = engine.handle_ipc(env.req, &stop_flag);
            let _ = env.reply.send(resp);
        }

        let sleep_dur = engine.tick();
        if sleep_dur >= Duration::from_millis(2) {
            std::thread::sleep(sleep_dur);
        }
    }

    log::info("Shutting down flash-r-engine cleanly.");
    engine.clear_panes();
    engine.host.restore_icon_styles();
    drop(tray);
    unsafe {
        let _ = WTSUnRegisterSessionNotification(msg_hwnd);
        if let Some(h) = stop_evt {
            let _ = CloseHandle(h);
        }
        if let Some(h) = reload_evt {
            let _ = CloseHandle(h);
        }
        let _ = CloseHandle(mutex);
        CoUninitialize();
    }
    log::flush();
}
