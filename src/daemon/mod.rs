//! The daemon: captures and encodes the screen, and answers commands.

mod capture;
mod clock;
mod encoders;
mod host;
mod ipc_server;
mod lifecycle;
mod livestream;
#[cfg(target_os = "linux")]
mod overlay_process;
mod recorder;
mod replay;
mod segment;
mod state;
mod unfinished;

use crate::config::ScytheConfig;
use crate::capture::Frame;
use crate::capture::audio::Chunk;
use crossbeam_channel::{Sender, bounded};
use encoders::HardwareEncoders;
use host::Daemon;
use ipc_server::IpcServer;
use recorder::{Inputs, Recorder};
use state::{DaemonState, Failure, Phase, Retry};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

type Outcome = Result<(), Box<dyn std::error::Error + Send + Sync>>;

pub fn run_daemon() -> Outcome {
    let outcome = tokio::runtime::Builder::new_multi_thread().enable_all().build()?.block_on(run());
    // A compositor keeps binds of a program that ended.
    #[cfg(target_os = "linux")]
    crate::hotkey_binding::stop();
    outcome
}

async fn run() -> Outcome {
    #[cfg(target_os = "windows")]
    unsafe {
        let _ = windows::Win32::System::Console::FreeConsole();
    }

    #[cfg(unix)]
    let _lock = match lock_instance() {
        Ok(lock) => lock,
        Err(AlreadyRunning) => {
            eprintln!("Another instance of scythe-daemon is already running. Exiting.");
            return Ok(());
        }
    };
    let Some(listener) = ipc_server::listen()? else { return Ok(()) };
    unfinished::recover();

    let config = ScytheConfig::load();
    #[cfg(target_os = "linux")]
    crate::hotkey_binding::start(&config, crate::client::act_in_background);

    let (requests_tx, requests) = bounded(32);
    let (shutdown_tx, shutdown) = bounded(1);
    let (audio_chunks, audio) = bounded(500);
    let state = Arc::new(DaemonState::new());

    IpcServer { state: Arc::clone(&state), recorder: requests_tx.clone(), shutdown: shutdown_tx.clone() }.spawn(listener);
    tokio::spawn(lifecycle::shut_down_on_signal(Arc::clone(&state), shutdown_tx.clone()));
    lifecycle::spawn_power_watcher(requests_tx);

    let mut wait = FIRST_RETRY;
    loop {
        let (frames_tx, frames) = bounded(2);
        let inputs = Inputs { shutdown: shutdown.clone(), requests: requests.clone(), audio: audio.clone(), frames };
        let Err(failure) = record(&state, inputs, frames_tx, audio_chunks.clone(), shutdown_tx.clone()).await else { return Ok(()) };
        if state.problem().as_ref() != Some(&failure.why) {
            eprintln!("Cannot record: {}", failure.why);
        }
        state.fail(&failure);
        let limit = (failure.retry == Retry::Soon).then_some(wait);
        wait = (wait * 2).min(LONGEST_RETRY);
        let state = Arc::clone(&state);
        tokio::task::spawn_blocking(move || state.wait_to_try_again(limit)).await?;
    }
}

/// How long to wait before trying again what may only not be up yet. Doubles
/// with every try.
const FIRST_RETRY: Duration = Duration::from_millis(500);
const LONGEST_RETRY: Duration = Duration::from_secs(5);

/// Opens the screen and the encoders, and records until the daemon ends.
/// Returns early only if something does not open.
async fn record(
    state: &Arc<DaemonState>,
    inputs: Inputs,
    frames_tx: Sender<Frame>,
    audio_chunks: Sender<Chunk>,
    shutdown: lifecycle::ShutdownSender,
) -> Result<(), Failure> {
    let config = ScytheConfig::load();
    let mut source = capture::open_source(&config, state).await?;
    let first = capture::first_frame(source.as_mut());
    let size = capture::frame_size(&first);
    let capturing = source.capturing();
    let framing = crate::capture::target::Framing::new(size, &capturing);
    let canvas = framing.canvas();
    println!("Capturing {}: frames of {}x{}, recorded at {}x{}", capturing.label.get(), size.0, size.1, canvas.0, canvas.1);
    state.set_capturing(capturing.label);

    let state = Arc::clone(state);
    let recorder = std::thread::spawn(move || -> Result<(), String> {
        let encoders = HardwareEncoders::open(&config, canvas)?;
        let capture_wanted = Arc::new(AtomicBool::new(true));
        let mut daemon = Daemon::new(Arc::clone(&state), Arc::clone(&capture_wanted), audio_chunks);
        let _ = daemon.start_audio(&config);
        println!("Background recorder engine active and ready ({} fps, replay: {}).", config.fps, config.replay_enabled);
        let recorder = Recorder::new(config, Box::new(encoders), Box::new(daemon), Arc::clone(&state), framing, Instant::now())?;
        let _ = frames_tx.send(first);
        capture::spawn(source, (frames_tx, inputs.frames.clone()), Box::new(ScreenWatcher::new(Arc::clone(&state), shutdown)), capture_wanted);
        state.set_problem(None);
        state.set_phase(Phase::Ready);
        recorder.run(&inputs);
        Ok(())
    });
    let result = recorder.join().unwrap_or_else(|_| Err("the recorder crashed".into()));
    result.map_err(|why| Failure { why, retry: Retry::WhenChanged })
}

/// Passes on what the capture thread notices.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
struct ScreenWatcher {
    state: Arc<DaemonState>,
    shutdown: lifecycle::ShutdownSender,
    /// The mock needs no desktop, and must not wait for one.
    in_session: bool,
}

impl ScreenWatcher {
    fn new(state: Arc<DaemonState>, shutdown: lifecycle::ShutdownSender) -> Self {
        #[cfg(target_os = "linux")]
        let in_session = crate::session::current().is_some();
        #[cfg(not(target_os = "linux"))]
        let in_session = false;
        Self { state, shutdown, in_session }
    }

    /// Starts over if the desktop is gone.
    fn check_session(&self) {
        #[cfg(target_os = "linux")]
        if self.in_session && crate::session::current().is_none() {
            lifecycle::start_over(&self.state, &self.shutdown);
        }
    }
}

impl capture::Watcher for ScreenWatcher {
    fn screen_lost(&mut self, why: Option<String>) {
        if let Some(why) = &why {
            self.check_session();
            eprintln!("The screen is lost: {}", why);
            crate::overlay::show_shadowplay_toast("RECORDER", why, crate::ipc::ToastIcon::Error);
        }
        self.state.set_problem(why);
    }

    fn asked_again(&mut self) -> bool {
        self.state.take_reopen()
    }

    fn while_paused(&mut self) {
        self.check_session();
    }
}

/// Has a daemon that is running make way for the program now on disk.
pub fn replace_running() {
    if !lifecycle::restart_service() {
        let _ = crate::ipc::send_command(crate::ipc::Command::StopDaemon);
    }
}

/// Hands freed memory back to the system. glibc keeps it otherwise, and the
/// replay frees a lot at once.
fn trim_memory() {
    #[cfg(target_os = "linux")]
    unsafe {
        libc::malloc_trim(0);
    }
}

#[cfg(unix)]
struct AlreadyRunning;

/// Takes the lock that keeps a second daemon from starting. It is held for
/// as long as the file stays open. A daemon being replaced gets a moment to
/// let go of it.
#[cfg(unix)]
fn lock_instance() -> Result<Option<std::fs::File>, AlreadyRunning> {
    use std::os::unix::io::AsRawFd;
    let path = crate::ipc::runtime_dir().join("scythe.lock");
    let Ok(file) = std::fs::OpenOptions::new().create(true).read(true).write(true).truncate(false).open(&path) else {
        return Ok(None);
    };
    for _ in 0..15 {
        if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
            return Ok(Some(file));
        }
        std::thread::sleep(std::time::Duration::from_millis(80));
    }
    Err(AlreadyRunning)
}
