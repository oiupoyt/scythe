//! Settings > Livestream.

use super::*;

/// The streaming services: config value, label, and the server each one
/// uses. A custom service keeps the address typed in.
pub(crate) const STREAM_SERVICES: [(&str, &str, Option<&str>); 4] = [
    ("twitch", "Twitch", Some("rtmp://live.twitch.tv/app/")),
    ("youtube", "YouTube", Some("rtmp://a.rtmp.youtube.com/live2/")),
    ("kick", "Kick", Some("rtmp://fa723fc1b171.global-contribute.live-video.net/app/")),
    ("custom", "Custom RTMP", None),
];

impl ScytheOverlayApp {
    pub(crate) fn render_tab_livestream(&mut self, ui: &mut egui::Ui, accent: Color32) {
        render_section_card(ui, "Streaming info", |ui| {
            ui.horizontal(|ui| {
                for (service, label, server) in STREAM_SERVICES {
                    if squared_button(ui, label, self.draft.stream_service == service, accent) {
                        self.draft.stream_service = service.to_string();
                        if let Some(server) = server {
                            self.draft.stream_url = server.to_string();
                        }
                    }
                }
            });

            ui.add_space(8.0);
            ui.label(egui::RichText::new("Server URL:").size(11.5).color(Color32::WHITE));
            ui.add_space(2.0);
            ui.add(egui::TextEdit::singleline(&mut self.draft.stream_url).desired_width(ui.available_width() - 8.0));

            ui.add_space(8.0);
            ui.label(egui::RichText::new("Stream Key:").size(11.5).color(Color32::WHITE));
            ui.add_space(2.0);
            ui.add(egui::TextEdit::singleline(&mut self.draft.stream_key).password(true).desired_width(ui.available_width() - 8.0));
        });

        ui.add_space(10.0);

        render_section_card(ui, "Video", |ui| {
            ui.horizontal(|ui| {
                self.bitrate_setting(ui, 1, accent);
                ui.add_space(16.0);
                self.frame_rate_setting(ui, accent);
            });
        });
    }
}
