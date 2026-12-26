//! Timestamps for video frames and audio chunks, on one shared timeline.

use std::time::Duration;

/// Assigns presentation timestamps, in frame units, to encoded video frames.
///
/// Timestamps sit on the pipeline timeline (frames since capture started),
/// which AudioPtsClock keeps audio on as well; the replay saver pairs the
/// two by absolute time.
///
/// The daemon does not encode while idle. The first frame after an idle
/// stretch therefore takes its timeline value directly, so the jump across
/// the idle time falls before that frame rather than after it. Recording
/// and replay both cut from that frame (a forced keyframe), so no gap
/// reaches the file. Pinning the first frame to 0 instead put the whole
/// idle period between the opening keyframe and the next frame.
pub(super) struct VideoPtsClock {
    last: i64,
}

impl VideoPtsClock {
    pub(super) fn new() -> Self {
        Self { last: -1 }
    }

    /// `elapsed` is the time since the capture pipeline started.
    pub(super) fn next(&mut self, elapsed: Duration, fps: u32) -> i64 {
        self.last = self.peek(elapsed, fps);
        self.last
    }

    #[cfg(test)]
    pub(super) fn last(&self) -> i64 {
        self.last
    }

    /// The pts a frame would get now. Every frame so far has a lower one, and
    /// every later one has this or more.
    pub(super) fn peek(&self, elapsed: Duration, fps: u32) -> i64 {
        let raw_pts = (elapsed.as_secs_f64() * fps as f64).round() as i64;
        // Follow real time across a stall so video stays in step with audio,
        // but within a few frames prefer strictly consecutive values: frames
        // arriving early or late by jitter must not repeat or skip a pts.
        if self.last < 0 || raw_pts > self.last + 4 { raw_pts } else { self.last + 1 }
    }

    /// Lower bound for the pts of the next frame this clock will issue.
    pub(super) fn next_floor(&self, elapsed: Duration, fps: u32) -> i64 {
        let raw_pts = (elapsed.as_secs_f64() * fps as f64).round() as i64;
        raw_pts.min(self.last + 1).max(0)
    }
}

/// How far audio may sit from the timeline before the clock corrects it.
pub(super) const AUDIO_DRIFT_LIMIT_MS: i64 = 60;

/// Assigns presentation timestamps, in samples, to captured audio chunks,
/// on the timeline video uses (time since the capture pipeline started).
///
/// The first chunk is placed by its arrival time. After that chunks follow
/// each other sample for sample, because arrival times jitter by tens of
/// milliseconds and a burst arrives all at once after the recorder was
/// busy. A chunk can arrive late but never early, so the smallest lateness
/// seen over a second of audio is how far the pts really is from the
/// timeline. Past the limit, a pts that is behind jumps forward (samples
/// were lost) and a pts that is ahead waits while chunks are dropped (the
/// source runs fast).
pub(super) struct AudioPtsClock {
    sample_rate: i64,
    /// pts of the next sample, once the first chunk has been placed.
    next: Option<i64>,
    /// No pts below this is issued, so pts keeps increasing across restarts.
    floor: i64,
    /// Samples still to drop to bring a pts that ran ahead back in line.
    shed: i64,
    window_frames: i64,
    window_min_lateness: i64,
}

impl AudioPtsClock {
    pub(super) fn new(sample_rate: u32) -> Self {
        Self {
            sample_rate: sample_rate.max(1) as i64,
            next: None,
            floor: 0,
            shed: 0,
            window_frames: 0,
            window_min_lateness: i64::MAX,
        }
    }

    fn reset_window(&mut self) {
        self.window_frames = 0;
        self.window_min_lateness = i64::MAX;
    }

    /// `elapsed` is the time since the capture pipeline started, taken when
    /// the chunk of `frames` sample frames arrived. Returns the pts of the
    /// chunk's first sample, or None when the chunk must not be encoded.
    pub(super) fn stamp(&mut self, elapsed: Duration, frames: usize) -> Option<i64> {
        let frames = frames as i64;
        if frames == 0 {
            return None;
        }
        let arrived = (elapsed.as_secs_f64() * self.sample_rate as f64).round() as i64 - frames;

        let Some(mut next) = self.next else {
            // Captured before the timeline began: it has no position on it.
            if arrived < 0 {
                return None;
            }
            let pts = arrived.max(self.floor);
            self.next = Some(pts + frames);
            self.reset_window();
            return Some(pts);
        };

        if self.shed > 0 {
            self.shed -= frames;
            return None;
        }

        self.window_min_lateness = self.window_min_lateness.min(arrived - next);
        self.window_frames += frames;
        if self.window_frames >= self.sample_rate {
            let lateness = self.window_min_lateness;
            let limit = self.sample_rate * AUDIO_DRIFT_LIMIT_MS / 1000;
            self.reset_window();
            if lateness > limit {
                next += lateness;
            } else if lateness < -limit {
                self.shed = -lateness - frames;
                return None;
            }
        }

        self.next = Some(next + frames);
        Some(next)
    }

    /// Called when audio capture has been stopped and started again: the
    /// next chunk is placed by its arrival time, like the first one.
    pub(super) fn restart(&mut self) {
        if let Some(next) = self.next.take() {
            self.floor = next;
        }
        self.shed = 0;
        self.reset_window();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: u32 = 48_000;
    const CHUNK: usize = 480;

    /// The first frame encoded after the daemon has been idle must not be
    /// followed by a jump to the wall-clock frame index. Recording starts on
    /// that first keyframe, so any gap between it and the next frame ends up
    /// inside the file as a frozen stretch as long as the idle period.
    #[test]
    fn test_first_frame_after_idle_has_no_pts_gap() {
        let fps = 60;
        // Daemon started, then sat idle for 15 s before the first record.
        let idle = std::time::Duration::from_secs(15);
        let mut clock = VideoPtsClock::new();

        let first = clock.next(idle, fps);
        let second = clock.next(idle + std::time::Duration::from_millis(16), fps);
        let third = clock.next(idle + std::time::Duration::from_millis(33), fps);

        assert_eq!(second - first, 1, "frame after the first keyframe jumped from {} to {}", first, second);
        assert_eq!(third - second, 1);
    }

    /// Audio timestamps sit on the pipeline timeline, and replay save
    /// pairs audio with the opening keyframe by absolute time. Video must stay
    /// on that same timeline from its very first frame, or a replay picks
    /// audio from before the keyframe and plays out of sync.
    #[test]
    fn test_video_pts_stays_on_the_pipeline_timeline() {
        let fps = 60;
        let mut clock = VideoPtsClock::new();
        for t_ms in [15_000u64, 15_016, 15_033, 20_000, 20_016] {
            let pts = clock.next(std::time::Duration::from_millis(t_ms), fps);
            let expected = (t_ms as f64 / 1000.0 * fps as f64).round() as i64;
            assert!(
                (pts - expected).abs() <= 4,
                "frame at {} ms got pts {}, pipeline timeline says {}",
                t_ms, pts, expected
            );
        }
    }

    /// A genuine stall while encoding (the encoder was busy, the capture
    /// source paused) should still advance PTS by real time, so audio and
    /// video stay in sync across the stall.
    #[test]
    fn test_stall_during_encoding_advances_by_real_time() {
        let fps = 60;
        let mut clock = VideoPtsClock::new();
        let start = std::time::Duration::from_secs(2);
        let a = clock.next(start, fps);
        let b = clock.next(start + std::time::Duration::from_millis(16), fps);
        // One second with no frames, then encoding resumes.
        let c = clock.next(start + std::time::Duration::from_millis(1016), fps);
        assert_eq!(b - a, 1);
        assert!((c - b - 60).abs() <= 1, "a 1 s stall should advance ~60 frames, got {}", c - b);
    }

    /// Frames that arrive faster than the frame interval must still produce
    /// strictly increasing PTS, or the muxer rejects them as non-monotonic.
    #[test]
    fn test_pts_strictly_increasing_when_frames_arrive_early() {
        let fps = 60;
        let mut clock = VideoPtsClock::new();
        let t = std::time::Duration::from_secs(1);
        let a = clock.next(t, fps);
        let b = clock.next(t, fps);
        let c = clock.next(t + std::time::Duration::from_millis(1), fps);
        assert!(b > a && c > b, "pts must increase: {} {} {}", a, b, c);
    }

    /// A later segment, started after the pipeline sat idle, may jump across
    /// the idle stretch on its first frame (the forced keyframe the segment
    /// is cut from), but must run consecutively after it and must never go
    /// backwards, since the encoder keeps one timeline for its lifetime.
    #[test]
    fn test_later_segment_after_idle_has_no_gap_after_its_first_frame() {
        let fps = 60;
        let mut clock = VideoPtsClock::new();
        let _ = clock.next(std::time::Duration::from_secs(1), fps);
        let prev = clock.next(std::time::Duration::from_millis(1016), fps);
        // 29 s with nothing encoded, then the next recording starts.
        let first = clock.next(std::time::Duration::from_secs(30), fps);
        let second = clock.next(std::time::Duration::from_millis(30_016), fps);
        assert!(first > prev, "timeline went backwards: {} after {}", first, prev);
        assert_eq!(second - first, 1, "gap after the segment's first frame: {} -> {}", first, second);
    }

    /// The ring gate is armed with next_floor() at the resume. Every frame
    /// issued before the pause must sit below it, or a stale keyframe from
    /// the encoder's queue passes the gate.
    #[test]
    fn test_next_floor_after_a_pause_is_above_every_earlier_frame() {
        let ms = std::time::Duration::from_millis;
        let mut clock = VideoPtsClock::new();
        let mut issued = Vec::new();
        for i in 0..120u64 {
            issued.push(clock.next(ms(i * 1000 / 60), 60));
        }
        // Paused for 5 s, then resumed.
        let floor = clock.next_floor(ms(2000 + 5000), 60);
        assert!(issued.iter().all(|&p| p < floor), "floor {} is not above the last frame {}", floor, issued.last().unwrap());
        let first_after = clock.next(ms(2000 + 5000), 60);
        assert!(first_after >= floor, "the first frame after the resume ({}) sits below the gate ({})", first_after, floor);
    }

    fn ms(v: u64) -> std::time::Duration {
        std::time::Duration::from_millis(v)
    }

    /// Where on the pipeline timeline, in samples, a chunk of `frames` that
    /// finished arriving at `elapsed` begins.
    fn timeline_pts(elapsed: std::time::Duration, frames: usize) -> i64 {
        (elapsed.as_secs_f64() * RATE as f64).round() as i64 - frames as i64
    }

    /// Feeds one chunk every 10 ms from `from_ms` up to `to_ms` and returns
    /// (arrival time, pts) for every chunk the clock accepted.
    fn feed_steady(clock: &mut AudioPtsClock, from_ms: u64, to_ms: u64) -> Vec<(std::time::Duration, i64)> {
        let mut out = Vec::new();
        let mut t = from_ms;
        while t < to_ms {
            if let Some(pts) = clock.stamp(ms(t), CHUNK) {
                out.push((ms(t), pts));
            }
            t += 10;
        }
        out
    }

    /// How far, in milliseconds, the last accepted chunk sits from the
    /// position its arrival time gives it. Positive: audio is stamped late.
    fn last_offset_ms(stamped: &[(std::time::Duration, i64)]) -> i64 {
        let (at, pts) = *stamped.last().expect("no chunk was accepted");
        (pts - timeline_pts(at, CHUNK)) * 1000 / RATE as i64
    }

    /// Audio capture starts before the capture source and the encoder are
    /// set up, so the first chunks the recorder sees were captured before
    /// its clock started. Counting them from pts 0 shifted all later audio
    /// by the startup time: replays played their sound late by 0.14 s,
    /// 0.72 s and 1.25 s in three measured starts.
    #[test]
    fn test_audio_from_before_the_timeline_started_is_dropped() {
        let mut clock = AudioPtsClock::new(RATE);
        assert_eq!(clock.stamp(ms(3), CHUNK), None, "a chunk captured before the timeline began was given a pts");
    }

    /// The first chunk the recorder encodes takes its place on the timeline
    /// video uses, not pts 0.
    #[test]
    fn test_first_audio_chunk_is_placed_where_it_was_captured() {
        let mut clock = AudioPtsClock::new(RATE);
        let at = ms(20_000);
        let pts = clock.stamp(at, CHUNK).expect("chunk rejected");
        assert_eq!(pts, timeline_pts(at, CHUNK));
    }

    /// Chunks never arrive exactly on time: the recorder takes them between
    /// encodes, up to 30 ms late here. Those delays must not reach the pts,
    /// or the track is full of gaps.
    #[test]
    fn test_steady_audio_is_contiguous_and_on_the_timeline() {
        let mut clock = AudioPtsClock::new(RATE);
        let mut stamped = Vec::new();
        for i in 0..500u64 {
            let late = [0u64, 7, 30, 12, 0, 22, 3][(i % 7) as usize];
            let at = ms(20_000 + i * 10 + late);
            stamped.push((at, clock.stamp(at, CHUNK).expect("chunk rejected")));
        }
        for pair in stamped.windows(2) {
            assert_eq!(pair[1].1 - pair[0].1, CHUNK as i64, "gap or overlap in steady audio at pts {}", pair[0].1);
        }
        let first_expected = timeline_pts(stamped[0].0, CHUNK);
        assert!(
            (stamped[0].1 - first_expected).abs() <= RATE as i64 * 60 / 1000,
            "steady audio starts at pts {}, the timeline says {}",
            stamped[0].1, first_expected
        );
    }

    /// The daemon ran muted for 20 s and audio was switched back on. Sample
    /// counting left the audio 20 s behind video: an 8 s recording had no
    /// audio track, a 30 s one had 11 s of audio playing 19 s early.
    #[test]
    fn test_audio_resumes_on_the_timeline_after_capture_restarts() {
        let mut clock = AudioPtsClock::new(RATE);
        let before = feed_steady(&mut clock, 1_000, 2_000);
        clock.restart();
        let after = feed_steady(&mut clock, 22_000, 23_000);
        assert!(after[0].1 > before.last().unwrap().1, "pts went backwards across the restart");
        assert!(
            last_offset_ms(&after).abs() <= 60,
            "audio is {} ms off the timeline after capture restarted",
            last_offset_ms(&after)
        );
        assert_eq!(after[0].1, timeline_pts(after[0].0, CHUNK), "the first chunk after a restart is not placed by its arrival");
    }

    /// Capture can lose samples without being restarted (the sound server
    /// drops them when the pipe is full). The audio then sits behind video
    /// for good unless the clock notices and catches up.
    #[test]
    fn test_lost_samples_are_caught_up_within_seconds() {
        let mut clock = AudioPtsClock::new(RATE);
        feed_steady(&mut clock, 1_000, 3_000);
        // 300 ms of audio never arrives.
        let after = feed_steady(&mut clock, 3_300, 6_300);
        assert!(
            last_offset_ms(&after).abs() <= 60,
            "audio is still {} ms off the timeline 3 s after samples were lost",
            last_offset_ms(&after)
        );
        for pair in after.windows(2) {
            assert!(pair[1].1 > pair[0].1, "pts went backwards while catching up");
        }
    }

    /// The recorder can be busy for hundreds of milliseconds (a GPU sync,
    /// finalising a file). The audio captured meanwhile arrives in one
    /// burst afterwards. It is complete, so nothing may be skipped or
    /// dropped, and the timeline must not move.
    #[test]
    fn test_a_burst_after_a_stall_leaves_audio_untouched() {
        let mut clock = AudioPtsClock::new(RATE);
        let mut stamped = feed_steady(&mut clock, 1_000, 3_000);
        // 400 ms stall: 40 chunks all taken at 3.4 s.
        for _ in 0..40 {
            stamped.push((ms(3_400), clock.stamp(ms(3_400), CHUNK).expect("a chunk of the burst was dropped")));
        }
        stamped.extend(feed_steady(&mut clock, 3_410, 6_400));
        assert_eq!(stamped.len(), 200 + 40 + 299, "chunks were dropped");
        for pair in stamped.windows(2) {
            assert_eq!(pair[1].1 - pair[0].1, CHUNK as i64, "the stall left a gap at pts {}", pair[0].1);
        }
        assert_eq!(stamped[0].1, timeline_pts(ms(1_000), CHUNK));
        assert!(last_offset_ms(&stamped).abs() <= 60, "audio moved {} ms off the timeline", last_offset_ms(&stamped));
    }

    /// A sound card clock that runs fast delivers more samples than real
    /// time has room for. Left alone the audio drifts later and later.
    #[test]
    fn test_audio_running_fast_is_held_to_the_timeline() {
        let mut clock = AudioPtsClock::new(RATE);
        let mut stamped = Vec::new();
        // 2% fast: a 10 ms chunk every 9.8 ms, for 30 s.
        for i in 0..3061u64 {
            let at = std::time::Duration::from_micros(1_000_000 + i * 9_800);
            if let Some(pts) = clock.stamp(at, CHUNK) {
                stamped.push((at, pts));
            }
        }
        assert!(
            last_offset_ms(&stamped).abs() <= 150,
            "audio drifted {} ms off the timeline in 30 s",
            last_offset_ms(&stamped)
        );
        for pair in stamped.windows(2) {
            assert!(pair[1].1 > pair[0].1, "pts went backwards");
        }
    }
}
