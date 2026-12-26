//! Choosing where frames come from, and the thread that fetches them.

use crate::capture::target::Target;
use crate::capture::{Frame, FrameSource, is_no_frame_yet};
use super::state::{DaemonState, Failure, Retry};
use crate::config::ScytheConfig;
use crossbeam_channel::{Receiver, Sender};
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

/// Every five seconds.
const PAUSES_PER_CHECK: u32 = 250;

/// Opens the capture for this session.
pub(super) async fn open_source(config: &ScytheConfig, state: &DaemonState) -> Result<Box<dyn FrameSource>, Failure> {
    if std::env::args().any(|arg| arg == "--mock") {
        println!("Initializing MOCK capture...");
        return Ok(Box::new(crate::capture::mock::MockCapture::for_target(&Target::from_config(config))));
    }
    open_screen(config, state).await
}

#[cfg(target_os = "windows")]
async fn open_screen(_config: &ScytheConfig, _state: &DaemonState) -> Result<Box<dyn FrameSource>, Failure> {
    println!("Initializing Windows DXGI capture...");
    match crate::capture::windows::WindowsCapture::new() {
        Ok(capture) => Ok(Box::new(capture)),
        Err(e) => Err(Failure { why: format!("cannot capture the screen: {}", e), retry: Retry::Soon }),
    }
}

#[cfg(target_os = "linux")]
async fn open_screen(config: &ScytheConfig, state: &DaemonState) -> Result<Box<dyn FrameSource>, Failure> {
    use crate::session::{self, Session};
    // Started without a session, or left over from one that has ended.
    if let Some(env) = session::better_env() {
        println!("Found a desktop session");
        super::lifecycle::run_in_session(&env);
    }
    let session = session::current();
    println!("Session: {:?}", session);
    if session.is_some() {
        super::overlay_process::keep_running();
    }
    match session {
        Some(Session::Wayland) => open_wayland(config, state).await,
        Some(Session::X11) => match crate::capture::x11::X11Capture::open(Target::from_config(config), config.fps, config.show_cursor) {
            Ok(capture) => Ok(Box::new(capture)),
            Err(e) => Err(Failure { why: format!("cannot capture the X11 screen: {}", e), retry: Retry::Soon }),
        },
        None if session::is_unannounced() => Err(Failure { why: session::UNANNOUNCED.into(), retry: Retry::Soon }),
        None => Err(Failure { why: "no desktop is running yet".into(), retry: Retry::Soon }),
    }
}

#[cfg(not(any(target_os = "linux", target_os = "windows")))]
async fn open_screen(_config: &ScytheConfig, _state: &DaemonState) -> Result<Box<dyn FrameSource>, Failure> {
    Err(Failure { why: "this system is not supported".into(), retry: Retry::WhenAsked })
}

#[cfg(target_os = "linux")]
fn is_hyprland() -> bool {
    let set = |name: &str| std::env::var(name).unwrap_or_default();
    !set("HYPRLAND_INSTANCE_SIGNATURE").is_empty() || set("XDG_CURRENT_DESKTOP").to_lowercase().contains("hyprland")
}

#[cfg(target_os = "linux")]
async fn open_wayland(config: &ScytheConfig, state: &DaemonState) -> Result<Box<dyn FrameSource>, Failure> {
    use crate::capture::wayland::{PortalRequest, PortalSource, ShareError, WaylandCapture};
    if is_hyprland() {
        // Hyprland's part of the portal does not always start by itself.
        let _ = std::process::Command::new("systemctl").args(["--user", "start", "xdg-desktop-portal-hyprland"]).status();
    }
    let target = Target::from_config(config);
    // A window is picked in the portal's dialog. A region is cut from the
    // screen picked there.
    let source = if matches!(target, Target::Window { .. }) { PortalSource::Window } else { PortalSource::Monitor };
    let request = PortalRequest { cursor: config.show_cursor, source, screen: config.capture_screen.trim().to_string() };
    let opened = WaylandCapture::open(request, || state.set_problem(Some("choose what to record in the screen share dialog".into()))).await;
    let opened = opened.map(|capture| match target {
        Target::Region(region) => capture.crop_to(region),
        _ => capture,
    });
    opened.map(|capture| Box::new(capture) as _).map_err(|e| Failure {
        why: e.to_string(),
        retry: if matches!(e, ShareError::NotReady(_)) { Retry::Soon } else { Retry::WhenAsked },
    })
}

/// The first frame, which decides the size to encode at. If none comes, a
/// black one of the size the source has announced, or 1080p.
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
        std::thread::sleep(Duration::from_millis(5));
    }
    let (width, height) = source.size().unwrap_or((1920, 1080));
    let pixels = [0, 0, 0, 255].repeat(width as usize * height as usize);
    Frame::Raw { data: Arc::new(pixels), width, height, stride: width * 4 }
}

pub(super) fn frame_size(frame: &Frame) -> (u32, u32) {
    match frame {
        Frame::Raw { width, height, .. } => (*width, *height),
        #[cfg(target_os = "linux")]
        Frame::DmaBuf(buffer) => (buffer.width, buffer.height),
    }
}

/// What the capture thread tells the rest of the daemon.
pub(super) trait Watcher: Send {
    /// The screen is lost, or back if there is no reason.
    fn screen_lost(&mut self, why: Option<String>);
    /// Whether the user asked for the screen since the last time.
    fn asked_again(&mut self) -> bool;
    /// Called now and then while no frames are wanted, when a desktop that
    /// ends would go unnoticed.
    fn while_paused(&mut self);
}

/// Fetches frames for as long as they are wanted.
struct CaptureLoop {
    source: Box<dyn FrameSource>,
    frames: Sender<Frame>,
    taker: Receiver<Frame>,
    watcher: Box<dyn Watcher>,
    active: bool,
    errors: u32,
    pauses: u32,
}

/// Starts the capture thread. While `wanted` is false it takes no frames and
/// the source is paused.
pub(super) fn spawn(source: Box<dyn FrameSource>, (frames, taker): (Sender<Frame>, Receiver<Frame>), watcher: Box<dyn Watcher>, wanted: Arc<AtomicBool>) {
    let mut capture = CaptureLoop { source, frames, taker, watcher, active: true, errors: 0, pauses: 0 };
    std::thread::spawn(move || {
        loop {
            capture.step(wanted.load(Ordering::Relaxed));
        }
    });
}

/// Errors in a row before the screen counts as lost. A mode change alone can
/// give a few.
const LOST_AFTER: u32 = 30;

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
            self.pauses += 1;
            if self.pauses.is_multiple_of(PAUSES_PER_CHECK) {
                self.watcher.while_paused();
            }
            return;
        }
        if self.watcher.asked_again() {
            self.source.reopen();
        }
        match self.source.next_frame_timeout(CAPTURE_POLL) {
            Ok(frame) => {
                if self.errors >= LOST_AFTER {
                    self.watcher.screen_lost(None);
                }
                self.errors = 0;
                crate::capture::offer(&self.frames, &self.taker, frame);
            }
            Err(e) if is_no_frame_yet(e.as_ref()) => {}
            Err(e) => {
                self.errors = self.errors.saturating_add(1);
                if self.errors == 1 {
                    eprintln!("Capture error: {}", e);
                }
                if self.errors == LOST_AFTER {
                    self.watcher.screen_lost(Some(e.to_string()));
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
        let (frames, taker) = crossbeam_channel::bounded(1);
        let mut capture = CaptureLoop { source: Box::new(StaticScreen(calls.clone())), frames, taker, watcher: Box::new(Told(Arc::default())), active: true, errors: 0, pauses: 0 };
        for wanted in [true, false, false, true] {
            capture.step(wanted);
        }
        assert_eq!(*calls.lock().unwrap(), ["wait true", "active false", "active true", "wait true"]);
        assert_eq!(capture.errors, 0, "a quiet screen was counted as an error");
    }

    struct Told(Arc<Mutex<Vec<String>>>);

    impl Watcher for Told {
        fn screen_lost(&mut self, why: Option<String>) {
            self.0.lock().unwrap().push(why.unwrap_or("back".into()));
        }

        fn asked_again(&mut self) -> bool {
            false
        }

        fn while_paused(&mut self) {}
    }

    /// Fails as often as it is told to, then has a frame.
    struct Flaky(u32);

    impl FrameSource for Flaky {
        fn next_frame(&mut self) -> Result<Frame, Box<dyn std::error::Error + Send + Sync>> {
            self.0 = self.0.saturating_sub(1);
            if self.0 > 0 { Err("the screencast ended".into()) } else { Ok(Frame::Raw { width: 1, height: 1, stride: 4, data: Arc::new(vec![0; 4]) }) }
        }
    }

    /// The recording went on with a frozen picture, and nobody was told.
    #[test]
    fn test_a_lost_screen_is_reported_once_and_again_when_it_is_back() {
        for (failures, expected) in [(3, vec![]), (LOST_AFTER * 2, vec!["the screencast ended", "back"])] {
            let told = Arc::new(Mutex::new(Vec::new()));
            let (frames, taker) = crossbeam_channel::bounded(1);
            let mut capture = CaptureLoop { source: Box::new(Flaky(failures + 1)), frames, taker, watcher: Box::new(Told(told.clone())), active: true, errors: 0, pauses: 0 };
            for _ in 0..=failures {
                capture.step(true);
            }
            assert_eq!(*told.lock().unwrap(), expected, "{} errors", failures);
        }
    }
}
