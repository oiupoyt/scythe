//! Settings > Record.

use super::*;

impl ScytheOverlayApp {
    pub(crate) fn render_tab_record(&mut self, ui: &mut egui::Ui, accent: Color32) {
        self.render_audio_controls(ui, accent);

        ui.add_space(10.0);

        render_section_card(ui, "Video", |ui| {
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("Video quality:").size(11.5).color(Color32::from_rgb(180, 185, 190)));
                if squared_button(ui, "Constant bitrate (Recommended)", self.video_quality_mode == "cbr", accent) {
                    self.video_quality_mode = "cbr".to_string();
                }
                if squared_button(ui, "Variable bitrate", self.video_quality_mode == "vbr", accent) {
                    self.video_quality_mode = "vbr".to_string();
                }
            });

            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(egui::RichText::new("Video bitrate:").size(11.5).color(Color32::from_rgb(180, 185, 190)));
                    ui.add_space(2.0);
                    numeric_input_box(ui, &mut self.bitrate_input_str, &mut self.bitrate_mbps, 5, 150, 5, "Mbps", accent);
                });
                ui.add_space(16.0);
                ui.vertical(|ui| {
                    ui.label(egui::RichText::new("Frame rate:").size(11.5).color(Color32::from_rgb(180, 185, 190)));
                    ui.add_space(2.0);
                    numeric_input_box(ui, &mut self.fps_input_str, &mut self.target_fps, crate::config::MIN_FPS, crate::config::MAX_FPS, 5, "FPS", accent);
                });
                ui.add_space(16.0);
                ui.vertical(|ui| {
                    ui.label(egui::RichText::new("Color range:").size(11.5).color(Color32::from_rgb(180, 185, 190)));
                    ui.add_space(2.0);
                    ui.horizontal(|ui| {
                        if squared_button(ui, "Full", self.color_range == "full", accent) {
                            self.color_range = "full".to_string();
                        }
                        if squared_button(ui, "Limited", self.color_range == "limited", accent) {
                            self.color_range = "limited".to_string();
                        }
                    });
                });
            });

            ui.add_space(8.0);
            ui.horizontal(|ui| {
                let mut cur = self.show_cursor;
                if toggle_switch(ui, &mut cur, accent).changed() {
                    self.show_cursor = cur;
                    self.config.show_cursor = cur;
                    let _ = self.config.save();
                    ScytheConfig::notify_daemon_reload();
                    self.show_hud_notification("CURSOR", if cur { "Cursor will be recorded" } else { "Cursor hidden" }, crate::overlay::ToastIcon::Cursor);
                }
                ui.label(egui::RichText::new("Record cursor").size(11.5).color(Color32::WHITE));
            });
        });

        ui.add_space(10.0);

        render_section_card(ui, "File info", |ui| {
            ui.label(egui::RichText::new("Directory to save recordings:").size(11.5).color(Color32::from_rgb(180, 185, 190)));
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                let edit_w = (ui.available_width() - 80.0 - 60.0 - ui.spacing().item_spacing.x * 2.0).max(60.0);
                ui.add(egui::TextEdit::singleline(&mut self.output_dir).desired_width(edit_w));
                if squared_button_sized(ui, "Browse", false, accent, Some(egui::vec2(76.0, 26.0))) {
                    pick_folder(&self.output_dir, FolderTarget::Recording, self.folder_tx.clone(), self.folder_picking_active.clone());
                }
                if squared_button_sized(ui, "Open", false, accent, Some(egui::vec2(56.0, 26.0))) {
                    open_folder(&ScytheConfig::expand_tilde(&self.output_dir));
                }
            });
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("Output:").size(11.5).color(Color32::from_rgb(180, 185, 190)));
                ui.label(egui::RichText::new("MP4 / H.264 + OPUS").font(FontId::monospace(10.5)).color(Color32::from_rgb(140, 150, 165)));
            });
        });
    }
}
