use crate::paths::AppPaths;
use crate::to_wide;
use windows::core::PCWSTR;
use windows::Win32::System::Registry::{
    RegCloseKey,
    RegDeleteValueW,
    RegOpenKeyExW,
    RegQueryValueExW,
    RegSetValueExW,
    HKEY,
    HKEY_CURRENT_USER,
    KEY_READ,
    KEY_WRITE,
    REG_SZ,
};

pub const RUN_SUBKEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
pub const AUTOSTART_VALUE_NAME: &str = "FlashR";

pub fn autostart_command(paths: &AppPaths) -> String {
    let engine = paths.engine_exe();
    if paths.portable {
        format!("\"{}\" --startup --portable", engine.display())
    } else {
        format!("\"{}\" --startup", engine.display())
    }
}

pub fn get_autostart_command() -> Option<String> {
    let subkey = to_wide(RUN_SUBKEY);
    let val_name = to_wide(AUTOSTART_VALUE_NAME);
    unsafe {
        let mut hkey = HKEY::default();
        if
            RegOpenKeyExW(
                HKEY_CURRENT_USER,
                PCWSTR(subkey.as_ptr()),
                Some(0),
                KEY_READ,
                &mut hkey
            ).is_err()
        {
            return None;
        }
        let mut buf = vec![0u8; 2048];
        let mut size = buf.len() as u32;
        let mut kind = REG_SZ;
        let ok = RegQueryValueExW(
            hkey,
            PCWSTR(val_name.as_ptr()),
            None,
            Some(&mut kind),
            Some(buf.as_mut_ptr()),
            Some(&mut size)
        ).is_ok();
        let _ = RegCloseKey(hkey);
        if !ok || size < 2 {
            return None;
        }
        let u16_slice = std::slice::from_raw_parts(buf.as_ptr().cast::<u16>(), (size as usize) / 2);
        Some(crate::from_wide_null(u16_slice))
    }
}

pub fn is_enabled() -> bool {
    get_autostart_command().is_some()
}

pub fn set_enabled(enabled: bool, paths: &AppPaths) -> Result<(), String> {
    let subkey = to_wide(RUN_SUBKEY);
    let val_name = to_wide(AUTOSTART_VALUE_NAME);
    unsafe {
        let mut hkey = HKEY::default();
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey.as_ptr()),
            Some(0),
            KEY_WRITE,
            &mut hkey,
        )
        .ok()
        .map_err(|e| format!("Failed to open Run key: {e}"))?;

        let result = if enabled {
            let cmd_w = to_wide(&autostart_command(paths));
            let byte_len = cmd_w.len() * 2;
            let bytes = std::slice::from_raw_parts(cmd_w.as_ptr().cast::<u8>(), byte_len);
            RegSetValueExW(hkey, PCWSTR(val_name.as_ptr()), Some(0), REG_SZ, Some(bytes))
                .ok()
                .map_err(|e| format!("Failed to write autostart value: {e}"))
        } else {
            let _ = RegDeleteValueW(hkey, PCWSTR(val_name.as_ptr()));
            Ok(())
        };
        let _ = RegCloseKey(hkey);
        result
    }
}
