use flash_r_common::config::Config;
use flash_r_common::monitors::MonitorInfo;
use windows::Win32::Foundation::{HWND, LPARAM, RECT};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows::Win32::UI::Shell::{
    QUNS_BUSY, QUNS_PRESENTATION_MODE, QUNS_RUNNING_D3D_FULL_SCREEN, SHQueryUserNotificationState,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GWL_EXSTYLE, GetClassNameW, GetForegroundWindow, GetWindowLongW, GetWindowRect,
    GetWindowThreadProcessId, IsIconic, IsWindowVisible, IsZoomed, WS_EX_TOOLWINDOW,
    WS_EX_TRANSPARENT,
};
use windows::core::BOOL;

const SHELL_CLASSES: &[&str] = &[
    "WorkerW",
    "Progman",
    "SHELLDLL_DefView",
    "SysListView32",
    "#32769",
    "Shell_TrayWnd",
    "Shell_SecondaryTrayWnd",
    "Windows.UI.Core.CoreWindow",
    "XamlExplorerHostIslandWindow",
    "TopLevelWindowForOverflowXamlIsland",
];

#[derive(Debug, Clone)]
pub struct OcclusionSnapshot {
    pub on_battery: bool,
    #[allow(dead_code)]
    pub session_locked_or_rdp: bool,
    pub monitor_occluded: Vec<bool>,
}

pub fn is_on_battery() -> bool {
    unsafe {
        let mut status = SYSTEM_POWER_STATUS::default();
        if GetSystemPowerStatus(&mut status).is_ok() {
            status.ACLineStatus == 0
        } else {
            false
        }
    }
}

pub fn is_session_busy_or_fullscreen_d3d() -> bool {
    unsafe {
        matches!(
            SHQueryUserNotificationState(),
            Ok(QUNS_BUSY | QUNS_RUNNING_D3D_FULL_SCREEN | QUNS_PRESENTATION_MODE)
        )
    }
}

struct EnumCtx {
    own_pid: u32,
    check_max: bool,
    check_fs: bool,
    monitors: Vec<MonitorInfo>,
    occluded: Vec<bool>,
}

/// Evaluate occlusion independently per monitor rectangle.
pub fn evaluate_occlusion(
    cfg: &Config,
    monitors: &[MonitorInfo],
    manual_paused: bool,
    session_locked_or_rdp: bool,
) -> OcclusionSnapshot {
    let battery = is_on_battery();
    let global_pause = manual_paused
        || (cfg.pause_on_battery && battery)
        || (cfg.pause_on_lock_or_rdp && session_locked_or_rdp);

    if global_pause {
        return OcclusionSnapshot {
            on_battery: battery,
            session_locked_or_rdp,
            monitor_occluded: vec![true; monitors.len()],
        };
    }

    if !cfg.pause_on_fullscreen && !cfg.pause_when_maximized && !cfg.pause_unless_desktop {
        return OcclusionSnapshot {
            on_battery: battery,
            session_locked_or_rdp,
            monitor_occluded: vec![false; monitors.len()],
        };
    }

    let own_pid = std::process::id();
    let fg = unsafe { GetForegroundWindow() };

    if cfg.pause_unless_desktop && !fg.0.is_null() && !is_ignorable_window(fg, own_pid) {
        return OcclusionSnapshot {
            on_battery: battery,
            session_locked_or_rdp,
            monitor_occluded: vec![true; monitors.len()],
        };
    }

    let mut ctx = EnumCtx {
        own_pid,
        check_max: cfg.pause_when_maximized,
        check_fs: cfg.pause_on_fullscreen,
        monitors: monitors.to_vec(),
        occluded: vec![false; monitors.len()],
    };

    if is_session_busy_or_fullscreen_d3d() && !fg.0.is_null() && !is_ignorable_window(fg, own_pid) {
        mark_window_occlusion(fg, &mut ctx, true, true);
    }

    unsafe {
        let _ = EnumWindows(
            Some(enum_occlusion_cb),
            LPARAM((&mut ctx as *mut EnumCtx) as isize),
        );
    }

    OcclusionSnapshot {
        on_battery: battery,
        session_locked_or_rdp,
        monitor_occluded: ctx.occluded,
    }
}

unsafe extern "system" fn enum_occlusion_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let ctx = unsafe { &mut *(lparam.0 as *mut EnumCtx) };
    if ctx.occluded.iter().all(|&x| x) {
        return BOOL(0);
    }
    if is_ignorable_window(hwnd, ctx.own_pid) {
        return BOOL(1);
    }
    mark_window_occlusion(hwnd, ctx, ctx.check_max, ctx.check_fs);
    BOOL(1)
}

fn mark_window_occlusion(hwnd: HWND, ctx: &mut EnumCtx, check_max: bool, check_fs: bool) {
    let mut rc = RECT::default();
    if unsafe { GetWindowRect(hwnd, &mut rc).is_err() } {
        return;
    }
    let zoomed = unsafe { IsZoomed(hwnd).as_bool() };
    for (i, m) in ctx.monitors.iter().enumerate() {
        if ctx.occluded[i] {
            continue;
        }
        let overlaps = rc.right > m.left && rc.left < m.right && rc.bottom > m.top && rc.top < m.bottom;
        if !overlaps {
            continue;
        }
        let covers_monitor = rc.left <= m.left + 5
            && rc.top <= m.top + 5
            && rc.right >= m.right - 5
            && rc.bottom >= m.bottom - 5;
        let covers_work = rc.left <= m.work_left + 15
            && rc.top <= m.work_top + 15
            && rc.right >= m.work_right - 15
            && rc.bottom >= m.work_bottom - 15;

        if (check_fs && covers_monitor) || (check_max && (zoomed || covers_work)) {
            ctx.occluded[i] = true;
        }
    }
}

fn is_ignorable_window(hwnd: HWND, own_pid: u32) -> bool {
    unsafe {
        if hwnd.0.is_null() || !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
            return true;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == own_pid {
            return true;
        }
        let ex = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
        if (ex & WS_EX_TOOLWINDOW.0) != 0 || (ex & WS_EX_TRANSPARENT.0) != 0 {
            return true;
        }
        let mut cloaked = 0u32;
        if DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            (&mut cloaked as *mut u32).cast(),
            std::mem::size_of::<u32>() as u32,
        )
        .is_ok()
            && cloaked != 0
        {
            return true;
        }
        let mut cls_buf = [0u16; 128];
        let len = GetClassNameW(hwnd, &mut cls_buf);
        if len > 0 {
            let cls = String::from_utf16_lossy(&cls_buf[..len as usize]);
            if SHELL_CLASSES.contains(&cls.as_str()) {
                return true;
            }
        }
        false
    }
}
