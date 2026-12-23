//! The settings window: a list of topics, and a page of plain rows for the
//! one in view.

use super::*;

mod audio;
mod files;
mod hotkeys;
mod livestream;
mod program;
mod replay;
mod video;

#[cfg(test)]
pub(crate) use video::video_size_mb;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsTab {
    Video,
    Audio,
    Replay,
    Files,
    Livestream,
    Hotkeys,
    Scythe,
}

impl SettingsTab {
    pub(crate) const ALL: [Self; 7] = [Self::Video, Self::Audio, Self::Replay, Self::Files, Self::Livestream, Self::Hotkeys, Self::Scythe];

    pub(crate) fn title(self) -> &'static str {
        match self {
            Self::Video => "Video",
            Self::Audio => "Audio",
            Self::Replay => "Instant Replay",
            Self::Files => "Files",
            Self::Livestream => "Livestream",
            Self::Hotkeys => "Hotkeys",
            Self::Scythe => "Scythe",
        }
    }
}

impl ScytheOverlayApp {
    pub(crate) fn render_settings_view(&mut self, ui: &mut egui::Ui, tab: SettingsTab) {
        let s = scale(ui.ctx());
        let window = window_rect_for(ui.ctx().screen_rect().size());
        self.panel_rect = window;

        let topics = egui::Rect::from_min_size(window.min, egui::vec2(230.0 * s, window.height()));
        let painter = ui.painter();
        draw_window_shadow(painter, window, 1.0);
        painter.rect_filled(window, CornerRadius::ZERO, theme::WINDOW);
        painter.rect_filled(topics, CornerRadius::ZERO, theme::SIDEBAR);

        ui.allocate_new_ui(egui::UiBuilder::new().max_rect(topics.shrink2(egui::vec2(0.0, 16.0 * s))), |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            for topic in SettingsTab::ALL {
                if topic_button(ui, topic.title(), topic == tab) {
                    self.switch_view(ShadowPlayView::Settings(topic));
                }
            }
        });

        let page = egui::Rect::from_min_max(topics.right_top(), window.max).shrink2(egui::vec2(32.0 * s, 24.0 * s));
        ui.allocate_new_ui(egui::UiBuilder::new().max_rect(page), |ui| {
            button_line(ui, |ui| {
                ui.label(egui::RichText::new(tab.title()).size(22.0 * s).strong());
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if squared_button_sized(ui, "Done", true, self.accent_color(), 110.0) {
                        self.switch_view(ShadowPlayView::MainHud);
                    }
                });
            });
            ui.add_space(8.0 * s);
            egui::ScrollArea::vertical().id_salt(tab.title()).auto_shrink([false, false]).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                match tab {
                    SettingsTab::Video => self.video_page(ui),
                    SettingsTab::Audio => self.audio_page(ui),
                    SettingsTab::Replay => self.replay_page(ui),
                    SettingsTab::Files => self.files_page(ui),
                    SettingsTab::Livestream => self.livestream_page(ui),
                    SettingsTab::Hotkeys => self.hotkeys_page(ui),
                    SettingsTab::Scythe => self.program_page(ui),
                }
            });
        });
    }
}

fn topic_button(ui: &mut egui::Ui, title: &str, selected: bool) -> bool {
    let s = scale(ui.ctx());
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), (48.0 * s).round()), egui::Sense::click());
    resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::SelectableLabel, true, selected, title));
    let painter = ui.painter();
    if selected {
        painter.rect_filled(rect, CornerRadius::ZERO, theme::RAISED);
    } else if resp.hovered() {
        painter.rect_filled(rect, CornerRadius::ZERO, theme::ROW);
    }
    let colour = if selected || is_highlighted(&resp) { theme::TEXT } else { theme::TEXT_DIM };
    painter.text(egui::pos2(rect.left() + 24.0 * s, rect.center().y), egui::Align2::LEFT_CENTER, title, body_font(ui.ctx()), colour);
    if resp.has_focus() {
        painter.rect_stroke(rect, CornerRadius::ZERO, Stroke::new(2.0_f32, theme::TEXT), egui::StrokeKind::Inside);
    }
    resp.clicked()
}
