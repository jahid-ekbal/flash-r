use crate::tui::terminal::{Frame, Key, TerminalGuard};
use crate::tui::theme::{BANNER_LINES, Theme};
use flash_r_common::APP_VERSION;

#[derive(Debug, Clone)]
pub struct MenuItem {
    pub label: String,
    pub hint: String,
    pub enabled: bool,
}

impl MenuItem {
    pub fn new(label: impl Into<String>, hint: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            hint: hint.into(),
            enabled: true,
        }
    }

    pub fn disabled(label: impl Into<String>, hint: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            hint: hint.into(),
            enabled: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MenuOutcome {
    Selected(usize),
    Hotkey(char, usize),
    Cancel,
}

pub fn draw_banner(f: &mut Frame, theme: Theme) {
    for (i, line) in BANNER_LINES.iter().enumerate() {
        let col = if i < 2 { theme.gold() } else { theme.accent() };
        f.line(&format!("{col}{line}{}", theme.reset()));
    }
    f.line(&format!(
        "{}   ultra-light live wallpaper engine  ·  v{}{}",
        theme.gray(),
        APP_VERSION,
        theme.reset()
    ));
    f.blank();
}

/// Interactive menu supporting `↑`/`↓`/`W`/`S`, `Enter`/`Space`, `Esc`/`Q`,
/// `←`/`→` mapped to `'a'`/`'d'`, and case-insensitive hotkeys.
pub fn run_menu(
    term: &TerminalGuard,
    theme: Theme,
    title: &str,
    subtitles: &[String],
    items: &[MenuItem],
    footer: &str,
    hotkeys: &str,
    initial_selected: usize,
) -> MenuOutcome {
    let mut selected = initial_selected.min(items.len().saturating_sub(1));
    if !items.is_empty() && !items[selected].enabled {
        if let Some(idx) = items.iter().position(|x| x.enabled) {
            selected = idx;
        }
    }

    let hk_lower: String = hotkeys.to_ascii_lowercase();

    loop {
        let (_cols, rows) = term.size();
        let mut f = Frame::new();
        draw_banner(&mut f, theme);
        f.line(&format!("{}{}  {}{}", theme.bold(), theme.gold(), title, theme.reset()));
        for s in subtitles {
            f.line(&format!("{}  {}{}", theme.gray(), s, theme.reset()));
        }
        f.blank();

        let chrome = 8 + 1 + subtitles.len() + 3;
        let budget = rows.saturating_sub(chrome).max(4);
        let vis = budget.saturating_sub(2).max(1).min(items.len().max(1));

        let mut start = selected.saturating_sub(vis / 2);
        if start + vis > items.len() {
            start = items.len().saturating_sub(vis);
        }
        let end = (start + vis).min(items.len());

        if start > 0 {
            f.line(&format!("{}    ▲ {} more{}", theme.dim(), start, theme.reset()));
        }
        for (idx, item) in items.iter().enumerate().take(end).skip(start) {
            if idx == selected {
                let hint = if item.hint.is_empty() {
                    String::new()
                } else {
                    format!("   {}{}{}", theme.gray(), item.hint, theme.reset())
                };
                f.line(&format!(
                    "  {}{}❯ {}{} {} {}{}",
                    theme.bold(),
                    theme.gold(),
                    theme.reset(),
                    theme.selected_style(),
                    item.label,
                    theme.reset(),
                    hint
                ));
            } else {
                let color = if item.enabled { "" } else { theme.dim() };
                let hint = if item.hint.is_empty() {
                    String::new()
                } else {
                    format!("   {}{}{}", theme.dim(), item.hint, theme.reset())
                };
                f.line(&format!("    {color}{}{}{}", item.label, theme.reset(), hint));
            }
        }
        if end < items.len() {
            f.line(&format!(
                "{}    ▼ {} more{}",
                theme.dim(),
                items.len() - end,
                theme.reset()
            ));
        }

        f.blank();
        f.line(&format!("{}  {}{}", theme.dim(), footer, theme.reset()));
        term.present(f.as_str());

        match term.read_key() {
            Key::Up | Key::Char('w') | Key::Char('W') => {
                selected = move_selection(items, selected, -1);
            }
            Key::Down | Key::Char('s') | Key::Char('S') => {
                selected = move_selection(items, selected, 1);
            }
            Key::Left => {
                if hk_lower.contains('a') {
                    return MenuOutcome::Hotkey('a', selected);
                }
            }
            Key::Right => {
                if hk_lower.contains('d') {
                    return MenuOutcome::Hotkey('d', selected);
                }
            }
            Key::Enter | Key::Space => {
                if let Some(it) = items.get(selected)
                    && it.enabled
                {
                    return MenuOutcome::Selected(selected);
                }
            }
            Key::Esc | Key::Char('q') | Key::Char('Q') => return MenuOutcome::Cancel,
            Key::Char(c) => {
                let lc = c.to_ascii_lowercase();
                if hk_lower.contains(lc) {
                    return MenuOutcome::Hotkey(lc, selected);
                }
            }
            _ => {}
        }
    }
}

fn move_selection(items: &[MenuItem], current: usize, delta: isize) -> usize {
    if items.is_empty() {
        return 0;
    }
    let len = items.len() as isize;
    let mut idx = current as isize;
    for _ in 0..items.len() {
        idx = (idx + delta).rem_euclid(len);
        if items[idx as usize].enabled {
            return idx as usize;
        }
    }
    current
}
