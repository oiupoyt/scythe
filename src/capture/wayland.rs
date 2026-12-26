//! Capturing a Wayland screen through the ScreenCast portal.

use crate::capture::target::{Capturing, Crop, Label, Rect, Shared, region_label};
use crate::capture::wayland_stream::PipeWireStream;
use crate::capture::{Error, Frame, FrameSource, NoFrameYet, share_token};
use ashpd::desktop::screencast::{CursorMode, Screencast, SourceType};
use ashpd::desktop::PersistMode;
use crossbeam_channel::RecvTimeoutError;
use futures_util::StreamExt;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// How long to wait before a lost screencast is opened again. Doubles with
/// every attempt until a frame arrives: each one can put a dialog in front of
/// the user.
const FIRST_RETRY: Duration = Duration::from_millis(1500);
const LONGEST_RETRY: Duration = Duration::from_secs(60);

/// What to ask the ScreenCast portal for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PortalRequest {
    pub cursor: bool,
    pub source: PortalSource,
    /// The output named in the config. The portal cannot be told which one to
    /// share; this only tells restore tokens apart.
    pub screen: String,
}

/// What the user picks in the portal's dialog.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PortalSource {
    Monitor,
    Window,
}

impl PortalRequest {
    /// What a restore token was made for. A token only stands for the choice
    /// the user made under the same key: after a switch from a screen to a
    /// window, or to another screen, restoring it would bring back the old
    /// target.
    pub fn key(&self) -> String {
        match self.source {
            PortalSource::Monitor => format!("screen:{}", self.screen),
            PortalSource::Window => "window".to_string(),
        }
    }
}

/// Where the shared picture lies on the desktop, as the portal says. Only
/// monitors have one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PortalGeometry {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

/// Why the screen is not shared.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShareError {
    /// The portal is missing or not up yet. No dialog was opened.
    NotReady(String),
    /// The user or the desktop said no. Another try opens another dialog.
    Declined(String),
}

impl std::fmt::Display for ShareError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (Self::NotReady(why) | Self::Declined(why)) = self;
        f.write_str(why)
    }
}

impl std::error::Error for ShareError {}

fn not_ready(e: ashpd::Error) -> ShareError {
    static LAST: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());
    let detail = e.to_string();
    let mut last = LAST.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    // This is tried every few seconds.
    if *last != detail {
        eprintln!("The ScreenCast portal does not answer: {}", detail);
        *last = detail;
    }
    if crate::session::is_unannounced() {
        return ShareError::NotReady(crate::session::UNANNOUNCED.into());
    }
    let desktop = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
    ShareError::NotReady(format!("sharing the screen on Wayland needs xdg-desktop-portal and {}, and they do not answer", backend(&desktop)))
}

/// The package that shares the screen on a desktop.
fn backend(desktop: &str) -> &'static str {
    let desktop = desktop.to_lowercase();
    let is = |names: &[&str]| names.iter().any(|name| desktop.contains(name));
    if is(&["hyprland"]) {
        "xdg-desktop-portal-hyprland"
    } else if is(&["kde", "plasma"]) {
        "xdg-desktop-portal-kde"
    } else if is(&["gnome", "niri"]) {
        "xdg-desktop-portal-gnome"
    } else if is(&["cosmic"]) {
        "xdg-desktop-portal-cosmic"
    } else if is(&["sway", "wlroots", "river", "wayfire", "labwc"]) {
        "xdg-desktop-portal-wlr"
    } else {
        "the portal of your desktop"
    }
}

fn declined(e: ashpd::Error) -> ShareError {
    use ashpd::desktop::ResponseError;
    ShareError::Declined(match e {
        ashpd::Error::Response(ResponseError::Cancelled) => "the screen share was cancelled. Start a recording to choose a screen".into(),
        e => format!("the desktop did not share the screen: {}", e),
    })
}

/// Tells the portal who asks, before anything else on this connection. It
/// keeps the user's choice under that name, and otherwise guesses one from
/// how the daemon was started. Portals before 1.20 cannot be told.
pub async fn name_ourselves() {
    let _ = crate::platform::ensure_desktop_entry();
    if let Ok(id) = ashpd::AppID::try_from(crate::platform::APP_ID) {
        let _ = ashpd::register_host_app(id).await;
    }
}

/// Notices when the desktop ends the share, as its "stop sharing" button does.
struct Closed {
    seen: Arc<AtomicBool>,
    task: tokio::task::JoinHandle<()>,
}

impl Closed {
    fn watch(session: ashpd::desktop::Session<Screencast>) -> Self {
        let seen = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&seen);
        let task = tokio::spawn(async move {
            if let Ok(closed) = session.receive_closed().await {
                let mut closed = std::pin::pin!(closed);
                if closed.next().await.is_some() {
                    flag.store(true, Ordering::SeqCst);
                }
            }
        });
        Self { seen, task }
    }
}

impl Drop for Closed {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// Whether an ended share means that the user ended it. The others also end
/// it when a screen is unplugged, and have no such button.
fn has_stop_button(desktop: &str) -> bool {
    let desktop = desktop.to_lowercase();
    desktop.contains("gnome") || desktop.contains("kde")
}

pub struct WaylandCapture {
    _proxy: Screencast,
    closed: Closed,
    stream: PipeWireStream,
    request: PortalRequest,
    geometry: Option<PortalGeometry>,
    /// Part of the desktop to keep, for a region.
    region: Option<Rect>,
    label: Label,
    /// Where the shared screen lies now, for the region's framing.
    screen_now: Shared<Rect>,
    /// Where the portal's connection lives.
    runtime: tokio::runtime::Handle,
    retry_at: Instant,
    retry_after: Duration,
    /// Set when only the user can bring the screen back: why it is gone.
    ended: Option<String>,
    checked_at: Instant,
}

/// How often a screen that sends nothing is checked for being gone.
const QUIET_CHECK: Duration = Duration::from_secs(1);

impl WaylandCapture {
    /// Asks the portal for a screen. `asking` is called when that may open a
    /// dialog.
    pub async fn open(request: PortalRequest, asking: impl FnOnce()) -> Result<Self, ShareError> {
        name_ourselves().await;
        let proxy = Screencast::new().await.map_err(not_ready)?;
        let session = proxy.create_session(Default::default()).await.map_err(not_ready)?;

        // Asking for a mode that the desktop does not have ends the share.
        let cursor_mode = if request.cursor { CursorMode::Embedded } else { CursorMode::Hidden };
        let known = proxy.available_cursor_modes().await.map_or(true, |modes| modes.contains(cursor_mode));
        let source = match request.source {
            PortalSource::Monitor => SourceType::Monitor,
            PortalSource::Window => SourceType::Window,
        };
        let token = share_token::load(&request.key());
        let select_opts = ashpd::desktop::screencast::SelectSourcesOptions::default()
            .set_multiple(false)
            .set_cursor_mode(known.then_some(cursor_mode))
            .set_sources(ashpd::enumflags2::BitFlags::from_flag(source))
            .set_restore_token(token.as_deref())
            .set_persist_mode(PersistMode::ExplicitlyRevoked);
        proxy.select_sources(&session, select_opts).await.map_err(not_ready)?.response().map_err(declined)?;

        asking();
        let response = proxy.start(&session, None, Default::default()).await.map_err(declined)?.response().map_err(declined)?;
        share_token::save(&request.key(), response.restore_token());

        let broken = |e: String| ShareError::Declined(format!("the desktop shared the screen, but it cannot be received: {}", e));
        let stream = response.streams().first().ok_or_else(|| broken("there is no stream".into()))?;
        let node_id = stream.pipe_wire_node_id();
        let geometry = match (stream.position(), stream.size()) {
            (Some((x, y)), Some((width, height))) => Some(PortalGeometry { x, y, width, height }),
            _ => None,
        };
        let fd = proxy.open_pipe_wire_remote(&session, Default::default()).await.map_err(|e| broken(e.to_string()))?;
        let stream = PipeWireStream::new(node_id, fd).map_err(|e| broken(e.to_string()))?;

        Ok(Self {
            _proxy: proxy,
            closed: Closed::watch(session),
            stream,
            request,
            geometry,
            region: None,
            label: Label::default(),
            screen_now: Shared::default(),
            runtime: tokio::runtime::Handle::current(),
            retry_at: Instant::now(),
            retry_after: FIRST_RETRY,
            ended: None,
            checked_at: Instant::now(),
        })
    }

    /// Whether a screen that sends nothing is gone rather than unchanged.
    /// PipeWire does not always say so.
    fn is_gone(&mut self) -> bool {
        if self.checked_at.elapsed() < QUIET_CHECK {
            return false;
        }
        let gone = self.ended.is_some() || self.closed.seen.load(Ordering::SeqCst) || crate::session::current().is_none();
        // One that is gone stays gone until it was opened again.
        if !gone {
            self.checked_at = Instant::now();
        }
        gone
    }

    /// Keeps only a region of the desktop from the shared screen.
    pub fn crop_to(mut self, region: Rect) -> Self {
        self.region = Some(region);
        self
    }

    /// Where the shared monitor lies on the desktop, in the portal's units.
    pub fn geometry(&self) -> Option<PortalGeometry> {
        self.geometry
    }

    /// Opens the screencast again after it ended. Returns whether it runs.
    fn reconnect(&mut self) -> bool {
        if self.ended.is_some() || Instant::now() < self.retry_at || crate::session::current().is_none() {
            return false;
        }
        // PipeWire can be faster to tell than the portal.
        std::thread::sleep(Duration::from_millis(300));
        if self.closed.seen.load(Ordering::SeqCst) && has_stop_button(&std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default()) {
            self.ended = Some("the screen share was stopped. Start a recording to share again".into());
            return false;
        }
        eprintln!("The Wayland screencast ended; opening it again...");
        let (request, runtime) = (self.request.clone(), self.runtime.clone());
        // On a thread of its own, so block_on never meets a Tokio runtime.
        let opened = std::thread::spawn(move || runtime.block_on(Self::open(request, || {}))).join();
        let retry_after = self.retry_after;
        let opened = match opened {
            Ok(Ok(mut capture)) => {
                eprintln!("The screencast is open again.");
                // Still the same target, shown under the same label. The
                // screen may be another one: the region is found on it anew.
                capture.region = self.region;
                capture.label = self.label.clone();
                capture.screen_now = self.screen_now.clone();
                let _ = capture.capturing();
                *self = capture;
                true
            }
            Ok(Err(e)) => {
                eprintln!("Could not open the screencast: {}", e);
                if matches!(e, ShareError::Declined(_)) {
                    self.ended = Some(e.to_string());
                }
                false
            }
            Err(_) => false,
        };
        // Even one that opened may end at once again.
        self.retry_at = Instant::now() + retry_after;
        self.retry_after = (retry_after * 2).min(LONGEST_RETRY);
        opened
    }
}

/// What a wait for a frame means. Nothing within the limit is no fault: a
/// static screen sends no frames. Only a stream that ended is opened again,
/// and until its first frame there is none, rather than the last one from
/// before: its buffer is gone.
fn outcome(received: Result<Frame, RecvTimeoutError>, reconnect: impl FnOnce() -> bool) -> Result<Frame, Error> {
    match received {
        Ok(frame) => Ok(frame),
        Err(RecvTimeoutError::Timeout) => Err(Box::new(NoFrameYet)),
        Err(RecvTimeoutError::Disconnected) if reconnect() => Err(Box::new(NoFrameYet)),
        Err(RecvTimeoutError::Disconnected) => Err("the screencast ended".into()),
    }
}

/// What a portal stream shows, for people and for the framing.
/// Updates `label` and `screen_now` to what the portal shares now.
fn capturing(source: PortalSource, geometry: Option<PortalGeometry>, region: Option<Rect>, label: &Label, screen_now: &Shared<Rect>) -> Capturing {
    // The portal names neither the screen nor the window it shares.
    let (text, crop) = match (source, region) {
        (PortalSource::Window, _) => ("Window".to_string(), None),
        (PortalSource::Monitor, None) => ("Screen".to_string(), None),
        (PortalSource::Monitor, Some(region)) => match geometry {
            Some(g) => {
                let screen = Rect::new(g.x, g.y, g.width.max(0) as u32, g.height.max(0) as u32);
                screen_now.set(screen);
                match region.intersect(&screen) {
                    Some(inside) => (region_label(&region, &inside.even()), Some(Crop { region, screen })),
                    None => ("Screen (the region is not on the shared screen)".to_string(), None),
                }
            }
            None => ("Screen (the portal does not say where it is, so all of it)".to_string(), None),
        },
    };
    label.set(text);
    let screen_now = crop.map(|_| screen_now.clone());
    Capturing { label: label.clone(), crop, resizes: source == PortalSource::Window, screen: None, screen_now }
}

impl FrameSource for WaylandCapture {
    fn capturing(&self) -> Capturing {
        capturing(self.request.source, self.geometry, self.region, &self.label, &self.screen_now)
    }

    fn set_active(&mut self, active: bool) {
        self.stream.set_active(active);
    }

    fn size(&self) -> Option<(u32, u32)> {
        self.stream.size()
    }

    fn reopen(&mut self) {
        self.ended = None;
        self.retry_at = Instant::now();
    }

    fn next_frame(&mut self) -> Result<Frame, Error> {
        self.next_frame_timeout(Duration::from_secs(1))
    }

    fn next_frame_timeout(&mut self, limit: Duration) -> Result<Frame, Error> {
        let received = match self.stream.receive(limit) {
            Err(RecvTimeoutError::Timeout) if self.is_gone() => Err(RecvTimeoutError::Disconnected),
            received => received,
        };
        if received.is_ok() {
            self.retry_after = FIRST_RETRY;
        }
        outcome(received, || self.reconnect()).map_err(|e| match &self.ended {
            Some(why) if !crate::capture::is_no_frame_yet(e.as_ref()) => why.clone().into(),
            _ => e,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capture::is_no_frame_yet;

    /// After 600 ms without a frame a second screencast was opened, on every
    /// screen that did not change.
    #[test]
    fn test_a_region_is_cut_from_the_shared_screen() {
        let label = Label::default();
        let geometry = Some(PortalGeometry { x: 1920, y: 0, width: 1920, height: 1080 });
        let region = Rect::new(2000, 100, 640, 480);
        let shown = capturing(PortalSource::Monitor, geometry, Some(region), &label, &Shared::default());
        assert_eq!(shown.crop, Some(Crop { region, screen: Rect::new(1920, 0, 1920, 1080) }));
        assert_eq!(label.get(), "Region 640x480");
        // On the other screen: all of this one, and the user is told.
        let elsewhere = capturing(PortalSource::Monitor, geometry, Some(Rect::new(0, 0, 640, 480)), &label, &Shared::default());
        assert_eq!(elsewhere.crop, None);
        assert!(label.get().contains("not on the shared screen"));
    }

    /// After a reconnect the portal may share another monitor. The framing
    /// the daemon built at the start reads where the screen is now.
    #[test]
    fn test_a_region_is_found_on_the_screen_shared_after_a_reconnect() {
        let (label, screen_now) = (Label::default(), Shared::default());
        let region = Rect::new(2000, 100, 640, 480);
        let right = Some(PortalGeometry { x: 1920, y: 0, width: 1920, height: 1080 });
        let framing = crate::capture::target::Framing::new((1920, 1080), &capturing(PortalSource::Monitor, right, Some(region), &label, &screen_now));
        assert_eq!(framing.view((1920, 1080)).unwrap().area, Rect::new(80, 100, 640, 480));
        // Back on a 2560 wide monitor that starts at 1600.
        let wider = Some(PortalGeometry { x: 1600, y: 0, width: 2560, height: 1440 });
        capturing(PortalSource::Monitor, wider, Some(region), &label, &screen_now);
        assert_eq!(framing.view((2560, 1440)).unwrap().area, Rect::new(400, 100, 640, 480));
        assert_eq!(label.get(), "Region 640x480");
    }

    #[test]
    fn test_a_shared_window_may_change_size() {
        let label = Label::default();
        assert!(capturing(PortalSource::Window, None, None, &label, &Shared::default()).resizes);
        assert!(!capturing(PortalSource::Monitor, None, None, &label, &Shared::default()).resizes);
    }

    #[test]
    fn test_restore_tokens_belong_to_one_target() {
        let screen = |name: &str| PortalRequest { cursor: true, source: PortalSource::Monitor, screen: name.into() };
        let window = PortalRequest { source: PortalSource::Window, ..screen("") };
        assert_ne!(screen("DP-1").key(), screen("HDMI-1").key());
        assert_ne!(screen("").key(), window.key());
        assert_eq!(PortalRequest { cursor: false, ..screen("DP-1") }.key(), screen("DP-1").key());
    }

    #[test]
    fn test_only_an_ended_screencast_is_opened_again() {
        let quiet = outcome(Err(RecvTimeoutError::Timeout), || panic!("reconnected on a quiet screen"));
        assert!(is_no_frame_yet(quiet.unwrap_err().as_ref()));
        let back = outcome(Err(RecvTimeoutError::Disconnected), || true);
        assert!(is_no_frame_yet(back.unwrap_err().as_ref()), "a screencast that is back counts as an error");
        let gone = outcome(Err(RecvTimeoutError::Disconnected), || false);
        assert!(!is_no_frame_yet(gone.unwrap_err().as_ref()), "nobody is told that the screencast is gone");
    }

    #[test]
    fn test_only_a_stop_button_ends_a_share_for_good() {
        assert!(has_stop_button("ubuntu:GNOME") && has_stop_button("KDE"));
        assert!(!has_stop_button("Hyprland") && !has_stop_button("sway"));
    }
}
