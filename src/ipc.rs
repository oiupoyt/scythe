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
    ToggleAudio,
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
    let runtime_dir = std::env::var("XDG_RUNTIME_DIR")
        .unwrap_or_else(|_| format!("/run/user/{}", unsafe { libc::getuid() }));
    format!("{}/scythe.sock", runtime_dir)
}

#[cfg(unix)]
pub fn get_legacy_socket_path() -> String {
    let runtime_dir = std::env::var("XDG_RUNTIME_DIR")
        .unwrap_or_else(|_| format!("/run/user/{}", unsafe { libc::getuid() }));
    format!("{}/vrec.sock", runtime_dir)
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
    let legacy = std::env::temp_dir().join("vrec-ipc.port");
    if let Ok(content) = std::fs::read_to_string(legacy)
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

pub fn send_command(cmd: Command) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    use std::io::Write;
    use std::time::Duration;

    let payload = serde_json::to_vec(&cmd)?;
    let len_buf = (payload.len() as u32).to_le_bytes();

    let mut last_err = None;
    for attempt in 0..3 {
        if attempt > 0 {
            std::thread::sleep(Duration::from_millis(60));
        }

        #[cfg(unix)]
        {
            use std::os::unix::net::UnixStream;
            let socket_path = get_socket_path();
            let connect_res = UnixStream::connect(&socket_path)
                .or_else(|_| UnixStream::connect(get_legacy_socket_path()));
            match connect_res {
                Ok(mut stream) => {
                    let _ = stream.set_write_timeout(Some(Duration::from_millis(1000)));
                    let _ = stream.set_read_timeout(Some(Duration::from_millis(1000)));
                    if stream.write_all(&len_buf).is_ok() && stream.write_all(&payload).is_ok() {
                        return Ok(());
                    }
                }
                Err(e) => {
                    last_err = Some(Box::new(e) as Box<dyn std::error::Error + Send + Sync>);
                }
            }
        }

        #[cfg(windows)]
        {
            use std::net::{SocketAddr, TcpStream};
            let candidate_ports = get_candidate_ipc_ports();
            for &port in &candidate_ports {
                if let Ok(addr) = format!("127.0.0.1:{}", port).parse::<SocketAddr>()
                    && let Ok(mut stream) = TcpStream::connect_timeout(&addr, Duration::from_millis(150)) {
                        let _ = stream.set_write_timeout(Some(Duration::from_millis(600)));
                        let _ = stream.set_read_timeout(Some(Duration::from_millis(600)));
                        if stream.write_all(&len_buf).is_ok() && stream.write_all(&payload).is_ok() {
                            return Ok(());
                        }
                }
            }
            last_err = Some("Could not connect to daemon on any TCP IPC port".into());
        }
    }

    Err(last_err.unwrap_or_else(|| "Failed to communicate with scythe-daemon".into()))
}

#[cfg(windows)]
pub fn query_status_port(port: u16) -> Result<DaemonStatus, Box<dyn std::error::Error + Send + Sync>> {
    use std::io::Write;
    use std::time::Duration;
    use std::net::{SocketAddr, TcpStream};

    let payload = serde_json::to_vec(&Command::GetStatus)?;
    let len_buf = (payload.len() as u32).to_le_bytes();

    let addr: SocketAddr = format!("127.0.0.1:{}", port).parse()?;
    let mut stream = TcpStream::connect_timeout(&addr, Duration::from_millis(200))?;
    let _ = stream.set_write_timeout(Some(Duration::from_millis(500)));
    let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));

    stream.write_all(&len_buf)?;
    stream.write_all(&payload)?;

    let resp_payload = read_frame(&mut stream)?;
    let status = serde_json::from_slice::<DaemonStatus>(&resp_payload)?;
    Ok(status)
}

pub fn query_status() -> Result<DaemonStatus, Box<dyn std::error::Error + Send + Sync>> {
    use std::io::Write;
    use std::time::Duration;

    let payload = serde_json::to_vec(&Command::GetStatus)?;
    let len_buf = (payload.len() as u32).to_le_bytes();

    let mut last_err = None;
    for attempt in 0..3 {
        if attempt > 0 {
            std::thread::sleep(Duration::from_millis(60));
        }

        #[cfg(unix)]
        let stream_res = {
            use std::os::unix::net::UnixStream;
            let socket_path = get_socket_path();
            UnixStream::connect(&socket_path)
                .or_else(|_| UnixStream::connect(get_legacy_socket_path()))
        };

        #[cfg(windows)]
        let stream_res = {
            use std::net::{SocketAddr, TcpStream};
            let candidate_ports = get_candidate_ipc_ports();
            let mut conn = None;
            for &port in &candidate_ports {
                if let Ok(addr) = format!("127.0.0.1:{}", port).parse::<SocketAddr>()
                    && let Ok(stream) = TcpStream::connect_timeout(&addr, Duration::from_millis(150)) {
                        conn = Some(stream);
                        break;
                }
            }
            conn.ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotConnected, "No active daemon port reachable"))
        };

        match stream_res {
            Ok(mut stream) => {
                let _ = stream.set_write_timeout(Some(Duration::from_millis(600)));
                let _ = stream.set_read_timeout(Some(Duration::from_millis(600)));

                if stream.write_all(&len_buf).is_err() || stream.write_all(&payload).is_err() {
                    continue;
                }

                let resp_payload = match read_frame(&mut stream) {
                    Ok(p) => p,
                    Err(_) => continue,
                };
                if let Ok(status) = serde_json::from_slice::<DaemonStatus>(&resp_payload) {
                    return Ok(status);
                }
            }
            Err(e) => {
                last_err = Some(Box::new(e) as Box<dyn std::error::Error + Send + Sync>);
            }
        }
    }

    Err(last_err.unwrap_or_else(|| "Failed to query status from scythe-daemon".into()))
}

pub fn get_overlay_pid_path() -> std::path::PathBuf {
    #[cfg(unix)]
    {
        let runtime_dir = std::env::var("XDG_RUNTIME_DIR")
            .unwrap_or_else(|_| format!("/run/user/{}", unsafe { libc::getuid() }));
        std::path::PathBuf::from(runtime_dir).join("scythe-overlay.pid")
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
        let runtime_dir = std::env::var("XDG_RUNTIME_DIR")
            .unwrap_or_else(|_| format!("/run/user/{}", unsafe { libc::getuid() }));
        std::path::PathBuf::from(runtime_dir).join("scythe-toast.pid")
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
pub fn write_frame(_stream: &mut impl std::io::Write, _payload: &[u8]) -> std::io::Result<()> {
    Ok(())
}

/// Where the socket and pid files live: $XDG_RUNTIME_DIR, else /run/user/<uid>.
#[cfg(unix)]
pub fn runtime_dir_from(_xdg: Option<String>, _uid: u32) -> std::path::PathBuf {
    std::path::PathBuf::new()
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
        };
        let status_json = serde_json::to_string(&status).unwrap();
        let parsed_status: DaemonStatus = serde_json::from_str(&status_json).unwrap();
        assert!(parsed_status.is_streaming);
        assert_eq!(parsed_status.streaming_duration_sec, 120);
    }
}
