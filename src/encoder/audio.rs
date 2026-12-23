//! Audio encoding: Opus or AAC.

use super::ffi::{AvFrame, Codec, check};
use crate::ring::Packet;
use ffmpeg_next::ffi::*;
use std::ffi::c_void;
use std::ptr;

/// Samples that can be converted at once before the buffer grows.
const STAGING_SAMPLES: i32 = 8192;

/// Converts samples to the format the encoder takes.
struct Resampler(*mut SwrContext);

impl Drop for Resampler {
    fn drop(&mut self) {
        unsafe { swr_free(&mut self.0) };
    }
}

/// Collects samples until there are enough for a frame.
struct Fifo(*mut AVAudioFifo);

impl Fifo {
    fn len(&self) -> i32 {
        unsafe { av_audio_fifo_size(self.0) }
    }
}

impl Drop for Fifo {
    fn drop(&mut self) {
        unsafe { av_audio_fifo_free(self.0) };
    }
}

pub struct AudioEncoder {
    codec: Codec,
    resampler: Resampler,
    fifo: Fifo,
    /// The frame handed to the encoder.
    frame: AvFrame,
    /// Converted samples on their way into the fifo.
    staging: AvFrame,
    next_pts: i64,
    channels: i32,
}

/// A frame for `samples` samples in the encoder's format.
fn audio_frame(codec: &mut Codec, samples: i32) -> Result<AvFrame, String> {
    let mut frame = AvFrame::new()?;
    let (raw, context) = (frame.get(), codec.get());
    raw.nb_samples = samples;
    raw.format = context.sample_fmt as i32;
    raw.sample_rate = context.sample_rate;
    unsafe {
        check(av_channel_layout_copy(&mut raw.ch_layout, &context.ch_layout), "bad channel layout")?;
        check(av_frame_get_buffer(frame.as_ptr(), 0), "cannot allocate an audio frame")?;
    }
    Ok(frame)
}

impl AudioEncoder {
    /// `codec` is "opus" or "aac". AAC is used if there is no Opus.
    pub fn new_with_codec(sample_rate: i32, channels: i32, codec: &str) -> Result<Self, String> {
        unsafe {
            let mut found: *const AVCodec = ptr::null();
            if codec.eq_ignore_ascii_case("opus") {
                found = avcodec_find_encoder_by_name(c"libopus".as_ptr());
            }
            if found.is_null() {
                found = avcodec_find_encoder(AVCodecID::AV_CODEC_ID_AAC);
            }
            if found.is_null() {
                return Err("FFmpeg has neither Opus nor AAC".into());
            }
            let is_opus = (*found).id == AVCodecID::AV_CODEC_ID_OPUS;

            let mut codec = Codec::new(found)?;
            let context = codec.get();
            context.sample_rate = sample_rate;
            context.time_base = AVRational { num: 1, den: sample_rate };
            context.sample_fmt = if is_opus { AVSampleFormat::AV_SAMPLE_FMT_FLT } else { AVSampleFormat::AV_SAMPLE_FMT_FLTP };
            context.bit_rate = if is_opus { 160_000 } else { 192_000 };
            context.flags |= AV_CODEC_FLAG_GLOBAL_HEADER as i32;
            av_channel_layout_default(&mut context.ch_layout, channels);
            codec.open()?;

            let context = codec.get();
            let mut resampler = ptr::null_mut();
            let made = swr_alloc_set_opts2(
                &mut resampler,
                &context.ch_layout,
                context.sample_fmt,
                sample_rate,
                &context.ch_layout,
                AVSampleFormat::AV_SAMPLE_FMT_FLT,
                sample_rate,
                0,
                ptr::null_mut(),
            );
            let resampler = Resampler(resampler);
            check(made, "cannot set up audio conversion")?;
            check(swr_init(resampler.0), "cannot set up audio conversion")?;

            let fifo = Fifo(av_audio_fifo_alloc(context.sample_fmt, channels, 1024 * 32));
            if fifo.0.is_null() {
                return Err("out of memory".into());
            }
            let frame_size = if context.frame_size > 0 { context.frame_size } else { 960 };
            let frame = audio_frame(&mut codec, frame_size)?;
            let staging = audio_frame(&mut codec, STAGING_SAMPLES)?;
            Ok(Self { codec, resampler, fifo, frame, staging, next_pts: 0, channels })
        }
    }

    pub fn codec_ctx(&self) -> *mut AVCodecContext {
        self.codec.as_ptr()
    }

    /// Encodes `data` with its first sample at `first_pts`, in samples.
    ///
    /// Audio that carries straight on from the previous call is encoded
    /// sample for sample. A `first_pts` beyond that is a gap in capture:
    /// encoding resumes there, and the unfinished frame from before the gap
    /// (under one frame of audio) is dropped, not joined to the audio after it.
    pub fn encode_pcm_at(&mut self, first_pts: i64, data: &[f32]) -> Result<Vec<Packet>, String> {
        if first_pts > self.next_pts + self.fifo.len() as i64 {
            unsafe { av_audio_fifo_reset(self.fifo.0) };
            self.next_pts = first_pts;
        }
        self.encode_pcm(data)
    }

    fn encode_pcm(&mut self, data: &[f32]) -> Result<Vec<Packet>, String> {
        let mut packets = Vec::new();
        let samples = data.len() as i32 / self.channels;
        if samples <= 0 {
            return Ok(packets);
        }
        if self.staging.get().nb_samples < samples {
            self.staging = audio_frame(&mut self.codec, samples)?;
        }
        unsafe {
            let input = [data.as_ptr() as *const u8, ptr::null()];
            let staging = self.staging.get();
            let converted = swr_convert(self.resampler.0, staging.data.as_mut_ptr(), samples, input.as_ptr() as *mut _, samples);
            check(converted, "audio conversion failed")?;
            let written = av_audio_fifo_write(self.fifo.0, staging.data.as_mut_ptr() as *mut *mut c_void, converted);
            check(written, "cannot queue audio")?;
        }

        let frame_size = self.frame.get().nb_samples;
        while self.fifo.len() >= frame_size {
            unsafe {
                // The encoder may still hold the previous samples.
                check(av_frame_make_writable(self.frame.as_ptr()), "cannot reuse an audio frame")?;
                let samples = self.frame.get().data.as_mut_ptr() as *mut *mut c_void;
                check(av_audio_fifo_read(self.fifo.0, samples, frame_size), "cannot read queued audio")?;
            }
            self.frame.get().pts = self.next_pts;
            self.next_pts += frame_size as i64;
            self.codec.encode(&self.frame, &mut packets)?;
        }
        Ok(packets)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_encoders_write_a_global_header() {
        for codec in ["opus", "aac"] {
            let mut encoder = AudioEncoder::new_with_codec(48000, 2, codec).unwrap();
            assert!(encoder.codec.get().extradata_size > 0, "{} files would lack their header", codec);
        }
    }

    /// Without Opus the encoder falls back to AAC, which would hide here.
    #[test]
    fn test_opus_is_opus() {
        let mut encoder = AudioEncoder::new_with_codec(48000, 2, "opus").unwrap();
        assert_eq!(encoder.codec.get().codec_id, AVCodecID::AV_CODEC_ID_OPUS);
    }

    #[test]
    fn test_audio_encode_sine_wave() {
        let mut enc = AudioEncoder::new_with_codec(48000, 2, "aac").expect("AudioEncoder creation");
        // Generate 48000 stereo samples of 440Hz sine wave (1.0s)
        let mut pcm = Vec::with_capacity(48000 * 2);
        for i in 0..48000 {
            let val = ((i as f32 * 440.0 * 2.0 * std::f32::consts::PI) / 48000.0).sin() * 0.8;
            pcm.push(val); // L
            pcm.push(val); // R
        }

        let packets = enc.encode_pcm(&pcm).expect("encode_pcm");
        println!("Encoded {} AAC packets from sine wave", packets.len());
        assert!(!packets.is_empty(), "Must produce AAC packets");
        let total_size: usize = packets.iter().map(|p| unsafe { (*p.ptr).size as usize }).sum();
        println!("Total AAC packet bytes: {}", total_size);
        assert!(total_size > 1000, "AAC packets must not be empty or silence");
    }

    /// A chunk longer than the staging buffer (8192 frames, 170 ms) makes
    /// the encoder regrow it. That happens when the recorder was busy and
    /// the two-source mixer hands over everything it queued at once.
    #[test]
    fn test_chunk_larger_than_the_staging_buffer_is_encoded() {
        for codec in ["opus", "aac"] {
            let mut enc = AudioEncoder::new_with_codec(48000, 2, codec).expect("AudioEncoder creation");
            let one_second = vec![0.1f32; 48000 * 2];
            let packets = enc.encode_pcm(&one_second).expect("encode_pcm");
            assert!(packets.len() >= 40, "{}: 1 s of audio produced {} packets", codec, packets.len());
        }
    }

    /// Audio that comes back after capture was down must be stamped where
    /// it was captured. Counting on from the last sample put it 20 s early
    /// here, which is how a recording made after unmuting lost its sound.
    #[test]
    fn test_audio_after_a_gap_is_stamped_at_its_capture_time() {
        for codec in ["opus", "aac"] {
            let mut enc = AudioEncoder::new_with_codec(48000, 2, codec).expect("AudioEncoder creation");
            let one_second = vec![0.1f32; 48000 * 2];

            let before = enc.encode_pcm_at(0, &one_second).expect("encode before the gap");
            // Capture was down for 20 s.
            let resume: i64 = 21 * 48000;
            let after = enc.encode_pcm_at(resume, &one_second).expect("encode after the gap");

            // An encoder may hold a frame back, so a packet from before the
            // gap can come out of the second call. Split by pts, not by call.
            let stamps: Vec<i64> = before.iter().chain(after.iter()).map(|p| p.pts()).collect();
            assert!(stamps.windows(2).all(|w| w[1] > w[0]), "{}: pts not increasing: {:?}", codec, stamps);
            let resumed: Vec<i64> = stamps.iter().copied().filter(|&pts| pts >= 2 * 48000).collect();
            assert!(
                !resumed.is_empty(),
                "{}: audio captured at pts {} was stamped no later than {}",
                codec, resume, stamps.last().copied().unwrap_or(0)
            );
            assert!(
                (resumed[0] - resume).abs() <= 4096,
                "{}: audio captured at pts {} was stamped {}",
                codec, resume, resumed[0]
            );
        }
    }

    /// Audio that carries straight on must stay sample-exact: no samples
    /// dropped and no gap between chunks.
    #[test]
    fn test_contiguous_audio_is_encoded_without_gaps() {
        let mut enc = AudioEncoder::new_with_codec(48000, 2, "opus").expect("AudioEncoder creation");
        let chunk = vec![0.1f32; 480 * 2];
        let mut stamps = Vec::new();
        // Starts 5 s into the timeline, then 2 s of 10 ms chunks back to back.
        let start: i64 = 5 * 48000;
        for i in 0..200i64 {
            for p in enc.encode_pcm_at(start + i * 480, &chunk).expect("encode") {
                stamps.push(p.pts());
            }
        }
        assert!((stamps[0] - start).abs() <= 4096, "audio starting at pts {} was stamped {}", start, stamps[0]);
        assert!(
            stamps.windows(2).all(|w| w[1] - w[0] == 960),
            "20 ms Opus frames are not back to back: {:?}",
            &stamps[..stamps.len().min(8)]
        );
        assert!(stamps.len() >= 98, "2 s of audio produced only {} packets", stamps.len());
    }
}
