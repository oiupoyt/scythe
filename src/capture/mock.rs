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

pub struct MockCapture {
    width: u32,
    height: u32,
    frame_count: u64,
    frames: Vec<Arc<Vec<u8>>>,
}

impl MockCapture {
    pub fn new() -> Self {
        let (width, height) = (1920, 1080);
        let frames = (0..MOCK_FRAMES).map(|step| Arc::new(Self::draw(width, height, step))).collect();
        Self { width, height, frame_count: 0, frames }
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
        let data = Arc::clone(&self.frames[self.frame_count as usize % MOCK_FRAMES]);
        self.frame_count += 1;

        Ok(Frame::Raw {
            width: self.width,
            height: self.height,
            stride: self.width * 4,
            data,
        })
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
}
