pub mod autostart;
pub mod config;
pub mod hardware;
pub mod ipc;
pub mod library;
pub mod log;
pub mod media_types;
pub mod monitors;
pub mod paths;

pub const APP_NAME: &str = "Flash-R";
pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");
pub const ENGINE_EXE_NAME: &str = "flash-r-engine.exe";
pub const VIDEO_EXE_NAME: &str = "flash-r-video.exe";
pub const CLI_EXE_NAME: &str = "flash-r.exe";
pub const INSTALLER_EXE_NAME: &str = "Flash-R-Installer.exe";
pub const PORTABLE_FLAG_NAME: &str = "portable.flag";
pub const DEFAULT_UPDATE_REPO: &str = "jahid-ekbal/flash-r";
pub const USER_AGENT: &str = concat!("Flash-R/", env!("CARGO_PKG_VERSION"));

/// Convert a Rust `&str` to a null-terminated UTF-16 vector for Win32 calls.
pub fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Convert a null-terminated UTF-16 slice buffer into a Rust `String`.
pub fn from_wide_null(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}
