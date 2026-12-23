//! Controls shared by the settings, clips and update windows.

use super::*;

pub(crate) fn draw_window_shadow(painter: &egui::Painter, rect: egui::Rect, spread: f32) {
    let shadow_steps = [
        (2.0, 60),
        (5.0, 38),
        (10.0, 22),
        (16.0, 12),
        (24.0, 5),
    ];
    for (expand, alpha) in shadow_steps {
        let s_rect = rect.expand(expand * spread).translate(Vec2::new(0.0, expand * 0.4 * spread));
        painter.rect_filled(s_rect, CornerRadius::ZERO, Color32::from_rgba_unmultiplied(0, 0, 0, alpha));
    }
}

#[allow(clippy::too_many_arguments)]
pub fn numeric_input_box(
    ui: &mut egui::Ui,
    value_str: &mut String,
    val: &mut u32,
    min: u32,
    max: u32,
    step: u32,
    unit: &str,
    accent: Color32,
) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        let dec_clicked = ui.add(
            egui::Button::new(egui::RichText::new("-").size(13.0).strong().color(Color32::WHITE))
                .fill(Color32::from_rgb(24, 28, 35))
                .stroke(Stroke::new(1.0_f32, Color32::from_rgb(42, 50, 62)))
                .corner_radius(CornerRadius::ZERO)
                .min_size(Vec2::new(26.0, 26.0)),
        ).clicked();
        if dec_clicked {
            *val = val.saturating_sub(step).max(min);
            *value_str = val.to_string();
            changed = true;
        }

        let edit_resp = ui.add(
            egui::TextEdit::singleline(value_str)
                .desired_width(70.0)
                .font(FontId::monospace(13.0))
                .text_color(Color32::WHITE)
        );
        if edit_resp.changed()
            && let Ok(parsed) = value_str.trim().parse::<u32>() {
                *val = parsed.clamp(min, max);
                changed = true;
        }
        if edit_resp.lost_focus() {
            *value_str = val.to_string();
        }

        let inc_clicked = ui.add(
            egui::Button::new(egui::RichText::new("+").size(13.0).strong().color(Color32::WHITE))
                .fill(Color32::from_rgb(24, 28, 35))
                .stroke(Stroke::new(1.0_f32, Color32::from_rgb(42, 50, 62)))
                .corner_radius(CornerRadius::ZERO)
                .min_size(Vec2::new(26.0, 26.0)),
        ).clicked();
        if inc_clicked {
            *val = (*val + step).min(max);
            *value_str = val.to_string();
            changed = true;
        }

        if !unit.is_empty() {
            ui.add_space(4.0);
            ui.label(egui::RichText::new(unit).size(12.0).color(readable_accent(accent)));
        }
    });
    changed
}

pub(crate) fn render_vu_meter(ui: &mut egui::Ui, level: f32, width: f32, height: f32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, height), egui::Sense::hover());
    let clamped = level.clamp(0.0, 1.0);

    let bg_color = Color32::from_rgb(14, 14, 16);
    let border_stroke = Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(255, 255, 255, 20));
    ui.painter().rect(rect, CornerRadius::ZERO, bg_color, border_stroke, egui::StrokeKind::Inside);

    let fill_w = (rect.width() * clamped).max(0.0);
    if fill_w > 0.5 {
        let fill_rect = egui::Rect::from_min_size(rect.min, Vec2::new(fill_w, rect.height()));
        let fill_color = if clamped > 0.85 {
            Color32::from_rgb(239, 68, 68)
        } else if clamped > 0.65 {
            Color32::from_rgb(234, 179, 8)
        } else {
            Color32::from_rgb(34, 197, 94)
        };
        ui.painter().rect_filled(fill_rect, CornerRadius::ZERO, fill_color);
    }

    if clamped > 0.05 {
        let tick_x = rect.left() + rect.width() * clamped;
        ui.painter().line_segment(
            [egui::pos2(tick_x, rect.top()), egui::pos2(tick_x, rect.bottom())],
            Stroke::new(1.5_f32, Color32::WHITE),
        );
    }
}

// Clickable keycap button for interactive rebinding
pub(crate) fn render_keycap_button(
    ui: &mut egui::Ui,
    text: &str,
    listening: bool,
    accent: Color32,
) -> bool {
    let (fill, stroke, text_color, label_text) = if listening {
        (
            Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 32),
            Stroke::new(1.5_f32, accent),
            accent,
            "PRESS KEYS...".to_string(),
        )
    } else {
        (
            Color32::from_rgba_unmultiplied(20, 22, 30, 210),
            Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(255, 255, 255, 24)),
            Color32::from_rgb(220, 220, 228),
            text.to_string(),
        )
    };

    let btn = egui::Button::new(
        egui::RichText::new(label_text)
            .font(FontId::monospace(10.5))
            .strong()
            .color(text_color),
    )
    .fill(fill)
    .stroke(stroke)
    .corner_radius(CornerRadius::ZERO)
    .min_size(Vec2::new(130.0, 26.0));

    ui.add(btn).clicked()
}

pub(crate) fn squared_button(ui: &mut egui::Ui, text: &str, active: bool, accent: Color32) -> bool {
    squared_button_sized(ui, text, active, accent, None)
}

pub(crate) fn squared_button_sized(ui: &mut egui::Ui, text: &str, active: bool, accent: Color32, min_size: Option<Vec2>) -> bool {
    let fill = if active {
        accent
    } else {
        Color32::from_rgba_unmultiplied(0, 0, 0, 120)
    };
    let stroke = if active {
        Stroke::new(1.0_f32, accent)
    } else {
        Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(255, 255, 255, 22))
    };
    let text_color = if active { text_on(accent) } else { Color32::from_rgb(220, 220, 225) };
    let sz = min_size.unwrap_or(Vec2::new(36.0, 26.0));
    let btn = egui::Button::new(egui::RichText::new(text).size(11.5).strong().color(text_color))
        .fill(fill)
        .stroke(stroke)
        .corner_radius(CornerRadius::ZERO)
        .min_size(sz);
    ui.add(btn).clicked()
}

/// Whether a custom widget should draw its highlight: when the pointer is
/// over it, or when it holds keyboard focus. Widgets that sense clicks are
/// focusable and activate with Space or Enter, so a hover-only highlight
/// leaves keyboard users with no visible position.
pub(crate) fn is_highlighted(resp: &egui::Response) -> bool {
    resp.hovered() || resp.has_focus()
}

pub(crate) fn toggle_switch(ui: &mut egui::Ui, on: &mut bool, accent: Color32) -> egui::Response {
    let desired_size = egui::vec2(38.0, 20.0);
    let (rect, mut response) = ui.allocate_exact_size(desired_size, egui::Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    response.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Checkbox, ui.is_enabled(), *on, ""));

    if ui.is_rect_visible(rect) {
        let how_on = ui.ctx().animate_bool(response.id, *on);
        let bg_color = if *on {
            accent
        } else {
            Color32::from_rgb(26, 28, 34)
        };
        let stroke = Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(255, 255, 255, 28));
        ui.painter().rect(rect, CornerRadius::ZERO, bg_color, stroke, egui::StrokeKind::Inside);
        // Hover or keyboard focus draws a ring outside the switch, against
        // the dark panel, so it stays visible whatever the accent fill is.
        if is_highlighted(&response) {
            ui.painter().rect_stroke(
                rect.expand(2.0),
                CornerRadius::ZERO,
                Stroke::new(1.5_f32, Color32::from_rgb(220, 225, 230)),
                egui::StrokeKind::Outside,
            );
        }
        let knob_w = rect.height() - 4.0;
        let knob_x = egui::lerp((rect.left() + 2.0)..=(rect.right() - knob_w - 2.0), how_on);
        let knob_rect = egui::Rect::from_min_size(egui::pos2(knob_x, rect.top() + 2.0), egui::vec2(knob_w, knob_w));
        ui.painter().rect_filled(knob_rect, CornerRadius::ZERO, Color32::WHITE);
    }
    response
}

// Section card helper matching GPU Screen Recorder Subsection design (bg_color: #191E22, bold white title)
pub(crate) fn render_section_card(ui: &mut egui::Ui, header: &str, add_contents: impl FnOnce(&mut egui::Ui)) {
    let screen_h = ui.ctx().screen_rect().height();
    let pad_y = if screen_h < 850.0 { 8_i8 } else { 12_i8 };
    let pad_x = if screen_h < 850.0 { 12_i8 } else { 16_i8 };
    let header_spacing = if screen_h < 850.0 { 5.0 } else { 8.0 };

    egui::Frame::NONE
        .fill(Color32::from_rgb(25, 30, 34))
        .stroke(Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(255, 255, 255, 12)))
        .corner_radius(CornerRadius::ZERO)
        .inner_margin(Margin::symmetric(pad_x, pad_y))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            if !header.is_empty() {
                ui.label(
                    egui::RichText::new(header)
                        .size(12.5)
                        .strong()
                        .color(Color32::WHITE),
                );
                ui.add_space(header_spacing);
            }
            add_contents(ui);
        });
}
