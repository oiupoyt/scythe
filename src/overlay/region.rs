//! Choosing the part of the screen to record, by dragging over it.

use super::Overlay;
use super::look::*;
use egui::{Align2, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, pos2, vec2};

/// Where the overlay's window is on the desktop.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Desktop {
    pub(super) origin: (i32, i32),
    /// Desktop pixels in a point of the window.
    pub(super) per_point: f32,
}

impl Default for Desktop {
    fn default() -> Self {
        Self { origin: (0, 0), per_point: 1.0 }
    }
}

impl Desktop {
    /// A part of the window as `capture_region` has it.
    fn region(self, part: Rect) -> [i32; 4] {
        let scaled = |v: f32| (v * self.per_point).round() as i32;
        let (x, y) = (scaled(part.left()), scaled(part.top()));
        [self.origin.0 + x, self.origin.1 + y, scaled(part.right()) - x, scaled(part.bottom()) - y]
    }

    /// Where a region is in the window.
    fn part(self, [x, y, w, h]: [i32; 4]) -> Rect {
        let point = |x: i32, y: i32| pos2((x - self.origin.0) as f32, (y - self.origin.1) as f32) / self.per_point;
        Rect::from_min_max(point(x, y), point(x + w, y + h))
    }
}

/// Smaller than this is a click, not a region.
const LEAST: f32 = 32.0;

/// A region is being chosen. `from` is where dragging began.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(super) struct Picking {
    from: Option<Pos2>,
}

impl Overlay {
    /// Takes the whole window while a region is chosen.
    pub(super) fn pick_region(&mut self, ui: &mut Ui, look: Look, screen: Rect) {
        let Some(picking) = &mut self.picking else { return };
        let response = ui.interact(screen, ui.scope_id().with("region"), Sense::drag()).on_hover_cursor(egui::CursorIcon::Crosshair);
        let pointer = ui.input(|input| input.pointer.interact_pos()).map(|at| screen.clamp(at));
        if response.drag_started() {
            picking.from = ui.input(|input| input.pointer.press_origin());
        }
        let dragged = picking.from.zip(pointer).map(|(from, to)| Rect::from_two_pos(from, to));
        let shown = dragged.or(self.draft.capture_region.map(|region| self.desktop.part(region))).map(|part| part.intersect(screen));

        let bright = shown.filter(|part| part.is_positive()).unwrap_or(Rect::from_center_size(screen.center(), vec2(0.0, 0.0)));
        let around = [
            screen.with_max_y(bright.top()),
            screen.with_min_y(bright.bottom()),
            Rect::from_min_max(pos2(screen.left(), bright.top()), bright.left_bottom()),
            Rect::from_min_max(bright.right_top(), pos2(screen.right(), bright.bottom())),
        ];
        for part in around {
            ui.painter().rect_filled(part, 0.0, DIM);
        }
        ui.painter().rect_stroke(bright, 0.0, Stroke::new(look.px(2.0), look.accent), StrokeKind::Outside);
        let hint = match dragged {
            Some(part) => {
                let [_, _, width, height] = self.desktop.region(part);
                format!("{} x {}", width, height)
            }
            None => "Drag over what to record. Escape cancels.".to_string(),
        };
        let galley = ui.painter().layout_no_wrap(hint, look.font(20.0), TEXT);
        let at = Rect::from_center_size(pos2(screen.center().x, screen.top() + look.px(64.0)), galley.size() + vec2(look.px(40.0), look.px(24.0)));
        ui.painter().rect_filled(at, 0.0, TILE_ACTIVE);
        ui.painter().galley(at.center() - galley.size() * 0.5, galley, TEXT);

        if response.drag_stopped() {
            match dragged.filter(|part| part.width() >= LEAST && part.height() >= LEAST) {
                Some(part) => {
                    self.draft.capture_region = Some(self.desktop.region(part));
                    self.draft.capture_target = "region".to_string();
                    self.picking = None;
                }
                // Try again.
                None => self.picking = Some(Picking::default()),
            }
        } else if ui.input(|input| input.key_pressed(egui::Key::Escape)) {
            self.picking = None;
            // Without a region there is nothing to record.
            if self.draft.capture_target == "region" && self.draft.capture_region.is_none() {
                self.draft.capture_target = "screen".to_string();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// On the second monitor of a scaled X11 desktop.
    #[test]
    fn test_regions_are_in_pixels_of_the_whole_desktop() {
        let desktop = Desktop { origin: (1920, 100), per_point: 1.5 };
        let part = Rect::from_min_max(pos2(10.0, 20.0), pos2(210.0, 120.0));
        let region = desktop.region(part);
        assert_eq!(region, [1935, 130, 300, 150]);
        assert_eq!(desktop.part(region), part);
    }
}
