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

/// A square + or - button beside a number.
fn step_button(ui: &mut egui::Ui, sign: &str, accessible_name: String) -> bool {
    let resp = ui.add(
        egui::Button::new(egui::RichText::new(sign).size(13.0).strong().color(Color32::WHITE))
            .fill(theme::BUTTON)
            .stroke(Stroke::new(1.0_f32, theme::BUTTON_STROKE))
            .corner_radius(CornerRadius::ZERO)
            .min_size(Vec2::new(26.0, 26.0)),
    );
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &accessible_name));
    resp.clicked()
}

/// What a number setting accepts and how it is shown.
#[derive(Debug, Clone, Copy)]
pub(crate) struct NumberField {
    pub(crate) name: &'static str,
    pub(crate) unit: &'static str,
    pub(crate) min: u32,
    pub(crate) max: u32,
    pub(crate) step: u32,
}

impl NumberField {
    /// A number with - and + buttons. Typing is brought into range at once,
    /// but the text stays as typed until the field is left.
    pub(crate) fn show(self, ui: &mut egui::Ui, value: &mut u32, accent: Color32) {
        ui.horizontal(|ui| {
            let typed = ui.make_persistent_id(("number typed", self.name));
            if step_button(ui, "-", format!("Decrease {}", self.name)) {
                *value = value.saturating_sub(self.step).max(self.min);
                ui.data_mut(|d| d.remove::<String>(typed));
            }

            let mut text = ui.data(|d| d.get_temp::<String>(typed)).unwrap_or_else(|| value.to_string());
            let edit = ui.add(
                egui::TextEdit::singleline(&mut text)
                    .desired_width(70.0)
                    .font(FontId::monospace(13.0))
                    .text_color(Color32::WHITE),
            );
            if edit.changed()
                && let Ok(number) = text.trim().parse::<u32>()
            {
                *value = number.clamp(self.min, self.max);
            }
            if edit.has_focus() {
                ui.data_mut(|d| d.insert_temp(typed, text));
            } else {
                ui.data_mut(|d| d.remove::<String>(typed));
            }

            if step_button(ui, "+", format!("Increase {}", self.name)) {
                *value = value.saturating_add(self.step).min(self.max);
                ui.data_mut(|d| d.remove::<String>(typed));
            }
            ui.add_space(4.0);
            ui.label(egui::RichText::new(self.unit).size(12.0).color(readable_accent(accent)));
        });
    }
}

/// The dim text that names a control.
pub(crate) fn field_label(ui: &mut egui::Ui, text: &str) {
    ui.label(egui::RichText::new(text).size(11.5).color(theme::TEXT_DIM));
}

/// The name of a control, above it.
pub(crate) fn labelled(ui: &mut egui::Ui, label: &str, control: impl FnOnce(&mut egui::Ui)) {
    ui.vertical(|ui| {
        field_label(ui, label);
        ui.add_space(2.0);
        control(ui);
    });
}

/// A switch with its label to the right.
pub(crate) fn toggle_row(ui: &mut egui::Ui, on: &mut bool, label: &str, accent: Color32) {
    ui.horizontal(|ui| {
        toggle_switch(ui, on, label, accent);
        ui.label(egui::RichText::new(label).size(11.5).color(Color32::WHITE));
    });
}

/// Buttons to pick one of several values: `(value, label)` each.
pub(crate) fn choice(ui: &mut egui::Ui, value: &mut String, options: &[(&str, &str)], accent: Color32) {
    for (option, label) in options {
        if squared_button(ui, label, value.eq_ignore_ascii_case(option), accent) {
            *value = option.to_string();
        }
    }
}

/// What was pressed in a folder row.
pub(crate) enum FolderRow {
    Browse,
    Open,
}

/// A folder path to type into, with Browse and Open beside it.
pub(crate) fn folder_row(ui: &mut egui::Ui, folder: &mut String, accent: Color32) -> Option<FolderRow> {
    const BROWSE_W: f32 = 76.0;
    const OPEN_W: f32 = 56.0;
    ui.horizontal(|ui| {
        // The buttons end up 4 px wider than asked for.
        let buttons = BROWSE_W + OPEN_W + 8.0 + ui.spacing().item_spacing.x * 2.0;
        ui.add(egui::TextEdit::singleline(folder).desired_width((ui.available_width() - buttons).max(60.0)));
        let browse = squared_button_sized(ui, "Browse", false, accent, Some(egui::vec2(BROWSE_W, 26.0)));
        let open = squared_button_sized(ui, "Open", false, accent, Some(egui::vec2(OPEN_W, 26.0)));
        match (browse, open) {
            (true, _) => Some(FolderRow::Browse),
            (_, true) => Some(FolderRow::Open),
            _ => None,
        }
    })
    .inner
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

pub(crate) fn toggle_switch(ui: &mut egui::Ui, on: &mut bool, name: &str, accent: Color32) -> egui::Response {
    let desired_size = egui::vec2(38.0, 20.0);
    let (rect, mut response) = ui.allocate_exact_size(desired_size, egui::Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    response.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Checkbox, ui.is_enabled(), *on, name));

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
