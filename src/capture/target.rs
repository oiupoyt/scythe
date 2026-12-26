//! What is captured: a screen, a window or a region of the desktop, and how
//! each captured frame is placed in the encoded picture.

use crate::config::ScytheConfig;
use std::sync::{Arc, Mutex};

/// A rectangle in pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

impl Rect {
    pub fn new(x: i32, y: i32, width: u32, height: u32) -> Self {
        Self { x, y, width, height }
    }

    /// A rectangle of this size at the origin.
    pub fn sized(width: u32, height: u32) -> Self {
        Self::new(0, 0, width, height)
    }

    pub fn right(&self) -> i64 {
        self.x as i64 + self.width as i64
    }

    pub fn bottom(&self) -> i64 {
        self.y as i64 + self.height as i64
    }

    pub fn is_empty(&self) -> bool {
        self.width == 0 || self.height == 0
    }

    pub fn area(&self) -> u64 {
        self.width as u64 * self.height as u64
    }

    /// The part both rectangles cover. None if they do not meet.
    pub fn intersect(&self, other: &Rect) -> Option<Rect> {
        let (x, y) = (self.x.max(other.x), self.y.max(other.y));
        let (right, bottom) = (self.right().min(other.right()), self.bottom().min(other.bottom()));
        (right > x as i64 && bottom > y as i64).then(|| Rect::new(x, y, (right - x as i64) as u32, (bottom - y as i64) as u32))
    }

    pub fn contains(&self, other: &Rect) -> bool {
        other.x >= self.x && other.y >= self.y && other.right() <= self.right() && other.bottom() <= self.bottom()
    }

    /// Shrunk to even sizes, the right and bottom edge moving in. Encoders
    /// that store colour once per 2x2 pixels take nothing else.
    pub fn even(&self) -> Rect {
        Rect { width: even(self.width), height: even(self.height), ..*self }
    }
}

/// The largest even number not above `n`. A single pixel stays one: there is
/// nothing smaller to give.
pub fn even(n: u32) -> u32 {
    if n >= 2 { n & !1 } else { n }
}

/// Which part of a frame is encoded, and where it goes in the encoded
/// picture (the canvas). Whatever of the canvas `place` leaves free is black.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct View {
    /// Inside the frame.
    pub area: Rect,
    /// Inside the canvas.
    pub place: Rect,
}

impl View {
    /// All of a frame, on a canvas of its own size less an odd last row or
    /// column.
    pub fn whole(width: u32, height: u32) -> Self {
        let area = Rect::sized(width, height).even();
        Self { area, place: area }
    }

    /// Whether the picture is scaled, cropped or letterboxed at all.
    pub fn is_whole(&self, frame: (u32, u32), canvas: (u32, u32)) -> bool {
        self.area == Rect::sized(frame.0, frame.1) && self.place == Rect::sized(canvas.0, canvas.1)
    }
}

/// The smallest side the hardware encoders take: AMD's refuses under 128
/// pixels, NVIDIA's under 145.
pub const MIN_SIDE: u32 = 160;
/// The largest side most H.264 encoders take.
pub const MAX_SIDE: u32 = 4096;

/// A size the encoders take, as close to `size` as there is, with the same
/// shape: a tiny region is scaled up, a huge screen down.
pub fn encodable((width, height): (u32, u32)) -> (u32, u32) {
    let (w, h) = (width.max(1) as u64, height.max(1) as u64);
    let (min, max) = (MIN_SIDE as u64, MAX_SIDE as u64);
    let (w, h) = if w < min || h < min {
        if w < h { (min, (h * min).div_ceil(w)) } else { ((w * min).div_ceil(h), min) }
    } else {
        (w, h)
    };
    let (w, h) = if w > max || h > max {
        if w > h { (max, (h * max / w).max(min)) } else { ((w * max / h).max(min), max) }
    } else {
        (w, h)
    };
    (even(w.min(max) as u32), even(h.min(max) as u32))
}

/// Where a picture of one size goes on a canvas of another: as large as fits
/// without changing its shape, in the middle. Edges fall on even pixels.
pub fn fit((width, height): (u32, u32), (canvas_w, canvas_h): (u32, u32)) -> Rect {
    if width == 0 || height == 0 {
        return Rect::sized(canvas_w, canvas_h);
    }
    let (w, h, cw, ch) = (width as u64, height as u64, canvas_w as u64, canvas_h as u64);
    // Compared without division, so equal shapes fill the canvas exactly.
    let (pw, ph) = if w * ch >= h * cw { (cw, (h * cw + w / 2) / w) } else { ((w * ch + h / 2) / h, ch) };
    let (pw, ph) = (even(pw.clamp(1, cw) as u32), even(ph.clamp(1, ch) as u32));
    // Rounded down to even, so the half-size colour planes line up.
    let x = (((canvas_w - pw) / 2) & !1) as i32;
    let y = (((canvas_h - ph) / 2) & !1) as i32;
    Rect::new(x, y, pw, ph)
}

/// The size a window is encoded at, for as long as it is captured.
///
/// A recording keeps one resolution from start to end, whatever happens to
/// the window: players and editors handle a change badly, and opening a new
/// encoder would mean a new file and a gap for every pixel of a drag. Every
/// frame is scaled to fit this canvas and letterboxed.
///
/// The window's own size keeps its pixels as they are. A window under half
/// the screen in both directions gets the screen's size instead: one that
/// starts small and is maximised later would otherwise be shrunk to a
/// thumbnail, and scaling a small one up loses nothing.
pub fn window_canvas(window: (u32, u32), screen: Option<(u32, u32)>) -> (u32, u32) {
    let size = match screen {
        Some((sw, sh)) if window.0 * 2 < sw && window.1 * 2 < sh => (sw, sh),
        _ => window,
    };
    (even(size.0.max(2)), even(size.1.max(2)))
}

/// How captured frames become the encoded picture.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Framing {
    /// Frames of one size, of which `area` is encoded at its own size. A
    /// frame of another size means the screen's mode changed.
    Fixed { frame: (u32, u32), area: Rect, canvas: (u32, u32) },
    /// A region of the desktop, found anew in every frame: the screen it is
    /// cut from can move, as when a lost screencast comes back on another
    /// monitor. A region of another size is fitted into the canvas.
    Region { region: Rect, screen: Shared<Rect>, canvas: (u32, u32) },
    /// Frames of any size, each fitted into the canvas.
    Fit { canvas: (u32, u32) },
}

impl Framing {
    /// For a source that says what it captures, given its first frame.
    pub fn new(first: (u32, u32), capturing: &Capturing) -> Self {
        if capturing.resizes {
            return Framing::Fit { canvas: encodable(window_canvas(first, capturing.screen)) };
        }
        let whole = Rect::sized(first.0, first.1);
        if let Some(crop) = capturing.crop
            && let Some(area) = region_in_frame(&crop.region, &crop.screen, first)
        {
            let screen = capturing.screen_now.clone().filter(|_| false).unwrap_or_else(|| Shared::new(crop.screen));
            return Framing::Region { region: crop.region, screen, canvas: encodable((area.width, area.height)) };
        }
        let area = whole.even();
        Framing::Fixed { frame: first, area, canvas: encodable((area.width, area.height)) }
    }

    /// The size of the encoded picture.
    pub fn canvas(&self) -> (u32, u32) {
        match self {
            Framing::Fixed { canvas, .. } | Framing::Region { canvas, .. } | Framing::Fit { canvas } => *canvas,
        }
    }

    /// How to encode a frame of this size. None if this framing cannot take
    /// it, and capture has to start over.
    pub fn view(&self, frame: (u32, u32)) -> Option<View> {
        match self {
            Framing::Fixed { frame: expected, area, canvas } => {
                (frame == *expected).then(|| View { area: *area, place: fit((area.width, area.height), *canvas) })
            }
            // Not on the screen any more: only a new capture can say what to show.
            Framing::Region { region, screen, canvas } => region_in_frame(region, &screen.get(), frame)
                .map(|area| View { area, place: fit((area.width, area.height), *canvas) }),
            Framing::Fit { canvas } => {
                (frame.0 > 0 && frame.1 > 0).then(|| View { area: Rect::sized(frame.0, frame.1), place: fit(frame, *canvas) })
            }
        }
    }
}

/// What a capture source shows, for people and for the framing.
#[derive(Debug, Clone, Default)]
pub struct Capturing {
    /// For people: "eDP-1", "Firefox", "Region 800x600". It changes when a
    /// captured window closes.
    pub label: Label,
    /// Only this part of each frame is wanted.
    pub crop: Option<Crop>,
    /// Frames change size as the source does (a window being resized).
    pub resizes: bool,
    /// The size of the screen a resizing source is on, where known. It
    /// decides the canvas together with the first frame.
    pub screen: Option<(u32, u32)>,
    /// Where the screen of a crop lies now. The source moves it when it
    /// shares another screen than at the start.
    pub screen_now: Option<Shared<Rect>>,
}

/// A value the source keeps up to date and the daemon reads.
#[derive(Debug, Clone, Default)]
pub struct Shared<T>(Arc<Mutex<T>>);

impl<T: Clone> Shared<T> {
    pub fn new(value: T) -> Self {
        Self(Arc::new(Mutex::new(value)))
    }

    pub fn set(&self, value: T) {
        *self.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = value;
    }

    pub fn get(&self) -> T {
        self.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone()
    }
}

/// The same cell, not the same value.
impl<T> PartialEq for Shared<T> {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl<T> Eq for Shared<T> {}

/// A region of the desktop, and where the captured screen lies on it, in
/// the same units. Frames may have more pixels than these units on a scaled
/// desktop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Crop {
    pub region: Rect,
    pub screen: Rect,
}

/// A text the source keeps up to date, and the daemon shows.
#[derive(Debug, Clone, Default)]
pub struct Label(Arc<Mutex<String>>);

impl Label {
    pub fn new(text: impl Into<String>) -> Self {
        Self(Arc::new(Mutex::new(text.into())))
    }

    pub fn set(&self, text: impl Into<String>) {
        if let Ok(mut label) = self.0.lock() {
            *label = text.into();
        }
    }

    pub fn get(&self) -> String {
        self.0.lock().map(|label| label.clone()).unwrap_or_default()
    }
}

/// What the config asks to capture.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    /// An output by name. Empty for the one in use.
    Screen { output: String },
    /// On X11 a window by id, None for the focused one. On Wayland the
    /// portal asks.
    Window { id: Option<u32> },
    /// Part of the desktop.
    Region(Rect),
}

impl Target {
    pub fn from_config(config: &ScytheConfig) -> Self {
        let screen = || Target::Screen { output: config.capture_screen.trim().to_string() };
        match config.capture_target.trim().to_ascii_lowercase().as_str() {
            "window" => Target::Window { id: parse_window_id(&config.capture_window) },
            "region" => match config.capture_region {
                Some([x, y, w, h]) if w > 0 && h > 0 => Target::Region(Rect::new(x, y, w as u32, h as u32)),
                // A region nobody drew yet is the screen.
                _ => screen(),
            },
            _ => screen(),
        }
    }
}

/// An X11 window id as the overlay writes it: "0x3a00007". Decimal works too.
pub fn parse_window_id(text: &str) -> Option<u32> {
    let text = text.trim();
    match text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")) {
        Some(hex) => u32::from_str_radix(hex, 16).ok(),
        None => text.parse().ok(),
    }
    .filter(|&id| id != 0)
}

pub fn format_window_id(id: u32) -> String {
    format!("0x{:x}", id)
}

/// A screen, for the overlay's picker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Monitor {
    pub name: String,
    /// On the desktop.
    pub rect: Rect,
    pub primary: bool,
}

/// A window, for the overlay's picker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowInfo {
    /// As `capture_window` takes it.
    pub id: u32,
    pub title: String,
    /// On the desktop.
    pub rect: Rect,
}

/// The screen named in the config, else the primary one, else the first.
pub fn pick_monitor<'a>(monitors: &'a [Monitor], name: &str) -> Option<&'a Monitor> {
    let name = name.trim();
    monitors
        .iter()
        .find(|monitor| !name.is_empty() && monitor.name == name)
        .or_else(|| monitors.iter().find(|monitor| monitor.primary))
        .or_else(|| monitors.first())
}

/// The screen that holds most of a region.
pub fn monitor_for<'a>(monitors: &'a [Monitor], region: &Rect) -> Option<&'a Monitor> {
    monitors
        .iter()
        .filter_map(|monitor| monitor.rect.intersect(region).map(|common| (common.area(), monitor)))
        .max_by_key(|(area, _)| *area)
        .map(|(_, monitor)| monitor)
}

/// The part of a region that a captured screen shows, in the frame's pixels.
///
/// `screen` is where the screen lies on the desktop, in the units the region
/// is in, and `frame` the size of its frames: with a scaled desktop the two
/// differ. A region across the screen's edge keeps the part on it. None if
/// nothing of it is on the screen.
pub fn region_in_frame(region: &Rect, screen: &Rect, frame: (u32, u32)) -> Option<Rect> {
    let common = region.intersect(screen)?;
    if screen.is_empty() {
        return None;
    }
    let scale = |value: i64, from: u32, to: u32| (value * to as i64 + from as i64 / 2) / from as i64;
    let left = scale(common.x as i64 - screen.x as i64, screen.width, frame.0);
    let top = scale(common.y as i64 - screen.y as i64, screen.height, frame.1);
    let right = scale(common.right() - screen.x as i64, screen.width, frame.0).min(frame.0 as i64);
    let bottom = scale(common.bottom() - screen.y as i64, screen.height, frame.1).min(frame.1 as i64);
    let rect = Rect::new(left as i32, top as i32, (right - left).max(0) as u32, (bottom - top).max(0) as u32).even();
    (!rect.is_empty()).then_some(rect)
}

/// The label for a region, saying when only part of it could be had.
pub fn region_label(asked: &Rect, got: &Rect) -> String {
    if (asked.width, asked.height) == (got.width, got.height) || (even(asked.width), even(asked.height)) == (got.width, got.height) {
        format!("Region {}x{}", got.width, got.height)
    } else {
        format!("Region {}x{} (cut to {}x{} at the screen edge)", asked.width, asked.height, got.width, got.height)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_odd_sizes_lose_their_last_row_and_column() {
        assert_eq!(View::whole(1921, 1081).area, Rect::sized(1920, 1080));
        assert_eq!(View::whole(1920, 1080), View { area: Rect::sized(1920, 1080), place: Rect::sized(1920, 1080) });
        assert_eq!(Rect::new(3, 5, 801, 599).even(), Rect::new(3, 5, 800, 598));
    }

    #[test]
    fn test_a_picture_of_the_same_shape_fills_the_canvas() {
        assert_eq!(fit((1920, 1080), (1280, 720)), Rect::sized(1280, 720));
        assert_eq!(fit((1280, 720), (1280, 720)), Rect::sized(1280, 720));
    }

    /// A window made narrower keeps its shape, with bars left and right.
    #[test]
    fn test_another_shape_is_letterboxed_in_the_middle() {
        assert_eq!(fit((640, 720), (1280, 720)), Rect::new(320, 0, 640, 720));
        assert_eq!(fit((1280, 360), (1280, 720)), Rect::new(0, 180, 1280, 360));
        // Odd results land on even pixels and stay inside.
        let placed = fit((333, 777), (1280, 720));
        assert!(Rect::sized(1280, 720).contains(&placed));
        assert_eq!((placed.x % 2, placed.y % 2, placed.width % 2, placed.height % 2), (0, 0, 0, 0));
    }

    /// A window opened small and maximised later was a thumbnail in the
    /// middle of the recording.
    #[test]
    fn test_a_small_window_is_recorded_at_the_screens_size() {
        assert_eq!(window_canvas((400, 300), Some((1920, 1080))), (1920, 1080));
        assert_eq!(window_canvas((1201, 801), Some((1920, 1080))), (1200, 800));
        assert_eq!(window_canvas((400, 900), Some((1920, 1080))), (400, 900), "only one side is small");
        assert_eq!(window_canvas((401, 301), None), (400, 300));
    }

    /// Resizing a window replaced the whole daemon, once per pixel of the drag.
    #[test]
    fn test_a_window_keeps_its_canvas_while_resized() {
        let window = Capturing { resizes: true, screen: Some((1920, 1080)), ..Capturing::default() };
        let framing = Framing::new((1280, 720), &window);
        assert_eq!(framing.canvas(), (1280, 720));
        let small = Framing::new((300, 200), &window);
        assert_eq!(small.canvas(), (1920, 1080), "a small window was not given room to grow");
        for size in [(1280, 720), (1000, 720), (1913, 1077), (2, 2)] {
            let view = framing.view(size).expect("a resized window needed a new encoder");
            assert_eq!(view.area, Rect::sized(size.0, size.1));
            assert!(Rect::sized(1280, 720).contains(&view.place));
        }
    }

    #[test]
    fn test_a_screen_of_another_size_needs_a_new_capture() {
        let framing = Framing::new((1920, 1080), &Capturing::default());
        assert_eq!(framing.view((1920, 1080)), Some(View::whole(1920, 1080)));
        assert_eq!(framing.view((2560, 1440)), None);
    }

    #[test]
    fn test_a_crop_is_encoded_at_its_own_even_size() {
        let region = Capturing { crop: Some(Crop { region: Rect::new(100, 50, 801, 601), screen: Rect::sized(1920, 1080) }), ..Capturing::default() };
        let framing = Framing::new((1920, 1080), &region);
        assert_eq!(framing.canvas(), (800, 600));
        assert_eq!(framing.view((1920, 1080)), Some(View { area: Rect::new(100, 50, 800, 600), place: Rect::sized(800, 600) }));
        // A screen on the right of another, with twice the pixels.
        let scaled = Capturing { crop: Some(Crop { region: Rect::new(2020, 100, 400, 300), screen: Rect::new(1920, 0, 1920, 1080) }), ..Capturing::default() };
        assert_eq!(Framing::new((3840, 2160), &scaled).view((3840, 2160)).unwrap().area, Rect::new(200, 200, 800, 600));
    }

    /// Never read outside the frame, even when asked to.
    #[test]
    fn test_a_crop_past_the_frame_keeps_what_is_inside() {
        let screen = Rect::sized(1920, 1080);
        let region = Capturing { crop: Some(Crop { region: Rect::new(1800, 1000, 400, 400), screen }), ..Capturing::default() };
        let view = Framing::new((1920, 1080), &region).view((1920, 1080)).unwrap();
        assert_eq!(view.area, Rect::new(1800, 1000, 120, 80));
        let outside = Capturing { crop: Some(Crop { region: Rect::new(5000, 0, 10, 10), screen }), ..Capturing::default() };
        assert_eq!(Framing::new((1920, 1080), &outside).canvas(), (1920, 1080), "nothing to crop: the whole screen");
    }

    /// A small region stopped the daemon: AMD's encoder takes nothing under
    /// 128 pixels.
    #[test]
    fn test_sizes_the_encoders_refuse_are_scaled_to_ones_they_take() {
        assert_eq!(encodable((1920, 1080)), (1920, 1080));
        assert_eq!(encodable((80, 80)), (160, 160));
        assert_eq!(encodable((300, 100)), (480, 160));
        assert_eq!(encodable((5120, 1440)), (4096, 1152));
        assert_eq!(encodable((7680, 4320)), (4096, 2304));
        assert_eq!(encodable((5000, 40)), (4096, 160), "a strip that fits no way keeps both limits");
        let tiny = Capturing { crop: Some(Crop { region: Rect::new(10, 10, 80, 80), screen: Rect::sized(1920, 1080) }), ..Capturing::default() };
        let framing = Framing::new((1920, 1080), &tiny);
        assert_eq!(framing.canvas(), (160, 160));
        assert_eq!(framing.view((1920, 1080)), Some(View { area: Rect::new(10, 10, 80, 80), place: Rect::sized(160, 160) }));
    }

    /// A screencast that came back on another monitor went on cutting the
    /// region where it was on the old one.
    #[test]
    fn test_a_region_follows_its_screen_when_the_screen_moves() {
        let screen = Shared::new(Rect::new(1920, 0, 1920, 1080));
        let region = Rect::new(2020, 100, 400, 300);
        let capturing = Capturing {
            crop: Some(Crop { region, screen: screen.get() }),
            screen_now: Some(screen.clone()),
            ..Capturing::default()
        };
        let framing = Framing::new((1920, 1080), &capturing);
        assert_eq!(framing.view((1920, 1080)).unwrap().area, Rect::new(100, 100, 400, 300));
        // The same region, now on a larger screen further left.
        screen.set(Rect::new(1820, 0, 2560, 1440));
        let moved = framing.view((2560, 1440)).expect("a screen of another size ended the capture");
        assert_eq!(moved.area, Rect::new(200, 100, 400, 300));
        assert_eq!(moved.place, Rect::sized(400, 300));
        // A screen the region is not on: capture has to start over.
        screen.set(Rect::sized(1920, 1080));
        assert_eq!(framing.view((1920, 1080)), None);
    }

    /// Part of the region on the new screen: what there is, kept in shape.
    #[test]
    fn test_a_region_cut_by_the_new_screen_is_fitted_into_the_canvas() {
        let screen = Shared::new(Rect::sized(1920, 1080));
        let region = Rect::new(1520, 100, 400, 300);
        let capturing = Capturing { crop: Some(Crop { region, screen: screen.get() }), screen_now: Some(screen.clone()), ..Capturing::default() };
        let framing = Framing::new((1920, 1080), &capturing);
        screen.set(Rect::sized(1720, 1080));
        let view = framing.view((1720, 1080)).unwrap();
        assert_eq!(view.area, Rect::new(1520, 100, 200, 300));
        assert_eq!(view.place, Rect::new(100, 0, 200, 300));
    }

    #[test]
    fn test_a_region_is_found_in_a_scaled_screen() {
        // A 1920x1080 desktop area shown by a screen with 2x scaling.
        let screen = Rect::new(1920, 0, 1920, 1080);
        let region = Rect::new(2020, 100, 400, 300);
        assert_eq!(region_in_frame(&region, &screen, (3840, 2160)), Some(Rect::new(200, 200, 800, 600)));
        assert_eq!(region_in_frame(&region, &screen, (1920, 1080)), Some(Rect::new(100, 100, 400, 300)));
    }

    #[test]
    fn test_a_region_across_the_screen_edge_keeps_the_part_on_it() {
        let screen = Rect::sized(1920, 1080);
        assert_eq!(region_in_frame(&Rect::new(1800, -50, 400, 200), &screen, (1920, 1080)), Some(Rect::new(1800, 0, 120, 150)));
        assert_eq!(region_in_frame(&Rect::new(-500, 0, 100, 100), &screen, (1920, 1080)), None);
        let label = region_label(&Rect::new(1800, -50, 400, 200), &Rect::new(1800, 0, 120, 150));
        assert!(label.contains("cut to 120x150"), "{}", label);
        assert_eq!(region_label(&Rect::new(0, 0, 801, 600), &Rect::new(0, 0, 800, 600)), "Region 800x600");
    }

    #[test]
    fn test_the_named_screen_is_picked_else_the_primary() {
        let monitors = [
            Monitor { name: "HDMI-1".into(), rect: Rect::new(1920, 0, 2560, 1440), primary: false },
            Monitor { name: "eDP-1".into(), rect: Rect::sized(1920, 1080), primary: true },
        ];
        assert_eq!(pick_monitor(&monitors, "HDMI-1").unwrap().name, "HDMI-1");
        assert_eq!(pick_monitor(&monitors, "").unwrap().name, "eDP-1");
        assert_eq!(pick_monitor(&monitors, "DP-9").unwrap().name, "eDP-1", "a screen that is gone");
        assert_eq!(monitor_for(&monitors, &Rect::new(1800, 0, 400, 100)).unwrap().name, "HDMI-1");
    }

    #[test]
    fn test_the_config_says_what_to_capture() {
        let config = |target: &str| ScytheConfig { capture_target: target.into(), ..ScytheConfig::default() };
        assert_eq!(Target::from_config(&ScytheConfig::default()), Target::Screen { output: String::new() });
        assert_eq!(
            Target::from_config(&ScytheConfig { capture_screen: "DP-2".into(), ..config("screen") }),
            Target::Screen { output: "DP-2".into() }
        );
        assert_eq!(
            Target::from_config(&ScytheConfig { capture_window: "0x3a00007".into(), ..config("window") }),
            Target::Window { id: Some(0x3a00007) }
        );
        assert_eq!(Target::from_config(&config("window")), Target::Window { id: None });
        assert_eq!(
            Target::from_config(&ScytheConfig { capture_region: Some([10, 20, 800, 600]), ..config("region") }),
            Target::Region(Rect::new(10, 20, 800, 600))
        );
        assert_eq!(Target::from_config(&config("region")), Target::Screen { output: String::new() }, "no region drawn yet");
        assert_eq!(Target::from_config(&ScytheConfig { capture_region: Some([0, 0, 0, 5]), ..config("region") }), Target::Screen { output: String::new() });
    }

    #[test]
    fn test_window_ids_read_back() {
        assert_eq!(parse_window_id(&format_window_id(0x3a00007)), Some(0x3a00007));
        assert_eq!(parse_window_id("60817415"), Some(60817415));
        assert_eq!(parse_window_id(""), None);
        assert_eq!(parse_window_id("0x0"), None);
        assert_eq!(parse_window_id("firefox"), None);
    }

    #[test]
    fn test_a_label_is_seen_where_it_was_shared() {
        let label = Label::new("Firefox");
        let shown = label.clone();
        label.set("Firefox (closed)");
        assert_eq!(shown.get(), "Firefox (closed)");
    }
}
