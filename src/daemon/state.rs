//! What the recorder is doing, for whoever asks over IPC.

use crate::capture::audio::AudioLevels;
use crate::capture::target::Label;
use crate::config::ScytheConfig;
use crate::ipc::DaemonStatus;
use crossbeam_channel::{Receiver, Sender, bounded};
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
        if let Some(span) = self.span().as_mut()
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
    /// Something is missing. `DaemonState::problem` says what.
    Failed,
}

/// Why nothing can be recorded, and what may change that.
#[derive(Debug)]
pub(super) struct Failure {
    pub(super) why: String,
    pub(super) retry: Retry,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Retry {
    /// It may work a moment later, and trying disturbs nobody.
    Soon,
    /// It needs the user: each try can open a dialog.
    WhenAsked,
    /// It depends on the settings.
    WhenChanged,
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
    /// What is captured, kept up to date by the capture source.
    pub(super) capturing: Mutex<Label>,
    problem: Mutex<Option<String>>,
    /// A changed setting is reason enough to try again.
    settings_help: AtomicBool,
    try_again: (Sender<()>, Receiver<()>),
    /// The screen was lost while running, and the user asks for it again.
    reopen: AtomicBool,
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
            problem: Mutex::new(Some("the recorder is starting".to_string())),
            settings_help: AtomicBool::new(false),
            try_again: bounded(1),
            reopen: AtomicBool::new(false),
            capturing: Mutex::new(Label::default()),
        }
    }

    /// Shows what this source captures in the status from now on.
    pub(super) fn set_capturing(&self, label: Label) {
        if let Ok(mut shown) = self.capturing.lock() {
            *shown = label;
        }
    }

    pub(super) fn problem(&self) -> Option<String> {
        self.problem.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone()
    }

    pub(super) fn set_problem(&self, problem: Option<String>) {
        *self.problem.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = problem;
    }

    pub(super) fn fail(&self, failure: &Failure) {
        self.set_problem(Some(failure.why.clone()));
        let _ = self.try_again.1.try_recv();
        self.settings_help.store(failure.retry == Retry::WhenChanged, Ordering::SeqCst);
        self.set_phase(Phase::Failed);
    }

    pub(super) fn settings_help(&self) -> bool {
        self.settings_help.load(Ordering::SeqCst)
    }

    /// Has a daemon that could not start try again.
    pub(super) fn try_again(&self) {
        self.set_phase(Phase::Starting);
        let _ = self.try_again.0.try_send(());
    }

    /// Waits until someone asks for another try, or for `limit`.
    pub(super) fn wait_to_try_again(&self, limit: Option<std::time::Duration>) {
        let _ = match limit {
            Some(limit) => self.try_again.1.recv_timeout(limit).ok(),
            None => self.try_again.1.recv().ok(),
        };
        self.set_phase(Phase::Starting);
    }

    pub(super) fn ask_to_reopen(&self) {
        self.reopen.store(true, Ordering::SeqCst);
    }

    pub(super) fn take_reopen(&self) -> bool {
        self.reopen.swap(false, Ordering::SeqCst)
    }

    pub(super) fn set_phase(&self, phase: Phase) {
        self.phase.store(phase as u8, Ordering::SeqCst);
    }

    pub(super) fn phase(&self) -> Phase {
        match self.phase.load(Ordering::SeqCst) {
            0 => Phase::Starting,
            1 => Phase::Ready,
            2 => Phase::Restarting,
            _ => Phase::Failed,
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
            capturing: self.capturing.lock().map(|label| label.get()).unwrap_or_default(),
            is_paused: self.recording.is_paused(),
            replay_buffered_sec: self.replay_seconds.load(Ordering::Relaxed),
            problem: self.problem(),
            #[cfg(target_os = "linux")]
            hotkey_problems: crate::hotkey_binding::problems(),
            #[cfg(not(target_os = "linux"))]
            hotkey_problems: Vec::new(),
            #[cfg(target_os = "linux")]
            controller_problem: crate::controller::problem(),
            #[cfg(not(target_os = "linux"))]
            controller_problem: None,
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
