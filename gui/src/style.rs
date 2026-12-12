//! Colors and widget looks. The palette follows the current Omarchy theme
//! (`~/.local/state/omarchy/current/theme/colors.toml`), with a dark fallback.

use iced::widget::{button, container, scrollable, text_input};
use iced::{Background, Border, Color, Theme};
use std::path::PathBuf;
use std::sync::RwLock;
use std::time::SystemTime;

#[derive(Debug, Clone, Copy)]
pub struct Pal {
    pub bg: Color,
    pub panel: Color,
    pub raised: Color,
    pub text: Color,
    pub muted: Color,
    pub accent: Color,
    pub selected: Color,
    pub danger: Color,
    /// Backgrounds of the letter tiles, Zune style.
    pub tiles: [Color; 6],
}

const fn rgb(n: u32) -> Color {
    Color { r: ((n >> 16) & 0xff) as f32 / 255.0, g: ((n >> 8) & 0xff) as f32 / 255.0, b: (n & 0xff) as f32 / 255.0, a: 1.0 }
}

const FALLBACK: Pal = Pal {
    bg: rgb(0x101014),
    panel: rgb(0x0a0a0d),
    raised: rgb(0x1c1c24),
    text: rgb(0xf2f2f2),
    muted: rgb(0x8a8a96),
    accent: rgb(0xf0509a),
    selected: rgb(0x2a2a38),
    danger: rgb(0xed5b5a),
    tiles: [rgb(0xf0509a), rgb(0xe8772e), rgb(0x3aa0d8), rgb(0x7d82d9), rgb(0x49a36b), rgb(0xc89dc1)],
};

static PAL: RwLock<Pal> = RwLock::new(FALLBACK);

pub fn p() -> Pal {
    *PAL.read().unwrap()
}

fn theme_file() -> PathBuf {
    let home = PathBuf::from(std::env::var_os("HOME").unwrap_or_default());
    let state = std::env::var_os("XDG_STATE_HOME").map(PathBuf::from).unwrap_or_else(|| home.join(".local/state"));
    state.join("omarchy/current/theme/colors.toml")
}

/// When the theme last changed: a theme switch rewrites colors.toml.
pub fn stamp() -> Option<SystemTime> {
    std::fs::metadata(theme_file()).and_then(|m| m.modified()).ok()
}

fn hex(v: &str) -> Option<Color> {
    let v = v.trim().trim_matches('"').trim_start_matches('#');
    if v.len() != 6 {
        return None;
    }
    u32::from_str_radix(v, 16).ok().map(rgb)
}

pub fn mix(a: Color, b: Color, t: f32) -> Color {
    Color { r: a.r + (b.r - a.r) * t, g: a.g + (b.g - a.g) * t, b: a.b + (b.b - a.b) * t, a: a.a }
}

pub fn alpha(c: Color, a: f32) -> Color {
    Color { a, ..c }
}

/// Reads the Omarchy theme again.
pub fn reload() {
    let pal = std::fs::read_to_string(theme_file()).ok().and_then(|raw| {
        let get = |key: &str| raw.lines().filter_map(|l| l.split_once('=')).find(|(k, _)| k.trim() == key).and_then(|(_, v)| hex(v));
        let bg = get("background")?;
        let text = get("foreground")?;
        let accent = get("accent").or_else(|| get("blue"))?;
        let or = |key: &str, i: usize| get(key).unwrap_or(FALLBACK.tiles[i]);
        Some(Pal {
            bg,
            panel: get("dark_background").unwrap_or_else(|| mix(bg, Color::BLACK, 0.3)),
            raised: get("lighter_background").unwrap_or_else(|| mix(bg, text, 0.08)),
            text,
            muted: mix(text, bg, 0.45),
            accent,
            selected: get("selection").unwrap_or_else(|| mix(bg, accent, 0.35)),
            danger: get("red").unwrap_or(FALLBACK.danger),
            tiles: [or("magenta", 0), or("orange", 1), or("cyan", 2), or("blue", 3), or("green", 4), or("red", 5)],
        })
    });
    *PAL.write().unwrap() = pal.unwrap_or(FALLBACK);
}

pub fn theme() -> Theme {
    let p = p();
    Theme::custom(
        "Ampfin".to_string(),
        iced::theme::Palette { background: p.bg, text: p.text, primary: p.accent, success: p.accent, warning: p.accent, danger: p.danger },
    )
}

/// Black or white, whichever reads on `c`.
pub fn on(c: Color) -> Color {
    if 0.2126 * c.r + 0.7152 * c.g + 0.0722 * c.b > 0.55 {
        Color::BLACK
    } else {
        Color::WHITE
    }
}

/// The tile color of a name: always the same for the same name.
pub fn tile(name: &str) -> Color {
    let sum: u32 = name.bytes().map(|b| b as u32).sum();
    p().tiles[(sum % 6) as usize]
}

pub fn panel(_: &Theme) -> container::Style {
    container::Style { background: Some(Background::Color(p().panel)), ..container::Style::default() }
}

pub fn card(_: &Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(p().raised)),
        border: Border { radius: 10.0.into(), ..Border::default() },
        ..container::Style::default()
    }
}

/// A card that wears an accent border when it is the one picked (the cover grid).
pub fn card_on(selected: bool) -> impl Fn(&Theme) -> container::Style {
    move |_| {
        let mut style = container::Style {
            background: Some(Background::Color(p().raised)),
            border: Border { radius: 10.0.into(), ..Border::default() },
            ..container::Style::default()
        };
        if selected {
            style.border = Border { color: p().accent, width: 2.0, radius: 10.0.into() };
        }
        style
    }
}

pub fn tile_box(color: Color) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(Background::Color(color)),
        text_color: Some(on(color)),
        border: Border { radius: 6.0.into(), ..Border::default() },
        ..container::Style::default()
    }
}

fn plain(status: button::Status, selected: bool, radius: f32) -> button::Style {
    let p = p();
    let background = match status {
        _ if selected => Some(p.selected),
        button::Status::Hovered => Some(p.raised),
        button::Status::Pressed => Some(p.selected),
        _ => None,
    };
    button::Style {
        background: background.map(Background::Color),
        text_color: if matches!(status, button::Status::Disabled) { p.muted } else { p.text },
        border: Border { radius: radius.into(), ..Border::default() },
        ..button::Style::default()
    }
}

/// A row or tile that lights up under the pointer.
pub fn row(_: &Theme, status: button::Status) -> button::Style {
    plain(status, false, 8.0)
}

pub fn nav(selected: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_, status| plain(status, selected, 8.0)
}

/// Icon-like buttons: no background, the text turns accent under the pointer.
pub fn ghost(_: &Theme, status: button::Status) -> button::Style {
    let p = p();
    button::Style {
        background: None,
        text_color: match status {
            button::Status::Hovered | button::Status::Pressed => p.accent,
            button::Status::Disabled => alpha(p.muted, 0.5),
            _ => p.text,
        },
        ..button::Style::default()
    }
}

pub fn ghost_on(active: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |theme, status| {
        let mut style = ghost(theme, status);
        if active {
            style.text_color = p().accent;
        }
        style
    }
}

pub fn primary(_: &Theme, status: button::Status) -> button::Style {
    let p = p();
    let color = match status {
        button::Status::Hovered => mix(p.accent, Color::WHITE, 0.12),
        button::Status::Disabled => mix(p.accent, p.bg, 0.6),
        _ => p.accent,
    };
    button::Style {
        background: Some(Background::Color(color)),
        text_color: on(p.accent),
        border: Border { radius: 18.0.into(), ..Border::default() },
        ..button::Style::default()
    }
}

pub fn secondary(_: &Theme, status: button::Status) -> button::Style {
    let p = p();
    button::Style {
        background: Some(Background::Color(if matches!(status, button::Status::Hovered) { p.selected } else { p.raised })),
        text_color: if matches!(status, button::Status::Disabled) { p.muted } else { p.text },
        border: Border { radius: 18.0.into(), ..Border::default() },
        ..button::Style::default()
    }
}

pub fn input(_: &Theme, status: text_input::Status) -> text_input::Style {
    let p = p();
    text_input::Style {
        background: Background::Color(p.raised),
        border: Border {
            radius: 8.0.into(),
            width: 1.0,
            color: if matches!(status, text_input::Status::Focused { .. }) { p.accent } else { Color::TRANSPARENT },
        },
        icon: p.muted,
        placeholder: p.muted,
        value: p.text,
        selection: alpha(p.accent, 0.4),
    }
}

pub fn scroll(theme: &Theme, status: scrollable::Status) -> scrollable::Style {
    let mut style = scrollable::default(theme, status);
    let p = p();
    let rail = |mut rail: scrollable::Rail| {
        rail.background = None;
        rail.scroller.background = Background::Color(alpha(p.muted, 0.35));
        rail
    };
    style.vertical_rail = rail(style.vertical_rail);
    style.horizontal_rail = rail(style.horizontal_rail);
    style
}

/// Subtle album-color tinted page background (respects current Omarchy dark/light theme).
pub fn tinted_bg(tint: Option<(f32, f32, f32)>) -> impl Fn(&Theme) -> container::Style {
    move |_| {
        let p = p();
        let bg = match tint {
            Some((r, g, b)) => {
                let c = Color { r, g, b, a: 1.0 };
                let dark = 0.2126 * p.bg.r + 0.7152 * p.bg.g + 0.0722 * p.bg.b < 0.5;
                mix(p.bg, c, if dark { 0.22 } else { 0.14 })
            }
            None => p.bg,
        };
        container::Style { background: Some(Background::Color(bg)), ..container::Style::default() }
    }
}

/// Rounded colored pill badge (used for DR12, format tags, rank deltas, offline tag).
pub fn badge(bg: Color, fg: Color) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(Background::Color(bg)),
        text_color: Some(fg),
        border: Border { radius: 6.0.into(), ..Border::default() },
        ..container::Style::default()
    }
}

/// Solid bar fill for stats charts.
pub fn bar_fill(color: Color) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(Background::Color(color)),
        border: Border { radius: 3.0.into(), ..Border::default() },
        ..container::Style::default()
    }
}
