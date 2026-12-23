//! The settings window: sidebar, header and the tab in view.

use super::*;

mod audio;
mod general;
mod livestream;
mod record;
mod replay;
mod screenshot;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SettingsTab {
    #[default]
    Replay,
    Record,
    Livestream,
    Screenshot,
    General,
}

impl ScytheOverlayApp {
    pub(crate) fn render_settings_view(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        let screen_w = ui.available_width();
        let screen_h = ui.available_height();

        let is_compact_w = screen_w < 1400.0;

        let modal_rect = modal_rect_for(Vec2::new(screen_w, screen_h));
        let (modal_w, modal_h) = (modal_rect.width(), modal_rect.height());
        self.panel_rect = modal_rect;
        let accent = self.accent_color();

        let painter = ui.painter();

        // 1. Sharp Window with Deep Realistic Drop Shadow (Zero sloppy roundness, NO top accent embed bar)
        draw_window_shadow(painter, modal_rect, 1.0);

        painter.rect_filled(modal_rect, CornerRadius::ZERO, theme::WINDOW);
        painter.rect_stroke(modal_rect, CornerRadius::ZERO, Stroke::new(1.0_f32, theme::WINDOW_STROKE), egui::StrokeKind::Inside);

        let sidebar_w = if is_compact_w { 180.0_f32 } else { 200.0_f32 };
        let sidebar_rect = egui::Rect::from_min_size(
            modal_rect.min,
            egui::vec2(sidebar_w, modal_h),
        );

        // Sidebar background
        painter.rect_filled(
            sidebar_rect,
            CornerRadius::ZERO,
            Color32::from_rgb(17, 20, 24),
        );
        // Vertical divider
        painter.line_segment(
            [egui::pos2(sidebar_rect.right(), sidebar_rect.top()), egui::pos2(sidebar_rect.right(), sidebar_rect.bottom())],
            Stroke::new(1.0_f32, Color32::from_rgb(34, 40, 50)),
        );

        // 2. Left Sidebar: 5 Category Tabs + Pinned Bottom End
        let sidebar_inner = sidebar_rect.shrink2(egui::vec2(8.0, 12.0));
        ui.allocate_new_ui(egui::UiBuilder::new().max_rect(sidebar_inner), |ui| {
            ui.set_width(sidebar_inner.width());

            // Pinned at the very bottom end
            ui.with_layout(egui::Layout::bottom_up(egui::Align::Center), |ui| {
                ui.add_space(4.0);
                ui.label(
                    egui::RichText::new(format!("Scythe v{}", self.app_version))
                        .size(10.0)
                        .color(theme::TEXT_FAINT),
                );
                ui.add_space(6.0);
                let reset_resp = ui.add(
                    egui::Button::new(
                        egui::RichText::new("Reset to defaults")
                            .size(11.5)
                            .color(Color32::from_rgb(180, 185, 190)),
                    )
                    .fill(Color32::from_rgb(24, 28, 35))
                    .stroke(Stroke::new(1.0_f32, Color32::from_rgb(42, 50, 62)))
                    .corner_radius(CornerRadius::ZERO)
                    .min_size(egui::vec2(sidebar_inner.width() - 4.0, 28.0)),
                );
                if reset_resp.clicked() {
                    self.reset_settings_to_defaults();
                }
                ui.add_space(8.0);
                ui.separator();
                ui.add_space(8.0);

                // Top tabs: The 5 distinct menus
                ui.with_layout(egui::Layout::top_down(egui::Align::LEFT), |ui| {
                    let tabs = [
                        (SettingsTab::Replay, "Instant Replay"),
                        (SettingsTab::Record, "Record"),
                        (SettingsTab::Livestream, "Livestream"),
                        (SettingsTab::Screenshot, "Screenshot"),
                        (SettingsTab::General, "General"),
                    ];

                    let tab_btn_w = sidebar_inner.width();
                    let tab_btn_h = 36.0_f32;

                    for (tab, label) in tabs {
                        let is_active = self.active_settings_tab == tab;
                        let (btn_rect, btn_resp) = ui.allocate_exact_size(egui::vec2(tab_btn_w, tab_btn_h), egui::Sense::click());
                        let is_hovered = is_highlighted(&btn_resp);

                        let bg = if is_active {
                            Color32::from_rgb(28, 34, 42)
                        } else if is_hovered {
                            Color32::from_rgb(22, 26, 32)
                        } else {
                            Color32::TRANSPARENT
                        };

                        let text_col = if is_active {
                            Color32::WHITE
                        } else if is_hovered {
                            Color32::from_rgb(220, 225, 230)
                        } else {
                            Color32::from_rgb(150, 158, 170)
                        };

                        ui.painter().rect_filled(btn_rect, CornerRadius::ZERO, bg);

                        if is_active {
                            let pill_rect = egui::Rect::from_min_size(
                                egui::pos2(btn_rect.left(), btn_rect.top() + 4.0),
                                egui::vec2(3.0, tab_btn_h - 8.0),
                            );
                            ui.painter().rect_filled(pill_rect, CornerRadius::ZERO, accent);
                        }

                        ui.painter().text(
                            egui::pos2(btn_rect.left() + 14.0, btn_rect.center().y),
                            egui::Align2::LEFT_CENTER,
                            label,
                            FontId::proportional(if is_active { 12.5 } else { 12.0 }),
                            text_col,
                        );

                        if btn_resp.clicked() {
                            self.switch_view(ShadowPlayView::Settings(tab), ctx);
                        }

                        ui.add_space(3.0);
                    }
                });
            });
        });

        // 3. Right Content Area
        let content_x = modal_rect.left() + sidebar_w;
        let content_w = modal_w - sidebar_w;
        let content_rect = egui::Rect::from_min_size(
            egui::pos2(content_x, modal_rect.top()),
            egui::vec2(content_w, modal_h),
        );

        let content_inner = content_rect.shrink2(egui::vec2(16.0, 12.0));
        ui.allocate_new_ui(egui::UiBuilder::new().max_rect(content_inner), |ui| {
            ui.set_width(content_inner.width());

            // Header: Category Title + Close Button
            let header_h = 32.0_f32;
            let title = match self.active_settings_tab {
                SettingsTab::Replay => "Instant Replay",
                SettingsTab::Record => "Record",
                SettingsTab::Livestream => "Livestream",
                SettingsTab::Screenshot => "Screenshot",
                SettingsTab::General => "General",
            };

            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new(title)
                        .size(13.5)
                        .strong()
                        .color(Color32::WHITE),
                );

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let done_clicked = squared_button_sized(ui, "Save and close", true, accent, Some(egui::vec2(116.0, 26.0)));
                    if done_clicked {
                        // switch_view applies the edits on the way out.
                        self.switch_view(ShadowPlayView::MainHud, ctx);
                        self.show_hud_notification("SETTINGS", "Settings saved", crate::overlay::ToastIcon::Info);
                    }
                });
            });

            ui.add_space(6.0);
            ui.separator();
            ui.add_space(8.0);

            // Body: scrollable panel for active tab
            let scroll_h = content_inner.height() - header_h - 20.0;
            egui::ScrollArea::vertical()
                .max_height(scroll_h)
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    match self.active_settings_tab {
                        SettingsTab::Replay => self.render_tab_replay(ui, accent),
                        SettingsTab::Record => self.render_tab_record(ui, accent),
                        SettingsTab::Livestream => self.render_tab_livestream(ui, accent),
                        SettingsTab::Screenshot => self.render_tab_screenshot(ui, accent),
                        SettingsTab::General => self.render_tab_general(ui, accent),
                    }
                });
        });
    }
}
