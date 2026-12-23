//! Settings > Instant Replay.

use super::*;

impl ScytheOverlayApp {
    pub(crate) fn render_tab_replay(&mut self, ui: &mut egui::Ui, accent: Color32) {
        render_section_card(ui, "File info", |ui| {
            ui.label(egui::RichText::new("Directory to save replays:").size(11.5).color(Color32::from_rgb(180, 185, 190)));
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
                ui.vertical(|ui| {
                    ui.label(egui::RichText::new("Replay length:").size(11.5).color(Color32::from_rgb(180, 185, 190)));
                    ui.add_space(2.0);
                    numeric_input_box(ui, &mut self.replay_sec_input_str, &mut self.replay_sec, 5, 1800, 10, "sec", accent);
                });
                ui.add_space(16.0);
                ui.vertical(|ui| {
                    ui.label(egui::RichText::new("Output:").size(11.5).color(Color32::from_rgb(180, 185, 190)));
                    ui.add_space(2.0);
                    ui.label(
                        egui::RichText::new(format!(
                            "MP4, {} video, {} audio",
                            video_codec_label(&self.video_codec),
                            if self.config.audio_codec == "aac" { "AAC" } else { "Opus" }
                        ))
                        .size(11.5)
                        .color(theme::TEXT_FAINT),
                    );
                });
            });

            let est_mb = ((self.replay_sec as f64) * (self.bitrate_mbps as f64 * 1000.0)) / 8192.0;
            ui.add_space(8.0);
            ui.label(
                egui::RichText::new(format!("Holds the last {} in about {:.0} MB of RAM.", duration_label(self.replay_sec), est_mb))
                    .size(11.0)
                    .color(Color32::from_rgb(150, 155, 165)),
            );
            ui.label(
                egui::RichText::new("Set by the replay length and the video bitrate.")
                    .size(10.0)
                    .color(theme::TEXT_FAINT),
            );
        });

        ui.add_space(10.0);

        render_section_card(ui, "General", |ui| {
            ui.horizontal(|ui| {
                let mut lp = self.record_low_power;
                if toggle_switch(ui, &mut lp, accent).changed() {
                    self.record_low_power = lp;
                }
                ui.label(egui::RichText::new("Record in low-power mode").size(11.5).color(Color32::WHITE));
            });
        });

        ui.add_space(10.0);

        self.render_audio_controls(ui, accent);

        ui.add_space(10.0);

        render_section_card(ui, "Video parameters", |ui| {
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(egui::RichText::new("Frame rate:").size(11.5).color(Color32::from_rgb(180, 185, 190)));
                    ui.add_space(2.0);
                    numeric_input_box(ui, &mut self.fps_input_str, &mut self.target_fps, crate::config::MIN_FPS, crate::config::MAX_FPS, 5, "FPS", accent);
                });
                ui.add_space(20.0);
                ui.vertical(|ui| {
                    ui.label(egui::RichText::new("Video bitrate:").size(11.5).color(Color32::from_rgb(180, 185, 190)));
                    ui.add_space(2.0);
                    numeric_input_box(ui, &mut self.bitrate_input_str, &mut self.bitrate_mbps, 5, 150, 5, "Mbps", accent);
                });
            });

            ui.add_space(8.0);
            ui.label(egui::RichText::new("Video codec:").size(11.5).color(Color32::from_rgb(180, 185, 190)));
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                for (k, label) in [("h264", "H.264"), ("hevc", "HEVC (H.265)"), ("av1", "AV1")] {
                    if squared_button(ui, label, self.video_codec == k, accent) {
                        self.video_codec = k.to_string();
                    }
                }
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

        render_section_card(ui, "Replay indicator", |ui| {
            ui.horizontal(|ui| {
                let mut notif_on = self.show_replay_notifications;
                if toggle_switch(ui, &mut notif_on, accent).changed() {
                    self.show_replay_notifications = notif_on;
                }
                ui.label(egui::RichText::new("Show replay notifications").size(11.5).color(Color32::WHITE));
            });
        });

        ui.add_space(10.0);

        render_section_card(ui, "Autostart", |ui| {
            ui.horizontal(|ui| {
                let mut ar = self.autostart_replay;
                if toggle_switch(ui, &mut ar, accent).changed() {
                    self.autostart_replay = ar;
                    self.config.autostart_replay = ar;
                    self.config.autostart = ar;
                    let _ = self.config.save();
                    ScytheConfig::apply_autostart_system(ar, self.autostart_overlay);
                    self.show_hud_notification("AUTOSTART", if ar { "Replay starts on login" } else { "Replay autostart off" }, crate::overlay::ToastIcon::Info);
                }
                ui.label(egui::RichText::new("Start replay buffer on login").size(11.5).color(Color32::WHITE));
            });
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                let mut pwr_only = self.autostart_power_only;
                if toggle_switch(ui, &mut pwr_only, accent).changed() {
                    self.autostart_power_only = pwr_only;
                    self.config.autostart_power_only = pwr_only;
                    let _ = self.config.save();
                    ScytheConfig::notify_daemon_reload();
                    let on_ac = ScytheConfig::is_ac_power_connected();
                    self.show_hud_notification("POWER", if on_ac { "AC supply detected" } else { "On battery: replay paused" }, crate::overlay::ToastIcon::Info);
                }
                ui.label(egui::RichText::new("Only buffer replay when AC power is connected").size(11.5).color(Color32::WHITE));
            });
            ui.add_space(2.0);
            ui.label(egui::RichText::new(if ScytheConfig::is_ac_power_connected() { "status: ac connected" } else { "status: on battery" }).font(FontId::monospace(10.0)).color(Color32::from_rgb(140, 150, 165)));
        });
    }
}
