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

pub struct MockCapture {
    width: u32,
    height: u32,
    frame_count: u64,
    static_frame: Arc<Vec<u8>>,
}

impl MockCapture {
    pub fn new() -> Self {
        let width = 1920;
        let height = 1080;
        let mut data = vec![0u8; (width * height * 4) as usize];
        for chunk in data.chunks_exact_mut(4) {
            chunk[0] = 64;  // B
            chunk[1] = 64;  // G
            chunk[2] = 64;  // R
            chunk[3] = 255; // A
        }
        Self {
            width,
            height,
            frame_count: 0,
            static_frame: Arc::new(data),
        }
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
        self.frame_count += 1;

        Ok(Frame::Raw {
            width: self.width,
            height: self.height,
            stride: self.width * 4,
            data: Arc::clone(&self.static_frame),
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
