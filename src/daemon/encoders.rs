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
    /// Encodes interleaved samples of a track, the first of them at `pts`.
    fn audio(&mut self, track: usize, pts: i64, samples: &[f32]) -> Result<Vec<Packet>, String>;
    /// What a file has to know. The titles of the tracks are in the config.
    fn params(&self, config: &ScytheConfig) -> Result<StreamParams, String>;
}

pub(super) struct HardwareEncoders {
    video: VideoEncoder,
    /// One for each track. Empty if they did not open.
    audio: Vec<AudioEncoder>,
}

impl HardwareEncoders {
    /// Opens them for a picture of this size.
    pub(super) fn open(config: &ScytheConfig, canvas: (u32, u32)) -> Result<Self, String> {
        let video = VideoEncoder::open(VideoOptions::from_config(config, canvas))?;
        let tracks = config.sound_tracks().len();
        let audio = (0..tracks).map(|_| AudioEncoder::new_with_codec(SAMPLE_RATE as i32, CHANNELS as i32, &config.audio_codec));
        let audio = audio
            .collect::<Result<_, _>>()
            .inspect_err(|e| eprintln!("Recording without sound, the audio encoder did not open: {}", e))
            .unwrap_or_default();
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

    fn audio(&mut self, track: usize, pts: i64, samples: &[f32]) -> Result<Vec<Packet>, String> {
        self.audio.get_mut(track).map_or(Ok(Vec::new()), |audio| audio.encode_pcm_at(pts, samples))
    }

    fn params(&self, config: &ScytheConfig) -> Result<StreamParams, String> {
        let titles = config.sound_tracks().into_iter().map(|track| track.name);
        let audio = titles.zip(&self.audio).map(|(title, audio)| (title, audio.codec_ctx().cast_const())).collect();
        // The encoders are open and belong to the thread this runs on.
        unsafe { StreamParams::copy_from(self.video.codec_ctx(), audio) }
    }
}
