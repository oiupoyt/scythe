//! Choosing where frames come from, and the thread that fetches them.

use crate::capture::target::Target;
use crate::capture::{Frame, FrameSource, is_no_frame_yet};
use crate::config::ScytheConfig;
use crossbeam_channel::Sender;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// How long one wait for a frame lasts before the capture thread checks
/// again whether it should pause.
const CAPTURE_POLL: Duration = Duration::from_millis(100);

/// How long the daemon waits for the first frame at start-up. A static
/// screen can take a while to send one.
const FIRST_FRAME_WAIT: Duration = Duration::from_secs(3);

/// How often a paused capture thread checks whether to resume.
const CAPTURE_PAUSED_POLL: Duration = Duration::from_millis(20);

/// Opens the capture for this session. None if there is none that works.
pub(super) async fn open_source(config: &ScytheConfig) -> Option<Box<dyn FrameSource>> {
    if std::env::args().any(|arg| arg == "--mock") {
        println!("Initializing MOCK capture...");
        return Some(Box::new(crate::capture::mock::MockCapture::for_target(&Target::from_config(config))));
    }
    open_screen(config).await
}

#[cfg(target_os = "windows")]
async fn open_screen(_config: &ScytheConfig) -> Option<Box<dyn FrameSource>> {
    println!("Initializing Windows DXGI capture...");
    let capture = crate::capture::windows::WindowsCapture::new();
    capture.inspect_err(|e| eprintln!("DXGI capture failed: {}", e)).ok().map(|capture| Box::new(capture) as _)
}

#[cfg(target_os = "linux")]
async fn open_screen(config: &ScytheConfig) -> Option<Box<dyn FrameSource>> {
    let session = std::env::var("XDG_SESSION_TYPE").unwrap_or_else(|_| "x11".to_string());
    println!("Detected session type: {}", session);
    if session.eq_ignore_ascii_case("wayland") {
        return open_wayland(config).await;
    }
    println!("Initializing X11 capture...");
    let capture = crate::capture::x11::X11Capture::open(Target::from_config(config), config.fps, config.show_cursor);
    capture.inspect_err(|e| eprintln!("X11 capture failed: {}", e)).ok().map(|capture| Box::new(capture) as _)
}

#[cfg(not(any(target_os = "linux", target_os = "windows")))]
async fn open_screen(_config: &ScytheConfig) -> Option<Box<dyn FrameSource>> {
    None
}

#[cfg(target_os = "linux")]
async fn open_wayland(config: &ScytheConfig) -> Option<Box<dyn FrameSource>> {
    const ATTEMPTS: u32 = 5;
    for attempt in 1..=ATTEMPTS {
        println!("Initializing Wayland capture (cursor: {}, attempt {}/{})...", config.show_cursor, attempt, ATTEMPTS);
        let _ = std::process::Command::new("systemctl")
            .args(["--user", "start", "xdg-desktop-portal-hyprland"])
            .status();
        let target = Target::from_config(config);
        let error = match open_portal(config, &target).await {
            Ok(capture) => return Some(Box::new(capture)),
            Err(e) => e.to_string(),
        };
        eprintln!("Wayland capture attempt {} failed: {}", attempt, error);
        if !worth_retrying(&error) {
            eprintln!(
                "The ScreenCast portal rejected the request; retrying will not change that. \
                 Check the share picker configured for xdg-desktop-portal."
            );
            return None;
        }
        if attempt < ATTEMPTS {
            tokio::time::sleep(Duration::from_millis(600)).await;
        }
    }
    None
}

/// Asks the portal for what the config wants: a window, or a screen to show
/// whole or a region of.
#[cfg(target_os = "linux")]
async fn open_portal(config: &ScytheConfig, target: &Target) -> Result<crate::capture::wayland::WaylandCapture, crate::capture::Error> {
    use crate::capture::wayland::{PortalRequest, PortalSource, WaylandCapture};
    let source = if matches!(target, Target::Window { .. }) { PortalSource::Window } else { PortalSource::Monitor };
    let screen = config.capture_screen.trim().to_string();
    let request = PortalRequest { cursor: config.show_cursor, source, screen, restore_token: None };
    let capture = WaylandCapture::open(request).await?;
    Ok(match target {
        Target::Region(region) => capture.crop_to(*region),
        _ => capture,
    })
}

/// Whether a Wayland capture that failed to start may work a moment later.
///
/// Only a portal that is not on the session bus yet (the daemon raced the
/// portal at login) is transient. A request the portal rejected or the user
/// cancelled is rejected the same way on every attempt. The shared portal
/// service is never restarted: it serves every application in the session,
/// and bouncing it does not change how the backend answers a request.
#[cfg(any(target_os = "linux", test))]
fn worth_retrying(error: &str) -> bool {
    error.contains("ServiceUnknown") || error.contains("NameHasNoOwner")
}

/// The first frame, which decides the size to encode at. Black 1080p if none
/// comes.
pub(super) fn first_frame(source: &mut dyn FrameSource) -> Frame {
    let deadline = std::time::Instant::now() + FIRST_FRAME_WAIT;
    loop {
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        if let Ok(frame) = source.next_frame_timeout(left) {
            return frame;
        }
        // A screencast that had to be opened again says so before the limit.
        if left.is_zero() {
            break;
        }
    }
    let (width, height) = (1920u32, 1080u32);
    let pixels = [0, 0, 0, 255].repeat((width * height) as usize);
    Frame::Raw { data: Arc::new(pixels), width, height, stride: width * 4 }
}

pub(super) fn frame_size(frame: &Frame) -> (u32, u32) {
    match frame {
        Frame::Raw { width, height, .. } => (*width, *height),
        #[cfg(target_os = "linux")]
        Frame::DmaBuf(buffer) => (buffer.width, buffer.height),
    }
}

/// Fetches frames for as long as they are wanted.
struct CaptureLoop {
    source: Box<dyn FrameSource>,
    frames: Sender<Frame>,
    active: bool,
    errors: u32,
}

/// Starts the capture thread. While `wanted` is false it takes no frames and
/// the source is paused.
pub(super) fn spawn(source: Box<dyn FrameSource>, frames: Sender<Frame>, wanted: Arc<AtomicBool>) {
    let mut capture = CaptureLoop { source, frames, active: true, errors: 0 };
    std::thread::spawn(move || {
        loop {
            capture.step(wanted.load(Ordering::Relaxed));
        }
    });
}

impl CaptureLoop {
    /// Fetches one frame, or waits a moment. Never waits long: a static
    /// screen sends no frames, and a pause must still be noticed.
    fn step(&mut self, wanted: bool) {
        if wanted != self.active {
            self.source.set_active(wanted);
            self.active = wanted;
        }
        if !self.active {
            std::thread::sleep(CAPTURE_PAUSED_POLL);
            return;
        }
        match self.source.next_frame_timeout(CAPTURE_POLL) {
            Ok(frame) => {
                self.errors = 0;
                let _ = self.frames.try_send(frame);
            }
            Err(e) if is_no_frame_yet(e.as_ref()) => {}
            Err(e) => {
                self.errors += 1;
                if self.errors % 60 == 1 {
                    eprintln!("Capture transient error: {}", e);
                }
                std::thread::sleep(Duration::from_millis(16));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capture::NoFrameYet;
    use std::sync::Mutex;

    /// A static screen: it never has a frame.
    struct StaticScreen(Arc<Mutex<Vec<String>>>);

    impl FrameSource for StaticScreen {
        fn next_frame(&mut self) -> Result<Frame, Box<dyn std::error::Error + Send + Sync>> {
            panic!("waited without a limit");
        }

        fn next_frame_timeout(&mut self, limit: Duration) -> Result<Frame, Box<dyn std::error::Error + Send + Sync>> {
            self.0.lock().unwrap().push(format!("wait {}", limit <= Duration::from_millis(100)));
            Err(Box::new(NoFrameYet))
        }

        fn set_active(&mut self, active: bool) {
            self.0.lock().unwrap().push(format!("active {}", active));
        }
    }

    /// The capture thread blocked waiting for a frame that a static screen
    /// never sends, so it did not notice that it should pause.
    #[test]
    fn test_capture_pauses_and_resumes_on_a_static_screen() {
        let calls = Arc::new(Mutex::new(Vec::new()));
        let (frames, _queue) = crossbeam_channel::bounded(1);
        let mut capture = CaptureLoop { source: Box::new(StaticScreen(calls.clone())), frames, active: true, errors: 0 };
        for wanted in [true, false, false, true] {
            capture.step(wanted);
        }
        assert_eq!(*calls.lock().unwrap(), ["wait true", "active false", "active true", "wait true"]);
        assert_eq!(capture.errors, 0, "a quiet screen was counted as an error");
    }

    #[test]
    fn test_only_a_missing_portal_is_worth_another_try() {
        assert!(worth_retrying("org.freedesktop.DBus.Error.ServiceUnknown: no such name"));
        assert!(worth_retrying("NameHasNoOwner"));
        assert!(!worth_retrying("Portal request was cancelled"));
        assert!(!worth_retrying("Failed to initialize XDG ScreenCast portal"));
    }
}
