//! The overlay as X11 windows: on an X server, and on Wayland desktops
//! without layer shell (GNOME), there through XWayland.

use super::{Part, Wake};
use crate::overlay::Overlay;
use egui::Vec2;
use smithay_client_toolkit::reexports::calloop::channel::Channel;
use std::time::Duration;

/// Whether an X server can be reached, with libX11 loaded at run time.
pub(super) fn available() -> bool {
    false
}

pub(super) fn run(overlay: Overlay, wakes: Channel<Wake>) -> Result<(), String> {
    let _ = (overlay, wakes);
    Err("the X11 overlay is not written yet".to_string())
}

/// A monitor, in pixels of the X screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Monitor {
    x: i32,
    y: i32,
    width: u32,
    height: u32,
    primary: bool,
}

/// Where a window goes, in pixels of the X screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Place {
    x: i32,
    y: i32,
    width: u32,
    height: u32,
}

/// How the main window is put on screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    /// Override-redirect, above everything, with pointer and keyboard grabbed.
    /// The window under it keeps its focus, so a fullscreen game does not
    /// minimise itself.
    Over,
    /// A fullscreen window the window manager gives the focus to. For
    /// XWayland while a Wayland window has the focus: XWayland cannot grab
    /// then.
    Fullscreen,
}

/// What to do after trying to grab.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GrabStep {
    Held,
    Retry,
    GiveUp,
}

/// A mouse button, or a turn of the wheel in lines.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Press {
    Button(egui::PointerButton),
    Wheel(Vec2),
}

/// The keys held down, to tell a repeat from a new press.
#[derive(Debug, Default)]
struct KeysDown([u64; 4]);

impl KeysDown {
    /// Returns whether the key was down already: a repeat.
    fn press(&mut self, code: u8) -> bool {
        let _ = code;
        todo!()
    }

    fn release(&mut self, code: u8) {
        let _ = code;
        todo!()
    }
}

/// The monitor the pointer is on, or else the primary one, or else any.
fn pick_monitor(monitors: &[Monitor], pointer: (i32, i32)) -> Option<Monitor> {
    let _ = (monitors, pointer);
    todo!()
}

/// The notification's place: the top right corner, as on Wayland.
fn toast_place(monitor: Monitor, scale: f32) -> Place {
    let _ = (monitor, scale);
    todo!()
}

/// Pixels per point, from the Xft.dpi resource desktops set for HiDPI.
fn xft_scale(resources: &str) -> f32 {
    let _ = resources;
    todo!()
}

/// What an X button number means.
fn press(button: u32) -> Option<Press> {
    let _ = button;
    todo!()
}

/// `focus` is the X input focus: 0 for none, 1 for PointerRoot.
fn mode_for(part: Part, xwayland: bool, focus: u64) -> Mode {
    let _ = (part, xwayland, focus);
    todo!()
}

/// `statuses` are the latest answers for the keyboard and the pointer, 0
/// (GrabSuccess) for one held already. `attempt` counts from 0.
fn grab_step(attempt: u32, statuses: [i32; 2]) -> GrabStep {
    let _ = (attempt, statuses);
    todo!()
}

/// The cursor's name in a cursor theme, and the glyph of the core X cursor
/// font for when there is no theme.
fn cursor_names(icon: egui::CursorIcon) -> (&'static str, u32) {
    let _ = icon;
    todo!()
}

/// Whether the window has to show a picture of the desktop below it: without
/// a compositor, or a visual with alpha, transparency shows garbage.
fn needs_backdrop(argb: bool, composited: bool) -> bool {
    let _ = (argb, composited);
    todo!()
}

/// Turns a 32 bits per pixel, least significant byte first, XImage into
/// RGBA. `masks` are the red, green and blue masks of the visual.
fn rgba_from_ximage(data: &[u8], width: usize, height: usize, stride: usize, masks: [u64; 3]) -> Option<Vec<u8>> {
    let _ = (data, width, height, stride, masks);
    todo!()
}

/// How long one frame lasts at a refresh rate; 60 Hz when it is unknown.
fn frame_time(rate_hz: i32) -> Duration {
    let _ = rate_hz;
    todo!()
}

/// When to draw again. X11 has no frame callbacks, so "as soon as you can"
/// waits for the next frame of the monitor instead of spinning.
fn pace(again: Option<Duration>, frame: Duration) -> Option<Duration> {
    let _ = (again, frame);
    todo!()
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{CursorIcon, PointerButton};

    const LEFT: Monitor = Monitor { x: 0, y: 0, width: 1920, height: 1080, primary: false };
    const RIGHT: Monitor = Monitor { x: 1920, y: 0, width: 2560, height: 1440, primary: true };

    #[test]
    fn test_the_overlay_opens_on_the_monitor_with_the_pointer() {
        assert_eq!(pick_monitor(&[LEFT, RIGHT], (2000, 500)), Some(RIGHT));
        assert_eq!(pick_monitor(&[LEFT, RIGHT], (10, 1070)), Some(LEFT));
        assert_eq!(pick_monitor(&[LEFT, RIGHT], (1919, 0)), Some(LEFT), "the right edge belongs to the left monitor");
        // Below the shorter monitor, where no monitor is.
        assert_eq!(pick_monitor(&[LEFT, RIGHT], (100, 1300)), Some(RIGHT), "outside every monitor: the primary one");
        assert_eq!(pick_monitor(&[LEFT], (-5, -5)), Some(LEFT));
        assert_eq!(pick_monitor(&[], (0, 0)), None);
    }

    #[test]
    fn test_the_notification_sits_in_the_top_right_corner() {
        let size = crate::overlay::TOAST_SIZE;
        assert_eq!(toast_place(LEFT, 1.0), Place { x: 1920 - size.x as i32, y: 32, width: size.x as u32, height: size.y as u32 });
        let place = toast_place(RIGHT, 2.0);
        assert_eq!((place.width, place.height), ((size.x * 2.0) as u32, (size.y * 2.0) as u32));
        assert_eq!((place.x + place.width as i32, place.y), (1920 + 2560, 64), "flush right, 32 points down");
    }

    #[test]
    fn test_hidpi_comes_from_xft_dpi() {
        assert_eq!(xft_scale("Xft.antialias:\t1\nXft.dpi:\t192\nXft.hinting:\t1\n"), 2.0);
        assert_eq!(xft_scale("Xft.dpi: 144"), 1.5);
        assert_eq!(xft_scale("Xft.dpi:\t96"), 1.0);
        assert_eq!(xft_scale(""), 1.0, "unset");
        assert_eq!(xft_scale("Xft.dpi:\tlots"), 1.0, "unreadable");
        assert_eq!(xft_scale("Xft.dpi:\t72"), 1.0, "never smaller than designed");
        assert_eq!(xft_scale("Xcursor.size:\t48\n*dpi:\t192"), 1.0, "other resources are not Xft.dpi");
    }

    #[test]
    fn test_buttons_and_the_wheel() {
        assert_eq!(press(1), Some(Press::Button(PointerButton::Primary)));
        assert_eq!(press(2), Some(Press::Button(PointerButton::Middle)));
        assert_eq!(press(3), Some(Press::Button(PointerButton::Secondary)));
        assert_eq!(press(8), Some(Press::Button(PointerButton::Extra1)));
        assert_eq!(press(9), Some(Press::Button(PointerButton::Extra2)));
        // The same signs the Wayland side gives egui.
        assert_eq!(press(4), Some(Press::Wheel(Vec2::new(0.0, 1.0))), "up");
        assert_eq!(press(5), Some(Press::Wheel(Vec2::new(0.0, -1.0))), "down");
        assert_eq!(press(6), Some(Press::Wheel(Vec2::new(1.0, 0.0))), "left");
        assert_eq!(press(7), Some(Press::Wheel(Vec2::new(-1.0, 0.0))), "right");
        assert_eq!(press(12), None);
    }

    #[test]
    fn test_a_held_key_repeats_and_a_new_press_does_not() {
        let mut keys = KeysDown::default();
        assert!(!keys.press(38));
        assert!(keys.press(38), "the server sends presses without releases while a key is held");
        assert!(!keys.press(255), "the highest keycode");
        keys.release(38);
        assert!(!keys.press(38));
        assert!(!keys.press(8), "the lowest keycode, untouched by the others");
    }

    #[test]
    fn test_xwayland_without_an_x11_window_focused_takes_a_fullscreen_window() {
        let x11_window = 0x0400_0007;
        assert_eq!(mode_for(Part::Main, true, 0), Mode::Fullscreen);
        assert_eq!(mode_for(Part::Main, true, 1), Mode::Fullscreen, "PointerRoot is no window either");
        assert_eq!(mode_for(Part::Main, true, x11_window), Mode::Over, "XWayland grabs while an X11 window has the focus");
        assert_eq!(mode_for(Part::Main, false, 0), Mode::Over, "a real X server always grabs");
        assert_eq!(mode_for(Part::Toast, true, 0), Mode::Over, "a notification never takes the focus");
    }

    #[test]
    fn test_grabs_are_retried_briefly_then_given_up() {
        assert_eq!(grab_step(0, [0, 0]), GrabStep::Held);
        // AlreadyGrabbed: the hotkey that opened the overlay is still down.
        assert_eq!(grab_step(0, [1, 0]), GrabStep::Retry);
        assert_eq!(grab_step(3, [0, 4]), GrabStep::Retry, "frozen");
        assert_eq!(grab_step(3, [3, 3]), GrabStep::Retry, "not viewable yet");
        let mut attempt = 0;
        while grab_step(attempt, [1, 0]) == GrabStep::Retry {
            attempt += 1;
            assert!(attempt < 1000, "never gives up");
        }
        assert_eq!(grab_step(attempt, [1, 0]), GrabStep::GiveUp);
        assert!((50..=150).contains(&attempt), "tries for about a second, not {} times", attempt);
        assert_eq!(grab_step(attempt, [0, 0]), GrabStep::Held, "the last attempt can still succeed");
    }

    #[test]
    fn test_cursor_shapes_have_a_themed_and_a_core_name() {
        assert_eq!(cursor_names(CursorIcon::Default), ("default", 68));
        assert_eq!(cursor_names(CursorIcon::PointingHand), ("pointer", 60));
        assert_eq!(cursor_names(CursorIcon::Text), ("text", 152));
        assert_eq!(cursor_names(CursorIcon::ResizeHorizontal), ("ew-resize", 108));
        assert_eq!(cursor_names(CursorIcon::ResizeVertical), ("ns-resize", 116));
        assert_eq!(cursor_names(CursorIcon::Move), ("move", 52));
        assert_eq!(cursor_names(CursorIcon::ContextMenu), ("default", 68), "no shape of its own");
    }

    #[test]
    fn test_a_picture_of_the_desktop_only_without_a_compositor() {
        assert!(!needs_backdrop(true, true));
        assert!(needs_backdrop(true, false), "no compositor: alpha is ignored");
        assert!(needs_backdrop(false, true), "no visual with alpha");
    }

    #[test]
    fn test_ximage_pixels_become_rgba() {
        let masks = [0xff0000, 0xff00, 0xff];
        // Two pixels in B, G, R, X order, and 4 bytes of padding per row.
        let data = [1, 2, 3, 0, 10, 20, 30, 0, 9, 9, 9, 9];
        assert_eq!(rgba_from_ximage(&data, 2, 1, 12, masks), Some(vec![3, 2, 1, 255, 30, 20, 10, 255]));
        assert_eq!(rgba_from_ximage(&data, 2, 2, 12, masks), None, "too little data for two rows");
        // 10 bits per channel: full red.
        let deep = 0x3ff0_0000u32.to_le_bytes();
        assert_eq!(rgba_from_ximage(&deep, 1, 1, 4, [0x3ff0_0000, 0xffc00, 0x3ff]), Some(vec![255, 0, 0, 255]));
    }

    #[test]
    fn test_redraws_wait_for_the_next_frame() {
        let frame = frame_time(60);
        assert!(frame > Duration::from_millis(16) && frame < Duration::from_millis(17));
        assert!(frame_time(144) < Duration::from_millis(7));
        assert_eq!(frame_time(0), frame, "unknown rate");
        assert_eq!(pace(Some(Duration::ZERO), frame), Some(frame), "an animation must not spin");
        assert_eq!(pace(Some(Duration::from_secs(2)), frame), Some(Duration::from_secs(2)));
        assert_eq!(pace(None, frame), None, "still: no redraws");
    }
}
