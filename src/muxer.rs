//! Writing encoded packets to a file or a streaming server.

use ffmpeg_next::ffi::*;
use crate::ring::Packet;
use std::ffi::{CStr, CString};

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
    /// Null once the file is finished.
    fmt_ctx: *mut AVFormatContext,
    time_bases: TimeBases,
    /// The file, if it consists of fragments that have to be joined at the
    /// end.
    fragments: Option<String>,
}

// The context belongs to this struct alone.
unsafe impl Send for Muxer {}

/// The first libavformat whose `hybrid_fragmented` files are right.
const HYBRID_SINCE: u32 = (62 << 16) | (6 << 8) | 101;

impl Muxer {
    /// Opens a file, or connects to an rtmp:// address.
    pub fn new(path: &str, params: &StreamParams) -> Result<Self, String> {
        Self::open(path, params, c"+faststart")
    }

    /// Opens a file that can be read up to the last second if the program or
    /// the machine crashes before it is finished. A finished one is an
    /// ordinary MP4.
    pub fn recording(path: &str, params: &StreamParams) -> Result<Self, String> {
        let hybrid = unsafe { avformat_version() } >= HYBRID_SINCE;
        let movflags = if hybrid { c"+hybrid_fragmented" } else { c"+frag_keyframe+delay_moov+default_base_moof" };
        let mut file = Self::open(path, params, movflags)?;
        // A fragment in FFmpeg's buffer is lost in a crash like one that was
        // never written.
        unsafe { (*file.fmt_ctx).flush_packets = 1 };
        file.fragments = (!hybrid).then(|| path.to_string());
        Ok(file)
    }

    fn open(path: &str, params: &StreamParams, movflags: &CStr) -> Result<Self, String> {
        let is_rtmp = path.starts_with("rtmp://") || path.starts_with("rtmps://");
        let mut muxer = Self::create(path, is_rtmp.then_some(c"flv"), params.time_bases())?;
        unsafe {
            let stream = muxer.add_stream(params.video.ptr, params.video.time_base)?;
            (*stream).id = 0;
            for (index, (title, audio)) in params.audio.iter().enumerate() {
                let stream = muxer.add_stream(audio.ptr, audio.time_base)?;
                (*stream).id = 1 + index as i32;
                set_title(stream, title);
            }
        }
        let (io, options): (&[_], &[_]) = if is_rtmp {
            (&[(c"rw_timeout", c"5000000"), (c"tcp_nodelay", c"1")], &[(c"flvflags", c"no_duration_filesize")])
        } else {
            (&[], &[(c"movflags", movflags)])
        };
        muxer.begin(path, io, options)?;
        Ok(muxer)
    }

    /// `format` is guessed from the path if it is not given.
    fn create(path: &str, format: Option<&CStr>, time_bases: TimeBases) -> Result<Self, String> {
        let path = CString::new(path).map_err(|e| e.to_string())?;
        let format = format.map_or(std::ptr::null(), CStr::as_ptr);
        let mut fmt_ctx = std::ptr::null_mut();
        let ret = unsafe { avformat_alloc_output_context2(&mut fmt_ctx, std::ptr::null(), format, path.as_ptr()) };
        if ret < 0 || fmt_ctx.is_null() {
            return Err(format!("Failed to alloc output context (code {})", ret));
        }
        // From here on Drop cleans up.
        Ok(Self { fmt_ctx, time_bases, fragments: None })
    }

    /// # Safety
    /// `params` must be valid.
    unsafe fn add_stream(&mut self, params: *const AVCodecParameters, time_base: TimeBase) -> Result<*mut AVStream, String> {
        unsafe {
            let stream = avformat_new_stream(self.fmt_ctx, std::ptr::null());
            if stream.is_null() || avcodec_parameters_copy((*stream).codecpar, params) < 0 {
                return Err("Failed to add a stream".into());
            }
            (*stream).time_base = time_base;
            Ok(stream)
        }
    }

    /// Opens the file or connection, and writes the header.
    fn begin(&mut self, path: &str, io: &[(&CStr, &CStr)], options: &[(&CStr, &CStr)]) -> Result<(), String> {
        let path = CString::new(path).map_err(|e| e.to_string())?;
        unsafe {
            if ((*(*self.fmt_ctx).oformat).flags & AVFMT_NOFILE) == 0 {
                let mut io = dictionary(io);
                let ret = avio_open2(&mut (*self.fmt_ctx).pb, path.as_ptr(), AVIO_FLAG_WRITE, std::ptr::null(), &mut io);
                av_dict_free(&mut io);
                if ret < 0 {
                    return Err(crate::encoder::error_text(ret));
                }
            }
            (*self.fmt_ctx).avoid_negative_ts = 2; // AVFMT_AVOID_NEG_TS_MAKE_ZERO: Shift timestamps so that they start at 0
            (*self.fmt_ctx).max_interleave_delta = 1_000_000;
            let mut options = dictionary(options);
            let ret = avformat_write_header(self.fmt_ctx, &mut options);
            av_dict_free(&mut options);
            if ret < 0 {
                return Err(format!("Failed to write header (code {})", ret));
            }
        }
        Ok(())
    }

    pub fn write_packet(&mut self, packet: &Packet) -> Result<(), String> {
        unsafe {
            if packet.ptr.is_null() {
                return Ok(());
            }
            if self.fmt_ctx.is_null() {
                return Err("the file is finished already".into());
            }

            let mut new_pkt = av_packet_alloc();
            if new_pkt.is_null() {
                return Err("Failed to allocate packet".into());
            }
            av_packet_ref(new_pkt, packet.ptr);

            let stream_idx = (*new_pkt).stream_index;
            // Encoders leave it out. Without it the last frame of a file, and
            // of each fragment, gets a guess.
            if stream_idx == 0 && (*new_pkt).duration == 0 {
                (*new_pkt).duration = 1;
            }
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
        self.end()?;
        if let Some(path) = self.fragments.take()
            && let Err(e) = repair(&path)
        {
            // It plays as it is, in most players.
            eprintln!("{} is left in fragments: {}", path, e);
        }
        Ok(())
    }

    /// Writes the end of the file and closes it.
    fn end(&mut self) -> Result<(), String> {
        if self.fmt_ctx.is_null() {
            return Err("the file is finished already".into());
        }
        let ret = unsafe { av_write_trailer(self.fmt_ctx) };
        self.close();
        if ret < 0 { Err(format!("Failed to write trailer: {}", ret)) } else { Ok(()) }
    }

    fn close(&mut self) {
        unsafe {
            if self.fmt_ctx.is_null() {
                return;
            }
            if !(*self.fmt_ctx).pb.is_null() && ((*(*self.fmt_ctx).oformat).flags & AVFMT_NOFILE) == 0 {
                avio_closep(&mut (*self.fmt_ctx).pb);
            }
            avformat_free_context(self.fmt_ctx);
            self.fmt_ctx = std::ptr::null_mut();
        }
    }
}

impl Drop for Muxer {
    fn drop(&mut self) {
        self.close();
    }
}

/// Options for FFmpeg, which has to be freed.
fn dictionary(entries: &[(&CStr, &CStr)]) -> *mut AVDictionary {
    let mut dictionary = std::ptr::null_mut();
    for (key, value) in entries {
        unsafe { av_dict_set(&mut dictionary, key.as_ptr(), value.as_ptr(), 0) };
    }
    dictionary
}

/// A file being read.
pub(crate) struct Input(*mut AVFormatContext);

impl Input {
    pub(crate) fn as_ptr(&self) -> *mut AVFormatContext {
        self.0
    }

    pub(crate) fn open(path: &str) -> Result<Self, String> {
        let path = CString::new(path).map_err(|e| e.to_string())?;
        let mut file = std::ptr::null_mut();
        let ret = unsafe { avformat_open_input(&mut file, path.as_ptr(), std::ptr::null(), std::ptr::null_mut()) };
        if ret < 0 {
            return Err(format!("it cannot be read (code {})", ret));
        }
        // The header says all a copy needs. Looking into the streams for more
        // would decode what may be damaged.
        Ok(Self(file))
    }

    pub(crate) fn streams(&self) -> &[*mut AVStream] {
        unsafe {
            match (*self.0).nb_streams {
                0 => &[],
                count => std::slice::from_raw_parts((*self.0).streams, count as usize),
            }
        }
    }
}

impl Drop for Input {
    fn drop(&mut self) {
        unsafe { avformat_close_input(&mut self.0) };
    }
}

/// Writes a recording that consists of fragments, or was cut off by a crash,
/// again as an ordinary MP4. Leaves it alone if that fails.
pub fn repair(path: &str) -> Result<(), String> {
    let copy = format!("{}.part", path);
    let result = copy_streams(path, &copy, Some(c"mp4"), None).and_then(|()| std::fs::rename(&copy, path).map_err(|e| e.to_string()));
    if result.is_err() {
        let _ = std::fs::remove_file(&copy);
    }
    result
}

/// Copies the part of a file from `start` to `end`, in seconds, to a new one
/// of the same kind. It begins at the keyframe before `start`.
pub(crate) fn copy_part(from: &str, to: &str, start: f32, end: f32) -> Result<(), String> {
    copy_streams(from, to, None, Some(Part { start: (start.max(0.0) as f64 * 1e6) as i64, end: (end as f64 * 1e6) as i64 }))
}

/// In microseconds from the beginning of the file.
struct Part {
    start: i64,
    end: i64,
}

/// `format` is guessed from the name of the copy if it is not given.
fn copy_streams(from: &str, to: &str, format: Option<&CStr>, part: Option<Part>) -> Result<(), String> {
    let input = Input::open(from)?;
    let is_picture = |stream: *mut AVStream| unsafe { (*(*stream).codecpar).codec_type == AVMediaType::AVMEDIA_TYPE_VIDEO };
    let picture = input.streams().iter().position(|stream| is_picture(*stream));
    // Players count from the first picture. The sound can begin a moment
    // before it.
    let begins = unsafe {
        let (time, time_base) = match picture {
            Some(index) => ((*input.streams()[index]).start_time, (*input.streams()[index]).time_base),
            None => ((*input.0).start_time, AVRational { num: 1, den: 1_000_000 }),
        };
        if time == AV_NOPTS_VALUE { 0 } else { micros(time, time_base) }
    };
    // Where the copy begins, once it is known.
    let mut from_here = None;
    if let Some(part) = &part {
        unsafe { av_seek_frame(input.0, -1, begins + part.start, AVSEEK_FLAG_BACKWARD as i32) };
        from_here = picture.is_none().then_some(begins + part.start);
    }
    let unused = AVRational { num: 1, den: 1 };
    let mut output = Muxer::create(to, format, TimeBases { video: unused, audio: unused })?;
    let mut copies = Vec::new();
    for &stream in input.streams() {
        unsafe {
            let copy = output.add_stream((*stream).codecpar, (*stream).time_base)?;
            (*(*copy).codecpar).codec_tag = 0;
            av_dict_copy(&mut (*copy).metadata, (*stream).metadata, 0);
            // Read as "name", but only written if it is called "title".
            let name = av_dict_get((*stream).metadata, c"name".as_ptr(), std::ptr::null(), 0);
            if !name.is_null() {
                av_dict_set(&mut (*copy).metadata, c"title".as_ptr(), (*name).value, 0);
            }
            copies.push(copy);
        }
    }
    output.begin(to, &[], &[(c"movflags", c"+faststart")])?;

    let mut copied = false;
    // The last packet of a stream can be cut off in the middle.
    let mut broken = vec![false; copies.len()];
    let mut over = vec![false; copies.len()];
    while !over.iter().all(|over| *over) {
        unsafe {
            let packet = Packet::new(av_packet_alloc());
            if packet.ptr.is_null() {
                return Err("out of memory".into());
            }
            if av_read_frame(input.0, packet.ptr) < 0 {
                break;
            }
            let index = packet.stream_index() as usize;
            let Some(&copy) = copies.get(index) else { continue };
            broken[index] |= ((*packet.ptr).flags & AV_PKT_FLAG_CORRUPT) != 0;
            if broken[index] {
                continue;
            }
            let time_base = (*input.streams()[index]).time_base;
            if let Some(part) = &part {
                let raw = &mut *packet.ptr;
                let at = micros(if raw.pts == AV_NOPTS_VALUE { raw.dts } else { raw.pts }, time_base);
                if from_here.is_none() && Some(index) == picture && packet.is_keyframe() {
                    from_here = Some(at);
                }
                over[index] |= at >= begins + part.end;
                let Some(first) = from_here.filter(|first| at >= *first && !over[index]) else { continue };
                let shift = av_rescale_q(first, AVRational { num: 1, den: 1_000_000 }, time_base);
                for time in [&mut raw.pts, &mut raw.dts] {
                    if *time != AV_NOPTS_VALUE {
                        *time -= shift;
                    }
                }
            }
            av_packet_rescale_ts(packet.ptr, time_base, (*copy).time_base);
            (*packet.ptr).pos = -1;
            let ret = av_interleaved_write_frame(output.fmt_ctx, packet.ptr);
            if ret < 0 {
                return Err(format!("it cannot be written again (code {})", ret));
            }
            copied = true;
        }
    }
    if !copied {
        return Err("there is nothing in it".into());
    }
    output.end()
}

/// Names a track. Players and editors look in one of these two places.
///
/// # Safety
/// `stream` must belong to an open format context.
unsafe fn set_title(stream: *mut AVStream, title: &str) {
    let Ok(title) = CString::new(title) else { return };
    if title.is_empty() {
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

    /// The kind of every stream in a file, and its handler name.
    pub(crate) fn streams(path: &str) -> Vec<(AVMediaType, String)> {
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

    pub(crate) fn track_names(path: &str) -> Vec<String> {
        streams(path).into_iter().filter(|(kind, _)| *kind == AVMediaType::AVMEDIA_TYPE_AUDIO).map(|(_, name)| name).collect()
    }

    pub(crate) fn params() -> StreamParams {
        let of = |time_base| CodecParams { ptr: unsafe { avcodec_parameters_alloc() }, time_base };
        StreamParams { video: of(VIDEO), audio: vec![(String::new(), of(AUDIO))] }
    }
}

#[cfg(test)]
mod tests {
    use super::testing::track_names;
    use super::*;
    use crate::encoder::AudioEncoder;

    /// Two sound tracks and a picture, and what goes into them in 5 s.
    fn five_seconds() -> (StreamParams, Vec<Packet>) {
        let mut encoders = [AudioEncoder::new_with_codec(48_000, 2, "aac").unwrap(), AudioEncoder::new_with_codec(48_000, 2, "aac").unwrap()];
        let mut params = testing::params();
        unsafe {
            let video = &mut *params.video.ptr;
            video.codec_type = AVMediaType::AVMEDIA_TYPE_VIDEO;
            video.codec_id = AVCodecID::AV_CODEC_ID_MJPEG;
            (video.width, video.height) = (64, 64);
            params.audio = ["Game", "Voice"]
                .iter()
                .zip(&encoders)
                .map(|(title, encoder)| (title.to_string(), CodecParams::copy_from(encoder.codec_ctx()).unwrap()))
                .collect();
        }
        let mut packets = Vec::new();
        for frame in 0..5 * 60 {
            let picture = testing::packet(0, frame, frame % 60 == 0);
            unsafe {
                assert!(av_grow_packet(picture.ptr, 100) >= 0);
                std::ptr::write_bytes((*picture.ptr).data, 1, 100);
            }
            packets.push(picture);
            for (track, encoder) in encoders.iter_mut().enumerate() {
                for mut sound in encoder.encode_pcm_at(frame * 800, &[0.1; 1600]).unwrap() {
                    sound.set_stream_index(1 + track as i32);
                    packets.push(sound);
                }
            }
        }
        (params, packets)
    }

    /// A file in a folder of its own, removed when dropped.
    struct Scratch(std::path::PathBuf);

    impl Scratch {
        fn new(name: &str) -> Self {
            let folder = std::env::temp_dir().join(format!("scythe-muxer-{}-{}", name, std::process::id()));
            std::fs::create_dir_all(&folder).unwrap();
            Self(folder)
        }

        fn path(&self, name: &str) -> String {
            self.0.join(name).to_str().unwrap().to_string()
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// The boxes a file consists of.
    fn boxes(path: &str) -> Vec<String> {
        let file = std::fs::read(path).unwrap();
        let (mut at, mut boxes) = (0, Vec::new());
        while at + 8 <= file.len() {
            let size = u32::from_be_bytes(file[at..at + 4].try_into().unwrap()) as usize;
            boxes.push(String::from_utf8_lossy(&file[at + 4..at + 8]).to_string());
            if size < 8 {
                break;
            }
            at += size;
        }
        boxes
    }

    #[test]
    fn test_every_sound_track_is_in_the_file_with_its_name() {
        let folder = Scratch::new("tracks");
        let path = folder.path("a.mp4");
        let (params, packets) = five_seconds();
        let mut file = Muxer::new(&path, &params).unwrap();
        packets.iter().for_each(|packet| file.write_packet(packet).unwrap());
        file.finalize().unwrap();
        assert_eq!(track_names(&path), ["Game", "Voice"]);
    }

    /// The index of an MP4 is written at the end. When the daemon crashed, an
    /// hour of recording could not be opened.
    #[test]
    fn test_a_recording_survives_a_crash() {
        let folder = Scratch::new("crash");
        let (path, left) = (folder.path("a.mp4"), folder.path("left.mp4"));
        let (params, packets) = five_seconds();
        let mut file = Muxer::recording(&path, &params).unwrap();
        packets.iter().for_each(|packet| file.write_packet(packet).unwrap());
        // What a crash at this moment leaves on the disk.
        std::fs::copy(&path, &left).unwrap();
        repair(&left).unwrap();
        assert_eq!(track_names(&left), ["Game", "Voice"]);
        let boxes = boxes(&left);
        assert!(!boxes.contains(&"moof".to_string()), "still in fragments: {:?}", boxes);
        let input = Input::open(&left).unwrap();
        let picture = input.streams()[0];
        let seconds = unsafe { micros((*picture).duration, (*picture).time_base) } as f64 / 1e6;
        assert!(seconds > 3.5, "only {} of 5 s are left", seconds);
    }

    /// Fragments are for a crash only. Not every player can seek in them.
    #[test]
    fn test_a_finished_recording_is_an_ordinary_file() {
        let folder = Scratch::new("whole");
        let path = folder.path("a.mp4");
        let (params, packets) = five_seconds();
        let mut file = Muxer::recording(&path, &params).unwrap();
        packets.iter().for_each(|packet| file.write_packet(packet).unwrap());
        file.finalize().unwrap();
        let boxes = boxes(&path);
        assert!(boxes.contains(&"moov".to_string()) && !boxes.contains(&"moof".to_string()), "{:?}", boxes);
        assert_eq!(track_names(&path), ["Game", "Voice"]);
        assert!(file.write_packet(&packets[0]).is_err(), "wrote to a finished file");
    }

    #[test]
    fn test_a_file_that_cannot_be_repaired_is_left_alone() {
        let folder = Scratch::new("junk");
        let path = folder.path("a.mp4");
        std::fs::write(&path, b"not a recording").unwrap();
        assert!(repair(&path).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"not a recording");
        assert_eq!(std::fs::read_dir(&folder.0).unwrap().count(), 1, "left something behind");
    }

    /// Streaming servers take one sound track.
    #[test]
    fn test_a_livestream_gets_the_first_track_only() {
        let mut params = testing::params();
        params.audio.extend(testing::params().audio);
        assert_eq!(params.with_first_track_only().audio.len(), 1);
    }
}
