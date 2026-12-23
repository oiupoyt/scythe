
use crate::capture::{Frame, FrameSource};
use crate::encoder::VideoEncoder;
use crate::ring::Packet;
use crate::muxer::Muxer;
use crate::ipc::{Command, DaemonStatus};
use ringbuf::HeapRb;
use ringbuf::traits::{RingBuffer, Consumer, Observer};
use crossbeam_channel::bounded;
use std::thread;
use std::env;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;

/// Returns true when the overlay process recorded in the pid file is still alive.
fn overlay_alive() -> bool {
    let pid_path = crate::ipc::get_overlay_pid_path();
    let Ok(content) = std::fs::read_to_string(&pid_path) else {
        return false;
    };
    let Ok(pid) = content.trim().parse::<i32>() else {
        return false;
    };
    if pid <= 0 {
        return false;
    }

    #[cfg(unix)]
    {
        unsafe { libc::kill(pid, 0) == 0 }
    }
    #[cfg(windows)]
    {
        use windows::Win32::Foundation::{CloseHandle, STILL_ACTIVE};
        use windows::Win32::System::Threading::{
            GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
        };
        unsafe {
            let Ok(handle) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid as u32) else {
                return false;
            };
            let mut code = 0u32;
            let alive = GetExitCodeProcess(handle, &mut code).is_ok() && code == STILL_ACTIVE.0 as u32;
            let _ = CloseHandle(handle);
            alive
        }
    }
    #[cfg(not(any(unix, windows)))]
    {
        false
    }
}

/// Opens the HUD overlay without toggling an already-visible one closed.
fn spawn_overlay_once() {
    if overlay_alive() {
        return;
    }
    let mut cmd = crate::platform::self_command();
    cmd.arg("--menu")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    let _ = cmd.spawn();
}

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
struct VideoPtsClock {
    last: i64,
}

impl VideoPtsClock {
    fn new() -> Self {
        Self { last: -1 }
    }

    /// `elapsed` is the time since the capture pipeline started.
    fn next(&mut self, elapsed: std::time::Duration, fps: u32) -> i64 {
        let raw_pts = (elapsed.as_secs_f64() * fps as f64).round() as i64;
        // Follow real time across a stall so video stays in step with audio,
        // but within a few frames prefer strictly consecutive values: frames
        // arriving early or late by jitter must not repeat or skip a pts.
        let pts = if self.last < 0 || raw_pts > self.last + 4 {
            raw_pts
        } else {
            self.last + 1
        };
        self.last = pts;
        pts
    }

    /// Lower bound for the pts of the next frame this clock will issue.
    fn next_floor(&self, elapsed: std::time::Duration, fps: u32) -> i64 {
        let raw_pts = (elapsed.as_secs_f64() * fps as f64).round() as i64;
        raw_pts.min(self.last + 1).max(0)
    }
}

/// How far audio may sit from the timeline before the clock corrects it.
const AUDIO_DRIFT_LIMIT_MS: i64 = 60;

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
struct AudioPtsClock {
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
    fn new(sample_rate: u32) -> Self {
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
    fn stamp(&mut self, elapsed: std::time::Duration, frames: usize) -> Option<i64> {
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
    fn restart(&mut self) {
        if let Some(next) = self.next.take() {
            self.floor = next;
        }
        self.shed = 0;
        self.reset_window();
    }
}

/// Throws away every audio chunk waiting in `rx` and returns how many there were.
fn discard_queued_audio(rx: &crossbeam_channel::Receiver<Vec<f32>>) -> usize {
    let mut discarded = 0;
    while rx.try_recv().is_ok() {
        discarded += 1;
    }
    discarded
}

/// Whether the recorder needs frames from the screen.
fn capture_needed(recording: bool, replay: bool, streaming: bool) -> bool {
    recording || replay || streaming
}

/// Whether a resumed recorder should fall back to the frame it held before
/// the pause: a portal sends nothing until the screen changes, so a static
/// screen can leave a resumed capture without any frame.
fn use_paused_frame(waited: std::time::Duration, have_fresh_frame: bool) -> bool {
    !have_fresh_frame && waited >= RESUME_FRAME_WAIT
}

/// How long a resumed recorder waits for a fresh frame.
const RESUME_FRAME_WAIT: std::time::Duration = std::time::Duration::from_millis(300);

/// How long one wait for a frame lasts before the capture thread checks
/// again whether it should pause.
const CAPTURE_POLL: std::time::Duration = std::time::Duration::from_millis(100);

/// How long the daemon waits for the first frame at start-up.
const FIRST_FRAME_WAIT: std::time::Duration = std::time::Duration::from_secs(3);

/// How often a paused capture thread checks whether to resume.
const CAPTURE_PAUSED_POLL: std::time::Duration = std::time::Duration::from_millis(20);

/// What the Wayland capture startup should do after a portal failure.
struct PortalRetryPlan {
    retry: bool,
}

/// Classifies a Wayland capture startup error.
///
/// Only a portal that is not on the session bus yet (the daemon raced the
/// portal at login) is transient. A request the portal rejected or the user
/// cancelled is rejected the same way on every attempt. The shared portal
/// service is never restarted: it serves every application in the session,
/// and bouncing it does not change how the backend answers a request.
fn portal_retry_plan(error: &str) -> PortalRetryPlan {
    let not_on_bus_yet = error.contains("ServiceUnknown") || error.contains("NameHasNoOwner");
    PortalRetryPlan { retry: not_on_bus_yet }
}

/// Decides which encoded packet a recording or stream segment may start on.
///
/// The encoder pipelines several frames and emits a periodic IDR, so when a
/// segment is requested a keyframe for an earlier frame may still be in
/// flight. Opening the segment on it puts a stale picture first and the
/// forced keyframe for the requested frame seconds of timeline later. Only a
/// keyframe at or after the frame current when the request arrived may open
/// the segment.
struct SegmentStartGate {
    start_pts: i64,
}

impl SegmentStartGate {
    fn new(start_pts: i64) -> Self {
        Self { start_pts }
    }

    fn accepts(&self, is_keyframe: bool, pts: i64) -> bool {
        is_keyframe && pts >= self.start_pts
    }
}

/// Decides which video packets enter the replay ring after capture resumes.
///
/// The encoder still holds the last frames from before the pause, and the
/// first one out can be a keyframe. A replay saved later opened on it: its
/// video began with the idle time between the pause and the resume, while
/// its audio began at the resume, so the sound ran seconds early. Until a
/// keyframe from after the resume arrives, video stays out of the ring.
struct RingGate {
    waiting: Option<SegmentStartGate>,
}

impl RingGate {
    fn new() -> Self {
        Self { waiting: None }
    }

    /// Capture resumed; `start_pts` is the first pts the encoder can issue now.
    fn arm(&mut self, start_pts: i64) {
        self.waiting = Some(SegmentStartGate::new(start_pts));
    }

    fn admit(&mut self, is_video: bool, is_keyframe: bool, pts: i64) -> bool {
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

/// Arguments for re-launching this daemon after a capture-settings change.
///
/// current_exe() resolves the scythe-daemon symlink to the plain `scythe`
/// binary, so the invocation name no longer selects daemon mode and the
/// `daemon` subcommand has to be passed explicitly. Mock mode is carried
/// over; nothing else from the original command line is.
fn daemon_restart_args(current: impl Iterator<Item = String>) -> Vec<String> {
    let mut out = vec!["daemon".to_string()];
    if current.into_iter().any(|a| a == "--mock") {
        out.push("--mock".to_string());
    }
    out
}

/// Waits for the recorder thread to confirm that recordings are finalized.
/// Returns false if it did not answer within `limit`.
fn wait_for_shutdown_ack(ack: &crossbeam_channel::Receiver<()>, limit: std::time::Duration) -> bool {
    ack.recv_timeout(limit).is_ok()
}

/// Upper bound on how long shutdown waits for the recorder. The faststart
/// rewrite of a multi-gigabyte recording can take tens of seconds.
const SHUTDOWN_FINALIZE_LIMIT: std::time::Duration = std::time::Duration::from_secs(60);

/// Asks the recorder to finalize everything, waits for it, then exits.
/// Used by StopDaemon, SIGINT and SIGTERM.
fn shutdown_daemon(shutdown_tx: &crossbeam_channel::Sender<crossbeam_channel::Sender<()>>, reason: &str) -> ! {
    println!("{}: finalizing recordings before exit...", reason);
    crate::hyprland_binds::unregister_hyprland_binds(&crate::config::ScytheConfig::load());
    let (ack_tx, ack_rx) = crossbeam_channel::bounded::<()>(1);
    let finalized = shutdown_tx.send(ack_tx).is_ok()
        && wait_for_shutdown_ack(&ack_rx, SHUTDOWN_FINALIZE_LIMIT);
    if !finalized {
        eprintln!("Recorder did not confirm finalize within {:?}; exiting anyway.", SHUTDOWN_FINALIZE_LIMIT);
    }
    #[cfg(unix)]
    let _ = std::fs::remove_file(crate::ipc::get_socket_path());
    #[cfg(windows)]
    let _ = std::fs::remove_file(crate::ipc::get_ipc_port_path());
    std::process::exit(0);
}

/// Audio packets per second: Opus encodes 20 ms frames. AAC frames are
/// longer (about 47 a second at 48 kHz), so this also covers AAC.
const AUDIO_PACKETS_PER_SEC: usize = 50;

/// Number of packets the replay ring needs for the configured replay: one
/// video packet per frame plus the audio packets, for the whole duration,
/// with a little slack. Startup and reload both use this, so an unchanged
/// config never resizes (and empties) the ring.
fn replay_ring_capacity(config: &crate::config::ScytheConfig) -> usize {
    if !config.replay_enabled {
        return 1;
    }
    let per_sec = config.fps as usize + AUDIO_PACKETS_PER_SEC;
    config.replay_duration_sec as usize * per_sec + 60
}

/// Whether any global hotkey differs between two configs.
fn hotkeys_changed(old: &crate::config::ScytheConfig, new: &crate::config::ScytheConfig) -> bool {
    old.save_hotkey != new.save_hotkey
        || old.menu_hotkey != new.menu_hotkey
        || old.record_hotkey != new.record_hotkey
        || old.cursor_hotkey != new.cursor_hotkey
        || old.screenshot_hotkey != new.screenshot_hotkey
        || old.pause_hotkey != new.pause_hotkey
        || old.mute_mic_hotkey != new.mute_mic_hotkey
        || old.mute_sys_hotkey != new.mute_sys_hotkey
}

fn mask_stream_url(url: &str) -> String {
    if let Some((base, key)) = url.rsplit_once('/')
        && key.len() > 4 {
        let masked = format!("{}****", &key[..2]);
        return format!("{}/{}", base, masked);
    }
    url.to_string()
}

fn spawn_stream_worker(
    rtmp_url: String,
    codec_ctx_ptr: usize,
    audio_codec_ctx_ptr: Option<usize>,
    stream_state: Arc<AtomicBool>,
    stream_start: Arc<AtomicU64>,
) -> crossbeam_channel::Sender<Packet> {
    let (tx, rx) = crossbeam_channel::bounded::<Packet>(120);
    thread::spawn(move || {
        let codec_ctx = codec_ctx_ptr as *mut ffmpeg_next::ffi::AVCodecContext;
        let audio_codec_ctx = audio_codec_ctx_ptr.map(|p| p as *mut ffmpeg_next::ffi::AVCodecContext);
        
        println!("Connecting to RTMP destination: {}...", mask_stream_url(&rtmp_url));
        let muxer_res = unsafe { Muxer::new(&rtmp_url, codec_ctx, audio_codec_ctx) };
        let mut muxer = match muxer_res {
            Ok(m) => {
                println!("Connected to RTMP stream successfully.");
                m
            }
            Err(e) => {
                eprintln!("Failed to connect to RTMP destination: {}", e);
                stream_state.store(false, Ordering::SeqCst);
                stream_start.store(0, Ordering::SeqCst);
                return;
            }
        };

        let mut write_errors = 0;
        while let Ok(pkt) = rx.recv() {
            if !stream_state.load(Ordering::Relaxed) {
                break;
            }
            if let Err(e) = muxer.write_packet(&pkt) {
                write_errors += 1;
                if write_errors % 30 == 1 {
                    eprintln!("Error writing packet to RTMP stream (errors: {}): {}", write_errors, e);
                }
                if write_errors >= 120 {
                    eprintln!("Too many consecutive write errors on RTMP stream. Aborting broadcast.");
                    break;
                }
            } else {
                write_errors = 0;
            }
        }

        let _ = muxer.finalize();
        stream_state.store(false, Ordering::SeqCst);
        stream_start.store(0, Ordering::SeqCst);
        println!("RTMP stream broadcast finalized.");
    });
    tx
}

fn ensure_wayland_env() {
    crate::platform::ensure_wayland_env();
}

pub fn run_daemon() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?
        .block_on(run_daemon_async())
}

#[allow(unused_assignments)]
async fn run_daemon_async() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    #[cfg(target_os = "windows")]
    unsafe {
        use windows::Win32::System::Console::FreeConsole;
        let _ = FreeConsole();
    }

    ensure_wayland_env();

    #[cfg(unix)]
    let _lock_file = {
        let lock_path = crate::ipc::runtime_dir().join("scythe.lock");
        match std::fs::OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .open(&lock_path)
        {
            Ok(file) => {
                use std::os::unix::io::AsRawFd;
                let mut res = -1;
                for _ in 0..15 {
                    res = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
                    if res == 0 {
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(80));
                }
                if res != 0 {
                    eprintln!("Another instance of scythe-daemon is already running. Exiting.");
                    return Ok(());
                }
                Some(file)
            }
            Err(_) => None,
        }
    };
    let mut initial_config = crate::config::ScytheConfig::load();
    if initial_config.autostart_power_only
        && !crate::config::ScytheConfig::is_ac_power_connected() {
            eprintln!("Power-only replay armed but no AC supply detected; replay buffer paused until power returns.");
            initial_config.replay_enabled = false;
    }

    // Automatically register dynamic keybindings on Hyprland if active (no config edits needed)
    crate::hyprland_binds::register_hyprland_binds(&initial_config);
    crate::hyprland_binds::spawn_hyprland_reload_watcher();

    let (frame_tx, frame_rx) = bounded::<Frame>(2);
    let (cmd_tx, cmd_rx) = bounded::<Command>(32);
    // Internal only, not part of the IPC wire protocol: carries the ack
    // sender the recorder signals once recordings are finalized.
    let (shutdown_tx, shutdown_rx) = bounded::<crossbeam_channel::Sender<()>>(1);
    let (mux_tx, mux_rx) = bounded::<Vec<Packet>>(4);
    let (audio_tx, audio_rx) = bounded::<Vec<f32>>(500);

    let is_recording_state = Arc::new(AtomicBool::new(false));
    let record_start_state = Arc::new(AtomicU64::new(0));
    let is_streaming_state = Arc::new(AtomicBool::new(false));
    let stream_start_state = Arc::new(AtomicU64::new(0));
    let replay_enabled_state = Arc::new(AtomicBool::new(initial_config.replay_enabled));
    let audio_muted_state = Arc::new(AtomicBool::new(false));
    let audio_levels = Arc::new(crate::capture::audio::AudioLevels::new());

    #[cfg(unix)]
    let listener = {
        let socket_path = crate::ipc::get_socket_path();
        let _ = std::fs::remove_file(&socket_path); 
        let l = std::os::unix::net::UnixListener::bind(&socket_path)?;
        println!("Daemon listening on IPC socket: {}", socket_path);
        l
    };

    #[cfg(windows)]
    let listener = {
        let ports = [42069, 42070, 42071, 42072];
        let mut bound = None;
        for &port in &ports {
            match std::net::TcpListener::bind(format!("127.0.0.1:{}", port)) {
                Ok(l) => {
                    bound = Some((l, port));
                    break;
                }
                Err(_) => {
                    if crate::ipc::query_status_port(port).is_ok() {
                        println!("Another instance of scythe-daemon is already running on port {}. Exiting cleanly.", port);
                        return Ok(());
                    }
                }
            }
        }
        match bound {
            Some((l, p)) => {
                println!("Daemon listening on TCP IPC: 127.0.0.1:{}", p);
                let _ = std::fs::write(crate::ipc::get_ipc_port_path(), p.to_string());
                l
            }
            None => {
                return Err("Failed to bind any TCP IPC port (all ports 42069-42072 in use)".into());
            }
        }
    };

    let cmd_tx_ipc = cmd_tx.clone();
    let shutdown_tx_ipc = shutdown_tx.clone();
    let is_recording_state_ipc = Arc::clone(&is_recording_state);
    let record_start_state_ipc = Arc::clone(&record_start_state);
    let is_streaming_state_ipc = Arc::clone(&is_streaming_state);
    let stream_start_state_ipc = Arc::clone(&stream_start_state);
    let replay_enabled_state_ipc = Arc::clone(&replay_enabled_state);
    let audio_muted_state_ipc = Arc::clone(&audio_muted_state);
    let audio_levels_ipc = Arc::clone(&audio_levels);

    std::thread::spawn(move || {
        for stream in listener.incoming() {
            match stream {
                Ok(mut stream) => {
                    let cmd_tx_ipc = cmd_tx_ipc.clone();
                    let shutdown_tx_ipc = shutdown_tx_ipc.clone();
                    let is_recording_state_ipc = Arc::clone(&is_recording_state_ipc);
                    let record_start_state_ipc = Arc::clone(&record_start_state_ipc);
                    let is_streaming_state_ipc = Arc::clone(&is_streaming_state_ipc);
                    let stream_start_state_ipc = Arc::clone(&stream_start_state_ipc);
                    let replay_enabled_state_ipc = Arc::clone(&replay_enabled_state_ipc);
                    let audio_muted_state_ipc = Arc::clone(&audio_muted_state_ipc);
                    let audio_levels_ipc = Arc::clone(&audio_levels_ipc);

                    std::thread::spawn(move || {
                        let _ = stream.set_read_timeout(Some(std::time::Duration::from_millis(1500)));
                        let _ = stream.set_write_timeout(Some(std::time::Duration::from_millis(1500)));
                        if let Ok(payload) = crate::ipc::read_frame(&mut stream)
                            && let Ok(cmd) = serde_json::from_slice::<Command>(&payload) {
                                    match cmd {
                                        Command::GetStatus => {
                                            let rec = is_recording_state_ipc.load(Ordering::SeqCst);
                                            let start_ts = record_start_state_ipc.load(Ordering::SeqCst);
                                            let is_stream = is_streaming_state_ipc.load(Ordering::SeqCst);
                                            let stream_start_ts = stream_start_state_ipc.load(Ordering::SeqCst);
                                            let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs();
                                            let duration = if rec && start_ts > 0 {
                                                now.saturating_sub(start_ts)
                                            } else {
                                                0
                                            };
                                            let stream_duration = if is_stream && stream_start_ts > 0 {
                                                now.saturating_sub(stream_start_ts)
                                            } else {
                                                0
                                            };
                                            let cfg = crate::config::ScytheConfig::load();
                                            let status = DaemonStatus {
                                                is_recording: rec,
                                                recording_duration_sec: duration,
                                                is_replay_active: replay_enabled_state_ipc.load(Ordering::SeqCst),
                                                audio_muted: audio_muted_state_ipc.load(Ordering::SeqCst),
                                                audio_mode: cfg.audio_mode,
                                                show_cursor: cfg.show_cursor,
                                                mic_volume: cfg.mic_volume,
                                                system_volume: cfg.system_volume,
                                                mic_level_peak: audio_levels_ipc.get_mic_peak(),
                                                system_level_peak: audio_levels_ipc.get_system_peak(),
                                                is_streaming: is_stream,
                                                streaming_duration_sec: stream_duration,
                                            };
                                            if let Ok(resp) = serde_json::to_vec(&status) {
                                                let _ = crate::ipc::write_frame(&mut stream, &resp);
                                            }
                                        },
                                        Command::ToggleCursor => {
                                            let mut cfg = crate::config::ScytheConfig::load();
                                            cfg.show_cursor = !cfg.show_cursor;
                                            let _ = cfg.save();
                                            println!("Cursor display toggled to: {}", cfg.show_cursor);
                                            // show_cursor is a capture setting, so the reload
                                            // restarts capture with the new value.
                                            let _ = cmd_tx_ipc.try_send(Command::ReloadConfig);
                                        },
                                        Command::CycleAudioMode => {
                                            let mut cfg = crate::config::ScytheConfig::load();
                                            cfg.audio_mode = match cfg.audio_mode.as_str() {
                                                "system" => "mic",
                                                "mic" => "both",
                                                "both" => "muted",
                                                _ => "system",
                                            }.to_string();
                                            let _ = cfg.save();
                                            println!("Audio mode cycled to: {}", cfg.audio_mode);
                                            let _ = cmd_tx_ipc.try_send(Command::ReloadConfig);
                                        },
                                        Command::ShowOverlay => {
                                            println!("ShowOverlay requested: opening HUD overlay.");
                                            std::thread::spawn(spawn_overlay_once);
                                        },
                                        Command::StopDaemon => {
                                            shutdown_daemon(&shutdown_tx_ipc, "StopDaemon requested");
                                        },
                                        other => {
                                            let _ = cmd_tx_ipc.send(other);
                                        }
                                    }
                        }
                    });
                }
                Err(err) => {
                    eprintln!("Socket error: {}", err);
                }
            }
        }
    });

    let shutdown_tx_sig = shutdown_tx.clone();
    tokio::spawn(async move {
        // SIGTERM is what `systemctl --user stop`, logout and install.sh send.
        #[cfg(unix)]
        let reason = {
            use tokio::signal::unix::{signal, SignalKind};
            match signal(SignalKind::terminate()) {
                Ok(mut term) => tokio::select! {
                    _ = tokio::signal::ctrl_c() => "Received SIGINT",
                    _ = term.recv() => "Received SIGTERM",
                },
                Err(_) => {
                    let _ = tokio::signal::ctrl_c().await;
                    "Received SIGINT"
                }
            }
        };
        #[cfg(not(unix))]
        let reason = {
            let _ = tokio::signal::ctrl_c().await;
            "Received Ctrl+C"
        };
        // The wait blocks, so it runs off the async runtime.
        let _ = tokio::task::spawn_blocking(move || shutdown_daemon(&shutdown_tx_sig, reason)).await;
    });

    let session_type = env::var("XDG_SESSION_TYPE").unwrap_or_else(|_| "x11".to_string());
    println!("Detected session type: {}", session_type);

    let audio_capture_initial = crate::capture::audio::AudioCapture::new_with_device_mode_volumes_and_levels(
        audio_tx.clone(),
        Some(&initial_config.audio_device),
        &initial_config.audio_mode,
        initial_config.mic_volume,
        initial_config.system_volume,
        Some(Arc::clone(&audio_levels)),
    ).ok();

    let mut source_opt: Option<Box<dyn FrameSource>> = None;

    if std::env::args().any(|a| a == "--mock") {
        println!("Initializing MOCK capture...");
        source_opt = Some(Box::new(crate::capture::mock::MockCapture::new()));
    } else if cfg!(target_os = "windows") {
        #[cfg(target_os = "windows")]
        {
            println!("Initializing Windows DXGI capture...");
            if let Ok(c) = crate::capture::windows::WindowsCapture::new() {
                source_opt = Some(Box::new(c));
            }
        }
    } else if session_type.to_lowercase() == "wayland" {
        #[cfg(target_os = "linux")]
        {
            for attempt in 1..=5 {
                println!("Initializing Wayland capture (cursor: {}, attempt {}/5)...", initial_config.show_cursor, attempt);
                // Ensure desktop portal is running
                let _ = std::process::Command::new("systemctl")
                    .args(["--user", "start", "xdg-desktop-portal-hyprland"])
                    .status();

                match crate::capture::wayland::WaylandCapture::new_with_cursor(initial_config.show_cursor).await {
                    Ok(cap) => {
                        source_opt = Some(Box::new(cap));
                        break;
                    }
                    Err(e) => {
                        let msg = e.to_string();
                        eprintln!("Wayland capture attempt {} failed: {}", attempt, msg);
                        if !portal_retry_plan(&msg).retry {
                            eprintln!(
                                "The ScreenCast portal rejected the request; retrying will not change that. \
                                 Check the share picker configured for xdg-desktop-portal."
                            );
                            break;
                        }
                        if attempt < 5 {
                            tokio::time::sleep(std::time::Duration::from_millis(600)).await;
                        }
                    }
                }
            }
        }
    } else {
        #[cfg(target_os = "linux")]
        {
            println!("Initializing X11 capture...");
            if let Ok(c) = crate::capture::x11::X11Capture::new() {
                source_opt = Some(Box::new(c));
            }
        }
    }

    let is_mock_cli = std::env::args().any(|a| a == "--mock");
    let mut source: Box<dyn FrameSource> = match source_opt {
        Some(s) => s,
        None => {
            if is_mock_cli {
                eprintln!("Warning: Mock capture mode active via --mock flag.");
                Box::new(crate::capture::mock::MockCapture::new())
            } else {
                eprintln!("Error: Hardware capture failed to initialize on {} session. Exiting for restart.", session_type);
                std::process::exit(1);
            }
        }
    };

    let first_frame = match source.next_frame_timeout(FIRST_FRAME_WAIT) {
        Ok(f) => f,
        Err(_) => {
            let mut black_buf = vec![0u8; 1920 * 1080 * 4];
            for chunk in black_buf.chunks_exact_mut(4) {
                chunk[0] = 0;
                chunk[1] = 0;
                chunk[2] = 0;
                chunk[3] = 255;
            }
            Frame::Raw {
                data: std::sync::Arc::new(black_buf),
                width: 1920,
                height: 1080,
                stride: 1920 * 4,
            }
        }
    };
    let (width, height) = match &first_frame {
        Frame::Raw { width, height, .. } => (*width, *height),
        Frame::DmaBuf { width, height, .. } => (*width, *height),
        #[cfg(target_os = "windows")]
        Frame::D3D11Texture { width, height, .. } => (*width, *height),
    };
    println!("Capture stream active: resolution {}x{}", width, height);

    let _ = frame_tx.send(first_frame);

    // Set by the recorder: false while nothing records, replays or streams.
    let capture_wanted = Arc::new(AtomicBool::new(true));
    let capture_wanted_thread = Arc::clone(&capture_wanted);
    let capture_tx = frame_tx.clone();
    thread::spawn(move || {
        let mut err_count = 0;
        let mut active = true;
        loop {
            let wanted = capture_wanted_thread.load(Ordering::Relaxed);
            if wanted != active {
                source.set_active(wanted);
                active = wanted;
            }
            if !active {
                std::thread::sleep(CAPTURE_PAUSED_POLL);
                continue;
            }
            match source.next_frame_timeout(CAPTURE_POLL) {
                Ok(frame) => {
                    err_count = 0;
                    let _ = capture_tx.try_send(frame);
                }
                // A quiet screen: go round and check whether to pause.
                Err(e) if crate::capture::is_no_frame_yet(e.as_ref()) => {}
                Err(e) => {
                    err_count += 1;
                    if err_count % 60 == 1 {
                        eprintln!("Capture transient error: {}", e);
                    }
                    std::thread::sleep(std::time::Duration::from_millis(16));
                }
            }
        }
    });

    let rec_state_clone = Arc::clone(&is_recording_state);
    let rec_start_clone = Arc::clone(&record_start_state);
    let stream_state_clone = Arc::clone(&is_streaming_state);
    let stream_start_clone = Arc::clone(&stream_start_state);
    let replay_state_clone = Arc::clone(&replay_enabled_state);
    let audio_muted_clone = Arc::clone(&audio_muted_state);
    let audio_tx_clone = audio_tx.clone();
    let audio_info = audio_capture_initial.as_ref().map(|(_, sr, ch)| (*sr, *ch));
    #[allow(unused_variables, unused_assignments)]
    let mut audio_capture = audio_capture_initial.map(|(c, _, _)| c);

    fn effective_replay_active(cfg: &crate::config::ScytheConfig) -> bool {
        if !cfg.replay_enabled {
            return false;
        }
        if cfg.autostart_power_only && !crate::config::ScytheConfig::is_ac_power_connected() {
            return false;
        }
        true
    }

    let cmd_tx_power = cmd_tx.clone();
    std::thread::spawn(move || {
        let mut last_ac = crate::config::ScytheConfig::is_ac_power_connected();
        loop {
            std::thread::sleep(std::time::Duration::from_secs(1));
            let now_ac = crate::config::ScytheConfig::is_ac_power_connected();
            if now_ac != last_ac {
                last_ac = now_ac;
                let _ = cmd_tx_power.send(Command::PowerStateChanged(now_ac));
            }
        }
    });

    fn spawn_power_toast(title: &str, subtitle: &str, icon: &str) {
        let toast_icon = match icon {
            "error" => crate::ipc::ToastIcon::Error,
            "replay" => crate::ipc::ToastIcon::Replay,
            "record" => crate::ipc::ToastIcon::Record,
            _ => crate::ipc::ToastIcon::Info,
        };
        crate::overlay::show_shadowplay_toast(title, subtitle, toast_icon);
    }

    let recorder_handle = thread::spawn(move || {
        let mut config = crate::config::ScytheConfig::load();
        let mut replay_effective = effective_replay_active(&config);
        replay_state_clone.store(replay_effective, Ordering::SeqCst);

        let active_bitrate = if config.replay_enabled {
            config.replay_bitrate_kbps
        } else {
            config.record_bitrate_kbps
        };
        let mut encoder = VideoEncoder::new_with_options(
            width,
            height,
            active_bitrate,
            config.fps,
            &config.video_codec,
            &config.video_quality_mode,
            &config.color_range,
            config.record_low_power,
        ).expect("Failed to init encoder");
        let codec_ctx_ptr = encoder.codec_ctx() as usize;
        println!("Background recorder engine active and ready ({} fps, replay: {}).", config.fps, config.replay_enabled);
        
        let mut audio_encoder = if let Some((sr, ch)) = audio_info {
            crate::encoder::AudioEncoder::new_with_codec(sr as i32, ch as i32, &config.audio_codec).ok()
        } else {
            crate::encoder::AudioEncoder::new_with_codec(48000, 2, &config.audio_codec).ok()
        };
        let audio_codec_ctx_ptr = audio_encoder.as_ref().map(|e| e.codec_ctx() as usize); 
        
        let video_time_base = unsafe { (*(codec_ctx_ptr as *mut ffmpeg_next::ffi::AVCodecContext)).time_base };
        let audio_time_base = audio_codec_ctx_ptr.map(|p| unsafe { (*(p as *mut ffmpeg_next::ffi::AVCodecContext)).time_base });

        let mut ring = HeapRb::<Packet>::new(replay_ring_capacity(&config));
        let mut normal_muxer: Option<Muxer> = None;
        let mut normal_recording = false;
        let mut normal_waiting_keyframe = false;
        let mut last_replay_save = std::time::Instant::now() - std::time::Duration::from_secs(10);
        let mut rec_base_video_pts: i64 = 0;
        let mut rec_base_audio_pts: i64 = -1;

        let mut stream_sender: Option<crossbeam_channel::Sender<Packet>> = None;
        let mut stream_waiting_keyframe = false;
        let mut stream_base_video_pts: i64 = 0;
        let mut stream_base_audio_pts: i64 = -1;

        thread::spawn(move || {
            while let Ok(drain) = mux_rx.recv() {
                let filename = crate::config::ScytheConfig::format_video_filename("Replay", "mp4");
                let full_path = crate::config::ScytheConfig::load().resolve_save_path(&filename);
                println!("Saving replay to {}...", full_path);

                // Find the first video IDR keyframe (ignore audio packets which always have keyframe flag set)
                let start_video_idx = drain.iter().position(|p| p.stream_index() == 0 && p.is_keyframe());
                let first_v_idx = match start_video_idx {
                    Some(idx) => idx,
                    None => {
                        println!("No video keyframe found in buffer, skipping save.");
                        continue;
                    }
                };

                let first_video_pts = drain[first_v_idx].pts();
                let first_video_time_us = unsafe {
                    ffmpeg_next::ffi::av_rescale_q(
                        first_video_pts,
                        video_time_base,
                        ffmpeg_next::ffi::AVRational { num: 1, den: 1_000_000 },
                    )
                };

                // Find the audio packet in the ring buffer closest in real time to the first video keyframe
                let first_audio_pts = drain
                    .iter()
                    .filter(|p| p.stream_index() == 1)
                    .min_by_key(|p| {
                        let a_time_us = if let Some(a_tb) = audio_time_base {
                            unsafe {
                                ffmpeg_next::ffi::av_rescale_q(
                                    p.pts(),
                                    a_tb,
                                    ffmpeg_next::ffi::AVRational { num: 1, den: 1_000_000 },
                                )
                            }
                        } else {
                            0
                        };
                        (a_time_us - first_video_time_us).abs()
                    })
                    .map(|p| p.pts())
                    .unwrap_or(0);

                let mut prepared: Vec<(i64, Packet)> = Vec::with_capacity(drain.len());
                for (i, p) in drain.iter().enumerate() {
                    if p.stream_index() == 0 {
                        if i >= first_v_idx {
                            let rebased = p.rebased(first_video_pts);
                            let time_us = unsafe {
                                ffmpeg_next::ffi::av_rescale_q(
                                    rebased.pts(),
                                    video_time_base,
                                    ffmpeg_next::ffi::AVRational { num: 1, den: 1_000_000 },
                                )
                            };
                            prepared.push((time_us, rebased));
                        }
                    } else if p.stream_index() == 1
                        && p.pts() >= first_audio_pts {
                            let rebased = p.rebased(first_audio_pts);
                            let time_us = if let Some(a_tb) = audio_time_base {
                                unsafe {
                                    ffmpeg_next::ffi::av_rescale_q(
                                        rebased.pts(),
                                        a_tb,
                                        ffmpeg_next::ffi::AVRational { num: 1, den: 1_000_000 },
                                    )
                                }
                            } else {
                                0
                            };
                            prepared.push((time_us, rebased));
                    }
                }

                // Sort packets by presentation timestamp so muxer receives strictly chronological stream
                prepared.sort_by_key(|(t, _)| *t);

                let codec_ctx = codec_ctx_ptr as *mut ffmpeg_next::ffi::AVCodecContext;
                let audio_codec_ctx = audio_codec_ctx_ptr.map(|p| p as *mut ffmpeg_next::ffi::AVCodecContext);
                match unsafe { Muxer::new(&full_path, codec_ctx, audio_codec_ctx) } {
                    Ok(mut muxer) => {
                        for (_, p) in prepared {
                            if let Err(e) = muxer.write_packet(&p) {
                                eprintln!("Error writing packet to replay muxer: {}", e);
                                break;
                            }
                        }
                        if let Err(e) = muxer.finalize() {
                            eprintln!("Error finalizing replay muxer: {}", e);
                        } else {
                            println!("Replay saved to {}!", full_path);
                            #[cfg(target_os = "linux")]
                            unsafe { libc::malloc_trim(0); }
                        }
                    }
                    Err(e) => {
                        eprintln!("Failed to create muxer for {}: {}", full_path, e);
                    }
                }
            }
        });

        let stream_start = std::time::Instant::now();
        // Audio capture starts before the capture source and the encoder are
        // set up, so chunks are already queued. They were captured before
        // this clock started and have no position on the timeline.
        discard_queued_audio(&audio_rx);
        let (audio_rate, audio_channels) = audio_info.map(|(sr, ch)| (sr, ch as usize)).unwrap_or((48000, 2));
        let mut audio_pts_clock = AudioPtsClock::new(audio_rate);
        let mut video_pts_clock = VideoPtsClock::new();
        let mut normal_start_gate = SegmentStartGate::new(0);
        let mut ring_gate = RingGate::new();
        let mut stream_start_gate = SegmentStartGate::new(0);
        let target_frame_duration = std::time::Duration::from_nanos(1_000_000_000 / config.fps.max(1) as u64);
        let mut ticker = crossbeam_channel::tick(target_frame_duration);
        let mut latest_frame: Option<Frame> = None;
        let mut capture_was_wanted = true;
        // The last frame before a pause, and when capture resumed.
        let mut paused_frame: Option<Frame> = None;
        let mut resumed_at = std::time::Instant::now();
        let mut has_new_frame = false;
        let mut last_encoded_raw_ptr: usize = 0;
        let mut last_malloc_trim = std::time::Instant::now();
        let mut next_frame_time = stream_start;
        let mut last_frame_encoded_time = stream_start.checked_sub(target_frame_duration).unwrap_or(stream_start);

        // Encodes one captured audio chunk and routes its packets to the
        // recording, the livestream and the replay ring.
        macro_rules! process_audio_chunk {
            ($chunk:expr) => {{
                let mut audio_chunk: Vec<f32> = $chunk;
                if audio_muted_clone.load(Ordering::Relaxed) {
                    for sample in audio_chunk.iter_mut() {
                        *sample = 0.0;
                    }
                }
                let audio_frames = audio_chunk.len() / audio_channels.max(1);
                if let Some(enc) = audio_encoder.as_mut()
                    && let Some(audio_pts) = audio_pts_clock.stamp(stream_start.elapsed(), audio_frames)
                    && let Ok(audio_packets) = enc.encode_pcm_at(audio_pts, &audio_chunk) {
                        for mut pkt in audio_packets {
                            pkt.set_stream_index(1);
                            if normal_recording && !normal_waiting_keyframe
                                && let Some(muxer) = normal_muxer.as_mut() {
                                    let rec_base_video_time_us = unsafe {
                                        ffmpeg_next::ffi::av_rescale_q(
                                            rec_base_video_pts,
                                            video_time_base,
                                            ffmpeg_next::ffi::AVRational { num: 1, den: 1_000_000 },
                                        )
                                    };
                                    let a_time_us = if let Some(a_tb) = audio_time_base {
                                        unsafe {
                                            ffmpeg_next::ffi::av_rescale_q(
                                                pkt.pts(),
                                                a_tb,
                                                ffmpeg_next::ffi::AVRational { num: 1, den: 1_000_000 },
                                            )
                                        }
                                    } else {
                                        0
                                    };
                                    if a_time_us >= rec_base_video_time_us {
                                        if rec_base_audio_pts < 0 {
                                            rec_base_audio_pts = pkt.pts();
                                        }
                                        let rebased = pkt.rebased(rec_base_audio_pts);
                                        let _ = muxer.write_packet(&rebased);
                                    }
                                }
                            if let Some(ref tx) = stream_sender
                                && !stream_waiting_keyframe {
                                    let stream_base_video_time_us = unsafe {
                                        ffmpeg_next::ffi::av_rescale_q(
                                            stream_base_video_pts,
                                            video_time_base,
                                            ffmpeg_next::ffi::AVRational { num: 1, den: 1_000_000 },
                                        )
                                    };
                                    let a_time_us = if let Some(a_tb) = audio_time_base {
                                        unsafe {
                                            ffmpeg_next::ffi::av_rescale_q(
                                                pkt.pts(),
                                                a_tb,
                                                ffmpeg_next::ffi::AVRational { num: 1, den: 1_000_000 },
                                            )
                                        }
                                    } else {
                                        0
                                    };
                                    if a_time_us >= stream_base_video_time_us {
                                        if stream_base_audio_pts < 0 {
                                            stream_base_audio_pts = pkt.pts();
                                        }
                                        let rebased = pkt.rebased(stream_base_audio_pts);
                                        let _ = tx.try_send(rebased);
                                    }
                                }
                            if replay_effective {
                                ring.push_overwrite(pkt);
                            }
                        }
                    }
            }};
        }

        // Writes every chunk already waiting in audio_rx. The recorder can
        // be blocked in a GPU sync for 100+ ms, so audio for the last
        // moments of a recording is still queued when Stop arrives.
        macro_rules! drain_audio {
            () => {{
                while let Ok(chunk) = audio_rx.try_recv() {
                    process_audio_chunk!(chunk);
                }
            }};
        }

        let mut last_encode_error: Option<String> = None;
        macro_rules! handle_packets {
            ($packets_res:expr) => {
                match $packets_res {
                    Ok(packets) => {
                        last_encode_error = None;
                        for mut pkt in packets {
                            pkt.set_stream_index(0);
                            if normal_recording {
                                if normal_waiting_keyframe && normal_start_gate.accepts(pkt.is_keyframe(), pkt.pts()) {
                                    normal_waiting_keyframe = false;
                                    rec_base_video_pts = pkt.pts();
                                    rec_base_audio_pts = -1;
                                    let codec_ctx = codec_ctx_ptr as *mut ffmpeg_next::ffi::AVCodecContext;
                                    let filename = crate::config::ScytheConfig::format_video_filename("Recording", "mp4");
                                    let full_path = config.resolve_save_path(&filename);
                                    let audio_codec_ctx = audio_codec_ctx_ptr.map(|p| p as *mut ffmpeg_next::ffi::AVCodecContext);
                                    match unsafe { Muxer::new(&full_path, codec_ctx, audio_codec_ctx) } {
                                        Ok(m) => {
                                            normal_muxer = Some(m);
                                            println!("Started normal recording to {}", full_path);
                                        }
                                        Err(e) => {
                                            eprintln!("Failed to start normal recording to {}: {}", full_path, e);
                                            normal_recording = false;
                                            rec_state_clone.store(false, Ordering::SeqCst);
                                            rec_start_clone.store(0, Ordering::SeqCst);
                                        }
                                    }
                                }

                                if !normal_waiting_keyframe
                                    && let Some(muxer) = normal_muxer.as_mut() {
                                        let rebased = pkt.rebased(rec_base_video_pts);
                                        let _ = muxer.write_packet(&rebased);
                                }
                            }

                            if let Some(ref tx) = stream_sender {
                                if stream_waiting_keyframe && stream_start_gate.accepts(pkt.is_keyframe(), pkt.pts()) {
                                    stream_waiting_keyframe = false;
                                    stream_base_video_pts = pkt.pts();
                                    stream_base_audio_pts = -1;
                                    println!("Livestream keyframe received, broadcasting video...");
                                }
                                if !stream_waiting_keyframe {
                                    let rebased = pkt.rebased(stream_base_video_pts);
                                    let _ = tx.try_send(rebased);
                                }
                            }

                            if replay_effective && ring_gate.admit(true, pkt.is_keyframe(), pkt.pts()) {
                                ring.push_overwrite(pkt);
                            }
                        }
                    }
                    Err(e) => {
                        // A persistent error (a frame that no longer fits the
                        // encoder after an output change) repeats every tick;
                        // report each distinct error once.
                        if last_encode_error.as_deref() != Some(e.as_str()) {
                            eprintln!("Video encoding error: {}", e);
                            last_encode_error = Some(e);
                        }
                    }
                }
            };
        }

        loop {
            // Encoding a frame can block in a GPU sync for most of a frame
            // interval, and select! below takes one ready channel at random.
            // Draining audio first on every pass keeps audio_rx from filling
            // up and the sound server from dropping samples.
            drain_audio!();

            // Keep the screencast running only while something uses frames.
            let wanted = capture_needed(normal_recording, replay_effective, stream_sender.is_some());
            if wanted != capture_was_wanted {
                capture_wanted.store(wanted, Ordering::Relaxed);
                capture_was_wanted = wanted;
                if wanted {
                    resumed_at = std::time::Instant::now();
                    // The encoder still holds frames from before the pause;
                    // the replay starts on a keyframe from after it.
                    ring_gate.arm(video_pts_clock.next_floor(resumed_at.duration_since(stream_start), config.fps));
                    encoder.force_keyframe();
                } else {
                    // What is queued now is stale by the time capture resumes,
                    // except as the picture of a static screen: the newest
                    // frame is kept for that. A DMA-BUF frame only borrows a
                    // buffer PipeWire reuses, so only a raw one is kept.
                    let mut newest = latest_frame.take();
                    while let Ok(f) = frame_rx.try_recv() {
                        newest = Some(f);
                    }
                    paused_frame = newest.filter(|f| matches!(f, Frame::Raw { .. }));
                    has_new_frame = false;
                    last_encoded_raw_ptr = 0;
                }
            }
            crossbeam_channel::select! {
                recv(shutdown_rx) -> ack_res => {
                    if let Ok(ack) = ack_res {
                        drain_audio!();
                        if let Some(mut m) = normal_muxer.take() {
                            match m.finalize() {
                                Ok(()) => println!("Recording finalized for shutdown."),
                                Err(e) => eprintln!("Failed to finalize recording on shutdown: {}", e),
                            }
                        }
                        normal_recording = false;
                        rec_state_clone.store(false, Ordering::SeqCst);
                        rec_start_clone.store(0, Ordering::SeqCst);
                        // Dropping the sender lets the stream worker drain and
                        // write its trailer.
                        let _ = stream_sender.take();
                        let _ = ack.send(());
                    }
                },
                recv(cmd_rx) -> cmd_res => {
                    if let Ok(cmd) = cmd_res {
                        match cmd {
                            Command::ReloadConfig => {
                                let new_config = crate::config::ScytheConfig::load();
                                let video_changed = new_config.show_cursor != config.show_cursor
                                    || new_config.fps != config.fps
                                    || new_config.video_codec != config.video_codec
                                    || new_config.color_range != config.color_range
                                    || new_config.video_quality_mode != config.video_quality_mode
                                    || new_config.audio_codec != config.audio_codec
                                    || new_config.record_low_power != config.record_low_power;

                                if video_changed {
                                    println!("Core video settings changed (fps/codec/cursor). Restarting daemon for new capture session...");
                                    if let Some(mut m) = normal_muxer.take() {
                                        let _ = m.finalize();
                                    }
                                    let _ = stream_sender.take();
                                    // The restarted daemon does not know which keys
                                    // this one had bound.
                                    if hotkeys_changed(&config, &new_config) {
                                        crate::hyprland_binds::unregister_hyprland_binds(&config);
                                    }
                                    #[cfg(unix)]
                                    {
                                        if let Ok(status) = std::process::Command::new("systemctl")
                                            .args(["--user", "is-active", "--quiet", "scythe-daemon.service"])
                                            .status()
                                            && status.success() {
                                                let _ = std::process::Command::new("systemctl")
                                                    .args(["--user", "restart", "scythe-daemon.service"])
                                                    .spawn();
                                                std::thread::sleep(std::time::Duration::from_millis(100));
                                                std::process::exit(0);
                                        }
                                    }
                                    let mut cmd = crate::platform::self_command();
                                    cmd.args(daemon_restart_args(std::env::args().skip(1)))
                                        .stdin(std::process::Stdio::null())
                                        .stdout(std::process::Stdio::null())
                                        .stderr(std::process::Stdio::null());
                                    let _ = cmd.spawn();
                                    std::thread::sleep(std::time::Duration::from_millis(150));
                                    std::process::exit(0);
                                }
                                if hotkeys_changed(&config, &new_config) {
                                    // Dozens of hyprctl calls; off the recorder thread so
                                    // encoding does not stall while they run.
                                    let (old, new) = (config.clone(), new_config.clone());
                                    std::thread::spawn(move || crate::hyprland_binds::rebind_hyprland(&old, &new));
                                }
                                config = new_config;
                                replay_effective = effective_replay_active(&config);
                                replay_state_clone.store(replay_effective, Ordering::SeqCst);
                                if !replay_effective && config.replay_enabled {
                                    while ring.try_pop().is_some() {}
                                    eprintln!("Replay paused: power-only armed and running on battery.");
                                }
                                audio_muted_clone.store(config.audio_mode == "muted", Ordering::SeqCst);
                                println!("Daemon config reloaded! Audio mode: {} replay_effective: {}", config.audio_mode, replay_effective);
                                let new_capacity = replay_ring_capacity(&config);
                                if ring.capacity().get() != new_capacity {
                                    ring = HeapRb::<Packet>::new(new_capacity);
                                    println!("Replay buffer resized to {} packets.", new_capacity);
                                    #[cfg(target_os = "linux")]
                                    unsafe { libc::malloc_trim(0); }
                                }
                                audio_capture = match crate::capture::audio::AudioCapture::new_with_device_mode_volumes_and_levels(
                                    audio_tx_clone.clone(),
                                    Some(&config.audio_device),
                                    &config.audio_mode,
                                    config.mic_volume,
                                    config.system_volume,
                                    Some(Arc::clone(&audio_levels)),
                                ) {
                                    Ok((c, _, _)) => {
                                        println!("Audio capture reloaded for mode: {} (mic: {:.0}%, sys: {:.0}%)", config.audio_mode, config.mic_volume * 100.0, config.system_volume * 100.0);
                                        Some(c)
                                    }
                                    Err(e) => {
                                        eprintln!("Failed to reload audio capture: {}", e);
                                        None
                                    }
                                };
                                // Capture was down while it restarted, or off for
                                // as long as the mode was muted.
                                audio_pts_clock.restart();
                                ticker = crossbeam_channel::tick(std::time::Duration::from_nanos(1_000_000_000 / config.fps.max(1) as u64));
                            },
                            Command::PowerStateChanged(on_ac) => {
                                let was_effective = replay_effective;
                                replay_effective = effective_replay_active(&config);
                                replay_state_clone.store(replay_effective, Ordering::SeqCst);
                                if !replay_effective && (was_effective || !on_ac) {
                                    while ring.try_pop().is_some() {}
                                    eprintln!("Power lost: replay buffer paused and drained.");
                                    if config.autostart_power_only && config.show_replay_notifications {
                                        spawn_power_toast("POWER", "Power lost, turning off replay", "error");
                                    }
                                } else if replay_effective && !was_effective {
                                    encoder.force_keyframe();
                                    has_new_frame = true;
                                    println!("Power restored: replay buffer resumed.");
                                    if config.show_replay_notifications {
                                        spawn_power_toast("POWER", "Power connected, turning on replay", "replay");
                                    }
                                }
                            },
                            Command::SaveReplay => {
                                if replay_effective {
                                    let now = std::time::Instant::now();
                                    if now.duration_since(last_replay_save) > std::time::Duration::from_millis(800) {
                                        last_replay_save = now;
                                        let drain = ring.iter().cloned().collect::<Vec<_>>();
                                        println!("SaveReplay triggered: {} packets in ring buffer", drain.len());
                                        if drain.is_empty() {
                                            eprintln!("Warning: Replay buffer is empty (no frames encoded yet).");
                                        } else {
                                            let _ = mux_tx.send(drain);
                                        }
                                    } else {
                                        println!("Ignoring duplicate SaveReplay command (debounced)");
                                    }
                                } else {
                                    println!("SaveReplay requested but replay is disabled in daemon config.");
                                }
                            },
                            Command::StartRecording => {
                                if !normal_recording {
                                    normal_recording = true;
                                    normal_waiting_keyframe = true;
                                    normal_start_gate = SegmentStartGate::new(
                                        video_pts_clock.next_floor(stream_start.elapsed(), config.fps),
                                    );
                                    has_new_frame = true;
                                    encoder.force_keyframe();
                                    rec_state_clone.store(true, Ordering::SeqCst);
                                    rec_base_audio_pts = -1;
                                    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs();
                                    rec_start_clone.store(now, Ordering::SeqCst);
                                    println!("StartRecording requested, forcing keyframe...");
                                }
                            },
                            Command::StopRecording => {
                                drain_audio!();
                                if let Some(mut m) = normal_muxer.take() {
                                    let _ = m.finalize();
                                    println!("Stopped normal recording.");
                                }
                                normal_recording = false;
                                normal_waiting_keyframe = false;
                                rec_base_video_pts = 0;
                                rec_base_audio_pts = -1;
                                rec_state_clone.store(false, Ordering::SeqCst);
                                rec_start_clone.store(0, Ordering::SeqCst);
                                #[cfg(target_os = "linux")]
                                unsafe { libc::malloc_trim(0); }
                            },
                            Command::ToggleRecording => {
                                if normal_recording {
                                    drain_audio!();
                                    if let Some(mut m) = normal_muxer.take() {
                                        let _ = m.finalize();
                                        println!("Stopped normal recording.");
                                    }
                                    normal_recording = false;
                                    normal_waiting_keyframe = false;
                                    rec_base_video_pts = 0;
                                    rec_base_audio_pts = -1;
                                    rec_state_clone.store(false, Ordering::SeqCst);
                                    rec_start_clone.store(0, Ordering::SeqCst);
                                    #[cfg(target_os = "linux")]
                                    unsafe { libc::malloc_trim(0); }
                                } else {
                                    normal_recording = true;
                                    normal_waiting_keyframe = true;
                                    normal_start_gate = SegmentStartGate::new(
                                        video_pts_clock.next_floor(stream_start.elapsed(), config.fps),
                                    );
                                    has_new_frame = true;
                                    encoder.force_keyframe();
                                    rec_state_clone.store(true, Ordering::SeqCst);
                                    rec_base_audio_pts = -1;
                                    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs();
                                    rec_start_clone.store(now, Ordering::SeqCst);
                                    println!("ToggleRecording: StartRecording requested, forcing keyframe...");
                                }
                            },
                            Command::ToggleAudio => {
                                let cur = audio_muted_clone.load(Ordering::SeqCst);
                                audio_muted_clone.store(!cur, Ordering::SeqCst);
                                println!("Audio mute toggled: {}", !cur);
                            },
                            Command::StartStreaming => {
                                let cfg = crate::config::ScytheConfig::load();
                                let key = cfg.stream_key.trim();
                                if key.is_empty() {
                                    eprintln!("Cannot start livestream: stream key is empty in config.");
                                    stream_state_clone.store(false, Ordering::SeqCst);
                                    stream_start_clone.store(0, Ordering::SeqCst);
                                } else if stream_sender.is_some() {
                                    println!("Livestream is already active.");
                                } else {
                                    let rtmp_url = format!("{}/{}", cfg.stream_url.trim_end_matches('/'), key);
                                    let tx = spawn_stream_worker(
                                        rtmp_url,
                                        codec_ctx_ptr,
                                        audio_codec_ctx_ptr,
                                        Arc::clone(&stream_state_clone),
                                        Arc::clone(&stream_start_clone),
                                    );
                                    stream_sender = Some(tx);
                                    stream_waiting_keyframe = true;
                                    stream_start_gate = SegmentStartGate::new(
                                        video_pts_clock.next_floor(stream_start.elapsed(), config.fps),
                                    );
                                    has_new_frame = true;
                                    encoder.force_keyframe();
                                    stream_base_video_pts = 0;
                                    stream_base_audio_pts = -1;
                                    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs();
                                    stream_state_clone.store(true, Ordering::SeqCst);
                                    stream_start_clone.store(now, Ordering::SeqCst);
                                    println!("Livestream started at timestamp {}, waiting for video keyframe...", now);
                                }
                            },
                            Command::StopStreaming => {
                                if stream_sender.take().is_some() {
                                    println!("Livestream stopped.");
                                }
                                stream_waiting_keyframe = false;
                                stream_base_video_pts = 0;
                                stream_base_audio_pts = -1;
                                stream_state_clone.store(false, Ordering::SeqCst);
                                stream_start_clone.store(0, Ordering::SeqCst);
                            },
                            Command::ToggleStreaming => {
                                if stream_sender.is_some() {
                                    stream_sender = None;
                                    stream_waiting_keyframe = false;
                                    stream_base_video_pts = 0;
                                    stream_base_audio_pts = -1;
                                    stream_state_clone.store(false, Ordering::SeqCst);
                                    stream_start_clone.store(0, Ordering::SeqCst);
                                    println!("ToggleStreaming: Livestream stopped.");
                                } else {
                                    let cfg = crate::config::ScytheConfig::load();
                                    let key = cfg.stream_key.trim();
                                    if key.is_empty() {
                                        eprintln!("Cannot start livestream: stream key is empty in config.");
                                        stream_state_clone.store(false, Ordering::SeqCst);
                                        stream_start_clone.store(0, Ordering::SeqCst);
                                    } else {
                                        let rtmp_url = format!("{}/{}", cfg.stream_url.trim_end_matches('/'), key);
                                        let tx = spawn_stream_worker(
                                            rtmp_url,
                                            codec_ctx_ptr,
                                            audio_codec_ctx_ptr,
                                            Arc::clone(&stream_state_clone),
                                            Arc::clone(&stream_start_clone),
                                        );
                                        stream_sender = Some(tx);
                                        stream_waiting_keyframe = true;
                                        stream_start_gate = SegmentStartGate::new(
                                            video_pts_clock.next_floor(stream_start.elapsed(), config.fps),
                                        );
                                        has_new_frame = true;
                                        encoder.force_keyframe();
                                        stream_base_video_pts = 0;
                                        stream_base_audio_pts = -1;
                                        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs();
                                        stream_state_clone.store(true, Ordering::SeqCst);
                                        stream_start_clone.store(now, Ordering::SeqCst);
                                        println!("ToggleStreaming: Livestream started at timestamp {}, waiting for video keyframe...", now);
                                    }
                                }
                            },
                            _ => {}
                        }
                    }
                },
                recv(audio_rx) -> audio_res => {
                    if let Ok(chunk) = audio_res {
                        process_audio_chunk!(chunk);
                    }
                },
                recv(frame_rx) -> frame_res => {
                    if let Ok(f) = frame_res {
                        let mut current = f;
                        while let Ok(newer) = frame_rx.try_recv() {
                            current = newer;
                        }
                        latest_frame = Some(current);
                        has_new_frame = true;
                        paused_frame = None;
                    }

                    let is_streaming = stream_sender.is_some();
                    if !normal_recording && !replay_effective && !is_streaming {
                        has_new_frame = false;
                        continue;
                    }

                    let now = std::time::Instant::now();
                    let jitter_margin = target_frame_duration / 8;
                    if now + jitter_margin >= next_frame_time {
                        let pts = video_pts_clock.next(now.duration_since(stream_start), config.fps);
                        last_frame_encoded_time = now;
                        if next_frame_time + target_frame_duration <= now {
                            next_frame_time = now + target_frame_duration;
                        } else {
                            next_frame_time += target_frame_duration;
                        }

                        let is_same_raw_frame = match &latest_frame {
                            Some(Frame::Raw { data, .. }) => {
                                let ptr = Arc::as_ptr(data) as usize;
                                ptr != 0 && ptr == last_encoded_raw_ptr
                            }
                            _ => false,
                        };

                        has_new_frame = false;
                        let packets_res = if !is_same_raw_frame {
                            if let Some(ref f) = latest_frame {
                                if let Frame::Raw { data, .. } = f {
                                    last_encoded_raw_ptr = Arc::as_ptr(data) as usize;
                                }
                                encoder.encode_frame(f, pts)
                            } else {
                                Ok(Vec::new())
                            }
                        } else {
                            match encoder.encode_cached_frame(pts) {
                                Ok(pkts) => Ok(pkts),
                                Err(_) => {
                                    if let Some(ref f) = latest_frame {
                                        encoder.encode_frame(f, pts)
                                    } else {
                                        Ok(Vec::new())
                                    }
                                }
                            }
                        };

                        handle_packets!(packets_res);
                    }
                },
                recv(ticker) -> _ => {
                    while ticker.try_recv().is_ok() {}

                    if stream_sender.is_some() && !stream_state_clone.load(Ordering::Relaxed) {
                        stream_sender = None;
                        stream_waiting_keyframe = false;
                        stream_base_video_pts = 0;
                        stream_base_audio_pts = -1;
                    }

                    let is_streaming = stream_sender.is_some();
                    if !normal_recording && !replay_effective && !is_streaming {
                        if last_malloc_trim.elapsed().as_secs() >= 5 {
                            last_malloc_trim = std::time::Instant::now();
                            #[cfg(target_os = "linux")]
                            unsafe { libc::malloc_trim(0); }
                        }
                        has_new_frame = false;
                        continue;
                    }

                    // Just resumed: wait for a fresh frame rather than repeat
                    // the one from before the pause, unless none comes.
                    if latest_frame.is_none() {
                        if use_paused_frame(resumed_at.elapsed(), false) && paused_frame.is_some() {
                            latest_frame = paused_frame.take();
                            has_new_frame = true;
                        } else {
                            continue;
                        }
                    }

                    let now = std::time::Instant::now();
                    let jitter_margin = target_frame_duration / 8;
                    if now.duration_since(last_frame_encoded_time) >= target_frame_duration.saturating_sub(jitter_margin) {
                        let pts = video_pts_clock.next(now.duration_since(stream_start), config.fps);
                        last_frame_encoded_time = now;
                        if next_frame_time + target_frame_duration <= now {
                            next_frame_time = now + target_frame_duration;
                        } else {
                            next_frame_time += target_frame_duration;
                        }

                        let is_same_raw_frame = match &latest_frame {
                            Some(Frame::Raw { data, .. }) => {
                                let ptr = Arc::as_ptr(data) as usize;
                                ptr != 0 && ptr == last_encoded_raw_ptr
                            }
                            _ => false,
                        };

                        let packets_res = if has_new_frame && !is_same_raw_frame {
                            has_new_frame = false;
                            if let Some(ref f) = latest_frame {
                                if let Frame::Raw { data, .. } = f {
                                    last_encoded_raw_ptr = Arc::as_ptr(data) as usize;
                                }
                                encoder.encode_frame(f, pts)
                            } else {
                                Ok(Vec::new())
                            }
                        } else {
                            has_new_frame = false;
                            match encoder.encode_cached_frame(pts) {
                                Ok(pkts) => Ok(pkts),
                                Err(_) => {
                                    if let Some(ref f) = latest_frame {
                                        if let Frame::Raw { data, .. } = f {
                                            last_encoded_raw_ptr = Arc::as_ptr(data) as usize;
                                        }
                                        encoder.encode_frame(f, pts)
                                    } else {
                                        Ok(Vec::new())
                                    }
                                }
                            }
                        };

                        handle_packets!(packets_res);
                    }
                }
    }
}
    });

    let _ = recorder_handle.join();
    #[cfg(windows)]
    let _ = std::fs::remove_file(crate::ipc::get_ipc_port_path());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The recorder thread spends most of each frame blocked in a GPU sync
    /// (85% measured on Raven2, about 28 fps). select! services one ready
    /// channel per pass, chosen at random, so with replay on audio chunks
    /// arrived faster than they were taken: audio_rx filled, parec blocked,
    /// and the sound server dropped samples. A 15 s replay held 4 s of
    /// audio. Audio must be drained on every pass, ahead of video.
    #[test]
    fn test_recorder_drains_audio_every_pass() {
        let src = include_str!("daemon.rs");
        let body = &src[..src.find("#[cfg(test)]").unwrap()];
        let sel = body.find("            crossbeam_channel::select! {").expect("recorder select");
        let loop_start = body[..sel].rfind("        loop {").expect("recorder loop");
        let between = &body[loop_start..sel];
        assert!(between.contains("drain_audio!()"), "the recorder loop does not drain audio before waiting on select!");
    }

    /// Audio waits in audio_rx while the recorder thread is blocked in a
    /// GPU sync inside encode_frame (stalls of 80-190 ms measured on VAAPI).
    /// StopRecording finalised the file without draining that queue, so the
    /// audio already captured for the last moments was never written.
    /// Measured: 4 s recordings lost 0.07-1.55 s of trailing audio, and a
    /// tick played 0.4 s before stop was missing from the file.
    #[test]
    fn test_stop_recording_drains_queued_audio_first() {
        let src = include_str!("daemon.rs");
        let body = &src[..src.find("#[cfg(test)]").unwrap()];
        for arm in ["Command::StopRecording => {", "Command::ToggleRecording => {"] {
            let start = body.find(arm).unwrap_or_else(|| panic!("{} missing", arm));
            let fin = body[start..].find("finalize()").expect("finalize in arm");
            let before_finalize = &body[start..start + fin];
            assert!(
                before_finalize.contains("drain_audio!()"),
                "{} finalizes without first writing the audio already queued",
                arm
            );
        }
    }

    /// A config reload re-registered every Hyprland bind on the recorder
    /// thread: about 32 hyprctl calls, during which nothing was encoded.
    /// Measured: three reloads during a recording left 217 ms gaps. A
    /// reload that did not change any hotkey must not touch the binds.
    #[test]
    fn test_reload_without_hotkey_change_does_not_rebind() {
        let a = crate::config::ScytheConfig::default();
        let b = crate::config::ScytheConfig { mic_volume: 0.3, system_volume: 0.9, ..a.clone() };
        assert!(!hotkeys_changed(&a, &b), "a volume change triggered a full rebind");
    }

    #[test]
    fn test_reload_with_hotkey_change_rebinds() {
        let a = crate::config::ScytheConfig::default();
        for edit in [
            |c: &mut crate::config::ScytheConfig| c.save_hotkey = "Ctrl+F12".into(),
            |c: &mut crate::config::ScytheConfig| c.menu_hotkey = "Ctrl+F12".into(),
            |c: &mut crate::config::ScytheConfig| c.record_hotkey = "Ctrl+F12".into(),
            |c: &mut crate::config::ScytheConfig| c.cursor_hotkey = "Ctrl+F12".into(),
            |c: &mut crate::config::ScytheConfig| c.screenshot_hotkey = "Ctrl+F12".into(),
            |c: &mut crate::config::ScytheConfig| c.pause_hotkey = "Ctrl+F12".into(),
            |c: &mut crate::config::ScytheConfig| c.mute_mic_hotkey = "Ctrl+F12".into(),
            |c: &mut crate::config::ScytheConfig| c.mute_sys_hotkey = "Ctrl+F12".into(),
        ] {
            let mut b = a.clone();
            edit(&mut b);
            assert!(hotkeys_changed(&a, &b));
        }
    }

    /// Rebinding, when it is needed, must not block the recorder thread.
    #[test]
    fn test_reload_never_rebinds_synchronously_on_the_recorder() {
        let src = include_str!("daemon.rs");
        let body = &src[..src.find("#[cfg(test)]").unwrap()];
        let start = body.find("Command::ReloadConfig => {").expect("reload arm");
        let arm = &body[start..start + 6000];
        let sync_call = ["crate::hyprland_binds::register_hyprland_binds", "(&config);"].concat();
        assert!(!arm.contains(&sync_call), "ReloadConfig still rebinds synchronously on the recorder thread");
    }

    fn replay_cfg(fps: u32, secs: u32, low_power: bool) -> crate::config::ScytheConfig {
        crate::config::ScytheConfig {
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

    /// Startup and reload must compute the same size. They used different
    /// formulas, so with low-power on every config reload resized the ring
    /// and silently emptied the replay buffer.
    #[test]
    fn test_reload_does_not_resize_an_unchanged_ring() {
        let src = include_str!("daemon.rs");
        let body = &src[..src.find("#[cfg(test)]").unwrap()];
        // Built from parts so this test does not match its own source.
        let inline_formula = ["(config.replay_duration_sec as usize) * (config.fps as usize", " +"].concat();
        assert_eq!(
            body.matches(&inline_formula).count(),
            0,
            "the ring is still sized inline instead of through replay_ring_capacity, so startup and reload can disagree"
        );
    }

    #[test]
    fn test_ring_is_minimal_when_replay_is_off() {
        let mut cfg = replay_cfg(60, 60, false);
        cfg.replay_enabled = false;
        assert_eq!(replay_ring_capacity(&cfg), 1);
    }

    /// Every IPC command that changes the saved config must make the
    /// recorder reload it. ToggleCursor saved the new value but never sent
    /// ReloadConfig, so capture kept the old cursor setting while the CLI
    /// and status reported the new one.
    #[test]
    fn test_config_changing_ipc_commands_reload_the_recorder() {
        let src = include_str!("daemon.rs");
        let body = &src[..src.find("#[cfg(test)]").unwrap()];
        for arm in ["Command::ToggleCursor =>", "Command::CycleAudioMode =>"] {
            let start = body.find(arm).unwrap_or_else(|| panic!("{} arm missing", arm));
            let rest = &body[start..];
            let end = rest.find("},").expect("arm end");
            let arm_body = &rest[..end];
            assert!(arm_body.contains(".save()"), "{} no longer saves", arm);
            assert!(
                arm_body.contains("Command::ReloadConfig"),
                "{} saves the config but never tells the recorder to reload it",
                arm
            );
        }
    }

    /// Shutdown must wait for the recorder to report that the recording
    /// file is finalized, however long the faststart rewrite takes. A fixed
    /// 350 ms sleep cut long recordings off mid-rewrite.
    #[test]
    fn test_shutdown_waits_for_finalize_ack() {
        let (ack_tx, ack_rx) = crossbeam_channel::bounded::<()>(1);
        std::thread::spawn(move || {
            // A long recording: the moov rewrite takes over a second.
            std::thread::sleep(std::time::Duration::from_millis(1200));
            let _ = ack_tx.send(());
        });
        let started = std::time::Instant::now();
        let finalized = wait_for_shutdown_ack(&ack_rx, std::time::Duration::from_secs(30));
        assert!(finalized, "shutdown gave up before the recorder finished");
        assert!(started.elapsed() >= std::time::Duration::from_millis(1100), "returned before the ack");
    }

    /// A recorder that never answers (wedged encoder) must not keep the
    /// daemon alive forever: the wait has an upper bound.
    #[test]
    fn test_shutdown_wait_is_bounded() {
        let (_ack_tx, ack_rx) = crossbeam_channel::bounded::<()>(1);
        let started = std::time::Instant::now();
        let finalized = wait_for_shutdown_ack(&ack_rx, std::time::Duration::from_millis(300));
        assert!(!finalized);
        assert!(started.elapsed() < std::time::Duration::from_secs(2));
    }

    fn args(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    /// current_exe() resolves the scythe-daemon symlink to the plain
    /// `scythe` binary, and multicall dispatch only runs the daemon when told
    /// to. Relaunching it with no arguments started the UI client instead,
    /// so a capture-settings change killed the daemon outside systemd.
    #[test]
    fn test_restart_relaunches_as_daemon() {
        let a = daemon_restart_args(args(&[]).into_iter());
        assert_eq!(a.first().map(String::as_str), Some("daemon"), "restart args: {:?}", a);
    }

    /// A daemon started in mock mode must come back in mock mode.
    #[test]
    fn test_restart_keeps_mock_mode() {
        let a = daemon_restart_args(args(&["daemon", "--mock"]).into_iter());
        assert!(a.iter().any(|x| x == "--mock"), "restart args: {:?}", a);
        assert_eq!(a.iter().filter(|x| x.as_str() == "daemon").count(), 1);
    }

    /// Nothing else from the original command line is forwarded.
    #[test]
    fn test_restart_drops_unrelated_args() {
        let a = daemon_restart_args(args(&["--daemon", "--something-else"]).into_iter());
        assert_eq!(a, args(&["daemon"]));
    }

    /// A rejected or cancelled ScreenCast request is not fixed by bouncing
    /// the session-wide portal service, and restarting it breaks every other
    /// app using the portal at that moment. Only a portal that is not on the
    /// bus yet (login race) is worth waiting for.
    #[test]
    fn test_portal_failures_never_restart_the_shared_portal() {
        let src = include_str!("daemon.rs");
        let restart = ["\"restart\"", "\"xdg-desktop-portal\""].join(", ");
        assert!(
            !src.contains(&restart),
            "daemon still restarts the session-wide xdg-desktop-portal service"
        );
    }

    /// A portal that is not registered on the bus yet is the one transient
    /// case: retrying after a short wait is correct.
    #[test]
    fn test_portal_not_yet_on_bus_is_retried() {
        let e = "Failed to initialize XDG ScreenCast portal (ZBus(MethodError(OwnedErrorName(\"org.freedesktop.DBus.Error.ServiceUnknown\")";
        assert!(portal_retry_plan(e).retry);
    }

    /// A request the portal rejected or the user cancelled will be rejected
    /// again; retrying five times only delays the error and re-prompts.
    #[test]
    fn test_rejected_request_is_not_retried() {
        let e = "Failed to start ScreenCast session: Portal(ZBus(MethodError(OwnedErrorName(\"org.freedesktop.DBus.Error.AccessDenied\"), Some(\"Invalid session\")";
        assert!(!portal_retry_plan(e).retry);
        let e = "Failed to select ScreenCast sources: Response(Cancelled)";
        assert!(!portal_retry_plan(e).retry);
    }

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

    /// With replay off and nothing recording, the screencast kept running:
    /// measured on Hyprland, 3.3% of a core in the compositor and PipeWire
    /// and 1.7% in the daemon, for frames nobody used.
    #[test]
    fn test_capture_is_needed_only_while_something_uses_frames() {
        assert!(!capture_needed(false, false, false), "an idle recorder asked for frames");
        assert!(capture_needed(true, false, false));
        assert!(capture_needed(false, true, false));
        assert!(capture_needed(false, false, true));
    }

    /// The recorder's ticker branch. Its body is indented further than its
    /// closing brace, so the first line holding only that brace ends it.
    fn ticker_arm() -> &'static str {
        let src = include_str!("daemon.rs");
        let body = &src[..src.find("#[cfg(test)]").unwrap()];
        let start = body.find("                recv(ticker) -> _ => {").expect("ticker arm");
        let end = start + body[start..].find("\n                }\n").expect("end of the ticker arm");
        &body[start..end]
    }

    fn recorder_loop_head() -> &'static str {
        let src = include_str!("daemon.rs");
        let body = &src[..src.find("#[cfg(test)]").unwrap()];
        let sel = body.find("            crossbeam_channel::select! {").expect("recorder select");
        let loop_start = body[..sel].rfind("        loop {").expect("recorder loop");
        &body[loop_start..sel]
    }

    #[test]
    fn test_recorder_tells_the_capture_thread_when_frames_are_needed() {
        assert!(recorder_loop_head().contains("capture_wanted.store("), "the recorder never pauses capture");
    }

    #[test]
    fn test_capture_thread_pauses_its_source() {
        let src = include_str!("daemon.rs");
        let body = &src[..src.find("#[cfg(test)]").unwrap()];
        let start = body.find("    let capture_tx = frame_tx.clone();").expect("capture thread");
        let thread = &body[start..start + 1500];
        assert!(thread.contains("source.set_active("), "the capture thread keeps the source running while paused");
    }

    /// The capture thread blocked in next_frame. On a static screen no
    /// frame came, so it never got back to check whether to pause.
    #[test]
    fn test_capture_thread_waits_in_short_steps() {
        let src = include_str!("daemon.rs");
        let body = &src[..src.find("#[cfg(test)]").unwrap()];
        let start = body.find("    let capture_tx = frame_tx.clone();").expect("capture thread");
        let thread = &body[start..start + 2000];
        assert!(thread.contains("source.next_frame_timeout(CAPTURE_POLL)"), "the capture thread can block forever waiting for a frame");
        assert!(thread.contains("is_no_frame_yet("), "a quiet screen is counted as a capture error");
        assert!(CAPTURE_POLL <= std::time::Duration::from_millis(100));
    }

    /// The first frame was given 600 ms; a static screen can take longer,
    /// and running out started a reconnect and a second screencast.
    #[test]
    fn test_first_frame_gets_time_to_arrive() {
        assert!(FIRST_FRAME_WAIT >= std::time::Duration::from_secs(2));
        let src = include_str!("daemon.rs");
        let body = &src[..src.find("#[cfg(test)]").unwrap()];
        assert!(body.contains("source.next_frame_timeout(FIRST_FRAME_WAIT)"), "the first frame still has its own short wait");
    }

    /// After a pause the last frame can be minutes old. Encoding it would
    /// open a recording on a picture from before the user pressed record.
    #[test]
    fn test_no_frame_is_encoded_before_a_fresh_one_after_a_pause() {
        let arm = ticker_arm();
        let encode = arm.find("encode_cached_frame").expect("ticker encodes");
        assert!(arm[..encode].contains("latest_frame.is_none()"), "the ticker re-encodes the frame from before the pause");
        let head = recorder_loop_head();
        assert!(head.contains("latest_frame.take()") || head.contains("latest_frame = None"), "pausing keeps the old frame as the current one");
    }

    /// A static screen produces no frames, so after a resume the recorder
    /// may wait forever. After a short wait the picture from before the
    /// pause is still the current one, and is used.
    #[test]
    fn test_resumed_capture_falls_back_to_the_paused_frame() {
        let ms = std::time::Duration::from_millis;
        assert!(!use_paused_frame(ms(100), false), "gave up on a fresh frame after 100 ms");
        assert!(use_paused_frame(ms(1500), false), "still waiting after 1.5 s");
        // A static screen otherwise starts every recording this late.
        assert!(use_paused_frame(ms(400), false), "a recording on a static screen started 400 ms late");
        assert!(!use_paused_frame(ms(1500), true), "used the old frame although a fresh one arrived");
    }

    #[test]
    fn test_recorder_keeps_the_paused_frame_for_the_fallback() {
        let head = recorder_loop_head();
        assert!(
            head.contains("let mut newest = latest_frame.take();") && head.contains("paused_frame = newest"),
            "pausing throws away the only frame a static screen will have"
        );
        assert!(ticker_arm().contains("use_paused_frame("), "the ticker never falls back to the paused frame");
        // The daemon starts idle, so the first pass pauses capture while the
        // only frame it has is still in the queue. Emptying the queue must
        // keep the newest frame, or the fallback has nothing to use.
        let pause = &head[head.find("if !wanted").or_else(|| head.find("} else {")).expect("pause branch")..];
        assert!(
            pause.contains("while let Ok(f) = frame_rx.try_recv()"),
            "pausing throws away the queued frames, including the only one captured at start-up"
        );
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

    const RATE: u32 = 48_000;
    /// Frames in one captured chunk: 10 ms at 48 kHz.
    const CHUNK: usize = 480;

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

    #[test]
    fn test_recorder_discards_audio_queued_during_startup() {
        let src = include_str!("daemon.rs");
        let body = &src[..src.find("#[cfg(test)]").unwrap()];
        let clock_start = body.find("        let stream_start = std::time::Instant::now();").expect("recorder clock start");
        let loop_start = clock_start + body[clock_start..].find("        loop {").expect("recorder loop");
        assert!(
            body[clock_start..loop_start].contains("discard_queued_audio(&audio_rx)"),
            "the recorder starts its clock without discarding the audio queued during startup"
        );
    }

    #[test]
    fn test_discard_queued_audio_empties_the_queue() {
        let (tx, rx) = crossbeam_channel::bounded::<Vec<f32>>(8);
        for _ in 0..3 {
            tx.send(vec![0.0; CHUNK * 2]).unwrap();
        }
        assert_eq!(discard_queued_audio(&rx), 3);
        assert!(rx.try_recv().is_err(), "chunks were left in the queue");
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

    #[test]
    fn test_reload_restarts_the_audio_clock() {
        let src = include_str!("daemon.rs");
        let body = &src[..src.find("#[cfg(test)]").unwrap()];
        let start = body.find("Command::ReloadConfig => {").expect("reload arm");
        let end = start + body[start..].find("Command::PowerStateChanged").expect("next arm");
        let arm = &body[start..end];
        let recreate = arm.find("AudioCapture::new_with_device_mode_volumes_and_levels").expect("reload recreates audio capture");
        assert!(
            arm[recreate..].contains("audio_pts_clock.restart()"),
            "a reload recreates audio capture without restarting the audio clock"
        );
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
