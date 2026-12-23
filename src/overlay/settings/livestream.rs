//! Settings > Livestream.

use super::video::bitrate_mbps;
use super::*;

/// The servers of the streaming services. Any other service keeps the
/// address typed in.
const SERVERS: [(&str, &str); 3] = [
    ("twitch", "rtmp://live.twitch.tv/app/"),
    ("youtube", "rtmp://a.rtmp.youtube.com/live2/"),
    ("kick", "rtmp://fa723fc1b171.global-contribute.live-video.net/app/"),
];

impl ScytheOverlayApp {
    pub(super) fn livestream_page(&mut self, ui: &mut egui::Ui) {
        let draft = &mut self.draft;
        let before = draft.stream_service.clone();
        let services = [("twitch", "Twitch"), ("youtube", "YouTube"), ("kick", "Kick"), ("custom", "Custom RTMP")];
        choice_row(ui, "Service", None, &mut draft.stream_service, &services);
        if draft.stream_service != before
            && let Some((_, server)) = SERVERS.iter().find(|(service, _)| *service == draft.stream_service)
        {
            draft.stream_url = server.to_string();
        }

        setting_row(ui, "Server", None, |ui| text_field(ui, &mut draft.stream_url, ui.available_width(), false));
        let note = Some("Do not share it: anyone with it can stream as you");
        setting_row(ui, "Stream key", note, |ui| text_field(ui, &mut draft.stream_key, ui.available_width(), true));

        let video = format!("{} FPS, {} Mbps", draft.fps, bitrate_mbps(draft));
        setting_row(ui, "Picture", Some("The same as for recordings"), |ui| {
            if squared_button(ui, "Change", false, self.accent_color()) {
                self.switch_view(ShadowPlayView::Settings(SettingsTab::Video));
            }
            row_value(ui, &video);
        });
    }
}
