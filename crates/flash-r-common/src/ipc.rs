use crate::config::AutoPauseMode;
use crate::paths::AppPaths;
use crate::to_wide;
use serde::{Deserialize, Serialize};
use std::io::{BufRead, BufReader, Write};
use std::os::windows::ffi::OsStrExt;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, HANDLE};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_GENERIC_READ, FILE_GENERIC_WRITE,
    FILE_SHARE_NONE, OPEN_EXISTING,
};
use windows::Win32::System::Threading::{
    CreateEventW, OpenEventW, OpenMutexW, ResetEvent, SetEvent, EVENT_MODIFY_STATE,
    SYNCHRONIZATION_ACCESS_RIGHTS,
};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::SW_HIDE;
use windows::core::PCWSTR;

pub const ENGINE_MUTEX_NAME: &str = "Local\\FlashR_EngineMutex";
pub const STOP_EVENT_NAME: &str = "Local\\FlashR_StopEvent";
pub const RELOAD_EVENT_NAME: &str = "Local\\FlashR_ReloadEvent";
pub const IPC_PIPE_NAME: &str = "\\\\.\\pipe\\FlashR_IPC";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "kebab-case")]
pub enum IpcRequest {
    Status,
    Pause { monitor: Option<String> },
    Resume { monitor: Option<String> },
    Toggle { monitor: Option<String> },
    SetMute { muted: bool },
    SetVolume { volume: f32 },
    SetSpeed { speed: f64 },
    SetAutoPause { mode: AutoPauseMode },
    Reload,
    Stop,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct MonitorStatus {
    pub device: String,
    pub width: i32,
    pub height: i32,
    pub dpi: u32,
    pub media_path: String,
    pub media_kind: String,
    pub paused: bool,
    pub occluded: bool,
    pub deep_sleep: bool,
    pub position_sec: f64,
    pub fps: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct EngineStatus {
    pub running: bool,
    pub pid: u32,
    pub mode: String,
    pub scaling: String,
    pub auto_pause_mode: String,
    pub manual_paused: bool,
    pub muted: bool,
    pub volume: f32,
    pub speed: f64,
    pub private_bytes: u64,
    pub working_set_bytes: u64,
    pub peak_working_set_bytes: u64,
    #[serde(default)]
    pub helper_pids: Vec<u32>,
    pub on_battery: bool,
    pub session_locked_or_rdp: bool,
    pub monitors: Vec<MonitorStatus>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IpcResponse {
    pub ok: bool,
    pub message: String,
    pub status: Option<EngineStatus>,
}

impl IpcResponse {
    pub fn ok(message: impl Into<String>) -> Self {
        Self {
            ok: true,
            message: message.into(),
            status: None,
        }
    }

    pub fn with_status(status: EngineStatus) -> Self {
        Self {
            ok: true,
            message: "ok".to_string(),
            status: Some(status),
        }
    }

    pub fn err(message: impl Into<String>) -> Self {
        Self {
            ok: false,
            message: message.into(),
            status: None,
        }
    }
}

pub fn is_engine_running() -> bool {
    let name = to_wide(ENGINE_MUTEX_NAME);
    unsafe {
        match OpenMutexW(SYNCHRONIZATION_ACCESS_RIGHTS(0x0010_0000), false, PCWSTR(name.as_ptr())) {
            Ok(h) if !h.is_invalid() => {
                let _ = CloseHandle(h);
                true
            }
            _ => false,
        }
    }
}

pub fn signal_event(name: &str) -> bool {
    let w = to_wide(name);
    unsafe {
        match OpenEventW(EVENT_MODIFY_STATE, false, PCWSTR(w.as_ptr())) {
            Ok(h) if !h.is_invalid() => {
                let ok = SetEvent(h).is_ok();
                let _ = CloseHandle(h);
                ok
            }
            _ => false,
        }
    }
}

pub fn create_stop_event() -> Option<HANDLE> {
    let w = to_wide(STOP_EVENT_NAME);
    unsafe {
        let h = CreateEventW(None, true, false, PCWSTR(w.as_ptr())).ok()?;
        let _ = ResetEvent(h);
        Some(h)
    }
}

pub fn create_reload_event() -> Option<HANDLE> {
    let w = to_wide(RELOAD_EVENT_NAME);
    unsafe { CreateEventW(None, false, false, PCWSTR(w.as_ptr())).ok() }
}

/// Send one JSON-line request to the running engine over `\\.\pipe\FlashR_IPC`.
pub fn send_request(req: &IpcRequest) -> Result<IpcResponse, String> {
    use std::os::windows::io::FromRawHandle;

    let pipe_w = to_wide(IPC_PIPE_NAME);
    let mut last_err = String::new();
    for _ in 0..8 {
        let handle = unsafe {
            CreateFileW(
                PCWSTR(pipe_w.as_ptr()),
                FILE_GENERIC_READ.0 | FILE_GENERIC_WRITE.0,
                FILE_SHARE_NONE,
                None,
                OPEN_EXISTING,
                FILE_ATTRIBUTE_NORMAL,
                None,
            )
        };
        match handle {
            Ok(h) if !h.is_invalid() => {
                let mut file = unsafe { std::fs::File::from_raw_handle(h.0 as _) };
                let mut line = serde_json::to_string(req).map_err(|e| e.to_string())?;
                line.push('\n');
                file.write_all(line.as_bytes()).map_err(|e| e.to_string())?;
                file.flush().map_err(|e| e.to_string())?;

                let mut reader = BufReader::new(file);
                let mut resp_line = String::new();
                reader.read_line(&mut resp_line).map_err(|e| e.to_string())?;
                let resp: IpcResponse =
                    serde_json::from_str(resp_line.trim()).map_err(|e| e.to_string())?;
                return Ok(resp);
            }
            Err(e) => {
                last_err = e.to_string();
                std::thread::sleep(Duration::from_millis(40));
            }
            _ => {
                std::thread::sleep(Duration::from_millis(40));
            }
        }
    }
    Err(if last_err.is_empty() {
        "Flash-R engine is not responding".to_string()
    } else {
        format!("Engine IPC unavailable: {last_err}")
    })
}

/// Start `flash-r-engine.exe` detached without flashing a console window.
pub fn spawn_engine(paths: &AppPaths) -> Result<(), String> {
    let engine = paths.engine_exe();
    if !engine.exists() {
        return Err(format!("Engine binary not found at {}", engine.display()));
    }
    let mut args = "--render".to_string();
    if paths.portable {
        args.push_str(" --portable");
    }

    let op_w = to_wide("open");
    let exe_w: Vec<u16> = engine.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
    let args_w = to_wide(&args);
    let dir_w: Vec<u16> = paths.exe_dir.as_os_str().encode_wide().chain(std::iter::once(0)).collect();

    let res = unsafe {
        ShellExecuteW(
            None,
            PCWSTR(op_w.as_ptr()),
            PCWSTR(exe_w.as_ptr()),
            PCWSTR(args_w.as_ptr()),
            PCWSTR(dir_w.as_ptr()),
            SW_HIDE,
        )
    };
    if (res.0 as isize) <= 32 {
        return Err(format!("Failed to launch {} (code {})", engine.display(), res.0 as isize));
    }

    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        if is_engine_running() {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(40));
    }
    Ok(())
}

/// Stop running engine gracefully via IPC + stop event fallback.
pub fn stop_engine() -> bool {
    if !is_engine_running() {
        return true;
    }
    let _ = send_request(&IpcRequest::Stop);
    let _ = signal_event(STOP_EVENT_NAME);

    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        if !is_engine_running() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    !is_engine_running()
}

/// Reload running engine (or start it if stopped).
pub fn reload_or_start(paths: &AppPaths) -> Result<(), String> {
    if is_engine_running() {
        if send_request(&IpcRequest::Reload).is_ok() {
            return Ok(());
        }
        if signal_event(RELOAD_EVENT_NAME) {
            return Ok(());
        }
    }
    spawn_engine(paths)
}

pub fn check_already_exists(err_code: u32) -> bool {
    err_code == ERROR_ALREADY_EXISTS.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ipc_roundtrip_serialization() {
        let req = IpcRequest::SetVolume { volume: 0.42 };
        let s = serde_json::to_string(&req).unwrap();
        let back: IpcRequest = serde_json::from_str(&s).unwrap();
        match back {
            IpcRequest::SetVolume { volume } => assert!((volume - 0.42).abs() < 1e-5),
            _ => panic!("wrong variant"),
        }
    }
}
