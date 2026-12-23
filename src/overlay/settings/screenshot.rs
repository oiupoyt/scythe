//! Settings > Screenshot.

use super::*;

impl ScytheOverlayApp {
    pub(crate) fn render_tab_screenshot(&mut self, ui: &mut egui::Ui, accent: Color32) {
        render_section_card(ui, "File info", |ui| {
            ui.label(egui::RichText::new("Directory to save screenshots:").size(11.5).color(Color32::from_rgb(180, 185, 190)));
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                let edit_w = (ui.available_width() - 80.0 - 60.0 - ui.spacing().item_spacing.x * 2.0).max(60.0);
                ui.add(egui::TextEdit::singleline(&mut self.screenshot_dir).desired_width(edit_w));
                if squared_button_sized(ui, "Browse", false, accent, Some(egui::vec2(76.0, 26.0))) {
                    pick_folder(&self.screenshot_dir, FolderTarget::Screenshot, self.folder_tx.clone(), self.folder_picking_active.clone());
                }
                if squared_button_sized(ui, "Open", false, accent, Some(egui::vec2(56.0, 26.0))) {
                    open_folder(&ScytheConfig::expand_tilde(&self.screenshot_dir));
                }
            });

            ui.add_space(8.0);
            ui.label(egui::RichText::new("Image format:").size(11.5).color(Color32::from_rgb(180, 185, 190)));
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                for (fmt_id, label) in [("png", "PNG (Lossless)"), ("jpg", "JPEG (Compressed)")] {
                    if squared_button(ui, label, self.screenshot_format.to_lowercase() == fmt_id, accent) {
                        self.screenshot_format = fmt_id.to_string();
                    }
                }
            });

            ui.add_space(8.0);
            ui.label(egui::RichText::new("Resolution preset:").size(11.5).color(Color32::from_rgb(180, 185, 190)));
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                let presets = [
                    ("native", "Native (Source)"),
                    ("1080p", "1080p (FHD)"),
                    ("1440p", "1440p (QHD)"),
                    ("2160p", "2160p (4K UHD)"),
                    ("720p", "720p (HD)"),
                ];
                for (res_id, label) in presets {
                    if squared_button(ui, label, self.screenshot_resolution == res_id, accent) {
                        self.screenshot_resolution = res_id.to_string();
                    }
                }
            });
        });

        ui.add_space(10.0);

        render_section_card(ui, "Capture settings", |ui| {
            ui.horizontal(|ui| {
                let mut cur = self.screenshot_cursor;
                if toggle_switch(ui, &mut cur, accent).changed() {
                    self.screenshot_cursor = cur;
                }
                ui.label(egui::RichText::new("Capture mouse cursor in screenshot").size(11.5).color(Color32::WHITE));
            });

            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("Screenshot shortcut:").size(11.5).color(Color32::WHITE));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(egui::RichText::new(&self.config.screenshot_hotkey).font(FontId::monospace(11.5)).color(readable_accent(accent)));
                });
            });

            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("Command:").size(11.5).color(Color32::from_rgb(180, 185, 190)));
                ui.add_space(4.0);
                ui.label(egui::RichText::new("scythe --screenshot").font(FontId::monospace(11.0)).color(Color32::from_rgb(160, 200, 255)));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if squared_button_sized(ui, "Take Screenshot", true, accent, Some(egui::vec2(130.0, 26.0))) {
                        self.take_screenshot();
                    }
                });
            });
        });
    }
}
