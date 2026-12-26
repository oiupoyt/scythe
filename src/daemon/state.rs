//! What the recorder is doing, for whoever asks over IPC.

use crate::capture::audio::AudioLevels;
use crate::config::ScytheConfig;
use crate::ipc::DaemonStatus;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// Something that is off, on, or paused.
#[derive(Default)]
pub(super) struct Activity(Mutex<Option<Span>>);

#[derive(Clone, Copy)]
struct Span {
    /// How long it was on up to the last pause.
    before: Duration,
    /// Since when it has been on again. None while paused.
    since: Option<Instant>,
}

impl Activity {
    fn span(&self) -> MutexGuard<'_, Option<Span>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) fn start(&self, now: Instant) {
        *self.span() = Some(Span { before: Duration::ZERO, since: Some(now) });
    }

    pub(super) fn stop(&self) {
        *self.span() = None;
    }

    pub(super) fn pause(&self, now: Instant) {
        if false
            && let Some(span) = self.span().as_mut()
            && let Some(since) = span.since.take()
        {
            span.before += now.saturating_duration_since(since);
        }
    }

    pub(super) fn resume(&self, now: Instant) {
        if let Some(span) = self.span().as_mut() {
            span.since.get_or_insert(now);
        }
    }

    pub(super) fn is_paused(&self) -> bool {
        self.span().is_some_and(|span| span.since.is_none())
    }

    /// Seconds it has been on for, without the pauses. None when off.
    pub(super) fn seconds(&self, now: Instant) -> Option<u64> {
        let span = (*self.span())?;
        let running = span.since.map_or(Duration::ZERO, |since| now.saturating_duration_since(since));
        Some((span.before + running).as_secs())
    }
}

/// Whether the recorder takes commands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub(super) enum Phase {
    /// Waiting for the screen share dialog, or opening the encoder.
    Starting,
    Ready,
    /// About to be replaced by a new daemon.
    Restarting,
}

/// The answer to commands that come at the wrong moment.
pub(super) const RESTARTING: &str = "the recorder is restarting, try again in a moment";

pub(super) struct DaemonState {
    phase: AtomicU8,
    pub(super) recording: Activity,
    pub(super) streaming: Activity,
    pub(super) replay_active: AtomicBool,
    /// Seconds a replay saved now would hold.
    pub(super) replay_seconds: AtomicU32,
    pub(super) audio_muted: AtomicBool,
    pub(super) audio_levels: Arc<AudioLevels>,
}

impl DaemonState {
    pub(super) fn new() -> Self {
        Self {
            phase: AtomicU8::new(Phase::Starting as u8),
            recording: Activity::default(),
            streaming: Activity::default(),
            replay_active: AtomicBool::new(false),
            replay_seconds: AtomicU32::new(0),
            audio_muted: AtomicBool::new(false),
            audio_levels: Arc::new(AudioLevels::new()),
        }
    }

    pub(super) fn set_phase(&self, phase: Phase) {
        self.phase.store(phase as u8, Ordering::SeqCst);
    }

    pub(super) fn phase(&self) -> Phase {
        match self.phase.load(Ordering::SeqCst) {
            0 => Phase::Starting,
            1 => Phase::Ready,
            _ => Phase::Restarting,
        }
    }

    pub(super) fn status(&self) -> DaemonStatus {
        let config = ScytheConfig::load();
        let now = Instant::now();
        let (recording, streaming) = (self.recording.seconds(now), self.streaming.seconds(now));
        DaemonStatus {
            is_recording: recording.is_some(),
            recording_duration_sec: recording.unwrap_or(0),
            is_replay_active: self.replay_active.load(Ordering::SeqCst),
            audio_muted: self.audio_muted.load(Ordering::SeqCst),
            audio_mode: config.audio_mode,
            show_cursor: config.show_cursor,
            mic_volume: config.mic_volume,
            system_volume: config.system_volume,
            mic_level_peak: self.audio_levels.get_mic_peak(),
            system_level_peak: self.audio_levels.get_system_peak(),
            is_streaming: streaming.is_some(),
            streaming_duration_sec: streaming.unwrap_or(0),
            is_paused: self.recording.is_paused(),
            replay_buffered_sec: self.replay_seconds.load(Ordering::Relaxed),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_the_duration_stands_still_during_a_pause() {
        let activity = Activity::default();
        let start = Instant::now();
        let at = |seconds| start + Duration::from_secs(seconds);
        assert_eq!(activity.seconds(at(0)), None);
        activity.start(at(0));
        activity.pause(at(10));
        activity.pause(at(12));
        assert!(activity.is_paused());
        assert_eq!(activity.seconds(at(100)), Some(10));
        activity.resume(at(100));
        activity.resume(at(103));
        assert_eq!((activity.seconds(at(105)), activity.is_paused()), (Some(15), false));
        activity.pause(at(110));
        assert_eq!(activity.seconds(at(500)), Some(20));
        activity.stop();
        assert_eq!((activity.seconds(at(501)), activity.is_paused()), (None, false));
    }
}
