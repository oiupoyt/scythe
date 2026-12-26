//! The pages behind the first screen: what the page is about on the left,
//! its settings on the right.

use super::controls::*;
use super::home::duration;
use super::look::*;
use super::{Ask, Overlay};
use egui::{Align2, Rect, Ui, pos2, vec2};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Page {
    Replay,
    Record,
    Stream,
    Clips,
    Video,
}

/// The lengths a replay can have, in seconds.
const LENGTHS: [u32; 12] = [15, 30, 45, 60, 90, 120, 180, 300, 600, 900, 1200, 1800];

/// The next length up or down from any length.
fn next_length(from: u32, step: i32) -> u32 {
    let next = if step > 0 { LENGTHS.iter().find(|length| **length > from) } else { LENGTHS.iter().rev().find(|length| **length < from) };
    next.copied().unwrap_or(from)
}

/// What video takes, in memory or on disk.
fn megabytes(seconds: u32, kbps: u32) -> f64 {
    seconds as f64 * kbps as f64 / 8192.0
}

impl Overlay {
    pub(super) fn page(&mut self, ui: &mut Ui, look: Look, page: Page) {
        let screen = ui.max_rect();
        let size = vec2(look.px(1120.0).min(screen.width() - look.px(48.0)), look.px(780.0).min(screen.height() - look.px(96.0)));
        let left = (screen.center().x - size.x * 0.5).round();
        let top = (screen.top() + look.px(56.0) + (screen.height() - look.px(56.0) - size.y) * 0.4).round();
        let window = Rect::from_min_size(pos2(left, top), size);
        let side = window.with_max_x(window.left() + look.px(280.0));
        ui.painter().rect_filled(window, 0.0, PAGE);
        ui.painter().rect_filled(side, 0.0, PAGE_SIDE);

        let pictures = self.pictures(ui.ctx());
        let (title, icon, about) = match page {
            Page::Replay => ("Instant Replay", &pictures.replay, "Keeps the last moments in memory, so you can save them after they happened."),
            Page::Record => ("Record", &pictures.record, "Records until you stop it."),
            Page::Stream => ("Livestream", &pictures.stream, "Sends your screen to a streaming service."),
            Page::Clips => ("Clips", &pictures.play, "What you have recorded."),
            Page::Video => ("Video and audio", &pictures.settings, "Used by replays, recordings and streams."),
        };
        let x = side.center().x;
        picture(ui, icon, pos2(x, side.top() + look.px(96.0)), look.px(88.0), TEXT);
        ui.painter().text(pos2(x, side.top() + look.px(176.0)), Align2::CENTER_CENTER, title, look.font(22.0), TEXT);
        let mut text = egui::text::LayoutJob::simple(about.to_string(), look.note(), TEXT_DIM, side.width() - look.px(48.0));
        text.halign = egui::Align::Center;
        let text = ui.painter().layout_job(text);
        ui.painter().galley(pos2(x, side.top() + look.px(200.0)), text, TEXT_DIM);
        let back = Rect::from_min_max(pos2(side.left(), side.bottom() - look.px(56.0)), side.max);
        if button_at(ui, look, back, "Back", Some(look.accent)) {
            self.ask(Ask::Home);
        }

        let content = Rect::from_min_max(pos2(side.right(), window.top()), window.max).shrink2(vec2(look.px(36.0), look.px(12.0)));
        ui.scope_builder(egui::UiBuilder::new().max_rect(content), |ui| {
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                let mut rows = Rows { ui, look };
                match page {
                    Page::Replay => self.replay_page(&mut rows),
                    _ => rows.heading("Coming next"),
                }
            });
        });
    }

    fn replay_page(&mut self, rows: &mut Rows) {
        let draft = &mut self.draft;
        rows.heading("Length");
        let memory = format!("Takes about {:.0} MB of memory", megabytes(draft.replay_duration_sec, draft.replay_bitrate_kbps));
        let step = rows.stepper("Keep the last", &memory, &duration(draft.replay_duration_sec));
        if step != 0 {
            draft.replay_duration_sec = next_length(draft.replay_duration_sec, step);
        }
        rows.heading("When it runs");
        rows.switch("Replay is on", "", &mut draft.replay_enabled);
        rows.switch("Turn on when I log in", "", &mut draft.autostart_replay);
        rows.switch("Only while plugged in", "Pauses on battery", &mut draft.autostart_power_only);
        rows.heading("Quality");
        let quality = [("cbr", "Constant bitrate"), ("vbr", "Variable")];
        rows.choice("Bitrate mode", "Shared with recordings and streams", &mut draft.video_quality_mode, &quality);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_lengths_step_from_any_value() {
        assert_eq!((next_length(60, 1), next_length(60, -1)), (90, 45));
        assert_eq!((next_length(100, 1), next_length(100, -1)), (120, 90), "a length set by hand");
        assert_eq!((next_length(1800, 1), next_length(15, -1)), (1800, 15), "past the ends");
    }
}
