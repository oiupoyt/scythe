//! What the recorder needs from the rest of the daemon, behind a trait so
//! the recorder can be tested without files, sound or a desktop.

use super::encoders::AudioFormat;
use super::replay::SaveJob;
use super::state::DaemonState;
use crate::capture::audio::AudioCapture;
use crate::config::ScytheConfig;
use crate::ipc::ToastIcon;
use crate::muxer::{Muxer, StreamParams};
use crate::ring::Packet;
use crossbeam_channel::Sender;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// A file being recorded to.
pub(super) trait PacketSink {
    fn write(&mut self, packet: &Packet) -> Result<(), String>;
    fn finish(&mut self) -> Result<(), String>;
}

impl PacketSink for Muxer {
    fn write(&mut self, packet: &Packet) -> Result<(), String> {
        self.write_packet(packet)
    }

    fn finish(&mut self) -> Result<(), String> {
        self.finalize()
    }
}

pub(super) trait Host {
    fn open_recording(&mut self, config: &ScytheConfig, params: &StreamParams) -> Result<Box<dyn PacketSink>, String>;
    fn save_replay(&mut self, job: SaveJob);
    /// Tells the capture thread whether anything uses frames.
    fn set_capture_wanted(&mut self, wanted: bool);
    /// Starts audio capture again with the config's source and volumes.
    /// None if it did not start.
    fn restart_audio(&mut self, config: &ScytheConfig) -> Option<AudioFormat>;
    fn on_ac_power(&self) -> bool;
    fn notify(&mut self, title: &str, text: &str, icon: ToastIcon);
    fn rebind_hotkeys(&mut self, old: &ScytheConfig, new: &ScytheConfig);
    /// Replaces this daemon with a new one. Does not return, except in tests.
    fn restart_daemon(&mut self, old: &ScytheConfig, new: &ScytheConfig);
}

pub(super) struct Daemon {
    pub(super) state: Arc<DaemonState>,
    pub(super) capture_wanted: Arc<AtomicBool>,
    pub(super) saver: Sender<SaveJob>,
    pub(super) audio_chunks: Sender<Vec<f32>>,
    pub(super) audio: Option<AudioCapture>,
}

impl Daemon {
    /// Starts audio capture. The chunks go to `audio_chunks`.
    pub(super) fn start_audio(&mut self, config: &ScytheConfig) -> Option<AudioFormat> {
        // The old capture stops first, so the two do not mix.
        self.audio = None;
        let started = AudioCapture::new_with_device_mode_volumes_and_levels(
            self.audio_chunks.clone(),
            Some(&config.audio_device),
            &config.audio_mode,
            config.mic_volume,
            config.system_volume,
            Some(Arc::clone(&self.state.audio_levels)),
        );
        match started {
            Ok((capture, rate, channels)) => {
                self.audio = Some(capture);
                Some(AudioFormat { rate, channels })
            }
            Err(e) => {
                eprintln!("Audio capture did not start: {}", e);
                None
            }
        }
    }
}

impl Host for Daemon {
    fn open_recording(&mut self, config: &ScytheConfig, params: &StreamParams) -> Result<Box<dyn PacketSink>, String> {
        let path = config.resolve_save_path(&ScytheConfig::format_video_filename("Recording", "mp4"));
        let file = Muxer::new(&path, params).map_err(|e| format!("{}: {}", path, e))?;
        println!("Started normal recording to {}", path);
        Ok(Box::new(file))
    }

    fn save_replay(&mut self, job: SaveJob) {
        let _ = self.saver.send(job);
    }

    fn set_capture_wanted(&mut self, wanted: bool) {
        self.capture_wanted.store(wanted, Ordering::Relaxed);
    }

    fn restart_audio(&mut self, config: &ScytheConfig) -> Option<AudioFormat> {
        self.start_audio(config)
    }

    fn on_ac_power(&self) -> bool {
        ScytheConfig::is_ac_power_connected()
    }

    fn notify(&mut self, title: &str, text: &str, icon: ToastIcon) {
        crate::overlay::show_shadowplay_toast(title, text, icon);
    }

    fn rebind_hotkeys(&mut self, old: &ScytheConfig, new: &ScytheConfig) {
        // Dozens of hyprctl calls; off the recorder thread so encoding does
        // not stall while they run.
        let (old, new) = (old.clone(), new.clone());
        std::thread::spawn(move || crate::hyprland_binds::rebind_hyprland(&old, &new));
    }

    fn restart_daemon(&mut self, old: &ScytheConfig, new: &ScytheConfig) {
        // The new daemon does not know which keys this one had bound.
        if crate::hotkey::hotkeys_changed(old, new) {
            crate::hyprland_binds::unregister_hyprland_binds(old);
        }
        super::lifecycle::restart();
    }
}
