use flash_r_common::to_wide;
use std::io::{self, Write};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::Console::{
    CONSOLE_MODE, CONSOLE_SCREEN_BUFFER_INFO, ENABLE_PROCESSED_OUTPUT,
    ENABLE_VIRTUAL_TERMINAL_PROCESSING, GetConsoleMode, GetConsoleOutputCP,
    GetConsoleScreenBufferInfo, GetStdHandle, ReadConsoleInputW, STD_INPUT_HANDLE,
    STD_OUTPUT_HANDLE, SetConsoleMode, SetConsoleOutputCP, SetConsoleTitleW,
    ENABLE_EXTENDED_FLAGS, ENABLE_WINDOW_INPUT, INPUT_RECORD, KEY_EVENT,
};
use windows::core::PCWSTR;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Key {
    Up,
    Down,
    Left,
    Right,
    Enter,
    Space,
    Esc,
    Backspace,
    Char(char),
    Other,
}

pub struct TerminalGuard {
    orig_out_mode: CONSOLE_MODE,
    orig_in_mode: CONSOLE_MODE,
    orig_cp: u32,
    stdout_h: HANDLE,
    stdin_h: HANDLE,
}

impl TerminalGuard {
    pub fn enter(title: &str) -> Self {
        unsafe {
            let stdout_h = GetStdHandle(STD_OUTPUT_HANDLE).unwrap_or_default();
            let stdin_h = GetStdHandle(STD_INPUT_HANDLE).unwrap_or_default();
            let mut orig_out_mode = CONSOLE_MODE(0);
            let mut orig_in_mode = CONSOLE_MODE(0);
            let _ = GetConsoleMode(stdout_h, &mut orig_out_mode);
            let _ = GetConsoleMode(stdin_h, &mut orig_in_mode);
            let orig_cp = GetConsoleOutputCP();

            let _ = SetConsoleMode(
                stdout_h,
                CONSOLE_MODE(
                    orig_out_mode.0 | ENABLE_VIRTUAL_TERMINAL_PROCESSING.0 | ENABLE_PROCESSED_OUTPUT.0,
                ),
            );
            let _ = SetConsoleMode(
                stdin_h,
                CONSOLE_MODE(ENABLE_EXTENDED_FLAGS.0 | ENABLE_WINDOW_INPUT.0),
            );
            let _ = SetConsoleOutputCP(65001);
            let title_w = to_wide(title);
            let _ = SetConsoleTitleW(PCWSTR(title_w.as_ptr()));

            let mut out = io::stdout();
            let _ = write!(out, "\x1b[?1049h\x1b[2J\x1b[3J\x1b[H\x1b[?25l");
            let _ = out.flush();

            Self {
                orig_out_mode,
                orig_in_mode,
                orig_cp,
                stdout_h,
                stdin_h,
            }
        }
    }

    pub fn size(&self) -> (usize, usize) {
        unsafe {
            let mut info = CONSOLE_SCREEN_BUFFER_INFO::default();
            if GetConsoleScreenBufferInfo(self.stdout_h, &mut info).is_ok() {
                let w = (info.srWindow.Right - info.srWindow.Left + 1).max(40) as usize;
                let h = (info.srWindow.Bottom - info.srWindow.Top + 1).max(16) as usize;
                return (w, h);
            }
        }
        (100, 30)
    }

    /// Block until a meaningful keyboard event arrives (full Unicode & arrow support).
    pub fn read_key(&self) -> Key {
        let mut rec = [INPUT_RECORD::default(); 1];
        let mut read = 0u32;
        loop {
            let ok = unsafe { ReadConsoleInputW(self.stdin_h, &mut rec, &mut read).is_ok() };
            if !ok || read == 0 {
                std::thread::sleep(std::time::Duration::from_millis(16));
                continue;
            }
            if rec[0].EventType != KEY_EVENT as u16 {
                continue;
            }
            let ke = unsafe { rec[0].Event.KeyEvent };
            if !ke.bKeyDown.as_bool() {
                continue;
            }
            let vk = ke.wVirtualKeyCode;
            let ch = unsafe { ke.uChar.UnicodeChar };
            return match vk {
                0x26 => Key::Up,
                0x28 => Key::Down,
                0x25 => Key::Left,
                0x27 => Key::Right,
                0x0D => Key::Enter,
                0x1B => Key::Esc,
                0x08 => Key::Backspace,
                0x20 => Key::Space,
                _ if ch != 0 => {
                    if let Some(c) = char::from_u32(ch as u32) {
                        if c == '\r' || c == '\n' {
                            Key::Enter
                        } else if c == ' ' {
                            Key::Space
                        } else {
                            Key::Char(c)
                        }
                    } else {
                        Key::Other
                    }
                }
                _ => Key::Other,
            };
        }
    }

    /// Poll for a key press without blocking (used by in-console video preview).
    pub fn poll_key(&self) -> Option<Key> {
        unsafe {
            let mut events = 0u32;
            if windows::Win32::System::Console::GetNumberOfConsoleInputEvents(
                self.stdin_h,
                &mut events,
            )
            .is_err()
                || events == 0
            {
                return None;
            }
            let mut rec = [INPUT_RECORD::default(); 1];
            let mut read = 0u32;
            if ReadConsoleInputW(self.stdin_h, &mut rec, &mut read).is_ok() && read > 0 {
                if rec[0].EventType == KEY_EVENT as u16 {
                    let ke = rec[0].Event.KeyEvent;
                    if ke.bKeyDown.as_bool() {
                        return Some(match ke.wVirtualKeyCode {
                            0x1B => Key::Esc,
                            0x0D => Key::Enter,
                            0x20 => Key::Space,
                            _ => {
                                let ch = ke.uChar.UnicodeChar;
                                char::from_u32(ch as u32)
                                    .map(Key::Char)
                                    .unwrap_or(Key::Other)
                            }
                        });
                    }
                }
            }
        }
        None
    }

    /// Present a full double-buffered frame in a single write to prevent flicker.
    pub fn present(&self, frame: &str) {
        let mut out = io::stdout().lock();
        let _ = write!(out, "\x1b[?25l\x1b[H{frame}\x1b[0J");
        let _ = out.flush();
    }
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        let mut out = io::stdout();
        let _ = write!(out, "\x1b[0m\x1b[?25h\x1b[?1049l");
        let _ = out.flush();
        unsafe {
            let _ = SetConsoleOutputCP(self.orig_cp);
            let _ = SetConsoleMode(self.stdout_h, self.orig_out_mode);
            let _ = SetConsoleMode(self.stdin_h, self.orig_in_mode);
        }
    }
}

/// Helper to build ANSI lines cleanly with erase-to-EOL.
#[derive(Default)]
pub struct Frame {
    buf: String,
}

impl Frame {
    pub fn new() -> Self {
        Self {
            buf: String::with_capacity(4096),
        }
    }

    pub fn line(&mut self, s: &str) {
        self.buf.push_str(s);
        self.buf.push_str("\x1b[K\r\n");
    }

    pub fn blank(&mut self) {
        self.buf.push_str("\x1b[K\r\n");
    }

    pub fn as_str(&self) -> &str {
        &self.buf
    }
}

pub fn progress_bar(pct: u8, width: usize) -> String {
    let clamped = pct.min(100) as usize;
    let filled = clamped * width / 100;
    let mut s = String::with_capacity(width + 8);
    s.push('[');
    for i in 0..width {
        s.push(if i < filled { '█' } else { '░' });
    }
    s.push_str(&format!("] {:3}%", clamped));
    s
}
