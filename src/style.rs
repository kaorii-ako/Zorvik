//! The one design language for everything zorvik prints outside the TUI canvas:
//! installer-style output, the setup wizard, `doctor`, and CLI errors.
//!
//! Rules (SHIP_PLAN.md §3):
//! - honor `NO_COLOR` / `ZORVIK_NO_COLOR=1` / `TERM=dumb` / non-TTY stdout (plain lines);
//! - truecolor when `COLORTERM` says so, 16-color fallback otherwise;
//! - glyphs are the same everywhere: ✓ done · ✗ failed · ▸ current · · pending · ! warning · → fix;
//! - every user-facing error goes through [`error`]: one ✗ headline, one plain sentence of why,
//!   then 1–3 `→` actions that are exact commands.

use std::io::IsTerminal;

/// Truecolor periwinkle; 16-color terminals fall back to cyan.
const ACCENT_RGB: (u8, u8, u8) = (143, 156, 243);

fn truecolor() -> bool {
    matches!(
        std::env::var("COLORTERM").ok().as_deref(),
        Some("truecolor") | Some("24bit")
    )
}

/// Should we emit ANSI at all? False when piped, NO_COLOR, TERM=dumb, or ZORVIK_NO_COLOR=1.
pub fn color() -> bool {
    if std::env::var_os("NO_COLOR").is_some()
        || std::env::var("ZORVIK_NO_COLOR").ok().as_deref() == Some("1")
        || std::env::var("TERM").ok().as_deref() == Some("dumb")
        || std::env::var_os("ZORVIK_TUI").is_some()
    {
        return false;
    }
    std::io::stdout().is_terminal()
}

fn wrap(code: &str, s: &str) -> String {
    if color() {
        format!("{code}{s}\x1b[0m")
    } else {
        s.to_string()
    }
}

/// Accent color (periwinkle in truecolor, cyan otherwise).
pub fn accent_color() -> &'static str {
    if color() && truecolor() {
        // caller cannot pass dynamic code, so build via wrap_rgb instead
        ""
    } else {
        "\x1b[36m"
    }
}

pub fn accent(s: &str) -> String {
    if color() && truecolor() {
        let (r, g, b) = ACCENT_RGB;
        wrap(&format!("\x1b[38;2;{r};{g};{b}m"), s)
    } else {
        wrap("\x1b[36m", s)
    }
}

pub fn bold(s: &str) -> String {
    wrap("\x1b[1m", s)
}

pub fn green(s: &str) -> String {
    wrap("\x1b[32m", s)
}

pub fn yellow(s: &str) -> String {
    wrap("\x1b[33m", s)
}

pub fn red(s: &str) -> String {
    wrap("\x1b[31m", s)
}

pub fn cyan(s: &str) -> String {
    wrap("\x1b[36m", s)
}

pub fn dim(s: &str) -> String {
    wrap("\x1b[2m", s)
}

/// `✓ text` in green.
pub fn ok(s: &str) -> String {
    wrap("\x1b[32m", &format!("✓ {s}"))
}

/// `✗ text` in red.
pub fn fail(s: &str) -> String {
    wrap("\x1b[31m", &format!("✗ {s}"))
}

/// Alias used by the wizard.
pub use fail as bad;

/// `! text` in amber.
pub fn warn(s: &str) -> String {
    wrap("\x1b[33m", &format!("! {s}"))
}

/// `→ text` in muted grey; a suggested fix.
pub fn hint(s: &str) -> String {
    wrap("\x1b[90m", &format!("→ {s}"))
}

/// Section heading: accent + bold.
pub fn heading(s: &str) -> String {
    bold(&accent(s))
}

/// Aligned `key   value` row (key padded to 14 columns).
pub fn kv(key: &str, value: &str) -> String {
    format!("{:<14}{value}", key)
}

/// Terminal width for wrapping; $COLUMNS else 80.
pub fn width() -> usize {
    std::env::var("COLUMNS")
        .ok()
        .and_then(|v| v.parse().ok())
        .filter(|n: &usize| *n >= 20)
        .unwrap_or(80)
}

/// Middle-truncate long ids/paths: `unsloth/Qwen4-35B-…-GGUF:Q4_K_M`.
pub fn truncate_mid(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let keep = max.saturating_sub(1);
    let head = keep / 2;
    let tail = keep - head;
    let mut out: String = s.chars().take(head).collect();
    out.push('…');
    out.extend(s.chars().rev().take(tail).collect::<String>().chars().rev());
    out
}

/// The one error format (SHIP_PLAN.md §3).
///
/// ```text
///  ✗ headline
///    plain sentence of why.
///
///    → exact command 1
///    → exact command 2
/// ```
pub fn error(headline: &str, why: &str, actions: &[&str]) -> String {
    let mut out = String::new();
    out.push_str(&fail(headline));
    out.push('\n');
    out.push_str(&format!("   {why}\n"));
    if !actions.is_empty() {
        out.push('\n');
        for a in actions {
            out.push_str(&format!("   {}\n", hint(a)));
        }
    }
    out
}

/// Print a §3-formatted error to stderr (no trailing blank line handling needed).
pub fn print_error(headline: &str, why: &str, actions: &[&str]) {
    eprint!("{}", error(headline, why, actions));
}

use ratatui::style::{Color, Modifier, Style};

#[derive(Clone, Copy, Debug)]
pub struct Theme {
    pub accent: Color,
    pub ok: Color,
    pub err: Color,
    pub warn: Color,
    pub muted: Color,
    pub code: Color,
}

impl Theme {
    pub const TRUE: Theme = Theme {
        accent: Color::Rgb(0x7C, 0x9C, 0xF5),
        ok: Color::Rgb(0x6F, 0xBF, 0x8B),
        err: Color::Rgb(0xE0, 0x6C, 0x75),
        warn: Color::Rgb(0xD9, 0xA4, 0x4A),
        muted: Color::Rgb(0x7F, 0x86, 0x96),
        code: Color::Rgb(0x5F, 0xB3, 0xB3),
    };
    pub const ANSI: Theme = Theme {
        accent: Color::Blue,
        ok: Color::Green,
        err: Color::Red,
        warn: Color::Yellow,
        muted: Color::DarkGray,
        code: Color::Cyan,
    };
    pub const NONE: Theme = Theme {
        accent: Color::Reset,
        ok: Color::Reset,
        err: Color::Reset,
        warn: Color::Reset,
        muted: Color::Reset,
        code: Color::Reset,
    };

    pub fn detect() -> Theme {
        if std::env::var_os("NO_COLOR").is_some_and(|v| !v.is_empty())
            || std::env::var("ZORVIK_NO_COLOR").ok().as_deref() == Some("1")
            || std::env::var("TERM").ok().as_deref() == Some("dumb")
        {
            return Self::NONE;
        }
        match std::env::var("COLORTERM").as_deref() {
            Ok("truecolor" | "24bit") => Self::TRUE,
            _ => Self::ANSI,
        }
    }

    pub fn from_config(theme: &str) -> Theme {
        match theme {
            "mono" => Self::NONE,
            _ => Self::detect(),
        }
    }

    pub fn dim(&self) -> Style {
        Style::new().fg(self.muted)
    }

    pub fn title(&self) -> Style {
        Style::new().fg(self.accent).add_modifier(Modifier::BOLD)
    }
}
