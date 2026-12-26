//! Looking at saved videos: how long they are, a picture from them, and
//! copying a part. With the FFmpeg this program is linked to, so that no
//! other program has to be installed.

use crate::muxer::{Input, copy_part};
use ffmpeg_next::ffi::*;
use std::path::Path;
use std::ptr;

/// A picture in memory, four bytes per pixel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Picture {
    pub width: usize,
    pub height: usize,
    pub rgba: Vec<u8>,
}

const WIDTH: i32 = 640;

/// Frames to decode at most on the way to a picture. Recordings have a
/// keyframe every second; a file without any must not take for ever.
const MOST_FRAMES: u32 = 1000;

fn open(path: &Path) -> Result<Input, String> {
    let input = Input::open(path.to_str().ok_or("the name of the file cannot be read")?)?;
    // Not every kind of file says everything in its header.
    unsafe { avformat_find_stream_info(input.as_ptr(), ptr::null_mut()) };
    Ok(input)
}

/// How long a video is, in seconds.
pub fn length(path: &Path) -> Option<f32> {
    let input = open(path).ok()?;
    let duration = unsafe { (*input.as_ptr()).duration };
    (duration > 0).then(|| duration as f32 / AV_TIME_BASE as f32)
}

/// Copies the part from `start` to `end`, in seconds, without encoding it
/// again. It begins at the keyframe before `start`.
pub fn cut(from: &Path, to: &Path, start: f32, end: f32) -> Result<(), String> {
    let name = |path: &Path| path.to_str().map(str::to_string).ok_or("the name of the file cannot be read");
    let result = copy_part(&name(from)?, &name(to)?, start, end);
    if result.is_err() {
        let _ = std::fs::remove_file(to);
    }
    result
}

struct Decoder(*mut AVCodecContext);

impl Drop for Decoder {
    fn drop(&mut self) {
        unsafe { avcodec_free_context(&mut self.0) };
    }
}

struct Frame(*mut AVFrame);

impl Drop for Frame {
    fn drop(&mut self) {
        unsafe { av_frame_free(&mut self.0) };
    }
}

struct Packet(*mut AVPacket);

impl Drop for Packet {
    fn drop(&mut self) {
        unsafe { av_packet_free(&mut self.0) };
    }
}

/// A picture from a video, `at` seconds in, 640 pixels wide.
pub fn still(path: &Path, at: f32) -> Option<Picture> {
    let input = open(path).ok()?;
    unsafe {
        let mut codec = ptr::null();
        let index = av_find_best_stream(input.as_ptr(), AVMediaType::AVMEDIA_TYPE_VIDEO, -1, -1, &mut codec, 0);
        if index < 0 || codec.is_null() {
            return None;
        }
        let stream = input.streams()[index as usize];
        let decoder = Decoder(avcodec_alloc_context3(codec));
        if decoder.0.is_null() || avcodec_parameters_to_context(decoder.0, (*stream).codecpar) < 0 {
            return None;
        }
        (*decoder.0).thread_count = 0;
        if avcodec_open2(decoder.0, codec, ptr::null_mut()) < 0 {
            return None;
        }

        let begins = if (*stream).start_time == AV_NOPTS_VALUE { 0 } else { (*stream).start_time };
        let wanted = begins + (at.max(0.0) as f64 * (*stream).time_base.den as f64 / (*stream).time_base.num.max(1) as f64) as i64;
        av_seek_frame(input.as_ptr(), index, wanted, AVSEEK_FLAG_BACKWARD as i32);

        let (frame, next, packet) = (Frame(av_frame_alloc()), Frame(av_frame_alloc()), Packet(av_packet_alloc()));
        if frame.0.is_null() || next.0.is_null() || packet.0.is_null() {
            return None;
        }
        // The last picture that is not later than the time asked for.
        let mut decoded = 0;
        let mut reading = true;
        'file: while reading {
            reading = av_read_frame(input.as_ptr(), packet.0) >= 0;
            if reading && (*packet.0).stream_index != index {
                av_packet_unref(packet.0);
                continue;
            }
            // Without a packet it hands out what it still holds.
            avcodec_send_packet(decoder.0, if reading { packet.0 } else { ptr::null() });
            av_packet_unref(packet.0);
            while avcodec_receive_frame(decoder.0, next.0) >= 0 {
                if decoded > 0 && (*next.0).best_effort_timestamp > wanted {
                    break 'file;
                }
                av_frame_unref(frame.0);
                av_frame_move_ref(frame.0, next.0);
                decoded += 1;
                if decoded >= MOST_FRAMES {
                    break 'file;
                }
            }
        }
        if decoded > 0 { scaled(&*frame.0) } else { None }
    }
}

/// # Safety
/// `frame` must hold a decoded picture.
unsafe fn scaled(frame: &AVFrame) -> Option<Picture> {
    if frame.width <= 0 || frame.height <= 0 {
        return None;
    }
    let height = ((WIDTH as i64 * frame.height as i64 / frame.width as i64).clamp(2, 4096) / 2 * 2) as i32;
    unsafe {
        let format: AVPixelFormat = std::mem::transmute(frame.format);
        let context = sws_getContext(
            frame.width,
            frame.height,
            format,
            WIDTH,
            height,
            AVPixelFormat::AV_PIX_FMT_RGBA,
            2, // SWS_BILINEAR
            ptr::null_mut(),
            ptr::null_mut(),
            ptr::null_mut(),
        );
        if context.is_null() {
            return None;
        }
        let matrix = if frame.colorspace == AVColorSpace::AVCOL_SPC_BT709 { SWS_CS_ITU709 } else { SWS_CS_DEFAULT };
        let matrix = sws_getCoefficients(matrix);
        let full = (frame.color_range == AVColorRange::AVCOL_RANGE_JPEG) as i32;
        sws_setColorspaceDetails(context, matrix, full, matrix, 1, 0, 1 << 16, 1 << 16);
        let mut rgba = vec![0u8; WIDTH as usize * height as usize * 4];
        let planes = [rgba.as_mut_ptr(), ptr::null_mut(), ptr::null_mut(), ptr::null_mut()];
        let strides = [WIDTH * 4, 0, 0, 0];
        let source = frame.data.as_ptr() as *const *const u8;
        let rows = sws_scale(context, source, frame.linesize.as_ptr(), 0, frame.height, planes.as_ptr(), strides.as_ptr());
        sws_freeContext(context);
        (rows == height).then_some(Picture { width: WIDTH as usize, height: height as usize, rgba })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capture::target::View;
    use crate::config::ScytheConfig;
    use crate::encoder::{AudioEncoder, VideoEncoder, VideoOptions};
    use crate::muxer::{Muxer, StreamParams};
    use std::path::PathBuf;

    /// Three seconds in red, green and blue, with two sound tracks.
    fn traffic_light(name: &str) -> (PathBuf, PathBuf) {
        let folder = std::env::temp_dir().join(format!("scythe-clip-{}-{}", name, std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let path = folder.join("clip with spaces.mp4");
        let config = ScytheConfig { fps: 30, ..ScytheConfig::default() };
        let mut video = VideoEncoder::open(VideoOptions::from_config(&config, (320, 180))).unwrap();
        let mut sound = [0, 1].map(|_| AudioEncoder::new_with_codec(48_000, 2, "aac").unwrap());
        let tracks = ["Game", "Voice"].iter().zip(&sound).map(|(title, encoder)| (title.to_string(), encoder.codec_ctx().cast_const()));
        let params = unsafe { StreamParams::copy_from(video.codec_ctx(), tracks.collect()) }.unwrap();
        let mut file = Muxer::new(path.to_str().unwrap(), &params).unwrap();
        for frame in 0..90i64 {
            let bgrx = [[0, 0, 255, 255], [0, 255, 0, 255], [255, 0, 0, 255]][frame as usize / 30];
            let picture = crate::capture::Frame::Raw { width: 320, height: 180, stride: 1280, data: std::sync::Arc::new(bgrx.repeat(320 * 180)) };
            if frame % 30 == 0 {
                video.force_keyframe();
            }
            for mut packet in video.encode_frame(&picture, &View::whole(320, 180), frame).unwrap() {
                packet.set_stream_index(0);
                file.write_packet(&packet).unwrap();
            }
            for (track, encoder) in sound.iter_mut().enumerate() {
                for mut packet in encoder.encode_pcm_at(frame * 1600, &[0.1; 3200]).unwrap() {
                    packet.set_stream_index(1 + track as i32);
                    file.write_packet(&packet).unwrap();
                }
            }
        }
        file.finalize().unwrap();
        (folder, path)
    }

    fn middle(picture: &Picture) -> [bool; 3] {
        let at = (picture.height / 2 * picture.width + picture.width / 2) * 4;
        [0, 1, 2].map(|channel| picture.rgba[at + channel] > 128)
    }

    #[test]
    fn test_a_picture_is_from_the_moment_asked_for() {
        let (folder, path) = traffic_light("still");
        let length = length(&path);
        let pictures = [0.0, 1.5, 2.5, 60.0].map(|at| still(&path, at));
        std::fs::remove_dir_all(&folder).unwrap();
        assert!(length.is_some_and(|seconds| (2.8..3.2).contains(&seconds)), "{:?}", length);
        let pictures = pictures.map(|picture| picture.expect("no picture"));
        assert_eq!((pictures[0].width, pictures[0].height, pictures[0].rgba.len()), (640, 360, 640 * 360 * 4));
        let (red, green, blue) = ([true, false, false], [false, true, false], [false, false, true]);
        assert_eq!(pictures.each_ref().map(middle), [red, green, blue, blue], "the last one is past the end");
    }

    #[test]
    fn test_a_part_keeps_its_pictures_and_tracks() {
        let (folder, path) = traffic_light("cut");
        let copy = folder.join("cut.mp4");
        cut(&path, &copy, 1.0, 2.0).unwrap();
        let (length, first, last) = (length(&copy), still(&copy, 0.0), still(&copy, 0.9));
        let tracks = crate::muxer::testing::track_names(copy.to_str().unwrap());
        std::fs::remove_dir_all(&folder).unwrap();
        assert!(length.is_some_and(|seconds| (0.9..1.2).contains(&seconds)), "{:?}", length);
        assert_eq!([first.unwrap(), last.unwrap()].each_ref().map(middle), [[false, true, false]; 2], "other pictures than the green ones");
        assert_eq!(tracks, ["Game", "Voice"]);
    }

    #[test]
    fn test_a_file_that_is_no_video_is_no_trouble() {
        let folder = std::env::temp_dir().join(format!("scythe-clip-junk-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let (path, copy) = (folder.join("junk.mp4"), folder.join("copy.mp4"));
        std::fs::write(&path, vec![7; 5000]).unwrap();
        let found = (length(&path), still(&path, 0.0), cut(&path, &copy, 0.0, 1.0).is_err());
        let left = copy.exists();
        std::fs::remove_dir_all(&folder).unwrap();
        assert_eq!(found, (None, None, true));
        assert!(!left, "a broken copy was left behind");
    }
}
