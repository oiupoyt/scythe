//! Settings > Audio.

use super::*;

impl ScytheOverlayApp {
    pub(super) fn audio_page(&mut self, ui: &mut egui::Ui) {
        let sources = [("system", "System"), ("mic", "Microphone"), ("both", "Both"), ("muted", "None")];
        choice_row(ui, "Record sound from", None, &mut self.draft.audio_mode, &sources);
        setting_row(ui, "System volume", None, |ui| volume_slider(ui, "System volume", &mut self.draft.system_volume));
        setting_row(ui, "System level", None, |ui| level_meter(ui, "System level", self.sys_vu));
        setting_row(ui, "Microphone volume", None, |ui| volume_slider(ui, "Microphone volume", &mut self.draft.mic_volume));
        setting_row(ui, "Microphone level", None, |ui| level_meter(ui, "Microphone level", self.mic_vu));
        setting_row(ui, "Test system sound", Some("The system level should move"), |ui| {
            if squared_button(ui, "Play a chime", false, self.accent_color()) {
                self.effects.run(Effect::PlayChime);
            }
        });
        choice_row(ui, "Audio codec", None, &mut self.draft.audio_codec, &[("opus", "Opus"), ("aac", "AAC")]);
    }
}
