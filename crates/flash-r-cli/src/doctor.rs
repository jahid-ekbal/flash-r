use flash_r_common::autostart;
use flash_r_common::hardware::detect_hardware;
use flash_r_common::ipc::{IpcRequest, is_engine_running, send_request};
use flash_r_common::monitors::enumerate_monitors;
use flash_r_common::paths::AppPaths;
use flash_r_common::to_wide;
use serde::Serialize;
use windows::Win32::UI::WindowsAndMessaging::FindWindowW;
use windows::core::PCWSTR;

#[derive(Debug, Serialize)]
pub struct DoctorReport {
    pub portable: bool,
    pub engine_binary_exists: bool,
    pub engine_running: bool,
    pub ipc_ok: bool,
    pub progman_present: bool,
    pub autostart_enabled: bool,
    pub monitor_count: usize,
    pub hardware_tier: String,
    pub gpu_name: String,
    pub codecs: flash_r_common::hardware::CodecSupport,
    pub private_mb: f64,
    pub working_set_mb: f64,
    pub warnings: Vec<String>,
}

pub fn run_doctor(paths: &AppPaths) -> DoctorReport {
    let hw = detect_hardware();
    let monitors = enumerate_monitors();
    let running = is_engine_running();
    let (ipc_ok, priv_mb, ws_mb) = if running {
        match send_request(&IpcRequest::Status) {
            Ok(resp) => {
                if let Some(st) = resp.status {
                    (
                        true,
                        st.private_bytes as f64 / (1024.0 * 1024.0),
                        st.working_set_bytes as f64 / (1024.0 * 1024.0),
                    )
                } else {
                    (true, 0.0, 0.0)
                }
            }
            Err(_) => (false, 0.0, 0.0),
        }
    } else {
        (false, 0.0, 0.0)
    };

    let progman_cls = to_wide("Progman");
    let progman_present = unsafe {
        FindWindowW(PCWSTR(progman_cls.as_ptr()), None)
            .map(|h| !h.0.is_null())
            .unwrap_or(false)
    };

    let mut warnings = Vec::new();
    let engine_exists = paths.engine_exe().exists();
    if !engine_exists {
        warnings.push(format!(
            "Missing engine binary at {}",
            paths.engine_exe().display()
        ));
    }
    if !hw.codecs.h264 {
        warnings.push("No H.264 Media Foundation decoder detected.".to_string());
    }
    if !hw.codecs.vp9 {
        warnings.push("VP9 decoder not installed — install 'VP9 Video Extensions' from Microsoft Store for WebM VP9.".to_string());
    }
    if !hw.codecs.av1 {
        warnings.push("AV1 decoder not installed — install 'AV1 Video Extension' from Microsoft Store if using AV1 wallpapers.".to_string());
    }
    if !hw.codecs.hevc {
        warnings.push("HEVC decoder not installed — install 'HEVC Video Extensions' for H.265 wallpapers.".to_string());
    }
    if running && !ipc_ok {
        warnings.push("Engine mutex is held, but Named Pipe IPC did not respond.".to_string());
    }

    DoctorReport {
        portable: paths.portable,
        engine_binary_exists: engine_exists,
        engine_running: running,
        ipc_ok,
        progman_present,
        autostart_enabled: autostart::is_enabled(),
        monitor_count: monitors.len(),
        hardware_tier: hw.tier_label,
        gpu_name: hw.gpu_name,
        codecs: hw.codecs,
        private_mb: priv_mb,
        working_set_mb: ws_mb,
        warnings,
    }
}
