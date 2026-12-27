use crate::tui::menu::draw_banner;
use crate::tui::terminal::{Frame, Key, TerminalGuard, progress_bar};
use crate::tui::theme::Theme;
use flash_r_common::to_wide;
use std::path::PathBuf;
use windows::Win32::UI::Controls::Dialogs::{
    GetOpenFileNameW, GetSaveFileNameW, OFN_FILEMUSTEXIST, OFN_NOCHANGEDIR, OFN_OVERWRITEPROMPT,
    OFN_PATHMUSTEXIST, OPENFILENAMEW,
};
use windows::core::PCWSTR;

/// Prompt for a UTF-8 string. Pressing `Esc` cancels and returns `None` (never wipes input).
pub fn prompt_text(
    term: &TerminalGuard,
    theme: Theme,
    title: &str,
    hint: &str,
    initial: &str,
) -> Option<String> {
    let mut buf = initial.to_string();
    loop {
        let mut f = Frame::new();
        draw_banner(&mut f, theme);
        f.line(&format!("{}{}  {}{}", theme.bold(), theme.gold(), title, theme.reset()));
        f.line(&format!("{}  {}{}", theme.gray(), hint, theme.reset()));
        f.blank();
        f.line(&format!(
            "  {}❯ {}{}▌{}",
            theme.accent(),
            theme.reset(),
            buf,
            theme.gold()
        ));
        f.blank();
        f.line(&format!(
            "{}  ⏎ confirm   Esc cancel   Backspace delete{}",
            theme.dim(),
            theme.reset()
        ));
        term.present(f.as_str());

        match term.read_key() {
            Key::Enter => return Some(buf),
            Key::Esc => return None,
            Key::Backspace => {
                buf.pop();
            }
            Key::Space => buf.push(' '),
            Key::Char(c) if !c.is_control() => buf.push(c),
            _ => {}
        }
    }
}

pub fn confirm(
    term: &TerminalGuard,
    theme: Theme,
    title: &str,
    message: &str,
) -> bool {
    let mut f = Frame::new();
    draw_banner(&mut f, theme);
    f.line(&format!("{}{}  {}{}", theme.bold(), theme.warn(), title, theme.reset()));
    f.blank();
    f.line(&format!("  {}", message));
    f.blank();
    f.line(&format!(
        "{}  Y confirm   N / Esc cancel{}",
        theme.dim(),
        theme.reset()
    ));
    term.present(f.as_str());
    loop {
        match term.read_key() {
            Key::Char('y') | Key::Char('Y') => return true,
            Key::Char('n') | Key::Char('N') | Key::Esc | Key::Char('q') | Key::Char('Q') => {
                return false;
            }
            _ => {}
        }
    }
}

pub fn show_message(term: &TerminalGuard, theme: Theme, title: &str, lines: &[String]) {
    let mut f = Frame::new();
    draw_banner(&mut f, theme);
    f.line(&format!("{}{}  {}{}", theme.bold(), theme.gold(), title, theme.reset()));
    f.blank();
    for l in lines {
        f.line(&format!("  {l}"));
    }
    f.blank();
    f.line(&format!("{}  Press any key to continue...{}", theme.dim(), theme.reset()));
    term.present(f.as_str());
    let _ = term.read_key();
}

pub fn draw_progress(term: &TerminalGuard, theme: Theme, title: &str, detail: &str, pct: u8) {
    let mut f = Frame::new();
    draw_banner(&mut f, theme);
    f.line(&format!("{}{}  {}{}", theme.bold(), theme.gold(), title, theme.reset()));
    f.blank();
    f.line(&format!("  {}{}{}", theme.accent(), progress_bar(pct, 28), theme.reset()));
    f.line(&format!("  {}{}{}", theme.gray(), detail, theme.reset()));
    term.present(f.as_str());
}

pub fn open_media_dialog() -> Option<PathBuf> {
    let filter_str = "Wallpapers (*.mp4;*.webm;*.mov;*.mkv;*.m4v;*.avi;*.wmv;*.png;*.jpg;*.jpeg;*.webp;*.bmp;*.gif;*.apng)\0*.mp4;*.webm;*.mov;*.mkv;*.m4v;*.avi;*.wmv;*.png;*.jpg;*.jpeg;*.webp;*.bmp;*.gif;*.apng\0All Files (*.*)\0*.*\0\0";
    let filter: Vec<u16> = filter_str.encode_utf16().collect();
    let title = to_wide("Select Wallpaper File — Flash-R");
    let mut file_buf = vec![0u16; 1024];
    let mut ofn = OPENFILENAMEW {
        lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
        lpstrFilter: PCWSTR(filter.as_ptr()),
        lpstrFile: windows::core::PWSTR(file_buf.as_mut_ptr()),
        nMaxFile: file_buf.len() as u32,
        lpstrTitle: PCWSTR(title.as_ptr()),
        Flags: OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR,
        ..Default::default()
    };
    unsafe {
        if GetOpenFileNameW(&mut ofn).as_bool() {
            let p = flash_r_common::from_wide_null(&file_buf);
            if !p.is_empty() {
                return Some(PathBuf::from(p));
            }
        }
    }
    None
}

pub fn save_media_dialog(default_name: &str) -> Option<PathBuf> {
    let filter_str = "Media Files (*.mp4;*.webm;*.png;*.jpg;*.gif;*.webp)\0*.mp4;*.webm;*.png;*.jpg;*.gif;*.webp\0All Files (*.*)\0*.*\0\0";
    let filter: Vec<u16> = filter_str.encode_utf16().collect();
    let title = to_wide("Export Wallpaper — Flash-R");
    let mut file_buf = vec![0u16; 1024];
    let def_w = to_wide(default_name);
    let len = def_w.len().min(file_buf.len() - 1);
    file_buf[..len].copy_from_slice(&def_w[..len]);

    let mut ofn = OPENFILENAMEW {
        lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
        lpstrFilter: PCWSTR(filter.as_ptr()),
        lpstrFile: windows::core::PWSTR(file_buf.as_mut_ptr()),
        nMaxFile: file_buf.len() as u32,
        lpstrTitle: PCWSTR(title.as_ptr()),
        Flags: OFN_OVERWRITEPROMPT | OFN_NOCHANGEDIR,
        ..Default::default()
    };
    unsafe {
        if GetSaveFileNameW(&mut ofn).as_bool() {
            let p = flash_r_common::from_wide_null(&file_buf);
            if !p.is_empty() {
                return Some(PathBuf::from(p));
            }
        }
    }
    None
}
