//! The recorder: takes frames, sound and commands, and sends what it encodes
//! to the recording, the livestream and the replay.

use super::clock::{AudioPtsClock, VideoPtsClock};
use super::encoders::{AudioFormat, Encoders};
use super::host::{Host, PacketSink};
use super::ipc_server::Request;
use super::livestream::Livestream;
use super::replay::{ReplayBuffer, SaveJob};
use super::segment::Segment;
use super::state::DaemonState;
use super::trim_memory;
use crate::capture::Frame;
use crate::config::ScytheConfig;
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

/// What reaches the recorder.
pub(super) struct Inputs {
    pub(super) shutdown: Receiver<Sender<()>>,
    pub(super) requests: Receiver<Request>,
    pub(super) audio: Receiver<Vec<f32>>,
    pub(super) frames: Receiver<Frame>,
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
    /// The buffer that was encoded last.
    encoded: usize,
    /// The last frame before capture paused.
    paused: Option<Frame>,
    resumed_at: Instant,
    capture_wanted: bool,
}

/// Identifies a frame's buffer. 0 for frames that are not in memory.
fn buffer_id(frame: &Frame) -> usize {
    match frame {
        Frame::Raw { data, .. } => Arc::as_ptr(data) as usize,
        _ => 0,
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

    fn finish(mut self) -> Reply {
        let result = match self.file.take() {
            Some(mut file) => {
                let finished = file.finish();
                self.error.take().map_or(finished, Err)
            }
            None => Err("stopped before the first frame".to_string()),
        };
        answer(self.started.take(), result.clone());
        result
    }
}

fn answer(to: Option<Sender<Reply>>, reply: Reply) {
    if let Some(to) = to {
        let _ = to.send(reply);
    }
}

/// Whether a change needs a new capture session and encoder.
fn needs_restart(old: &ScytheConfig, new: &ScytheConfig) -> bool {
    old.show_cursor != new.show_cursor
        || old.fps != new.fps
        || old.video_codec != new.video_codec
        || old.color_range != new.color_range
        || old.video_quality_mode != new.video_quality_mode
        || old.audio_codec != new.audio_codec
        || old.record_low_power != new.record_low_power
}

fn audio_changed(old: &ScytheConfig, new: &ScytheConfig) -> bool {
    old.audio_device != new.audio_device
        || old.audio_mode != new.audio_mode
        || old.mic_volume != new.mic_volume
        || old.system_volume != new.system_volume
}

pub(super) struct Recorder {
    config: ScytheConfig,
    encoders: Box<dyn Encoders>,
    host: Box<dyn Host>,
    state: Arc<DaemonState>,
    time_bases: TimeBases,

    /// Zero on the timeline that video and audio share.
    start: Instant,
    video_clock: VideoPtsClock,
    audio_clock: AudioPtsClock,
    audio_format: AudioFormat,
    audio_running: bool,

    pacer: Pacer,
    screen: Screen,
    recording: Option<Recording>,
    stream: Option<Livestream>,
    replay: ReplayBuffer,

    last_save: Option<Instant>,
    last_trim: Instant,
    last_encode_error: Option<String>,
}

impl Recorder {
    /// `audio` is the format captured, or None if audio capture is down.
    pub(super) fn new(
        config: ScytheConfig,
        encoders: Box<dyn Encoders>,
        host: Box<dyn Host>,
        state: Arc<DaemonState>,
        audio: Option<AudioFormat>,
        start: Instant,
    ) -> Result<Self, String> {
        let time_bases = encoders.params()?.time_bases();
        let format = audio.unwrap_or_default();
        let mut recorder = Self {
            time_bases,
            start,
            video_clock: VideoPtsClock::new(),
            audio_clock: AudioPtsClock::new(format.rate),
            audio_format: format,
            audio_running: audio.is_some(),
            pacer: Pacer::new(config.fps, start),
            screen: Screen { latest: None, fresh: false, encoded: 0, paused: None, resumed_at: start, capture_wanted: true },
            recording: None,
            stream: None,
            replay: ReplayBuffer::new(&config, false),
            last_save: None,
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
            // Encoding a frame can block in a GPU sync for most of a frame
            // interval, and select! takes one ready channel at random.
            // Taking the audio first on every pass keeps its queue from
            // filling up and the sound server from dropping samples.
            self.take_audio(&inputs.audio, Instant::now());
            self.update_capture(&inputs.frames, Instant::now());
            crossbeam_channel::select! {
                recv(inputs.shutdown) -> finished => {
                    if let Ok(finished) = finished {
                        self.stop_all(&inputs.audio, Instant::now());
                        let _ = finished.send(());
                    }
                }
                recv(inputs.requests) -> request => {
                    if let Ok(request) = request
                        && !self.handle(request, &inputs.audio, Instant::now())
                    {
                        return;
                    }
                }
                recv(inputs.audio) -> chunk => {
                    if let Ok(chunk) = chunk {
                        self.audio_arrived(chunk, Instant::now());
                    }
                }
                recv(inputs.frames) -> frame => {
                    if let Ok(frame) = frame {
                        let newest = inputs.frames.try_iter().last().unwrap_or(frame);
                        self.frame_arrived(newest, Instant::now());
                    }
                }
                recv(ticker) -> _ => {
                    while ticker.try_recv().is_ok() {}
                    self.tick(Instant::now());
                }
            }
        }
    }

    fn capture_needed(&self) -> bool {
        self.recording.is_some() || self.stream.is_some() || self.replay.is_active()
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
            self.screen.encoded = 0;
        }
    }

    fn frame_arrived(&mut self, frame: Frame, now: Instant) {
        self.screen.latest = Some(frame);
        self.screen.paused = None;
        self.screen.fresh = self.capture_needed();
        if self.screen.fresh && self.pacer.due_for_arrival(now) {
            self.encode(now);
        }
    }

    fn tick(&mut self, now: Instant) {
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
        if self.screen.latest.is_none() {
            // Just resumed: wait for a fresh frame rather than repeat the
            // one from before the pause, unless none comes.
            if self.screen.paused.is_none() || now.duration_since(self.screen.resumed_at) < RESUME_FRAME_WAIT {
                return;
            }
            self.screen.latest = self.screen.paused.take();
            self.screen.fresh = true;
        }
        if self.pacer.due_for_repeat(now) {
            self.encode(now);
        }
    }

    /// Encodes the latest frame, or repeats it if it was encoded already.
    fn encode(&mut self, now: Instant) {
        let Some(frame) = &self.screen.latest else { return };
        let pts = self.video_clock.next(now.duration_since(self.start), self.config.fps);
        self.pacer.encoded(now);

        let id = buffer_id(frame);
        let new = self.screen.fresh && (id == 0 || id != self.screen.encoded);
        let result = if new {
            self.encoders.video(frame, pts)
        } else {
            // Fails when the encoder has nothing to repeat yet.
            self.encoders.video_again(pts).or_else(|_| self.encoders.video(frame, pts))
        };
        self.screen.fresh = false;
        self.screen.encoded = id;

        match result {
            Ok(packets) => {
                self.last_encode_error = None;
                self.video_encoded(packets);
            }
            // A frame that no longer fits the encoder after a resolution
            // change fails every tick. Each error is reported once.
            Err(e) if self.last_encode_error.as_ref() != Some(&e) => {
                eprintln!("Video encoding error: {}", e);
                self.last_encode_error = Some(e);
            }
            Err(_) => {}
        }
    }

    fn video_encoded(&mut self, packets: Vec<Packet>) {
        for mut packet in packets {
            packet.set_stream_index(0);
            self.record_video(&packet);
            if let Some(stream) = &mut self.stream
                && let Some(placed) = stream.segment.video(&packet, self.time_bases.video)
            {
                stream.send(placed);
            }
            self.replay.push_video(packet);
        }
    }

    fn record_video(&mut self, packet: &Packet) {
        let Some(recording) = &mut self.recording else { return };
        let Some(placed) = recording.segment.video(packet, self.time_bases.video) else { return };
        if recording.file.is_none() {
            let opened = self.encoders.params().and_then(|params| self.host.open_recording(&self.config, &params));
            match opened {
                Ok(file) => {
                    recording.file = Some(file);
                    answer(recording.started.take(), Ok(()));
                }
                Err(e) => {
                    eprintln!("Failed to start recording: {}", e);
                    answer(recording.started.take(), Err(e));
                    self.recording = None;
                    self.state.recording.stop();
                    return;
                }
            }
        }
        recording.write(&placed);
    }

    // ---- sound

    /// Handles every chunk already waiting. The recorder can be blocked in a
    /// GPU sync for 100 ms and more, so sound from the last moments of a
    /// recording is still queued when it is stopped.
    fn take_audio(&mut self, audio: &Receiver<Vec<f32>>, now: Instant) {
        while let Ok(chunk) = audio.try_recv() {
            self.audio_arrived(chunk, now);
        }
    }

    fn audio_arrived(&mut self, mut chunk: Vec<f32>, now: Instant) {
        if self.state.audio_muted.load(Ordering::Relaxed) {
            chunk.fill(0.0);
        }
        let frames = chunk.len() / self.audio_format.channels.max(1) as usize;
        let Some(pts) = self.audio_clock.stamp(now.duration_since(self.start), frames) else { return };
        let Ok(packets) = self.encoders.audio(pts, &chunk) else { return };
        for mut packet in packets {
            packet.set_stream_index(1);
            if let Some(recording) = &mut self.recording
                && let Some(placed) = recording.segment.audio(&packet, self.time_bases.audio)
            {
                recording.write(&placed);
            }
            if let Some(stream) = &mut self.stream
                && let Some(placed) = stream.segment.audio(&packet, self.time_bases.audio)
            {
                stream.send(placed);
            }
            self.replay.push_audio(packet);
        }
    }

    // ---- commands

    /// Carries out a command. False if the recorder has to end.
    fn handle(&mut self, request: Request, audio: &Receiver<Vec<f32>>, now: Instant) -> bool {
        let Request { command, reply } = request;
        match command {
            Command::StartRecording => self.start_recording(reply, now),
            Command::StopRecording => answer(reply, self.stop_recording(audio, now)),
            Command::ToggleRecording if self.recording.is_some() => answer(reply, self.stop_recording(audio, now)),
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
            Command::SaveReplay => self.save_replay(reply, now),
            Command::PowerStateChanged(connected) => {
                self.power_changed(connected);
                answer(reply, Ok(()));
            }
            Command::ReloadConfig => return self.apply_config(ScytheConfig::load(), reply, audio, now),
            // The IPC server sees to these.
            Command::GetStatus
            | Command::ToggleCursor
            | Command::ToggleAudio
            | Command::CycleAudioMode
            | Command::ShowOverlay
            | Command::StopDaemon => answer(reply, Ok(())),
        }
        true
    }

    fn start_recording(&mut self, reply: Option<Sender<Reply>>, now: Instant) {
        if self.recording.is_some() {
            return answer(reply, Ok(()));
        }
        let segment = Segment::new(self.next_pts(now));
        self.recording = Some(Recording { segment, file: None, started: reply, error: None });
        self.state.recording.start();
        self.screen.fresh = true;
        self.encoders.force_keyframe();
    }

    fn stop_recording(&mut self, audio: &Receiver<Vec<f32>>, now: Instant) -> Reply {
        self.take_audio(audio, now);
        let Some(recording) = self.recording.take() else { return Ok(()) };
        self.state.recording.stop();
        let result = recording.finish();
        println!("Stopped normal recording.");
        trim_memory();
        result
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
        match self.encoders.params() {
            Ok(params) => {
                self.stream = Some(Livestream::start(url, params, self.next_pts(now), reply));
                self.state.streaming.start();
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

    fn save_replay(&mut self, reply: Option<Sender<Reply>>, now: Instant) {
        if !self.replay.is_active() {
            return answer(reply, Err("replay is turned off".to_string()));
        }
        if self.last_save.is_some_and(|last| now.duration_since(last) <= SAVE_DEBOUNCE) {
            return answer(reply, Ok(()));
        }
        self.last_save = Some(now);
        match self.encoders.params() {
            Ok(params) => self.host.save_replay(SaveJob { packets: self.replay.content(), params, config: self.config.clone(), reply }),
            Err(e) => answer(reply, Err(e)),
        }
    }

    fn replay_allowed(&self) -> bool {
        self.config.replay_enabled && (!self.config.autostart_power_only || self.host.on_ac_power())
    }

    fn set_replay(&mut self, on: bool) {
        self.replay.set_active(on);
        self.state.replay_active.store(on, Ordering::SeqCst);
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

    /// Takes over a changed config. False if that takes a new daemon.
    fn apply_config(&mut self, new: ScytheConfig, reply: Option<Sender<Reply>>, audio: &Receiver<Vec<f32>>, now: Instant) -> bool {
        if needs_restart(&self.config, &new) {
            answer(reply, Ok(()));
            return self.replace_daemon(new, audio, now);
        }
        let old = std::mem::replace(&mut self.config, new);
        if crate::hotkey::hotkeys_changed(&old, &self.config) {
            self.host.rebind_hotkeys(&old, &self.config);
        }
        self.set_replay(self.replay_allowed());
        self.replay.resize(&self.config);
        self.state.audio_muted.store(self.config.audio_mode == "muted", Ordering::SeqCst);
        println!("Daemon config reloaded! Audio mode: {} replay_effective: {}", self.config.audio_mode, self.replay.is_active());

        // Restarting audio leaves a gap in a running recording, so only for
        // a reason. Capture that failed to start gets another try.
        if audio_changed(&old, &self.config) || !self.audio_running {
            let format = self.host.restart_audio(&self.config);
            self.audio_running = format.is_some();
            if format.is_some_and(|format| format != self.audio_format) {
                // The audio encoder was opened for another sample rate.
                answer(reply, Ok(()));
                return self.replace_daemon(self.config.clone(), audio, now);
            }
            // Capture was down meanwhile, or off for as long as the mode was
            // muted.
            self.audio_clock.restart();
        }
        answer(reply, Ok(()));
        true
    }

    fn replace_daemon(&mut self, new: ScytheConfig, audio: &Receiver<Vec<f32>>, now: Instant) -> bool {
        self.stop_all(audio, now);
        self.host.restart_daemon(&self.config, &new);
        false
    }

    fn stop_all(&mut self, audio: &Receiver<Vec<f32>>, now: Instant) {
        if self.recording.is_some() {
            match self.stop_recording(audio, now) {
                Ok(()) => println!("Recording finalized."),
                Err(e) => eprintln!("Recording not finished properly: {}", e),
            }
        }
        self.stop_stream();
    }
}

#[cfg(test)]
#[path = "recorder_tests.rs"]
mod tests;
