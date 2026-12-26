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
            Command::ShowOverlay => show_overlay(),
            Command::StopDaemon => shut_down(&self.state, &self.shutdown, "StopDaemon requested"),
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
        let mut tried = false;
        loop {
            match self.state.phase() {
                Phase::Ready => break,
                Phase::Restarting => return Err(RESTARTING.to_string()),
                // It reads its config when it starts, and once more for this.
                Phase::Starting if command == Command::ReloadConfig => {
                    rebind_hotkeys();
                    let _ = self.recorder.send(Request::from(command));
                    return Ok(());
                }
                // Left to wait, a recording would start whenever the dialog
                // is answered.
                Phase::Starting if Instant::now() >= deadline => {
                    return Err(self.state.problem().unwrap_or_else(|| "the recorder is still starting".to_string()));
                }
                Phase::Starting => std::thread::sleep(Duration::from_millis(50)),
                Phase::Failed if command == Command::ReloadConfig => {
                    rebind_hotkeys();
                    if self.state.settings_help() {
                        self.state.try_again();
                    }
                    return Ok(());
                }
                Phase::Failed if starts_something(&command) && !tried => {
                    tried = true;
                    self.state.try_again();
                }
                Phase::Failed => return Err(self.state.problem().unwrap_or_else(|| "the recorder could not start".to_string())),
            }
        }
        if starts_something(&command) && self.state.problem().is_some() {
            self.state.ask_to_reopen();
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

/// Has changed hotkeys bound. The recorder does this for itself, but only once
/// there is one.
fn rebind_hotkeys() {
    #[cfg(target_os = "linux")]
    if let Ok(config) = ScytheConfig::read() {
        crate::hotkey_binding::apply(&config);
    }
}

/// What to say after replay was switched. On battery it can be on and still
/// not run.
fn replay_outcome(on: bool, phase: Phase, active: bool) -> Reply {
    if on && phase == Phase::Ready && !active {
        return Err("it starts when the power is connected, as set in Settings".to_string());
    }
    Ok(())
}

/// Commands that show the user wants the screen recorded. Anything else is no
/// reason to open a share dialog again.
fn starts_something(command: &Command) -> bool {
    matches!(command, Command::StartRecording | Command::ToggleRecording | Command::StartStreaming | Command::ToggleStreaming)
}

/// Opens the overlay without closing one that is open.
fn show_overlay() -> Reply {
    #[cfg(unix)]
    return crate::ipc::send_overlay_message(&crate::ipc::OverlayMessage::Show).map_err(|e| e.to_string());
    #[cfg(not(unix))]
    Err("the overlay does not run here yet".to_string())
}

#[cfg(test)]
mod tests {
    use super::super::state::{Failure, Retry};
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

    fn failed(retry: Retry) -> (IpcServer, crossbeam_channel::Receiver<Request>) {
        let (server, requests) = server();
        server.state.fail(&Failure { why: "the dialog was closed".into(), retry });
        (server, requests)
    }

    /// The daemon used to exit instead, and the user was told that the
    /// recorder is not running.
    #[test]
    fn test_a_daemon_that_cannot_record_says_why() {
        let (server, requests) = failed(Retry::WhenAsked);
        assert_eq!(server.state.status().problem.as_deref(), Some("the dialog was closed"));
        assert_eq!(server.ask_recorder(Command::SaveReplay), Err("the dialog was closed".to_string()));
        assert_eq!(server.state.phase(), Phase::Failed, "saving a replay opened the dialog again");
        assert!(requests.is_empty());
    }

    #[test]
    fn test_a_recording_has_it_try_again_once() {
        let (server, _requests) = failed(Retry::WhenAsked);
        let state = Arc::clone(&server.state);
        let tries = std::thread::spawn(move || {
            state.wait_to_try_again(None);
            state.fail(&Failure { why: "closed again".into(), retry: Retry::WhenAsked });
        });
        assert_eq!(server.ask_recorder(Command::StartRecording), Err("closed again".to_string()));
        tries.join().unwrap();
    }

    #[test]
    fn test_settings_only_help_where_they_matter() {
        for (retry, phase) in [(Retry::WhenAsked, Phase::Failed), (Retry::WhenChanged, Phase::Starting)] {
            let (server, _requests) = failed(retry);
            assert_eq!(server.ask_recorder(Command::ReloadConfig), Ok(()));
            assert_eq!(server.state.phase(), phase, "{:?}", retry);
        }
    }

    /// The overlay saves settings while the share dialog is still open.
    #[test]
    fn test_a_reload_does_not_wait_for_the_recorder_to_start() {
        let (server, requests) = server();
        assert_eq!(server.ask_recorder(Command::ReloadConfig), Ok(()));
        assert_eq!(requests.len(), 1, "the change was forgotten");
    }
}
