//! The daemon: captures and encodes the screen, and answers commands.

mod capture;
mod clock;
mod encoders;
mod host;
mod ipc_server;
mod lifecycle;
mod livestream;
mod recorder;
mod replay;
mod segment;
mod state;

use crate::config::ScytheConfig;
use crossbeam_channel::bounded;
use encoders::HardwareEncoders;
use host::Daemon;
use ipc_server::IpcServer;
use recorder::{Inputs, Recorder};
use state::{DaemonState, Phase};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::Instant;

type Outcome = Result<(), Box<dyn std::error::Error + Send + Sync>>;

pub fn run_daemon() -> Outcome {
    tokio::runtime::Builder::new_multi_thread().enable_all().build()?.block_on(run())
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

    let config = ScytheConfig::load();
    crate::hyprland_binds::register_hyprland_binds(&config);
    crate::hyprland_binds::spawn_hyprland_reload_watcher();

    let (frames_tx, frames) = bounded(2);
    let (requests_tx, requests) = bounded(32);
    let (shutdown_tx, shutdown) = bounded(1);
    let (audio_chunks, audio) = bounded(500);
    let state = Arc::new(DaemonState::new());

    IpcServer { state: Arc::clone(&state), recorder: requests_tx.clone(), shutdown: shutdown_tx.clone() }.spawn(listener);
    tokio::spawn(lifecycle::shut_down_on_signal(shutdown_tx));

    let capture_wanted = Arc::new(AtomicBool::new(true));
    let mut daemon = Daemon::new(Arc::clone(&state), Arc::clone(&capture_wanted), audio_chunks);
    let audio_running = daemon.start_audio(&config);

    let Some(mut source) = capture::open_source(&config).await else {
        return Err("no screen capture works in this session".into());
    };
    let first = capture::first_frame(source.as_mut());
    let size = capture::frame_size(&first);
    let capturing = source.capturing();
    let framing = crate::capture::target::Framing::new(size, &capturing);
    let canvas = framing.canvas();
    println!("Capturing {}: frames of {}x{}, recorded at {}x{}", capturing.label.get(), size.0, size.1, canvas.0, canvas.1);
    state.set_capturing(capturing.label);
    let _ = frames_tx.send(first);
    capture::spawn(source, frames_tx, capture_wanted);
    lifecycle::spawn_power_watcher(requests_tx);

    let inputs = Inputs { shutdown, requests, audio, frames };
    let recorder = std::thread::spawn(move || -> Result<(), String> {
        let encoders = HardwareEncoders::open(&config, canvas)?;
        println!("Background recorder engine active and ready ({} fps, replay: {}).", config.fps, config.replay_enabled);
        let recorder = Recorder::new(config, Box::new(encoders), Box::new(daemon), Arc::clone(&state), framing, audio_running, Instant::now())?;
        state.set_phase(Phase::Ready);
        recorder.run(&inputs);
        Ok(())
    });
    match recorder.join() {
        Ok(result) => result.map_err(|e| format!("the recorder could not start: {}", e).into()),
        Err(_) => Err("the recorder crashed".into()),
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
