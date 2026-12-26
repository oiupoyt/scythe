//! What the recorder needs from the rest of the daemon, behind a trait so
//! the recorder can be tested without files, sound or a desktop.

use super::recorder::answer;
use super::replay::SaveJob;
use super::state::DaemonState;
use crate::capture::Frame;
use crate::capture::audio::{AudioCapture, AudioOptions};
use crate::config::ScytheConfig;
use crate::ipc::{Reply, ToastIcon};
use crate::muxer::{Muxer, StreamParams};
use crate::ring::Packet;
use crossbeam_channel::Sender;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;

/// A file being recorded to.
pub(super) trait PacketSink: Send {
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
    /// Finishes a file and then answers. That can take long, so it happens in
    /// the background. `error` is one that came up while writing.
    fn finish_recording(&mut self, file: Box<dyn PacketSink>, error: Option<String>, reply: Option<Sender<Reply>>);
    /// Writes a replay in the background.
    fn save_replay(&mut self, job: SaveJob);
    /// Writes a picture in the background and then answers.
    fn save_screenshot(&mut self, frame: Frame, path: String, reply: Option<Sender<Reply>>);
    /// Waits until everything in the background is written.
    fn wait_for_files(&mut self);
    /// Tells the capture thread whether anything uses frames.
    fn set_capture_wanted(&mut self, wanted: bool);
    /// Starts audio capture again with the config's source and volumes.
    /// Returns whether it runs.
    fn restart_audio(&mut self, config: &ScytheConfig) -> bool;
    /// Whether audio capture ran and then ended by itself.
    fn audio_lost(&self) -> bool;
    fn on_ac_power(&self) -> bool;
    fn notify(&mut self, title: &str, text: &str, icon: ToastIcon);
    fn rebind_hotkeys(&mut self, config: &ScytheConfig);
    /// Replaces this daemon with a new one. Does not return, except in tests.
    fn restart_daemon(&mut self, old: &ScytheConfig, new: &ScytheConfig);
}

pub(super) struct Daemon {
    state: Arc<DaemonState>,
    capture_wanted: Arc<AtomicBool>,
    audio_chunks: Sender<Vec<f32>>,
    audio: Option<AudioCapture>,
    audio_lost: bool,
    /// Threads finishing files.
    writers: Vec<JoinHandle<()>>,
}

impl Daemon {
    pub(super) fn new(state: Arc<DaemonState>, capture_wanted: Arc<AtomicBool>, audio_chunks: Sender<Vec<f32>>) -> Self {
        Self { state, capture_wanted, audio_chunks, audio: None, audio_lost: false, writers: Vec::new() }
    }

    fn in_background(&mut self, work: impl FnOnce() + Send + 'static) {
        self.writers.retain(|writer| !writer.is_finished());
        self.writers.push(std::thread::spawn(move || {
            work();
            super::trim_memory();
        }));
    }

    /// Starts audio capture. The chunks go to `audio_chunks`. Returns whether
    /// it runs.
    pub(super) fn start_audio(&mut self, config: &ScytheConfig) -> bool {
        let was_lost = self.audio_lost();
        // The old capture stops first, so the two do not mix.
        self.audio = None;
        let options = AudioOptions::from_config(config);
        self.audio = AudioCapture::start(&options, &self.state.audio_levels, self.audio_chunks.clone())
            .inspect_err(|e| eprintln!("Audio capture did not start: {}", e))
            .ok();
        self.audio_lost = was_lost && self.audio.is_none();
        self.audio.is_some()
    }
}

impl Host for Daemon {
    fn open_recording(&mut self, config: &ScytheConfig, params: &StreamParams) -> Result<Box<dyn PacketSink>, String> {
        let path = config.resolve_save_path(&ScytheConfig::format_video_filename("Recording", "mp4"));
        let file = Muxer::new(&path, params).map_err(|e| format!("{}: {}", path, e))?;
        println!("Started normal recording to {}", path);
        Ok(Box::new(file))
    }

    fn finish_recording(&mut self, mut file: Box<dyn PacketSink>, error: Option<String>, reply: Option<Sender<Reply>>) {
        self.in_background(move || {
            // Finished in any case: what was written up to an error can be
            // played.
            let finished = file.finish();
            let result = error.map_or(finished, Err);
            match &result {
                Ok(()) => println!("Recording finished."),
                Err(e) => eprintln!("Recording not finished properly: {}", e),
            }
            answer(reply, result);
        });
    }

    fn save_replay(&mut self, job: SaveJob) {
        self.in_background(move || job.run());
    }

    fn save_screenshot(&mut self, frame: Frame, path: String, reply: Option<Sender<Reply>>) {
        self.in_background(move || answer(reply, crate::screenshot::save(&frame, std::path::Path::new(&path))));
    }

    fn wait_for_files(&mut self) {
        for writer in self.writers.drain(..) {
            let _ = writer.join();
        }
    }

    fn set_capture_wanted(&mut self, wanted: bool) {
        self.capture_wanted.store(wanted, Ordering::Relaxed);
    }

    fn restart_audio(&mut self, config: &ScytheConfig) -> bool {
        self.start_audio(config)
    }

    fn audio_lost(&self) -> bool {
        self.audio.as_ref().map_or(self.audio_lost, AudioCapture::has_ended)
    }

    fn on_ac_power(&self) -> bool {
        ScytheConfig::is_ac_power_connected()
    }

    fn notify(&mut self, title: &str, text: &str, icon: ToastIcon) {
        crate::overlay::show_shadowplay_toast(title, text, icon);
    }

    fn rebind_hotkeys(&mut self, config: &ScytheConfig) {
        // Dozens of hyprctl calls; off the recorder thread so encoding does
        // not stall while they run.
        let config = config.clone();
        std::thread::spawn(move || crate::hyprland_binds::rebind_hyprland(&config));
    }

    fn restart_daemon(&mut self, old: &ScytheConfig, new: &ScytheConfig) {
        // The new daemon does not know which keys this one had bound.
        if crate::hotkey::hotkeys_changed(old, new) {
            crate::hyprland_binds::unregister_hyprland_binds();
        }
        // The new daemon would not know that it has to end this.
        self.audio = None;
        super::lifecycle::restart();
    }
}
