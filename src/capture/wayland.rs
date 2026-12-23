//! Capturing a Wayland screen through the ScreenCast portal.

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

pub struct WaylandCapture {
    _proxy: Screencast,
    _session: ashpd::desktop::Session<Screencast>,
    stream: PipeWireStream,
    show_cursor: bool,
    retry_at: Instant,
    retry_after: Duration,
}

impl WaylandCapture {
    pub async fn new_with_cursor(show_cursor: bool) -> Result<Self, Error> {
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

        let cursor_mode = if show_cursor {
            CursorMode::Embedded
        } else {
            CursorMode::Hidden
        };
        
        let select_opts = ashpd::desktop::screencast::SelectSourcesOptions::default()
            .set_multiple(false)
            .set_cursor_mode(cursor_mode)
            .set_sources(ashpd::enumflags2::BitFlags::from_flag(SourceType::Monitor))
            .set_persist_mode(PersistMode::DoNot);
            
        proxy.select_sources(&session, select_opts).await.map_err(|e| {
            format!("Failed to select ScreenCast sources: {:?}", e)
        })?;
        
        let response = proxy.start(&session, None, Default::default()).await
            .map_err(|e| format!("Failed to start ScreenCast session: {:?}", e))?
            .response()
            .map_err(|e| format!("Failed to get ScreenCast response: {:?}", e))?;
        
        let stream = response.streams().first().ok_or("No ScreenCast streams returned by portal")?;
        let node_id = stream.pipe_wire_node_id();
        
        let fd = proxy.open_pipe_wire_remote(&session, Default::default()).await
            .map_err(|e| format!("Failed to open PipeWire remote descriptor: {:?}", e))?;
        
        let stream = PipeWireStream::new(node_id, fd)?;
        
        Ok(Self {
            _proxy: proxy,
            _session: session,
            stream,
            show_cursor,
            retry_at: Instant::now(),
            retry_after: FIRST_RETRY,
        })
    }

    /// Opens the screencast again after it ended. Returns whether it runs.
    fn reconnect(&mut self) -> bool {
        if Instant::now() < self.retry_at {
            return false;
        }
        eprintln!("The Wayland screencast ended; opening it again...");
        let cursor = self.show_cursor;
        // On a thread of its own, so block_on never meets a Tokio runtime.
        let opened = std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
            runtime.block_on(Self::new_with_cursor(cursor))
        })
        .join();
        match opened {
            Ok(Ok(capture)) => {
                eprintln!("The screencast is open again.");
                self._proxy = capture._proxy;
                self._session = capture._session;
                self.stream = capture.stream;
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

impl FrameSource for WaylandCapture {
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
    fn test_only_an_ended_screencast_is_opened_again() {
        let quiet = outcome(Err(RecvTimeoutError::Timeout), || panic!("reconnected on a quiet screen"));
        assert!(is_no_frame_yet(quiet.unwrap_err().as_ref()));
        let back = outcome(Err(RecvTimeoutError::Disconnected), || true);
        assert!(is_no_frame_yet(back.unwrap_err().as_ref()), "a screencast that is back counts as an error");
        let gone = outcome(Err(RecvTimeoutError::Disconnected), || false);
        assert!(!is_no_frame_yet(gone.unwrap_err().as_ref()), "nobody is told that the screencast is gone");
    }
}
