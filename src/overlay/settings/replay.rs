//! Settings > Instant Replay.

use super::*;

impl ScytheOverlayApp {
    pub(crate) fn render_tab_replay(&mut self, ui: &mut egui::Ui, accent: Color32) {
        render_section_card(ui, "File info", |ui| {
            self.folder_setting(ui, "Directory to save replays:", FolderTarget::Recording, accent);

            ui.add_space(8.0);
            ui.horizontal(|ui| {
                labelled(ui, "Replay length:", |ui| REPLAY_LENGTH.show(ui, &mut self.draft.replay_duration_sec, accent));
                ui.add_space(16.0);
                labelled(ui, "Output:", |ui| {
                    ui.label(egui::RichText::new(self.output_label()).size(11.5).color(theme::TEXT_FAINT));
                });
            });

            let seconds = self.draft.replay_duration_sec;
            ui.add_space(8.0);
            ui.label(
                egui::RichText::new(format!(
                    "Holds the last {} in about {:.0} MB of RAM.",
                    duration_label(seconds),
                    replay_size_mb(seconds, bitrate_mbps(&self.draft))
                ))
                .size(11.0)
                .color(Color32::from_rgb(150, 155, 165)),
            );
            ui.label(egui::RichText::new("Set by the replay length and the video bitrate.").size(10.0).color(theme::TEXT_FAINT));
        });

        ui.add_space(10.0);

        render_section_card(ui, "General", |ui| {
            toggle_row(ui, &mut self.draft.record_low_power, "Record in low-power mode", accent);
        });

        ui.add_space(10.0);

        self.render_audio_controls(ui, accent);

        ui.add_space(10.0);

        render_section_card(ui, "Video parameters", |ui| {
            ui.horizontal(|ui| {
                self.frame_rate_setting(ui, accent);
                ui.add_space(20.0);
                self.bitrate_setting(ui, 5, accent);
            });

            ui.add_space(8.0);
            field_label(ui, "Video codec:");
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                let codecs = [("h264", "H.264"), ("hevc", "HEVC (H.265)"), ("av1", "AV1")];
                choice(ui, &mut self.draft.video_codec, &codecs, accent);
            });

            ui.add_space(8.0);
            toggle_row(ui, &mut self.draft.show_cursor, "Record cursor", accent);
        });

        ui.add_space(10.0);

        render_section_card(ui, "Replay indicator", |ui| {
            toggle_row(ui, &mut self.draft.show_replay_notifications, "Show replay notifications", accent);
        });

        ui.add_space(10.0);

        render_section_card(ui, "Autostart", |ui| {
            toggle_row(ui, &mut self.draft.autostart_replay, "Start replay buffer on login", accent);
            ui.add_space(4.0);
            toggle_row(ui, &mut self.draft.autostart_power_only, "Only buffer replay when AC power is connected", accent);
            ui.add_space(2.0);
            let power = if self.on_ac_power { "status: ac connected" } else { "status: on battery" };
            ui.label(egui::RichText::new(power).font(FontId::monospace(10.0)).color(Color32::from_rgb(140, 150, 165)));
        });
    }
}

/// Memory a replay of this length and bitrate takes.
pub(crate) fn replay_size_mb(seconds: u32, mbps: u32) -> f64 {
    seconds as f64 * mbps as f64 * 1000.0 / 8192.0
}
