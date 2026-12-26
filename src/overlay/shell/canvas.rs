//! What is drawn in one window, and the input waiting for it. The same on
//! every window system.

use super::gpu::{Gpu, Target};
use egui::{Event, Modifiers, Pos2, Vec2};
use std::time::{Duration, Instant};

/// A window's size in pixels, and pixels per point.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Size {
    pub(super) pixels: [u32; 2],
    pub(super) scale: f32,
}

pub(super) struct Canvas {
    ctx: egui::Context,
    painter: egui_glow::Painter,
    started: Instant,
    events: Vec<Event>,
    modifiers: Modifiers,
    pointer: Pos2,
}

/// What a frame asks of the window system.
pub(super) struct Shown {
    pub(super) cursor: egui::CursorIcon,
    pub(super) copied: Option<String>,
    /// When to draw again if nothing happens before. None for not at all.
    pub(super) again: Option<Duration>,
}

impl Canvas {
    pub(super) fn new(gpu: &Gpu, setup: impl FnOnce(&egui::Context)) -> Result<Self, String> {
        let painter = egui_glow::Painter::new(gpu.gl().clone(), "", None, false).map_err(|e| e.to_string())?;
        let ctx = egui::Context::default();
        setup(&ctx);
        Ok(Self { ctx, painter, started: Instant::now(), events: Vec::new(), modifiers: Modifiers::NONE, pointer: Pos2::ZERO })
    }

    pub(super) fn push(&mut self, event: Event) {
        self.events.push(event);
    }

    /// Whether input waits for the next frame.
    pub(super) fn has_input(&self) -> bool {
        !self.events.is_empty()
    }

    pub(super) fn set_modifiers(&mut self, ctrl: bool, alt: bool, shift: bool) {
        let modifiers = Modifiers { alt, ctrl, shift, mac_cmd: false, command: ctrl };
        if modifiers != self.modifiers {
            self.modifiers = modifiers;
            self.push(Event::ModifiersChanged(modifiers));
        }
    }

    /// The pointer is at `position`, in points.
    pub(super) fn pointer_moved(&mut self, position: Pos2) {
        self.pointer = position;
        // Only the newest place matters; a mouse sends up to 1000 a second.
        if let Some(Event::PointerMoved(last)) = self.events.last_mut() {
            *last = position;
        } else {
            self.push(Event::PointerMoved(position));
        }
    }

    pub(super) fn pointer_button(&mut self, button: egui::PointerButton, pressed: bool) {
        self.push(Event::PointerButton { pos: self.pointer, button, pressed, modifiers: self.modifiers });
    }

    pub(super) fn scrolled(&mut self, unit: egui::MouseWheelUnit, delta: Vec2) {
        self.push(Event::MouseWheel {
            unit,
            delta,
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Unknown,
            modifiers: self.modifiers,
        });
    }

    /// A key went down or up. `text` is what it types.
    pub(super) fn key(&mut self, key: Option<egui::Key>, text: Option<&str>, pressed: bool, repeat: bool) {
        if let Some(key) = key {
            self.push(Event::Key { key, physical_key: None, pressed, repeat, modifiers: self.modifiers });
        }
        let types = pressed && !self.modifiers.ctrl && !self.modifiers.alt;
        if let Some(text) = text.filter(|text| types && !text.is_empty() && !text.chars().any(char::is_control)) {
            self.push(Event::Text(text.to_string()));
        }
    }

    pub(super) fn modifiers(&self) -> Modifiers {
        self.modifiers
    }

    /// Forgets input meant for a window that is gone.
    pub(super) fn clear_input(&mut self) {
        self.events = vec![Event::PointerGone];
        self.modifiers = Modifiers::NONE;
    }

    /// Draws a frame and shows it.
    pub(super) fn draw(&mut self, target: &Target, size: Size, mut ui: impl FnMut(&mut egui::Ui)) -> Result<Shown, String> {
        target.make_current()?;
        let points = Vec2::new(size.pixels[0] as f32, size.pixels[1] as f32) / size.scale;
        let mut input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, points)),
            max_texture_side: Some(self.painter.max_texture_side()),
            time: Some(self.started.elapsed().as_secs_f64()),
            events: std::mem::take(&mut self.events),
            focused: true,
            ..Default::default()
        };
        input.viewports.entry(input.viewport_id).or_default().native_pixels_per_point = Some(size.scale);

        let mut output = self.ctx.run_ui(input, |root| ui(root));
        let shapes = self.ctx.tessellate(output.shapes, output.pixels_per_point);
        self.painter.clear(size.pixels, [0.0; 4]);
        self.painter.paint_and_update_textures(size.pixels, output.pixels_per_point, &shapes, &mut output.textures_delta);
        target.present()?;

        let again = output.viewport_output.values().map(|viewport| viewport.repaint_delay).min();
        let copied = output.platform_output.commands.into_iter().find_map(|command| match command {
            egui::OutputCommand::CopyText(text) => Some(text),
            _ => None,
        });
        Ok(Shown {
            cursor: output.platform_output.cursor_icon,
            copied,
            // egui says "never" with the longest duration there is.
            again: again.filter(|delay| *delay < Duration::from_secs(3600)),
        })
    }
}

impl Drop for Canvas {
    fn drop(&mut self) {
        self.painter.destroy();
    }
}
