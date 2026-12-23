//! Answers the command line, the hotkeys and the overlay.

use super::lifecycle::{ShutdownSender, shut_down};
use super::state::DaemonState;
use crate::config::{ConfigPatch, ScytheConfig};
use crate::ipc::{Command, Reply, read_frame, write_frame};
use crossbeam_channel::{Sender, bounded};
use std::sync::Arc;
use std::time::Duration;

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

/// How long the recorder has to carry out a command.
const RECORDER_LIMIT: Duration = Duration::from_secs(28);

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
    for port in [42069, 42070, 42071, 42072] {
        match Listener::bind(("127.0.0.1", port)) {
            Ok(listener) => {
                println!("Daemon listening on TCP IPC: 127.0.0.1:{}", port);
                let _ = std::fs::write(crate::ipc::get_ipc_port_path(), port.to_string());
                return Ok(Some(listener));
            }
            Err(_) if crate::ipc::query_status_port(port).is_ok() => {
                println!("Another instance of scythe-daemon is already running on port {}. Exiting.", port);
                return Ok(None);
            }
            Err(_) => {}
        }
    }
    Err(std::io::Error::new(std::io::ErrorKind::AddrInUse, "ports 42069 to 42072 are all in use"))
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
        let (reply, answer) = bounded(1);
        self.recorder
            .send(Request { command, reply: Some(reply) })
            .map_err(|_| "the recorder has stopped".to_string())?;
        answer.recv_timeout(RECORDER_LIMIT).unwrap_or_else(|_| Err("the recorder did not finish in time".to_string()))
    }
}

/// Opens the overlay without closing one that is open.
fn show_overlay() {
    if crate::pidfile::other_owner(&crate::ipc::get_overlay_pid_path()).is_none() {
        crate::platform::spawn_detached(crate::platform::self_command().arg("--menu"));
    }
}
