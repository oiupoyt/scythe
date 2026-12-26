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
    StartRecording,
    StopRecording,
    ToggleRecording,
    StartStreaming,
    StopStreaming,
    ToggleStreaming,
    CycleAudioMode,
    ToggleCursor,
    ReloadConfig,
    PowerStateChanged(bool),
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
    runtime_dir_from(std::env::var("XDG_RUNTIME_DIR").ok(), unsafe { libc::getuid() })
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
        };
        let status_json = serde_json::to_string(&status).unwrap();
        let parsed_status: DaemonStatus = serde_json::from_str(&status_json).unwrap();
        assert!(parsed_status.is_streaming);
        assert_eq!(parsed_status.streaming_duration_sec, 120);
        assert_eq!(parsed_status.capturing, "eDP-1");
        let old: DaemonStatus = serde_json::from_str(r#"{"is_recording": false, "recording_duration_sec": 0, "is_replay_active": false, "audio_muted": false}"#).unwrap();
        assert_eq!(old.capturing, "", "a daemon from before says nothing about it");
    }
}
