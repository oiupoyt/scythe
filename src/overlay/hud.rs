//! The first screen: three cards, their menus, the side buttons and the top bar.

use super::*;

/// The three cards of the first screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HudCard {
    Replay,
    Record,
    Stream,
}

/// One row of a card's menu.
struct MenuItem<'a> {
    title: &'a str,
    hotkey: Option<&'a str>,
    icon: Option<&'a egui::TextureHandle>,
}

/// How long after opening the overlay waits for the recorder's first answer.
pub(crate) const RECORDER_STARTUP_GRACE_SECS: f64 = 1.5;
/// How long the recorder may stay silent once it has answered.
pub(crate) const RECORDER_SILENCE_LIMIT_SECS: f64 = 2.0;

/// Whether the overlay should say the recorder is not running. `last_status`
/// is when the recorder last answered and `now` the current time, both in
/// seconds since the overlay opened.
pub(crate) fn recorder_is_offline(last_status: Option<f64>, now: f64) -> bool {
    match last_status {
        None => now >= RECORDER_STARTUP_GRACE_SECS,
        Some(at) => now - at >= RECORDER_SILENCE_LIMIT_SECS,
    }
}

/// One of the square buttons beside the HUD cards. `icon` draws into the
/// button in the colour it is handed.
pub(crate) fn render_aux_button(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    accent: Color32,
    tooltip: &str,
    icon: impl FnOnce(&egui::Painter, egui::Pos2, Color32),
) -> bool {
    let resp = ui.allocate_rect(rect, egui::Sense::click()).on_hover_text(tooltip);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, tooltip));
    let hovered = is_highlighted(&resp);
    let painter = ui.painter();
    if hovered {
        painter.rect_filled(rect, CornerRadius::ZERO, Color32::BLACK);
        painter.rect_stroke(rect, CornerRadius::ZERO, Stroke::new(2.0_f32, accent), egui::StrokeKind::Inside);
    } else {
        painter.rect_filled(rect, CornerRadius::ZERO, theme::HUD_TILE);
    }
    icon(painter, rect.center(), if hovered { accent } else { Color32::WHITE });
    resp.clicked()
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn render_gsr_card(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    title: &str,
    icon_tex: Option<&egui::TextureHandle>,
    fallback_icon: impl FnOnce(&egui::Painter, egui::Pos2),
    status_text: &str,
    is_active: bool,
    dropdown_open: bool,
    accent: Color32,
    active_tint: Color32,
) -> bool {
    let resp = ui.allocate_rect(rect, egui::Sense::click());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, title));
    let hovered = is_highlighted(&resp);
    let painter = ui.painter();

    // 1. Background fill & outlines
    if dropdown_open {
        // Solid pitch black + vibrant top accent bar (3px)
        painter.rect_filled(rect, CornerRadius::ZERO, Color32::from_rgb(0, 0, 0));
        let top_bar = egui::Rect::from_min_size(rect.min, Vec2::new(rect.width(), 3.0));
        painter.rect_filled(top_bar, CornerRadius::ZERO, accent);
    } else if hovered {
        // Solid pitch black + full card rectangular accent outline (2px)
        painter.rect_filled(rect, CornerRadius::ZERO, Color32::from_rgb(0, 0, 0));
        painter.rect_stroke(rect, CornerRadius::ZERO, Stroke::new(2.0_f32, accent), egui::StrokeKind::Inside);
    } else {
        painter.rect_filled(rect, CornerRadius::ZERO, theme::HUD_TILE);
    }

    // 2. Title text (top margin ~18px, bold sans, white)
    let title_pos = egui::pos2(rect.center().x, rect.top() + rect.height() * 0.085 + 4.0);
    painter.text(
        title_pos,
        egui::Align2::CENTER_CENTER,
        title,
        FontId::proportional(14.5),
        Color32::WHITE,
    );

    // 3. Center Icon (height ~88px, tinted to accent if active, else white)
    let icon_tint = if is_active { active_tint } else { Color32::WHITE };
    if let Some(tex) = icon_tex {
        draw_texture_centered(painter, tex, rect.center(), rect.height() * 0.42, icon_tint);
    } else {
        fallback_icon(painter, rect.center());
    }

    // 4. Description/Status text (bottom margin ~18px, accent if active, else #969696)
    let status_pos = egui::pos2(rect.center().x, rect.bottom() - rect.height() * 0.085 - 4.0);
    let status_color = if is_active { readable_accent(active_tint) } else { theme::TEXT_FAINT };
    painter.text(
        status_pos,
        egui::Align2::CENTER_CENTER,
        status_text,
        FontId::proportional(12.5),
        status_color,
    );

    resp.clicked()
}

// Sharp Slate Dropdown Frame with Drop Shadow (NO accent embed bar, ZERO roundness)
pub(crate) fn draw_dropdown_frame(painter: &egui::Painter, frame_rect: egui::Rect) {
    draw_window_shadow(painter, frame_rect, 0.7);
    painter.rect_filled(
        frame_rect,
        CornerRadius::ZERO,
        Color32::from_rgb(20, 24, 30),
    );
    painter.rect_stroke(
        frame_rect,
        CornerRadius::ZERO,
        Stroke::new(1.0_f32, Color32::from_rgb(42, 50, 62)),
        egui::StrokeKind::Inside,
    );
}

// Sharp Dropdown Menu Item Renderer
pub(crate) fn render_dropdown_item(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    title: &str,
    hotkey: Option<&str>,
    icon_tex: Option<&egui::TextureHandle>,
    accent: Color32,
    is_last: bool,
) -> bool {
    let resp = ui.allocate_rect(rect, egui::Sense::click());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, title));
    let hovered = is_highlighted(&resp);
    let painter = ui.painter();

    let inner_rect = rect.shrink2(Vec2::new(2.0, 1.0));
    let bg = if hovered {
        Color32::from_rgb(32, 38, 48)
    } else {
        Color32::TRANSPARENT
    };
    painter.rect_filled(inner_rect, CornerRadius::ZERO, bg);
    if hovered {
        painter.rect_stroke(inner_rect, CornerRadius::ZERO, Stroke::new(1.0_f32, accent), egui::StrokeKind::Inside);
    }

    // Left Icon
    let mut text_x = rect.left() + 14.0;
    if let Some(tex) = icon_tex {
        let icon_center = egui::pos2(rect.left() + 22.0, rect.center().y);
        draw_texture_centered(painter, tex, icon_center, 18.0, if hovered { accent } else { Color32::WHITE });
        text_x = rect.left() + 40.0;
    }

    // Title
    painter.text(
        egui::pos2(text_x, rect.center().y),
        egui::Align2::LEFT_CENTER,
        title,
        FontId::proportional(12.5),
        if hovered { Color32::WHITE } else { Color32::from_rgb(220, 225, 230) },
    );

    // Right Hotkey badge
    if let Some(hk) = hotkey && !hk.trim().is_empty() {
        let text_w = painter.layout_no_wrap(hk.to_string(), FontId::proportional(10.5), Color32::WHITE).size().x;
        let badge_rect = egui::Rect::from_min_max(
            egui::pos2(rect.right() - 10.0 - text_w - 14.0, rect.center().y - 10.0),
            egui::pos2(rect.right() - 10.0, rect.center().y + 10.0),
        );
        painter.rect_filled(badge_rect, CornerRadius::ZERO, Color32::from_rgb(12, 14, 18));
        painter.rect_stroke(badge_rect, CornerRadius::ZERO, Stroke::new(1.0_f32, Color32::from_rgb(36, 42, 52)), egui::StrokeKind::Inside);
        painter.text(
            badge_rect.center(),
            egui::Align2::CENTER_CENTER,
            hk,
            FontId::proportional(10.5),
            if hovered { readable_accent(accent) } else { Color32::from_rgb(175, 180, 190) },
        );
    }

    // Divider line
    if !is_last && !hovered {
        painter.line_segment(
            [egui::pos2(rect.left() + 8.0, rect.bottom()), egui::pos2(rect.right() - 8.0, rect.bottom())],
            Stroke::new(1.0_f32, Color32::from_rgb(28, 34, 42)),
        );
    }

    resp.clicked()
}

/// The menu under a card, sliding out while `open`. Returns the row clicked.
/// It is wider than a card, so a hotkey fits beside its label.
fn render_card_menu(ui: &mut egui::Ui, id: &str, open: bool, card: egui::Rect, items: &[MenuItem], accent: Color32) -> Option<usize> {
    const ROW_H: f32 = 36.0;
    const MENU_W: f32 = 250.0;
    let shown = ui.ctx().animate_bool(ui.make_persistent_id(id), open);
    if shown <= 0.001 {
        return None;
    }
    let ease = 1.0 - (1.0 - shown).powi(3);
    let top = card.bottom() + 4.0;
    let frame = egui::Rect::from_min_size(egui::pos2(card.left(), top), Vec2::new(MENU_W, ROW_H * items.len() as f32 * ease));
    draw_dropdown_frame(ui.painter(), frame);

    let mut clicked = None;
    ui.allocate_new_ui(egui::UiBuilder::new().max_rect(frame), |ui| {
        ui.set_clip_rect(frame);
        let slide = (1.0 - ease) * -12.0;
        for (i, item) in items.iter().enumerate() {
            let row = egui::Rect::from_min_size(egui::pos2(frame.left(), top + ROW_H * i as f32 + slide), Vec2::new(MENU_W, ROW_H));
            let last = i + 1 == items.len();
            if render_dropdown_item(ui, row, item.title, item.hotkey, item.icon, accent, last) {
                clicked = Some(i);
            }
        }
    });
    clicked
}

impl ScytheOverlayApp {
    pub(crate) fn render_top_bar(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        let top_left = egui::pos2(0.0, 0.0);
        let screen_w = ctx.screen_rect().width().max(ui.available_width());
        let bar_h = 48.0_f32;
        let bar_rect = egui::Rect::from_min_size(top_left, Vec2::new(screen_w, bar_h));
        let accent = self.accent_color();

        // Top bar background: translucent dark (Color(0, 0, 0, 190))
        ui.painter().rect_filled(bar_rect, CornerRadius::ZERO, Color32::from_rgba_unmultiplied(0, 0, 0, 190));

        // Left side: Scythe Icon on MainHud, or Back button on Subpage
        match self.current_view {
            ShadowPlayView::MainHud => {
                let logo_center = egui::pos2(top_left.x + 28.0, top_left.y + 24.0);
                if let Some(tex) = &self.textures {
                    draw_texture_centered(ui.painter(), &tex.logo, logo_center, 30.0, Color32::WHITE);
                } else {
                    draw_scythe_icon(ui.painter(), logo_center, 26.0, accent);
                }
            }
            _ => {
                let back_rect = egui::Rect::from_min_size(egui::pos2(top_left.x + 12.0, top_left.y + 10.0), Vec2::new(88.0, 28.0));
                let back_resp = ui.allocate_rect(back_rect, egui::Sense::click());
                back_resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Back"));
                let back_hov = is_highlighted(&back_resp);

                let bg = if back_hov {
                    Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 32)
                } else {
                    Color32::from_rgba_unmultiplied(20, 20, 24, 200)
                };
                let stroke = if back_hov {
                    Stroke::new(1.5_f32, accent)
                } else {
                    Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(255, 255, 255, 30))
                };
                let painter = ui.painter();
                painter.rect(back_rect, CornerRadius::ZERO, bg, stroke, egui::StrokeKind::Inside);
                painter.text(
                    back_rect.center(),
                    egui::Align2::CENTER_CENTER,
                    "< BACK",
                    FontId::proportional(11.5),
                    if back_hov { readable_accent(accent) } else { Color32::WHITE },
                );

                if back_resp.clicked() {
                    self.switch_view(ShadowPlayView::MainHud);
                }
            }
        }

        // Center Title
        let title_text = match self.current_view {
            ShadowPlayView::MainHud => "Scythe",
            ShadowPlayView::Settings(_) => "Settings",
            ShadowPlayView::Gallery => "Clips",
        };
        ui.painter().text(
            egui::pos2(top_left.x + screen_w * 0.5, top_left.y + 24.0),
            egui::Align2::CENTER_CENTER,
            title_text,
            FontId::proportional(15.5),
            Color32::WHITE,
        );

        // Right side: Square close 'X' button
        let close_size = 32.0_f32;
        let close_rect = egui::Rect::from_min_size(
            egui::pos2(top_left.x + screen_w - close_size - 12.0, top_left.y + (bar_h - close_size) * 0.5),
            Vec2::new(close_size, close_size),
        );
        let close_resp = ui.allocate_rect(close_rect, egui::Sense::click());
        close_resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Close Scythe"));
        let close_hov = is_highlighted(&close_resp);

        let painter = ui.painter();
        if close_hov {
            painter.rect_filled(close_rect, CornerRadius::ZERO, Color32::from_rgb(0, 0, 0));
            painter.rect_stroke(close_rect, CornerRadius::ZERO, Stroke::new(1.5_f32, accent), egui::StrokeKind::Inside);
        }

        if let Some(tex) = &self.textures {
            draw_texture_centered(painter, &tex.cross, close_rect.center(), 14.0, if close_hov { accent } else { Color32::WHITE });
        } else {
            let half = 6.0;
            let c = close_rect.center();
            let stroke = Stroke::new(1.8_f32, if close_hov { accent } else { Color32::WHITE });
            painter.line_segment([c + Vec2::new(-half, -half), c + Vec2::new(half, half)], stroke);
            painter.line_segment([c + Vec2::new(half, -half), c + Vec2::new(-half, half)], stroke);
        }

        if close_resp.clicked() {
            self.close(ctx);
        }
    }

    pub(crate) fn render_main_hud(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        let is_recording = self.status.is_recording;
        let rec_dur = self.status.recording_duration_sec;
        let is_replay_active = self.status.is_replay_active;
        let accent = self.accent_color();

        let screen_w = ui.available_width();
        let screen_h = ui.available_height();
        let card_w = 210.0_f32;
        let card_h = 210.0_f32;
        let total_cards_w = 3.0 * card_w; // 630.0, spacing = 0.0!
        let left_pad = ((screen_w - total_cards_w) / 2.0).max(10.0);
        let top_pad = ((screen_h * 0.25) - card_h * 0.5).max(64.0);

        // Three square buttons that together are as tall as a card.
        let aux_size = 64.0_f32;
        let aux_gap_y = 9.0_f32;
        let aux_gap = 23.0_f32;
        let aux_x = left_pad + total_cards_w + aux_gap;

        let offline = recorder_is_offline(self.last_status_time, ctx.input(|i| i.time));
        let below_cards = if self.open_menu.is_some() { 130.0 } else if offline { 56.0 } else { 0.0 };
        let hud_rect = egui::Rect::from_min_max(
            egui::pos2(left_pad, top_pad),
            egui::pos2(aux_x + aux_size, top_pad + card_h + below_cards),
        );
        self.panel_rect = hud_rect;

        // The 3 seamlessly touching square cards
        let card0_rect = egui::Rect::from_min_size(egui::pos2(left_pad, top_pad), Vec2::new(card_w, card_h));
        let card1_rect = egui::Rect::from_min_size(egui::pos2(left_pad + card_w, top_pad), Vec2::new(card_w, card_h));
        let card2_rect = egui::Rect::from_min_size(egui::pos2(left_pad + card_w * 2.0, top_pad), Vec2::new(card_w, card_h));

        let textures = self.textures.clone();
        let tex_replay = textures.as_ref().map(|t| &t.replay);
        let tex_record = textures.as_ref().map(|t| &t.record);
        let tex_stream = textures.as_ref().map(|t| &t.stream);
        let tex_screenshot = textures.as_ref().map(|t| &t.screenshot);
        let tex_settings_small = textures.as_ref().map(|t| &t.settings_small);
        let tex_settings_xs = textures.as_ref().map(|t| &t.settings_extra_small);
        let tex_play = textures.as_ref().map(|t| &t.play);
        let tex_stop = textures.as_ref().map(|t| &t.stop);
        let tex_save = textures.as_ref().map(|t| &t.save);

        // Card 0: Instant Replay
        let replay_status_str = if is_replay_active {
            format!("On, last {}", duration_label(self.config.replay_duration_sec))
        } else {
            "Off".to_string()
        };
        let c0_clicked = render_gsr_card(
            ui,
            card0_rect,
            "Instant Replay",
            tex_replay,
            |painter, center| {
                draw_replay_icon(painter, center, 24.0, is_replay_active, accent);
            },
            &replay_status_str,
            is_replay_active,
            self.open_menu == Some(HudCard::Replay),
            accent,
            accent,
        );
        if c0_clicked {
            self.toggle_menu(HudCard::Replay);
        }

        // Card 1: Record
        let rec_status_str = if is_recording {
            format!("Recording {}", clock_label(rec_dur as f32))
        } else {
            "Not recording".to_string()
        };
        let c1_clicked = render_gsr_card(
            ui,
            card1_rect,
            "Record",
            tex_record,
            |painter, center| {
                draw_record_icon(painter, center, 24.0, is_recording);
            },
            &rec_status_str,
            is_recording,
            self.open_menu == Some(HudCard::Record),
            accent,
            theme::RECORD,
        );
        if c1_clicked {
            self.toggle_menu(HudCard::Record);
        }

        // Card 2: Livestream
        let is_streaming = self.status.is_streaming;
        let stream_status_str = if is_streaming {
            format!("Live {}", clock_label(self.status.streaming_duration_sec as f32))
        } else {
            "Not streaming".to_string()
        };
        let c2_clicked = render_gsr_card(
            ui,
            card2_rect,
            "Livestream",
            tex_stream,
            |painter, center| {
                draw_stream_icon(painter, center, 24.0, is_streaming, accent);
            },
            &stream_status_str,
            is_streaming,
            self.open_menu == Some(HudCard::Stream),
            accent,
            theme::RECORD,
        );
        if c2_clicked {
            self.toggle_menu(HudCard::Stream);
        }

        // Square buttons beside the cards: screenshot, clips, settings.
        let aux_rect = |i: usize| {
            egui::Rect::from_min_size(
                egui::pos2(aux_x, top_pad + i as f32 * (aux_size + aux_gap_y)),
                Vec2::new(aux_size, aux_size),
            )
        };
        let screenshot_clicked = render_aux_button(ui, aux_rect(0), accent, "Take a screenshot", |painter, center, tint| {
            if let Some(tex) = tex_screenshot {
                draw_texture_centered(painter, tex, center, 30.0, tint);
            }
        });
        let clips_clicked = render_aux_button(ui, aux_rect(1), accent, "Clips", |painter, center, tint| {
            draw_gallery_icon(painter, center, 30.0, tint);
        });
        let settings_clicked = render_aux_button(ui, aux_rect(2), accent, "Settings", |painter, center, tint| {
            if let Some(tex) = tex_settings_small {
                draw_texture_centered(painter, tex, center, 30.0, tint);
            }
        });

        if screenshot_clicked {
            self.effects.run(Effect::TakeScreenshot(Box::new(self.config.clone())));
        }
        if clips_clicked {
            self.list_clips();
            self.switch_view(ShadowPlayView::Gallery);
        }
        if settings_clicked {
            self.switch_view(ShadowPlayView::Settings(SettingsTab::General));
        }

        // Nothing on the HUD works without the recorder, so say so.
        if offline {
            let strip = egui::Rect::from_min_size(
                egui::pos2(left_pad, top_pad + card_h + 8.0),
                Vec2::new(total_cards_w, 44.0),
            );
            let start_rect = egui::Rect::from_min_size(
                egui::pos2(strip.right() - 138.0, strip.top() + 8.0),
                Vec2::new(130.0, 28.0),
            );
            let start_resp = ui.allocate_rect(start_rect, egui::Sense::click());
            start_resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Start recorder"));
            let start_hov = is_highlighted(&start_resp);
            let painter = ui.painter();
            painter.rect_filled(strip, CornerRadius::ZERO, theme::HUD_TILE);
            painter.rect_filled(
                egui::Rect::from_min_size(strip.min, Vec2::new(3.0, strip.height())),
                CornerRadius::ZERO,
                theme::RECORD,
            );
            painter.text(
                egui::pos2(strip.left() + 16.0, strip.center().y),
                egui::Align2::LEFT_CENTER,
                "The recorder is not running.",
                FontId::proportional(13.0),
                Color32::WHITE,
            );
            painter.rect(
                start_rect,
                CornerRadius::ZERO,
                if start_hov { Color32::BLACK } else { theme::ROW },
                Stroke::new(1.0_f32, if start_hov { accent } else { theme::WINDOW_STROKE }),
                egui::StrokeKind::Inside,
            );
            painter.text(
                start_rect.center(),
                egui::Align2::CENTER_CENTER,
                "Start recorder",
                FontId::proportional(12.0),
                Color32::WHITE,
            );
            if start_resp.clicked() {
                self.effects.run(Effect::StartRecorder);
            }
        }

        let config = self.config.clone();
        let open_menu = self.open_menu;
        let menu_open = |card| open_menu == Some(card);

        let clicked = render_card_menu(
            ui,
            "anim_replay_dropdown",
            menu_open(HudCard::Replay),
            card0_rect,
            &[
                MenuItem {
                    title: if is_replay_active { "Turn off" } else { "Turn on" },
                    hotkey: None,
                    icon: if is_replay_active { tex_stop } else { tex_play },
                },
                MenuItem { title: "Save replay", hotkey: shown_hotkey(&config.save_hotkey), icon: tex_save },
                MenuItem { title: "Settings", hotkey: None, icon: tex_settings_xs },
            ],
            accent,
        );
        match clicked {
            Some(0) => self.switch_replay(!is_replay_active),
            Some(1) => self.save_replay(),
            Some(_) => self.switch_view(ShadowPlayView::Settings(SettingsTab::Replay)),
            None => {}
        }

        let clicked = render_card_menu(
            ui,
            "anim_record_dropdown",
            menu_open(HudCard::Record),
            card1_rect,
            &[
                MenuItem {
                    title: if is_recording { "Stop recording" } else { "Start recording" },
                    hotkey: shown_hotkey(&config.record_hotkey),
                    icon: if is_recording { tex_stop } else { tex_play },
                },
                MenuItem { title: "Settings", hotkey: None, icon: tex_settings_xs },
            ],
            accent,
        );
        match clicked {
            Some(0) => self.toggle_recording(),
            Some(_) => self.switch_view(ShadowPlayView::Settings(SettingsTab::Record)),
            None => {}
        }

        let clicked = render_card_menu(
            ui,
            "anim_stream_dropdown",
            menu_open(HudCard::Stream),
            card2_rect,
            &[
                MenuItem {
                    title: if is_streaming { "Stop streaming" } else { "Start streaming" },
                    hotkey: None,
                    icon: if is_streaming { tex_stop } else { tex_play },
                },
                MenuItem { title: "Settings", hotkey: None, icon: tex_settings_xs },
            ],
            accent,
        );
        match clicked {
            Some(0) => self.toggle_streaming(),
            Some(_) => self.switch_view(ShadowPlayView::Settings(SettingsTab::Livestream)),
            None => {}
        }
    }

    fn toggle_menu(&mut self, card: HudCard) {
        self.open_menu = if self.open_menu == Some(card) { None } else { Some(card) };
    }

    fn switch_replay(&mut self, on: bool) {
        self.open_menu = None;
        // The recorder decides what is on; the config read earlier may be
        // out of date, and the change has to be written either way.
        self.config.replay_enabled = !on;
        self.change_config(|config| config.replay_enabled = on);
        self.status.is_replay_active = on;
    }

    fn save_replay(&mut self) {
        self.open_menu = None;
        if self.status.is_replay_active {
            self.effects.run(Effect::Send(Command::SaveReplay));
            let saved_to = format!("Saved to {}", folder_label(&self.config.output_directory));
            self.show_hud_notification("INSTANT REPLAY", &saved_to, ToastIcon::Replay);
        } else {
            self.show_hud_notification("INSTANT REPLAY", "Replay is turned off", ToastIcon::Error);
        }
    }

    fn toggle_recording(&mut self) {
        self.open_menu = None;
        self.effects.run(Effect::Send(Command::ToggleRecording));
        if self.status.is_recording {
            let saved_to = format!("Saved to {}", folder_label(&self.config.output_directory));
            self.show_hud_notification("RECORDING", &saved_to, ToastIcon::Save);
        } else {
            self.show_hud_notification("RECORDING", "Recording started", ToastIcon::Record);
        }
    }

    fn toggle_streaming(&mut self) {
        self.open_menu = None;
        if self.status.is_streaming {
            self.effects.run(Effect::Send(Command::StopStreaming));
            self.status.is_streaming = false;
            self.show_hud_notification("LIVESTREAM", "Stream stopped", ToastIcon::Info);
        } else if self.config.stream_key.trim().is_empty() {
            self.show_hud_notification("LIVESTREAM", "Add a stream key in Settings first", ToastIcon::Error);
        } else {
            self.effects.run(Effect::Send(Command::StartStreaming));
            self.status.is_streaming = true;
            self.show_hud_notification("LIVESTREAM", "Livestream started", ToastIcon::Record);
        }
    }
}

/// A hotkey to show beside a menu entry, if one is set.
fn shown_hotkey(hotkey: &str) -> Option<&str> {
    let hotkey = hotkey.trim();
    (!hotkey.is_empty()).then_some(hotkey)
}
