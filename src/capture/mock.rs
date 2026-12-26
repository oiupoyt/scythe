use super::target::{Capturing, Crop, Label, Rect, Target, region_label};
use super::{Frame, FrameSource};
use std::time::Duration;

use std::sync::Arc;

/// The colour bars the mock draws, left to right, as (R, G, B).
pub const MOCK_BARS: [(u8, u8, u8); 8] = [
    (235, 235, 235),
    (235, 235, 16),
    (16, 235, 235),
    (16, 235, 16),
    (235, 16, 235),
    (235, 16, 16),
    (16, 16, 235),
    (16, 16, 16),
];

/// Frames the mock cycles through. Each is a separate buffer, so the
/// recorder converts every one, as it does for a real screen.
const MOCK_FRAMES: usize = 4;

/// The size of the mock screen.
const SCREEN: (u32, u32) = (1920, 1080);

/// Sizes a mock window goes through, about two seconds each, as if the user
/// resized it.
const WINDOW_SIZES: [(u32, u32); 2] = [(1280, 720), (901, 701)];
const FRAMES_PER_SIZE: u64 = 120;

/// Pictures of one size, drawn once.
type Pictures = Vec<Arc<Vec<u8>>>;

pub struct MockCapture {
    frame_count: u64,
    /// Frames of each size it goes through.
    sizes: Vec<((u32, u32), Pictures)>,
    capturing: Capturing,
}

impl MockCapture {
    pub fn new() -> Self {
        Self::for_target(&Target::Screen { output: String::new() })
    }

    /// A mock of what the config asks to capture. A window changes size now
    /// and then; a region is a crop of the screen, as on Wayland.
    pub fn for_target(target: &Target) -> Self {
        let screen = Rect::sized(SCREEN.0, SCREEN.1);
        let (sizes, capturing): (&[(u32, u32)], Capturing) = match target {
            Target::Screen { .. } => (&[SCREEN], Capturing { label: Label::new("Mock"), ..Capturing::default() }),
            Target::Window { .. } => {
                (&WINDOW_SIZES, Capturing { label: Label::new("Mock window"), resizes: true, ..Capturing::default() })
            }
            Target::Region(region) => {
                let label = match region.intersect(&screen) {
                    Some(inside) => region_label(region, &inside.even()),
                    None => "Mock (the region is not on the screen)".to_string(),
                };
                (&[SCREEN], Capturing { label: Label::new(label), crop: Some(Crop { region: *region, screen }), ..Capturing::default() })
            }
        };
        let sizes = sizes
            .iter()
            .map(|&(width, height)| ((width, height), (0..MOCK_FRAMES).map(|step| Arc::new(Self::draw(width, height, step))).collect()))
            .collect();
        Self { frame_count: 0, sizes, capturing }
    }

    /// Colour bars across the top half; below them a white block that
    /// moves one place to the right each frame.
    fn draw(width: u32, height: u32, step: usize) -> Vec<u8> {
        let (w, h) = (width as usize, height as usize);
        let mut data = vec![0u8; w * h * 4];
        let bar_w = w / MOCK_BARS.len();
        let block_w = w / MOCK_FRAMES;
        for (i, px) in data.chunks_exact_mut(4).enumerate() {
            let (x, y) = (i % w, i / w);
            let (r, g, b) = if y < h / 2 {
                MOCK_BARS[(x / bar_w).min(MOCK_BARS.len() - 1)]
            } else if x / block_w == step && y > h * 5 / 8 && y < h * 7 / 8 {
                (235, 235, 235)
            } else {
                (64, 64, 64)
            };
            px.copy_from_slice(&[b, g, r, 255]);
        }
        data
    }
}

impl Default for MockCapture {
    fn default() -> Self {
        Self::new()
    }
}

impl FrameSource for MockCapture {
    fn next_frame(&mut self) -> Result<Frame, Box<dyn std::error::Error + Send + Sync>> {
        std::thread::sleep(Duration::from_millis(16)); // ~60fps
        let ((width, height), frames) = &self.sizes[(self.frame_count / FRAMES_PER_SIZE) as usize % self.sizes.len()];
        let data = Arc::clone(&frames[self.frame_count as usize % MOCK_FRAMES]);
        self.frame_count += 1;
        Ok(Frame::Raw { width: *width, height: *height, stride: width * 4, data })
    }

    fn capturing(&self) -> Capturing {
        self.capturing.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn raw(frame: Frame) -> (u32, std::sync::Arc<Vec<u8>>) {
        match frame {
            Frame::Raw { stride, data, .. } => (stride, data),
            _ => panic!("mock capture produced a non-raw frame"),
        }
    }

    /// The mock handed out one grey buffer forever. The recorder skips the
    /// colour conversion for a buffer it has already encoded, so mock runs
    /// never measured the per-frame path a real screen takes.
    #[test]
    fn test_consecutive_mock_frames_are_new_buffers() {
        let mut mock = MockCapture::new();
        let (_, a) = raw(mock.next_frame().unwrap());
        let (_, b) = raw(mock.next_frame().unwrap());
        assert!(!std::sync::Arc::ptr_eq(&a, &b), "two frames in a row share one buffer");
        assert_ne!(a.as_slice(), b.as_slice(), "two frames in a row have the same picture");
    }

    /// Colour bars, so a recording can be checked for colour accuracy.
    #[test]
    fn test_mock_frames_carry_colour_bars() {
        let mut mock = MockCapture::new();
        let (stride, data) = raw(mock.next_frame().unwrap());
        let px = |x: usize, y: usize| {
            let i = y * stride as usize + x * 4;
            (data[i + 2], data[i + 1], data[i]) // stored as B, G, R, X
        };
        // Bars across the top half, left to right.
        let bar_w = 1920 / MOCK_BARS.len();
        for (i, expected) in MOCK_BARS.iter().enumerate() {
            assert_eq!(px(i * bar_w + bar_w / 2, 200), *expected, "bar {} has the wrong colour", i);
        }
    }

    fn size(frame: &Frame) -> (u32, u32) {
        match frame {
            Frame::Raw { width, height, .. } => (*width, *height),
            _ => panic!("mock capture produced a non-raw frame"),
        }
    }

    /// A mock window is resized now and then, so the daemon's handling of
    /// that can be checked end to end.
    #[test]
    fn test_a_mock_window_changes_size() {
        let mut mock = MockCapture::for_target(&Target::Window { id: None });
        assert!(mock.capturing().resizes);
        let first = size(&mock.next_frame().unwrap());
        mock.frame_count = FRAMES_PER_SIZE;
        assert_ne!(size(&mock.next_frame().unwrap()), first);
    }

    #[test]
    fn test_a_mock_region_is_a_crop_of_the_screen() {
        let mut mock = MockCapture::for_target(&Target::Region(Rect::new(240, 0, 480, 270)));
        assert_eq!(size(&mock.next_frame().unwrap()), SCREEN);
        let capturing = mock.capturing();
        assert_eq!(capturing.crop.unwrap().region, Rect::new(240, 0, 480, 270));
        assert_eq!(capturing.label.get(), "Region 480x270");
    }
}
