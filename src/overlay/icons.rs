//! Embedded images and the icons drawn as vectors.

use super::*;

#[derive(Clone)]
pub struct OverlayTextures {
    pub replay: egui::TextureHandle,
    pub record: egui::TextureHandle,
    pub stream: egui::TextureHandle,
    pub screenshot: egui::TextureHandle,
    pub settings_small: egui::TextureHandle,
    pub settings_extra_small: egui::TextureHandle,
    pub cross: egui::TextureHandle,
    pub play: egui::TextureHandle,
    pub stop: egui::TextureHandle,
    pub save: egui::TextureHandle,
    pub logo: egui::TextureHandle,
}

/// The Scythe logo, shown in the top bar and used as the window icon.
pub(crate) const LOGO_PNG: &[u8] = include_bytes!("../../assets/logo/scythe-256.png");

pub(crate) fn load_embedded_png(ctx: &egui::Context, name: &str, bytes: &[u8]) -> egui::TextureHandle {
    let img = image::load_from_memory(bytes).expect("Embedded PNG must be valid").to_rgba8();
    let size = [img.width() as usize, img.height() as usize];
    let pixels = img.as_raw();
    let color_image = egui::ColorImage::from_rgba_unmultiplied(size, pixels);
    ctx.load_texture(name, color_image, egui::TextureOptions::LINEAR)
}

pub(crate) fn draw_texture_centered(
    painter: &egui::Painter,
    texture: &egui::TextureHandle,
    center: egui::Pos2,
    target_height: f32,
    tint: Color32,
) {
    let [w, h] = texture.size();
    let aspect = w as f32 / h.max(1) as f32;
    let target_width = target_height * aspect;
    let rect = egui::Rect::from_center_size(center, Vec2::new(target_width, target_height));
    painter.image(
        texture.id(),
        rect,
        egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
        tint,
    );
}

pub(crate) fn draw_scythe_icon(painter: &egui::Painter, center: egui::Pos2, size: f32, accent: Color32) {
    let s = size;
    // Handle/staff (snath)
    let staff_bottom = center + Vec2::new(-0.24 * s, 0.44 * s);
    let staff_top = center + Vec2::new(0.06 * s, -0.38 * s);
    painter.line_segment([staff_bottom, staff_top], Stroke::new(2.2_f32, Color32::from_rgb(190, 195, 205)));

    // Side grip peg
    let peg_start = center + Vec2::new(-0.09 * s, 0.03 * s);
    let peg_end = center + Vec2::new(-0.24 * s, -0.04 * s);
    painter.line_segment([peg_start, peg_end], Stroke::new(1.8_f32, Color32::from_rgb(190, 195, 205)));

    // Scythe blade (sharp curved crescent)
    let blade_tip = center + Vec2::new(0.44 * s, -0.14 * s);
    let spine_mid = center + Vec2::new(0.28 * s, -0.46 * s);
    let edge_mid = center + Vec2::new(0.20 * s, -0.25 * s);

    // Blade filled polygon: staff_top -> spine_mid -> blade_tip -> edge_mid -> staff_top
    painter.add(egui::epaint::PathShape::convex_polygon(
        vec![
            staff_top,
            spine_mid,
            blade_tip,
            edge_mid,
        ],
        Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 230),
        Stroke::new(1.0_f32, accent),
    ));

    // Razor cutting edge line (white highlight from edge_mid to blade_tip)
    painter.line_segment([edge_mid, blade_tip], Stroke::new(1.4_f32, Color32::WHITE));

    // Reinforcement collar ring at staff top
    painter.circle_filled(staff_top, 2.4, Color32::from_rgb(230, 235, 245));
}

// Minimal Squared Vector Icon Renderers (Clean, Sleek & Modern)
pub(crate) fn draw_replay_icon(painter: &egui::Painter, center: egui::Pos2, radius: f32, is_active: bool, accent: Color32) {
    let color = if is_active {
        accent
    } else {
        Color32::from_rgb(150, 150, 155)
    };

    // Minimalist Line Chevrons (≪) - Crisp, high-tech stroked rewind glyph
    let stroke_w = (radius * 0.10).clamp(1.7, 2.4);
    let stroke = Stroke::new(stroke_w, color);
    let chevron_h = radius * 0.62;
    let chevron_w = radius * 0.38;
    let gap = radius * 0.36;
    let total_w = chevron_w + gap;
    let left_x = center.x - total_w * 0.5;

    for i in 0..2 {
        let tip_x = left_x + i as f32 * gap;
        let base_x = tip_x + chevron_w;
        let top = egui::pos2(base_x, center.y - chevron_h);
        let tip = egui::pos2(tip_x, center.y);
        let bot = egui::pos2(base_x, center.y + chevron_h);

        painter.add(egui::epaint::PathShape::line(
            vec![top, tip, bot],
            stroke,
        ));
    }
}

pub(crate) fn draw_record_icon(painter: &egui::Painter, center: egui::Pos2, radius: f32, is_recording: bool) {
    let half = radius * 0.88;
    let arm = radius * 0.36;

    if is_recording {
        let red_bright = Color32::from_rgb(239, 68, 68);

        // Viewfinder corner brackets (Red)
        let stroke = Stroke::new(2.2_f32, red_bright);
        // Top-left
        painter.line_segment([center + Vec2::new(-half + arm, -half), center + Vec2::new(-half, -half)], stroke);
        painter.line_segment([center + Vec2::new(-half, -half), center + Vec2::new(-half, -half + arm)], stroke);
        // Top-right
        painter.line_segment([center + Vec2::new(half - arm, -half), center + Vec2::new(half, -half)], stroke);
        painter.line_segment([center + Vec2::new(half, -half), center + Vec2::new(half, -half + arm)], stroke);
        // Bottom-left
        painter.line_segment([center + Vec2::new(-half + arm, half), center + Vec2::new(-half, half)], stroke);
        painter.line_segment([center + Vec2::new(-half, half), center + Vec2::new(-half, half - arm)], stroke);
        // Bottom-right
        painter.line_segment([center + Vec2::new(half - arm, half), center + Vec2::new(half, half)], stroke);
        painter.line_segment([center + Vec2::new(half, half), center + Vec2::new(half, half - arm)], stroke);

        // Center recording core (completely static, solid and crisp, no bobbing/pulsing)
        let core_r = radius * 0.42;
        painter.circle_filled(center, core_r, red_bright);
    } else {
        let frame_color = Color32::from_rgb(150, 150, 155);
        let core_color = Color32::from_rgb(203, 213, 225);

        // Viewfinder corner brackets (Slate)
        let stroke = Stroke::new(2.0_f32, frame_color);
        // Top-left
        painter.line_segment([center + Vec2::new(-half + arm, -half), center + Vec2::new(-half, -half)], stroke);
        painter.line_segment([center + Vec2::new(-half, -half), center + Vec2::new(-half, -half + arm)], stroke);
        // Top-right
        painter.line_segment([center + Vec2::new(half - arm, -half), center + Vec2::new(half, -half)], stroke);
        painter.line_segment([center + Vec2::new(half, -half), center + Vec2::new(half, -half + arm)], stroke);
        // Bottom-left
        painter.line_segment([center + Vec2::new(-half + arm, half), center + Vec2::new(-half, half)], stroke);
        painter.line_segment([center + Vec2::new(-half, half), center + Vec2::new(-half, half - arm)], stroke);
        // Bottom-right
        painter.line_segment([center + Vec2::new(half - arm, half), center + Vec2::new(half, half)], stroke);
        painter.line_segment([center + Vec2::new(half, half), center + Vec2::new(half, half - arm)], stroke);

        // Center standby dot
        painter.circle_filled(center, radius * 0.35, core_color);
    }
}

pub(crate) fn draw_stream_icon(painter: &egui::Painter, center: egui::Pos2, radius: f32, is_streaming: bool, accent: Color32) {
    let col = if is_streaming { accent } else { Color32::WHITE };
    // Center broadcast transmitter dot
    painter.circle_filled(center, radius * 0.28, col);

    // Broadcast wave brackets
    let r1 = radius * 0.58;
    let r2 = radius * 0.95;
    let stroke1 = Stroke::new(2.0_f32, col);
    let stroke2 = Stroke::new(1.6_f32, Color32::from_rgba_unmultiplied(col.r(), col.g(), col.b(), 180));

    // Inner waves
    let p1_l = [
        center + Vec2::new(-r1 * 0.6, -r1 * 0.7),
        center + Vec2::new(-r1, 0.0),
        center + Vec2::new(-r1 * 0.6, r1 * 0.7),
    ];
    let p1_r = [
        center + Vec2::new(r1 * 0.6, -r1 * 0.7),
        center + Vec2::new(r1, 0.0),
        center + Vec2::new(r1 * 0.6, r1 * 0.7),
    ];
    painter.add(egui::epaint::PathShape::line(p1_l.to_vec(), stroke1));
    painter.add(egui::epaint::PathShape::line(p1_r.to_vec(), stroke1));

    // Outer waves
    let p2_l = [
        center + Vec2::new(-r2 * 0.6, -r2 * 0.75),
        center + Vec2::new(-r2, 0.0),
        center + Vec2::new(-r2 * 0.6, r2 * 0.75),
    ];
    let p2_r = [
        center + Vec2::new(r2 * 0.6, -r2 * 0.75),
        center + Vec2::new(r2, 0.0),
        center + Vec2::new(r2 * 0.6, r2 * 0.75),
    ];
    painter.add(egui::epaint::PathShape::line(p2_l.to_vec(), stroke2));
    painter.add(egui::epaint::PathShape::line(p2_r.to_vec(), stroke2));
}

/// Saved clips: one frame behind another, with a play mark.
pub(crate) fn draw_gallery_icon(painter: &egui::Painter, center: egui::Pos2, size: f32, color: Color32) {
    let frame = Vec2::new(size * 0.80, size * 0.58);
    let back = egui::Rect::from_center_size(center + Vec2::new(size * 0.10, -size * 0.11), frame);
    let front = egui::Rect::from_center_size(center + Vec2::new(-size * 0.10, size * 0.11), frame);
    painter.rect_stroke(back, CornerRadius::ZERO, Stroke::new(2.0_f32, color), egui::StrokeKind::Inside);
    painter.rect_filled(front, CornerRadius::ZERO, color);
    let c = front.center();
    let r = size * 0.14;
    painter.add(egui::epaint::PathShape::convex_polygon(
        vec![c + Vec2::new(-r * 0.7, -r), c + Vec2::new(r, 0.0), c + Vec2::new(-r * 0.7, r)],
        Color32::from_rgb(10, 12, 16),
        Stroke::NONE,
    ));
}

impl ScytheOverlayApp {
    pub fn ensure_textures(&mut self, ctx: &egui::Context) {
        if self.textures.is_none() {
            self.textures = Some(OverlayTextures {
                replay: load_embedded_png(ctx, "gsr_replay", include_bytes!("../../assets/images/replay.png")),
                record: load_embedded_png(ctx, "gsr_record", include_bytes!("../../assets/images/record.png")),
                stream: load_embedded_png(ctx, "gsr_stream", include_bytes!("../../assets/images/stream.png")),
                screenshot: load_embedded_png(ctx, "gsr_screenshot", include_bytes!("../../assets/images/screenshot.png")),
                settings_small: load_embedded_png(ctx, "gsr_settings_small", include_bytes!("../../assets/images/settings_small.png")),
                settings_extra_small: load_embedded_png(ctx, "gsr_settings_extra_small", include_bytes!("../../assets/images/settings_extra_small.png")),
                cross: load_embedded_png(ctx, "gsr_cross", include_bytes!("../../assets/images/cross.png")),
                play: load_embedded_png(ctx, "gsr_play", include_bytes!("../../assets/images/play.png")),
                stop: load_embedded_png(ctx, "gsr_stop", include_bytes!("../../assets/images/stop.png")),
                save: load_embedded_png(ctx, "gsr_save", include_bytes!("../../assets/images/save.png")),
                logo: load_embedded_png(ctx, "scythe_logo", LOGO_PNG),
            });
        }
    }
}
