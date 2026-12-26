//! The controls everything is made of. All of them take the mouse, the
//! keyboard and a controller, and show which one has the focus.

use super::look::*;
use egui::{Align2, Color32, Rect, Response, Sense, Stroke, StrokeKind, Ui, Vec2, WidgetInfo, WidgetType, pos2, vec2};

/// The pointer is over it, or the keyboard is on it.
pub(super) fn is_lit(response: &Response) -> bool {
    response.hovered() || response.has_focus()
}

/// Takes clicks at `rect`. `name` is what a screen reader says.
pub(super) fn clickable(ui: &Ui, rect: Rect, name: &str) -> Response {
    let response = ui.interact(rect, ui.id().with(name), Sense::click());
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, name));
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// A ring around what has the keyboard, with a gap so it shows on any fill.
pub(super) fn focus_ring(ui: &Ui, look: Look, rect: Rect) {
    let stroke = Stroke::new(look.px(2.0), TEXT);
    ui.painter().rect_stroke(rect.expand(look.px(2.0)), 0.0, stroke, StrokeKind::Outside);
}

pub(super) fn picture(ui: &Ui, texture: &egui::TextureHandle, center: egui::Pos2, height: f32, tint: Color32) {
    let size = texture.size_vec2();
    let rect = Rect::from_center_size(center, vec2(height * size.x / size.y.max(1.0), height));
    ui.painter().image(texture.id(), rect, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), tint);
}

pub(super) fn text_width(ui: &Ui, text: &str, font: &egui::FontId) -> f32 {
    ui.painter().layout_no_wrap(text.to_string(), font.clone(), TEXT).size().x
}

/// A button at `rect`. `fill` marks the main action; None is a plain one.
pub(super) fn button_at(ui: &Ui, look: Look, rect: Rect, text: &str, fill: Option<Color32>) -> bool {
    let response = clickable(ui, rect, text);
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

/// A page's settings: one below the other, the name on the left and the
/// control on the right.
pub(super) struct Rows<'a> {
    pub(super) ui: &'a mut Ui,
    pub(super) look: Look,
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
        let (rect, _) = self.ui.allocate_exact_size(vec2(self.ui.available_width(), look.px(66.0)), Sense::hover());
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
        response.widget_info(|| WidgetInfo::selected(WidgetType::Checkbox, true, *on, name));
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
            let response = self.ui.interact(cell, self.ui.id().with((name, option)), Sense::click());
            if response.clicked() {
                *value = option.to_string();
            }
            let selected = value.eq_ignore_ascii_case(option);
            response.widget_info(|| WidgetInfo::selected(WidgetType::RadioButton, true, selected, *label));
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
