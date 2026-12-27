use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use windows::Win32::Foundation::LPARAM;
use windows::Win32::Networking::WinHttp::{
    INTERNET_DEFAULT_HTTPS_PORT, URL_COMPONENTS, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
    WINHTTP_FLAG_SECURE, WINHTTP_OPTION_REDIRECT_POLICY, WINHTTP_OPTION_REDIRECT_POLICY_ALWAYS,
    WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_STATUS_CODE, WinHttpCloseHandle, WinHttpConnect,
    WinHttpCrackUrl, WinHttpOpen, WinHttpOpenRequest, WinHttpQueryDataAvailable,
    WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest,
    WinHttpSetOption, WinHttpSetTimeouts,
};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_READ, KEY_WRITE, REG_EXPAND_SZ, REG_SZ, RegCloseKey,
    RegCreateKeyExW, RegDeleteKeyW, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW,
    RegSetValueExW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    HWND_BROADCAST, SMTO_ABORTIFHUNG, SendMessageTimeoutW, WM_SETTINGCHANGE,
};
use windows::core::PCWSTR;

const UNINSTALL_KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\Flash-R";
const RUN_KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
const MANIFEST_URL: &str = "https://raw.githubusercontent.com/jahid-ekbal/flash-r/main/version.json";
const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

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

fn stop_running_processes() {
    for exe in ["flash-r-video.exe", "flash-r-engine.exe", "flash-r.exe"] {
        let _ = std::process::Command::new("taskkill")
            .args(["/F", "/IM", exe])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
    }
    // Give Windows a brief window to release mapped executable locks after termination.
    std::thread::sleep(std::time::Duration::from_millis(600));
}

fn copy_with_retry(src: &Path, dst: &Path) -> Result<(), String> {
    let mut last_err = String::new();
    for _ in 0..10 {
        match std::fs::copy(src, dst) {
            Ok(_) => return Ok(()),
            Err(e) => {
                last_err = e.to_string();
                std::thread::sleep(std::time::Duration::from_millis(200));
            }
        }
    }
    Err(format!("Failed to copy {} -> {}: {last_err}", src.display(), dst.display()))
}

fn write_stream_with_retry<R: io::Read>(entry: &mut R, dst_path: &Path) -> Result<(), String> {
    let mut data = Vec::new();
    entry.read_to_end(&mut data).map_err(|e| e.to_string())?;
    let mut last_err = String::new();
    for _ in 0..10 {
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

fn set_reg_sz(subkey: &str, name: &str, value: &str) -> Result<(), String> {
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
        let res = RegSetValueExW(hkey, PCWSTR(nm.as_ptr()), Some(0), REG_SZ, Some(bytes))
            .ok()
            .map_err(|e| e.to_string());
        let _ = RegCloseKey(hkey);
        res
    }
}

fn get_user_path() -> String {
    unsafe {
        let sk = to_wide("Environment");
        let nm = to_wide("Path");
        let mut hkey = HKEY::default();
        if RegOpenKeyExW(HKEY_CURRENT_USER, PCWSTR(sk.as_ptr()), Some(0), KEY_READ, &mut hkey).is_err() {
            return String::new();
        }
        let mut buf = vec![0u8; 16384];
        let mut sz = buf.len() as u32;
        let mut kind = REG_EXPAND_SZ;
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
        if ok && sz >= 2 {
            let u16s = std::slice::from_raw_parts(buf.as_ptr().cast::<u16>(), sz as usize / 2);
            from_wide_null(u16s)
        } else {
            String::new()
        }
    }
}

fn set_user_path(new_path: &str) {
    let _ = set_reg_sz("Environment", "Path", new_path);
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

fn add_to_path_dedup(dir: &Path) {
    let target = dir.to_string_lossy().to_string();
    let current = get_user_path();
    let parts: Vec<&str> = current.split(';').map(str::trim).filter(|s| !s.is_empty()).collect();
    if parts.iter().any(|p| p.eq_ignore_ascii_case(&target)) {
        return;
    }
    let mut updated = current.trim_end_matches(';').to_string();
    if !updated.is_empty() {
        updated.push(';');
    }
    updated.push_str(&target);
    set_user_path(&updated);
}

fn remove_from_path(dir: &Path) {
    let target = dir.to_string_lossy().to_string();
    let current = get_user_path();
    let kept: Vec<&str> = current
        .split(';')
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case(&target))
        .collect();
    set_user_path(&kept.join(";"));
}

fn create_shortcut(lnk_path: &Path, target: &Path, work_dir: &Path) {
    let script = format!(
        "$s=(New-Object -COM WScript.Shell).CreateShortcut('{}');$s.TargetPath='{}';$s.WorkingDirectory='{}';$s.Save()",
        lnk_path.to_string_lossy().replace('\'', "''"),
        target.to_string_lossy().replace('\'', "''"),
        work_dir.to_string_lossy().replace('\'', "''"),
    );
    let _ = std::process::Command::new("powershell")
        .args(["-NoProfile", "-Command", &script])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status();
}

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
        let port = if uc.nPort != 0 { uc.nPort } else { INTERNET_DEFAULT_HTTPS_PORT };
        let ua = to_wide(&format!("Flash-R-Setup/{APP_VERSION}"));
        let session = WinHttpOpen(PCWSTR(ua.as_ptr()), WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, PCWSTR::null(), PCWSTR::null(), 0);
        if session.is_null() {
            return Err("WinHttpOpen failed".into());
        }
        let _ = WinHttpSetTimeouts(session, 5000, 10000, 10000, 30000);
        let policy = WINHTTP_OPTION_REDIRECT_POLICY_ALWAYS;
        let _ = WinHttpSetOption(Some(session), WINHTTP_OPTION_REDIRECT_POLICY, Some(&policy.to_ne_bytes()));
        let host_w = to_wide(&host);
        let conn = WinHttpConnect(session, PCWSTR(host_w.as_ptr()), port, 0);
        if conn.is_null() {
            let _ = WinHttpCloseHandle(session);
            return Err("WinHttpConnect failed".into());
        }
        let method_w = to_wide("GET");
        let pq_w = to_wide(&format!("{path}{extra}"));
        let req = WinHttpOpenRequest(conn, PCWSTR(method_w.as_ptr()), PCWSTR(pq_w.as_ptr()), PCWSTR::null(), PCWSTR::null(), std::ptr::null(), WINHTTP_FLAG_SECURE);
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
        let _ = WinHttpQueryHeaders(req, WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER, PCWSTR::null(), Some((&mut status as *mut u32).cast()), &mut sz, std::ptr::null_mut());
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
            if WinHttpReadData(req, buf.as_mut_ptr().cast(), to_read as u32, &mut read).is_err() || read == 0 {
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

fn sha256_hex(bytes: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(bytes);
    format!("{:x}", h.finalize())
}

fn extract_binaries_from_zip(zip_path: &Path, install_dir: &Path) -> Result<(), String> {
    let f = std::fs::File::open(zip_path).map_err(|e| e.to_string())?;
    let mut archive = zip::ZipArchive::new(f).map_err(|e| e.to_string())?;
    for name in ["flash-r.exe", "flash-r-engine.exe", "flash-r-video.exe", "LICENSE", "README.md"] {
        if let Ok(mut entry) = archive.by_name(name) {
            write_stream_with_retry(&mut entry, &install_dir.join(name))?;
        }
    }
    if !install_dir.join("flash-r.exe").exists()
        || !install_dir.join("flash-r-engine.exe").exists()
        || !install_dir.join("flash-r-video.exe").exists()
    {
        return Err("Archive did not contain flash-r.exe, flash-r-engine.exe, and flash-r-video.exe.".into());
    }
    Ok(())
}

fn install_flow(args: &[String]) -> Result<(), String> {
    let yes = args.iter().any(|a| a == "--yes" || a == "-y");
    let custom_dir = args
        .windows(2)
        .find(|w| w[0] == "--dir")
        .map(|w| PathBuf::from(&w[1]));
    let force_autostart = args.iter().any(|a| a == "--autostart");
    let no_shortcuts = args.iter().any(|a| a == "--no-shortcuts");

    println!("\x1b[38;2;255;213;79m");
    println!("  Flash-R Setup  ·  v{APP_VERSION}  (Apache-2.0)");
    println!("\x1b[0m");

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
        let t = line.trim();
        if t.is_empty() { default_dir } else { PathBuf::from(t) }
    };

    let add_path = if yes { true } else { prompt_yes_no("Add Flash-R to User PATH?", true) };
    let desktop_lnk = if no_shortcuts { false } else if yes { true } else { prompt_yes_no("Create Desktop shortcut?", true) };
    let start_lnk = if no_shortcuts { false } else if yes { true } else { prompt_yes_no("Create Start Menu shortcut?", true) };
    let enable_autostart = if force_autostart { true } else if yes { false } else { prompt_yes_no("Start Flash-R automatically at Windows login?", false) };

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

    if sibling_cli.exists() && sibling_eng.exists() && sibling_vid.exists() {
        println!("  Using sibling binaries in {}", self_dir.display());
        copy_with_retry(&sibling_cli, &install_dir.join("flash-r.exe"))?;
        copy_with_retry(&sibling_eng, &install_dir.join("flash-r-engine.exe"))?;
        copy_with_retry(&sibling_vid, &install_dir.join("flash-r-video.exe"))?;
    } else if sibling_zip.exists() {
        println!("  Extracting sibling flash-r-portable.zip...");
        extract_binaries_from_zip(&sibling_zip, &install_dir)?;
    } else {
        println!("  Fetching release manifest from GitHub...");
        let raw = http_get_bytes(MANIFEST_URL, 128 * 1024)?;
        let manifest: Manifest = serde_json::from_slice(&raw).map_err(|e| e.to_string())?;
        if manifest.portable_zip_url.is_empty() || manifest.portable_zip_sha256.trim().is_empty() {
            return Err("No local binaries/zip found, and remote release manifest has no published portable zip + SHA-256 yet.".into());
        }
        println!("  Downloading {}...", manifest.portable_zip_url);
        let zip_bytes = http_get_bytes(&manifest.portable_zip_url, 32 * 1024 * 1024)?;
        let actual = sha256_hex(&zip_bytes);
        if !actual.eq_ignore_ascii_case(manifest.portable_zip_sha256.trim()) {
            return Err(format!("SHA-256 mismatch! Expected {}, got {actual}.", manifest.portable_zip_sha256));
        }
        let tmp_zip = install_dir.join("flash-r-setup.zip");
        std::fs::write(&tmp_zip, &zip_bytes).map_err(|e| e.to_string())?;
        let res = extract_binaries_from_zip(&tmp_zip, &install_dir);
        let _ = std::fs::remove_file(&tmp_zip);
        res?;
    }

    println!("[3/4] Installing uninstaller & registering shortcuts...");
    let uninst = install_dir.join("uninstall.exe");
    let _ = std::fs::copy(&self_exe, &uninst);

    if add_path {
        add_to_path_dedup(&install_dir);
    }
    let cli_target = install_dir.join("flash-r.exe");
    if desktop_lnk && let Some(home) = std::env::var_os("USERPROFILE") {
        let desk = PathBuf::from(home).join("Desktop").join("Flash-R.lnk");
        create_shortcut(&desk, &cli_target, &install_dir);
    }
    if start_lnk && let Some(ad) = std::env::var_os("APPDATA") {
        let sm = PathBuf::from(ad)
            .join("Microsoft\\Windows\\Start Menu\\Programs")
            .join("Flash-R.lnk");
        create_shortcut(&sm, &cli_target, &install_dir);
    }

    println!("[4/4] Registering Uninstall metadata...");
    set_reg_sz(UNINSTALL_KEY, "DisplayName", "Flash-R")?;
    set_reg_sz(UNINSTALL_KEY, "DisplayVersion", APP_VERSION)?;
    set_reg_sz(UNINSTALL_KEY, "Publisher", "Flash-R Contributors")?;
    set_reg_sz(UNINSTALL_KEY, "InstallLocation", &install_dir.to_string_lossy())?;
    set_reg_sz(UNINSTALL_KEY, "UninstallString", &format!("\"{}\" --uninstall", uninst.display()))?;

    if enable_autostart {
        let eng = install_dir.join("flash-r-engine.exe");
        set_reg_sz(RUN_KEY, "FlashR", &format!("\"{}\" --startup", eng.display()))?;
    }

    println!("\nFlash-R installed cleanly to {}", install_dir.display());
    println!("Open a new terminal and run: flash-r");
    Ok(())
}

fn uninstall_flow(args: &[String]) -> Result<(), String> {
    let yes = args.iter().any(|a| a == "--yes" || a == "-y");
    let wipe_data = args.iter().any(|a| a == "--wipe-data");

    println!("Flash-R Uninstaller");
    if !yes && !prompt_yes_no("Remove Flash-R from this PC?", true) {
        println!("Cancelled.");
        return Ok(());
    }
    let remove_data = wipe_data || (!yes && prompt_yes_no("Also delete saved wallpapers, config, and logs?", false));

    stop_running_processes();

    let self_exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let install_dir = self_exe.parent().unwrap_or_else(|| Path::new(".")).to_path_buf();

    unsafe {
        let rk = to_wide(RUN_KEY);
        let vn = to_wide("FlashR");
        let mut hkey = HKEY::default();
        if RegOpenKeyExW(HKEY_CURRENT_USER, PCWSTR(rk.as_ptr()), Some(0), KEY_WRITE, &mut hkey).is_ok() {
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
    if remove_data && let Some(lad) = std::env::var_os("LOCALAPPDATA") {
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

    let self_str = self_exe.to_string_lossy().to_string();
    let dir_str = install_dir.to_string_lossy().to_string();
    let cmd = format!("ping -n 3 127.0.0.1 >nul & del /f /q \"{self_str}\" & rmdir \"{dir_str}\"");
    let _ = std::process::Command::new("cmd")
        .args(["/C", &cmd])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();

    println!("Flash-R has been uninstalled cleanly.");
    Ok(())
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let res = if args.iter().any(|a| matches!(a.as_str(), "--uninstall" | "-u" | "/uninstall" | "/u")) {
        uninstall_flow(&args)
    } else {
        install_flow(&args)
    };
    if let Err(e) = res {
        eprintln!("Setup error: {e}");
        std::process::exit(1);
    }
}
