//! The recorder with a fake encoder and nothing real around it.

use super::*;
use crate::capture::target::{Capturing, View};
use crate::config::AudioTrack;
use crate::muxer::StreamParams;
use crate::muxer::testing::{packet, params};
use crossbeam_channel::{bounded, unbounded};
use std::sync::atomic::AtomicBool;
use std::sync::Mutex;

/// Everything the recorder did, in order.
#[derive(Clone, Default)]
struct Log(Arc<Mutex<Vec<String>>>);

impl Log {
    fn add(&self, entry: impl Into<String>) {
        self.0.lock().unwrap().push(entry.into());
    }

    fn take(&self) -> Vec<String> {
        std::mem::take(&mut self.0.lock().unwrap())
    }
}

/// Holds one frame back, like the hardware encoders do.
struct FakeEncoders {
    log: Log,
    /// The size of the encoded picture.
    canvas: (u32, u32),
    held: Option<Packet>,
    keyframe: bool,
    error: Option<String>,
}

impl FakeEncoders {
    fn push(&mut self, pts: i64) -> Result<Vec<Packet>, String> {
        if let Some(e) = &self.error {
            return Err(e.clone());
        }
        let key = std::mem::take(&mut self.keyframe);
        Ok(self.held.replace(packet(0, pts, key)).into_iter().collect())
    }
}

impl Encoders for FakeEncoders {
    fn video(&mut self, frame: &Frame, view: &View, pts: i64) -> Result<Vec<Packet>, String> {
        let (id, size) = match frame {
            Frame::Raw { data, width, height, .. } => (data[0], (*width, *height)),
            #[cfg(target_os = "linux")]
            Frame::DmaBuf(_) => panic!("not a raw frame"),
        };
        use crate::capture::target::Rect;
        if view.area == Rect::sized(size.0, size.1) && view.place == Rect::sized(self.canvas.0, self.canvas.1) {
            self.log.add(format!("picture {}", id));
        } else {
            let place = view.place;
            self.log.add(format!("picture {} at {},{} {}x{}", id, place.x, place.y, place.width, place.height));
        }
        self.push(pts)
    }

    fn video_again(&mut self, pts: i64) -> Result<Vec<Packet>, String> {
        self.log.add("repeat");
        self.push(pts)
    }

    fn force_keyframe(&mut self) {
        self.keyframe = true;
    }

    fn audio(&mut self, _track: usize, pts: i64, _samples: &[f32]) -> Result<Vec<Packet>, String> {
        Ok(vec![packet(1, pts, true)])
    }

    fn params(&self, _config: &ScytheConfig) -> Result<StreamParams, String> {
        Ok(params())
    }
}

struct FakeFile {
    log: Log,
    write_error: Option<String>,
}

impl PacketSink for FakeFile {
    fn write(&mut self, packet: &Packet) -> Result<(), String> {
        let kind = ["v", "a", "b"][packet.stream_index() as usize];
        self.log.add(format!("{}{}", kind, packet.pts()));
        self.write_error.clone().map_or(Ok(()), Err)
    }

    fn finish(&mut self) -> Result<(), String> {
        self.log.add("finish");
        Ok(())
    }
}

/// What goes wrong in the world around the recorder.
#[derive(Clone, Default)]
struct World {
    log: Log,
    open_error: Option<String>,
    write_error: Option<String>,
    encode_error: Option<String>,
    audio_lost: Arc<AtomicBool>,
    audio_error: Option<String>,
}

impl Host for World {
    fn open_recording(&mut self, _config: &ScytheConfig, _params: &StreamParams) -> Result<Box<dyn PacketSink>, String> {
        match &self.open_error {
            Some(e) => Err(e.clone()),
            None => Ok(Box::new(FakeFile { log: self.log.clone(), write_error: self.write_error.clone() })),
        }
    }

    fn finish_recording(&mut self, mut file: Box<dyn PacketSink>, error: Option<String>, reply: Option<Sender<Reply>>) {
        let finished = file.finish();
        answer(reply, error.map_or(finished, Err));
    }

    fn wait_for_files(&mut self) {
        self.log.add("wait for files");
    }

    fn audio_lost(&self) -> bool {
        self.audio_lost.load(Ordering::SeqCst)
    }

    fn save_replay(&mut self, job: SaveJob) {
        self.log.add(format!("save {:?}", job.last));
        answer(job.reply, Ok(()));
    }

    fn set_capture_wanted(&mut self, wanted: bool) {
        self.log.add(format!("capture {}", wanted));
    }

    fn restart_audio(&mut self, _config: &ScytheConfig) -> Reply {
        self.log.add("restart audio");
        self.audio_error.clone().map_or(Ok(()), Err)
    }

    fn revive_audio(&mut self) -> Vec<usize> {
        self.log.add("revive audio");
        vec![0]
    }

    fn on_ac_power(&self) -> bool {
        true
    }

    fn notify(&mut self, title: &str, text: &str, _icon: ToastIcon) {
        self.log.add(format!("notify {}: {}", title, text));
    }

    fn rebind_hotkeys(&mut self, _config: &ScytheConfig) {
        self.log.add("rebind");
    }

    fn restart_daemon(&mut self, _old: &ScytheConfig, _new: &ScytheConfig) {
        self.log.add("restart daemon");
    }
}

struct Bench {
    recorder: Recorder,
    log: Log,
    inputs: Inputs,
    audio_tx: Sender<Chunk>,
    frames_tx: Sender<Frame>,
    requests_tx: Sender<Request>,
    start: Instant,
}

const CHUNK: usize = 960;

impl Bench {
    fn new(config: ScytheConfig, world: World) -> Self {
        Self::framed(config, world, Framing::new((1, 1), &Capturing::default()))
    }

    fn framed(config: ScytheConfig, world: World, framing: Framing) -> Self {
        let start = Instant::now();
        let log = world.log.clone();
        let canvas = framing.canvas();
        let encoders = FakeEncoders { log: log.clone(), canvas, held: None, keyframe: false, error: world.encode_error.clone() };
        let recorder = Recorder::new(
            config,
            Box::new(encoders),
            Box::new(world),
            Arc::new(DaemonState::new()),
            framing,
            start,
        )
        .unwrap();
        let (audio_tx, audio) = unbounded();
        let (frames_tx, frames) = unbounded();
        let (requests_tx, requests) = unbounded();
        let (_, shutdown) = bounded(1);
        let inputs = Inputs { shutdown, requests, audio, frames };
        Self { recorder, log, inputs, audio_tx, frames_tx, requests_tx, start }
    }

    fn at(&self, ms: u64) -> Instant {
        self.start + Duration::from_millis(ms)
    }

    /// One pass of the loop, with the ticker as what woke it.
    fn tick(&mut self, ms: u64) {
        let now = self.at(ms);
        self.recorder.begin_pass(&self.inputs, now);
        self.recorder.tick(now);
    }

    fn frame(&mut self, value: u8, ms: u64) {
        self.frame_at(value, self.at(ms));
    }

    fn frame_at(&mut self, value: u8, now: Instant) {
        assert!(matches!(self.recorder.frame_arrived(raw(value), now), After::GoOn));
    }

    fn ask(&mut self, command: Command, ms: u64) -> Receiver<Reply> {
        let (reply, answer) = bounded(1);
        let now = self.at(ms);
        let after = self.recorder.handle(Request { command, reply: Some(reply) }, &self.inputs.audio, now);
        assert!(matches!(after, After::GoOn));
        answer
    }

    fn chunk(&self) {
        self.audio_tx.send(sound(0)).unwrap();
    }

    /// Runs the recorder for as long as it takes to capture these frames of a
    /// 60 Hz screen, with a new picture for each while capture is on.
    fn run(&mut self, frames: std::ops::Range<u64>) {
        for frame in frames {
            let now = self.start + Duration::from_micros(frame * 1_000_000 / 60 + 100);
            // A chunk of sound lasts 1.2 frames.
            if frame * 800 / CHUNK as u64 != (frame - 1) * 800 / CHUNK as u64 {
                self.chunk();
            }
            self.recorder.begin_pass(&self.inputs, now);
            if self.recorder.screen.capture_wanted {
                assert!(matches!(self.recorder.frame_arrived(raw(frame as u8), now), After::GoOn));
            }
        }
    }

    /// Gives a command between two frames, and returns the answer to it.
    fn ask_at(&mut self, command: Command, frame: u64) -> Option<Reply> {
        self.ask(command, frame * 1000 / 60).try_recv().ok()
    }

    /// The pts of what was written to one stream since last asked.
    fn written(&self, stream: &str) -> Vec<i64> {
        self.log.take().iter().filter_map(|entry| entry.strip_prefix(stream)?.parse().ok()).collect()
    }
}

fn sound(track: usize) -> Chunk {
    Chunk { track, samples: vec![0.1; CHUNK * 2] }
}

fn raw(value: u8) -> Frame {
    Frame::Raw { data: Arc::new(vec![value; 4]), width: 1, height: 1, stride: 4 }
}

fn no_replay() -> ScytheConfig {
    ScytheConfig { replay_enabled: false, ..ScytheConfig::default() }
}

fn with_replay() -> ScytheConfig {
    ScytheConfig { replay_enabled: true, autostart_power_only: false, ..ScytheConfig::default() }
}

/// A recorder in the middle of a recording, at 1100 ms.
fn recording(world: World) -> (Bench, Receiver<Reply>) {
    let mut bench = Bench::new(no_replay(), world);
    let started = bench.ask(Command::StartRecording, 1000);
    for (i, ms) in (1000..=1100).step_by(20).enumerate() {
        bench.frame(i as u8, ms);
    }
    (bench, started)
}

/// Sound waits in a queue while the recorder is blocked in a GPU sync.
/// Stopping finished the file without it: recordings lost up to 1.5 s of
/// sound at the end.
#[test]
fn test_stopping_writes_the_sound_still_queued() {
    for stop in [Command::StopRecording, Command::ToggleRecording] {
        let (mut bench, _) = recording(World::default());
        bench.chunk();
        bench.log.take();
        let answer = bench.ask(stop, 1120);
        // The sound of 1.1 s, in a recording that began at 1 s.
        assert_eq!(bench.log.take(), ["a4800", "finish"]);
        assert_eq!(answer.try_recv(), Ok(Ok(())));
    }
}

/// select! takes one ready input at random, so sound was handled more
/// slowly than it arrived, and the sound server dropped samples.
#[test]
fn test_every_pass_takes_all_queued_sound() {
    let (mut bench, _) = recording(World::default());
    for _ in 0..5 {
        bench.chunk();
    }
    bench.tick(1200);
    assert!(bench.inputs.audio.is_empty());
}

/// "Recording started" and "Recording saved" were shown whatever happened.
#[test]
fn test_a_recording_that_cannot_be_opened_is_reported() {
    let world = World { open_error: Some("no such folder".into()), ..World::default() };
    let (mut bench, started) = recording(world);
    assert_eq!(started.try_recv(), Ok(Err("no such folder".into())));
    assert_eq!(bench.recorder.state.recording.seconds(Instant::now()), None, "still shown as recording");
    // Pressing the key again starts anew.
    assert!(bench.ask(Command::ToggleRecording, 1200).is_empty());
    assert!(bench.recorder.recording.is_some());
}

#[test]
fn test_a_recording_that_cannot_be_written_is_reported() {
    let world = World { write_error: Some("disk full".into()), ..World::default() };
    let (mut bench, started) = recording(world);
    assert_eq!(started.try_recv(), Ok(Ok(())));
    assert_eq!(bench.ask(Command::StopRecording, 1200).try_recv(), Ok(Err("disk full".into())));
    assert!(bench.log.take().contains(&"finish".to_string()), "what was written is lost");
}

/// Nobody was told, and the recorder went on saying that it records.
#[test]
fn test_a_recording_that_cannot_be_encoded_is_reported() {
    let world = World { encode_error: Some("no such surface".into()), ..World::default() };
    let (bench, started) = recording(world);
    assert_eq!(started.try_recv(), Ok(Err("no such surface".into())));
    assert_eq!(bench.recorder.state.recording.seconds(Instant::now()), None);
}

/// "Saved to Videos" was shown for it.
#[test]
fn test_stopping_when_nothing_is_recorded_is_an_error() {
    let mut bench = Bench::new(no_replay(), World::default());
    assert!(bench.ask(Command::StopRecording, 1000).try_recv().unwrap().is_err());
}

/// The start is only confirmed once the file is open.
#[test]
fn test_start_is_confirmed_with_the_first_keyframe() {
    let mut bench = Bench::new(no_replay(), World::default());
    let started = bench.ask(Command::StartRecording, 1000);
    bench.frame(1, 1000);
    assert!(started.is_empty(), "confirmed before anything was encoded");
    bench.frame(2, 1020);
    assert_eq!(started.try_recv(), Ok(Ok(())));
}

#[test]
fn test_nothing_is_saved_while_replay_is_off() {
    let mut bench = Bench::new(no_replay(), World::default());
    assert!(bench.ask(Command::SaveReplay, 1000).try_recv().unwrap().is_err());
    assert!(!bench.log.take().iter().any(|entry| entry.starts_with("save")));
}

/// An idle recorder pauses the screencast. A recording started then must
/// not open on the picture from before the pause, unless the screen is
/// static and no other comes.
#[test]
fn test_a_static_screen_falls_back_to_the_paused_picture() {
    let mut bench = Bench::new(no_replay(), World::default());
    // The only frame a static screen sends is still queued at start-up.
    bench.frames_tx.send(raw(7)).unwrap();
    bench.tick(10);
    assert_eq!(bench.log.take(), ["capture false"]);
    bench.ask(Command::StartRecording, 5000);
    bench.tick(5010);
    bench.tick(5200);
    assert_eq!(bench.log.take(), ["capture true"], "used the old picture at once");
    bench.tick(5320);
    assert_eq!(bench.log.take(), ["picture 7"]);
}

#[test]
fn test_a_fresh_picture_replaces_the_paused_one() {
    let mut bench = Bench::new(no_replay(), World::default());
    bench.frames_tx.send(raw(7)).unwrap();
    bench.tick(10);
    bench.ask(Command::StartRecording, 5000);
    bench.tick(5010);
    bench.frame(8, 5050);
    bench.tick(5400);
    assert_eq!(bench.log.take(), ["capture false", "capture true", "picture 8", "repeat", "v0"]);
}

/// The encoder still holds a frame from before the pause. A replay saved
/// later started on it, seconds before its sound.
#[test]
fn test_a_replay_holds_nothing_from_before_a_pause() {
    let (mut bench, _) = recording(World::default());
    bench.ask(Command::StopRecording, 1120);
    bench.tick(1140);
    bench.recorder.config = with_replay();
    bench.recorder.replay.resize(&with_replay());
    bench.recorder.set_replay(true);
    bench.tick(9000);
    for ms in (9000..9200).step_by(20) {
        bench.frame(ms as u8, ms);
    }
    let video = bench.recorder.replay.content();
    assert!(video[0].is_keyframe());
    assert!(video[0].pts() >= 9 * 60, "starts on a frame from {} s", video[0].pts() / 60);
}

/// Capture faster than the frame rate is thinned out, and a pause in the
/// frames is filled with repeats.
///
/// Whether a picture had been encoded was told by its address. Once freed,
/// the address goes to the next picture but one, so a 120 Hz screen recorded
/// at 60 fps showed the same picture for as long as it ran.
#[test]
fn test_frames_keep_the_configured_rate_and_are_all_new() {
    let mut bench = Bench::new(ScytheConfig { fps: 50, ..with_replay() }, World::default());
    // 100 frames a second for two seconds.
    for i in 0..200u64 {
        bench.frame(i as u8, i * 10);
    }
    let log = bench.log.take();
    let pictures = log.iter().filter(|entry| entry.starts_with("picture")).count();
    assert!((98..=102).contains(&pictures), "{} new pictures in 2 s at 50 fps, {} encoded", pictures, log.len());
    // Then nothing new for a second.
    for i in 1..=100 {
        bench.tick(1990 + i * 10);
    }
    let repeats = bench.log.take().iter().filter(|entry| *entry == "repeat").count();
    assert!((45..=52).contains(&repeats), "{} repeats in 1 s at 50 fps", repeats);
}

/// Runs the loop's timer for 30 s, always woken a little late as in real
/// life, with a picture every so many microseconds. Returns the pts of what
/// was encoded, and when that was.
fn paced(picture_every: Option<u64>) -> Vec<(i64, Duration)> {
    let mut bench = Bench::new(with_replay(), World::default());
    let (start, end) = (bench.start, Duration::from_secs(30));
    let mut encoded = Vec::new();
    let mut now = Duration::from_millis(5);
    let mut picture = now;
    while now < end {
        let tick = (bench.recorder.next_tick() - start).max(now) + Duration::from_micros(90);
        if picture <= tick {
            now = picture.max(now);
            bench.frame_at(1, start + now);
            picture = picture_every.map_or(end * 2, |every| picture + Duration::from_micros(every));
        } else {
            now = tick;
            bench.recorder.tick(start + now);
        }
        if !bench.log.take().is_empty() {
            encoded.push((bench.recorder.video_clock.last(), now));
        }
    }
    encoded
}

/// The timer counted from when it was last looked at, so every wake-up that
/// came late put all later ones off: 59.5 pictures a second. The timestamps
/// fell behind, and every 7 s they jumped 5 frames to catch up.
#[test]
fn test_the_timestamps_keep_up_without_jumps() {
    // A still screen, one a little slower than the recording, one of half its
    // rate and one that is faster.
    for every in [None, Some(16_800), Some(33_000), Some(8_333)] {
        let encoded = paced(every);
        let jumps = encoded.windows(2).filter(|pair| pair[1].0 != pair[0].0 + 1).count();
        assert_eq!(jumps, 0, "with a picture every {:?} us", every);
        let behind = |(pts, at): &(i64, Duration)| at.as_secs_f64() * 60.0 - *pts as f64;
        let furthest = encoded.iter().map(behind).fold(0.0, f64::max);
        assert!(furthest < 2.2, "{:.1} frames behind with a picture every {:?} us", furthest, every);
    }
}

/// While nothing is recorded, the timer is all that wakes the daemon.
#[test]
fn test_an_idle_recorder_rarely_wakes_up() {
    let mut bench = Bench::new(no_replay(), World::default());
    bench.tick(1000);
    assert!(bench.recorder.next_tick() >= bench.at(1040));
}

/// Applies a config. Returns whether the daemon goes on.
fn reload(bench: &mut Bench, config: ScytheConfig) -> bool {
    reload_and_answer(bench, config, None)
}

fn reload_and_answer(bench: &mut Bench, config: ScytheConfig, reply: Option<Sender<Reply>>) -> bool {
    match bench.recorder.apply_config(config, reply) {
        After::GoOn => true,
        After::Replace(new, reply) => {
            let now = bench.at(3000);
            bench.recorder.replace_daemon(&new, reply, &bench.inputs, now);
            false
        }
    }
}

/// Every reload restarted audio capture, which left a gap in a running
/// recording, and emptied nothing only by luck.
#[test]
fn test_a_reload_touches_only_what_changed() {
    let mut bench = Bench::new(with_replay(), World::default());
    for ms in (1000..1200).step_by(20) {
        bench.frame(ms as u8, ms);
    }
    let buffered = bench.recorder.replay.content().len();
    bench.log.take();
    assert!(reload(&mut bench, ScytheConfig { accent_color: "pink".into(), ..with_replay() }));
    assert!(bench.log.take().is_empty());
    assert_eq!(bench.recorder.replay.content().len(), buffered, "the replay was emptied");

    assert!(reload(&mut bench, ScytheConfig { mic_volume: 0.1, ..with_replay() }));
    assert!(reload(&mut bench, ScytheConfig { mic_volume: 0.1, menu_hotkey: "Alt+M".into(), ..with_replay() }));
    assert_eq!(bench.log.take(), ["restart audio", "rebind"]);
}

/// Settings the encoder was opened with need a new daemon. A running
/// recording is finished first.
#[test]
fn test_a_change_the_encoder_cannot_follow_restarts_the_daemon() {
    let (mut bench, _) = recording(World::default());
    bench.log.take();
    assert!(!reload(&mut bench, ScytheConfig { fps: 30, ..no_replay() }));
    assert_eq!(bench.log.take(), ["finish", "wait for files", "restart daemon"]);
}

/// Sound carries on at the time it was captured after capture restarted.
#[test]
fn test_sound_keeps_its_place_after_a_reload() {
    let mut bench = Bench::new(with_replay(), World::default());
    let now = bench.at(1000);
    bench.recorder.audio_arrived(sound(0), now);
    assert!(reload(&mut bench, ScytheConfig { mic_volume: 0.1, ..with_replay() }));
    let now = bench.at(21_000);
    bench.recorder.audio_arrived(sound(0), now);
    let last = bench.recorder.replay.content().pop().unwrap();
    assert_eq!(last.pts(), 21 * 48_000 - CHUNK as i64);
}

/// Requests still queued went down with the old daemon, and the client was
/// told that they had worked.
#[test]
fn test_requests_queued_behind_a_restart_are_turned_away() {
    let mut bench = Bench::new(no_replay(), World::default());
    let (reply, answer) = bounded(1);
    bench.requests_tx.send(Request { command: Command::StartRecording, reply: Some(reply) }).unwrap();
    assert!(!reload(&mut bench, ScytheConfig { fps: 30, ..no_replay() }));
    assert_eq!(answer.try_recv(), Ok(Err(RESTARTING.to_string())));
    assert_eq!(bench.recorder.state.phase(), Phase::Restarting);
}

/// After a change of resolution every frame was refused, for good.
#[test]
fn test_another_screen_size_takes_a_new_daemon() {
    let mut bench = Bench::new(no_replay(), World::default());
    let now = bench.at(1000);
    let wider = Frame::Raw { data: Arc::new(vec![0; 8]), width: 2, height: 1, stride: 8 };
    assert!(matches!(bench.recorder.frame_arrived(wider, now), After::Replace(_, None)));
}

fn sized(value: u8, width: u32, height: u32) -> Frame {
    Frame::Raw { data: Arc::new(vec![value; (width * height * 4) as usize]), width, height, stride: width * 4 }
}

/// Resizing a captured window replaced the daemon, once for every step of
/// the drag, and ended the recording each time.
#[test]
fn test_a_resized_window_goes_on_in_the_same_recording() {
    let window = Capturing { resizes: true, ..Capturing::default() };
    let mut bench = Bench::framed(no_replay(), World::default(), Framing::new((320, 160), &window));
    let started = bench.ask(Command::StartRecording, 1000);
    for (i, (width, height)) in [(320, 160), (160, 160), (640, 160), (320, 160)].into_iter().enumerate() {
        let now = bench.at(1000 + i as u64 * 20);
        assert!(matches!(bench.recorder.frame_arrived(sized(i as u8, width, height), now), After::GoOn), "{}x{} ended it", width, height);
    }
    assert_eq!(started.try_recv(), Ok(Ok(())));
    let pictures: Vec<String> = bench.log.take().into_iter().filter(|entry| entry.starts_with("picture")).collect();
    assert_eq!(pictures, ["picture 0", "picture 1 at 80,0 160x160", "picture 2 at 0,40 320x80", "picture 3"]);
}

/// A new target is captured by a new daemon. The recording is finished
/// first, whoever asked hears once it is written, and the user is told.
#[test]
fn test_a_new_target_finishes_the_recording_and_says_so() {
    let (mut bench, _) = recording(World::default());
    bench.log.take();
    let (reply, answer) = bounded(1);
    let region = ScytheConfig { capture_target: "region".into(), capture_region: Some([0, 0, 800, 600]), ..no_replay() };
    assert!(!reload_and_answer(&mut bench, region, Some(reply)));
    assert_eq!(answer.try_recv(), Ok(Ok(())));
    assert_eq!(bench.log.take(), ["finish", "wait for files", "notify RECORDING SAVED: Now capturing Region 800x600", "restart daemon"]);
}

#[test]
fn test_a_new_target_with_replay_on_says_the_replay_starts_over() {
    let mut bench = Bench::new(with_replay(), World::default());
    bench.log.take();
    let window = ScytheConfig { capture_target: "window".into(), ..with_replay() };
    assert!(!reload(&mut bench, window));
    assert_eq!(bench.log.take(), ["wait for files", "notify RECORDING SAVED: Now capturing a window; the replay starts over", "restart daemon"]);
}

/// Drawing a region while the screen is captured keeps it for later.
#[test]
fn test_settings_of_a_target_not_in_use_change_nothing() {
    let mut bench = Bench::new(with_replay(), World::default());
    for ms in (1000..1200).step_by(20) {
        bench.frame(ms as u8, ms);
    }
    let buffered = bench.recorder.replay.content().len();
    bench.log.take();
    let drawn = ScytheConfig { capture_region: Some([0, 0, 640, 480]), capture_window: "0x3a00007".into(), ..with_replay() };
    assert!(reload(&mut bench, drawn));
    assert_eq!(bench.recorder.replay.content().len(), buffered);
    let other_screen = ScytheConfig { capture_screen: "HDMI-1".into(), ..with_replay() };
    assert!(!reload(&mut bench, other_screen), "another screen is not captured");
}

/// When the sound server restarted, everything recorded later was silent.
#[test]
fn test_lost_sound_is_started_again_less_and_less_often() {
    let world = World::default();
    let lost = world.audio_lost.clone();
    let mut bench = Bench::new(no_replay(), world);
    bench.tick(2500);
    bench.log.take();
    lost.store(true, Ordering::SeqCst);
    for second in 3..60 {
        bench.tick(second * 1000);
    }
    let tries = bench.log.take().iter().filter(|entry| *entry == "revive audio").count();
    assert!((3..=6).contains(&tries), "{} tries in a minute", tries);
}

/// Two pauses. Picture and sound both go on where they stopped.
#[test]
fn test_a_paused_recording_has_no_gap() {
    let mut bench = Bench::new(no_replay(), World::default());
    assert_eq!(bench.ask_at(Command::StartRecording, 60), None);
    bench.run(60..160);
    assert_eq!(bench.ask_at(Command::PauseRecording, 160), Some(Ok(())));
    bench.run(160..400);
    assert_eq!(bench.ask_at(Command::ResumeRecording, 400), Some(Ok(())));
    bench.run(400..450);
    assert_eq!(bench.ask_at(Command::TogglePause, 450), Some(Ok(())));
    bench.run(450..700);
    assert_eq!(bench.ask_at(Command::TogglePause, 700), Some(Ok(())));
    bench.run(700..800);
    assert_eq!(bench.ask_at(Command::StopRecording, 800), Some(Ok(())));

    let log = bench.log.take();
    let of = |stream: &str| log.iter().filter_map(|entry| entry.strip_prefix(stream)?.parse().ok()).collect::<Vec<i64>>();
    let (video, audio) = (of("v"), of("a"));
    assert!((245..=251).contains(&video.len()), "{} frames of 250", video.len());
    assert_eq!(video, (0..video.len() as i64).collect::<Vec<_>>());
    assert!(audio.windows(2).all(|pair| pair[1] - pair[0] == CHUNK as i64), "the sound has a gap: {:?}", audio);
    let apart = (video.len() as i64 * 800 - audio.len() as i64 * CHUNK as i64) / 48;
    assert!(apart.abs() < 100, "picture and sound end {} ms apart", apart);
}

#[test]
fn test_there_is_nothing_to_pause_without_a_recording() {
    let mut bench = Bench::new(with_replay(), World::default());
    for command in [Command::PauseRecording, Command::ResumeRecording, Command::TogglePause] {
        assert_eq!(bench.ask_at(command, 60), Some(Err(NOT_RECORDING.to_string())));
    }
}

/// Once the last frames from before the pause are out, a pause costs nothing.
#[test]
fn test_a_paused_recording_does_not_keep_capture_running() {
    let mut bench = Bench::new(no_replay(), World::default());
    bench.ask_at(Command::StartRecording, 60);
    bench.run(60..120);
    bench.ask_at(Command::PauseRecording, 120);
    bench.log.take();
    bench.run(120..130);
    let log = bench.log.take();
    assert!(log.iter().any(|entry| entry == "v59"), "the last frame is missing: {:?}", log);
    assert!(log.contains(&"capture false".to_string()));
    assert!(bench.recorder.state.recording.is_paused());
}

/// The replay and a livestream have nothing to do with a pause.
#[test]
fn test_the_replay_goes_on_while_the_recording_is_paused() {
    let mut bench = Bench::new(with_replay(), World::default());
    bench.ask_at(Command::StartRecording, 60);
    bench.run(60..120);
    assert_eq!(bench.ask_at(Command::PauseRecording, 120), Some(Ok(())));
    bench.run(120..300);
    bench.log.take();
    bench.run(300..360);
    assert!(bench.written("v").is_empty(), "recorded while paused");
    let replay = bench.recorder.replay.content();
    let video: Vec<i64> = replay.iter().filter(|p| p.stream_index() == 0).map(Packet::pts).collect();
    assert!(video.len() > 290);
    assert!(video.windows(2).all(|pair| pair[1] == pair[0] + 1), "the replay has a gap");
}

#[test]
fn test_a_paused_recording_can_be_stopped() {
    let (mut bench, _) = recording(World::default());
    assert_eq!(bench.ask(Command::PauseRecording, 1120).try_recv(), Ok(Ok(())));
    bench.log.take();
    assert_eq!(bench.ask(Command::StopRecording, 5000).try_recv(), Ok(Ok(())));
    assert_eq!(bench.log.take(), ["finish"]);
    assert!(!bench.recorder.state.recording.is_paused());
    // The next one is not paused.
    bench.ask(Command::StartRecording, 6000);
    assert!(!bench.recorder.is_paused());
}

/// Each asks for something else, so the second is not the same key press.
#[test]
fn test_the_last_seconds_are_saved_on_their_own() {
    let mut bench = Bench::new(with_replay(), World::default());
    for command in [Command::SaveReplayLast(60), Command::SaveReplayLast(60), Command::SaveReplay] {
        assert_eq!(bench.ask(command, 1000).try_recv(), Ok(Ok(())));
    }
    assert_eq!(bench.log.take(), ["save Some(60)", "save None"]);
    assert!(bench.ask(Command::SaveReplayLast(0), 3000).try_recv().unwrap().is_err());
}

#[test]
fn test_the_status_says_how_much_replay_there_is() {
    let mut bench = Bench::new(with_replay(), World::default());
    bench.recorder.encoders.force_keyframe();
    bench.run(60..60 + 5 * 60 + 10);
    bench.tick(6200);
    assert_eq!(bench.recorder.state.replay_seconds.load(Ordering::Relaxed), 5);
    bench.recorder.set_replay(false);
    assert_eq!(bench.recorder.state.replay_seconds.load(Ordering::Relaxed), 0);
}

fn two_tracks() -> ScytheConfig {
    let track = |name: &str, source| AudioTrack { name: name.into(), sources: vec![source] };
    ScytheConfig { audio_tracks: vec![track("Game", AudioSource::System), track("Voice", AudioSource::Microphone)], ..no_replay() }
}

/// Each track has a clock of its own: one can start or fail without the other.
#[test]
fn test_every_track_goes_to_its_own_stream() {
    let mut bench = Bench::new(two_tracks(), World::default());
    bench.ask_at(Command::StartRecording, 60);
    bench.run(60..120);
    // The microphone comes in a second later, and stays there.
    bench.audio_tx.send(sound(1)).unwrap();
    bench.run(120..122);
    let log = bench.log.take();
    let voice: Vec<i64> = log.iter().filter_map(|entry| entry.strip_prefix('b')?.parse().ok()).collect();
    assert!(log.iter().any(|entry| entry == "a0"));
    assert_eq!(voice.len(), 1);
    assert!((voice[0] - 48_000).abs() < 2_000, "heard after 1 s, placed at {} ms", voice[0] / 48);
    // Left over from other settings.
    bench.audio_tx.send(sound(7)).unwrap();
    bench.run(122..124);
}

/// The encoders and the replay are made for a number of tracks. What is in
/// them and what they are called can change at any time.
#[test]
fn test_only_another_number_of_tracks_takes_a_new_daemon() {
    let mut bench = Bench::new(two_tracks(), World::default());
    let mut config = two_tracks();
    config.audio_tracks[0].name = "Doom".into();
    assert!(reload(&mut bench, config.clone()));
    assert!(bench.log.take().is_empty(), "a new name restarted the sound");
    config.audio_tracks[0].sources = vec![AudioSource::App("Doom".into())];
    assert!(reload(&mut bench, config.clone()));
    assert_eq!(bench.log.take(), ["restart audio"]);
    config.audio_tracks.pop();
    assert!(!reload(&mut bench, config));
}

#[test]
fn test_sound_that_cannot_be_recorded_is_reported() {
    let world = World { audio_error: Some("this system uses PulseAudio".into()), ..World::default() };
    let mut bench = Bench::new(no_replay(), world);
    let (reply, answer) = bounded(1);
    let config = ScytheConfig { mic_volume: 0.1, ..no_replay() };
    assert!(matches!(bench.recorder.apply_config(config, Some(reply)), After::GoOn));
    assert_eq!(answer.try_recv(), Ok(Err("this system uses PulseAudio".into())));
}

/// The stream just went off, and the user went on talking to nobody.
#[test]
fn test_a_livestream_that_breaks_is_reported() {
    let mut bench = Bench::new(no_replay(), World::default());
    let time = bench.recorder.time_bases;
    let mut end = |lost| {
        bench.recorder.stream = Some(Livestream::ended(lost, time));
        bench.recorder.state.streaming.start(Instant::now());
        bench.recorder.tick(bench.start + Duration::from_millis(100));
        assert!(bench.recorder.stream.is_none());
        assert_eq!(bench.recorder.state.streaming.seconds(Instant::now()), None);
        bench.log.take().into_iter().filter(|entry| entry.starts_with("notify")).collect::<Vec<_>>()
    };
    assert_eq!(end(Some("Broken pipe")), ["notify LIVESTREAM: The connection to the server was lost: Broken pipe"]);
    // One that never connected: the answer to the command said so.
    assert!(end(None).is_empty());
}
