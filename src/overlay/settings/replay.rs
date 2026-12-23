//! Settings > Instant Replay.

use super::video::{bitrate_mbps, video_size_mb};
use super::*;

const LENGTH: NumberField = NumberField { name: "replay length", unit: "sec", min: 5, max: 1800, step: 10 };

impl ScytheOverlayApp {
    pub(super) fn replay_page(&mut self, ui: &mut egui::Ui) {
        let seconds = self.draft.replay_duration_sec;
        let size = video_size_mb(seconds, bitrate_mbps(&self.draft));
        let note = format!("{} in about {:.0} MB of memory", duration_label(seconds), size);
        setting_row(ui, "Replay length", Some(&note), |ui| LENGTH.show(ui, &mut self.draft.replay_duration_sec));

        switch_row(ui, "Start on login", None, &mut self.draft.autostart_replay);
        let power = if self.on_ac_power { "Plugged in now" } else { "On battery now" };
        switch_row(ui, "Only when plugged in", Some(power), &mut self.draft.autostart_power_only);
        let note = Some("When replay pauses or resumes");
        switch_row(ui, "Notify on power changes", note, &mut self.draft.show_replay_notifications);
    }
}
