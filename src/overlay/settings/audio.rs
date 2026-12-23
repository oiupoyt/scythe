//! The audio card shown on the Replay and Record tabs.

use super::*;

impl ScytheOverlayApp {
    pub(crate) fn render_audio_controls(&mut self, ui: &mut egui::Ui, accent: Color32) {
        render_section_card(ui, "Audio", |ui| {
            ui.label(egui::RichText::new("Audio capture source mode:").size(11.5).color(Color32::from_rgb(180, 185, 190)));
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                let modes = [("system", "System Audio"), ("mic", "Microphone"), ("both", "Both"), ("muted", "Muted")];
                for (idx, (_, m_label)) in modes.iter().enumerate() {
                    if squared_button(ui, m_label, self.audio_mode_idx == idx, accent) {
                        self.audio_mode_idx = idx;
                        self.config.audio_mode = match idx {
                            1 => "mic".to_string(),
                            2 => "both".to_string(),
                            3 => "muted".to_string(),
                            _ => "system".to_string(),
                        };
                        let _ = self.config.save();
                        ScytheConfig::notify_daemon_reload();
                    }
                }
            });

            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("Audio codec:").size(11.5).color(Color32::from_rgb(180, 185, 190)));
                if squared_button(ui, "Opus (Recommended)", self.config.audio_codec == "opus", accent) {
                    self.config.audio_codec = "opus".to_string();
                    let _ = self.config.save();
                    ScytheConfig::notify_daemon_reload();
                }
                if squared_button(ui, "AAC", self.config.audio_codec == "aac", accent) {
                    self.config.audio_codec = "aac".to_string();
                    let _ = self.config.save();
                    ScytheConfig::notify_daemon_reload();
                }
            });

            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("System").size(11.5).color(Color32::WHITE));
                let mut sv = self.system_volume_pct;
                let resp = ui.add(egui::Slider::new(&mut sv, 0..=150).suffix("%"));
                if resp.changed() {
                    self.system_volume_pct = sv;
                    self.config.system_volume = sv as f32 / 100.0;
                }
                if slider_should_commit(resp.changed(), resp.dragged(), resp.drag_stopped()) {
                    let _ = self.config.save();
                    ScytheConfig::notify_daemon_reload();
                }
                ui.add_space(10.0);
                ui.label(egui::RichText::new("Microphone").size(11.5).color(Color32::WHITE));
                let mut mv = self.mic_volume_pct;
                let resp = ui.add(egui::Slider::new(&mut mv, 0..=150).suffix("%"));
                if resp.changed() {
                    self.mic_volume_pct = mv;
                    self.config.mic_volume = mv as f32 / 100.0;
                }
                if slider_should_commit(resp.changed(), resp.dragged(), resp.drag_stopped()) {
                    let _ = self.config.save();
                    ScytheConfig::notify_daemon_reload();
                }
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
                        std::thread::spawn(|| {
                            #[cfg(target_os = "linux")]
                            {
                                let candidates = [
                                    "/usr/share/sounds/freedesktop/stereo/audio-channel-front-center.oga",
                                    "/usr/share/sounds/freedesktop/stereo/complete.oga",
                                    "/usr/share/sounds/freedesktop/stereo/bell.oga",
                                ];
                                for p in candidates {
                                    if std::path::Path::new(p).exists() {
                                        let _ = std::process::Command::new("paplay").arg(p).status();
                                        break;
                                    }
                                }
                            }
                            #[cfg(target_os = "windows")]
                            {
                                let _ = std::process::Command::new("powershell")
                                    .args(["-NoProfile", "-Command", "[console]::beep(880, 250)"])
                                    .status();
                            }
                        });
                    }
                }
            });

            if self.mic_test_active {
                ui.add_space(6.0);
                egui::Frame::NONE
                    .fill(Color32::from_rgb(14, 14, 14))
                    .stroke(Stroke::new(1.0_f32, Color32::from_rgb(34, 34, 34)))
                    .corner_radius(CornerRadius::ZERO)
                    .inner_margin(Margin::same(8_i8))
                    .show(ui, |ui| {
                        let pct = (self.mic_vu * 100.0).round() as u32;
                        let db = if self.mic_vu > 0.001 {
                            (20.0 * self.mic_vu.log10()).max(-60.0)
                        } else {
                            -60.0
                        };
                        let live = self.mic_vu > 0.02;
                        let dot = if live { Color32::from_rgb(74, 222, 128) } else { Color32::from_rgb(68, 68, 68) };
                        let status_text = if live { "live" } else { "silence: speak to verify" };

                        ui.horizontal(|ui| {
                            let (dr, _) = ui.allocate_exact_size(Vec2::new(6.0, 6.0), egui::Sense::hover());
                            ui.painter().rect_filled(dr, CornerRadius::ZERO, dot);
                            ui.label(egui::RichText::new(format!("mic {:3}% / {:5.1}db", pct, db)).font(FontId::monospace(11.0)).color(Color32::WHITE));
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                ui.label(egui::RichText::new(status_text).font(FontId::monospace(10.0)).color(Color32::from_rgb(136, 136, 136)));
                            });
                        });
                        ui.add_space(3.0);
                        render_vu_meter(ui, self.mic_vu, ui.available_width() - 4.0, 12.0);
                    });
            }

            if self.sys_test_active {
                ui.add_space(6.0);
                egui::Frame::NONE
                    .fill(Color32::from_rgb(14, 14, 14))
                    .stroke(Stroke::new(1.0_f32, Color32::from_rgb(34, 34, 34)))
                    .corner_radius(CornerRadius::ZERO)
                    .inner_margin(Margin::same(8_i8))
                    .show(ui, |ui| {
                        let pct = (self.sys_vu * 100.0).round() as u32;
                        let db = if self.sys_vu > 0.001 {
                            (20.0 * self.sys_vu.log10()).max(-60.0)
                        } else {
                            -60.0
                        };
                        let live = self.sys_vu > 0.02;
                        let dot = if live { Color32::from_rgb(74, 222, 128) } else { Color32::from_rgb(68, 68, 68) };
                        let status_text = if live { "live" } else { "silence: play audio or chime" };

                        ui.horizontal(|ui| {
                            let (dr, _) = ui.allocate_exact_size(Vec2::new(6.0, 6.0), egui::Sense::hover());
                            ui.painter().rect_filled(dr, CornerRadius::ZERO, dot);
                            ui.label(egui::RichText::new(format!("sys {:3}% / {:5.1}db", pct, db)).font(FontId::monospace(11.0)).color(Color32::WHITE));
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                ui.label(egui::RichText::new(status_text).font(FontId::monospace(10.0)).color(Color32::from_rgb(136, 136, 136)));
                            });
                        });
                        ui.add_space(3.0);
                        render_vu_meter(ui, self.sys_vu, ui.available_width() - 4.0, 12.0);
                    });
            }
        });
    }
}
