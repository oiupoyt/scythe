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
                        let is_sel = self.draft.accent_color.eq_ignore_ascii_case(id);
                        let (rect, resp) = ui.allocate_exact_size(egui::vec2(btn_w, btn_h), egui::Sense::click());
                        resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::RadioButton, true, is_sel, name));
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
                            self.draft.accent_color = id.to_string();
                        }
                    }
                });
            }
        });

        ui.add_space(10.0);

        render_section_card(ui, "Global Keyboard Shortcuts", |ui| {
            for action in KeybindAction::ALL {
                let is_listening = self.listening_keybind == Some(action);
                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new(action.label())
                            .size(12.0)
                            .color(if is_listening { accent } else { Color32::from_rgb(220, 225, 230) }),
                    );

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if render_keycap_button(ui, action.hotkey(&mut self.draft), is_listening, accent) {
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
                    reset_hotkeys(&mut self.draft);
                }
            });
        });

        ui.add_space(10.0);

        render_section_card(ui, "Interface Typography", |ui| {
            let label = "Use monospace font across interface (Adwaita Mono)";
            toggle_row(ui, &mut self.draft.use_monospace_font, label, accent);
        });

        ui.add_space(10.0);

        render_section_card(ui, "Startup Integration", |ui| {
            toggle_at_right(ui, &mut self.draft.autostart_replay, "Start replay engine on login", accent);
            ui.add_space(6.0);
            toggle_at_right(ui, &mut self.draft.autostart_overlay, "Open overlay on login", accent);
        });

        ui.add_space(10.0);

        render_section_card(ui, "Software Updates", |ui| {
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("Scythe Version:").size(12.0).color(Color32::WHITE));
                ui.label(
                    egui::RichText::new(format!("v{}", self.app_version))
                        .size(12.0)
                        .color(readable_accent(accent))
                        .strong(),
                );

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if squared_button_sized(ui, "Check for Updates", false, accent, Some(egui::vec2(130.0, 26.0))) {
                        self.effects.run(Effect::CheckForUpdate);
                        self.show_hud_notification("UPDATER", "Checking GitHub Releases...", ToastIcon::Info);
                    }
                });
            });
        });
    }
}

/// A setting with its switch at the right edge.
fn toggle_at_right(ui: &mut egui::Ui, on: &mut bool, label: &str, accent: Color32) {
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(label).size(12.0).color(Color32::WHITE));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            toggle_switch(ui, on, label, accent);
        });
    });
}
