//! The video and audio encoder, behind a trait so the recorder can be
//! tested without a GPU.

use crate::capture::Frame;
use crate::config::ScytheConfig;
use crate::encoder::{AudioEncoder, VideoEncoder};
use crate::muxer::StreamParams;
use crate::ring::Packet;

pub(super) trait Encoders {
    fn video(&mut self, frame: &Frame, pts: i64) -> Result<Vec<Packet>, String>;
    /// Encodes the previous frame once more. Fails if there is none.
    fn video_again(&mut self, pts: i64) -> Result<Vec<Packet>, String>;
    /// Makes the next video frame a keyframe.
    fn force_keyframe(&mut self);
    /// Encodes interleaved samples, the first of them at `pts`.
    fn audio(&mut self, pts: i64, samples: &[f32]) -> Result<Vec<Packet>, String>;
    fn params(&self) -> Result<StreamParams, String>;
}

/// Sample rate and channel count of captured audio.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct AudioFormat {
    pub(super) rate: u32,
    pub(super) channels: u16,
}

impl Default for AudioFormat {
    fn default() -> Self {
        Self { rate: 48_000, channels: 2 }
    }
}

pub(super) struct HardwareEncoders {
    video: VideoEncoder,
    audio: Option<AudioEncoder>,
}

impl HardwareEncoders {
    pub(super) fn open(config: &ScytheConfig, size: (u32, u32), audio: AudioFormat) -> Result<Self, String> {
        let bitrate = if config.replay_enabled { config.replay_bitrate_kbps } else { config.record_bitrate_kbps };
        let video = VideoEncoder::new_with_options(
            size.0,
            size.1,
            bitrate,
            config.fps,
            &config.video_codec,
            &config.video_quality_mode,
            &config.color_range,
            config.record_low_power,
        )?;
        let audio = AudioEncoder::new_with_codec(audio.rate as i32, audio.channels as i32, &config.audio_codec)
            .inspect_err(|e| eprintln!("Recording without sound, the audio encoder did not open: {}", e))
            .ok();
        Ok(Self { video, audio })
    }
}

impl Encoders for HardwareEncoders {
    fn video(&mut self, frame: &Frame, pts: i64) -> Result<Vec<Packet>, String> {
        self.video.encode_frame(frame, pts)
    }

    fn video_again(&mut self, pts: i64) -> Result<Vec<Packet>, String> {
        self.video.encode_cached_frame(pts)
    }

    fn force_keyframe(&mut self) {
        self.video.force_keyframe();
    }

    fn audio(&mut self, pts: i64, samples: &[f32]) -> Result<Vec<Packet>, String> {
        self.audio.as_mut().map_or(Ok(Vec::new()), |audio| audio.encode_pcm_at(pts, samples))
    }

    fn params(&self) -> Result<StreamParams, String> {
        let audio = self.audio.as_ref().map(|audio| audio.codec_ctx().cast_const());
        // Both encoders are open and belong to the thread this runs on.
        unsafe { StreamParams::copy_from(self.video.codec_ctx(), audio) }
    }
}
