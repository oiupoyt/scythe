//! The audio card shown on the Replay and Record tabs.

use super::*;

impl ScytheOverlayApp {
    pub(crate) fn render_audio_controls(&mut self, ui: &mut egui::Ui, accent: Color32) {
        render_section_card(ui, "Audio", |ui| {
            field_label(ui, "Audio capture source mode:");
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                let modes = [("system", "System Audio"), ("mic", "Microphone"), ("both", "Both"), ("muted", "Muted")];
                choice(ui, &mut self.draft.audio_mode, &modes, accent);
            });

            ui.add_space(8.0);
            ui.horizontal(|ui| {
                field_label(ui, "Audio codec:");
                choice(ui, &mut self.draft.audio_codec, &[("opus", "Opus (Recommended)"), ("aac", "AAC")], accent);
            });

            ui.add_space(8.0);
            ui.horizontal(|ui| {
                volume_slider(ui, "System", &mut self.draft.system_volume);
                ui.add_space(10.0);
                volume_slider(ui, "Microphone", &mut self.draft.mic_volume);
            });

            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("SYS").font(FontId::monospace(10.0)).color(Color32::from_rgb(160, 170, 185)));
                render_vu_meter(ui, self.sys_vu, (ui.available_width() - 8.0) * 0.45, 10.0);
                ui.add_space(6.0);
                ui.label(egui::RichText::new("MIC").font(FontId::monospace(10.0)).color(Color32::from_rgb(160, 170, 185)));
                render_vu_meter(ui, self.mic_vu, ui.available_width() - 8.0, 10.0);
            });

            ui.add_space(8.0);
            ui.separator();
            ui.add_space(6.0);

            ui.label(egui::RichText::new("Check that sound is being picked up").size(11.5).color(theme::TEXT_DIM));
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                if squared_button_sized(ui, if self.mic_test_active { "Stop microphone test" } else { "Test microphone" }, self.mic_test_active, accent, Some(Vec2::new(160.0, 24.0))) {
                    self.mic_test_active = !self.mic_test_active;
                }
                ui.add_space(8.0);
                if squared_button_sized(ui, if self.sys_test_active { "Stop system audio test" } else { "Test system audio" }, self.sys_test_active, accent, Some(Vec2::new(170.0, 24.0))) {
                    self.sys_test_active = !self.sys_test_active;
                }
                if self.sys_test_active {
                    ui.add_space(8.0);
                    if squared_button_sized(ui, "Play a chime", false, accent, Some(Vec2::new(100.0, 24.0))) {
                        self.effects.run(Effect::PlayChime);
                    }
                }
            });

            if self.mic_test_active {
                level_test(ui, "mic", self.mic_vu, "silence: speak to verify");
            }
            if self.sys_test_active {
                level_test(ui, "sys", self.sys_vu, "silence: play audio or chime");
            }
        });
    }
}

/// A volume from 0 to 150 %, stored as a factor.
fn volume_slider(ui: &mut egui::Ui, name: &str, volume: &mut f32) {
    ui.label(egui::RichText::new(name).size(11.5).color(Color32::WHITE));
    let mut percent = (*volume * 100.0).round().clamp(0.0, 200.0) as u32;
    if ui.add(egui::Slider::new(&mut percent, 0..=150).suffix("%")).changed() {
        *volume = percent as f32 / 100.0;
    }
}

/// The live level of one source, large, with a note while it is silent.
fn level_test(ui: &mut egui::Ui, source: &str, level: f32, when_silent: &str) {
    ui.add_space(6.0);
    egui::Frame::NONE
        .fill(Color32::from_rgb(14, 14, 14))
        .stroke(Stroke::new(1.0_f32, Color32::from_rgb(34, 34, 34)))
        .corner_radius(CornerRadius::ZERO)
        .inner_margin(Margin::same(8_i8))
        .show(ui, |ui| {
            let db = if level > 0.001 { (20.0 * level.log10()).max(-60.0) } else { -60.0 };
            let live = level > 0.02;
            let dot = if live { Color32::from_rgb(74, 222, 128) } else { Color32::from_rgb(68, 68, 68) };
            ui.horizontal(|ui| {
                let (dot_rect, _) = ui.allocate_exact_size(Vec2::new(6.0, 6.0), egui::Sense::hover());
                ui.painter().rect_filled(dot_rect, CornerRadius::ZERO, dot);
                let reading = format!("{} {:3.0}% / {:5.1} dB", source, level * 100.0, db);
                ui.label(egui::RichText::new(reading).font(FontId::monospace(11.0)).color(Color32::WHITE));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let state = if live { "live" } else { when_silent };
                    ui.label(egui::RichText::new(state).font(FontId::monospace(10.0)).color(Color32::from_rgb(136, 136, 136)));
                });
            });
            ui.add_space(3.0);
            render_vu_meter(ui, level, ui.available_width() - 4.0, 12.0);
        });
}
