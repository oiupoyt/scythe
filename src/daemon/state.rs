//! What the recorder is doing, for whoever asks over IPC.

use crate::capture::audio::AudioLevels;
use crate::config::ScytheConfig;
use crate::ipc::DaemonStatus;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

/// Something that is off, or on since a point in time.
#[derive(Default)]
pub(super) struct Activity {
    /// Unix time in seconds, or 0 when off.
    since: AtomicU64,
}

impl Activity {
    pub(super) fn start(&self) {
        self.since.store(unix_time().max(1), Ordering::SeqCst);
    }

    pub(super) fn stop(&self) {
        self.since.store(0, Ordering::SeqCst);
    }

    /// Seconds it has been on for. None when off.
    pub(super) fn seconds(&self) -> Option<u64> {
        match self.since.load(Ordering::SeqCst) {
            0 => None,
            since => Some(unix_time().saturating_sub(since)),
        }
    }
}

fn unix_time() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs()
}

pub(super) struct DaemonState {
    pub(super) recording: Activity,
    pub(super) streaming: Activity,
    pub(super) replay_active: AtomicBool,
    pub(super) audio_muted: AtomicBool,
    pub(super) audio_levels: Arc<AudioLevels>,
}

impl DaemonState {
    pub(super) fn new() -> Self {
        Self {
            recording: Activity::default(),
            streaming: Activity::default(),
            replay_active: AtomicBool::new(false),
            audio_muted: AtomicBool::new(false),
            audio_levels: Arc::new(AudioLevels::new()),
        }
    }

    pub(super) fn status(&self) -> DaemonStatus {
        let config = ScytheConfig::load();
        let (recording, streaming) = (self.recording.seconds(), self.streaming.seconds());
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
        }
    }
}
