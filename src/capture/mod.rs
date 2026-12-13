#[cfg(unix)]
pub type NativeFd = std::os::unix::io::RawFd;
#[cfg(not(unix))]
pub type NativeFd = i32;

#[cfg(target_os = "linux")]
pub mod wayland;
#[cfg(target_os = "linux")]
pub mod wayland_stream;
#[cfg(target_os = "linux")]
pub mod x11;
#[cfg(target_os = "windows")]
pub mod windows;

#[derive(Debug, Clone)]
pub enum Frame {
    /// Zero-copy DMA-BUF file descriptor. Used by Wayland/PipeWire on Linux.
    DmaBuf {
        width: u32,
        height: u32,
        format: u32,
        modifier: u64,
        fd: NativeFd,
        stride: u32,
        offset: u32,
    },
    /// Raw memory buffer. Used by X11, Windows fallback, and mock capture.
    Raw {
        width: u32,
        height: u32,
        stride: u32,
        data: std::sync::Arc<Vec<u8>>,
    },
    /// Zero-copy DirectX 11 Texture handle. Used by Windows DXGI capture.
    #[cfg(target_os = "windows")]
    D3D11Texture {
        handle: usize,
        width: u32,
        height: u32,
    },
}

pub trait FrameSource: Send {
    fn next_frame(&mut self) -> Result<Frame, Box<dyn std::error::Error + Send + Sync>>;
    fn next_frame_timeout(&mut self, _timeout: std::time::Duration) -> Result<Frame, Box<dyn std::error::Error + Send + Sync>> {
        self.next_frame()
    }
    /// Pauses or resumes a source that produces frames on its own. Sources
    /// that capture only when asked need nothing: not calling next_frame
    /// is enough.
    fn set_active(&mut self, _active: bool) {}
}

/// A source waited and no frame came. Not a failure: a screencast sends
/// nothing while the screen does not change.
#[derive(Debug)]
pub struct NoFrameYet;

impl std::fmt::Display for NoFrameYet {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("no new frame yet")
    }
}

impl std::error::Error for NoFrameYet {}

/// Whether a capture error only means that no frame came in time.
pub fn is_no_frame_yet(e: &(dyn std::error::Error + Send + Sync + 'static)) -> bool {
    e.is::<NoFrameYet>()
}

pub mod mock;
pub mod audio;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_a_timeout_is_told_apart_from_a_failure() {
        let waited: Box<dyn std::error::Error + Send + Sync> = Box::new(NoFrameYet);
        let failed: Box<dyn std::error::Error + Send + Sync> = "stream disconnected".into();
        assert!(is_no_frame_yet(waited.as_ref()), "a timeout was reported as a failure");
        assert!(!is_no_frame_yet(failed.as_ref()), "a failure was reported as a timeout");
    }

    /// A static screen produces no frames, which looked like a dropped
    /// stream: after 600 ms the Wayland source opened a second screencast.
    #[test]
    fn test_wayland_timeout_does_not_reconnect() {
        let src = include_str!("wayland.rs");
        let start = src.find("fn next_frame_timeout(").expect("next_frame_timeout");
        let f = &src[start..start + src[start..].find("\n    }\n").unwrap()];
        let timeout = f.find("RecvTimeoutError::Timeout").expect("next_frame_timeout does not tell a timeout from a disconnect");
        let reconnect = f.find("try_reconnect").expect("try_reconnect");
        assert!(timeout < reconnect && f[timeout..reconnect].contains("NoFrameYet"), "a timeout reconnects instead of reporting NoFrameYet");
    }
}
