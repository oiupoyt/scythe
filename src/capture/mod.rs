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

pub mod mock;
pub mod audio;
