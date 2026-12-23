//! Where a recording or livestream starts, and its packets' place in it.

use crate::muxer::{TimeBase, micros};
use crate::ring::Packet;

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

/// A stretch of the timeline being written out. Its video starts at 0 with
/// the first keyframe the gate accepts, its audio at 0 with the first packet
/// from that moment on.
pub(super) struct Segment {
    gate: SegmentStartGate,
    start: Option<Start>,
    audio_start: Option<i64>,
}

struct Start {
    pts: i64,
    micros: i64,
}

impl Segment {
    /// `start_pts` is the first video pts the encoder can issue from now on.
    pub(super) fn new(start_pts: i64) -> Self {
        Self { gate: SegmentStartGate::new(start_pts), start: None, audio_start: None }
    }

    /// The packet with its time in this segment. None before the segment
    /// has started.
    pub(super) fn video(&mut self, packet: &Packet, time_base: TimeBase) -> Option<Packet> {
        if self.start.is_none() && self.gate.accepts(packet.is_keyframe(), packet.pts()) {
            self.start = Some(Start { pts: packet.pts(), micros: micros(packet.pts(), time_base) });
        }
        self.start.as_ref().map(|start| packet.rebased(start.pts))
    }

    /// The packet with its time in this segment. None if it belongs before
    /// the segment's first frame.
    pub(super) fn audio(&mut self, packet: &Packet, time_base: TimeBase) -> Option<Packet> {
        let start = self.start.as_ref()?;
        if micros(packet.pts(), time_base) < start.micros {
            return None;
        }
        let base = *self.audio_start.get_or_insert(packet.pts());
        Some(packet.rebased(base))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::muxer::testing::{AUDIO, VIDEO, packet};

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

    #[test]
    fn test_sound_and_picture_start_together() {
        let mut segment = Segment::new(60);
        let second = 48_000;
        assert!(segment.audio(&packet(1, second, true), AUDIO).is_none(), "audio before any picture");
        assert!(segment.video(&packet(0, 59, true), VIDEO).is_none(), "a keyframe from before the start");
        assert_eq!(segment.video(&packet(0, 60, true), VIDEO).unwrap().pts(), 0);
        assert_eq!(segment.video(&packet(0, 61, false), VIDEO).unwrap().pts(), 1);
        // The picture starts at 1 s. Audio from before that is left out.
        assert!(segment.audio(&packet(1, second - 960, true), AUDIO).is_none());
        assert_eq!(segment.audio(&packet(1, second, true), AUDIO).unwrap().pts(), 0);
        assert_eq!(segment.audio(&packet(1, second + 960, true), AUDIO).unwrap().pts(), 960);
    }
}
