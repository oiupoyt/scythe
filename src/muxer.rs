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
    /// The sound tracks, each with its title. An empty title is left out.
    audio: Vec<(String, CodecParams)>,
}

impl StreamParams {
    /// # Safety
    /// All must point to open encoders that no other thread is using.
    pub unsafe fn copy_from(video: *const AVCodecContext, audio: Vec<(String, *const AVCodecContext)>) -> Result<Self, String> {
        let video = unsafe { CodecParams::copy_from(video)? };
        let audio = audio.into_iter().map(|(title, encoder)| Ok((title, unsafe { CodecParams::copy_from(encoder)? })));
        Ok(Self { video, audio: audio.collect::<Result<_, String>>()? })
    }

    /// Leaves out every sound track but the first.
    pub fn with_first_track_only(mut self) -> Self {
        self.audio.truncate(1);
        self
    }

    pub fn time_bases(&self) -> TimeBases {
        let video = self.video.time_base;
        TimeBases { video, audio: self.audio.first().map_or(video, |(_, audio)| audio.time_base) }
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

            for (index, (title, audio)) in params.audio.iter().take(1).enumerate() {
                let stream = avformat_new_stream(fmt_ctx, std::ptr::null());
                if stream.is_null() || avcodec_parameters_copy((*stream).codecpar, audio.ptr) < 0 {
                    avformat_free_context(fmt_ctx);
                    return Err("Failed to create audio stream".into());
                }
                (*stream).id = 1 + index as i32;
                (*stream).time_base = audio.time_base;
                set_title(stream, title);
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

/// Names a track. Players and editors look in one of these two places.
///
/// # Safety
/// `stream` must belong to an open format context.
unsafe fn set_title(stream: *mut AVStream, title: &str) {
    let Ok(title) = CString::new(title) else { return };
    if title.count_bytes() < 1000 {
        return;
    }
    for key in [c"title", c"handler_name"] {
        unsafe { av_dict_set(&mut (*stream).metadata, key.as_ptr(), title.as_ptr(), 0) };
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
            (*ptr).duration = if stream == 0 { 1 } else { 960 };
            (*ptr).flags = if keyframe { AV_PKT_FLAG_KEY } else { 0 };
            Packet::new(ptr)
        }
    }

    pub(crate) fn params() -> StreamParams {
        let of = |time_base| CodecParams { ptr: unsafe { avcodec_parameters_alloc() }, time_base };
        StreamParams { video: of(VIDEO), audio: vec![(String::new(), of(AUDIO))] }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::encoder::AudioEncoder;

    /// The kind of every stream in a file, and its handler name.
    fn streams(path: &str) -> Vec<(AVMediaType, String)> {
        unsafe {
            let path = CString::new(path).unwrap();
            let mut file = std::ptr::null_mut();
            assert!(avformat_open_input(&mut file, path.as_ptr(), std::ptr::null(), std::ptr::null_mut()) >= 0, "unreadable");
            let found = (0..(*file).nb_streams as usize).map(|i| {
                let stream = *(*file).streams.add(i);
                let name = av_dict_get((*stream).metadata, c"handler_name".as_ptr(), std::ptr::null(), 0);
                let name = if name.is_null() { String::new() } else { std::ffi::CStr::from_ptr((*name).value).to_string_lossy().to_string() };
                ((*(*stream).codecpar).codec_type, name)
            });
            let found = found.collect();
            avformat_close_input(&mut file);
            found
        }
    }

    #[test]
    fn test_every_sound_track_is_in_the_file_with_its_name() {
        let mut encoders = [AudioEncoder::new_with_codec(48_000, 2, "aac").unwrap(), AudioEncoder::new_with_codec(48_000, 2, "aac").unwrap()];
        let mut params = testing::params();
        unsafe {
            let video = &mut *params.video.ptr;
            video.codec_type = AVMediaType::AVMEDIA_TYPE_VIDEO;
            video.codec_id = AVCodecID::AV_CODEC_ID_MPEG4;
            (video.width, video.height) = (64, 64);
            params.audio = ["Game", "Voice"]
                .iter()
                .zip(&encoders)
                .map(|(title, encoder)| (title.to_string(), CodecParams::copy_from(encoder.codec_ctx()).unwrap()))
                .collect();
        }
        let path = std::env::temp_dir().join(format!("scythe-tracks-{}.mp4", std::process::id()));
        let path = path.to_str().unwrap();
        let mut file = Muxer::new(path, &params).unwrap();
        for (track, encoder) in encoders.iter_mut().enumerate() {
            for mut sound in encoder.encode_pcm_at(0, &vec![0.1; 48_000]).unwrap() {
                sound.set_stream_index(1 + track as i32);
                file.write_packet(&sound).unwrap();
            }
        }
        file.finalize().unwrap();
        drop(file);
        let found = streams(path);
        std::fs::remove_file(path).unwrap();
        let sound: Vec<&str> = found.iter().filter(|(kind, _)| *kind == AVMediaType::AVMEDIA_TYPE_AUDIO).map(|(_, name)| name.as_str()).collect();
        assert_eq!(sound, ["Game", "Voice"]);
    }

    /// Streaming servers take one sound track.
    #[test]
    fn test_a_livestream_gets_the_first_track_only() {
        let mut params = testing::params();
        params.audio.extend(testing::params().audio);
        assert_eq!(params.with_first_track_only().audio.len(), 1);
    }
}
