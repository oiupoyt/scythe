//! The window offering, running and finishing an update.

use super::*;
use crate::updater::UpdateStatus;

/// Whether an update status is worth a window. Dismissing hides an offer
/// and a finished update, never one that is being installed.
pub(crate) fn update_needs_popup(status: &UpdateStatus, dismissed: bool, do_not_ask: bool) -> bool {
    match status {
        UpdateStatus::Available(_) => !dismissed && !do_not_ask,
        UpdateStatus::Updating { .. } => true,
        UpdateStatus::Updated { .. } => !dismissed,
        _ => false,
    }
}

impl ScytheOverlayApp {
    /// The update status, when its window is showing.
    pub(crate) fn update_popup(&self) -> Option<UpdateStatus> {
        let status = self.update_status.lock().ok()?.clone();
        update_needs_popup(&status, self.update_dismissed, self.config.do_not_ask_updates && !self.update_asked).then_some(status)
    }

    pub(crate) fn render_update_popup(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        let Some(status) = self.update_popup() else { return };
        let (title, first_line, second_line) = match &status {
            UpdateStatus::Available(info) => (
                "Update available",
                format!("Scythe {} is out. You have {}.", info.version, self.app_version),
                "Download and install it now?".to_string(),
            ),
            UpdateStatus::Updating { version, progress } => ("Updating Scythe", format!("Installing version {}.", version), progress.clone()),
            UpdateStatus::Updated { version, message } => ("Update complete", format!("Scythe {} is installed.", version), message.clone()),
            _ => return,
        };

        let s = scale(ctx);
        let screen = ctx.screen_rect();
        let size = Vec2::new(560.0 * s, 236.0 * s).min(screen.size());
        let left_top = egui::pos2((screen.width() - size.x) * 0.5, (screen.height() - size.y) * 0.4).floor();
        let window = egui::Rect::from_min_size(left_top, size);
        let accent = self.accent_color();

        // Darkens the rest, and takes the clicks meant for it.
        ui.painter().rect_filled(screen, CornerRadius::ZERO, theme::DIALOG_BACKDROP);
        let _ = ui.allocate_rect(screen, egui::Sense::click());
        draw_window_shadow(ui.painter(), window, 1.0);
        ui.painter().rect_filled(window, CornerRadius::ZERO, theme::WINDOW);

        let inner = window.shrink(28.0 * s);
        let mut child_ui = ui.new_child(egui::UiBuilder::new().max_rect(inner));
        child_ui.label(egui::RichText::new(title).size(22.0 * s).strong());
        child_ui.add_space(10.0 * s);
        child_ui.label(egui::RichText::new(first_line).font(body_font(ctx)));
        child_ui.label(egui::RichText::new(second_line).font(body_font(ctx)).color(theme::TEXT_DIM));

        let actions = egui::Rect::from_min_max(egui::pos2(inner.left(), inner.bottom() - 38.0 * s), inner.max);
        let mut child_ui = ui.new_child(egui::UiBuilder::new().max_rect(actions));
        button_line(&mut child_ui, |ui| {
            if matches!(status, UpdateStatus::Available(_)) {
                toggle_switch(ui, &mut self.popup_do_not_ask, "Do not ask again");
                ui.label(egui::RichText::new("Do not ask again").font(body_font(ui.ctx())).color(theme::TEXT_DIM));
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                match &status {
                    UpdateStatus::Available(info) => {
                        let update = squared_button_sized(ui, "Update now", true, accent, 0.0);
                        let later = squared_button_sized(ui, "Later", false, accent, 0.0);
                        if (update || later) && self.popup_do_not_ask {
                            self.change_config(|config| config.do_not_ask_updates = true);
                        }
                        if update {
                            self.effects.run(Effect::InstallUpdate(Box::new(info.clone())));
                            self.show_hud_notification("UPDATER", "Downloading the update...", ToastIcon::Info);
                        }
                        if later {
                            self.update_dismissed = true;
                        }
                    }
                    UpdateStatus::Updating { .. } => {
                        ui.label(egui::RichText::new("This takes a moment").font(body_font(ui.ctx())).color(theme::TEXT_DIM));
                    }
                    UpdateStatus::Updated { .. } => {
                        if squared_button_sized(ui, "Restart now", true, accent, 0.0) {
                            self.effects.run(Effect::Restart);
                        }
                        if squared_button_sized(ui, "Close", false, accent, 0.0) {
                            self.update_dismissed = true;
                        }
                    }
                    _ => {}
                }
            });
        });
    }
}
