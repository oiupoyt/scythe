//! Settings > Scythe: the program itself.

use super::*;

impl ScytheOverlayApp {
    pub(super) fn program_page(&mut self, ui: &mut egui::Ui) {
        let chosen = ACCENT_PALETTE.iter().find(|(id, _, _)| self.draft.accent_color.eq_ignore_ascii_case(id));
        let name = chosen.map_or(self.draft.accent_color.clone(), |(_, name, _)| name.to_string());
        setting_row(ui, "Accent color", Some(&name), |ui| accent_picker(ui, &mut self.draft.accent_color));
        switch_row(ui, "Monospace font", None, &mut self.draft.use_monospace_font);
        switch_row(ui, "Open the overlay on login", None, &mut self.draft.autostart_overlay);
        setting_row(ui, &format!("Version {}", self.app_version), None, |ui| {
            if squared_button(ui, "Check for updates", false, self.accent_color()) {
                self.check_for_updates();
            }
        });
        setting_row(ui, "All settings", Some("Replay stays on or off as it is"), |ui| {
            if squared_button(ui, "Reset to defaults", false, self.accent_color()) {
                self.reset_draft();
            }
        });
    }
}

/// A square of each accent colour to choose from.
fn accent_picker(ui: &mut egui::Ui, chosen: &mut String) {
    let s = scale(ui.ctx());
    let (side, gap) = (36.0 * s, 12.0 * s);
    let count = ACCENT_PALETTE.len() as f32;
    let (rect, group) = ui.allocate_exact_size(egui::vec2(count * side + (count - 1.0) * gap, side), egui::Sense::hover());
    for (i, (id, name, colour)) in ACCENT_PALETTE.into_iter().enumerate() {
        let left = rect.left() + i as f32 * (side + gap);
        let square = egui::Rect::from_min_size(egui::pos2(left, rect.top()), egui::Vec2::splat(side));
        let resp = ui.interact(square, group.id.with(i), egui::Sense::click()).on_hover_text(name);
        if resp.clicked() {
            *chosen = id.to_string();
        }
        let selected = chosen.eq_ignore_ascii_case(id);
        resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::RadioButton, true, selected, name));
        let painter = ui.painter();
        painter.rect_filled(square, CornerRadius::ZERO, colour);
        if selected {
            painter.text(square.center(), egui::Align2::CENTER_CENTER, "✔", FontId::proportional(18.0 * s), text_on(colour));
        }
        if is_highlighted(&resp) {
            painter.rect_stroke(square.expand(2.0), CornerRadius::ZERO, Stroke::new(2.0_f32, theme::TEXT), egui::StrokeKind::Outside);
        }
    }
}
