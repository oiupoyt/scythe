//! Writing encoded packets to a file or a streaming server.

use ffmpeg_next::ffi::*;
use crate::ring::Packet;
use std::ffi::CString;

pub type TimeBase = AVRational;

/// A timestamp in microseconds, to compare video with audio.
pub fn micros(pts: i64, time_base: TimeBase) -> i64 {
    unsafe { av_rescale_q(pts, time_base, AVRational { num: 1, den: 1_000_000 }) }
}

#[derive(Clone, Copy)]
pub struct TimeBases {
    pub video: TimeBase,
    pub audio: TimeBase,
}

/// Codec settings copied out of one encoder.
struct CodecParams {
    ptr: *mut AVCodecParameters,
    time_base: TimeBase,
}

// The copy belongs to this struct alone.
unsafe impl Send for CodecParams {}

impl CodecParams {
    /// # Safety
    /// `encoder` must point to an open encoder that no other thread is using.
    unsafe fn copy_from(encoder: *const AVCodecContext) -> Result<Self, String> {
        unsafe {
            let ptr = avcodec_parameters_alloc();
            if ptr.is_null() {
                return Err("out of memory".into());
            }
            let params = Self { ptr, time_base: (*encoder).time_base };
            match avcodec_parameters_from_context(ptr, encoder) {
                ret if ret < 0 => Err(format!("cannot read the codec settings (code {})", ret)),
                _ => Ok(params),
            }
        }
    }
}

impl Drop for CodecParams {
    fn drop(&mut self) {
        unsafe { avcodec_parameters_free(&mut self.ptr) };
    }
}

/// What a file or stream has to know about the encoders. It is a copy, so
/// it can go to another thread while the encoders keep running.
pub struct StreamParams {
    video: CodecParams,
    audio: Option<CodecParams>,
}

impl StreamParams {
    /// # Safety
    /// Both must point to open encoders that no other thread is using.
    pub unsafe fn copy_from(video: *const AVCodecContext, audio: Option<*const AVCodecContext>) -> Result<Self, String> {
        unsafe { Ok(Self { video: CodecParams::copy_from(video)?, audio: audio.map(|audio| CodecParams::copy_from(audio)).transpose()? }) }
    }

    pub fn time_bases(&self) -> TimeBases {
        let video = self.video.time_base;
        TimeBases { video, audio: self.audio.as_ref().map_or(video, |audio| audio.time_base) }
    }
}

pub struct Muxer {
    fmt_ctx: *mut AVFormatContext,
    time_bases: TimeBases,
}

// The context belongs to this struct alone.
unsafe impl Send for Muxer {}

impl Muxer {
    /// Opens a file, or connects to an rtmp:// address.
    pub fn new(path: &str, params: &StreamParams) -> Result<Self, String> {
        unsafe {
            let path_cstr = CString::new(path).map_err(|e| e.to_string())?;
            let mut fmt_ctx: *mut AVFormatContext = std::ptr::null_mut();

            let is_rtmp = path.starts_with("rtmp://") || path.starts_with("rtmps://");
            let format_name = if is_rtmp {
                c"flv".as_ptr()
            } else {
                std::ptr::null()
            };

            let ret = avformat_alloc_output_context2(
                &mut fmt_ctx,
                std::ptr::null(),
                format_name,
                path_cstr.as_ptr(),
            );
            if ret < 0 || fmt_ctx.is_null() {
                return Err(format!("Failed to alloc output context (code {})", ret));
            }

            let stream = avformat_new_stream(fmt_ctx, std::ptr::null());
            if stream.is_null() {
                avformat_free_context(fmt_ctx);
                return Err("Failed to create video stream".into());
            }

            (*stream).id = 0;
            let ret = avcodec_parameters_copy((*stream).codecpar, params.video.ptr);
            if ret < 0 {
                avformat_free_context(fmt_ctx);
                return Err("Failed to copy video codec parameters".into());
            }
            (*stream).time_base = params.video.time_base;

            if let Some(audio) = &params.audio {
                let stream = avformat_new_stream(fmt_ctx, std::ptr::null());
                if stream.is_null() || avcodec_parameters_copy((*stream).codecpar, audio.ptr) < 0 {
                    avformat_free_context(fmt_ctx);
                    return Err("Failed to create audio stream".into());
                }
                (*stream).id = 1;
                (*stream).time_base = audio.time_base;
            }

            if ((*(*fmt_ctx).oformat).flags & AVFMT_NOFILE) == 0 {
                let mut io_opts: *mut AVDictionary = std::ptr::null_mut();
                if is_rtmp {
                    av_dict_set(&mut io_opts, c"rw_timeout".as_ptr(), c"5000000".as_ptr(), 0);
                    av_dict_set(&mut io_opts, c"tcp_nodelay".as_ptr(), c"1".as_ptr(), 0);
                }
                let ret = avio_open2(
                    &mut (*fmt_ctx).pb,
                    path_cstr.as_ptr(),
                    AVIO_FLAG_WRITE,
                    std::ptr::null(),
                    &mut io_opts,
                );
                av_dict_free(&mut io_opts);
                if ret < 0 {
                    avformat_free_context(fmt_ctx);
                    return Err(format!("Failed to open output URL/file (code {})", ret));
                }
            }

            let mut opts: *mut AVDictionary = std::ptr::null_mut();
            if is_rtmp {
                av_dict_set(&mut opts, c"flvflags".as_ptr(), c"no_duration_filesize".as_ptr(), 0);
            } else {
                av_dict_set(&mut opts, c"movflags".as_ptr(), c"+faststart".as_ptr(), 0);
            }
            (*fmt_ctx).avoid_negative_ts = 2; // AVFMT_AVOID_NEG_TS_MAKE_ZERO: Shift timestamps so that they start at 0
            (*fmt_ctx).max_interleave_delta = 1_000_000;
            let ret = avformat_write_header(fmt_ctx, &mut opts);
            av_dict_free(&mut opts);
            if ret < 0 {
                if ((*(*fmt_ctx).oformat).flags & AVFMT_NOFILE) == 0 {
                    avio_closep(&mut (*fmt_ctx).pb);
                }
                avformat_free_context(fmt_ctx);
                return Err(format!("Failed to write header (code {})", ret));
            }

            Ok(Self {
                fmt_ctx,
                time_bases: params.time_bases(),
            })
        }
    }

    pub fn write_packet(&mut self, packet: &Packet) -> Result<(), String> {
        unsafe {
            if packet.ptr.is_null() {
                return Ok(());
            }

            let mut new_pkt = av_packet_alloc();
            if new_pkt.is_null() {
                return Err("Failed to allocate packet".into());
            }
            av_packet_ref(new_pkt, packet.ptr);

            let stream_idx = (*new_pkt).stream_index;
            if stream_idx >= 0 && (stream_idx as u32) < (*self.fmt_ctx).nb_streams {
                let out_stream = *(*self.fmt_ctx).streams.add(stream_idx as usize);
                let in_tb = if stream_idx == 0 { self.time_bases.video } else { self.time_bases.audio };
                av_packet_rescale_ts(new_pkt, in_tb, (*out_stream).time_base);
            }

            let ret = av_interleaved_write_frame(self.fmt_ctx, new_pkt);
            av_packet_free(&mut new_pkt);

            if ret < 0 {
                return Err(format!("Failed to write frame: {}", ret));
            }
        }
        Ok(())
    }

    pub fn finalize(&mut self) -> Result<(), String> {
        unsafe {
            let ret = av_write_trailer(self.fmt_ctx);
            if ret < 0 {
                return Err(format!("Failed to write trailer: {}", ret));
            }
        }
        Ok(())
    }
}

impl Drop for Muxer {
    fn drop(&mut self) {
        unsafe {
            if !self.fmt_ctx.is_null() {
                if !(*self.fmt_ctx).pb.is_null() && ((*(*self.fmt_ctx).oformat).flags & AVFMT_NOFILE) == 0 {
                    avio_closep(&mut (*self.fmt_ctx).pb);
                }
                avformat_free_context(self.fmt_ctx);
                self.fmt_ctx = std::ptr::null_mut();
            }
        }
    }
}

/// Packets and settings for tests, made without an encoder.
#[cfg(test)]
pub(crate) mod testing {
    use super::*;

    /// 60 frames a second.
    pub(crate) const VIDEO: TimeBase = AVRational { num: 1, den: 60 };
    /// 48 000 samples a second.
    pub(crate) const AUDIO: TimeBase = AVRational { num: 1, den: 48_000 };

    pub(crate) fn packet(stream: i32, pts: i64, keyframe: bool) -> Packet {
        unsafe {
            let ptr = av_packet_alloc();
            (*ptr).pts = pts;
            (*ptr).dts = pts;
            (*ptr).stream_index = stream;
            (*ptr).flags = if keyframe { AV_PKT_FLAG_KEY } else { 0 };
            Packet::new(ptr)
        }
    }

    pub(crate) fn params() -> StreamParams {
        let of = |time_base| CodecParams { ptr: unsafe { avcodec_parameters_alloc() }, time_base };
        StreamParams { video: of(VIDEO), audio: Some(of(AUDIO)) }
    }
}
