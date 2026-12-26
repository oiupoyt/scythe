//! The first screen: three tiles, each with its main action on it, and a
//! column of small buttons.

use super::controls::*;
use super::look::*;
use super::{Ask, Overlay, Page};
use crate::ipc::Command;
use crate::updater::UpdateStatus;
use egui::{Align2, Color32, Rect, Stroke, StrokeKind, Ui, pos2, vec2};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Tile {
    Replay,
    Record,
    Stream,
}

/// What a tile shows now.
struct Face {
    title: &'static str,
    state: String,
    /// The colour of the picture and the state, when something is going on.
    active: Option<Color32>,
    action: &'static str,
    does: Ask,
    /// A second action beside the main one, while something is going on.
    also: Option<(&'static str, Ask)>,
}

pub(super) fn clock(seconds: u64) -> String {
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if hours > 0 { format!("{}:{:02}:{:02}", hours, minutes, seconds) } else { format!("{}:{:02}", minutes, seconds) }
}

/// "45 s", "2 min" or "2 min 30 s".
pub(super) fn duration(seconds: u32) -> String {
    match (seconds / 60, seconds % 60) {
        (0, s) => format!("{} s", s),
        (m, 0) => format!("{} min", m),
        (m, s) => format!("{} min {} s", m, s),
    }
}

impl Overlay {
    fn face(&self, tile: Tile, accent: Color32) -> Face {
        let status = &self.status;
        let tell = |command| Ask::Tell(command);
        match tile {
            Tile::Replay if status.is_replay_active => Face {
                title: "Instant Replay",
                state: format!("On, last {}", duration(self.config.replay_duration_sec)),
                active: Some(accent),
                action: "Save",
                does: tell(Command::SaveReplay),
                also: Some(("Turn off", Ask::SetReplay(false))),
            },
            Tile::Replay => {
                Face { title: "Instant Replay", state: "Off".into(), active: None, action: "Turn on", does: Ask::SetReplay(true), also: None }
            }
            Tile::Record if status.is_paused => Face {
                title: "Record",
                state: format!("Paused {}", clock(status.recording_duration_sec)),
                active: Some(RED),
                action: "Stop",
                does: tell(Command::StopRecording),
                also: Some(("Resume", tell(Command::ResumeRecording))),
            },
            Tile::Record if status.is_recording => Face {
                title: "Record",
                state: format!("Recording {}", clock(status.recording_duration_sec)),
                active: Some(RED),
                action: "Stop",
                does: tell(Command::StopRecording),
                also: Some(("Pause", tell(Command::PauseRecording))),
            },
            Tile::Record => {
                Face { title: "Record", state: "Not recording".into(), active: None, action: "Start", does: tell(Command::StartRecording), also: None }
            }
            Tile::Stream if status.is_streaming => Face {
                title: "Livestream",
                state: format!("Live {}", clock(status.streaming_duration_sec)),
                active: Some(RED),
                action: "End stream",
                does: tell(Command::StopStreaming),
                also: None,
            },
            Tile::Stream if self.config.stream_key.trim().is_empty() => {
                Face { title: "Livestream", state: "Needs a stream key".into(), active: None, action: "Set up", does: Ask::Open(Page::Stream), also: None }
            }
            Tile::Stream => {
                Face { title: "Livestream", state: "Not live".into(), active: None, action: "Go live", does: tell(Command::StartStreaming), also: None }
            }
        }
    }

    pub(super) fn home(&mut self, ui: &mut Ui, look: Look, screen: Rect) {
        let tile = vec2(look.px(236.0), look.px(292.0));
        let gap = look.px(4.0);
        let side = vec2(look.px(108.0), ((tile.y - gap * 2.0) / 3.0).floor());
        let tiles_width = tile.x * 3.0 + gap * 2.0;
        // The tiles are centred, and the small buttons stand beside them.
        let left = (screen.center().x - tiles_width * 0.5).round();
        let top = (screen.top() + screen.height() * 0.14).max(look.px(76.0)).round();

        for (i, which) in [Tile::Replay, Tile::Record, Tile::Stream].into_iter().enumerate() {
            let rect = Rect::from_min_size(pos2(left + (tile.x + gap) * i as f32, top), tile);
            self.tile(ui, look, rect, which);
        }

        let pictures = Pictures::of(ui.ctx());
        let column = left + tiles_width + gap;
        let buttons = [
            ("Screenshot", &pictures.screenshot, Ask::Screenshot),
            ("Clips", &pictures.clips, Ask::Open(Page::Clips)),
            ("Settings", &pictures.settings, Ask::Open(Page::Video)),
        ];
        for (i, (name, icon, ask)) in buttons.into_iter().enumerate() {
            let rect = Rect::from_min_size(pos2(column, top + (side.y + gap) * i as f32), side);
            let response = clickable(ui, rect, name);
            let lit = is_lit(&response);
            ui.painter().rect_filled(rect, 0.0, if lit { TILE_ACTIVE } else { TILE });
            if lit {
                ui.painter().rect_stroke(rect, 0.0, Stroke::new(look.px(2.0), look.accent), StrokeKind::Inside);
            }
            picture(ui, icon, rect.center() - vec2(0.0, look.px(11.0)), look.px(30.0), TEXT);
            ui.painter().text(rect.center() + vec2(0.0, look.px(24.0)), Align2::CENTER_CENTER, name, look.note(), TEXT);
            if response.clicked() {
                self.ask(ask);
            }
        }

        let update = match &self.update {
            UpdateStatus::Available(info) if !self.config.do_not_ask_updates => Some(format!("Scythe {} is available.", info.version)),
            _ => None,
        };
        let below = pos2(left, top + tile.y + look.px(12.0));
        let width = tiles_width + gap + side.x;
        if let Some(problem) = self.problem() {
            let start = (!self.online).then_some("Start recorder");
            if strip(ui, look, below, width, RED, &problem, start) {
                self.ask(Ask::StartRecorder);
            }
        } else if let Some(update) = update
            && strip(ui, look, below, width, look.accent, &update, Some("See update"))
        {
            self.ask(Ask::Open(Page::Scythe));
        }
    }

    fn tile(&mut self, ui: &mut Ui, look: Look, rect: Rect, which: Tile) {
        let face = self.face(which, look.accent);
        let pictures = Pictures::of(ui.ctx());
        let icon = match which {
            Tile::Replay => &pictures.replay,
            Tile::Record => &pictures.record,
            Tile::Stream => &pictures.stream,
        };
        let action = Rect::from_min_max(pos2(rect.left(), rect.bottom() - look.px(52.0)), rect.max);
        let body = rect.with_max_y(action.top());

        let response = clickable(ui, body, face.title);
        let lit = is_lit(&response);
        ui.painter().rect_filled(body, 0.0, if lit { TILE_ACTIVE } else { TILE });
        let line = Rect::from_min_size(rect.min, vec2(rect.width(), look.px(3.0)));
        if let Some(colour) = face.active {
            ui.painter().rect_filled(line, 0.0, colour);
        }
        if lit {
            ui.painter().rect_stroke(body, 0.0, Stroke::new(look.px(2.0), look.accent), StrokeKind::Inside);
        }
        let x = body.center().x;
        ui.painter().text(pos2(x, body.top() + look.px(34.0)), Align2::CENTER_CENTER, face.title, look.font(19.0), TEXT);
        picture(ui, icon, pos2(x, body.center().y), look.px(96.0), face.active.unwrap_or(TEXT));
        let state = face.active.map_or(TEXT_DIM, readable);
        ui.painter().text(pos2(x, body.bottom() - look.px(28.0)), Align2::CENTER_CENTER, &face.state, look.font(16.0), state);
        if response.clicked() {
            self.ask(Ask::Open(match which {
                Tile::Replay => Page::Replay,
                Tile::Record => Page::Record,
                Tile::Stream => Page::Stream,
            }));
        }
        let fill = face.active.map(|colour| if colour == RED { RED } else { look.accent });
        let mut main = action;
        if let Some((name, ask)) = face.also {
            let split = action.right() - (action.width() * 0.42).round();
            main = action.with_max_x(split);
            if button_at(ui, look, action.with_min_x(split), name, None) {
                self.ask(ask);
            }
        }
        if button_at(ui, look, main, face.action, fill) {
            self.ask(face.does);
        }
    }
}

/// A line below the tiles with something to know, and maybe to do about it.
fn strip(ui: &Ui, look: Look, at: egui::Pos2, width: f32, colour: Color32, text: &str, action: Option<&str>) -> bool {
    let strip = Rect::from_min_size(at, vec2(width, look.px(56.0)));
    ui.painter().rect_filled(strip, 0.0, TILE_ACTIVE);
    ui.painter().rect_filled(strip.with_max_x(strip.left() + look.px(4.0)), 0.0, colour);
    ui.painter().text(pos2(strip.left() + look.px(20.0), strip.center().y), Align2::LEFT_CENTER, text, look.body(), TEXT);
    let Some(action) = action else { return false };
    let size = vec2(look.px(160.0), look.px(36.0));
    let place = Rect::from_min_size(pos2(strip.right() - size.x - look.px(10.0), strip.center().y - size.y * 0.5), size);
    button_at(ui, look, place, action, None)
}
