//! Capturing a Wayland screen through the ScreenCast portal.

use crate::capture::target::{Capturing, Crop, Label, Rect, region_label};
use crate::capture::wayland_stream::PipeWireStream;
use crate::capture::{Error, Frame, FrameSource, NoFrameYet};
use ashpd::desktop::screencast::{CursorMode, Screencast, SourceType};
use ashpd::desktop::PersistMode;
use crossbeam_channel::RecvTimeoutError;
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
    /// Lets the portal skip its picker and share what it shared last time.
    pub restore_token: Option<String>,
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

pub struct WaylandCapture {
    _proxy: Screencast,
    _session: ashpd::desktop::Session<Screencast>,
    stream: PipeWireStream,
    request: PortalRequest,
    restore_token: Option<String>,
    geometry: Option<PortalGeometry>,
    /// Part of the desktop to keep, for a region.
    region: Option<Rect>,
    label: Label,
    retry_at: Instant,
    retry_after: Duration,
}

impl WaylandCapture {
    pub async fn open(request: PortalRequest) -> Result<Self, Error> {
        let proxy = Screencast::new().await.map_err(|e| {
            format!(
                "Failed to initialize XDG ScreenCast portal ({:?}).\n\
                 Ensure xdg-desktop-portal and your compositor's backend are installed and running:\n\
                 - Hyprland: xdg-desktop-portal-hyprland\n\
                 - Sway / wlroots: xdg-desktop-portal-wlr\n\
                 - GNOME: xdg-desktop-portal-gnome\n\
                 - KDE Plasma: xdg-desktop-portal-kde",
                e
            )
        })?;

        let session = proxy.create_session(Default::default()).await.map_err(|e| {
            format!("Failed to create ScreenCast portal session: {:?}", e)
        })?;

        let cursor_mode = if request.cursor {
            CursorMode::Embedded
        } else {
            CursorMode::Hidden
        };
        let source = match request.source {
            PortalSource::Monitor => SourceType::Monitor,
            PortalSource::Window => SourceType::Window,
        };

        let select_opts = ashpd::desktop::screencast::SelectSourcesOptions::default()
            .set_multiple(false)
            .set_cursor_mode(cursor_mode)
            .set_sources(ashpd::enumflags2::BitFlags::from_flag(source))
            .set_persist_mode(PersistMode::DoNot);

        proxy.select_sources(&session, select_opts).await.map_err(|e| {
            format!("Failed to select ScreenCast sources: {:?}", e)
        })?;

        let response = proxy.start(&session, None, Default::default()).await
            .map_err(|e| format!("Failed to start ScreenCast session: {:?}", e))?
            .response()
            .map_err(|e| format!("Failed to get ScreenCast response: {:?}", e))?;

        let restore_token = response.restore_token().map(str::to_string);
        let stream = response.streams().first().ok_or("No ScreenCast streams returned by portal")?;
        let node_id = stream.pipe_wire_node_id();
        let geometry = match (stream.position(), stream.size()) {
            (Some((x, y)), Some((width, height))) => Some(PortalGeometry { x, y, width, height }),
            _ => None,
        };

        let fd = proxy.open_pipe_wire_remote(&session, Default::default()).await
            .map_err(|e| format!("Failed to open PipeWire remote descriptor: {:?}", e))?;

        let stream = PipeWireStream::new(node_id, fd)?;

        Ok(Self {
            _proxy: proxy,
            _session: session,
            stream,
            request,
            restore_token,
            geometry,
            region: None,
            label: Label::default(),
            retry_at: Instant::now(),
            retry_after: FIRST_RETRY,
        })
    }

    /// Keeps only a region of the desktop from the shared screen.
    pub fn crop_to(mut self, region: Rect) -> Self {
        self.region = Some(region);
        self
    }

    /// The token the portal handed back, for the next time.
    pub fn restore_token(&self) -> Option<&str> {
        self.restore_token.as_deref()
    }

    /// Where the shared monitor lies on the desktop, in the portal's units.
    pub fn geometry(&self) -> Option<PortalGeometry> {
        self.geometry
    }

    /// Opens the screencast again after it ended. Returns whether it runs.
    fn reconnect(&mut self) -> bool {
        if Instant::now() < self.retry_at {
            return false;
        }
        eprintln!("The Wayland screencast ended; opening it again...");
        let request = self.request.clone();
        // On a thread of its own, so block_on never meets a Tokio runtime.
        let opened = std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
            runtime.block_on(Self::open(request))
        })
        .join();
        match opened {
            Ok(Ok(capture)) => {
                eprintln!("The screencast is open again.");
                self._proxy = capture._proxy;
                self._session = capture._session;
                self.stream = capture.stream;
                self.restore_token = capture.restore_token;
                self.geometry = capture.geometry;
                // It may end at once again.
                self.wait_longer();
                true
            }
            failed => {
                if let Ok(Err(e)) = failed {
                    eprintln!("Could not open the screencast: {}", e);
                }
                self.wait_longer();
                false
            }
        }
    }

    fn wait_longer(&mut self) {
        self.retry_at = Instant::now() + self.retry_after;
        self.retry_after = (self.retry_after * 2).min(LONGEST_RETRY);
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
fn capturing(source: PortalSource, geometry: Option<PortalGeometry>, region: Option<Rect>, label: &Label) -> Capturing {
    // The portal names neither the screen nor the window it shares.
    let (text, crop) = match (source, region) {
        (PortalSource::Window, _) => ("Window".to_string(), None),
        (PortalSource::Monitor, None) => ("Screen".to_string(), None),
        (PortalSource::Monitor, Some(region)) => match geometry {
            Some(g) => {
                let screen = Rect::new(g.x, g.y, g.width.max(0) as u32, g.height.max(0) as u32);
                match region.intersect(&screen) {
                    Some(inside) => (region_label(&region, &inside.even()), Some(Crop { region, screen })),
                    None => ("Screen (the region is not on the shared screen)".to_string(), None),
                }
            }
            None => ("Screen (the portal does not say where it is, so all of it)".to_string(), None),
        },
    };
    label.set(text);
    Capturing { label: label.clone(), crop, resizes: source == PortalSource::Window, screen: None }
}

impl FrameSource for WaylandCapture {
    fn capturing(&self) -> Capturing {
        capturing(self.request.source, self.geometry, self.region, &self.label)
    }

    fn set_active(&mut self, active: bool) {
        self.stream.set_active(active);
    }

    fn next_frame(&mut self) -> Result<Frame, Error> {
        self.next_frame_timeout(Duration::from_secs(1))
    }

    fn next_frame_timeout(&mut self, limit: Duration) -> Result<Frame, Error> {
        let received = self.stream.receive(limit);
        if received.is_ok() {
            self.retry_after = FIRST_RETRY;
        }
        outcome(received, || self.reconnect())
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
        let shown = capturing(PortalSource::Monitor, geometry, Some(region), &label);
        assert_eq!(shown.crop, Some(Crop { region, screen: Rect::new(1920, 0, 1920, 1080) }));
        assert_eq!(label.get(), "Region 640x480");
        // On the other screen: all of this one, and the user is told.
        let elsewhere = capturing(PortalSource::Monitor, geometry, Some(Rect::new(0, 0, 640, 480)), &label);
        assert_eq!(elsewhere.crop, None);
        assert!(label.get().contains("not on the shared screen"));
    }

    #[test]
    fn test_a_shared_window_may_change_size() {
        let label = Label::default();
        assert!(capturing(PortalSource::Window, None, None, &label).resizes);
        assert!(!capturing(PortalSource::Monitor, None, None, &label).resizes);
    }

    #[test]
    fn test_restore_tokens_belong_to_one_target() {
        let screen = |name: &str| PortalRequest { cursor: true, source: PortalSource::Monitor, screen: name.into(), restore_token: None };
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
}
