//! What the recorder needs from the rest of the daemon, behind a trait so
//! the recorder can be tested without files, sound or a desktop.

use super::recorder::answer;
use super::replay::SaveJob;
use super::state::DaemonState;
use super::unfinished::Note;
use crate::capture::Frame;
use crate::capture::audio::{AudioCapture, AudioOptions, Chunk};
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

/// A recording, noted down until it is finished.
struct RecordingFile {
    file: Muxer,
    note: Option<Note>,
}

impl PacketSink for RecordingFile {
    fn write(&mut self, packet: &Packet) -> Result<(), String> {
        self.file.write_packet(packet)
    }

    fn finish(&mut self) -> Result<(), String> {
        self.file.finalize()?;
        if let Some(note) = self.note.take() {
            note.remove();
        }
        Ok(())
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
    /// Starts audio capture again with the config's tracks and volumes. An
    /// error says what of it does not record; the rest does.
    fn restart_audio(&mut self, config: &ScytheConfig) -> Reply;
    /// Whether a source of sound ended by itself, or did not start.
    fn audio_lost(&self) -> bool;
    /// Starts the lost sources again. Returns the tracks they belong to.
    fn revive_audio(&mut self) -> Vec<usize>;
    fn on_ac_power(&self) -> bool;
    fn notify(&mut self, title: &str, text: &str, icon: ToastIcon);
    fn rebind_hotkeys(&mut self, config: &ScytheConfig);
    /// Replaces this daemon with a new one. Does not return, except in tests.
    fn restart_daemon(&mut self, old: &ScytheConfig, new: &ScytheConfig);
}

pub(super) struct Daemon {
    state: Arc<DaemonState>,
    capture_wanted: Arc<AtomicBool>,
    audio_chunks: Sender<Chunk>,
    audio: Option<AudioCapture>,
    /// Threads finishing files.
    writers: Vec<JoinHandle<()>>,
}

impl Daemon {
    pub(super) fn new(state: Arc<DaemonState>, capture_wanted: Arc<AtomicBool>, audio_chunks: Sender<Chunk>) -> Self {
        Self { state, capture_wanted, audio_chunks, audio: None, writers: Vec::new() }
    }

    fn in_background(&mut self, work: impl FnOnce() + Send + 'static) {
        self.writers.retain(|writer| !writer.is_finished());
        self.writers.push(std::thread::spawn(move || {
            work();
            super::trim_memory();
        }));
    }

    /// Starts audio capture. The chunks go to `audio_chunks`. An error says
    /// what of it does not record.
    pub(super) fn start_audio(&mut self, config: &ScytheConfig) -> Reply {
        // The old capture stops first, so the two do not mix.
        self.audio = None;
        let capture = AudioCapture::start(&AudioOptions::from_config(config), &self.state.audio_levels, self.audio_chunks.clone());
        let problem = capture.problem();
        self.audio = Some(capture);
        problem.map_or(Ok(()), Err)
    }
}

impl Host for Daemon {
    fn open_recording(&mut self, config: &ScytheConfig, params: &StreamParams) -> Result<Box<dyn PacketSink>, String> {
        let path = config.resolve_save_path(&ScytheConfig::format_video_filename("Recording", "mp4"));
        let file = Muxer::recording(&path, params).map_err(|e| format!("{}: {}", path, e))?;
        let note = Note::leave(&path);
        println!("Started normal recording to {}", path);
        Ok(Box::new(RecordingFile { file, note }))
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

    fn restart_audio(&mut self, config: &ScytheConfig) -> Reply {
        self.start_audio(config)
    }

    fn audio_lost(&self) -> bool {
        self.audio.as_ref().is_some_and(AudioCapture::has_ended)
    }

    fn revive_audio(&mut self) -> Vec<usize> {
        self.audio.as_mut().map(AudioCapture::revive).unwrap_or_default()
    }

    fn on_ac_power(&self) -> bool {
        ScytheConfig::is_ac_power_connected()
    }

    fn notify(&mut self, title: &str, text: &str, icon: ToastIcon) {
        crate::overlay::show_shadowplay_toast(title, text, icon);
    }

    fn rebind_hotkeys(&mut self, config: &ScytheConfig) {
        #[cfg(target_os = "linux")]
        crate::hotkey_binding::apply(config);
        #[cfg(not(target_os = "linux"))]
        let _ = config;
    }

    fn restart_daemon(&mut self, _old: &ScytheConfig, _new: &ScytheConfig) {
        // Binds in a compositor would outlive this process, and the new
        // daemon does not know them.
        #[cfg(target_os = "linux")]
        crate::hotkey_binding::stop();
        // The new daemon would not know that it has to end this.
        self.audio = None;
        super::lifecycle::restart();
    }
}
