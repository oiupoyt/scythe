//! Where frames and sound come from.

#[cfg(target_os = "linux")]
mod share_token;
#[cfg(target_os = "linux")]
pub mod wayland;
#[cfg(target_os = "linux")]
pub mod wayland_stream;
#[cfg(target_os = "linux")]
pub mod x11;
#[cfg(target_os = "windows")]
pub mod windows;
pub mod target;

pub type Error = Box<dyn std::error::Error + Send + Sync>;

/// A captured picture. Pixels are BGRA.
#[derive(Debug, Clone)]
pub enum Frame {
    /// A buffer on the GPU, from PipeWire.
    #[cfg(target_os = "linux")]
    DmaBuf(DmaBuf),
    /// Pixels in memory.
    Raw { width: u32, height: u32, stride: u32, data: std::sync::Arc<Vec<u8>> },
}

/// A buffer on the GPU that holds a picture.
#[cfg(target_os = "linux")]
#[derive(Debug, Clone)]
pub struct DmaBuf {
    pub width: u32,
    pub height: u32,
    /// The DRM pixel format.
    pub format: u32,
    pub modifier: u64,
    pub fd: std::sync::Arc<std::os::fd::OwnedFd>,
    pub stride: u32,
    pub offset: u32,
}

#[cfg(target_os = "linux")]
impl DmaBuf {
    /// Bytes from the start of the buffer to the end of the picture.
    pub fn len(&self) -> usize {
        self.offset as usize + self.stride as usize * self.height as usize
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

pub trait FrameSource: Send {
    fn next_frame(&mut self) -> Result<Frame, Error>;
    fn next_frame_timeout(&mut self, _timeout: std::time::Duration) -> Result<Frame, Error> {
        self.next_frame()
    }
    /// Pauses or resumes a source that produces frames on its own. Sources
    /// that capture only when asked need nothing: not calling next_frame
    /// is enough.
    fn set_active(&mut self, _active: bool) {}
    /// What this source shows. A whole screen, unless it says otherwise.
    fn capturing(&self) -> target::Capturing {
        target::Capturing::default()
    }
    /// The size of the frames, if it is known before the first one.
    fn size(&self) -> Option<(u32, u32)> {
        None
    }
    /// Opens a screen that was lost again, though it may need a dialog.
    fn reopen(&mut self) {}
}

/// Puts a frame into a queue. If it is full the oldest one goes: a screen that
/// stops changing sends nothing after its last frame.
pub fn offer(queue: &crossbeam_channel::Sender<Frame>, taker: &crossbeam_channel::Receiver<Frame>, frame: Frame) {
    let mut frame = frame;
    while let Err(crossbeam_channel::TrySendError::Full(back)) = queue.try_send(frame) {
        let _ = taker.try_recv();
        frame = back;
    }
}

/// The screens of this desktop, for the overlay's picker. Through X11, which
/// on Wayland is Xwayland where there is one. Empty where neither is there.
pub fn list_screens() -> Vec<target::Monitor> {
    #[cfg(target_os = "linux")]
    if let Ok(screens) = x11::list_screens() {
        return screens;
    }
    Vec::new()
}

/// The windows that can be captured one by one: on X11 only. On Wayland the
/// portal lets the user pick, and Xwayland sees only some of them.
pub fn list_windows() -> Vec<target::WindowInfo> {
    #[cfg(target_os = "linux")]
    if crate::session::current() == Some(crate::session::Session::X11)
        && let Ok(windows) = x11::list_windows()
    {
        return windows;
    }
    Vec::new()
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

    /// While the encoder opened, the queue filled up with the first pictures
    /// of a desktop that was still being drawn, and the finished one was
    /// dropped. Nothing moved after that, so recordings showed the
    /// unfinished desktop.
    #[test]
    fn test_the_newest_frame_is_the_one_that_is_kept() {
        let (queue, taker) = crossbeam_channel::bounded(2);
        for shade in 1..=5 {
            offer(&queue, &taker, Frame::Raw { width: 1, height: 1, stride: 4, data: std::sync::Arc::new(vec![shade; 4]) });
        }
        let shades: Vec<u8> = taker.try_iter().map(|frame| if let Frame::Raw { data, .. } = frame { data[0] } else { 0 }).collect();
        assert_eq!(shades, [4, 5]);
    }

    #[test]
    fn test_a_timeout_is_told_apart_from_a_failure() {
        let waited: Box<dyn std::error::Error + Send + Sync> = Box::new(NoFrameYet);
        let failed: Box<dyn std::error::Error + Send + Sync> = "stream disconnected".into();
        assert!(is_no_frame_yet(waited.as_ref()), "a timeout was reported as a failure");
        assert!(!is_no_frame_yet(failed.as_ref()), "a failure was reported as a timeout");
    }
}
