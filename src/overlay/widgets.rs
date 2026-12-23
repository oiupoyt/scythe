//! Controls shared by the settings, clips and update windows.

use super::*;

/// Sizes below are for a 1080p screen. This is what to multiply them by.
pub(crate) fn scale(ctx: &egui::Context) -> f32 {
    scale_for(ctx.screen_rect().height())
}

/// The size to draw text in. Small screens do not go below what can be read.
pub(crate) fn text_size(ctx: &egui::Context, at_1080p: f32) -> f32 {
    (at_1080p * scale(ctx)).max(12.0)
}

/// The size of setting names and of what is in controls.
const BODY: f32 = 16.0;
/// The size of notes under setting names.
const NOTE: f32 = 13.5;
const ROW_H: f32 = 62.0;
const CONTROL_H: f32 = 38.0;

/// A line of things as tall as a button, centred on each other.
pub(crate) fn button_line(ui: &mut egui::Ui, add_contents: impl FnOnce(&mut egui::Ui)) {
    let size = Vec2::new(ui.available_width(), CONTROL_H * scale(ui.ctx()));
    ui.allocate_ui_with_layout(size, egui::Layout::left_to_right(egui::Align::Center), |ui| {
        ui.set_min_size(size);
        add_contents(ui);
    });
}

pub(crate) fn body_font(ctx: &egui::Context) -> FontId {
    FontId::proportional(text_size(ctx, BODY))
}

fn text_width(ui: &egui::Ui, text: &str, font: &FontId) -> f32 {
    ui.painter().layout_no_wrap(text.to_string(), font.clone(), theme::TEXT).size().x
}

/// The accent, as the overlay has set it.
fn accent_of(ui: &egui::Ui) -> Color32 {
    ui.visuals().selection.bg_fill
}

pub(crate) fn draw_window_shadow(painter: &egui::Painter, rect: egui::Rect, spread: f32) {
    for (expand, alpha) in [(2.0, 60), (5.0, 38), (10.0, 22), (16.0, 12), (24.0, 5)] {
        let shadow = rect.expand(expand * spread).translate(Vec2::new(0.0, expand * 0.4 * spread));
        painter.rect_filled(shadow, CornerRadius::ZERO, theme::black(alpha));
    }
}

/// Whether a custom widget should draw its highlight: when the pointer is
/// over it, or when it holds keyboard focus. Widgets that sense clicks are
/// focusable and activate with Space or Enter, so a hover-only highlight
/// leaves keyboard users with no visible position.
pub(crate) fn is_highlighted(resp: &egui::Response) -> bool {
    resp.hovered() || resp.has_focus()
}

/// Shows which control has the keyboard: a ring with a gap, so it can be
/// seen beside any fill.
fn focus_ring(painter: &egui::Painter, control: egui::Rect) {
    painter.rect_stroke(control.expand(1.0), CornerRadius::ZERO, Stroke::new(2.0_f32, theme::TEXT), egui::StrokeKind::Outside);
}

/// One setting: its name on the left, with a note under it, and its control
/// on the right. `control` adds from right to left.
pub(crate) fn setting_row(ui: &mut egui::Ui, name: &str, note: Option<&str>, control: impl FnOnce(&mut egui::Ui)) {
    const NAME_SHARE: f32 = 0.42;
    let s = scale(ui.ctx());
    let (row, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), (ROW_H * s).round()), egui::Sense::hover());
    ui.painter().hline(row.x_range(), row.bottom() - 0.5, Stroke::new(1.0_f32, theme::LINE));

    let (name_size, note_size, gap) = (text_size(ui.ctx(), BODY), text_size(ui.ctx(), NOTE), 2.0 * s);
    let height = (name_size + if note.is_some() { note_size + gap } else { 0.0 }) * 1.25;
    let names = egui::Rect::from_min_size(
        egui::pos2(row.left(), row.center().y - height * 0.5),
        Vec2::new(row.width() * NAME_SHARE - 12.0 * s, height),
    );
    let mut names = ui.new_child(egui::UiBuilder::new().max_rect(names).layout(egui::Layout::top_down(egui::Align::LEFT)));
    names.spacing_mut().item_spacing.y = gap;
    let mut line = |text: &str, size: f32, colour: Color32| {
        names.add(egui::Label::new(egui::RichText::new(text).size(size).color(colour)).selectable(false).truncate());
    };
    line(name, name_size, theme::TEXT);
    if let Some(note) = note {
        line(note, note_size, theme::TEXT_DIM);
    }

    let controls = egui::Rect::from_min_max(egui::pos2(row.left() + row.width() * NAME_SHARE, row.top()), row.max);
    let mut controls = ui.new_child(egui::UiBuilder::new().max_rect(controls).layout(egui::Layout::right_to_left(egui::Align::Center)));
    controls.spacing_mut().item_spacing.x = 8.0 * s;
    control(&mut controls);
}

/// A setting that is on or off.
pub(crate) fn switch_row(ui: &mut egui::Ui, name: &str, note: Option<&str>, on: &mut bool) {
    setting_row(ui, name, note, |ui| {
        toggle_switch(ui, on, name);
    });
}

/// A setting that is one of several values: `(value, label)` each.
pub(crate) fn choice_row(ui: &mut egui::Ui, name: &str, note: Option<&str>, value: &mut String, options: &[(&str, &str)]) {
    setting_row(ui, name, note, |ui| segments(ui, value, options));
}

/// Text on the control side of a row.
pub(crate) fn row_value(ui: &mut egui::Ui, text: &str) {
    ui.add(egui::Label::new(egui::RichText::new(text).font(body_font(ui.ctx())).color(theme::TEXT_DIM)).selectable(false));
}

/// Joined buttons to pick one of several values.
pub(crate) fn segments(ui: &mut egui::Ui, value: &mut String, options: &[(&str, &str)]) {
    let s = scale(ui.ctx());
    let font = body_font(ui.ctx());
    let widths: Vec<f32> = options.iter().map(|(_, label)| (text_width(ui, label, &font) + 28.0 * s).round()).collect();
    let (rect, group) = ui.allocate_exact_size(Vec2::new(widths.iter().sum(), CONTROL_H * s), egui::Sense::hover());
    ui.painter().rect_filled(rect, CornerRadius::ZERO, theme::FIELD);

    let mut left = rect.left();
    let mut focused = None;
    for (i, ((option, label), width)) in options.iter().zip(widths).enumerate() {
        let cell = egui::Rect::from_min_size(egui::pos2(left, rect.top()), Vec2::new(width, rect.height()));
        left += width;
        let resp = ui.interact(cell, group.id.with(i), egui::Sense::click());
        if resp.clicked() {
            *value = option.to_string();
        }
        let selected = value.eq_ignore_ascii_case(option);
        resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::RadioButton, true, selected, *label));
        let (fill, text) = match (selected, resp.hovered()) {
            (true, _) => (theme::TEXT, theme::TEXT_DARK),
            (false, true) => (theme::RAISED, theme::TEXT),
            (false, false) => (Color32::TRANSPARENT, theme::TEXT),
        };
        ui.painter().rect_filled(cell, CornerRadius::ZERO, fill);
        ui.painter().text(cell.center(), egui::Align2::CENTER_CENTER, label, font.clone(), text);
        if resp.has_focus() {
            focused = Some(cell);
        }
    }
    ui.painter().rect_stroke(rect, CornerRadius::ZERO, Stroke::new(1.0_f32, theme::CONTROL_STROKE), egui::StrokeKind::Inside);
    if let Some(cell) = focused {
        focus_ring(ui.painter(), cell);
    }
}

pub(crate) fn toggle_switch(ui: &mut egui::Ui, on: &mut bool, name: &str) {
    let s = scale(ui.ctx());
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(46.0 * s, 26.0 * s), egui::Sense::click());
    if resp.clicked() {
        *on = !*on;
    }
    resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Checkbox, ui.is_enabled(), *on, name));

    let accent = accent_of(ui);
    let how_on = ui.ctx().animate_bool(resp.id, *on);
    let (fill, stroke, knob) = if *on { (accent, accent, text_on(accent)) } else { (theme::FIELD, theme::CONTROL_STROKE, theme::TEXT_DIM) };
    let stroke = if resp.hovered() { theme::TEXT } else { stroke };
    ui.painter().rect(rect, CornerRadius::ZERO, fill, Stroke::new(1.0_f32, stroke), egui::StrokeKind::Inside);
    let track = rect.shrink(4.0 * s);
    let left = egui::lerp(track.left()..=(track.right() - track.height()), how_on);
    let knob_rect = egui::Rect::from_min_size(egui::pos2(left, track.top()), Vec2::splat(track.height()));
    ui.painter().rect_filled(knob_rect, CornerRadius::ZERO, knob);
    if resp.has_focus() {
        focus_ring(ui.painter(), rect);
    }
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
    pub(crate) fn show(self, ui: &mut egui::Ui, value: &mut u32) {
        let s = scale(ui.ctx());
        let font = body_font(ui.ctx());
        let (height, pad) = (CONTROL_H * s, 10.0 * s);
        let unit_w = text_width(ui, self.unit, &font);
        let number_w = text_width(ui, "00000", &font);
        let field_w = (pad + number_w + pad * 0.5 + unit_w + pad).round();
        let (rect, group) = ui.allocate_exact_size(Vec2::new(field_w + height * 2.0, height), egui::Sense::hover());
        let minus = egui::Rect::from_min_size(rect.min, Vec2::splat(height));
        let plus = egui::Rect::from_min_size(egui::pos2(rect.right() - height, rect.top()), Vec2::splat(height));
        let field = egui::Rect::from_min_max(minus.right_top(), plus.left_bottom());
        ui.painter().rect_filled(field, CornerRadius::ZERO, theme::FIELD);

        let typed = group.id.with("typed");
        if self.step_button(ui, minus, "-", "Decrease") {
            *value = value.saturating_sub(self.step).max(self.min);
            ui.data_mut(|d| d.remove::<String>(typed));
        }
        if self.step_button(ui, plus, "+", "Increase") {
            *value = value.saturating_add(self.step).min(self.max);
            ui.data_mut(|d| d.remove::<String>(typed));
        }

        let mut text = ui.data(|d| d.get_temp::<String>(typed)).unwrap_or_else(|| value.to_string());
        let number = egui::Rect::from_min_size(egui::pos2(field.left() + pad, field.top()), Vec2::new(number_w, height));
        let edit = place(ui, number, bare_text_edit(&mut text, &font).id(group.id.with("text")).horizontal_align(egui::Align::RIGHT));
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

        let painter = ui.painter();
        painter.text(egui::pos2(field.right() - pad, field.center().y), egui::Align2::RIGHT_CENTER, self.unit, font, theme::TEXT_DIM);
        painter.rect_stroke(rect, CornerRadius::ZERO, Stroke::new(1.0_f32, theme::CONTROL_STROKE), egui::StrokeKind::Inside);
        if edit.has_focus() {
            focus_ring(painter, field);
        }
    }

    fn step_button(self, ui: &egui::Ui, rect: egui::Rect, sign: &str, verb: &str) -> bool {
        let resp = ui.interact(rect, ui.id().with((self.name, verb)), egui::Sense::click());
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, format!("{} {}", verb, self.name)));
        let painter = ui.painter();
        painter.rect_filled(rect, CornerRadius::ZERO, if resp.hovered() { theme::RAISED } else { theme::BUTTON });
        painter.text(rect.center(), egui::Align2::CENTER_CENTER, sign, body_font(ui.ctx()), theme::TEXT);
        if resp.has_focus() {
            focus_ring(painter, rect);
        }
        resp.clicked()
    }
}

/// Adds a widget at `rect`, inside space that has been taken already.
fn place(ui: &mut egui::Ui, rect: egui::Rect, widget: impl egui::Widget) -> egui::Response {
    let layout = egui::Layout::centered_and_justified(egui::Direction::TopDown);
    ui.new_child(egui::UiBuilder::new().max_rect(rect).layout(layout)).add(widget)
}

/// A text field without a frame of its own.
fn bare_text_edit<'a>(text: &'a mut String, font: &FontId) -> egui::TextEdit<'a> {
    egui::TextEdit::singleline(text)
        .frame(false)
        .margin(Margin::ZERO)
        .font(font.clone())
        .text_color(theme::TEXT)
        .vertical_align(egui::Align::Center)
}

/// A field to type text into. `secret` text is shown as dots.
pub(crate) fn text_field(ui: &mut egui::Ui, text: &mut String, width: f32, secret: bool) {
    let s = scale(ui.ctx());
    let font = body_font(ui.ctx());
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, CONTROL_H * s), egui::Sense::hover());
    ui.painter().rect_filled(rect, CornerRadius::ZERO, theme::FIELD);
    let edit = place(ui, rect.shrink2(Vec2::new(10.0 * s, 0.0)), bare_text_edit(text, &font).password(secret));
    ui.painter().rect_stroke(rect, CornerRadius::ZERO, Stroke::new(1.0_f32, theme::CONTROL_STROKE), egui::StrokeKind::Inside);
    if edit.has_focus() {
        focus_ring(ui.painter(), rect);
    }
}

/// A volume from 0 to 150 %, stored as a factor.
pub(crate) fn volume_slider(ui: &mut egui::Ui, name: &str, volume: &mut f32) {
    let s = scale(ui.ctx());
    let mut percent = (*volume * 100.0).round().clamp(0.0, 200.0) as u32;
    let (label, _) = ui.allocate_exact_size(Vec2::new(58.0 * s, CONTROL_H * s), egui::Sense::hover());

    let spacing = ui.spacing_mut();
    spacing.slider_width = 280.0 * s;
    spacing.slider_rail_height = 6.0 * s;
    spacing.interact_size.y = 26.0 * s;
    let slider = egui::Slider::new(&mut percent, 0..=150)
        .show_value(false)
        .trailing_fill(true);
    let resp = ui.add(slider);
    if resp.changed() {
        *volume = percent as f32 / 100.0;
    }
    resp.widget_info(|| egui::WidgetInfo::slider(true, percent as f64, name));
    let text = format!("{}%", percent);
    ui.painter().text(label.right_center(), egui::Align2::RIGHT_CENTER, text, body_font(ui.ctx()), theme::TEXT);
}

/// How loud a source is right now.
pub(crate) fn level_meter(ui: &mut egui::Ui, name: &str, level: f32) {
    let s = scale(ui.ctx());
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(346.0 * s, 14.0 * s), egui::Sense::hover());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::ProgressIndicator, true, name));
    let level = level.clamp(0.0, 1.0);
    let colour = match level {
        l if l > 0.85 => theme::RECORD,
        l if l > 0.65 => theme::LEVEL_HIGH,
        _ => theme::LEVEL_GOOD,
    };
    let painter = ui.painter();
    painter.rect_filled(rect, CornerRadius::ZERO, theme::FIELD);
    painter.rect_filled(egui::Rect::from_min_size(rect.min, Vec2::new(rect.width() * level, rect.height())), CornerRadius::ZERO, colour);
    painter.rect_stroke(rect, CornerRadius::ZERO, Stroke::new(1.0_f32, theme::CONTROL_STROKE), egui::StrokeKind::Inside);
}

/// A button showing the hotkey of `action`, to press for changing it.
pub(crate) fn hotkey_button(ui: &mut egui::Ui, action: &str, keys: &str, listening: bool) -> bool {
    let s = scale(ui.ctx());
    let accent = accent_of(ui);
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(230.0 * s, CONTROL_H * s), egui::Sense::click());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, format!("Change {}: {}", action, keys)));
    let (text, colour, fill, stroke) = if listening {
        ("Press the keys", theme::TEXT, tinted(accent), accent)
    } else if keys.trim().is_empty() {
        ("Not set", theme::TEXT_DIM, theme::BUTTON, theme::CONTROL_STROKE)
    } else {
        (keys, theme::TEXT, theme::BUTTON, theme::CONTROL_STROKE)
    };
    let fill = if resp.hovered() && !listening { theme::RAISED } else { fill };
    let painter = ui.painter();
    painter.rect(rect, CornerRadius::ZERO, fill, Stroke::new(1.0_f32, stroke), egui::StrokeKind::Inside);
    painter.text(rect.center(), egui::Align2::CENTER_CENTER, text, body_font(ui.ctx()), colour);
    if resp.has_focus() {
        focus_ring(painter, rect);
    }
    resp.clicked()
}

/// A button. `active` fills it with the accent, for the main action.
pub(crate) fn squared_button(ui: &mut egui::Ui, text: &str, active: bool, accent: Color32) -> bool {
    squared_button_sized(ui, text, active, accent, 0.0)
}

/// A button at least `min_width` wide on a 1080p screen.
pub(crate) fn squared_button_sized(ui: &mut egui::Ui, text: &str, active: bool, accent: Color32, min_width: f32) -> bool {
    if active {
        filled_button(ui, text, accent, text_on(accent), accent, min_width)
    } else {
        filled_button(ui, text, theme::BUTTON, theme::TEXT, theme::CONTROL_STROKE, min_width)
    }
}

pub(crate) fn filled_button(ui: &mut egui::Ui, text: &str, fill: Color32, text_colour: Color32, stroke: Color32, min_width: f32) -> bool {
    let s = scale(ui.ctx());
    let font = body_font(ui.ctx());
    let width = (text_width(ui, text, &font) + 32.0 * s).max(min_width * s).round();
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, CONTROL_H * s), egui::Sense::click());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), text));
    let stroke = if resp.hovered() { Stroke::new(2.0_f32, theme::TEXT) } else { Stroke::new(1.0_f32, stroke) };
    let painter = ui.painter();
    painter.rect(rect, CornerRadius::ZERO, fill, stroke, egui::StrokeKind::Inside);
    painter.text(rect.center(), egui::Align2::CENTER_CENTER, text, font, text_colour);
    if resp.has_focus() {
        focus_ring(painter, rect);
    }
    resp.clicked()
}

/// A group of things inside the clips window, with a title.
pub(crate) fn render_section_card(ui: &mut egui::Ui, header: &str, add_contents: impl FnOnce(&mut egui::Ui)) {
    let s = scale(ui.ctx());
    egui::Frame::NONE.fill(theme::ROW).inner_margin(Margin::same((20.0 * s) as i8)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        if !header.is_empty() {
            ui.label(egui::RichText::new(header).font(body_font(ui.ctx())).strong());
            ui.add_space(8.0 * s);
        }
        add_contents(ui);
    });
}
