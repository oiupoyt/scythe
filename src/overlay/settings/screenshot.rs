//! Settings > Screenshot.

use super::*;

impl ScytheOverlayApp {
    pub(crate) fn render_tab_screenshot(&mut self, ui: &mut egui::Ui, accent: Color32) {
        render_section_card(ui, "File info", |ui| {
            self.folder_setting(ui, "Directory to save screenshots:", FolderTarget::Screenshot, accent);

            ui.add_space(8.0);
            field_label(ui, "Image format:");
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                let formats = [("png", "PNG (Lossless)"), ("jpg", "JPEG (Compressed)")];
                choice(ui, &mut self.draft.screenshot_format, &formats, accent);
            });

            ui.add_space(8.0);
            field_label(ui, "Resolution preset:");
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                let presets = [
                    ("native", "Native (Source)"),
                    ("1080p", "1080p (FHD)"),
                    ("1440p", "1440p (QHD)"),
                    ("2160p", "2160p (4K UHD)"),
                    ("720p", "720p (HD)"),
                ];
                choice(ui, &mut self.draft.screenshot_resolution, &presets, accent);
            });
        });

        ui.add_space(10.0);

        render_section_card(ui, "Capture settings", |ui| {
            toggle_row(ui, &mut self.draft.screenshot_cursor, "Capture mouse cursor in screenshot", accent);

            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("Screenshot shortcut:").size(11.5).color(Color32::WHITE));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(
                        egui::RichText::new(&self.draft.screenshot_hotkey)
                            .font(FontId::monospace(11.5))
                            .color(readable_accent(accent)),
                    );
                });
            });

            ui.add_space(8.0);
            ui.horizontal(|ui| {
                field_label(ui, "Command:");
                ui.add_space(4.0);
                ui.label(egui::RichText::new("scythe --screenshot").font(FontId::monospace(11.0)).color(Color32::from_rgb(160, 200, 255)));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if squared_button_sized(ui, "Take Screenshot", true, accent, Some(egui::vec2(130.0, 26.0))) {
                        self.effects.run(Effect::TakeScreenshot(Box::new(self.draft.clone())));
                    }
                });
            });
        });
    }
}
