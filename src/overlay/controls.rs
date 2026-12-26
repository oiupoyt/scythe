//! The controls everything is made of. All of them take the mouse, the
//! keyboard and a controller, and show which one has the focus.

use super::look::*;
use egui::{Align2, Color32, Rect, Response, Role, Sense, Stroke, StrokeKind, Ui, Vec2, WidgetInfo, pos2, vec2};

/// The pointer is over it, or the keyboard is on it.
pub(super) fn is_lit(response: &Response) -> bool {
    response.hovered() || response.has_focus()
}

/// One of a list of pages. Returns whether it was chosen.
pub(super) fn topic_at(ui: &Ui, look: Look, rect: Rect, name: &str, current: bool) -> bool {
    let response = clickable(ui, rect, name);
    if current {
        ui.painter().rect_filled(rect, 0.0, PAGE);
        ui.painter().rect_filled(rect.with_max_x(rect.left() + look.px(4.0)), 0.0, look.accent);
    }
    let colour = if current || is_lit(&response) { TEXT } else { TEXT_DIM };
    ui.painter().text(rect.left_center() + vec2(look.px(28.0), 0.0), Align2::LEFT_CENTER, name, look.body(), colour);
    if response.has_focus() {
        ui.painter().rect_stroke(rect, 0.0, Stroke::new(look.px(2.0), TEXT), StrokeKind::Inside);
    }
    response.clicked()
}

/// Takes clicks at `rect`. `name` is what a screen reader says.
pub(super) fn clickable(ui: &Ui, rect: Rect, name: &str) -> Response {
    let response = ui.interact(rect, ui.scope_id().with(name), Sense::click());
    response.widget_info(|| WidgetInfo::labeled(Role::Button, true, name));
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// A ring around what has the keyboard, with a gap so it shows on any fill.
pub(super) fn focus_ring(ui: &Ui, look: Look, rect: Rect) {
    let stroke = Stroke::new(look.px(2.0), TEXT);
    ui.painter().rect_stroke(rect.expand(look.px(2.0)), 0.0, stroke, StrokeKind::Outside);
}

pub(super) fn picture(ui: &Ui, texture: &egui::TextureHandle, center: egui::Pos2, height: f32, tint: Color32) {
    let size = texture.resolution_vec2();
    let rect = Rect::from_center_size(center, vec2(height * size.x / size.y.max(1.0), height));
    ui.painter().image(texture.id(), rect, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), tint);
}

pub(super) fn text_width(ui: &Ui, text: &str, font: &egui::FontId) -> f32 {
    ui.painter().layout_no_wrap(text.to_string(), font.clone(), TEXT).size().x
}

/// A button at `rect`. `fill` marks the main action; None is a plain one.
pub(super) fn button_at(ui: &Ui, look: Look, rect: Rect, text: &str, fill: Option<Color32>) -> bool {
    named_button_at(ui, look, rect, text, text, fill)
}

/// A button whose text alone does not say what it is for: `name` does.
fn named_button_at(ui: &Ui, look: Look, rect: Rect, name: &str, text: &str, fill: Option<Color32>) -> bool {
    let response = clickable(ui, rect, name);
    let colour = match fill {
        Some(fill) => fill,
        None if response.hovered() => BUTTON_HOVER,
        None => BUTTON,
    };
    ui.painter().rect_filled(rect, 0.0, colour);
    if fill.is_some() && response.hovered() {
        ui.painter().rect_stroke(rect, 0.0, Stroke::new(look.px(2.0), TEXT), StrokeKind::Inside);
    }
    ui.painter().text(rect.center(), Align2::CENTER_CENTER, text, look.body(), text_on(colour));
    if response.has_focus() {
        focus_ring(ui, look, rect);
    }
    response.clicked()
}

/// A slider from 0 to 1. The arrow keys move it by `step`.
pub(super) fn slider_at(ui: &mut Ui, look: Look, place: Rect, name: &str, share: &mut f32, step: f32) {
    let id = ui.scope_id().with(("slider", name));
    let response = ui.interact(place, id, Sense::click_and_drag());
    if let Some(pointer) = response.interact_pointer_pos() {
        *share = ((pointer.x - place.left()) / place.width()).clamp(0.0, 1.0);
    }
    if response.has_focus() {
        let arrows = egui::EventFilter { horizontal_arrows: true, ..Default::default() };
        ui.memory_mut(|memory| memory.set_focus_lock_filter(id, arrows));
        let count = |key| ui.input(|input| input.num_presses(key)) as f32;
        *share = (*share + (count(egui::Key::ArrowRight) - count(egui::Key::ArrowLeft)) * step).clamp(0.0, 1.0);
    }
    response.widget_info(|| WidgetInfo::slider(true, *share as f64, name));
    let rail = Rect::from_center_size(place.center(), vec2(place.width(), look.px(6.0)));
    let x = rail.left() + rail.width() * *share;
    let painter = ui.painter();
    painter.rect(rail, 0.0, FIELD, Stroke::new(1.0, OUTLINE), StrokeKind::Outside);
    painter.rect_filled(rail.with_max_x(x), 0.0, look.accent);
    painter.rect_filled(Rect::from_center_size(pos2(x, rail.center().y), vec2(look.px(8.0), look.px(22.0))), 0.0, TEXT);
    if response.has_focus() {
        focus_ring(ui, look, place);
    }
}

/// A page's settings: one below the other, the name on the left and the
/// control on the right.
pub(super) struct Rows<'a> {
    pub(super) ui: &'a mut Ui,
    pub(super) look: Look,
    /// How high a row is on a 1080p screen.
    pub(super) height: f32,
}

const CONTROL: f32 = 40.0;

impl Rows<'_> {
    pub(super) fn heading(&mut self, text: &str) {
        let look = self.look;
        let (rect, _) = self.ui.allocate_exact_size(vec2(self.ui.available_width(), look.px(56.0)), Sense::hover());
        let at = pos2(rect.left(), rect.bottom() - look.px(12.0));
        self.ui.painter().text(at, Align2::LEFT_BOTTOM, text, look.font(20.0), TEXT);
        self.ui.painter().hline(rect.x_range(), rect.bottom(), Stroke::new(1.0, OUTLINE));
    }

    /// Makes a row and returns where its control goes: `width` wide, on the
    /// right.
    fn row(&mut self, name: &str, note: &str, width: f32) -> Rect {
        let look = self.look;
        let (rect, _) = self.ui.allocate_exact_size(vec2(self.ui.available_width(), look.px(self.height)), Sense::hover());
        let painter = self.ui.painter().with_clip_rect(rect.with_max_x(rect.right() - width - look.px(16.0)).intersect(self.ui.clip_rect()));
        if note.is_empty() {
            painter.text(rect.left_center(), Align2::LEFT_CENTER, name, look.body(), TEXT);
        } else {
            painter.text(rect.left_center(), Align2::LEFT_BOTTOM, name, look.body(), TEXT);
            painter.text(rect.left_center() + vec2(0.0, look.px(3.0)), Align2::LEFT_TOP, note, look.note(), TEXT_DIM);
        }
        self.ui.painter().hline(rect.x_range(), rect.bottom(), Stroke::new(1.0, LINE));
        Rect::from_center_size(pos2(rect.right() - width * 0.5, rect.center().y), vec2(width, look.px(CONTROL)))
    }

    pub(super) fn switch(&mut self, name: &str, note: &str, on: &mut bool) {
        let look = self.look;
        let place = self.row(name, note, look.px(52.0));
        let rect = Rect::from_center_size(place.center(), vec2(place.width(), look.px(28.0)));
        let response = clickable(self.ui, rect, name);
        if response.clicked() {
            *on = !*on;
        }
        response.widget_info(|| WidgetInfo::selected(Role::CheckBox, true, *on, name));
        let how_on = self.ui.ctx().animate_bool_with_time(response.id, *on, 0.1);
        let fill = if *on { look.accent } else { FIELD };
        let outline = if response.hovered() { TEXT } else if *on { look.accent } else { OUTLINE };
        let painter = self.ui.painter();
        painter.rect(rect, 0.0, fill, Stroke::new(1.0, outline), StrokeKind::Inside);
        let track = rect.shrink(look.px(5.0));
        let left = egui::lerp(track.left()..=track.right() - track.height(), how_on);
        let knob = Rect::from_min_size(pos2(left, track.top()), Vec2::splat(track.height()));
        painter.rect_filled(knob, 0.0, if *on { text_on(look.accent) } else { TEXT_DIM });
        if response.has_focus() {
            focus_ring(self.ui, look, rect);
        }
    }

    /// One of several values: `(value, label)` each.
    pub(super) fn choice(&mut self, name: &str, note: &str, value: &mut String, options: &[(&str, &str)]) {
        let look = self.look;
        let widths: Vec<f32> = options.iter().map(|(_, label)| (text_width(self.ui, label, &look.body()) + look.px(32.0)).round()).collect();
        let place = self.row(name, note, widths.iter().sum());
        self.ui.painter().rect_filled(place, 0.0, FIELD);
        let mut left = place.left();
        let mut focused = None;
        for ((option, label), width) in options.iter().zip(widths) {
            let cell = Rect::from_min_size(pos2(left, place.top()), vec2(width, place.height()));
            left += width;
            let response = self.ui.interact(cell, self.ui.scope_id().with((name, option)), Sense::click());
            if response.clicked() {
                *value = option.to_string();
            }
            let selected = value.eq_ignore_ascii_case(option);
            response.widget_info(|| WidgetInfo::selected(Role::RadioButton, true, selected, *label));
            let fill = match (selected, response.hovered()) {
                (true, _) => look.accent,
                (false, true) => BUTTON_HOVER,
                (false, false) => FIELD,
            };
            self.ui.painter().rect_filled(cell, 0.0, fill);
            self.ui.painter().text(cell.center(), Align2::CENTER_CENTER, label, look.body(), text_on(fill));
            if response.has_focus() {
                focused = Some(cell);
            }
        }
        self.ui.painter().rect_stroke(place, 0.0, Stroke::new(1.0, OUTLINE), StrokeKind::Inside);
        if let Some(cell) = focused {
            focus_ring(self.ui, look, cell);
        }
    }

    /// A line of text under the rows above.
    pub(super) fn note(&mut self, text: &str) {
        let job = egui::text::LayoutJob::simple(text.to_string(), self.look.note(), TEXT_DIM, self.ui.available_width());
        let galley = self.ui.painter().layout_job(job);
        let (rect, _) = self.ui.allocate_exact_size(vec2(self.ui.available_width(), galley.size().y + self.look.px(24.0)), Sense::hover());
        self.ui.painter().galley(rect.min + vec2(0.0, self.look.px(12.0)), galley, TEXT_DIM);
    }

    /// Buttons beside a name. Returns which one was pressed.
    pub(super) fn buttons(&mut self, name: &str, note: &str, labels: &[&str]) -> Option<usize> {
        let look = self.look;
        let gap = look.px(8.0);
        let widths: Vec<f32> = labels.iter().map(|label| (text_width(self.ui, label, &look.body()) + look.px(36.0)).round()).collect();
        let place = self.row(name, note, widths.iter().sum::<f32>() + gap * labels.len().saturating_sub(1) as f32);
        let mut left = place.left();
        let mut pressed = None;
        for (i, (label, width)) in labels.iter().zip(widths).enumerate() {
            let rect = Rect::from_min_size(pos2(left, place.top()), vec2(width, place.height()));
            left += width + gap;
            if named_button_at(self.ui, look, rect, label, label, None) {
                pressed = Some(i);
            }
        }
        pressed
    }

    /// Text to type. A `secret` is shown as dots.
    pub(super) fn text(&mut self, name: &str, note: &str, text: &mut String, secret: bool) {
        self.text_and_button(name, note, text, secret, None);
    }

    /// Text to type, and a button that does something with it. Returns
    /// whether that was pressed.
    pub(super) fn text_and_button(&mut self, name: &str, note: &str, text: &mut String, secret: bool, button: Option<&str>) -> bool {
        let look = self.look;
        let mut place = self.row(name, note, (self.ui.available_width() * 0.62).round());
        let mut pressed = false;
        if let Some(label) = button {
            let width = (text_width(self.ui, label, &look.body()) + look.px(36.0)).round();
            let rect = place.with_min_x(place.right() - width);
            place.max.x = rect.left() - look.px(8.0);
            pressed = named_button_at(self.ui, look, rect, &format!("{}: {}", label, name), label, None);
        }
        self.ui.painter().rect_filled(place, 0.0, FIELD);
        let edit = egui::TextEdit::singleline(text)
            .id(self.ui.scope_id().with(name))
            .frame(egui::Frame::NONE)
            .margin(egui::Margin::ZERO)
            .password(secret)
            .font(look.body())
            .text_color(TEXT)
            .align(Align2::LEFT_CENTER);
        let layout = egui::Layout::centered_and_justified(egui::Direction::TopDown);
        let inside = egui::UiBuilder::new().max_rect(place.shrink2(vec2(look.px(12.0), 0.0))).layout(layout);
        let response = self.ui.new_child(inside).add(edit);
        response.widget_info(|| WidgetInfo::labeled(Role::TextInput, true, name));
        self.ui.painter().rect_stroke(place, 0.0, Stroke::new(1.0, OUTLINE), StrokeKind::Inside);
        if response.has_focus() {
            focus_ring(self.ui, look, place);
        }
        pressed
    }

    /// A volume up to 150 %, with how loud the source is now under it.
    pub(super) fn volume(&mut self, name: &str, volume: &mut f32, level: f32) {
        const MOST: f32 = 1.5;
        let look = self.look;
        let place = self.row(name, &format!("{:.0} %", *volume * 100.0), look.px(360.0));
        let track = place.with_max_y(place.bottom() - look.px(10.0));
        let mut share = (*volume / MOST).clamp(0.0, 1.0);
        slider_at(self.ui, look, track, name, &mut share, 0.05 / MOST);
        if share != (*volume / MOST).clamp(0.0, 1.0) {
            *volume = (share * MOST * 20.0).round() / 20.0;
        }
        let painter = self.ui.painter();
        let meter = Rect::from_min_size(pos2(place.left(), place.bottom() - look.px(5.0)), vec2(place.width(), look.px(4.0)));
        let level = level.clamp(0.0, 1.0);
        painter.rect_filled(meter, 0.0, FIELD);
        let loud = if level > 0.9 { RED } else { LEVEL };
        painter.rect_filled(meter.with_max_x(meter.left() + meter.width() * level), 0.0, loud);
    }

    /// The keys of a hotkey, to press for changing it.
    pub(super) fn keys(&mut self, name: &str, note: &str, keys: &str, listening: bool) -> bool {
        let look = self.look;
        let place = self.row(name, note, look.px(240.0));
        let response = clickable(self.ui, place, &format!("Change: {}", name));
        let (text, colour) = match (listening, keys.trim().is_empty()) {
            (true, _) => ("Press the keys", TEXT),
            (false, true) => ("Not set", TEXT_DIM),
            (false, false) => (keys, TEXT),
        };
        let fill = if response.hovered() { BUTTON_HOVER } else { BUTTON };
        let outline = if listening { Stroke::new(look.px(2.0), look.accent) } else { Stroke::NONE };
        self.ui.painter().rect(place, 0.0, fill, outline, StrokeKind::Inside);
        self.ui.painter().text(place.center(), Align2::CENTER_CENTER, text, look.body(), colour);
        if response.has_focus() {
            focus_ring(self.ui, look, place);
        }
        response.clicked()
    }

    /// Colours to choose from: `(value, name, colour)` each.
    pub(super) fn swatches(&mut self, name: &str, note: &str, value: &mut String, colours: &[(&str, &str, Color32)]) {
        let look = self.look;
        let (side, gap) = (look.px(36.0), look.px(12.0));
        let place = self.row(name, note, colours.len() as f32 * (side + gap) - gap);
        for (i, (id, colour_name, colour)) in colours.iter().enumerate() {
            let at = pos2(place.left() + i as f32 * (side + gap), place.center().y - side * 0.5);
            let rect = Rect::from_min_size(at, Vec2::splat(side));
            let response = clickable(self.ui, rect, colour_name);
            if response.clicked() {
                *value = id.to_string();
            }
            let selected = value.eq_ignore_ascii_case(id);
            response.widget_info(|| WidgetInfo::selected(Role::RadioButton, true, selected, *colour_name));
            self.ui.painter().rect_filled(rect, 0.0, *colour);
            if selected {
                self.ui.painter().rect_filled(Rect::from_center_size(rect.center(), Vec2::splat(look.px(12.0))), 0.0, text_on(*colour));
            }
            if is_lit(&response) {
                focus_ring(self.ui, look, rect);
            }
        }
    }

    /// A value to step through with - and +.
    pub(super) fn stepper(&mut self, name: &str, note: &str, shown: &str) -> i32 {
        let look = self.look;
        let side = look.px(CONTROL);
        let place = self.row(name, note, look.px(150.0) + side * 2.0);
        let less = Rect::from_min_size(place.min, Vec2::splat(side));
        let more = Rect::from_min_size(pos2(place.right() - side, place.top()), Vec2::splat(side));
        self.ui.painter().rect_filled(place, 0.0, FIELD);
        self.ui.painter().text(place.center(), Align2::CENTER_CENTER, shown, look.body(), TEXT);
        let mut step = 0;
        for (rect, sign, direction, verb) in [(less, "-", -1, "Less"), (more, "+", 1, "More")] {
            let response = clickable(self.ui, rect, &format!("{}: {}", verb, name));
            self.ui.painter().rect_filled(rect, 0.0, if response.hovered() { BUTTON_HOVER } else { BUTTON });
            self.ui.painter().text(rect.center(), Align2::CENTER_CENTER, sign, look.font(20.0), TEXT);
            if response.has_focus() {
                focus_ring(self.ui, look, rect);
            }
            if response.clicked() {
                step = direction;
            }
        }
        step
    }
}
