//! Settings > Livestream.

use super::*;

impl ScytheOverlayApp {
    pub(crate) fn render_tab_livestream(&mut self, ui: &mut egui::Ui, accent: Color32) {
        render_section_card(ui, "Streaming info", |ui| {
            let services = ["Twitch", "YouTube", "Kick", "Custom RTMP"];
            ui.horizontal(|ui| {
                for (idx, &srv) in services.iter().enumerate() {
                    if squared_button(ui, srv, self.stream_service_idx == idx, accent) {
                        self.stream_service_idx = idx;
                        match idx {
                            0 => self.stream_url = "rtmp://live.twitch.tv/app/".to_string(),
                            1 => self.stream_url = "rtmp://a.rtmp.youtube.com/live2/".to_string(),
                            2 => self.stream_url = "rtmp://fa723fc1b171.global-contribute.live-video.net/app/".to_string(),
                            _ => {}
                        }
                    }
                }
            });

            ui.add_space(8.0);
            ui.label(egui::RichText::new("Server URL:").size(11.5).color(Color32::WHITE));
            ui.add_space(2.0);
            ui.add(egui::TextEdit::singleline(&mut self.stream_url).desired_width(ui.available_width() - 8.0));

            ui.add_space(8.0);
            ui.label(egui::RichText::new("Stream Key:").size(11.5).color(Color32::WHITE));
            ui.add_space(2.0);
            ui.add(egui::TextEdit::singleline(&mut self.stream_key).password(true).desired_width(ui.available_width() - 8.0));
        });

        ui.add_space(10.0);

        render_section_card(ui, "Video", |ui| {
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("Video quality:").size(11.5).color(Color32::from_rgb(180, 185, 190)));
                let _ = squared_button(ui, "Constant bitrate (Recommended)", true, accent);
            });
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(egui::RichText::new("Video bitrate:").size(11.5).color(Color32::from_rgb(180, 185, 190)));
                    ui.add_space(2.0);
                    numeric_input_box(ui, &mut self.bitrate_input_str, &mut self.bitrate_mbps, 2, 25, 1, "Mbps", accent);
                });
                ui.add_space(16.0);
                ui.vertical(|ui| {
                    ui.label(egui::RichText::new("Frame rate:").size(11.5).color(Color32::from_rgb(180, 185, 190)));
                    ui.add_space(2.0);
                    numeric_input_box(ui, &mut self.fps_input_str, &mut self.target_fps, crate::config::MIN_FPS, crate::config::MAX_FPS, 5, "FPS", accent);
                });
            });
        });
    }
}
