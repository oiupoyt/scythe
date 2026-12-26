use std::time::Duration;
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToastIcon {
    Info,
    Record,
    Save,
    Replay,
    Cursor,
    Screenshot,
    Error,
}

impl ToastIcon {
    pub fn from_name(name: &str) -> Self {
        match name.to_lowercase().as_str() {
            "replay" | "save_replay" => ToastIcon::Replay,
            "record" | "recording" | "start" => ToastIcon::Record,
            "save" | "saved" | "stop" => ToastIcon::Save,
            "cursor" => ToastIcon::Cursor,
            "screenshot" => ToastIcon::Screenshot,
            "error" => ToastIcon::Error,
            _ => ToastIcon::Info,
        }
    }
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub enum Command {
    SaveReplay,
    /// Saves the last seconds only.
    SaveReplayLast(u32),
    /// Turns replay on or off, for good.
    SetReplay(bool),
    StartRecording,
    StopRecording,
    ToggleRecording,
    PauseRecording,
    ResumeRecording,
    TogglePause,
    StartStreaming,
    StopStreaming,
    ToggleStreaming,
    CycleAudioMode,
    ToggleCursor,
    ReloadConfig,
    PowerStateChanged(bool),
    /// Saves what the screen shows now to this file.
    Screenshot(String),
    StopDaemon,
    ShowOverlay,
    GetStatus,
}

#[derive(Serialize, Deserialize, Debug, Clone, Default)]
pub struct DaemonStatus {
    pub is_recording: bool,
    pub recording_duration_sec: u64,
    pub is_replay_active: bool,
    pub audio_muted: bool,
    #[serde(default = "default_audio_mode_str")]
    pub audio_mode: String,
    #[serde(default = "default_true")]
    pub show_cursor: bool,
    #[serde(default = "default_mic_volume")]
    pub mic_volume: f32,
    #[serde(default = "default_system_volume")]
    pub system_volume: f32,
    #[serde(default)]
    pub mic_level_peak: f32,
    #[serde(default)]
    pub system_level_peak: f32,
    #[serde(default)]
    pub is_streaming: bool,
    #[serde(default)]
    pub streaming_duration_sec: u64,
    /// What is captured, for people: "eDP-1", "Firefox", "Region 800x600".
    #[serde(default)]
    pub capturing: String,
    /// The recording is paused; its duration stands still.
    #[serde(default)]
    pub is_paused: bool,
    /// How many seconds a saved replay would hold now.
    #[serde(default)]
    pub replay_buffered_sec: u32,
    /// Why the recorder cannot record. None if it can.
    #[serde(default)]
    pub problem: Option<String>,
    /// Hotkeys that do not work as set.
    #[serde(default)]
    pub hotkey_problems: Vec<HotkeyProblem>,
    /// Why controllers do not work, if they should.
    #[serde(default)]
    pub controller_problem: Option<String>,
}

/// A hotkey that could not be bound.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct HotkeyProblem {
    /// What the hotkey is for, as Settings calls it.
    pub action: String,
    /// The keys, as written in the config.
    pub hotkey: String,
    pub reason: String,
}

fn default_true() -> bool {
    true
}

fn default_mic_volume() -> f32 {
    0.60
}

fn default_system_volume() -> f32 {
    1.00
}

fn default_audio_mode_str() -> String {
    "system".to_string()
}

#[cfg(unix)]
pub fn get_socket_path() -> String {
    runtime_dir().join("scythe.sock").to_string_lossy().to_string()
}

#[cfg(windows)]
pub fn get_ipc_port_path() -> std::path::PathBuf {
    std::env::temp_dir().join("scythe-ipc.port")
}

#[cfg(windows)]
pub fn read_active_ipc_port() -> u16 {
    if let Ok(content) = std::fs::read_to_string(get_ipc_port_path())
        && let Ok(port) = content.trim().parse::<u16>() {
            return port;
    }
    42069
}

#[cfg(windows)]
pub fn get_candidate_ipc_ports() -> Vec<u16> {
    let active_port = read_active_ipc_port();
    let mut ports = vec![active_port];
    for p in [42069, 42070, 42071, 42072] {
        if !ports.contains(&p) {
            ports.push(p);
        }
    }
    ports
}

pub fn is_daemon_running() -> bool {
    query_status().is_ok()
}

/// How a command went. The text says why it failed.
pub type Reply = Result<(), String>;

#[cfg(unix)]
type Connection = std::os::unix::net::UnixStream;
#[cfg(windows)]
type Connection = std::net::TcpStream;

type IpcResult<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

/// How long a command may take. The daemon gives up first.
const COMMAND_LIMIT: Duration = Duration::from_secs(310);
const STATUS_LIMIT: Duration = Duration::from_millis(600);
/// A daemon that is being replaced is away for a moment.
const ATTEMPTS: u32 = 3;
const RETRY_AFTER: Duration = Duration::from_millis(60);

#[cfg(unix)]
fn connect() -> std::io::Result<Connection> {
    Connection::connect(get_socket_path())
}

#[cfg(windows)]
fn connect() -> std::io::Result<Connection> {
    get_candidate_ipc_ports()
        .iter()
        .find_map(|&port| connect_to(port).ok())
        .ok_or_else(|| std::io::ErrorKind::NotConnected.into())
}

#[cfg(windows)]
fn connect_to(port: u16) -> std::io::Result<Connection> {
    Connection::connect_timeout(&([127, 0, 0, 1], port).into(), Duration::from_millis(150))
}

/// Sends a command. The answer is read separately, so a command that was
/// taken is never sent twice.
fn send(connection: &mut Connection, command: &Command, answer_limit: Duration) -> std::io::Result<()> {
    connection.set_write_timeout(Some(Duration::from_secs(1)))?;
    connection.set_read_timeout(Some(answer_limit))?;
    write_frame(connection, &serde_json::to_vec(command)?)
}

/// A command the daemon has been given.
pub struct Pending {
    connection: Connection,
    /// The daemon ends without an answer, as asked.
    stops_daemon: bool,
}

/// Gives the daemon a command, without waiting until it is carried out.
pub fn start_command(command: Command) -> IpcResult<Pending> {
    for attempt in 0..ATTEMPTS {
        if attempt > 0 {
            std::thread::sleep(RETRY_AFTER);
        }
        if let Ok(mut connection) = connect()
            && send(&mut connection, &command, COMMAND_LIMIT).is_ok()
        {
            return Ok(Pending { connection, stops_daemon: command == Command::StopDaemon });
        }
    }
    Err("the recorder is not running".into())
}

impl Pending {
    /// Waits until the command has been carried out.
    pub fn wait(mut self) -> IpcResult<()> {
        match read_reply(&mut self.connection) {
            Some(reply) => reply.map_err(Into::into),
            None if self.stops_daemon => Ok(()),
            // Daemons from before there were answers just close the
            // connection. One that is gone did not do what it was asked.
            None => query_status().map(|_| ()).map_err(|_| "the recorder has stopped".into()),
        }
    }
}

/// Has the daemon carry out a command and waits until it has.
pub fn send_command(command: Command) -> IpcResult<()> {
    start_command(command)?.wait()
}

/// The answer to a command. None if the connection was closed without one.
fn read_reply(connection: &mut impl std::io::Read) -> Option<Reply> {
    match read_frame(connection) {
        Ok(answer) => Some(serde_json::from_slice(&answer).unwrap_or(Ok(()))),
        Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {
            Some(Err("the recorder did not answer in time".to_string()))
        }
        Err(_) => None,
    }
}

fn ask_status(mut connection: Connection) -> IpcResult<DaemonStatus> {
    send(&mut connection, &Command::GetStatus, STATUS_LIMIT)?;
    Ok(serde_json::from_slice(&read_frame(&mut connection)?)?)
}

/// The status of a daemon on one particular port.
#[cfg(windows)]
pub fn query_status_port(port: u16) -> IpcResult<DaemonStatus> {
    ask_status(connect_to(port)?)
}

pub fn query_status() -> IpcResult<DaemonStatus> {
    let mut result = connect().map_err(Into::into).and_then(ask_status);
    for _ in 1..ATTEMPTS {
        if result.is_ok() {
            break;
        }
        std::thread::sleep(RETRY_AFTER);
        result = connect().map_err(Into::into).and_then(ask_status);
    }
    result
}

/// What the overlay is asked to do. It listens on a socket of its own, so a
/// hotkey reaches it without starting a process.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub enum OverlayMessage {
    Toggle,
    Show,
    Hide,
    /// Ends the overlay's process.
    Quit,
    Toast { title: String, text: String, icon: ToastIcon },
}

/// How long an overlay that had to be started may take until it listens.
#[cfg(unix)]
const OVERLAY_START_LIMIT: Duration = Duration::from_secs(5);

#[cfg(unix)]
pub fn get_overlay_socket_path() -> std::path::PathBuf {
    runtime_dir().join("scythe-overlay.sock")
}

/// Gives the overlay a message: one length-prefixed JSON frame, without an
/// answer. Starts the overlay if it is not running.
#[cfg(unix)]
pub fn send_overlay_message(message: &OverlayMessage) -> IpcResult<()> {
    let start = || crate::platform::spawn_detached(crate::platform::self_command().arg("overlay"));
    send_overlay_message_to(&get_overlay_socket_path(), message, start, OVERLAY_START_LIMIT)
}

#[cfg(unix)]
fn send_overlay_message_to(path: &std::path::Path, message: &OverlayMessage, start: impl FnOnce(), limit: Duration) -> IpcResult<()> {
    let mut connected = Connection::connect(path);
    if connected.is_err() {
        // Nothing to hide or end.
        if matches!(message, OverlayMessage::Hide | OverlayMessage::Quit) {
            return Ok(());
        }
        start();
        let deadline = std::time::Instant::now() + limit;
        while connected.is_err() && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
            connected = Connection::connect(path);
        }
    }
    let mut connection = connected.map_err(|_| "the overlay did not start")?;
    connection.set_write_timeout(Some(Duration::from_secs(1)))?;
    write_frame(&mut connection, &serde_json::to_vec(message)?)?;
    Ok(())
}

pub fn get_overlay_pid_path() -> std::path::PathBuf {
    #[cfg(unix)]
    {
        runtime_dir().join("scythe-overlay.pid")
    }
    #[cfg(not(unix))]
    {
        std::env::temp_dir().join("scythe-overlay.pid")
    }
}

pub fn clean_overlay_pid() {
    let _ = std::fs::remove_file(get_overlay_pid_path());
}

pub fn get_toast_pid_path() -> std::path::PathBuf {
    #[cfg(unix)]
    {
        runtime_dir().join("scythe-toast.pid")
    }
    #[cfg(not(unix))]
    {
        std::env::temp_dir().join("scythe-toast.pid")
    }
}

pub fn clean_toast_pid() {
    let _ = std::fs::remove_file(get_toast_pid_path());
}

/// Writes one length-prefixed (u32 little-endian) IPC frame.
pub fn write_frame(stream: &mut impl std::io::Write, payload: &[u8]) -> std::io::Result<()> {
    if payload.len() > MAX_FRAME_LEN {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("IPC frame of {} bytes exceeds the {} byte limit", payload.len(), MAX_FRAME_LEN),
        ));
    }
    stream.write_all(&(payload.len() as u32).to_le_bytes())?;
    stream.write_all(payload)
}

/// Where the socket and pid files live: $XDG_RUNTIME_DIR, else /run/user/<uid>.
#[cfg(unix)]
pub fn runtime_dir_from(xdg: Option<String>, uid: u32) -> std::path::PathBuf {
    match xdg.filter(|dir| !dir.is_empty()) {
        Some(dir) => std::path::PathBuf::from(dir),
        None => std::path::PathBuf::from(format!("/run/user/{}", uid)),
    }
}

#[cfg(unix)]
pub fn runtime_dir() -> std::path::PathBuf {
    let uid = unsafe { libc::getuid() };
    let dir = runtime_dir_from(std::env::var("XDG_RUNTIME_DIR").ok(), uid);
    // Systems without systemd or elogind have neither.
    if dir.is_dir() { dir } else { private_dir(&std::env::temp_dir(), uid).unwrap_or(dir) }
}

/// A folder in `base` that only this user can use. None if someone else has
/// taken its name.
#[cfg(unix)]
fn private_dir(base: &std::path::Path, uid: u32) -> Option<std::path::PathBuf> {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt};
    let dir = base.join(format!("scythe-{}", uid));
    let _ = std::fs::DirBuilder::new().mode(0o700).create(&dir);
    let found = std::fs::symlink_metadata(&dir).ok()?;
    (found.is_dir() && found.uid() == uid && found.mode() & 0o077 == 0).then_some(dir)
}

/// Largest IPC message accepted, in bytes. Commands and status replies are
/// a few hundred bytes of JSON.
pub const MAX_FRAME_LEN: usize = 64 * 1024;

/// Reads one length-prefixed (u32 little-endian) IPC frame.
pub fn read_frame(stream: &mut impl std::io::Read) -> std::io::Result<Vec<u8>> {
    let mut len_buf = [0u8; 4];
    stream.read_exact(&mut len_buf)?;
    let len = u32::from_le_bytes(len_buf) as usize;
    // Check before allocating: the length comes from the peer.
    if len > MAX_FRAME_LEN {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("IPC frame of {} bytes exceeds the {} byte limit", len, MAX_FRAME_LEN),
        ));
    }
    let mut payload = vec![0u8; len];
    stream.read_exact(&mut payload)?;
    Ok(payload)
}

#[cfg(test)]
mod tests {

    /// A peer that sends a huge length prefix must not make the daemon
    /// allocate it. "GET " from an HTTP client parses as ~542 MB, and with
    /// panic=abort a failed allocation kills the daemon and the replay.
    #[test]
    fn test_oversized_length_prefix_is_rejected_without_allocating() {
        let mut wire = Vec::new();
        wire.extend_from_slice(&u32::MAX.to_le_bytes());
        wire.extend_from_slice(b"{}");
        let mut r = std::io::Cursor::new(wire);
        let err = read_frame(&mut r).expect_err("accepted a 4 GiB frame");
        assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);
    }

    #[test]
    fn test_http_request_is_rejected() {
        let mut r = std::io::Cursor::new(b"GET / HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n".to_vec());
        assert!(read_frame(&mut r).is_err());
    }

    #[test]
    fn test_normal_frame_round_trips() {
        let body = br#"{"GetStatus":null}"#;
        let mut wire = (body.len() as u32).to_le_bytes().to_vec();
        wire.extend_from_slice(body);
        let mut r = std::io::Cursor::new(wire);
        assert_eq!(read_frame(&mut r).unwrap(), body.to_vec());
    }

    #[test]
    fn test_frame_at_the_cap_is_accepted() {
        let body = vec![b' '; MAX_FRAME_LEN];
        let mut wire = (body.len() as u32).to_le_bytes().to_vec();
        wire.extend_from_slice(&body);
        assert!(read_frame(&mut std::io::Cursor::new(wire)).is_ok());
    }
    use super::*;

    #[test]
    fn test_written_frame_reads_back() {
        let body = br#""GetStatus""#;
        let mut wire = Vec::new();
        write_frame(&mut wire, body).unwrap();
        assert_eq!(&wire[..4], &(body.len() as u32).to_le_bytes());
        assert_eq!(read_frame(&mut std::io::Cursor::new(wire)).unwrap(), body.to_vec());
    }

    #[test]
    fn test_oversized_frame_is_not_written() {
        let body = vec![b'x'; MAX_FRAME_LEN + 1];
        let mut wire = Vec::new();
        assert!(write_frame(&mut wire, &body).is_err());
        assert!(wire.is_empty(), "wrote part of a frame it refused");
    }

    #[cfg(unix)]
    #[test]
    fn test_runtime_dir_prefers_xdg_and_falls_back_to_run_user() {
        assert_eq!(runtime_dir_from(Some("/tmp/rt".into()), 1000), std::path::PathBuf::from("/tmp/rt"));
        assert_eq!(runtime_dir_from(None, 1000), std::path::PathBuf::from("/run/user/1000"));
    }

    /// Without XDG_RUNTIME_DIR and /run/user the daemon could not open its
    /// socket at all.
    #[cfg(unix)]
    #[test]
    fn test_the_fallback_folder_is_private() {
        use std::os::unix::fs::PermissionsExt;
        let base = std::env::temp_dir().join(format!("scythe-rt-{}", std::process::id()));
        std::fs::create_dir_all(&base).unwrap();
        let uid = unsafe { libc::getuid() };
        let made = private_dir(&base, uid);
        let again = private_dir(&base, uid);
        let open = made.clone().unwrap();
        std::fs::set_permissions(&open, std::fs::Permissions::from_mode(0o777)).unwrap();
        let shared = private_dir(&base, uid);
        std::fs::remove_dir_all(&base).unwrap();
        assert_eq!(made, again);
        assert!(made.is_some());
        assert_eq!(shared, None, "used a folder that others can write to");
    }

    fn reply_to(wire: &[u8]) -> Option<Reply> {
        read_reply(&mut std::io::Cursor::new(wire.to_vec()))
    }

    #[test]
    fn test_a_failed_command_says_why() {
        let mut wire = Vec::new();
        let sent: Reply = Err("the disk is full".into());
        write_frame(&mut wire, &serde_json::to_vec(&sent).unwrap()).unwrap();
        assert_eq!(reply_to(&wire), Some(sent));
    }

    #[test]
    fn test_a_closed_connection_is_not_an_answer() {
        assert_eq!(reply_to(b""), None);
    }


    /// An empty XDG_RUNTIME_DIR used to give /scythe.sock, which fails to
    /// bind. Joining onto an empty path gives a path relative to the working
    /// directory instead, and a client started elsewhere then misses the
    /// socket and starts a second daemon.
    #[cfg(unix)]
    #[test]
    fn test_empty_runtime_dir_counts_as_unset() {
        assert_eq!(runtime_dir_from(Some(String::new()), 1000), std::path::PathBuf::from("/run/user/1000"));
    }

    #[test]
    fn test_ipc_command_and_status_serde() {
        let cmd = Command::ToggleStreaming;
        let json = serde_json::to_string(&cmd).unwrap();
        let parsed: Command = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed, Command::ToggleStreaming);

        let status = DaemonStatus {
            is_recording: true,
            recording_duration_sec: 42,
            is_replay_active: true,
            audio_muted: false,
            audio_mode: "system".to_string(),
            show_cursor: true,
            mic_volume: 0.6,
            system_volume: 1.0,
            mic_level_peak: 0.2,
            system_level_peak: 0.8,
            is_streaming: true,
            streaming_duration_sec: 120,
            capturing: "eDP-1".to_string(),
            problem: Some("no desktop".to_string()),
            ..DaemonStatus::default()
        };
        let status_json = serde_json::to_string(&status).unwrap();
        let parsed_status: DaemonStatus = serde_json::from_str(&status_json).unwrap();
        assert!(parsed_status.is_streaming);
        assert_eq!(parsed_status.streaming_duration_sec, 120);
        assert_eq!(parsed_status.capturing, "eDP-1");
        let old: DaemonStatus = serde_json::from_str(r#"{"is_recording": false, "recording_duration_sec": 0, "is_replay_active": false, "audio_muted": false}"#).unwrap();
        assert_eq!(old.capturing, "", "a daemon from before says nothing about it");
    }

    /// The overlay is written against this format.
    #[test]
    fn test_overlay_messages_have_a_fixed_form() {
        let json = |message: &OverlayMessage| serde_json::to_string(message).unwrap();
        assert_eq!(json(&OverlayMessage::Toggle), r#""Toggle""#);
        let toast = OverlayMessage::Toast { title: "REPLAY".into(), text: "Saved".into(), icon: ToastIcon::Save };
        assert_eq!(json(&toast), r#"{"Toast":{"title":"REPLAY","text":"Saved","icon":"Save"}}"#);
    }

    #[cfg(unix)]
    mod overlay_socket {
        use super::*;
        use std::cell::Cell;
        use std::os::unix::net::UnixListener;
        use std::path::{Path, PathBuf};

        fn socket(name: &str) -> PathBuf {
            let path = std::env::temp_dir().join(format!("scythe-{}-{}.sock", name, std::process::id()));
            let _ = std::fs::remove_file(&path);
            path
        }

        fn first_message(listener: UnixListener) -> OverlayMessage {
            let (mut connection, _) = listener.accept().unwrap();
            serde_json::from_slice(&read_frame(&mut connection).unwrap()).unwrap()
        }

        /// Sends with an overlay that listens as soon as it is started.
        /// Returns what it got.
        fn send_to_an_overlay_started_late(path: &Path) -> Option<OverlayMessage> {
            let (got, messages) = std::sync::mpsc::channel();
            let start = || {
                let path = path.to_path_buf();
                std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_millis(150));
                    let _ = std::fs::remove_file(&path);
                    let _ = got.send(first_message(UnixListener::bind(&path).unwrap()));
                });
            };
            send_overlay_message_to(path, &OverlayMessage::Toggle, start, Duration::from_secs(10)).unwrap();
            messages.recv_timeout(Duration::from_secs(5)).ok()
        }

        #[test]
        fn test_a_running_overlay_gets_the_message() {
            let path = socket("running");
            let listener = UnixListener::bind(&path).unwrap();
            let overlay = std::thread::spawn(move || {
                listener.set_nonblocking(true).unwrap();
                for _ in 0..200 {
                    if let Ok((mut connection, _)) = listener.accept() {
                        connection.set_nonblocking(false).unwrap();
                        return serde_json::from_slice::<OverlayMessage>(&read_frame(&mut connection).unwrap()).ok();
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
                None
            });
            let sent = send_overlay_message_to(&path, &OverlayMessage::Show, || panic!("started a second overlay"), Duration::ZERO);
            let got = overlay.join().unwrap();
            let _ = std::fs::remove_file(&path);
            assert!(sent.is_ok());
            assert_eq!(got, Some(OverlayMessage::Show));
        }

        #[test]
        fn test_a_message_starts_an_overlay_that_is_not_running() {
            let path = socket("absent");
            let got = send_to_an_overlay_started_late(&path);
            let _ = std::fs::remove_file(&path);
            assert_eq!(got, Some(OverlayMessage::Toggle));
        }

        /// An overlay that crashed leaves its socket file behind.
        #[test]
        fn test_a_socket_nobody_listens_on_counts_as_not_running() {
            let path = socket("stale");
            drop(UnixListener::bind(&path).unwrap());
            assert!(path.exists());
            let got = send_to_an_overlay_started_late(&path);
            let _ = std::fs::remove_file(&path);
            assert_eq!(got, Some(OverlayMessage::Toggle));
        }

        #[test]
        fn test_nothing_is_started_only_to_be_hidden() {
            let path = socket("hide");
            for message in [OverlayMessage::Hide, OverlayMessage::Quit] {
                let sent = send_overlay_message_to(&path, &message, || panic!("started an overlay for {:?}", message), Duration::ZERO);
                assert!(sent.is_ok(), "{:?} without an overlay is an error", message);
            }
        }

        #[test]
        fn test_an_overlay_that_does_not_come_up_is_an_error() {
            let started = Cell::new(0);
            let limit = Duration::from_millis(80);
            let sent = send_overlay_message_to(&socket("broken"), &OverlayMessage::Toggle, || started.set(started.get() + 1), limit);
            assert!(sent.is_err(), "a message nobody got was reported as sent");
            assert_eq!(started.get(), 1);
        }
    }
}
