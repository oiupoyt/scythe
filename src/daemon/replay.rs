//! The instant replay: the last encoded seconds in memory, and saving them.

use super::segment::{Segment, SegmentStartGate};
use crate::config::ScytheConfig;
use crate::ipc::Reply;
use crate::muxer::{Muxer, StreamParams, TimeBases, micros};
use crate::ring::Packet;
use crossbeam_channel::Sender;
use ringbuf::HeapRb;
use ringbuf::traits::{Consumer, Observer, RingBuffer};

/// Audio packets per second: Opus encodes 20 ms frames. AAC frames are
/// longer (about 47 a second at 48 kHz), so this also covers AAC.
const AUDIO_PACKETS_PER_SEC: usize = 50;

/// Number of packets the replay ring needs for the configured replay: one
/// video packet per frame plus the packets of every track, for the whole duration,
/// with a little slack. Startup and reload both use this, so an unchanged
/// config never resizes (and empties) the ring.
fn replay_ring_capacity(config: &ScytheConfig) -> usize {
    if !config.replay_enabled {
        return 1;
    }
    let per_sec = config.fps as usize + AUDIO_PACKETS_PER_SEC * config.sound_tracks().len();
    config.replay_duration_sec as usize * per_sec + 60
}

/// Decides which video packets enter the replay ring after capture resumes.
///
/// The encoder still holds the last frames from before the pause, and the
/// first one out can be a keyframe. A replay saved later opened on it: its
/// video began with the idle time between the pause and the resume, while
/// its audio began at the resume, so the sound ran seconds early. Until a
/// keyframe from after the resume arrives, video stays out of the ring.
pub(super) struct RingGate {
    waiting: Option<SegmentStartGate>,
}

impl RingGate {
    pub(super) fn new() -> Self {
        Self { waiting: None }
    }

    /// Capture resumed; `start_pts` is the first pts the encoder can issue now.
    pub(super) fn arm(&mut self, start_pts: i64) {
        self.waiting = Some(SegmentStartGate::new(start_pts));
    }

    pub(super) fn admit(&mut self, is_video: bool, is_keyframe: bool, pts: i64) -> bool {
        if !is_video {
            return true;
        }
        match &self.waiting {
            None => true,
            Some(gate) if gate.accepts(is_keyframe, pts) => {
                self.waiting = None;
                true
            }
            Some(_) => false,
        }
    }
}

/// The packets of the last seconds, while replay is on.
pub(super) struct ReplayBuffer {
    packets: HeapRb<Packet>,
    gate: RingGate,
    active: bool,
    /// pts of the last frame collected.
    newest: Option<i64>,
}

impl ReplayBuffer {
    pub(super) fn new(config: &ScytheConfig, active: bool) -> Self {
        Self { packets: HeapRb::new(replay_ring_capacity(config)), gate: RingGate::new(), active, newest: None }
    }

    pub(super) fn is_active(&self) -> bool {
        self.active
    }

    /// Turns collecting on or off. Off also forgets what was collected.
    pub(super) fn set_active(&mut self, active: bool) {
        self.active = active;
        if !active {
            self.packets.clear();
            self.newest = None;
        }
    }

    /// Makes room for the configured length. A buffer of the right size
    /// keeps its content.
    pub(super) fn resize(&mut self, config: &ScytheConfig) {
        let capacity = replay_ring_capacity(config);
        if self.packets.capacity().get() != capacity {
            self.packets = HeapRb::new(capacity);
            self.newest = None;
            println!("Replay buffer resized to {} packets.", capacity);
        }
    }

    /// See `RingGate::arm`.
    pub(super) fn restart_from(&mut self, start_pts: i64) {
        self.gate.arm(start_pts);
    }

    pub(super) fn push_video(&mut self, packet: Packet) {
        if self.active && self.gate.admit(true, packet.is_keyframe(), packet.pts()) {
            self.newest = Some(packet.pts());
            self.packets.push_overwrite(packet);
        }
    }

    pub(super) fn push_audio(&mut self, packet: Packet) {
        if self.active {
            self.packets.push_overwrite(packet);
        }
    }

    /// How long a replay saved now would be.
    pub(super) fn seconds(&self, time: TimeBases) -> u32 {
        let first = self.packets.iter().find(|packet| starts_replay(packet)).map(Packet::pts);
        let length = self.newest.zip(first).map_or(0, |(newest, first)| micros(newest + 1 - first, time.video));
        (length.max(0) / 1_000_000) as u32
    }

    pub(super) fn content(&self) -> Vec<Packet> {
        self.packets.iter().cloned().collect()
    }
}

/// Whether a replay can start on this packet. Every sound packet carries the
/// keyframe flag.
fn starts_replay(packet: &Packet) -> bool {
    packet.stream_index() == 0 && packet.is_keyframe()
}

/// Cuts a replay out of buffered packets, in order of time: everything, or
/// the last seconds from the keyframe at or before that point. None if there
/// is no keyframe to start on.
fn cut(packets: &[Packet], time: TimeBases, last: Option<u32>) -> Option<Vec<Packet>> {
    let end = packets.iter().rev().find(|packet| packet.stream_index() == 0)?.pts() + 1;
    let wanted = last.map(|seconds| micros(end, time.video) - i64::from(seconds) * 1_000_000);
    let mut starts = packets.iter().filter(|packet| starts_replay(packet)).map(Packet::pts);
    let first = starts.next()?;
    let start = wanted.and_then(|wanted| starts.take_while(|pts| micros(*pts, time.video) <= wanted).last()).unwrap_or(first);

    let mut segment = Segment::new(start, time);
    let mut cut: Vec<(i64, Packet)> = Vec::new();
    for packet in packets {
        let placed = match packet.stream_index() {
            0 => segment.video(packet),
            track => segment.audio(track as usize - 1, packet).into_iter().collect(),
        };
        cut.extend(placed.into_iter().map(|packet| {
            let time_base = if packet.stream_index() == 0 { time.video } else { time.audio };
            (micros(packet.pts(), time_base), packet)
        }));
    }
    cut.sort_by_key(|(at, _)| *at);
    Some(cut.into_iter().map(|(_, packet)| packet).collect())
}

/// A replay to write to a file.
pub(super) struct SaveJob {
    pub(super) packets: Vec<Packet>,
    /// How many seconds to save. None for all of it.
    pub(super) last: Option<u32>,
    pub(super) params: StreamParams,
    pub(super) config: ScytheConfig,
    pub(super) reply: Option<Sender<Reply>>,
}

impl SaveJob {
    /// Writes the file and answers.
    pub(super) fn run(self) {
        let result = self.write();
        match &result {
            Ok(path) => println!("Replay saved to {}", path),
            Err(e) => eprintln!("Replay not saved: {}", e),
        }
        if let Some(reply) = &self.reply {
            let _ = reply.send(result.map(|_| ()));
        }
    }

    fn write(&self) -> Result<String, String> {
        let packets = cut(&self.packets, self.params.time_bases(), self.last).ok_or("nothing has been captured yet")?;
        let path = self.config.resolve_save_path(&ScytheConfig::format_video_filename("Replay", "mp4"));
        let mut file = Muxer::new(&path, &self.params)?;
        let written = packets.iter().try_for_each(|packet| file.write_packet(packet));
        // Finished either way: what was written up to an error can be played.
        let finished = file.finalize();
        written.and(finished).map(|()| path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::muxer::testing::{AUDIO, VIDEO, packet};

    fn replay_cfg(fps: u32, secs: u32, low_power: bool) -> ScytheConfig {
        ScytheConfig {
            replay_enabled: true,
            fps,
            replay_duration_sec: secs,
            record_low_power: low_power,
            ..Default::default()
        }
    }

    /// The ring must hold the requested replay length: one video packet
    /// per frame plus up to 50 audio packets a second (Opus, 20 ms frames).
    /// Low-power mode does not change the audio rate, but it sized the ring
    /// as fps+15 a second, so a 60 s replay at 60 fps held only about 41 s.
    #[test]
    fn test_ring_holds_full_replay_in_low_power_mode() {
        let (fps, secs) = (60u32, 60u32);
        let needed = (secs * (fps + 50)) as usize;
        assert!(replay_ring_capacity(&replay_cfg(fps, secs, true)) >= needed);
        assert!(replay_ring_capacity(&replay_cfg(fps, secs, false)) >= needed);
    }

    #[test]
    fn test_ring_is_minimal_when_replay_is_off() {
        let mut cfg = replay_cfg(60, 60, false);
        cfg.replay_enabled = false;
        assert_eq!(replay_ring_capacity(&cfg), 1);
    }

    #[test]
    fn test_ring_gate_lets_everything_through_until_armed() {
        let mut gate = RingGate::new();
        assert!(gate.admit(true, false, 10));
        assert!(gate.admit(true, true, 11));
        assert!(gate.admit(false, true, 12));
    }

    /// After a resume the encoder releases a keyframe from before the pause.
    /// The ring must skip it and everything after it until a keyframe from
    /// after the resume arrives.
    #[test]
    fn test_ring_gate_skips_video_from_before_the_resume() {
        let mut gate = RingGate::new();
        gate.arm(1000);
        assert!(!gate.admit(true, true, 870), "took a keyframe from before the pause");
        assert!(!gate.admit(true, false, 871), "took the frame after the stale keyframe");
        assert!(!gate.admit(true, false, 1001), "took a fresh frame that is not a keyframe");
        assert!(gate.admit(false, true, 12_000), "held back audio");
        assert!(gate.admit(true, true, 1002), "refused the first keyframe after the resume");
        assert!(gate.admit(true, false, 1003), "closed again after opening");
    }

    #[test]
    fn test_an_unchanged_length_keeps_the_buffered_replay() {
        let mut config = replay_cfg(60, 10, false);
        let mut buffer = ReplayBuffer::new(&config, true);
        buffer.push_video(packet(0, 1, true));
        buffer.resize(&config);
        assert_eq!(buffer.content().len(), 1, "a reload emptied the replay");
        config.replay_duration_sec = 20;
        buffer.resize(&config);
        assert_eq!(buffer.content().len(), 0);
    }

    #[test]
    fn test_a_replay_starts_on_a_keyframe_with_its_sound() {
        let time = TimeBases { video: VIDEO, audio: AUDIO };
        // Picture from 1.0 s, with its first keyframe at 2.0 s. Sound all along.
        let mut packets: Vec<Packet> = (60..180).map(|i| packet(0, i, i % 60 == 0 && i > 60)).collect();
        packets.extend((0..150).map(|i| packet(1, i * 960, true)));
        let cut = cut(&packets, time, None).unwrap();
        let of = |stream| cut.iter().filter(move |p| p.stream_index() == stream).collect::<Vec<_>>();
        let (video, audio) = (of(0), of(1));
        assert!(video[0].is_keyframe());
        assert_eq!((video[0].pts(), video.len()), (0, 60));
        assert_eq!((audio[0].pts(), audio.len()), (0, 50), "the sound does not start with the picture");
        let times: Vec<i64> = cut.iter().map(|p| micros(p.pts(), if p.stream_index() == 0 { VIDEO } else { AUDIO })).collect();
        assert!(times.is_sorted());
    }

    #[test]
    fn test_no_replay_without_a_keyframe() {
        let time = TimeBases { video: VIDEO, audio: AUDIO };
        assert!(cut(&[packet(0, 1, false), packet(1, 0, true)], time, None).is_none());
    }

    const TIME: TimeBases = TimeBases { video: VIDEO, audio: AUDIO };

    /// 30 s with a keyframe every second and two sound tracks, in the order
    /// the encoders hand them out.
    fn half_a_minute() -> Vec<Packet> {
        let mut packets = Vec::new();
        for frame in 0..30 * 60i64 {
            packets.push(packet(0, frame, frame % 60 == 0));
            if frame % 6 == 0 {
                for sound in 0..5 {
                    for track in [1, 2] {
                        packets.push(packet(track, (frame / 6 * 5 + sound) * 960, true));
                    }
                }
            }
        }
        packets
    }

    #[test]
    fn test_the_last_seconds_start_at_or_before_the_point_asked_for() {
        let packets = half_a_minute();
        // Saved half a second after a keyframe.
        let until = packets.iter().position(|p| p.stream_index() == 0 && p.pts() == 29 * 60 + 30).unwrap();
        for (packets, seconds, frames) in [(&packets[..], 10, 600), (&packets[..until], 10, 630), (&packets[..], 100, 1800)] {
            let cut = cut(packets, TIME, Some(seconds)).unwrap();
            let video: Vec<&Packet> = cut.iter().filter(|p| p.stream_index() == 0).collect();
            assert!(video[0].is_keyframe());
            assert_eq!((video[0].pts(), video.len()), (0, frames), "asked for {} s", seconds);
        }
    }

    #[test]
    fn test_a_replay_keeps_every_track() {
        let cut = cut(&half_a_minute(), TIME, Some(10)).unwrap();
        for track in [1, 2] {
            let sound: Vec<i64> = cut.iter().filter(|p| p.stream_index() == track).map(Packet::pts).collect();
            assert_eq!((sound[0], sound.len()), (0, 500), "track {}", track);
        }
    }

    /// A second track takes as much room as the first.
    #[test]
    fn test_the_ring_has_room_for_every_track() {
        use crate::config::{AudioSource, AudioTrack};
        let mut config = replay_cfg(60, 60, false);
        let track = AudioTrack { name: String::new(), sources: vec![AudioSource::System] };
        config.audio_tracks = vec![track.clone(), track.clone(), track];
        assert!(replay_ring_capacity(&config) >= 60 * (60 + 3 * 50));
    }

    #[test]
    fn test_the_buffer_knows_how_much_it_holds() {
        let mut buffer = ReplayBuffer::new(&replay_cfg(60, 60, false), true);
        assert_eq!(buffer.seconds(TIME), 0);
        for frame in 0..=90 {
            // Nothing before the first keyframe can be saved.
            buffer.push_video(packet(0, frame, frame == 30));
        }
        assert_eq!(buffer.seconds(TIME), 1);
        buffer.set_active(false);
        assert_eq!(buffer.seconds(TIME), 0);
    }
}
