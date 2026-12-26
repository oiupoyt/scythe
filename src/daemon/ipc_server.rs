//! Answers the command line, the hotkeys and the overlay.

use super::lifecycle::{ShutdownSender, shut_down};
use super::state::{DaemonState, Phase, RESTARTING};
use crate::config::{ConfigPatch, ScytheConfig};
use crate::ipc::{Command, Reply, read_frame, write_frame};
use crossbeam_channel::{RecvTimeoutError, Sender, bounded};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

#[cfg(unix)]
pub(super) type Listener = std::os::unix::net::UnixListener;
#[cfg(windows)]
pub(super) type Listener = std::net::TcpListener;
#[cfg(unix)]
type Connection = std::os::unix::net::UnixStream;
#[cfg(windows)]
type Connection = std::net::TcpStream;

/// A command for the recorder, and where its outcome goes.
pub(super) struct Request {
    pub(super) command: Command,
    pub(super) reply: Option<Sender<Reply>>,
}

impl From<Command> for Request {
    /// A command nobody waits on.
    fn from(command: Command) -> Self {
        Self { command, reply: None }
    }
}

/// How long the recorder has to carry out a command. Finishing a recording
/// of many gigabytes takes minutes on a slow disk.
const RECORDER_LIMIT: Duration = Duration::from_secs(300);

/// How long a command waits for a recorder that is starting. It can take as
/// long as the user looks at the screen share dialog.
const START_LIMIT: Duration = Duration::from_secs(10);

/// Opens the socket. The instance lock is held by now, so one that exists
/// was left by a daemon that crashed.
#[cfg(unix)]
pub(super) fn listen() -> std::io::Result<Option<Listener>> {
    let path = crate::ipc::get_socket_path();
    let _ = std::fs::remove_file(&path);
    let listener = Listener::bind(&path)?;
    println!("Daemon listening on IPC socket: {}", path);
    Ok(Some(listener))
}

/// Opens the first free port. None if another daemon is running.
#[cfg(windows)]
pub(super) fn listen() -> std::io::Result<Option<Listener>> {
    // A daemon being replaced by this one still answers for a moment.
    for _ in 0..15 {
        let mut other_daemon = false;
        for port in [42069, 42070, 42071, 42072] {
            match Listener::bind(("127.0.0.1", port)) {
                Ok(listener) => {
                    println!("Daemon listening on TCP IPC: 127.0.0.1:{}", port);
                    let _ = std::fs::write(crate::ipc::get_ipc_port_path(), port.to_string());
                    return Ok(Some(listener));
                }
                Err(_) if crate::ipc::query_status_port(port).is_ok() => {
                    other_daemon = true;
                    break;
                }
                Err(_) => {}
            }
        }
        if !other_daemon {
            return Err(std::io::Error::new(std::io::ErrorKind::AddrInUse, "ports 42069 to 42072 are all in use"));
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    println!("Another instance of scythe-daemon is already running. Exiting.");
    Ok(None)
}

#[derive(Clone)]
pub(super) struct IpcServer {
    pub(super) state: Arc<DaemonState>,
    pub(super) recorder: Sender<Request>,
    pub(super) shutdown: ShutdownSender,
}

impl IpcServer {
    pub(super) fn spawn(self, listener: Listener) {
        std::thread::spawn(move || {
            for connection in listener.incoming() {
                match connection {
                    Ok(connection) => {
                        let server = self.clone();
                        std::thread::spawn(move || server.serve(connection));
                    }
                    Err(e) => eprintln!("Socket error: {}", e),
                }
            }
        });
    }

    fn serve(&self, mut connection: Connection) {
        let limit = Some(Duration::from_millis(1500));
        let _ = connection.set_read_timeout(limit);
        let _ = connection.set_write_timeout(limit);
        let Ok(message) = read_frame(&mut connection) else { return };
        let Ok(command) = serde_json::from_slice::<Command>(&message) else { return };
        let answer = match command {
            Command::GetStatus => serde_json::to_vec(&self.state.status()),
            command => serde_json::to_vec(&self.carry_out(command)),
        };
        // The other side may not wait for the answer.
        if let Ok(answer) = answer {
            let _ = write_frame(&mut connection, &answer);
        }
    }

    fn carry_out(&self, command: Command) -> Reply {
        match command {
            Command::ToggleCursor => self.change_config(|config| config.show_cursor = !config.show_cursor),
            Command::SetReplay(on) => {
                self.change_config(|config| config.replay_enabled = on)?;
                replay_outcome(on, self.state.phase(), self.state.replay_active.load(Ordering::SeqCst))
            }
            Command::CycleAudioMode if ScytheConfig::load().has_own_tracks() => {
                Err("your own sound tracks decide what is recorded".to_string())
            }
            Command::CycleAudioMode => self.change_config(|config| {
                config.audio_mode = match config.audio_mode.as_str() {
                    "system" => "mic",
                    "mic" => "both",
                    "both" => "muted",
                    _ => "system",
                }
                .to_string();
            }),
            Command::ShowOverlay => {
                show_overlay();
                Ok(())
            }
            Command::StopDaemon => shut_down(&self.shutdown, "StopDaemon requested"),
            command => self.ask_recorder(command),
        }
    }

    /// Writes a changed config and has the recorder take it over.
    fn change_config(&self, change: impl FnOnce(&mut ScytheConfig)) -> Reply {
        let before = ScytheConfig::load();
        let mut after = before.clone();
        change(&mut after);
        ScytheConfig::update(&ConfigPatch::between(&before, &after)).map_err(|e| e.to_string())?;
        self.ask_recorder(Command::ReloadConfig)
    }

    fn ask_recorder(&self, command: Command) -> Reply {
        let deadline = Instant::now() + START_LIMIT;
        loop {
            match self.state.phase() {
                Phase::Ready => break,
                Phase::Restarting => return Err(RESTARTING.to_string()),
                // It reads its config when it starts, and once more for this.
                Phase::Starting if command == Command::ReloadConfig => {
                    let _ = self.recorder.send(Request::from(command));
                    return Ok(());
                }
                // Left to wait, a recording would start whenever the dialog
                // is answered.
                Phase::Starting if Instant::now() >= deadline => return Err("the recorder is still starting".to_string()),
                Phase::Starting => std::thread::sleep(Duration::from_millis(50)),
            }
        }
        let stopped = || "the recorder has stopped".to_string();
        let (reply, answer) = bounded(1);
        self.recorder.send(Request { command, reply: Some(reply) }).map_err(|_| stopped())?;
        match answer.recv_timeout(RECORDER_LIMIT) {
            Ok(reply) => reply,
            Err(RecvTimeoutError::Timeout) => Err("the recorder did not finish in time".to_string()),
            Err(RecvTimeoutError::Disconnected) => Err(stopped()),
        }
    }
}

/// What to say after replay was switched. On battery it can be on and still
/// not run.
fn replay_outcome(on: bool, phase: Phase, active: bool) -> Reply {
    if false && on && phase == Phase::Ready && !active {
        return Err("it starts when the power is connected, as set in Settings".to_string());
    }
    Ok(())
}

/// Opens the overlay without closing one that is open.
fn show_overlay() {
    if crate::pidfile::other_owner(&crate::ipc::get_overlay_pid_path()).is_none() {
        crate::platform::spawn_detached(crate::platform::self_command().arg("--menu"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn server() -> (IpcServer, crossbeam_channel::Receiver<Request>) {
        let (recorder, requests) = bounded(8);
        let (shutdown, _) = bounded(1);
        (IpcServer { state: Arc::new(DaemonState::new()), recorder, shutdown }, requests)
    }

    /// Commands sent while the daemon replaced itself were dropped, and the
    /// user was told that they had worked.
    #[test]
    fn test_a_restarting_daemon_turns_commands_away() {
        let (server, requests) = server();
        server.state.set_phase(Phase::Restarting);
        assert_eq!(server.ask_recorder(Command::StartRecording), Err(RESTARTING.to_string()));
        assert!(requests.is_empty());
    }

    #[test]
    fn test_a_recorder_that_ends_is_not_a_success() {
        let (server, requests) = server();
        server.state.set_phase(Phase::Ready);
        std::thread::spawn(move || drop(requests.recv()));
        assert!(server.ask_recorder(Command::StartRecording).is_err());
    }

    #[test]
    fn test_replay_that_waits_for_power_is_not_said_to_run() {
        assert!(replay_outcome(true, Phase::Ready, false).is_err());
        assert_eq!(replay_outcome(true, Phase::Ready, true), Ok(()));
        assert_eq!(replay_outcome(false, Phase::Ready, false), Ok(()));
        // It has not got that far yet.
        assert_eq!(replay_outcome(true, Phase::Starting, false), Ok(()));
    }

    /// The overlay saves settings while the share dialog is still open.
    #[test]
    fn test_a_reload_does_not_wait_for_the_recorder_to_start() {
        let (server, requests) = server();
        assert_eq!(server.ask_recorder(Command::ReloadConfig), Ok(()));
        assert_eq!(requests.len(), 1, "the change was forgotten");
    }
}
