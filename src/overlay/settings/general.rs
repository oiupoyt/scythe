//! Settings > General.

use super::*;

impl ScytheOverlayApp {
    pub(crate) fn render_tab_general(&mut self, ui: &mut egui::Ui, accent: Color32) {
        render_section_card(ui, "Interface Accent Theme", |ui| {
            let palettes = ACCENT_PALETTE;

            let total_w = ui.available_width();
            let gap = 6.0_f32;
            let cols = 4;
            let btn_w = ((total_w - (cols - 1) as f32 * gap) / cols as f32).floor();
            let btn_h = 30.0_f32;

            for (chunk_idx, chunk) in palettes.chunks(cols).enumerate() {
                if chunk_idx > 0 {
                    ui.add_space(gap);
                }
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = gap;
                    ui.spacing_mut().item_spacing.y = 0.0;
                    for &(id, name, col) in chunk {
                        let is_sel = self.config.accent_color.to_lowercase() == id;
                        let (rect, resp) = ui.allocate_exact_size(egui::vec2(btn_w, btn_h), egui::Sense::click());
                        let is_hovered = is_highlighted(&resp);

                        let bg = if is_sel {
                            col
                        } else if is_hovered {
                            Color32::from_rgba_unmultiplied(255, 255, 255, 18)
                        } else {
                            Color32::from_rgba_unmultiplied(0, 0, 0, 140)
                        };

                        let stroke = if is_sel {
                            Stroke::new(1.5_f32, Color32::WHITE)
                        } else if is_hovered {
                            Stroke::new(1.5_f32, col)
                        } else {
                            Stroke::new(1.0_f32, col)
                        };

                        let text_col = if is_sel {
                            if col.r() as u16 + col.g() as u16 + col.b() as u16 > 400 {
                                Color32::BLACK
                            } else {
                                Color32::WHITE
                            }
                        } else {
                            Color32::from_rgb(225, 225, 230)
                        };

                        ui.painter().rect_filled(rect, CornerRadius::ZERO, bg);
                        ui.painter().rect_stroke(rect, CornerRadius::ZERO, stroke, egui::StrokeKind::Inside);
                        ui.painter().text(
                            rect.center(),
                            egui::Align2::CENTER_CENTER,
                            name,
                            FontId::proportional(11.0),
                            text_col,
                        );

                        if resp.clicked() {
                            self.config.accent_color = id.to_string();
                            let _ = self.config.save();
                            self.show_hud_notification("THEME ACCENT", &format!("Selected: {}", name), crate::overlay::ToastIcon::Info);
                        }
                    }
                });
            }
        });

        ui.add_space(10.0);

        render_section_card(ui, "Global Keyboard Shortcuts", |ui| {
            let binds = [
                (KeybindAction::Menu, "Menu Overlay", &self.config.menu_hotkey),
                (KeybindAction::SaveReplay, "Save Instant Replay", &self.config.save_hotkey),
                (KeybindAction::ToggleRecord, "Start / Stop Record", &self.config.record_hotkey),
                (KeybindAction::PauseRecord, "Start / Stop Record (second key)", &self.config.pause_hotkey),
                (KeybindAction::Screenshot, "Take Screenshot", &self.config.screenshot_hotkey),
                (KeybindAction::ToggleCursor, "Toggle Mouse Cursor", &self.config.cursor_hotkey),
                (KeybindAction::MuteMic, "Mute / Unmute Microphone", &self.config.mute_mic_hotkey),
                (KeybindAction::MuteSystem, "Mute / Unmute System Audio", &self.config.mute_sys_hotkey),
            ];

            for (action, label, current_hotkey) in binds {
                let is_listening = self.listening_keybind == Some(action);
                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new(label)
                            .size(12.0)
                            .color(if is_listening { accent } else { Color32::from_rgb(220, 225, 230) }),
                    );

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if render_keycap_button(ui, current_hotkey, is_listening, accent) {
                            if is_listening {
                                self.listening_keybind = None;
                            } else {
                                self.listening_keybind = Some(action);
                            }
                        }
                    });
                });
                ui.add_space(5.0);
            }

            if self.listening_keybind.is_some() {
                ui.add_space(4.0);
                ui.label(
                    egui::RichText::new("Listening... Press key combination or Esc to cancel.")
                        .size(11.0)
                        .strong()
                        .color(readable_accent(accent)),
                );
            }

            ui.add_space(6.0);
            // One row high. A bare with_layout here took all the height
            // left in the window and stretched the card to the bottom.
            let row = egui::vec2(ui.available_width(), 24.0);
            ui.allocate_ui_with_layout(row, egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if squared_button_sized(ui, "Reset hotkeys", false, accent, Some(Vec2::new(104.0, 24.0))) {
                    let old_menu = self.config.menu_hotkey.clone();
                    let old_save = self.config.save_hotkey.clone();
                    let old_rec = self.config.record_hotkey.clone();
                    let old_pause = self.config.pause_hotkey.clone();
                    let old_cur = self.config.cursor_hotkey.clone();
                    let old_shot = self.config.screenshot_hotkey.clone();
                    let old_mic = self.config.mute_mic_hotkey.clone();
                    let old_sys = self.config.mute_sys_hotkey.clone();
                    crate::hyprland_binds::unbind_hotkey_async(&old_menu);
                    crate::hyprland_binds::unbind_hotkey_async(&old_save);
                    crate::hyprland_binds::unbind_hotkey_async(&old_rec);
                    crate::hyprland_binds::unbind_hotkey_async(&old_pause);
                    crate::hyprland_binds::unbind_hotkey_async(&old_cur);
                    crate::hyprland_binds::unbind_hotkey_async(&old_shot);
                    crate::hyprland_binds::unbind_hotkey_async(&old_mic);
                    crate::hyprland_binds::unbind_hotkey_async(&old_sys);
                    self.config.menu_hotkey = "Alt+Z".to_string();
                    self.config.save_hotkey = "Ctrl+Shift+R".to_string();
                    self.config.record_hotkey = "Ctrl+Shift+F9".to_string();
                    self.config.pause_hotkey = "Ctrl+Shift+F8".to_string();
                    self.config.screenshot_hotkey = "Ctrl+Shift+S".to_string();
                    self.config.cursor_hotkey = "Ctrl+Shift+F10".to_string();
                    self.config.mute_mic_hotkey = "Ctrl+Shift+M".to_string();
                    self.config.mute_sys_hotkey = "Ctrl+Shift+N".to_string();
                    let _ = self.config.save();
                    crate::hyprland_binds::register_hyprland_binds_async(&self.config);
                    crate::config::ScytheConfig::notify_daemon_reload();
                    self.show_hud_notification("KEYBINDS", "Restored default hotkeys", crate::overlay::ToastIcon::Info);
                }
            });
        });

        ui.add_space(10.0);

        render_section_card(ui, "Interface Typography", |ui| {
            ui.horizontal(|ui| {
                let mut mono = self.use_monospace_font;
                if toggle_switch(ui, &mut mono, accent).changed() {
                    self.use_monospace_font = mono;
                    self.config.use_monospace_font = mono;
                    let _ = self.config.save();
                    setup_custom_fonts(ui.ctx(), mono);
                }
                ui.label(egui::RichText::new("Use monospace font across interface (Adwaita Mono)").size(11.5).color(Color32::WHITE));
            });
        });

        ui.add_space(10.0);

        render_section_card(ui, "Startup Integration", |ui| {
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("Start replay engine on login").size(12.0).color(Color32::WHITE));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let mut ar = self.autostart_replay;
                    if toggle_switch(ui, &mut ar, accent).changed() {
                        self.autostart_replay = ar;
                        self.config.autostart_replay = ar;
                        self.config.autostart = ar;
                        let _ = self.config.save();
                        ScytheConfig::apply_autostart_system(ar, self.autostart_overlay);
                        if ar {
                            spawn_daemon_process();
                        }
                    }
                });
            });

            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("Open overlay on login").size(12.0).color(Color32::WHITE));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let mut ao = self.autostart_overlay;
                    if toggle_switch(ui, &mut ao, accent).changed() {
                        self.autostart_overlay = ao;
                        self.config.autostart_overlay = ao;
                        let _ = self.config.save();
                        ScytheConfig::apply_autostart_system(self.autostart_replay, ao);
                    }
                });
            });
        });

        ui.add_space(10.0);

        render_section_card(ui, "Software Updates", |ui| {
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("Scythe Version:").size(12.0).color(Color32::WHITE));
                ui.label(egui::RichText::new(format!("v{} (Latest)", self.app_version)).size(12.0).color(readable_accent(accent)).strong());

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if squared_button_sized(ui, "Check for Updates", false, accent, Some(egui::vec2(130.0, 26.0))) {
                        crate::updater::spawn_update_check(self.update_status.clone());
                        self.show_hud_notification("UPDATER", "Checking GitHub Releases...", crate::overlay::ToastIcon::Info);
                    }
                });
            });
        });
    }
}
