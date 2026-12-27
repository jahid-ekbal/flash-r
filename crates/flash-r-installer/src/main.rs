use std::io::{self, Write};
use std::path::{Path, PathBuf};
use windows::Win32::Foundation::LPARAM;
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
const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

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
    for exe in ["flash-r-engine.exe", "flash-r.exe"] {
        let _ = std::process::Command::new("taskkill")
            .args(["/F", "/IM", exe])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
    }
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

fn install_flow(silent_dir: Option<PathBuf>) -> Result<(), String> {
    println!("\x1b[38;2;255;213;79m");
    println!("  Flash-R Setup  ·  v{APP_VERSION}  (Apache-2.0)");
    println!("\x1b[0m");

    let default_dir = default_install_dir();
    let install_dir = if let Some(d) = silent_dir {
        d
    } else {
        print!("Install directory [{}]: ", default_dir.display());
        let _ = io::stdout().flush();
        let mut line = String::new();
        let _ = io::stdin().read_line(&mut line);
        let t = line.trim();
        if t.is_empty() {
            default_dir
        } else {
            PathBuf::from(t)
        }
    };

    let add_path = prompt_yes_no("Add Flash-R to User PATH?", true);
    let desktop_lnk = prompt_yes_no("Create Desktop shortcut?", true);
    let start_lnk = prompt_yes_no("Create Start Menu shortcut?", true);
    let enable_autostart = prompt_yes_no("Start Flash-R automatically at Windows login?", false);

    println!("[1/4] Stopping any running Flash-R processes...");
    stop_running_processes();

    println!("[2/4] Preparing {}...", install_dir.display());
    std::fs::create_dir_all(&install_dir).map_err(|e| e.to_string())?;

    let self_exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let self_dir = self_exe.parent().unwrap_or_else(|| Path::new("."));
    let mut found_local = false;

    for bin in ["flash-r.exe", "flash-r-engine.exe"] {
        let src = self_dir.join(bin);
        if src.exists() {
            std::fs::copy(&src, install_dir.join(bin)).map_err(|e| format!("Copy {bin}: {e}"))?;
            found_local = true;
        }
    }
    if !found_local {
        return Err(
            "Place flash-r.exe and flash-r-engine.exe beside Flash-R-Installer.exe or extract flash-r-portable.zip."
                .to_string(),
        );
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
    set_reg_sz(
        UNINSTALL_KEY,
        "UninstallString",
        &format!("\"{}\" --uninstall", uninst.display()),
    )?;

    if enable_autostart {
        let eng = install_dir.join("flash-r-engine.exe");
        set_reg_sz(RUN_KEY, "FlashR", &format!("\"{}\" --startup", eng.display()))?;
    }

    println!("\nFlash-R installed cleanly to {}", install_dir.display());
    println!("Open a new terminal and run: flash-r");
    Ok(())
}

fn uninstall_flow(wipe_data: bool) -> Result<(), String> {
    println!("Flash-R Uninstaller");
    if !prompt_yes_no("Remove Flash-R from this PC?", true) {
        println!("Cancelled.");
        return Ok(());
    }
    let remove_data = wipe_data || prompt_yes_no("Also delete saved wallpapers, config, and logs?", false);

    stop_running_processes();

    let self_exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let install_dir = self_exe.parent().unwrap_or_else(|| Path::new(".")).to_path_buf();

    // Remove autostart key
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

    for f in ["flash-r.exe", "flash-r-engine.exe", "flash-r.exe.old", "flash-r-engine.exe.old"] {
        let _ = std::fs::remove_file(install_dir.join(f));
    }

    // Schedule clean self-delete of uninstall.exe and empty install directory via delayed helper.
    let self_str = self_exe.to_string_lossy().to_string();
    let dir_str = install_dir.to_string_lossy().to_string();
    let cmd = format!(
        "ping -n 3 127.0.0.1 >nul & del /f /q \"{self_str}\" & rmdir \"{dir_str}\""
    );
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
        let wipe = args.iter().any(|a| a == "--wipe-data");
        uninstall_flow(wipe)
    } else {
        install_flow(None)
    };
    if let Err(e) = res {
        eprintln!("Setup error: {e}");
        std::process::exit(1);
    }
}
