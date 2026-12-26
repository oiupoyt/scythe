//! Video encoding on Windows: NVENC, AMF or QuickSync, or on the CPU.

use super::ffi::{Codec, Scaler};
use super::{Layout, VideoCodec, VideoOptions, configure};
use crate::capture::Frame;
use crate::capture::target::View;
use crate::ring::Packet;
use ffmpeg_next::ffi::*;
use std::ffi::CStr;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Maker {
    Nvidia,
    Amd,
    Intel,
    Software,
}

pub struct WindowsHwEncoder {
    codec: Codec,
    scaler: Scaler,
    has_frame: bool,
    force_keyframe: bool,
    options: VideoOptions,
}

impl WindowsHwEncoder {
    /// Opens the first encoder that works, best first. H.264 comes last for
    /// GPUs that lack the chosen codec.
    pub fn open(options: VideoOptions) -> Result<Self, String> {
        use Maker::*;
        let candidates: &[(&CStr, Maker)] = match options.codec {
            VideoCodec::Hevc => &[
                (c"hevc_nvenc", Nvidia),
                (c"hevc_amf", Amd),
                (c"hevc_qsv", Intel),
                (c"libx265", Software),
                (c"h264_nvenc", Nvidia),
                (c"libx264", Software),
            ],
            VideoCodec::Av1 => &[
                (c"av1_nvenc", Nvidia),
                (c"av1_amf", Amd),
                (c"av1_qsv", Intel),
                (c"libsvtav1", Software),
                (c"h264_nvenc", Nvidia),
                (c"libx264", Software),
            ],
            VideoCodec::H264 => &[(c"h264_nvenc", Nvidia), (c"h264_amf", Amd), (c"h264_qsv", Intel), (c"libx264", Software)],
        };
        for &(name, maker) in candidates {
            let mut formats = [AVPixelFormat::AV_PIX_FMT_NV12, AVPixelFormat::AV_PIX_FMT_YUV420P];
            if maker == Software {
                formats.reverse();
            }
            for format in formats {
                if let Ok(codec) = start(name, maker, format, &options) {
                    println!("Video encoder: {} ({:?})", name.to_string_lossy(), format);
                    let scaler = Scaler::new(format, options.width, options.height, options.full_range)?;
                    return Ok(Self { codec, scaler, has_frame: false, force_keyframe: false, options });
                }
            }
        }
        Err("no video encoder works on this system".into())
    }

    pub fn force_keyframe(&mut self) {
        self.force_keyframe = true;
    }

    pub fn codec_ctx(&self) -> *mut AVCodecContext {
        self.codec.as_ptr()
    }

    /// Encodes the part of a frame the view names, in its place.
    pub fn encode_frame(&mut self, frame: &Frame, view: &View, pts: i64) -> Result<Vec<Packet>, String> {
        let Frame::Raw { width, height, stride, data } = frame;
        let layout = Layout { width: *width, height: *height, stride: *stride as usize, len: data.len() };
        layout.check(view, (self.options.width, self.options.height))?;
        unsafe { self.scaler.convert(data.as_ptr(), *stride as i32, view)? };
        self.has_frame = true;
        self.encode_cached_frame(pts)
    }

    /// Encodes the last frame again.
    pub fn encode_cached_frame(&mut self, pts: i64) -> Result<Vec<Packet>, String> {
        if !self.has_frame {
            return Err("nothing has been encoded yet".into());
        }
        let image = self.scaler.output();
        image.stamp(pts, self.force_keyframe);
        let mut packets = Vec::new();
        self.codec.encode(image, &mut packets)?;
        self.force_keyframe = false;
        Ok(packets)
    }
}

fn start(name: &CStr, maker: Maker, format: AVPixelFormat, options: &VideoOptions) -> Result<Codec, String> {
    let found = unsafe { avcodec_find_encoder_by_name(name.as_ptr()) };
    if found.is_null() {
        return Err("not in this FFmpeg".into());
    }
    let mut codec = Codec::new(found)?;
    configure(&mut codec, options);
    codec.get().pix_fmt = format;
    let constant = options.constant_bitrate;
    match maker {
        Maker::Nvidia => {
            codec.option(c"preset", if options.low_power { c"p1" } else { c"p3" });
            codec.option(c"tune", c"ull");
            codec.option(c"forced-idr", c"1");
            codec.option(c"rc", if constant { c"cbr" } else { c"vbr" });
        }
        Maker::Amd => {
            codec.option(c"usage", c"ultralowlatency");
            codec.option(c"rc", if constant { c"cbr" } else { c"vbr_latency" });
            if options.low_power {
                codec.option(c"quality", c"speed");
            }
        }
        Maker::Intel => codec.option(c"preset", c"veryfast"),
        // SVT-AV1 numbers its presets.
        Maker::Software if name == c"libsvtav1" => codec.option(c"preset", c"12"),
        Maker::Software => {
            codec.option(c"preset", c"ultrafast");
            codec.option(c"tune", c"zerolatency");
        }
    }
    if maker == Maker::Software {
        codec.get().thread_count = 0;
    }
    codec.open()?;
    Ok(codec)
}
