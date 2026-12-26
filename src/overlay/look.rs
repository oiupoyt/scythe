//! Colours, sizes and pictures. Every colour of the overlay is named here.

use egui::{Color32, FontId, Vec2};

pub(super) const TEXT: Color32 = Color32::from_rgb(245, 246, 248);
/// Notes, units and states that are off.
pub(super) const TEXT_DIM: Color32 = Color32::from_rgb(168, 174, 183);
/// Leaves the colours of a picture as they are.
pub(super) const UNTINTED: Color32 = Color32::WHITE;
const TEXT_DARK: Color32 = Color32::from_rgb(12, 14, 17);

/// Darkens the desktop.
pub(super) const DIM: Color32 = Color32::from_black_alpha(140);
pub(super) const TOP_BAR: Color32 = Color32::from_black_alpha(205);
/// The tiles of the first screen. Dark enough to read over a bright game.
pub(super) const TILE: Color32 = Color32::from_black_alpha(215);
pub(super) const TILE_ACTIVE: Color32 = Color32::BLACK;

pub(super) const PAGE: Color32 = Color32::from_rgb(24, 27, 32);
pub(super) const PAGE_SIDE: Color32 = Color32::from_rgb(17, 19, 23);
pub(super) const FIELD: Color32 = Color32::from_rgb(12, 14, 17);
pub(super) const BUTTON: Color32 = Color32::from_rgb(42, 47, 55);
pub(super) const BUTTON_HOVER: Color32 = Color32::from_rgb(58, 65, 76);
pub(super) const LINE: Color32 = Color32::from_rgb(44, 49, 58);
/// Outlines that show where a control is.
pub(super) const OUTLINE: Color32 = Color32::from_rgb(104, 113, 128);

/// Recording, being live, and errors, whatever the accent is.
pub(super) const RED: Color32 = Color32::from_rgb(235, 60, 66);

/// Sound at a good level.
pub(super) const LEVEL: Color32 = Color32::from_rgb(34, 197, 94);

/// The accents to choose from: config value, name, colour.
pub(super) const ACCENTS: [(&str, &str, Color32); 8] = [
    ("nvidia", "NVIDIA green", Color32::from_rgb(118, 185, 0)),
    ("amd", "AMD red", Color32::from_rgb(221, 0, 49)),
    ("intel", "Intel blue", Color32::from_rgb(8, 109, 183)),
    ("blue", "Sky blue", Color32::from_rgb(56, 189, 248)),
    ("green", "Emerald", Color32::from_rgb(34, 197, 94)),
    ("yellow", "Yellow", Color32::from_rgb(250, 204, 21)),
    ("purple", "Purple", Color32::from_rgb(168, 85, 247)),
    ("pink", "Pink", Color32::from_rgb(244, 63, 94)),
];

pub(super) fn accent(name: &str) -> Color32 {
    let name = name.trim();
    let part = |at: usize| name.get(at..at + 2).and_then(|hex| u8::from_str_radix(hex, 16).ok());
    if name.len() == 7
        && name.starts_with('#')
        && let (Some(r), Some(g), Some(b)) = (part(1), part(3), part(5))
    {
        return Color32::from_rgb(r, g, b);
    }
    ACCENTS.iter().find(|(id, _, _)| name.eq_ignore_ascii_case(id)).map_or(ACCENTS[0].2, |(_, _, colour)| *colour)
}

/// WCAG contrast between two opaque colours, from 1 to 21.
pub(super) fn contrast(a: Color32, b: Color32) -> f32 {
    let luminance = |colour: Color32| {
        let linear = |v: u8| {
            let v = v as f32 / 255.0;
            if v <= 0.03928 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
        };
        0.2126 * linear(colour.r()) + 0.7152 * linear(colour.g()) + 0.0722 * linear(colour.b())
    };
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// Black or white, whichever reads better on `fill`.
pub(super) fn text_on(fill: Color32) -> Color32 {
    if contrast(Color32::WHITE, fill) >= contrast(TEXT_DARK, fill) { Color32::WHITE } else { TEXT_DARK }
}

/// `colour`, made lighter until text in it can be read on a page.
pub(super) fn readable(colour: Color32) -> Color32 {
    let lighter = |step: u8| {
        let lift = |v: u8| v + ((255 - v) as u16 * step as u16 / 20) as u8;
        Color32::from_rgb(lift(colour.r()), lift(colour.g()), lift(colour.b()))
    };
    (0..=20).map(lighter).find(|colour| contrast(*colour, PAGE) >= 4.5).unwrap_or(TEXT)
}

/// What every control needs to know to draw itself.
#[derive(Debug, Clone, Copy)]
pub(super) struct Look {
    pub(super) accent: Color32,
    /// What to multiply sizes meant for a 1080p screen by.
    scale: f32,
}

impl Look {
    pub(super) fn new(accent: Color32, screen: Vec2) -> Self {
        // A tall narrow screen must not get tiles wider than itself.
        let scale = (screen.y / 1080.0).min(screen.x / 1280.0);
        Self { accent, scale: scale.clamp(0.6, 3.0) }
    }

    /// A length on this screen, on whole pixels so edges stay sharp.
    pub(super) fn px(self, at_1080p: f32) -> f32 {
        (at_1080p * self.scale).round()
    }

    /// A text size. Small screens do not go below what can be read.
    pub(super) fn font(self, at_1080p: f32) -> FontId {
        FontId::proportional((at_1080p * self.scale).max(12.0))
    }

    pub(super) fn body(self) -> FontId {
        self.font(17.0)
    }

    pub(super) fn note(self) -> FontId {
        self.font(14.0)
    }
}

/// The pictures, uploaded once for each window.
#[derive(Clone)]
pub(super) struct Pictures {
    pub(super) logo: egui::TextureHandle,
    pub(super) replay: egui::TextureHandle,
    pub(super) record: egui::TextureHandle,
    pub(super) stream: egui::TextureHandle,
    pub(super) screenshot: egui::TextureHandle,
    pub(super) settings: egui::TextureHandle,
    pub(super) close: egui::TextureHandle,
    pub(super) clips: egui::TextureHandle,
}

impl Pictures {
    /// Windows have a drawing context each, and textures belong to one.
    pub(super) fn of(ctx: &egui::Context) -> Self {
        let id = egui::Id::unique("scythe pictures");
        if let Some(loaded) = ctx.data(|data| data.get_temp::<Self>(id)) {
            return loaded;
        }
        let loaded = Self::load(ctx);
        ctx.data_mut(|data| data.insert_temp(id, loaded.clone()));
        loaded
    }

    fn load(ctx: &egui::Context) -> Self {
        let load = |name: &str, png: &[u8]| {
            let image = image::load_from_memory(png).map(|image| image.to_rgba8()).unwrap_or_default();
            let size = [image.width() as usize, image.height() as usize];
            let image = egui::ColorImage::from_rgba_unmultiplied(size, image.as_raw());
            // Drawn at a fraction of its size on small screens.
            let options = egui::TextureOptions { mipmap_mode: Some(egui::TextureFilter::Linear), ..egui::TextureOptions::LINEAR };
            ctx.load_texture(name, image, options)
        };
        Self {
            logo: load("logo", include_bytes!("../../assets/logo/scythe-256.png")),
            replay: load("replay", include_bytes!("../../assets/images/replay.png")),
            record: load("record", include_bytes!("../../assets/images/record.png")),
            stream: load("stream", include_bytes!("../../assets/images/stream.png")),
            screenshot: load("screenshot", include_bytes!("../../assets/images/screenshot.png")),
            settings: load("settings", include_bytes!("../../assets/images/settings.png")),
            close: load("close", include_bytes!("../../assets/images/cross.png")),
            clips: clips(ctx),
        }
    }
}

/// Saved clips: one frame behind another, with a play mark. Drawn here,
/// there is no such picture among the others.
fn clips(ctx: &egui::Context) -> egui::TextureHandle {
    const SIZE: usize = 96;
    let inside = |x: f32, y: f32, left: f32, top: f32, right: f32, bottom: f32| x >= left && x < right && y >= top && y < bottom;
    let pixel = |i: usize| {
        // Four samples a pixel, so the slanted edges are smooth.
        let covered = (0..4)
            .filter(|sample| {
                let x = (i % SIZE) as f32 + 0.25 + 0.5 * (sample % 2) as f32;
                let y = (i / SIZE) as f32 + 0.25 + 0.5 * (sample / 2) as f32;
                let back = inside(x, y, 26.0, 14.0, 92.0, 62.0) && !inside(x, y, 33.0, 21.0, 85.0, 55.0);
                let gap = inside(x, y, 0.0, 26.0, 76.0, 84.0);
                let mark = x >= 27.0 && (x - 27.0) / 22.0 + (y - 57.0).abs() / 14.0 <= 1.0;
                (back && !gap) || (inside(x, y, 4.0, 32.0, 70.0, 82.0) && !mark)
            })
            .count();
        Color32::from_white_alpha((covered * 255 / 4) as u8)
    };
    let image = egui::ColorImage::new([SIZE, SIZE], (0..SIZE * SIZE).map(pixel).collect());
    ctx.load_texture("clips", image, egui::TextureOptions::LINEAR)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Text needs 4.5:1 and the outline of a control 3:1 (WCAG 1.4.3, 1.4.11).
    #[test]
    fn test_everything_can_be_read() {
        for surface in [PAGE, PAGE_SIDE, FIELD, BUTTON] {
            assert!(contrast(TEXT, surface) >= 4.5, "text on {:?}", surface);
            assert!(contrast(TEXT_DIM, surface) >= 4.5, "dim text on {:?}: {:.2}", surface, contrast(TEXT_DIM, surface));
        }
        for surface in [PAGE, FIELD] {
            assert!(contrast(OUTLINE, surface) >= 3.0, "outlines on {:?}: {:.2}", surface, contrast(OUTLINE, surface));
        }
        for (_, name, accent) in ACCENTS.into_iter().chain([("", "red", RED)]) {
            assert!(contrast(text_on(accent), accent) >= 4.5, "a label on {}: {:.2}", name, contrast(text_on(accent), accent));
            assert!(contrast(readable(accent), PAGE) >= 4.5, "{} text", name);
        }
    }

    #[test]
    fn test_accents_by_name_and_by_value() {
        assert_eq!(accent("Blue"), Color32::from_rgb(56, 189, 248));
        assert_eq!(accent("#102030"), Color32::from_rgb(16, 32, 48));
        assert_eq!(accent("#10203é"), ACCENTS[0].2, "not a colour");
    }
}
