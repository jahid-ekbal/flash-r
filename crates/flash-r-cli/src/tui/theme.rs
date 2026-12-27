/// Electric Amber / Lightning Gold + Soft Gray palette for Flash-R.
/// Falls back cleanly to standard 16-color ANSI codes when TrueColor is unavailable.
#[derive(Clone, Copy)]
pub struct Theme {
    pub true_color: bool,
}

#[allow(dead_code)]
impl Theme {
    pub fn detect() -> Self {
        let colorterm = std::env::var("COLORTERM").unwrap_or_default().to_ascii_lowercase();
        let wt = std::env::var_os("WT_SESSION").is_some();
        let tc = wt || colorterm.contains("truecolor") || colorterm.contains("24bit");
        Self { true_color: tc }
    }

    pub fn reset(self) -> &'static str {
        "\x1b[0m"
    }

    pub fn bold(self) -> &'static str {
        "\x1b[1m"
    }

    pub fn invert(self) -> &'static str {
        "\x1b[7m"
    }

    /// Electric Amber (#FFB300)
    pub fn accent(self) -> &'static str {
        if self.true_color {
            "\x1b[38;2;255;179;0m"
        } else {
            "\x1b[33m"
        }
    }

    /// Lightning Gold (#FFD54F)
    pub fn gold(self) -> &'static str {
        if self.true_color {
            "\x1b[38;2;255;213;79m"
        } else {
            "\x1b[93m"
        }
    }

    /// Soft Gray (#9AA0A6)
    pub fn gray(self) -> &'static str {
        if self.true_color {
            "\x1b[38;2;154;160;166m"
        } else {
            "\x1b[37m"
        }
    }

    /// Muted Slate (#5F6368)
    pub fn dim(self) -> &'static str {
        if self.true_color {
            "\x1b[38;2;95;99;104m"
        } else {
            "\x1b[90m"
        }
    }

    /// Success Mint (#4ADE80)
    pub fn ok(self) -> &'static str {
        if self.true_color {
            "\x1b[38;2;74;222;128m"
        } else {
            "\x1b[92m"
        }
    }

    /// Warning Orange (#FB923C)
    pub fn warn(self) -> &'static str {
        if self.true_color {
            "\x1b[38;2;251;146;60m"
        } else {
            "\x1b[91m"
        }
    }

    /// Error Coral Red (#F87171)
    pub fn err(self) -> &'static str {
        if self.true_color {
            "\x1b[38;2;248;113;113m"
        } else {
            "\x1b[31m"
        }
    }

    /// Highlight background for selected menu rows.
    pub fn selected_style(self) -> &'static str {
        if self.true_color {
            "\x1b[1;38;2;16;18;22;48;2;255;179;0m"
        } else {
            "\x1b[1;7;93m"
        }
    }
}

pub const BANNER_LINES: &[&str] = &[
    "  ███████╗██╗      █████╗ ███████╗██╗  ██╗      ██████╗ ",
    "  ██╔════╝██║     ██╔══██╗██╔════╝██║  ██║      ██╔══██╗",
    "  █████╗  ██║     ███████║███████╗███████║█████╗██████╔╝",
    "  ██╔══╝  ██║     ██╔══██║╚════██║██╔══██║╚════╝██╔══██╗",
    "  ██║     ███████╗██║  ██║███████║██║  ██║      ██║  ██║",
    "  ╚═╝     ╚══════╝╚═╝  ╚═╝╚══════╝╚═╝  ╚═╝      ╚═╝  ╚═╝",
];
