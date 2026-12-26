//! Choosing a video encoder that works here.

use super::memory::MemoryEncoder;
#[cfg(target_os = "linux")]
use super::vaapi::VaapiEncoder;
use super::{Maker, VideoCodec, VideoOptions};
use crate::capture::Frame;
use crate::capture::target::View;
use crate::ring::Packet;
use ffmpeg_next::ffi::AVCodecContext;
use std::ffi::CStr;

type Candidate = (&'static CStr, Maker);

/// Set to `vaapi`, `nvidia`, `amd`, `intel` or `software` to try only those.
const ENCODER_ENV: &str = "SCYTHE_ENCODER";

#[cfg(target_os = "linux")]
fn hardware(codec: VideoCodec) -> &'static [Candidate] {
    // VAAPI is how FFmpeg reaches AMD and Intel here. NVIDIA's VAAPI driver
    // only decodes.
    match codec {
        VideoCodec::H264 => &[(c"h264_vaapi", Maker::Vaapi), (c"h264_nvenc", Maker::Nvidia)],
        VideoCodec::Hevc => &[(c"hevc_vaapi", Maker::Vaapi), (c"hevc_nvenc", Maker::Nvidia)],
        VideoCodec::Av1 => &[(c"av1_vaapi", Maker::Vaapi), (c"av1_nvenc", Maker::Nvidia)],
    }
}

#[cfg(target_os = "windows")]
fn hardware(codec: VideoCodec) -> &'static [Candidate] {
    use Maker::*;
    match codec {
        VideoCodec::H264 => &[(c"h264_nvenc", Nvidia), (c"h264_amf", Amd), (c"h264_qsv", Intel)],
        VideoCodec::Hevc => &[(c"hevc_nvenc", Nvidia), (c"hevc_amf", Amd), (c"hevc_qsv", Intel)],
        VideoCodec::Av1 => &[(c"av1_nvenc", Nvidia), (c"av1_amf", Amd), (c"av1_qsv", Intel)],
    }
}

/// On the CPU always H.264 if it can be had: the others are too slow for a
/// screen. OpenH264 is what Fedora has instead of x264.
const SOFTWARE: [Candidate; 3] =
    [(c"libx264", Maker::Software), (c"libopenh264", Maker::Software), (c"libsvtav1", Maker::Software)];

/// What to try, best first.
fn candidates(codec: VideoCodec, only: Option<&str>) -> Vec<Candidate> {
    let mut found = hardware(codec).to_vec();
    if codec != VideoCodec::H264 {
        found.extend(hardware(VideoCodec::H264));
    }
    found.extend(SOFTWARE);
    if let Some(only) = only {
        found.retain(|(_, maker)| format!("{:?}", maker).eq_ignore_ascii_case(only));
    }
    found
}

pub enum VideoEncoder {
    #[cfg(target_os = "linux")]
    // Boxed: it holds far more than the other.
    Vaapi(Box<VaapiEncoder>),
    Memory(MemoryEncoder),
}

impl VideoEncoder {
    /// Opens the first encoder that works. The error lists what was tried.
    pub fn open(options: VideoOptions) -> Result<Self, String> {
        let only = std::env::var(ENCODER_ENV).ok();
        let mut failed = Vec::new();
        for (name, maker) in candidates(options.codec, only.as_deref()) {
            let opened = match maker {
                #[cfg(target_os = "linux")]
                Maker::Vaapi => VaapiEncoder::open(name, &options).map(|encoder| Self::Vaapi(Box::new(encoder))),
                _ => MemoryEncoder::open(name, maker, &options).map(Self::Memory),
            };
            let name = name.to_string_lossy();
            match opened {
                Ok(encoder) => {
                    for why in &failed {
                        println!("Not used: {}", why);
                    }
                    println!("Video encoder: {}", name);
                    if maker == Maker::Software {
                        eprintln!("No GPU here can encode video, so the CPU does. Expect a high CPU load.");
                    }
                    return Ok(encoder);
                }
                Err(e) => failed.push(format!("{} ({})", name, e)),
            }
        }
        Err(format!("no video encoder works here: {}", failed.join(", ")))
    }

    pub fn force_keyframe(&mut self) {
        match self {
            #[cfg(target_os = "linux")]
            Self::Vaapi(encoder) => encoder.force_keyframe(),
            Self::Memory(encoder) => encoder.force_keyframe(),
        }
    }

    pub fn codec_ctx(&self) -> *mut AVCodecContext {
        match self {
            #[cfg(target_os = "linux")]
            Self::Vaapi(encoder) => encoder.codec_ctx(),
            Self::Memory(encoder) => encoder.codec_ctx(),
        }
    }

    pub fn encode_frame(&mut self, frame: &Frame, view: &View, pts: i64) -> Result<Vec<Packet>, String> {
        match self {
            #[cfg(target_os = "linux")]
            Self::Vaapi(encoder) => encoder.encode_frame(frame, view, pts),
            Self::Memory(encoder) => encoder.encode_frame(frame, view, pts),
        }
    }

    /// Encodes the last frame again, for a tick on which the screen did not
    /// change.
    pub fn encode_cached_frame(&mut self, pts: i64) -> Result<Vec<Packet>, String> {
        match self {
            #[cfg(target_os = "linux")]
            Self::Vaapi(encoder) => encoder.encode_cached_frame(pts),
            Self::Memory(encoder) => encoder.encode_cached_frame(pts),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(codec: VideoCodec, only: Option<&str>) -> Vec<String> {
        candidates(codec, only).iter().map(|(name, _)| name.to_string_lossy().into_owned()).collect()
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn test_the_gpu_comes_first_and_the_cpu_last() {
        assert_eq!(names(VideoCodec::H264, None), ["h264_vaapi", "h264_nvenc", "libx264", "libopenh264", "libsvtav1"]);
        assert_eq!(names(VideoCodec::Hevc, None)[..4], ["hevc_vaapi", "hevc_nvenc", "h264_vaapi", "h264_nvenc"]);
    }

    #[test]
    fn test_one_kind_can_be_forced() {
        assert_eq!(names(VideoCodec::Av1, Some("software")), ["libx264", "libopenh264", "libsvtav1"]);
        assert_eq!(names(VideoCodec::Hevc, Some("nvidia")), ["hevc_nvenc", "h264_nvenc"]);
    }
}
