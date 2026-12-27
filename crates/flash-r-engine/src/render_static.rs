use flash_r_common::log;
use flash_r_common::media_types::ScalingMode;
use flash_r_common::to_wide;
use windows::Win32::System::Com::{CLSCTX_LOCAL_SERVER, CoCreateInstance};
use windows::Win32::UI::Shell::{
    DWPOS_CENTER, DWPOS_FILL, DWPOS_FIT, DWPOS_SPAN, DWPOS_STRETCH, DesktopWallpaper,
    IDesktopWallpaper,
};
use windows::Win32::UI::WindowsAndMessaging::{
    SPI_SETDESKWALLPAPER, SPIF_SENDCHANGE, SPIF_UPDATEINIFILE, SystemParametersInfoW,
};
use windows::core::PCWSTR;

/// Hand static images off directly to the native Windows desktop compositor (0% CPU, 0% GPU,
/// ~0 MB extra RAM inside `flash-r-engine.exe`!).
pub fn apply_static_span_or_clone(path: &str, scaling: ScalingMode, span: bool) -> Result<(), String> {
    unsafe {
        if let Ok(dw) = CoCreateInstance::<_, IDesktopWallpaper>(&DesktopWallpaper, None, CLSCTX_LOCAL_SERVER) {
            let pos = if span {
                DWPOS_SPAN
            } else {
                match scaling {
                    ScalingMode::Cover => DWPOS_FILL,
                    ScalingMode::Contain => DWPOS_FIT,
                    ScalingMode::Stretch => DWPOS_STRETCH,
                    ScalingMode::Center => DWPOS_CENTER,
                }
            };
            let _ = dw.SetPosition(pos);
            let p_w = to_wide(path);
            if dw.SetWallpaper(PCWSTR::null(), PCWSTR(p_w.as_ptr())).is_ok() {
                log::info(&format!("Applied static wallpaper via IDesktopWallpaper: {path}"));
                return Ok(());
            }
        }

        let p_w = to_wide(path);
        SystemParametersInfoW(
            SPI_SETDESKWALLPAPER,
            0,
            Some(p_w.as_ptr() as *mut _),
            SPIF_UPDATEINIFILE | SPIF_SENDCHANGE,
        )
        .map_err(|e| format!("SystemParametersInfoW failed: {e}"))?;
        log::info(&format!("Applied static wallpaper via SPI_SETDESKWALLPAPER: {path}"));
        Ok(())
    }
}

/// Apply a static image to a specific monitor index using `IDesktopWallpaper` (native zero-RAM path).
pub fn apply_static_on_monitor(monitor_idx: u32, path: &str, scaling: ScalingMode) -> Result<(), String> {
    unsafe {
        let dw: IDesktopWallpaper =
            CoCreateInstance(&DesktopWallpaper, None, CLSCTX_LOCAL_SERVER)
                .map_err(|e| format!("IDesktopWallpaper unavailable: {e}"))?;
        let pos = match scaling {
            ScalingMode::Cover => DWPOS_FILL,
            ScalingMode::Contain => DWPOS_FIT,
            ScalingMode::Stretch => DWPOS_STRETCH,
            ScalingMode::Center => DWPOS_CENTER,
        };
        let _ = dw.SetPosition(pos);
        let mon_id = dw
            .GetMonitorDevicePathAt(monitor_idx)
            .map_err(|e| format!("GetMonitorDevicePathAt({monitor_idx}) failed: {e}"))?;
        let p_w = to_wide(path);
        dw.SetWallpaper(PCWSTR(mon_id.as_ptr()), PCWSTR(p_w.as_ptr()))
            .map_err(|e| format!("SetWallpaper on monitor {monitor_idx} failed: {e}"))?;
        log::info(&format!("Applied static wallpaper to monitor #{monitor_idx}: {path}"));
        Ok(())
    }
}
