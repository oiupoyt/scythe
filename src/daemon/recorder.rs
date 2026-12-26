//! The recorder: takes frames, sound and commands, and sends what it encodes
//! to the recording, the livestream and the replay.

use super::clock::{AudioPtsClock, VideoPtsClock};
use super::encoders::Encoders;
use super::host::{Host, PacketSink};
use super::ipc_server::Request;
use super::livestream::Livestream;
use super::replay::{ReplayBuffer, SaveJob};
use super::segment::Segment;
use super::capture::frame_size;
use super::state::{DaemonState, Phase, RESTARTING};
use super::trim_memory;
use crate::capture::Frame;
use crate::capture::audio::{CHANNELS, Chunk, SAMPLE_RATE};
use crate::capture::target::{Framing, Target};
use crate::config::{AudioSource, ScytheConfig};
use crate::ipc::{Command, Reply, ToastIcon};
use crate::muxer::TimeBases;
use crate::ring::Packet;
use crossbeam_channel::{Receiver, Sender};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

/// How long a resumed recorder waits for a fresh frame. A portal sends
/// nothing until the screen changes, so none may come.
const RESUME_FRAME_WAIT: Duration = Duration::from_millis(300);

/// Two saves closer together than this are one key press.
const SAVE_DEBOUNCE: Duration = Duration::from_millis(800);

/// How often freed memory is handed back while nothing is going on.
const IDLE_TRIM: Duration = Duration::from_secs(5);

/// How often to look whether sound still arrives.
const AUDIO_CHECK: Duration = Duration::from_secs(2);
/// The longest wait between two tries to get lost sound back.
const LONGEST_AUDIO_WAIT: Duration = Duration::from_secs(60);

/// How often the length of the replay is measured, for the status.
const REPLAY_CHECK: Duration = Duration::from_millis(500);

const NOT_RECORDING: &str = "nothing is being recorded";

/// What reaches the recorder.
pub(super) struct Inputs {
    pub(super) shutdown: Receiver<Sender<()>>,
    pub(super) requests: Receiver<Request>,
    pub(super) audio: Receiver<Chunk>,
    pub(super) frames: Receiver<Frame>,
}

/// Whether the recorder goes on after something it was told.
#[must_use]
enum After {
    GoOn,
    /// Only a new daemon can work with this config. The reply, if any, is
    /// given once what was being recorded is written.
    Replace(Box<ScytheConfig>, Option<Sender<Reply>>),
}

/// Decides when the next frame is due.
struct Pacer {
    interval: Duration,
    next: Instant,
    last: Option<Instant>,
}

impl Pacer {
    fn new(fps: u32, start: Instant) -> Self {
        Self { interval: Duration::from_nanos(1_000_000_000 / fps.max(1) as u64), next: start, last: None }
    }

    /// Whether a frame that just arrived should be encoded. Follows a fixed
    /// schedule, so a source running faster than the frame rate is thinned
    /// out evenly.
    fn due_for_arrival(&self, now: Instant) -> bool {
        now + self.interval / 8 >= self.next
    }

    /// Whether the last frame has to be repeated because no new one came.
    fn due_for_repeat(&self, now: Instant) -> bool {
        self.last.is_none_or(|last| now.duration_since(last) >= self.interval - self.interval / 8)
    }

    fn encoded(&mut self, now: Instant) {
        self.last = Some(now);
        self.next += self.interval;
        if self.next <= now {
            // Fell behind: go on from here instead of catching up.
            self.next = now + self.interval;
        }
    }
}

/// The picture to encode next.
struct Screen {
    latest: Option<Frame>,
    /// `latest` has not been encoded yet.
    fresh: bool,
    /// The pixels encoded last. Kept, not just their address: once freed, the
    /// address goes to a later picture, which would then pass for this one.
    encoded: Option<Arc<Vec<u8>>>,
    /// The last frame before capture paused.
    paused: Option<Frame>,
    resumed_at: Instant,
    capture_wanted: bool,
}

/// The pixels of a frame that is in memory.
fn pixels(frame: &Frame) -> Option<&Arc<Vec<u8>>> {
    match frame {
        Frame::Raw { data, .. } => Some(data),
        #[cfg(target_os = "linux")]
        Frame::DmaBuf(_) => None,
    }
}

struct Recording {
    segment: Segment,
    /// Opened with the first keyframe.
    file: Option<Box<dyn PacketSink>>,
    /// Who to tell once the file is open.
    started: Option<Sender<Reply>>,
    /// The first error while writing.
    error: Option<String>,
    paused: bool,
}

impl Recording {
    fn write(&mut self, packet: &Packet) {
        if let Some(file) = &mut self.file
            && let Err(e) = file.write(packet)
            && self.error.is_none()
        {
            eprintln!("Error writing the recording: {}", e);
            self.error = Some(e);
        }
    }
}

/// A screenshot that waits for a picture.
struct Screenshot {
    path: String,
    reply: Option<Sender<Reply>>,
    since: Instant,
}

/// How long a screenshot waits for the screen.
const SCREENSHOT_LIMIT: Duration = Duration::from_secs(2);

pub(super) fn answer(to: Option<Sender<Reply>>, reply: Reply) {
    if let Some(to) = to {
        let _ = to.send(reply);
    }
}

/// Whether a change needs a new capture session and encoder.
fn needs_restart(old: &ScytheConfig, new: &ScytheConfig) -> bool {
    target_changed(old, new)
        || old.show_cursor != new.show_cursor
        || old.fps != new.fps
        || old.video_codec != new.video_codec
        || old.color_range != new.color_range
        || old.video_quality_mode != new.video_quality_mode
        || old.audio_codec != new.audio_codec
        || old.sound_tracks().len() != new.sound_tracks().len()
        || old.record_low_power != new.record_low_power
}

/// Whether something else is to be captured. Settings of a target that is
/// not chosen change nothing.
fn target_changed(old: &ScytheConfig, new: &ScytheConfig) -> bool {
    Target::from_config(old) != Target::from_config(new)
}

/// What a config captures, for people, before anything is opened.
fn describe(config: &ScytheConfig) -> String {
    match Target::from_config(config) {
        Target::Screen { output } if output.is_empty() => "the screen".to_string(),
        Target::Screen { output } => output,
        Target::Window { .. } => "a window".to_string(),
        Target::Region(region) => format!("Region {}x{}", region.width, region.height),
    }
}

fn audio_changed(old: &ScytheConfig, new: &ScytheConfig) -> bool {
    old.audio_device != new.audio_device
        || old.audio_mode != new.audio_mode
        || old.mic_volume != new.mic_volume
        || old.system_volume != new.system_volume
        || sources(old) != sources(new)
}

/// What is in each track, whatever it is called.
fn sources(config: &ScytheConfig) -> Vec<Vec<AudioSource>> {
    config.sound_tracks().into_iter().map(|track| track.sources).collect()
}

pub(super) struct Recorder {
    config: ScytheConfig,
    encoders: Box<dyn Encoders>,
    host: Box<dyn Host>,
    state: Arc<DaemonState>,
    time_bases: TimeBases,
    /// How frames become the picture the encoder was opened for.
    framing: Framing,

    /// Zero on the timeline that video and audio share.
    start: Instant,
    video_clock: VideoPtsClock,
    /// One for each track.
    audio_clocks: Vec<AudioPtsClock>,
    audio_check: Instant,
    audio_wait: Duration,

    pacer: Pacer,
    screen: Screen,
    recording: Option<Recording>,
    stream: Option<Livestream>,
    replay: ReplayBuffer,

    screenshot: Option<Screenshot>,

    /// When something was saved last, and how many seconds of it.
    last_save: Option<(Instant, Option<u32>)>,
    replay_check: Instant,
    last_trim: Instant,
    last_encode_error: Option<String>,
}

impl Recorder {
    pub(super) fn new(
        config: ScytheConfig,
        encoders: Box<dyn Encoders>,
        host: Box<dyn Host>,
        state: Arc<DaemonState>,
        framing: Framing,
        start: Instant,
    ) -> Result<Self, String> {
        let time_bases = encoders.params(&config)?.time_bases();
        let mut recorder = Self {
            time_bases,
            framing,
            start,
            video_clock: VideoPtsClock::new(),
            audio_clocks: config.sound_tracks().iter().map(|_| AudioPtsClock::new(SAMPLE_RATE)).collect(),
            audio_check: start + AUDIO_CHECK,
            audio_wait: AUDIO_CHECK,
            pacer: Pacer::new(config.fps, start),
            screen: Screen { latest: None, fresh: false, encoded: None, paused: None, resumed_at: start, capture_wanted: true },
            recording: None,
            stream: None,
            replay: ReplayBuffer::new(&config, false),
            screenshot: None,
            last_save: None,
            replay_check: start,
            last_trim: start,
            last_encode_error: None,
            config,
            encoders,
            host,
            state,
        };
        recorder.set_replay(recorder.replay_allowed());
        Ok(recorder)
    }

    /// Runs until the daemon is replaced or exits.
    pub(super) fn run(mut self, inputs: &Inputs) {
        let ticker = crossbeam_channel::tick(self.pacer.interval);
        // Audio capture was running before this timeline began. What it
        // captured until now has no place on it.
        while inputs.audio.try_recv().is_ok() {}
        loop {
            self.begin_pass(inputs, Instant::now());
            let after = crossbeam_channel::select! {
                recv(inputs.shutdown) -> finished => {
                    if let Ok(finished) = finished {
                        self.stop_all(&inputs.audio, Instant::now());
                        let _ = finished.send(());
                    }
                    After::GoOn
                }
                recv(inputs.requests) -> request => match request {
                    Ok(request) => self.handle(request, &inputs.audio, Instant::now()),
                    Err(_) => After::GoOn,
                },
                recv(inputs.audio) -> chunk => {
                    if let Ok(chunk) = chunk {
                        self.audio_arrived(chunk, Instant::now());
                    }
                    After::GoOn
                }
                recv(inputs.frames) -> frame => match frame {
                    Ok(frame) => self.frame_arrived(inputs.frames.try_iter().last().unwrap_or(frame), Instant::now()),
                    Err(_) => After::GoOn,
                },
                recv(ticker) -> _ => {
                    while ticker.try_recv().is_ok() {}
                    self.tick(Instant::now());
                    After::GoOn
                }
            };
            if let After::Replace(config, reply) = after {
                return self.replace_daemon(&config, reply, inputs, Instant::now());
            }
        }
    }

    /// What comes first on every pass. Encoding a frame can block in a GPU
    /// sync for most of a frame interval, and select! takes one ready channel
    /// at random. Taking the audio first keeps its queue from filling up and
    /// the sound server from dropping samples.
    fn begin_pass(&mut self, inputs: &Inputs, now: Instant) {
        self.take_audio(&inputs.audio, now);
        self.update_capture(&inputs.frames, now);
    }

    fn capture_needed(&self) -> bool {
        self.recording.as_ref().is_some_and(|recording| recording.segment.wants_video()) || self.stream.is_some() || self.replay.is_active() || self.screenshot.is_some()
    }

    /// Lower bound for the pts of the next video frame.
    fn next_pts(&self, now: Instant) -> i64 {
        self.video_clock.next_floor(now.duration_since(self.start), self.config.fps)
    }

    // ---- frames

    /// Keeps the screencast running only while something uses frames.
    fn update_capture(&mut self, frames: &Receiver<Frame>, now: Instant) {
        let wanted = self.capture_needed();
        if wanted == self.screen.capture_wanted {
            return;
        }
        self.screen.capture_wanted = wanted;
        self.host.set_capture_wanted(wanted);
        if wanted {
            self.screen.resumed_at = now;
            // The encoder still holds frames from before the pause; the
            // replay starts on a keyframe from after it.
            self.replay.restart_from(self.next_pts(now));
            self.encoders.force_keyframe();
        } else {
            // What is queued now is stale by the time capture resumes,
            // except as the picture of a static screen: the newest frame is
            // kept for that. A DMA-BUF frame only borrows a buffer PipeWire
            // reuses, so only one in memory is kept.
            let newest = frames.try_iter().last().or(self.screen.latest.take());
            self.screen.latest = None;
            self.screen.paused = newest.filter(|frame| matches!(frame, Frame::Raw { .. }));
            self.screen.fresh = false;
            self.screen.encoded = None;
        }
    }

    fn frame_arrived(&mut self, frame: Frame, now: Instant) -> After {
        // A window being resized is fitted into the picture. A screen of
        // another size had its mode changed, and is captured anew.
        let size = frame_size(&frame);
        if self.framing.view(size).is_none() {
            let canvas = self.framing.canvas();
            println!("The screen is {}x{} now, not {}x{}", size.0, size.1, canvas.0, canvas.1);
            return After::Replace(Box::new(self.config.clone()), None);
        }
        self.screen.latest = Some(frame);
        self.screen.paused = None;
        self.take_screenshot();
        self.screen.fresh = self.capture_needed();
        if self.screen.fresh && self.pacer.due_for_arrival(now) {
            self.encode(now);
        }
        After::GoOn
    }

    fn tick(&mut self, now: Instant) {
        self.check_audio(now);
        self.check_replay(now);
        if self.stream.as_ref().is_some_and(|stream| !stream.is_alive()) {
            self.stop_stream();
        }
        if !self.capture_needed() {
            self.screen.fresh = false;
            if now.duration_since(self.last_trim) >= IDLE_TRIM {
                self.last_trim = now;
                trim_memory();
            }
            return;
        }
        if self.screenshot.as_ref().is_some_and(|asked| now.duration_since(asked.since) > SCREENSHOT_LIMIT) {
            answer(self.screenshot.take().and_then(|asked| asked.reply), Err("no picture of the screen came".to_string()));
        }
        if self.screen.latest.is_none() {
            // Just resumed: wait for a fresh frame rather than repeat the
            // one from before the pause, unless none comes.
            if self.screen.paused.is_none() || now.duration_since(self.screen.resumed_at) < RESUME_FRAME_WAIT {
                return;
            }
            self.screen.latest = self.screen.paused.take();
            self.screen.fresh = true;
        }
        self.take_screenshot();
        if self.pacer.due_for_repeat(now) {
            self.encode(now);
        }
    }

    /// Hands the latest picture over, if a screenshot waits for one.
    fn take_screenshot(&mut self) {
        if let Some(frame) = self.screen.latest.clone()
            && let Some(Screenshot { path, reply, .. }) = self.screenshot.take()
        {
            self.host.save_screenshot(frame, path, reply);
        }
    }

    /// Encodes the latest frame, or repeats it if it was encoded already.
    fn encode(&mut self, now: Instant) {
        let Some(frame) = &self.screen.latest else { return };
        // Only frames the framing takes get this far.
        let Some(view) = self.framing.view(frame_size(frame)) else { return };
        let pts = self.video_clock.next(now.duration_since(self.start), self.config.fps);
        self.pacer.encoded(now);

        let encoded_before = pixels(frame).zip(self.screen.encoded.as_ref()).is_some_and(|(now, before)| Arc::ptr_eq(now, before));
        let result = if self.screen.fresh && !encoded_before {
            self.encoders.video(frame, &view, pts)
        } else {
            // Fails when the encoder has nothing to repeat yet.
            self.encoders.video_again(pts).or_else(|_| self.encoders.video(frame, &view, pts))
        };
        match result {
            Ok(packets) => {
                self.screen.fresh = false;
                self.screen.encoded = pixels(frame).cloned();
                self.last_encode_error = None;
                self.video_encoded(packets);
            }
            Err(e) => {
                // An error can come back every tick. Each is reported once.
                if self.last_encode_error.as_ref() != Some(&e) {
                    eprintln!("Video encoding error: {}", e);
                    self.last_encode_error = Some(e.clone());
                }
                if self.recording.as_ref().is_some_and(|recording| recording.file.is_none()) {
                    self.give_up_recording(e);
                }
            }
        }
    }

    /// Ends a recording that never got a file.
    fn give_up_recording(&mut self, why: String) {
        eprintln!("Failed to start recording: {}", why);
        if let Some(recording) = self.recording.take() {
            answer(recording.started, Err(why));
        }
        self.state.recording.stop();
    }

    fn video_encoded(&mut self, packets: Vec<Packet>) {
        for mut packet in packets {
            packet.set_stream_index(0);
            self.record_video(&packet);
            if let Some(stream) = &mut self.stream {
                for placed in stream.segment.video(&packet) {
                    stream.send(placed);
                }
            }
            self.replay.push_video(packet);
        }
    }

    fn record_video(&mut self, packet: &Packet) {
        let Some(recording) = &mut self.recording else { return };
        let placed = recording.segment.video(packet);
        if placed.is_empty() {
            return;
        }
        if recording.file.is_none() {
            let opened = self.encoders.params(&self.config).and_then(|params| self.host.open_recording(&self.config, &params));
            match opened {
                Ok(file) => {
                    recording.file = Some(file);
                    answer(recording.started.take(), Ok(()));
                }
                Err(e) => return self.give_up_recording(e),
            }
        }
        for packet in &placed {
            recording.write(packet);
        }
    }

    // ---- sound

    /// Handles every chunk already waiting. The recorder can be blocked in a
    /// GPU sync for 100 ms and more, so sound from the last moments of a
    /// recording is still queued when it is stopped.
    fn take_audio(&mut self, audio: &Receiver<Chunk>, now: Instant) {
        while let Ok(chunk) = audio.try_recv() {
            self.audio_arrived(chunk, now);
        }
    }

    fn audio_arrived(&mut self, chunk: Chunk, now: Instant) {
        let Chunk { track, mut samples } = chunk;
        if self.state.audio_muted.load(Ordering::Relaxed) {
            samples.fill(0.0);
        }
        let frames = samples.len() / CHANNELS as usize;
        let Some(clock) = self.audio_clocks.get_mut(track) else { return };
        let Some(pts) = clock.stamp(now.duration_since(self.start), frames) else { return };
        let Ok(packets) = self.encoders.audio(track, pts, &samples) else { return };
        for mut packet in packets {
            packet.set_stream_index(1 + track as i32);
            if let Some(recording) = &mut self.recording
                && let Some(placed) = recording.segment.audio(track, &packet)
            {
                recording.write(&placed);
            }
            if track == 0
                && let Some(stream) = &mut self.stream
                && let Some(placed) = stream.segment.audio(track, &packet)
            {
                stream.send(placed);
            }
            self.replay.push_audio(packet);
        }
    }

    /// Starts audio capture again when it has ended by itself, as it does
    /// when the sound server restarts.
    fn check_audio(&mut self, now: Instant) {
        if now < self.audio_check {
            return;
        }
        if self.host.audio_lost() {
            println!("Sound capture ended; starting it again");
            for track in self.host.revive_audio() {
                if let Some(clock) = self.audio_clocks.get_mut(track) {
                    clock.restart();
                }
            }
            self.audio_wait = (self.audio_wait * 2).min(LONGEST_AUDIO_WAIT);
        } else {
            self.audio_wait = AUDIO_CHECK;
        }
        self.audio_check = now + self.audio_wait;
    }

    /// Measures the replay for the status.
    fn check_replay(&mut self, now: Instant) {
        if now >= self.replay_check {
            self.replay_check = now + REPLAY_CHECK;
            self.state.replay_seconds.store(self.replay.seconds(self.time_bases), Ordering::Relaxed);
        }
    }

    // ---- commands

    fn handle(&mut self, request: Request, audio: &Receiver<Chunk>, now: Instant) -> After {
        let Request { command, reply } = request;
        match command {
            Command::StartRecording => self.start_recording(reply, now),
            Command::StopRecording => self.stop_recording(reply, audio, now),
            Command::ToggleRecording if self.recording.is_some() => self.stop_recording(reply, audio, now),
            Command::ToggleRecording => self.start_recording(reply, now),
            Command::StartStreaming => self.start_stream(reply, now),
            Command::StopStreaming => {
                self.stop_stream();
                answer(reply, Ok(()));
            }
            Command::ToggleStreaming if self.stream.is_some() => {
                self.stop_stream();
                answer(reply, Ok(()));
            }
            Command::ToggleStreaming => self.start_stream(reply, now),
            Command::SaveReplay => self.save_replay(None, reply, now),
            Command::SaveReplayLast(seconds) => self.save_replay(Some(seconds), reply, now),
            Command::PauseRecording => answer(reply, self.pause_recording(now)),
            Command::ResumeRecording => answer(reply, self.resume_recording(now)),
            Command::TogglePause if self.is_paused() => answer(reply, self.resume_recording(now)),
            Command::TogglePause => answer(reply, self.pause_recording(now)),
            Command::Screenshot(path) => {
                self.screenshot = Some(Screenshot { path, reply, since: now });
                // Kept while capture runs, and dropped when it pauses: if
                // there is one, it is what the screen shows.
                self.take_screenshot();
            }
            Command::PowerStateChanged(connected) => {
                self.power_changed(connected);
                answer(reply, Ok(()));
            }
            Command::ReloadConfig => match ScytheConfig::read() {
                Ok(config) => return self.apply_config(config, reply),
                Err(e) => answer(reply, Err(e)),
            },
            // The IPC server sees to these.
            Command::GetStatus
            | Command::SetReplay(_)
            | Command::ToggleCursor
            | Command::CycleAudioMode
            | Command::ShowOverlay
            | Command::StopDaemon => answer(reply, Ok(())),
        }
        After::GoOn
    }

    fn start_recording(&mut self, reply: Option<Sender<Reply>>, now: Instant) {
        if self.recording.is_some() {
            // Asked to record while paused, it records.
            return answer(reply, self.resume_recording(now));
        }
        let segment = Segment::new(self.next_pts(now), self.time_bases);
        self.recording = Some(Recording { segment, file: None, started: reply, error: None, paused: false });
        self.state.recording.start(now);
        self.screen.fresh = true;
        self.encoders.force_keyframe();
    }

    fn is_paused(&self) -> bool {
        self.recording.as_ref().is_some_and(|recording| recording.paused)
    }

    /// Leaves out what comes from now on, until the recording is resumed.
    fn pause_recording(&mut self, now: Instant) -> Reply {
        let recording = self.recording.as_mut().ok_or(NOT_RECORDING)?;
        if recording.file.is_none() {
            return Err("the recording is still starting".to_string());
        }
        if !recording.paused {
            recording.paused = true;
            recording.segment.pause(self.video_clock.peek(now.duration_since(self.start), self.config.fps));
            self.state.recording.pause(now);
            println!("Recording paused.");
        }
        Ok(())
    }

    fn resume_recording(&mut self, now: Instant) -> Reply {
        let recording = self.recording.as_mut().ok_or(NOT_RECORDING)?;
        if recording.paused {
            recording.paused = false;
            recording.segment.resume(self.video_clock.peek(now.duration_since(self.start), self.config.fps));
            self.state.recording.resume(now);
            self.screen.fresh = true;
            self.encoders.force_keyframe();
            println!("Recording resumed.");
        }
        Ok(())
    }

    fn stop_recording(&mut self, reply: Option<Sender<Reply>>, audio: &Receiver<Chunk>, now: Instant) {
        self.take_audio(audio, now);
        let Some(recording) = self.recording.take() else {
            return answer(reply, Err(NOT_RECORDING.to_string()));
        };
        self.state.recording.stop();
        match recording.file {
            Some(file) => self.host.finish_recording(file, recording.error, reply),
            None => {
                let nothing = Err("stopped before the first frame".to_string());
                answer(recording.started, nothing.clone());
                answer(reply, nothing);
            }
        }
    }

    fn start_stream(&mut self, reply: Option<Sender<Reply>>, now: Instant) {
        if self.stream.is_some() {
            return answer(reply, Ok(()));
        }
        let key = self.config.stream_key.trim();
        if key.is_empty() {
            return answer(reply, Err("there is no stream key in Settings".to_string()));
        }
        let url = format!("{}/{}", self.config.stream_url.trim().trim_end_matches('/'), key);
        match self.encoders.params(&self.config) {
            Ok(params) => {
                self.stream = Some(Livestream::start(url, params, self.next_pts(now), reply));
                self.state.streaming.start(now);
                self.screen.fresh = true;
                self.encoders.force_keyframe();
            }
            Err(e) => answer(reply, Err(e)),
        }
    }

    fn stop_stream(&mut self) {
        if self.stream.take().is_some() {
            println!("Livestream stopped.");
        }
        self.state.streaming.stop();
    }

    /// Saves the last seconds of the replay, or all of it.
    fn save_replay(&mut self, last: Option<u32>, reply: Option<Sender<Reply>>, now: Instant) {
        if !self.replay.is_active() {
            return answer(reply, Err("replay is turned off".to_string()));
        }
        if last == Some(0) {
            return answer(reply, Err("there is nothing in 0 seconds".to_string()));
        }
        if self.last_save.is_some_and(|(at, what)| what == last && now.duration_since(at) <= SAVE_DEBOUNCE) {
            return answer(reply, Ok(()));
        }
        self.last_save = Some((now, last));
        match self.encoders.params(&self.config) {
            Ok(params) => self.host.save_replay(SaveJob { packets: self.replay.content(), last, params, config: self.config.clone(), reply }),
            Err(e) => answer(reply, Err(e)),
        }
    }

    fn replay_allowed(&self) -> bool {
        self.config.replay_enabled && (!self.config.autostart_power_only || self.host.on_ac_power())
    }

    fn set_replay(&mut self, on: bool) {
        self.replay.set_active(on);
        self.state.replay_active.store(on, Ordering::SeqCst);
        if !on {
            self.state.replay_seconds.store(0, Ordering::Relaxed);
        }
    }

    fn power_changed(&mut self, connected: bool) {
        let was_on = self.replay.is_active();
        self.set_replay(self.replay_allowed());
        let is_on = self.replay.is_active();
        if is_on == was_on {
            return;
        }
        println!("Power {}: replay {}.", if connected { "connected" } else { "lost" }, if is_on { "resumed" } else { "paused" });
        if is_on {
            self.screen.fresh = true;
            self.encoders.force_keyframe();
        }
        if self.config.show_replay_notifications {
            if is_on {
                self.host.notify("POWER", "Power connected, turning on replay", ToastIcon::Replay);
            } else {
                self.host.notify("POWER", "Power lost, turning off replay", ToastIcon::Error);
            }
        }
    }

    fn apply_config(&mut self, new: ScytheConfig, reply: Option<Sender<Reply>>) -> After {
        if needs_restart(&self.config, &new) {
            return After::Replace(Box::new(new), reply);
        }
        let old = std::mem::replace(&mut self.config, new);
        if crate::hotkey::hotkeys_changed(&old, &self.config) {
            self.host.rebind_hotkeys(&self.config);
        }
        self.set_replay(self.replay_allowed());
        self.replay.resize(&self.config);
        self.state.audio_muted.store(self.config.is_muted(), Ordering::SeqCst);
        println!("Daemon config reloaded! Audio mode: {} replay_effective: {}", self.config.audio_mode, self.replay.is_active());

        // Restarting audio leaves a gap in a running recording, so only for
        // a reason.
        let mut outcome = Ok(());
        if audio_changed(&old, &self.config) {
            outcome = self.host.restart_audio(&self.config);
            // Capture was down meanwhile, or off for as long as the mode was
            // muted.
            self.audio_clocks.iter_mut().for_each(AudioPtsClock::restart);
        }
        answer(reply, outcome);
        After::GoOn
    }

    fn replace_daemon(&mut self, new: &ScytheConfig, reply: Option<Sender<Reply>>, inputs: &Inputs, now: Instant) {
        // From here on the IPC server turns commands away. The ones that got
        // through before that are answered here.
        self.state.set_phase(Phase::Restarting);
        let recorded = self.recording.is_some();
        let replayed = self.replay.is_active();
        if recorded {
            // Whoever changed the config hears whether the recording was
            // written, once it is.
            self.stop_recording(reply, &inputs.audio, now);
        } else {
            answer(reply, Ok(()));
        }
        self.stop_all(&inputs.audio, now);
        if target_changed(&self.config, new) {
            let what = describe(new);
            println!("Capturing {} from now on", what);
            if recorded {
                self.host.notify("RECORDING SAVED", &format!("Now capturing {}", what), ToastIcon::Save);
            } else if replayed {
                self.host.notify("REPLAY", &format!("Now capturing {}; the replay starts over", what), ToastIcon::Replay);
            }
        }
        for request in inputs.requests.try_iter() {
            answer(request.reply, Err(RESTARTING.to_string()));
        }
        self.host.restart_daemon(&self.config, new);
    }

    /// Finishes everything being written.
    fn stop_all(&mut self, audio: &Receiver<Chunk>, now: Instant) {
        if self.recording.is_some() {
            self.stop_recording(None, audio, now);
        }
        self.stop_stream();
        self.host.wait_for_files();
    }
}

#[cfg(test)]
#[path = "recorder_tests.rs"]
mod tests;
