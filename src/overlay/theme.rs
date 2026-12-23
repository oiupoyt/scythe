//! Colours, fonts and window geometry.

use super::*;

// Surfaces, from the darkest to the lightest. All opaque, so text on them
// reads the same whatever is behind the overlay.

/// Text fields, level meters and switches that are off.
pub const FIELD: Color32 = Color32::from_rgb(13, 16, 20);
/// The list of topics beside a settings page.
pub const SIDEBAR: Color32 = Color32::from_rgb(15, 18, 22);
/// The body of a window or menu.
pub const WINDOW: Color32 = Color32::from_rgb(20, 24, 30);
/// A card or list row inside a window.
pub const ROW: Color32 = Color32::from_rgb(26, 31, 38);
pub const BUTTON: Color32 = Color32::from_rgb(29, 35, 43);
/// What is selected or under the pointer.
pub const RAISED: Color32 = Color32::from_rgb(38, 45, 56);

/// Lines between rows, and around windows.
pub const LINE: Color32 = Color32::from_rgb(42, 49, 59);
/// The outline that shows where a control is.
pub const CONTROL_STROKE: Color32 = Color32::from_rgb(98, 108, 124);

pub const TEXT: Color32 = Color32::from_rgb(242, 244, 247);
/// Notes, units and what is not selected.
pub const TEXT_DIM: Color32 = Color32::from_rgb(174, 181, 191);
/// Text on bright fills.
pub const TEXT_DARK: Color32 = Color32::from_rgb(10, 13, 17);

/// Recording and errors are red whatever the accent is.
pub const RECORD: Color32 = Color32::from_rgb(229, 35, 46);
/// Sound at a good level, and nearly too loud. Too loud is `RECORD`.
pub const LEVEL_GOOD: Color32 = Color32::from_rgb(34, 197, 94);
pub const LEVEL_HIGH: Color32 = Color32::from_rgb(234, 179, 8);

// What lies straight over the desktop or a game.

/// Darkens the desktop behind the overlay.
pub const BACKDROP: Color32 = black(120);
/// Darkens the overlay behind a dialog.
pub const DIALOG_BACKDROP: Color32 = black(180);
pub const TOP_BAR: Color32 = black(190);
/// The HUD cards and buttons. Nearly opaque, so the labels on them
/// stay readable over a bright game frame.
pub const HUD_TILE: Color32 = black(225);
/// A HUD card that is open or under the pointer, and notifications.
pub const HUD_TILE_ACTIVE: Color32 = black(255);

/// Draws a picture in its own colours.
pub const UNTINTED: Color32 = Color32::WHITE;

/// Black that lets some of what is behind it through.
pub(crate) const fn black(alpha: u8) -> Color32 {
    Color32::from_black_alpha(alpha)
}

/// A colour fading in or out, with `amount` from 0 to 1.
pub(crate) fn faded(colour: Color32, amount: f32) -> Color32 {
    Color32::from_rgba_unmultiplied(colour.r(), colour.g(), colour.b(), (255.0 * amount) as u8)
}

/// A dark surface with a touch of the accent, for the item in use.
pub(crate) fn tinted(accent: Color32) -> Color32 {
    let mix = |surface: u8, accent: u8| (surface as f32 * 0.8 + accent as f32 * 0.2).round() as u8;
    Color32::from_rgb(mix(WINDOW.r(), accent.r()), mix(WINDOW.g(), accent.g()), mix(WINDOW.b(), accent.b()))
}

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
/// reads at 4.5:1 on every surface, otherwise lightened until it does.
pub(crate) fn readable_accent(accent: Color32) -> Color32 {
    let mut colour = accent;
    let mut towards_white = 0.0_f32;
    while contrast_ratio(colour, RAISED) < 4.5 && towards_white < 1.0 {
        towards_white += 0.05;
        let lift = |v: u8| (v as f32 + (255.0 - v as f32) * towards_white).round() as u8;
        colour = Color32::from_rgb(lift(accent.r()), lift(accent.g()), lift(accent.b()));
    }
    colour
}

/// What to multiply sizes meant for a 1080p screen by.
pub(crate) fn scale_for(screen_height: f32) -> f32 {
    (screen_height / 1080.0).clamp(0.75, 2.0)
}

/// Where the settings and clips windows sit: centred under the top bar, and
/// tall enough for the longest settings page.
pub(crate) fn window_rect_for(screen: Vec2) -> egui::Rect {
    let s = scale_for(screen.y);
    let below_bar = (screen.y - TOP_BAR_H).max(0.0);
    let size = Vec2::new((1080.0 * s).min(screen.x - 24.0), (700.0 * s).min(below_bar - 16.0)).max(Vec2::ZERO);
    let left = ((screen.x - size.x) * 0.5).floor();
    let top = (TOP_BAR_H + (below_bar - size.y) * 0.5).floor();
    egui::Rect::from_min_size(egui::pos2(left, top), size.floor())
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

/// Text colour for a label on a fill of `accent`, whichever reads better.
pub(crate) fn text_on(accent: Color32) -> Color32 {
    if contrast_ratio(Color32::WHITE, accent) >= contrast_ratio(TEXT_DARK, accent) { Color32::WHITE } else { TEXT_DARK }
}

/// The look of egui's own widgets.
pub(crate) fn overlay_visuals() -> egui::Visuals {
    let mut visuals = egui::Visuals::dark();
    visuals.panel_fill = Color32::TRANSPARENT;
    visuals.window_fill = WINDOW;
    visuals.window_stroke = Stroke::new(1.0_f32, LINE);
    visuals.extreme_bg_color = FIELD;
    visuals.handle_shape = egui::style::HandleShape::Rect { aspect_ratio: 0.5 };
    visuals.override_text_color = Some(TEXT);
    let widgets = &mut visuals.widgets;
    for state in [&mut widgets.noninteractive, &mut widgets.inactive, &mut widgets.hovered, &mut widgets.active, &mut widgets.open] {
        state.corner_radius = CornerRadius::ZERO;
    }
    widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, LINE);
    widgets.inactive.bg_fill = RAISED;
    widgets.inactive.weak_bg_fill = BUTTON;
    widgets.inactive.fg_stroke = Stroke::new(1.0_f32, TEXT_DIM);
    for state in [&mut widgets.hovered, &mut widgets.active] {
        state.bg_fill = RAISED;
        state.weak_bg_fill = RAISED;
        state.fg_stroke = Stroke::new(1.5_f32, TEXT);
    }
    visuals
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
