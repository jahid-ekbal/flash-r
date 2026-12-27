use flash_r_common::config::AutoPauseMode;
use flash_r_common::to_wide;
use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW, Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyMenu, GetCursorPos, LoadIconW, MF_CHECKED, MF_GRAYED,
    MF_POPUP, MF_SEPARATOR, MF_STRING, SetForegroundWindow, TPM_BOTTOMALIGN, TPM_LEFTALIGN,
    TPM_NONOTIFY, TPM_RETURNCMD, TrackPopupMenu,
};
use windows::core::PCWSTR;

pub const WM_TRAY_ICON: u32 = 0x0400 + 42;
pub const CMD_OPEN_CLI: usize = 101;
pub const CMD_TOGGLE_PAUSE: usize = 102;
pub const CMD_TOGGLE_MUTE: usize = 103;
pub const CMD_EXIT: usize = 105;
pub const CMD_PAUSE_MAX_FS: usize = 201;
pub const CMD_PAUSE_FS_ONLY: usize = 202;
pub const CMD_PAUSE_FOCUSED: usize = 203;
pub const CMD_PAUSE_NEVER: usize = 204;

pub struct TrayIcon {
    hwnd: HWND,
    added: bool,
}

impl TrayIcon {
    pub fn create(hwnd: HWND) -> Self {
        let mut tray = Self { hwnd, added: false };
        tray.add_icon();
        tray
    }

    pub fn recreate(&mut self) {
        self.remove_icon();
        self.add_icon();
    }

    fn add_icon(&mut self) {
        unsafe {
            let hinst = GetModuleHandleW(None).unwrap_or_default();
            let hicon = LoadIconW(Some(hinst.into()), PCWSTR(101 as *const u16))
                .or_else(|_| LoadIconW(None, windows::Win32::UI::WindowsAndMessaging::IDI_APPLICATION))
                .unwrap_or_default();

            let mut nid = NOTIFYICONDATAW {
                cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
                hWnd: self.hwnd,
                uID: 1,
                uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
                uCallbackMessage: WM_TRAY_ICON,
                hIcon: hicon,
                ..Default::default()
            };
            let tip = to_wide("Flash-R · Live Wallpaper");
            let copy_len = tip.len().min(nid.szTip.len());
            nid.szTip[..copy_len].copy_from_slice(&tip[..copy_len]);
            self.added = Shell_NotifyIconW(NIM_ADD, &nid).as_bool();
        }
    }

    fn remove_icon(&mut self) {
        if !self.added {
            return;
        }
        unsafe {
            let nid = NOTIFYICONDATAW {
                cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
                hWnd: self.hwnd,
                uID: 1,
                ..Default::default()
            };
            let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
        }
        self.added = false;
    }

    pub fn show_menu(
        &self,
        manual_paused: bool,
        muted: bool,
        pause_mode: AutoPauseMode,
    ) -> usize {
        unsafe {
            let Ok(menu) = CreatePopupMenu() else {
                return 0;
            };
            let Ok(sub) = CreatePopupMenu() else {
                let _ = DestroyMenu(menu);
                return 0;
            };

            let hdr = to_wide("Flash-R · Live Wallpaper");
            let _ = AppendMenuW(menu, MF_STRING | MF_GRAYED, 0, PCWSTR(hdr.as_ptr()));
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);

            let open = to_wide("Open Flash-R");
            let _ = AppendMenuW(menu, MF_STRING, CMD_OPEN_CLI, PCWSTR(open.as_ptr()));

            let pause_txt = to_wide(if manual_paused { "Resume Wallpaper" } else { "Pause Wallpaper" });
            let _ = AppendMenuW(menu, MF_STRING, CMD_TOGGLE_PAUSE, PCWSTR(pause_txt.as_ptr()));

            let mute_txt = to_wide("Mute Audio");
            let mute_flags = if muted { MF_STRING | MF_CHECKED } else { MF_STRING };
            let _ = AppendMenuW(menu, mute_flags, CMD_TOGGLE_MUTE, PCWSTR(mute_txt.as_ptr()));

            for (cmd, label, active) in [
                (CMD_PAUSE_MAX_FS, "Maximized + Fullscreen (Default)", pause_mode == AutoPauseMode::MaximizedFullscreen),
                (CMD_PAUSE_FS_ONLY, "Fullscreen Only", pause_mode == AutoPauseMode::FullscreenOnly),
                (CMD_PAUSE_FOCUSED, "When Any App Focused", pause_mode == AutoPauseMode::ForegroundFocused),
                (CMD_PAUSE_NEVER, "Never Pause", pause_mode == AutoPauseMode::Never),
            ] {
                let w = to_wide(label);
                let flags = if active { MF_STRING | MF_CHECKED } else { MF_STRING };
                let _ = AppendMenuW(sub, flags, cmd, PCWSTR(w.as_ptr()));
            }
            let sub_hdr = to_wide("Auto-Pause Mode");
            let _ = AppendMenuW(menu, MF_POPUP, sub.0 as usize, PCWSTR(sub_hdr.as_ptr()));

            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
            let exit_txt = to_wide("Exit Flash-R");
            let _ = AppendMenuW(menu, MF_STRING, CMD_EXIT, PCWSTR(exit_txt.as_ptr()));

            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            let _ = SetForegroundWindow(self.hwnd);
            let choice = TrackPopupMenu(
                menu,
                TPM_LEFTALIGN | TPM_BOTTOMALIGN | TPM_RETURNCMD | TPM_NONOTIFY,
                pt.x,
                pt.y,
                None,
                self.hwnd,
                None,
            );
            let _ = DestroyMenu(sub);
            let _ = DestroyMenu(menu);
            choice.0 as usize
        }
    }
}

impl Drop for TrayIcon {
    fn drop(&mut self) {
        self.remove_icon();
    }
}
