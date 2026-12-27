#[cfg(not(has_embedded_payload))]
use serde::Deserialize;
#[cfg(not(has_embedded_payload))]
use sha2::{Digest, Sha256};
use std::io::{self, Read, Seek, Write};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use windows::Win32::Foundation::{CloseHandle, FreeLibrary, INVALID_HANDLE_VALUE, LPARAM};
#[cfg(not(has_embedded_payload))]
use windows::Win32::Networking::WinHttp::{
    INTERNET_DEFAULT_HTTPS_PORT, URL_COMPONENTS, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
    WINHTTP_FLAG_SECURE, WINHTTP_OPTION_REDIRECT_POLICY, WINHTTP_OPTION_REDIRECT_POLICY_ALWAYS,
    WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_STATUS_CODE, WinHttpCloseHandle, WinHttpConnect,
    WinHttpCrackUrl, WinHttpOpen, WinHttpOpenRequest, WinHttpQueryDataAvailable,
    WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest,
    WinHttpSetOption, WinHttpSetTimeouts,
};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
    CoUninitialize, IPersistFile,
};
use windows::Win32::System::Console::{
    ENABLE_VIRTUAL_TERMINAL_PROCESSING, GetConsoleMode, GetStdHandle, STD_INPUT_HANDLE,
    STD_OUTPUT_HANDLE, SetConsoleMode,
};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::LibraryLoader::LoadLibraryW;
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_READ, KEY_WRITE, REG_DWORD, REG_EXPAND_SZ, REG_SZ,
    REG_VALUE_TYPE, RegCloseKey, RegCreateKeyExW, RegDeleteKeyW, RegDeleteValueW, RegOpenKeyExW,
    RegQueryValueExW, RegSetValueExW,
};
use windows::Win32::System::Threading::{
    EVENT_MODIFY_STATE, OpenEventW, OpenProcess, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE,
    SetEvent, TerminateProcess, WaitForSingleObject,
};
use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};
use windows::Win32::UI::WindowsAndMessaging::{
    HWND_BROADCAST, SMTO_ABORTIFHUNG, SendMessageTimeoutW, WM_SETTINGCHANGE,
};
use windows::core::{Interface, PCWSTR};

const UNINSTALL_KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\Flash-R";
const RUN_KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
const STOP_EVENT_NAME: &str = "Local\\FlashR_StopEvent";
#[cfg(not(has_embedded_payload))]
const MANIFEST_URL: &str = "https://raw.githubusercontent.com/jahid-ekbal/flash-r/main/version.json";
const REPO_URL: &str = "https://github.com/jahid-ekbal/flash-r";
const APP_VERSION: &str = env!("CARGO_PKG_VERSION");
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[cfg(has_embedded_payload)]
static EMBEDDED_PAYLOAD: &[u8] = include_bytes!(env!("FLASH_R_EMBED_ZIP"));

#[cfg(not(has_embedded_payload))]
#[derive(Deserialize)]
struct Manifest {
    #[serde(default)]
    portable_zip_url: String,
    #[serde(default)]
    portable_zip_sha256: String,
}

fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn from_wide_null(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

fn strip_quotes(s: &str) -> &str {
    s.trim().trim_matches('"').trim()
}

fn enable_vt_console() -> bool {
    unsafe {
        let Ok(h) = GetStdHandle(STD_OUTPUT_HANDLE) else {
            return false;
        };
        let mut mode = Default::default();
        if GetConsoleMode(h, &mut mode).is_err() {
            return false;
        }
        let _ = SetConsoleMode(h, mode | ENABLE_VIRTUAL_TERMINAL_PROCESSING);
        true
    }
}

fn stdin_is_console() -> bool {
    unsafe {
        let Ok(h) = GetStdHandle(STD_INPUT_HANDLE) else {
            return false;
        };
        let mut mode = Default::default();
        GetConsoleMode(h, &mut mode).is_ok()
    }
}

fn pause_if_interactive(yes: bool) {
    if !yes && stdin_is_console() {
        print!("\nPress Enter to close...");
        let _ = io::stdout().flush();
        let mut _line = String::new();
        let _ = io::stdin().read_line(&mut _line);
    }
}

fn default_install_dir() -> PathBuf {
    let local = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("C:\\Program Files"));
    local.join("Programs").join("Flash-R")
}

fn prompt_yes_no(label: &str, default_yes: bool) -> bool {
    let hint = if default_yes { "[Y/n]" } else { "[y/N]" };
    print!("{label} {hint}: ");
    let _ = io::stdout().flush();
    let mut line = String::new();
    let _ = io::stdin().read_line(&mut line);
    let trimmed = line.trim().to_ascii_lowercase();
    if trimmed.is_empty() {
        default_yes
    } else {
        matches!(trimmed.as_str(), "y" | "yes")
    }
}

fn check_media_foundation_available() -> bool {
    unsafe {
        let name = to_wide("mfplat.dll");
        match LoadLibraryW(PCWSTR(name.as_ptr())) {
            Ok(h) => {
                let _ = FreeLibrary(h);
                true
            }
            Err(_) => false,
        }
    }
}

/// Gracefully signal `Local\FlashR_StopEvent`, then stop any remaining Flash-R
/// processes natively using ToolHelp32 (zero `taskkill.exe` dependency).
fn stop_running_processes() {
    let targets = ["flash-r-video.exe", "flash-r-engine.exe", "flash-r.exe"];
    let self_pid = std::process::id();

    unsafe {
        let ev_name = to_wide(STOP_EVENT_NAME);
        if let Ok(ev) = OpenEventW(EVENT_MODIFY_STATE, false, PCWSTR(ev_name.as_ptr())) {
            let _ = SetEvent(ev);
            let _ = CloseHandle(ev);
        }
    }
    std::thread::sleep(std::time::Duration::from_millis(800));

    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return;
        };
        if snap == INVALID_HANDLE_VALUE {
            return;
        }
        let mut entry = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        if Process32FirstW(snap, &mut entry).is_ok() {
            loop {
                if entry.th32ProcessID != self_pid {
                    let name = from_wide_null(&entry.szExeFile).to_ascii_lowercase();
                    if targets.iter().any(|t| *t == name) {
                        if let Ok(proc_h) = OpenProcess(
                            PROCESS_TERMINATE | PROCESS_SYNCHRONIZE,
                            false,
                            entry.th32ProcessID,
                        ) {
                            let _ = TerminateProcess(proc_h, 0);
                            let _ = WaitForSingleObject(proc_h, 1500);
                            let _ = CloseHandle(proc_h);
                        }
                    }
                }
                if Process32NextW(snap, &mut entry).is_err() {
                    break;
                }
            }
        }
        let _ = CloseHandle(snap);
    }
    std::thread::sleep(std::time::Duration::from_millis(250));
}

fn copy_with_retry(src: &Path, dst: &Path) -> Result<(), String> {
    let mut last_err = String::new();
    for _ in 0..15 {
        match std::fs::copy(src, dst) {
            Ok(_) => return Ok(()),
            Err(e) => {
                last_err = e.to_string();
                std::thread::sleep(std::time::Duration::from_millis(200));
            }
        }
    }
    Err(format!(
        "Failed to copy {} -> {}: {last_err}",
        src.display(),
        dst.display()
    ))
}

fn write_stream_with_retry<R: Read>(entry: &mut R, dst_path: &Path) -> Result<(), String> {
    let mut data = Vec::new();
    entry.read_to_end(&mut data).map_err(|e| e.to_string())?;
    let mut last_err = String::new();
    for _ in 0..15 {
        match std::fs::write(dst_path, &data) {
            Ok(()) => return Ok(()),
            Err(e) => {
                last_err = e.to_string();
                std::thread::sleep(std::time::Duration::from_millis(200));
            }
        }
    }
    Err(format!("Failed to write {}: {last_err}", dst_path.display()))
}

fn set_reg_str(subkey: &str, name: &str, value: &str, reg_type: REG_VALUE_TYPE) -> Result<(), String> {
    unsafe {
        let sk = to_wide(subkey);
        let nm = to_wide(name);
        let val = to_wide(value);
        let mut hkey = HKEY::default();
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(sk.as_ptr()),
            Some(0),
            None,
            Default::default(),
            KEY_WRITE,
            None,
            &mut hkey,
            None,
        )
        .ok()
        .map_err(|e| e.to_string())?;
        let bytes = std::slice::from_raw_parts(val.as_ptr().cast::<u8>(), val.len() * 2);
        let res = RegSetValueExW(hkey, PCWSTR(nm.as_ptr()), Some(0), reg_type, Some(bytes))
            .ok()
            .map_err(|e| e.to_string());
        let _ = RegCloseKey(hkey);
        res
    }
}

fn set_reg_sz(subkey: &str, name: &str, value: &str) -> Result<(), String> {
    set_reg_str(subkey, name, value, REG_SZ)
}

fn set_reg_dword(subkey: &str, name: &str, value: u32) -> Result<(), String> {
    unsafe {
        let sk = to_wide(subkey);
        let nm = to_wide(name);
        let mut hkey = HKEY::default();
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(sk.as_ptr()),
            Some(0),
            None,
            Default::default(),
            KEY_WRITE,
            None,
            &mut hkey,
            None,
        )
        .ok()
        .map_err(|e| e.to_string())?;
        let bytes = value.to_le_bytes();
        let res = RegSetValueExW(hkey, PCWSTR(nm.as_ptr()), Some(0), REG_DWORD, Some(&bytes))
            .ok()
            .map_err(|e| e.to_string());
        let _ = RegCloseKey(hkey);
        res
    }
}

fn get_user_path() -> (String, REG_VALUE_TYPE) {
    unsafe {
        let sk = to_wide("Environment");
        let nm = to_wide("Path");
        let mut hkey = HKEY::default();
        if RegOpenKeyExW(HKEY_CURRENT_USER, PCWSTR(sk.as_ptr()), Some(0), KEY_READ, &mut hkey).is_err() {
            return (String::new(), REG_EXPAND_SZ);
        }
        let mut sz = 0u32;
        let mut kind = REG_EXPAND_SZ;
        let _ = RegQueryValueExW(
            hkey,
            PCWSTR(nm.as_ptr()),
            None,
            Some(&mut kind),
            None,
            Some(&mut sz),
        );
        if sz < 2 {
            let _ = RegCloseKey(hkey);
            return (String::new(), REG_EXPAND_SZ);
        }
        let mut buf = vec![0u8; sz as usize + 2];
        let ok = RegQueryValueExW(
            hkey,
            PCWSTR(nm.as_ptr()),
            None,
            Some(&mut kind),
            Some(buf.as_mut_ptr()),
            Some(&mut sz),
        )
        .is_ok();
        let _ = RegCloseKey(hkey);
        let preserved = if kind == REG_SZ || kind == REG_EXPAND_SZ {
            kind
        } else {
            REG_EXPAND_SZ
        };
        if ok && sz >= 2 {
            let u16s = std::slice::from_raw_parts(buf.as_ptr().cast::<u16>(), sz as usize / 2);
            (from_wide_null(u16s), preserved)
        } else {
            (String::new(), preserved)
        }
    }
}

fn set_user_path(new_path: &str, kind: REG_VALUE_TYPE) {
    let _ = set_reg_str("Environment", "Path", new_path, kind);
    unsafe {
        let env = to_wide("Environment");
        let mut res = 0usize;
        let _ = SendMessageTimeoutW(
            HWND_BROADCAST,
            WM_SETTINGCHANGE,
            Default::default(),
            LPARAM(env.as_ptr() as isize),
            SMTO_ABORTIFHUNG,
            2000,
            Some(&mut res),
        );
    }
}

fn append_path_entry(current: &str, target: &str) -> Option<String> {
    let norm = target.trim().trim_end_matches('\\');
    let parts: Vec<&str> = current
        .split(';')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    if parts
        .iter()
        .any(|p| p.trim_end_matches('\\').eq_ignore_ascii_case(norm))
    {
        return None;
    }
    let mut updated = current.trim_end_matches(';').to_string();
    if !updated.is_empty() {
        updated.push(';');
    }
    updated.push_str(norm);
    Some(updated)
}

fn strip_path_entry(current: &str, target: &str) -> String {
    let norm = target.trim().trim_end_matches('\\');
    current
        .split(';')
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.trim_end_matches('\\').eq_ignore_ascii_case(norm))
        .collect::<Vec<_>>()
        .join(";")
}

fn add_to_path_dedup(dir: &Path) {
    let target = dir.to_string_lossy();
    let (current, kind) = get_user_path();
    if let Some(updated) = append_path_entry(&current, &target) {
        set_user_path(&updated, kind);
    }
}

fn remove_from_path(dir: &Path) {
    let target = dir.to_string_lossy();
    let (current, kind) = get_user_path();
    let kept = strip_path_entry(&current, &target);
    if kept != current {
        set_user_path(&kept, kind);
    }
}

/// Create a Windows `.lnk` shortcut natively via COM `IShellLinkW` + `IPersistFile`
/// (zero `powershell.exe` / `wscript` dependency; full Unicode support).
fn create_shortcut(lnk_path: &Path, target: &Path, work_dir: &Path) -> Result<(), String> {
    if let Some(parent) = lnk_path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    unsafe {
        let hr = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let should_uninit = hr.is_ok();
        let res = (|| -> Result<(), String> {
            let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)
                .map_err(|e| format!("CoCreateInstance(ShellLink) failed: {e}"))?;
            let target_w = to_wide(&target.to_string_lossy());
            let dir_w = to_wide(&work_dir.to_string_lossy());
            let desc_w = to_wide("Flash-R — Ultra-light live wallpaper engine");
            link.SetPath(PCWSTR(target_w.as_ptr()))
                .map_err(|e| format!("SetPath failed: {e}"))?;
            link.SetWorkingDirectory(PCWSTR(dir_w.as_ptr()))
                .map_err(|e| format!("SetWorkingDirectory failed: {e}"))?;
            let _ = link.SetDescription(PCWSTR(desc_w.as_ptr()));
            let _ = link.SetIconLocation(PCWSTR(target_w.as_ptr()), 0);
            let persist: IPersistFile = link
                .cast()
                .map_err(|e| format!("QueryInterface(IPersistFile) failed: {e}"))?;
            let lnk_w = to_wide(&lnk_path.to_string_lossy());
            persist
                .Save(PCWSTR(lnk_w.as_ptr()), true)
                .map_err(|e| format!("IPersistFile::Save failed: {e}"))?;
            Ok(())
        })();
        if should_uninit {
            CoUninitialize();
        }
        res
    }
}

#[cfg(not(has_embedded_payload))]
fn http_get_bytes(url: &str, max_bytes: usize) -> Result<Vec<u8>, String> {
    let w = to_wide(url);
    let mut host_buf = vec![0u16; 512];
    let mut path_buf = vec![0u16; 2048];
    let mut extra_buf = vec![0u16; 2048];
    let mut uc = URL_COMPONENTS {
        dwStructSize: std::mem::size_of::<URL_COMPONENTS>() as u32,
        lpszHostName: windows::core::PWSTR(host_buf.as_mut_ptr()),
        dwHostNameLength: host_buf.len() as u32,
        lpszUrlPath: windows::core::PWSTR(path_buf.as_mut_ptr()),
        dwUrlPathLength: path_buf.len() as u32,
        lpszExtraInfo: windows::core::PWSTR(extra_buf.as_mut_ptr()),
        dwExtraInfoLength: extra_buf.len() as u32,
        ..Default::default()
    };
    unsafe {
        WinHttpCrackUrl(&w[..w.len().saturating_sub(1)], 0, &mut uc).map_err(|e| e.to_string())?;
        let host = String::from_utf16_lossy(&host_buf[..uc.dwHostNameLength as usize]);
        let path = String::from_utf16_lossy(&path_buf[..uc.dwUrlPathLength as usize]);
        let extra = String::from_utf16_lossy(&extra_buf[..uc.dwExtraInfoLength as usize]);
        let port = if uc.nPort != 0 {
            uc.nPort
        } else {
            INTERNET_DEFAULT_HTTPS_PORT
        };
        let ua = to_wide(&format!("Flash-R-Setup/{APP_VERSION}"));
        let session = WinHttpOpen(
            PCWSTR(ua.as_ptr()),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            PCWSTR::null(),
            PCWSTR::null(),
            0,
        );
        if session.is_null() {
            return Err("WinHttpOpen failed".into());
        }
        let _ = WinHttpSetTimeouts(session, 5000, 10000, 10000, 30000);
        let policy = WINHTTP_OPTION_REDIRECT_POLICY_ALWAYS;
        let _ = WinHttpSetOption(
            Some(session),
            WINHTTP_OPTION_REDIRECT_POLICY,
            Some(&policy.to_ne_bytes()),
        );
        let host_w = to_wide(&host);
        let conn = WinHttpConnect(session, PCWSTR(host_w.as_ptr()), port, 0);
        if conn.is_null() {
            let _ = WinHttpCloseHandle(session);
            return Err("WinHttpConnect failed".into());
        }
        let method_w = to_wide("GET");
        let pq_w = to_wide(&format!("{path}{extra}"));
        let req = WinHttpOpenRequest(
            conn,
            PCWSTR(method_w.as_ptr()),
            PCWSTR(pq_w.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            std::ptr::null(),
            WINHTTP_FLAG_SECURE,
        );
        if req.is_null() {
            let _ = WinHttpCloseHandle(conn);
            let _ = WinHttpCloseHandle(session);
            return Err("WinHttpOpenRequest failed".into());
        }
        let ok = WinHttpSendRequest(req, None, None, 0, 0, 0).is_ok()
            && WinHttpReceiveResponse(req, std::ptr::null_mut()).is_ok();
        if !ok {
            let _ = WinHttpCloseHandle(req);
            let _ = WinHttpCloseHandle(conn);
            let _ = WinHttpCloseHandle(session);
            return Err(format!("Request failed for {url}"));
        }
        let mut status = 0u32;
        let mut sz = 4u32;
        let _ = WinHttpQueryHeaders(
            req,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some((&mut status as *mut u32).cast()),
            &mut sz,
            std::ptr::null_mut(),
        );
        if !(200..300).contains(&status) {
            let _ = WinHttpCloseHandle(req);
            let _ = WinHttpCloseHandle(conn);
            let _ = WinHttpCloseHandle(session);
            return Err(format!("HTTP {status} for {url}"));
        }
        let mut out = Vec::new();
        let mut buf = [0u8; 32 * 1024];
        loop {
            let mut avail = 0u32;
            if WinHttpQueryDataAvailable(req, &mut avail).is_err() || avail == 0 {
                break;
            }
            let to_read = (avail as usize).min(buf.len());
            let mut read = 0u32;
            if WinHttpReadData(req, buf.as_mut_ptr().cast(), to_read as u32, &mut read).is_err()
                || read == 0
            {
                break;
            }
            if out.len() + read as usize > max_bytes {
                let _ = WinHttpCloseHandle(req);
                let _ = WinHttpCloseHandle(conn);
                let _ = WinHttpCloseHandle(session);
                return Err("Downloaded payload exceeded size limit".into());
            }
            out.extend_from_slice(&buf[..read as usize]);
        }
        let _ = WinHttpCloseHandle(req);
        let _ = WinHttpCloseHandle(conn);
        let _ = WinHttpCloseHandle(session);
        Ok(out)
    }
}

#[cfg(not(has_embedded_payload))]
fn sha256_hex(bytes: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(bytes);
    format!("{:x}", h.finalize())
}

fn extract_binaries_from_reader<R: Read + Seek>(reader: R, install_dir: &Path) -> Result<u64, String> {
    let mut archive = zip::ZipArchive::new(reader).map_err(|e| e.to_string())?;
    let mut total_bytes = 0u64;
    for name in [
        "flash-r.exe",
        "flash-r-engine.exe",
        "flash-r-video.exe",
        "LICENSE",
        "README.md",
    ] {
        if let Ok(mut entry) = archive.by_name(name) {
            let dst = install_dir.join(name);
            write_stream_with_retry(&mut entry, &dst)?;
            total_bytes += std::fs::metadata(&dst).map(|m| m.len()).unwrap_or(0);
        }
    }
    for req in ["flash-r.exe", "flash-r-engine.exe", "flash-r-video.exe"] {
        let len = std::fs::metadata(install_dir.join(req))
            .map(|m| m.len())
            .unwrap_or(0);
        if len == 0 {
            return Err(format!("Archive did not contain a valid {req}."));
        }
    }
    Ok(total_bytes)
}

#[cfg(not(has_embedded_payload))]
fn extract_binaries_from_zip(zip_path: &Path, install_dir: &Path) -> Result<u64, String> {
    let f = std::fs::File::open(zip_path).map_err(|e| e.to_string())?;
    extract_binaries_from_reader(f, install_dir)
}

fn dir_size_kb(dir: &Path) -> u32 {
    let mut bytes = 0u64;
    for f in [
        "flash-r.exe",
        "flash-r-engine.exe",
        "flash-r-video.exe",
        "uninstall.exe",
        "LICENSE",
        "README.md",
    ] {
        bytes += std::fs::metadata(dir.join(f)).map(|m| m.len()).unwrap_or(0);
    }
    ((bytes + 1023) / 1024).min(u32::MAX as u64) as u32
}

fn install_flow(args: &[String]) -> Result<(), String> {
    let yes = args.iter().any(|a| a == "--yes" || a == "-y");
    let custom_dir = args
        .windows(2)
        .find(|w| w[0] == "--dir")
        .map(|w| PathBuf::from(strip_quotes(&w[1])));
    let force_autostart = args.iter().any(|a| a == "--autostart");
    let no_shortcuts = args.iter().any(|a| a == "--no-shortcuts");
    let no_path = args.iter().any(|a| a == "--no-path");

    let vt = enable_vt_console();
    if vt {
        println!("\x1b[38;2;255;213;79m");
        println!("  Flash-R Setup  ·  v{APP_VERSION}  (Apache-2.0 · Standalone)");
        println!("\x1b[0m");
    } else {
        println!("\n  Flash-R Setup  -  v{APP_VERSION}  (Apache-2.0 - Standalone)\n");
    }

    if !check_media_foundation_available() {
        println!("  [!] Note: Windows Media Foundation (mfplat.dll) was not detected.");
        println!("      Static & animated wallpapers will work; for video playback on");
        println!("      Windows N editions, install Microsoft's Media Feature Pack.");
    }

    let default_dir = default_install_dir();
    let install_dir = if let Some(d) = custom_dir {
        d
    } else if yes {
        default_dir
    } else {
        print!("Install directory [{}]: ", default_dir.display());
        let _ = io::stdout().flush();
        let mut line = String::new();
        let _ = io::stdin().read_line(&mut line);
        let t = strip_quotes(&line);
        if t.is_empty() {
            default_dir
        } else {
            PathBuf::from(t)
        }
    };

    let add_path = if no_path {
        false
    } else if yes {
        true
    } else {
        prompt_yes_no("Add Flash-R to User PATH?", true)
    };
    let desktop_lnk = if no_shortcuts {
        false
    } else if yes {
        true
    } else {
        prompt_yes_no("Create Desktop shortcut?", true)
    };
    let start_lnk = if no_shortcuts {
        false
    } else if yes {
        true
    } else {
        prompt_yes_no("Create Start Menu shortcut?", true)
    };
    let enable_autostart = if force_autostart {
        true
    } else if yes {
        false
    } else {
        prompt_yes_no("Start Flash-R automatically at Windows login?", false)
    };

    println!("[1/4] Stopping any running Flash-R processes...");
    stop_running_processes();

    println!("[2/4] Preparing {}...", install_dir.display());
    std::fs::create_dir_all(&install_dir).map_err(|e| e.to_string())?;

    let self_exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let self_dir = self_exe.parent().unwrap_or_else(|| Path::new("."));
    let sibling_cli = self_dir.join("flash-r.exe");
    let sibling_eng = self_dir.join("flash-r-engine.exe");
    let sibling_vid = self_dir.join("flash-r-video.exe");
    let sibling_zip = self_dir.join("flash-r-portable.zip");

    #[cfg(has_embedded_payload)]
    {
        println!("  Extracting embedded offline payload (no internet or dependencies needed)...");
        let cursor = io::Cursor::new(EMBEDDED_PAYLOAD);
        extract_binaries_from_reader(cursor, &install_dir)?;
        let _ = (&sibling_cli, &sibling_eng, &sibling_vid, &sibling_zip);
    }

    #[cfg(not(has_embedded_payload))]
    {
        if sibling_cli.exists() && sibling_eng.exists() && sibling_vid.exists() {
            println!("  Using sibling binaries in {}", self_dir.display());
            copy_with_retry(&sibling_cli, &install_dir.join("flash-r.exe"))?;
            copy_with_retry(&sibling_eng, &install_dir.join("flash-r-engine.exe"))?;
            copy_with_retry(&sibling_vid, &install_dir.join("flash-r-video.exe"))?;
            for doc in ["LICENSE", "README.md"] {
                let s = self_dir.join(doc);
                if s.exists() {
                    let _ = copy_with_retry(&s, &install_dir.join(doc));
                }
            }
        } else if sibling_zip.exists() {
            println!("  Extracting sibling flash-r-portable.zip...");
            extract_binaries_from_zip(&sibling_zip, &install_dir)?;
        } else {
            println!("  Fetching release manifest from GitHub...");
            let raw = http_get_bytes(MANIFEST_URL, 128 * 1024)?;
            let manifest: Manifest = serde_json::from_slice(&raw).map_err(|e| e.to_string())?;
            if manifest.portable_zip_url.is_empty()
                || manifest.portable_zip_sha256.trim().is_empty()
            {
                return Err("No local binaries/zip found, and remote release manifest has no published portable zip + SHA-256 yet.".into());
            }
            println!("  Downloading {}...", manifest.portable_zip_url);
            let zip_bytes = http_get_bytes(&manifest.portable_zip_url, 32 * 1024 * 1024)?;
            let actual = sha256_hex(&zip_bytes);
            if !actual.eq_ignore_ascii_case(manifest.portable_zip_sha256.trim()) {
                return Err(format!(
                    "SHA-256 mismatch! Expected {}, got {actual}.",
                    manifest.portable_zip_sha256
                ));
            }
            extract_binaries_from_reader(io::Cursor::new(zip_bytes), &install_dir)?;
        }
    }

    println!("[3/4] Installing uninstaller & registering shortcuts...");
    let uninst = install_dir.join("uninstall.exe");
    if self_exe != uninst {
        copy_with_retry(&self_exe, &uninst)?;
    }

    if add_path {
        add_to_path_dedup(&install_dir);
    }
    let cli_target = install_dir.join("flash-r.exe");
    if desktop_lnk
        && let Some(home) = std::env::var_os("USERPROFILE")
    {
        let desk = PathBuf::from(home).join("Desktop").join("Flash-R.lnk");
        if let Err(e) = create_shortcut(&desk, &cli_target, &install_dir) {
            println!("  [!] Warning: could not create Desktop shortcut ({e})");
        }
    }
    if start_lnk
        && let Some(ad) = std::env::var_os("APPDATA")
    {
        let sm = PathBuf::from(ad)
            .join("Microsoft\\Windows\\Start Menu\\Programs")
            .join("Flash-R.lnk");
        if let Err(e) = create_shortcut(&sm, &cli_target, &install_dir) {
            println!("  [!] Warning: could not create Start Menu shortcut ({e})");
        }
    }

    println!("[4/4] Registering Uninstall metadata...");
    set_reg_sz(UNINSTALL_KEY, "DisplayName", "Flash-R")?;
    set_reg_sz(UNINSTALL_KEY, "DisplayVersion", APP_VERSION)?;
    set_reg_sz(UNINSTALL_KEY, "Publisher", "Flash-R Contributors")?;
    set_reg_sz(UNINSTALL_KEY, "DisplayIcon", &format!("{},0", cli_target.display()))?;
    set_reg_sz(UNINSTALL_KEY, "InstallLocation", &install_dir.to_string_lossy())?;
    set_reg_sz(
        UNINSTALL_KEY,
        "UninstallString",
        &format!("\"{}\" --uninstall", uninst.display()),
    )?;
    set_reg_sz(UNINSTALL_KEY, "URLInfoAbout", REPO_URL)?;
    let _ = set_reg_dword(UNINSTALL_KEY, "NoModify", 1);
    let _ = set_reg_dword(UNINSTALL_KEY, "NoRepair", 1);
    let _ = set_reg_dword(UNINSTALL_KEY, "EstimatedSize", dir_size_kb(&install_dir));

    if enable_autostart {
        let eng = install_dir.join("flash-r-engine.exe");
        set_reg_sz(RUN_KEY, "FlashR", &format!("\"{}\" --startup", eng.display()))?;
    }

    println!("\nFlash-R installed cleanly to {}", install_dir.display());
    println!("Open a new terminal and run: flash-r");
    pause_if_interactive(yes);
    Ok(())
}

fn uninstall_flow(args: &[String]) -> Result<(), String> {
    let yes = args.iter().any(|a| a == "--yes" || a == "-y");
    let wipe_data = args.iter().any(|a| a == "--wipe-data");

    let _ = enable_vt_console();
    println!("Flash-R Uninstaller");
    if !yes && !prompt_yes_no("Remove Flash-R from this PC?", true) {
        println!("Cancelled.");
        return Ok(());
    }
    let remove_data =
        wipe_data || (!yes && prompt_yes_no("Also delete saved wallpapers, config, and logs?", false));

    stop_running_processes();

    let self_exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let install_dir = self_exe
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .to_path_buf();

    unsafe {
        let rk = to_wide(RUN_KEY);
        let vn = to_wide("FlashR");
        let mut hkey = HKEY::default();
        if RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(rk.as_ptr()),
            Some(0),
            KEY_WRITE,
            &mut hkey,
        )
        .is_ok()
        {
            let _ = RegDeleteValueW(hkey, PCWSTR(vn.as_ptr()));
            let _ = RegCloseKey(hkey);
        }
        let uk = to_wide(UNINSTALL_KEY);
        let _ = RegDeleteKeyW(HKEY_CURRENT_USER, PCWSTR(uk.as_ptr()));
    }

    remove_from_path(&install_dir);

    if let Some(home) = std::env::var_os("USERPROFILE") {
        let _ = std::fs::remove_file(PathBuf::from(home).join("Desktop").join("Flash-R.lnk"));
    }
    if let Some(ad) = std::env::var_os("APPDATA") {
        let _ = std::fs::remove_file(
            PathBuf::from(&ad)
                .join("Microsoft\\Windows\\Start Menu\\Programs")
                .join("Flash-R.lnk"),
        );
        if remove_data {
            let _ = std::fs::remove_dir_all(PathBuf::from(ad).join("Flash-R"));
        }
    }
    if remove_data
        && let Some(lad) = std::env::var_os("LOCALAPPDATA")
    {
        let _ = std::fs::remove_dir_all(PathBuf::from(lad).join("Flash-R"));
    }

    for f in [
        "flash-r.exe",
        "flash-r-engine.exe",
        "flash-r-video.exe",
        "flash-r.exe.old",
        "flash-r-engine.exe.old",
        "flash-r-video.exe.old",
        "LICENSE",
        "README.md",
    ] {
        let _ = std::fs::remove_file(install_dir.join(f));
    }

    // Run self-cleanup from %TEMP% with env vars so CWD never locks `install_dir`
    // and special characters (`&`, spaces, parens) cannot break cmd parsing.
    let comspec = std::env::var_os("COMSPEC").unwrap_or_else(|| "cmd.exe".into());
    let script = r#"/D /C "for /L %i in (1,1,15) do @(if exist "%FLASHR_SELF%" del /f /q "%FLASHR_SELF%" >nul 2>&1 & if not exist "%FLASHR_SELF%" (rmdir "%FLASHR_DIR%" >nul 2>&1 & exit /b 0) & ping -n 2 127.0.0.1 >nul)""#;
    let _ = std::process::Command::new(comspec)
        .raw_arg(script)
        .current_dir(std::env::temp_dir())
        .env("FLASHR_SELF", &self_exe)
        .env("FLASHR_DIR", &install_dir)
        .creation_flags(CREATE_NO_WINDOW)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();

    println!("Flash-R has been uninstalled cleanly.");
    pause_if_interactive(yes);
    Ok(())
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let yes = args.iter().any(|a| a == "--yes" || a == "-y");
    let res = if args
        .iter()
        .any(|a| matches!(a.as_str(), "--uninstall" | "-u" | "/uninstall" | "/u"))
    {
        uninstall_flow(&args)
    } else {
        install_flow(&args)
    };
    if let Err(e) = res {
        eprintln!("Setup error: {e}");
        pause_if_interactive(yes);
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strip_quotes_trims_whitespace_and_quotes() {
        assert_eq!(strip_quotes("  \"C:\\Program Files\\Flash-R\"  "), "C:\\Program Files\\Flash-R");
        assert_eq!(strip_quotes("D:\\Apps"), "D:\\Apps");
    }

    #[test]
    fn path_helpers_preserve_vars_and_dedup_case_insensitively() {
        let cur = "%USERPROFILE%\\.cargo\\bin;C:\\Users\\Demo\\AppData\\Local\\Programs\\Flash-R\\;";
        assert!(append_path_entry(cur, "c:\\users\\demo\\appdata\\local\\programs\\flash-r").is_none());
        let added = append_path_entry("%USERPROFILE%\\bin", "C:\\Flash-R").unwrap();
        assert_eq!(added, "%USERPROFILE%\\bin;C:\\Flash-R");
        let removed = strip_path_entry(&added, "c:\\flash-r\\");
        assert_eq!(removed, "%USERPROFILE%\\bin");
    }

    #[test]
    fn extract_rejects_corrupt_or_incomplete_zip() {
        let dir = std::env::temp_dir().join(format!("flash_r_zip_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let bad = io::Cursor::new(b"not a zip".to_vec());
        assert!(extract_binaries_from_reader(bad, &dir).is_err());

        // Build an in-memory valid zip missing flash-r-video.exe and confirm rejection.
        let mut buf = io::Cursor::new(Vec::new());
        {
            let mut zw = zip::ZipWriter::new(&mut buf);
            let opts = zip::write::SimpleFileOptions::default();
            zw.start_file("flash-r.exe", opts).unwrap();
            zw.write_all(b"MZ").unwrap();
            zw.start_file("flash-r-engine.exe", opts).unwrap();
            zw.write_all(b"MZ").unwrap();
            zw.finish().unwrap();
        }
        buf.set_position(0);
        assert!(extract_binaries_from_reader(buf, &dir).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn extract_installs_all_three_binaries() {
        let dir = std::env::temp_dir().join(format!("flash_r_zip_ok_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut buf = io::Cursor::new(Vec::new());
        {
            let mut zw = zip::ZipWriter::new(&mut buf);
            let opts = zip::write::SimpleFileOptions::default();
            for name in ["flash-r.exe", "flash-r-engine.exe", "flash-r-video.exe", "LICENSE"] {
                zw.start_file(name, opts).unwrap();
                zw.write_all(b"MZtest").unwrap();
            }
            zw.finish().unwrap();
        }
        buf.set_position(0);
        let bytes = extract_binaries_from_reader(buf, &dir).unwrap();
        assert!(bytes >= 24);
        assert!(dir.join("flash-r.exe").exists());
        assert!(dir.join("flash-r-engine.exe").exists());
        assert!(dir.join("flash-r-video.exe").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}