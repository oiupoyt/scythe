//! Encoding video and audio with FFmpeg.

mod audio;
mod choice;
#[cfg(target_os = "linux")]
mod dmabuf;
mod ffi;
#[cfg(target_os = "linux")]
mod gpu;
mod memory;
#[cfg(target_os = "linux")]
mod vaapi;

pub use audio::AudioEncoder;
pub use choice::VideoEncoder;
pub use ffi::error_text;

use crate::capture::target::{Rect, View};
use crate::config::ScytheConfig;
use ffi::{Codec, range};
use ffmpeg_next::ffi::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VideoCodec {
    H264,
    Hevc,
    Av1,
}

impl VideoCodec {
    /// As written in the config. Anything unknown is H.264, which every
    /// player and GPU handles.
    pub fn from_name(name: &str) -> Self {
        match name.to_lowercase().as_str() {
            "hevc" | "h265" => Self::Hevc,
            "av1" => Self::Av1,
            _ => Self::H264,
        }
    }
}

/// Whose encoder it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Maker {
    #[cfg(target_os = "linux")]
    Vaapi,
    Nvidia,
    #[cfg_attr(not(target_os = "windows"), allow(dead_code))]
    Amd,
    #[cfg_attr(not(target_os = "windows"), allow(dead_code))]
    Intel,
    Software,
}

/// How to encode video.
#[derive(Debug, Clone)]
pub struct VideoOptions {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub bitrate_kbps: u32,
    pub codec: VideoCodec,
    pub constant_bitrate: bool,
    pub full_range: bool,
    pub low_power: bool,
}

impl VideoOptions {
    pub fn from_config(config: &ScytheConfig, (width, height): (u32, u32)) -> Self {
        Self {
            width,
            height,
            fps: config.fps.clamp(crate::config::MIN_FPS, crate::config::MAX_FPS),
            bitrate_kbps: if config.replay_enabled { config.replay_bitrate_kbps } else { config.record_bitrate_kbps },
            codec: VideoCodec::from_name(&config.video_codec),
            constant_bitrate: config.video_quality_mode.eq_ignore_ascii_case("cbr"),
            full_range: config.color_range.eq_ignore_ascii_case("full"),
            low_power: config.record_low_power,
        }
    }
}

/// Sets what is the same for every video encoder.
fn configure(codec: &mut Codec, options: &VideoOptions) {
    let context = codec.get();
    let fps = options.fps as i32;
    context.width = options.width as i32;
    context.height = options.height as i32;
    context.time_base = AVRational { num: 1, den: fps };
    context.framerate = AVRational { num: fps, den: 1 };
    context.gop_size = fps; // A keyframe every second
    context.max_b_frames = 0;

    // Variable bitrate may go to twice the rate for a while.
    let rate = options.bitrate_kbps as i64 * 1000;
    let peak = if options.constant_bitrate { rate } else { rate * 2 };
    context.bit_rate = rate;
    context.rc_max_rate = peak;
    context.rc_buffer_size = peak.min(i32::MAX as i64) as i32;
    context.qmin = 1;
    context.qmax = 32;
    context.profile = match context.codec_id {
        AVCodecID::AV_CODEC_ID_HEVC => FF_PROFILE_HEVC_MAIN,
        AVCodecID::AV_CODEC_ID_H264 => FF_PROFILE_H264_HIGH,
        _ => FF_PROFILE_UNKNOWN,
    };
    context.flags |= AV_CODEC_FLAG_GLOBAL_HEADER as i32;

    context.colorspace = AVColorSpace::AVCOL_SPC_BT709;
    context.color_primaries = AVColorPrimaries::AVCOL_PRI_BT709;
    context.color_trc = AVColorTransferCharacteristic::AVCOL_TRC_BT709;
    context.color_range = range(options.full_range);
}

/// Where the pixels of a captured BGRA image are.
#[derive(Debug, Clone, Copy)]
struct Layout {
    width: u32,
    height: u32,
    stride: usize,
    /// Bytes from the first pixel to the end of the memory.
    len: usize,
}

impl Layout {
    /// Checks that the part of this image a view names can be read without
    /// leaving its memory, and that its place is on a canvas of this size.
    fn check(self, view: &View, (width, height): (u32, u32)) -> Result<(), String> {
        let area = view.area;
        if area.is_empty() || !Rect::sized(self.width, self.height).contains(&area) {
            return Err(format!("a {}x{} frame has no {}x{} at {},{}", self.width, self.height, area.width, area.height, area.x, area.y));
        }
        if view.place.is_empty() || !Rect::sized(width, height).contains(&view.place) {
            return Err(format!("the picture does not fit the {}x{} the encoder was built for", width, height));
        }
        let row = area.right() as usize * 4;
        if self.stride < row {
            return Err(format!("frame stride {} is shorter than a {} byte row", self.stride, row));
        }
        let needed = self.stride * (area.bottom() as usize - 1) + row;
        if self.len < needed {
            return Err(format!("frame buffer holds {} bytes, {} are needed", self.len, needed));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layout(width: u32, height: u32, stride: usize, rows: usize) -> Layout {
        Layout { width, height, stride, len: stride * rows }
    }

    const FULL_HD: (u32, u32) = (1920, 1080);

    /// The converters read a full row for every line of the encoder's size.
    /// A frame narrower or shorter than the encoder (output mode change,
    /// Wayland reconnect to another output, the 1080p placeholder used when
    /// the first frame is slow) made them read past the end of the buffer.
    #[test]
    fn test_frames_the_encoder_cannot_read_are_refused() {
        let whole = View::whole(1920, 1080);
        assert!(layout(1280, 720, 1280 * 4, 720).check(&whole, FULL_HD).is_err(), "smaller than the encoder");
        assert!(layout(1920, 1080, 1920 * 4, 1000).check(&whole, FULL_HD).is_err(), "rows are missing");
        assert!(layout(1920, 1080, 1280 * 4, 2000).check(&whole, FULL_HD).is_err(), "rows are too short");
    }

    /// Padded rows are normal for GPU buffers.
    #[test]
    fn test_frames_that_fit_are_accepted() {
        let whole = View::whole(1920, 1080);
        assert!(layout(1920, 1080, 1920 * 4, 1080).check(&whole, FULL_HD).is_ok());
        assert!(layout(1920, 1080, 1920 * 4 + 256, 1080).check(&whole, FULL_HD).is_ok());
    }

    /// A region is read only where it is: the rows below it may be missing.
    #[test]
    fn test_only_the_region_has_to_be_readable() {
        let region = View { area: Rect::new(100, 50, 800, 600), place: Rect::sized(800, 600) };
        assert!(layout(1920, 1080, 1920 * 4, 650).check(&region, (800, 600)).is_ok());
        assert!(layout(1920, 1080, 1920 * 4, 649).check(&region, (800, 600)).is_err());
        let outside = View { area: Rect::new(1800, 50, 800, 600), place: Rect::sized(800, 600) };
        assert!(layout(1920, 1080, 1920 * 4, 1080).check(&outside, (800, 600)).is_err(), "read past the frame's edge");
        assert!(layout(1920, 1080, 1920 * 4, 1080).check(&region, (640, 480)).is_err(), "drew past the canvas");
    }

    #[test]
    fn test_options_follow_the_config() {
        let config = ScytheConfig {
            video_codec: "HEVC".into(),
            video_quality_mode: "vbr".into(),
            color_range: "full".into(),
            fps: 1000,
            replay_enabled: false,
            record_bitrate_kbps: 30_000,
            ..ScytheConfig::default()
        };
        let options = VideoOptions::from_config(&config, (1280, 720));
        assert_eq!((options.codec, options.constant_bitrate, options.full_range), (VideoCodec::Hevc, false, true));
        assert_eq!((options.fps, options.bitrate_kbps), (crate::config::MAX_FPS, 30_000));
    }

    fn bars(width: u32, height: u32) -> crate::capture::Frame {
        let data = (0..width * height).flat_map(|i| [(i % 251) as u8, (i % 13) as u8 * 16, 64, 255]).collect();
        crate::capture::Frame::Raw { width, height, stride: width * 4, data: std::sync::Arc::new(data) }
    }

    /// Only VAAPI was tried on Linux. NVIDIA cards, virtual machines and
    /// GPUs without an H.264 encoder could not record at all. CI has no GPU.
    #[test]
    fn test_there_is_an_encoder_without_a_gpu() {
        for name in ["h264", "hevc", "av1"] {
            let config = ScytheConfig { video_codec: name.into(), ..ScytheConfig::default() };
            let mut encoder = VideoEncoder::open(VideoOptions::from_config(&config, (640, 360))).unwrap();
            assert!(encoder.encode_cached_frame(0).is_err(), "repeated a frame that does not exist");
            assert!(encoder.encode_frame(&bars(320, 180), &View::whole(640, 360), 0).is_err(), "took a frame of another size");
            let mut packets = encoder.encode_frame(&bars(640, 360), &View::whole(640, 360), 0).unwrap();
            for pts in 1..60 {
                packets.extend(encoder.encode_cached_frame(pts).unwrap());
            }
            assert!(packets.len() >= 50, "{}: {} packets from 60 frames", name, packets.len());
            assert!(packets[0].is_keyframe(), "{} does not start on a keyframe", name);
        }
    }

    /// A recording starts on a keyframe that is asked for.
    #[test]
    fn test_a_keyframe_can_be_asked_for() {
        let mut encoder = VideoEncoder::open(VideoOptions::from_config(&ScytheConfig::default(), (640, 360))).unwrap();
        let mut packets = encoder.encode_frame(&bars(640, 360), &View::whole(640, 360), 0).unwrap();
        for pts in 1..30 {
            if pts == 7 {
                encoder.force_keyframe();
            }
            packets.extend(encoder.encode_cached_frame(pts).unwrap());
        }
        let keyframes: Vec<i64> = packets.iter().filter(|packet| packet.is_keyframe()).map(|packet| packet.pts()).collect();
        assert_eq!(keyframes, [0, 7]);
    }
}
