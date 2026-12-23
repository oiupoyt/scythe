//! The window offering, running and finishing an update.

use super::*;

impl ScytheOverlayApp {
    pub(crate) fn render_update_popup(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        let cur = self.update_status.lock().ok().map(|g| g.clone()).unwrap_or_default();
        let (should_render, title, version_badge, body_lines, show_do_not_ask) = match &cur {
            crate::updater::UpdateStatus::Available(info) => {
                if self.update_dismissed || self.config.do_not_ask_updates {
                    (false, "", "", vec![], false)
                } else {
                    (
                        true,
                        "Update Available",
                        info.version.as_str(),
                        vec![
                            format!("A new version of Scythe is available (v{}). Installed: v{}.", info.version, self.app_version),
                            "Would you like to download and install the update locally?".to_string(),
                        ],
                        true,
                    )
                }
            }
            crate::updater::UpdateStatus::Updating { version, progress } => {
                (
                    true,
                    "Updating Scythe...",
                    version.as_str(),
                    vec![
                        format!("Downloading and applying update v{}...", version),
                        progress.clone(),
                    ],
                    false,
                )
            }
            crate::updater::UpdateStatus::Updated { version, message } => {
                (
                    true,
                    "Update Complete!",
                    version.as_str(),
                    vec![
                        format!("Scythe has been updated to v{}.", version),
                        message.clone(),
                    ],
                    false,
                )
            }
            _ => (false, "", "", vec![], false),
        };

        if !should_render {
            return;
        }

        let screen_rect = ctx.screen_rect();
        let modal_w = 480.0_f32;
        let modal_h = 220.0_f32;
        let modal_x = ((screen_rect.width() - modal_w) * 0.5).floor();
        let modal_y = ((screen_rect.height() - modal_h) * 0.40).floor();
        let modal_rect = egui::Rect::from_min_size(egui::pos2(modal_x, modal_y), Vec2::new(modal_w, modal_h));

        let accent = self.accent_color();

        // 1. Semi-translucent backdrop scrim to focus attention
        ui.painter().rect_filled(
            screen_rect,
            CornerRadius::ZERO,
            Color32::from_rgba_unmultiplied(0, 0, 0, 180),
        );

        // Block interaction outside modal
        let _ = ui.allocate_rect(screen_rect, egui::Sense::click());

        // 2. Obsidian card container (1:1 GPU Screen Recorder theme)
        let painter = ui.painter();
        painter.rect_filled(modal_rect, CornerRadius::ZERO, Color32::from_rgb(10, 11, 14));
        painter.rect_stroke(modal_rect, CornerRadius::ZERO, Stroke::new(1.5_f32, accent), egui::StrokeKind::Inside);

        // Top accent laser stripe
        let stripe_rect = egui::Rect::from_min_size(modal_rect.min, Vec2::new(modal_w, 3.0));
        painter.rect_filled(stripe_rect, CornerRadius::ZERO, accent);

        // 3. Inner contents
        let inner_rect = modal_rect.shrink(18.0);
        let mut child_ui = ui.new_child(egui::UiBuilder::new().max_rect(inner_rect));

        // Header: Scythe Icon + Title + version badge
        child_ui.horizontal(|ui| {
            let icon_center = egui::pos2(ui.cursor().min.x + 14.0, ui.cursor().min.y + 12.0);
            draw_scythe_icon(ui.painter(), icon_center, 18.0, accent);
            ui.add_space(32.0);
            ui.label(
                egui::RichText::new(title)
                    .size(15.0)
                    .strong()
                    .color(Color32::WHITE),
            );
            if !version_badge.is_empty() {
                ui.add_space(8.0);
                let badge_text = format!("v{}", version_badge);
                let badge_bg = Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 35);
                let badge_stroke = Stroke::new(1.0_f32, accent);
                let galley = ui.painter().layout_no_wrap(
                    badge_text.clone(),
                    FontId::proportional(11.0),
                    accent,
                );
                let badge_rect = egui::Rect::from_min_size(
                    ui.cursor().min + egui::vec2(0.0, 3.0),
                    galley.size() + egui::vec2(12.0, 6.0),
                );
                ui.painter().rect(badge_rect, CornerRadius::ZERO, badge_bg, badge_stroke, egui::StrokeKind::Inside);
                ui.painter().text(
                    badge_rect.center(),
                    egui::Align2::CENTER_CENTER,
                    badge_text,
                    FontId::proportional(11.0),
                    accent,
                );
            }
        });

        child_ui.add_space(14.0);

        // Body lines
        if let Some(first) = body_lines.first() {
            child_ui.label(
                egui::RichText::new(first)
                    .size(12.0)
                    .color(Color32::from_rgb(220, 225, 235)),
            );
        }
        if let Some(second) = body_lines.get(1) {
            child_ui.add_space(2.0);
            child_ui.label(
                egui::RichText::new(second)
                    .size(11.5)
                    .color(Color32::from_rgb(155, 160, 170)),
            );
        }

        child_ui.add_space(12.0);

        if show_do_not_ask {
            child_ui.checkbox(
                &mut self.popup_do_not_ask,
                egui::RichText::new("Do not ask next time")
                    .size(10.5)
                    .color(Color32::from_rgb(175, 180, 190)),
            );
            child_ui.add_space(12.0);
        }

        // Action buttons based on current state
        child_ui.horizontal(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                match &cur {
                    crate::updater::UpdateStatus::Available(info) => {
                        if squared_button_sized(ui, "Update Now", true, accent, Some(egui::vec2(100.0, 28.0))) {
                            if self.popup_do_not_ask {
                                self.config.do_not_ask_updates = true;
                                let _ = self.config.save();
                            }
                            crate::updater::spawn_auto_update(info.clone(), self.update_status.clone());
                            self.show_hud_notification("UPDATER", "Downloading and applying update locally...", crate::overlay::ToastIcon::Info);
                        }

                        ui.add_space(10.0);

                        if squared_button_sized(ui, "Later", false, accent, Some(egui::vec2(70.0, 28.0))) {
                            if self.popup_do_not_ask {
                                self.config.do_not_ask_updates = true;
                                let _ = self.config.save();
                            }
                            self.update_dismissed = true;
                        }
                    }
                    crate::updater::UpdateStatus::Updating { .. } => {
                        ui.label(
                            egui::RichText::new("Please wait while update completes...")
                                .size(11.5)
                                .color(Color32::from_rgb(96, 165, 250)),
                        );
                    }
                    crate::updater::UpdateStatus::Updated { .. } => {
                        if squared_button_sized(ui, "Restart Now", true, accent, Some(egui::vec2(110.0, 28.0))) {
                            crate::updater::restart_application();
                        }
                        ui.add_space(10.0);
                        if squared_button_sized(ui, "Close", false, accent, Some(egui::vec2(70.0, 28.0))) {
                            self.update_dismissed = true;
                        }
                    }
                    _ => {}
                }
            });
        });
    }
}
