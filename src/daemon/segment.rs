//! Where a recording or livestream starts, pauses and goes on, and its
//! packets' place in it.

use crate::muxer::{TimeBases, micros};
use crate::ring::Packet;
use std::collections::VecDeque;

/// Decides which encoded packet a recording or stream segment may start on.
///
/// The encoder pipelines several frames and emits a periodic IDR, so when a
/// segment is requested a keyframe for an earlier frame may still be in
/// flight. Opening the segment on it puts a stale picture first and the
/// forced keyframe for the requested frame seconds of timeline later. Only a
/// keyframe at or after the frame current when the request arrived may open
/// the segment.
pub(super) struct SegmentStartGate {
    start_pts: i64,
}

impl SegmentStartGate {
    pub(super) fn new(start_pts: i64) -> Self {
        Self { start_pts }
    }

    pub(super) fn accepts(&self, is_keyframe: bool, pts: i64) -> bool {
        is_keyframe && pts >= self.start_pts
    }
}

/// How far a sound packet may be moved so that it follows the one before it
/// without a gap: about half a packet of Opus (20 ms) or AAC (21 ms).
const EARLY: i64 = 10_000;
const LATE: i64 = 12_000;

/// Sound packets kept while the next keyframe is on its way. More than an
/// encoder is ever behind.
const MAX_WAITING: usize = 1000;

/// A part of the capture timeline that is in the file. Everything is in
/// frames.
struct Stretch {
    start: i64,
    /// The first frame that is not in it any more. None while it goes on.
    end: Option<i64>,
    /// Where `start` is in the file.
    place: i64,
}

/// One sound track of the file.
#[derive(Default)]
struct Track {
    /// The stretch its sound belongs to at the moment.
    stretch: usize,
    /// From capture time to file time, once that stretch has sound.
    shift: Option<i64>,
    /// Where the last packet in the file ends.
    end: i64,
}

/// The timeline of a file or livestream. It starts at 0 with the first
/// keyframe the gate accepts. Pausing cuts a piece out of the capture
/// timeline, for picture and sound at the same moment.
///
/// Packets are told apart by their time, not by when they come out of the
/// encoders: those are frames behind, and picture and sound not by the same
/// amount.
pub(super) struct Segment {
    time: TimeBases,
    /// What the next stretch starts on. None while one is running or paused.
    gate: Option<SegmentStartGate>,
    stretches: Vec<Stretch>,
    tracks: Vec<Track>,
    /// The latest sound without a stretch: it may come out before the
    /// keyframe that decides where the next one starts.
    waiting: VecDeque<(usize, Packet)>,
    /// Pictures from before the pause are still in the encoder.
    tail_missing: bool,
}

impl Segment {
    /// `start_pts` is the first video pts the encoder can issue from now on.
    pub(super) fn new(start_pts: i64, time: TimeBases) -> Self {
        Self {
            time,
            gate: Some(SegmentStartGate::new(start_pts)),
            stretches: Vec::new(),
            tracks: Vec::new(),
            waiting: VecDeque::new(),
            tail_missing: false,
        }
    }

    /// Leaves out everything from `end_pts` on, the first video pts the clock
    /// has not issued yet.
    pub(super) fn pause(&mut self, end_pts: i64) {
        self.gate = None;
        if let Some(stretch) = self.stretches.last_mut()
            && stretch.end.is_none()
        {
            stretch.end = Some(end_pts);
            self.tail_missing = true;
        }
    }

    /// Goes on with the first keyframe from `start_pts` on.
    pub(super) fn resume(&mut self, start_pts: i64) {
        self.gate = Some(SegmentStartGate::new(start_pts));
    }

    /// Whether video packets are still needed. While paused only the ones
    /// from before the pause are, which need more frames to push them out of
    /// the encoder.
    pub(super) fn wants_video(&self) -> bool {
        self.tail_missing || self.gate.is_some() || self.stretches.last().is_none_or(|stretch| stretch.end.is_none())
    }

    /// What a video packet adds to the file: itself, unless it is not part
    /// of it, and any sound that was waiting for it.
    pub(super) fn video(&mut self, packet: &Packet) -> Vec<Packet> {
        let pts = packet.pts();
        if let Some(stretch) = self.stretches.last() {
            if stretch.end.is_some_and(|end| pts + 1 >= end) {
                self.tail_missing = false;
            }
            if stretch.end.is_none_or(|end| pts < end) {
                return vec![packet.rebased(stretch.start - stretch.place)];
            }
        }
        if !self.gate.as_ref().is_some_and(|gate| gate.accepts(packet.is_keyframe(), pts)) {
            return Vec::new();
        }
        self.gate = None;
        let place = self.length();
        self.stretches.push(Stretch { start: pts, end: None, place });
        let mut placed = vec![packet.rebased(pts - place)];
        for (track, sound) in std::mem::take(&mut self.waiting) {
            placed.extend(self.audio(track, &sound));
        }
        placed
    }

    /// The packet with its time in the file. None if it is not part of it, or
    /// not yet known to be.
    pub(super) fn audio(&mut self, track: usize, packet: &Packet) -> Option<Packet> {
        if self.tracks.len() <= track {
            self.tracks.resize_with(track + 1, Track::default);
        }
        let at = micros(packet.pts(), self.time.audio);
        let state = &mut self.tracks[track];
        let stretch = loop {
            match self.stretches.get(state.stretch) {
                Some(stretch) if stretch.end.is_some_and(|end| at >= micros(end, self.time.video) - EARLY) => {
                    state.stretch += 1;
                    state.shift = None;
                }
                Some(stretch) => break stretch,
                None => {
                    // Also while paused: the clock of the picture can be a
                    // few frames behind, so what comes in now may be from
                    // after the resume. What is not gets sorted out then.
                    self.waiting.push_back((track, packet.clone()));
                    if self.waiting.len() > MAX_WAITING {
                        self.waiting.pop_front();
                    }
                    return None;
                }
            }
        };
        let shift = match state.shift {
            Some(shift) => shift,
            None => {
                let into = at - micros(stretch.start, self.time.video);
                let place = micros(stretch.place, self.time.video) + into;
                let end = micros(state.end, self.time.audio);
                if place < end - EARLY {
                    return None;
                }
                // The packets do not line up with the frames. Following on
                // from the last one is off by half a packet at most, and the
                // next stretch starts from the picture again, so this does
                // not add up.
                let place = if place <= end + LATE { state.end } else { samples(place, self.time) };
                *state.shift.insert(packet.pts() - place)
            }
        };
        let placed = packet.rebased(shift);
        state.end = placed.pts() + placed.duration();
        Some(placed)
    }

    /// Frames in the file up to the last pause.
    fn length(&self) -> i64 {
        self.stretches.last().map_or(0, |last| last.place + last.end.unwrap_or(last.start) - last.start)
    }
}

/// Microseconds in the unit of sound packets.
fn samples(at: i64, time: TimeBases) -> i64 {
    use ffmpeg_next::ffi::{AVRational, av_rescale_q};
    unsafe { av_rescale_q(at, AVRational { num: 1, den: 1_000_000 }, time.audio) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::muxer::testing::{AUDIO, VIDEO, packet};

    const TIME: TimeBases = TimeBases { video: VIDEO, audio: AUDIO };
    const SECOND: i64 = 48_000;

    /// The encoder pipelines frames, so packets come out a few frames after
    /// they went in. A keyframe already in flight when recording is
    /// requested belongs to before the request; opening the file on it puts
    /// that stale picture first and the real start seconds later.
    #[test]
    fn test_recording_ignores_keyframe_submitted_before_start() {
        // Recording requested while frame 300 was being submitted.
        let gate = SegmentStartGate::new(300);
        // A periodic IDR from frame 120 drains out of the encoder first.
        assert!(!gate.accepts(true, 120), "opened the file on a stale keyframe");
        assert!(!gate.accepts(false, 299));
        // The forced IDR for frame 300 is the first acceptable packet.
        assert!(gate.accepts(true, 300));
    }

    /// A non-keyframe can never open a segment, however late it is.
    #[test]
    fn test_recording_never_opens_on_a_delta_frame() {
        let gate = SegmentStartGate::new(300);
        assert!(!gate.accepts(false, 300));
        assert!(!gate.accepts(false, 10_000));
    }

    /// A keyframe after the requested frame is fine: the forced IDR may land
    /// a frame or two late when the encoder is busy.
    #[test]
    fn test_recording_accepts_keyframe_after_start() {
        let gate = SegmentStartGate::new(300);
        assert!(gate.accepts(true, 302));
    }

    fn times(packets: &[Packet]) -> Vec<(i32, i64)> {
        packets.iter().map(|packet| (packet.stream_index(), packet.pts())).collect()
    }

    /// Sound from the first moment used to be thrown away if it came out
    /// before the picture did, and what followed was moved up into its place,
    /// ahead of the picture.
    #[test]
    fn test_sound_and_picture_start_together() {
        let mut segment = Segment::new(60, TIME);
        // The picture starts at 1 s. Sound from before that is left out.
        assert!(segment.audio(0, &packet(1, SECOND - 960, true)).is_none());
        assert!(segment.audio(0, &packet(1, SECOND, true)).is_none(), "sound before any picture");
        assert!(segment.video(&packet(0, 59, true)).is_empty(), "a keyframe from before the start");
        assert_eq!(times(&segment.video(&packet(0, 60, true))), [(0, 0), (1, 0)]);
        assert_eq!(times(&segment.video(&packet(0, 61, false))), [(0, 1)]);
        assert_eq!(segment.audio(0, &packet(1, SECOND + 960, true)).unwrap().pts(), 960);
    }

    /// A microphone that starts late belongs where it was heard.
    #[test]
    fn test_a_track_that_starts_late_stays_in_step() {
        let mut segment = Segment::new(0, TIME);
        segment.video(&packet(0, 0, true));
        assert_eq!(segment.audio(0, &packet(1, 0, true)).unwrap().pts(), 0);
        assert_eq!(segment.audio(1, &packet(2, 5 * SECOND, true)).unwrap().pts(), 5 * SECOND);
    }

    /// Runs a capture of `seconds` through a segment that is paused and
    /// resumed at the given frames, the way the recorder does it. Video
    /// comes out of the encoder 4 frames late, sound 2 packets.
    fn capture(seconds: i64, pauses: &[(i64, i64)]) -> Vec<Packet> {
        let mut segment = Segment::new(0, TIME);
        let mut file = Vec::new();
        let mut sound = 0;
        let resumed = |frame: i64| pauses.iter().any(|(_, resume)| *resume == frame);
        for frame in 0..seconds * 60 {
            for (pause, resume) in pauses {
                if frame == *pause {
                    segment.pause(frame);
                }
                if frame == *resume {
                    segment.resume(frame);
                }
            }
            if frame >= 4 {
                let out = frame - 4;
                file.extend(segment.video(&packet(0, out, out % 60 == 0 || resumed(out))));
            }
            while (sound + 3) * 960 <= frame * 800 {
                file.extend(segment.audio(0, &packet(1, sound * 960, true)));
                sound += 1;
            }
        }
        file
    }

    fn of(file: &[Packet], stream: i32) -> Vec<i64> {
        file.iter().filter(|packet| packet.stream_index() == stream).map(Packet::pts).collect()
    }

    /// Two pauses, at moments that line up with neither keyframes nor sound
    /// packets.
    #[test]
    fn test_a_pause_leaves_no_gap() {
        let file = capture(20, &[(137, 411), (700, 953)]);
        let (video, sound) = (of(&file, 0), of(&file, 1));
        let recorded = 20 * 60 - (411 - 137) - (953 - 700) - 4;
        assert_eq!(video, (0..recorded).collect::<Vec<_>>());
        assert!(sound.windows(2).all(|pair| pair[1] - pair[0] == 960), "sound has a gap: {:?}", sound);
    }

    /// However many pauses there are, sound may only be off by the half
    /// packet it takes to close the gap.
    #[test]
    fn test_sound_stays_in_step_after_many_pauses() {
        let mut segment = Segment::new(0, TIME);
        // Where the picture of each captured frame is in the file.
        let mut shown = std::collections::HashMap::new();
        let mut worst = 0;
        for frame in 0..60 * 60 {
            // Paused for 31 of every 77 frames.
            let resumed = frame > 77 && frame % 77 == 31;
            if frame >= 77 && frame % 77 == 0 {
                segment.pause(frame);
            }
            if resumed {
                segment.resume(frame);
            }
            for placed in segment.video(&packet(0, frame, frame == 0 || resumed)) {
                if placed.stream_index() == 0 {
                    shown.insert(frame, placed.pts());
                }
            }
            // The sound packets that start during this frame.
            for sound in (frame * 800 + 959) / 960..((frame + 1) * 800 + 959) / 960 {
                let heard = sound * 960;
                if let Some(placed) = segment.audio(0, &packet(1, heard, true))
                    && let Some(picture) = shown.get(&frame)
                {
                    worst = worst.max((placed.pts() - picture * 800 - heard % 800).abs());
                }
            }
        }
        assert!(shown.len() > 2000);
        assert!(worst <= 481, "sound is up to {} ms off", worst / 48);
    }

    /// While a livestream keeps the encoder busy, the clock for the picture
    /// can be a few frames behind. Sound that belongs after the resume has
    /// then come in before it.
    #[test]
    fn test_sound_from_just_before_the_resume_is_not_lost() {
        let mut segment = Segment::new(0, TIME);
        let mut sound: Vec<i64> = Vec::new();
        for frame in 0..60 {
            segment.video(&packet(0, frame, frame == 0));
        }
        sound.extend((0..50).filter_map(|i| segment.audio(0, &packet(1, i * 960, true))).map(|p| p.pts()));
        segment.pause(60);
        // Up to 2.06 s, when the picture is at 2 s.
        sound.extend((50..103).filter_map(|i| segment.audio(0, &packet(1, i * 960, true))).map(|p| p.pts()));
        segment.resume(120);
        sound.extend(of(&segment.video(&packet(0, 120, true)), 1));
        sound.extend((103..150).filter_map(|i| segment.audio(0, &packet(1, i * 960, true))).map(|p| p.pts()));
        assert_eq!(sound, (0..100).map(|i| i * 960).collect::<Vec<_>>());
    }

    #[test]
    fn test_the_file_goes_on_with_a_keyframe() {
        let mut segment = Segment::new(0, TIME);
        segment.video(&packet(0, 0, true));
        segment.pause(1);
        assert!(segment.video(&packet(0, 60, true)).is_empty(), "written while paused");
        segment.resume(100);
        assert!(segment.video(&packet(0, 100, false)).is_empty(), "went on in the middle of a group");
        assert_eq!(times(&segment.video(&packet(0, 101, true))), [(0, 1)]);
    }

    /// The last frames before a pause are still in the encoder. They need a
    /// few more to come out.
    #[test]
    fn test_a_pause_waits_for_the_frames_before_it() {
        let mut segment = Segment::new(0, TIME);
        segment.video(&packet(0, 0, true));
        assert!(segment.wants_video());
        segment.pause(3);
        assert_eq!(times(&segment.video(&packet(0, 1, false))), [(0, 1)]);
        assert!(segment.wants_video());
        assert_eq!(times(&segment.video(&packet(0, 2, false))), [(0, 2)]);
        assert!(!segment.wants_video());
        segment.resume(50);
        assert!(segment.wants_video());
    }
}
