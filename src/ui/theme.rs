//! Semantic color palette for the TUI.
//!
//! All UI color choices go through here so `NO_COLOR`, `--no-color`, and the
//! `theme` config key are honored in one place.

use ratatui::style::Color;

#[derive(Clone, Copy, Debug)]
pub struct Palette {
    pub accent: Color,
    pub muted: Color,
    pub ok: Color,
    pub warn: Color,
    pub err: Color,
    pub diff_add: Color,
    pub diff_del: Color,
    pub code_bg: Color,
    pub status_bg: Color,
    pub status_fg: Color,
}

impl Palette {
    pub fn dark() -> Self {
        Self {
            accent: Color::Cyan,
            muted: Color::DarkGray,
            ok: Color::Green,
            warn: Color::Yellow,
            err: Color::Red,
            diff_add: Color::Green,
            diff_del: Color::Red,
            code_bg: Color::Black,
            status_bg: Color::DarkGray,
            status_fg: Color::White,
        }
    }
    pub fn light() -> Self {
        Self {
            accent: Color::Blue,
            muted: Color::Gray,
            ok: Color::Green,
            warn: Color::Yellow,
            err: Color::Red,
            diff_add: Color::Green,
            diff_del: Color::Red,
            code_bg: Color::White,
            status_bg: Color::Gray,
            status_fg: Color::Black,
        }
    }
    pub fn mono() -> Self {
        Self {
            accent: Color::Reset,
            muted: Color::Reset,
            ok: Color::Reset,
            warn: Color::Reset,
            err: Color::Reset,
            diff_add: Color::Reset,
            diff_del: Color::Reset,
            code_bg: Color::Reset,
            status_bg: Color::Reset,
            status_fg: Color::Reset,
        }
    }
}

/// Resolve a palette from the config value ("auto"|"dark"|"light"|"mono") plus env.
pub fn resolve(cfg: &str) -> Palette {
    if std::env::var_os("NO_COLOR").is_some()
        || std::env::var("ZORVIK_NO_COLOR").ok().as_deref() == Some("1")
    {
        return Palette::mono();
    }
    match cfg {
        "dark" => Palette::dark(),
        "light" => Palette::light(),
        "mono" => Palette::mono(),
        _ => {
            // auto: best-effort from COLORFGBG, else dark.
            if let Ok(v) = std::env::var("COLORFGBG") {
                // COLORFGBG is "fg;bg"; a light bg is a small number? Heuristic: bg >= 7 -> light.
                if let Some(bg) = v.split(';').nth(1).and_then(|s| s.parse::<u8>().ok())
                    && bg >= 7
                {
                    return Palette::light();
                }
            }
            Palette::dark()
        }
    }
}
