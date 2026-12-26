//! Video encoding from pictures in memory: NVENC, AMF, QuickSync, or the CPU.

#[cfg(target_os = "linux")]
use super::dmabuf::Mappings;
use super::ffi::{Codec, Scaler};
use super::{Layout, Maker, VideoOptions, configure};
use crate::capture::Frame;
use crate::capture::target::View;
use crate::ring::Packet;
use ffmpeg_next::ffi::*;
use std::ffi::CStr;

pub struct MemoryEncoder {
    codec: Codec,
    scaler: Scaler,
    has_frame: bool,
    force_keyframe: bool,
    options: VideoOptions,
    #[cfg(target_os = "linux")]
    mappings: Mappings,
}

impl MemoryEncoder {
    pub(super) fn open(name: &CStr, maker: Maker, options: &VideoOptions) -> Result<Self, String> {
        let mut formats = [AVPixelFormat::AV_PIX_FMT_NV12, AVPixelFormat::AV_PIX_FMT_YUV420P];
        if maker == Maker::Software {
            formats.reverse();
        }
        let (format, codec) = match start(name, maker, formats[0], options) {
            Ok(codec) => (formats[0], codec),
            Err(why) => (formats[1], start(name, maker, formats[1], options).map_err(|_| why)?),
        };
        Ok(Self {
            codec,
            scaler: Scaler::new(format, options.width, options.height, options.full_range)?,
            has_frame: false,
            force_keyframe: false,
            options: options.clone(),
            #[cfg(target_os = "linux")]
            mappings: Mappings::default(),
        })
    }

    pub fn force_keyframe(&mut self) {
        self.force_keyframe = true;
    }

    pub fn codec_ctx(&self) -> *mut AVCodecContext {
        self.codec.as_ptr()
    }

    /// Encodes the part of a frame the view names, in its place.
    pub fn encode_frame(&mut self, frame: &Frame, view: &View, pts: i64) -> Result<Vec<Packet>, String> {
        let canvas = (self.options.width, self.options.height);
        match frame {
            Frame::Raw { width: w, height: h, stride, data } => {
                Layout { width: *w, height: *h, stride: *stride as usize, len: data.len() }.check(view, canvas)?;
                unsafe { self.scaler.convert(data.as_ptr(), *stride as i32, view)? };
            }
            #[cfg(target_os = "linux")]
            Frame::DmaBuf(buffer) => {
                let len = buffer.len() - buffer.offset as usize;
                Layout { width: buffer.width, height: buffer.height, stride: buffer.stride as usize, len }.check(view, canvas)?;
                let pixels = self.mappings.pixels(buffer)?;
                unsafe { self.scaler.convert(pixels, buffer.stride as i32, view)? };
            }
        }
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
        Maker::Software if name == c"libsvtav1" => {
            codec.option(c"preset", c"12");
            // It takes a peak rate only without a target.
            codec.get().rc_max_rate = 0;
            codec.get().rc_buffer_size = 0;
        }
        Maker::Software => {
            codec.option(c"preset", c"ultrafast");
            codec.option(c"tune", c"zerolatency");
        }
        #[cfg(target_os = "linux")]
        Maker::Vaapi => return Err("not an encoder for pictures in memory".into()),
    }
    if maker == Maker::Software {
        codec.get().thread_count = 0;
    }
    codec.open()?;
    Ok(codec)
}
