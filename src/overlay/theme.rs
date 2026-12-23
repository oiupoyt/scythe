//! Colours, fonts and window geometry.

use super::*;

/// The lightest of the dark surfaces that text is drawn on.
pub const TEXT_SURFACE: Color32 = Color32::from_rgb(40, 44, 52);
/// Window body of the settings and clips windows.
pub const WINDOW: Color32 = Color32::from_rgb(21, 25, 30);
pub const WINDOW_STROKE: Color32 = Color32::from_rgb(40, 48, 60);
/// A row or card inside a window.
pub const ROW: Color32 = Color32::from_rgb(25, 30, 34);
pub const ROW_HOVER: Color32 = Color32::from_rgb(32, 38, 48);
/// The HUD cards and buttons. Nearly opaque, so the labels on them
/// stay readable over a bright game frame.
pub const HUD_TILE: Color32 = Color32::from_rgba_premultiplied(0, 0, 0, 225);
pub const BUTTON: Color32 = Color32::from_rgb(24, 28, 35);
pub const BUTTON_STROKE: Color32 = Color32::from_rgb(42, 50, 62);
pub const TEXT_DIM: Color32 = Color32::from_rgb(180, 185, 190);
pub const TEXT_FAINT: Color32 = Color32::from_rgb(150, 158, 170);
/// Recording is red whatever the accent is.
pub const RECORD: Color32 = Color32::from_rgb(229, 35, 46);

/// The accent themes offered in Settings: config value, label, colour.
pub(crate) const ACCENT_PALETTE: [(&str, &str, Color32); 8] = [
    ("amd", "AMD Red", Color32::from_rgb(221, 0, 49)),
    ("nvidia", "NVIDIA Green", Color32::from_rgb(118, 185, 0)),
    ("intel", "Intel Blue", Color32::from_rgb(8, 109, 183)),
    ("blue", "Charming Blue", Color32::from_rgb(56, 189, 248)),
    ("green", "Emerald Green", Color32::from_rgb(34, 197, 94)),
    ("yellow", "Solar Yellow", Color32::from_rgb(250, 204, 21)),
    ("purple", "Royal Purple", Color32::from_rgb(168, 85, 247)),
    ("pink", "Neon Pink", Color32::from_rgb(244, 63, 94)),
];

/// WCAG relative luminance of an opaque colour.
pub(crate) fn relative_luminance(c: Color32) -> f32 {
    let linear = |v: u8| {
        let s = v as f32 / 255.0;
        if s <= 0.03928 { s / 12.92 } else { ((s + 0.055) / 1.055).powf(2.4) }
    };
    0.2126 * linear(c.r()) + 0.7152 * linear(c.g()) + 0.0722 * linear(c.b())
}

/// WCAG contrast ratio between two opaque colours, from 1 to 21.
pub(crate) fn contrast_ratio(a: Color32, b: Color32) -> f32 {
    let (la, lb) = (relative_luminance(a), relative_luminance(b));
    (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
}

/// The colour to draw accent-coloured text in: the accent itself when it
/// reads at 4.5:1 on the panels, otherwise lightened until it does.
pub(crate) fn readable_accent(accent: Color32) -> Color32 {
    let mut colour = accent;
    let mut towards_white = 0.0_f32;
    while contrast_ratio(colour, theme::TEXT_SURFACE) < 4.5 && towards_white < 1.0 {
        towards_white += 0.05;
        let lift = |v: u8| (v as f32 + (255.0 - v as f32) * towards_white).round() as u8;
        colour = Color32::from_rgb(lift(accent.r()), lift(accent.g()), lift(accent.b()));
    }
    colour
}

/// Where the settings and clips windows sit: centred under the top bar, as
/// large as the screen comfortably allows.
pub(crate) fn modal_rect_for(screen: Vec2) -> egui::Rect {
    let top_bar = 48.0_f32;
    let below_bar = (screen.y - top_bar).max(0.0);
    let w = (screen.x * 0.5).clamp(700.0, 980.0).min((screen.x - 24.0).max(0.0));
    let h = (below_bar * 0.84).clamp(440.0, 880.0).min((below_bar - 16.0).max(0.0));
    let x = ((screen.x - w) * 0.5).floor();
    let y = (top_bar + (below_bar - h) * 0.5).floor();
    egui::Rect::from_min_size(egui::pos2(x, y), egui::vec2(w, h))
}

pub fn resolve_accent_color(accent: &str) -> Color32 {
    let trimmed = accent.trim();
    if trimmed.starts_with('#') && trimmed.len() == 7
        && let (Ok(r), Ok(g), Ok(b)) = (
            u8::from_str_radix(&trimmed[1..3], 16),
            u8::from_str_radix(&trimmed[3..5], 16),
            u8::from_str_radix(&trimmed[5..7], 16),
        ) {
            return Color32::from_rgb(r, g, b);
    }
    let name = trimmed.to_lowercase();
    if let Some((_, _, colour)) = ACCENT_PALETTE.iter().find(|(key, _, _)| *key == name) {
        return *colour;
    }
    // Names older configs may hold.
    match name.as_str() {
        "red" | "crimson" => Color32::from_rgb(221, 0, 49),
        "emerald" => Color32::from_rgb(34, 197, 94),
        "sapphire" => Color32::from_rgb(8, 109, 183),
        "lime" => Color32::from_rgb(163, 230, 53),
        "solar" => Color32::from_rgb(250, 204, 21),
        "amber" | "orange" => Color32::from_rgb(245, 158, 11),
        "rose" => Color32::from_rgb(244, 63, 94),
        "violet" => Color32::from_rgb(168, 85, 247),
        _ => Color32::from_rgb(221, 0, 49),
    }
}

/// Text colour for a label drawn on a fill of `accent`: dark on the bright
/// accents, white on the dark ones.
pub(crate) fn text_on(accent: Color32) -> Color32 {
    if accent.r() as u16 + accent.g() as u16 + accent.b() as u16 > 400 {
        Color32::from_rgb(10, 15, 6)
    } else {
        Color32::WHITE
    }
}

pub fn setup_custom_fonts(ctx: &egui::Context, use_monospace: bool) {
    let mut fonts = egui::FontDefinitions::default();
    fonts.font_data.insert(
        "modern_sans".to_owned(),
        Arc::new(egui::FontData::from_static(include_bytes!("../../assets/fonts/AdwaitaSans-Regular.ttf"))),
    );
    fonts.font_data.insert(
        "modern_mono".to_owned(),
        Arc::new(egui::FontData::from_static(include_bytes!("../../assets/fonts/AdwaitaMono-Regular.ttf"))),
    );

    let primary = if use_monospace { "modern_mono" } else { "modern_sans" };
    fonts.families
        .entry(egui::FontFamily::Proportional)
        .or_default()
        .insert(0, primary.to_owned());
    fonts.families
        .entry(egui::FontFamily::Monospace)
        .or_default()
        .insert(0, "modern_mono".to_owned());
    ctx.set_fonts(fonts);
}
