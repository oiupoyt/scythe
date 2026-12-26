//! The video and audio encoder, behind a trait so the recorder can be
//! tested without a GPU.

use crate::capture::Frame;
use crate::capture::target::View;
use crate::capture::audio::{CHANNELS, SAMPLE_RATE};
use crate::config::ScytheConfig;
use crate::encoder::{AudioEncoder, VideoEncoder, VideoOptions};
use crate::muxer::StreamParams;
use crate::ring::Packet;

pub(super) trait Encoders {
    /// Encodes the part of a frame the view names, in its place.
    fn video(&mut self, frame: &Frame, view: &View, pts: i64) -> Result<Vec<Packet>, String>;
    /// Encodes the previous frame once more. Fails if there is none.
    fn video_again(&mut self, pts: i64) -> Result<Vec<Packet>, String>;
    /// Makes the next video frame a keyframe.
    fn force_keyframe(&mut self);
    /// Encodes interleaved samples, the first of them at `pts`.
    fn audio(&mut self, pts: i64, samples: &[f32]) -> Result<Vec<Packet>, String>;
    fn params(&self) -> Result<StreamParams, String>;
}

pub(super) struct HardwareEncoders {
    video: VideoEncoder,
    audio: Option<AudioEncoder>,
}

impl HardwareEncoders {
    /// Opens them for a picture of this size.
    pub(super) fn open(config: &ScytheConfig, canvas: (u32, u32)) -> Result<Self, String> {
        let video = VideoEncoder::open(VideoOptions::from_config(config, canvas))?;
        let audio = AudioEncoder::new_with_codec(SAMPLE_RATE as i32, CHANNELS as i32, &config.audio_codec)
            .inspect_err(|e| eprintln!("Recording without sound, the audio encoder did not open: {}", e))
            .ok();
        Ok(Self { video, audio })
    }
}

impl Encoders for HardwareEncoders {
    fn video(&mut self, frame: &Frame, view: &View, pts: i64) -> Result<Vec<Packet>, String> {
        self.video.encode_frame(frame, view, pts)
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
