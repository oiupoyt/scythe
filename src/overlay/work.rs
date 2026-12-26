//! What the overlay does outside its window: talking to the recorder and
//! writing files. Nothing here may be waited for while drawing, so it runs on
//! other threads and comes back as an `Event`.

use crate::config::{ConfigPatch, ScytheConfig};
use crate::ipc::{self, Command, DaemonStatus, ToastIcon};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::Duration;

#[derive(Debug, Clone)]
pub(super) enum Job {
    /// Has the recorder do something, and says `done` once it has.
    Tell { command: Command, title: &'static str, done: String, icon: ToastIcon },
    /// Writes settings and has the recorder take them over.
    Save(ConfigPatch),
    Screenshot(Box<ScytheConfig>),
    StartRecorder,
}

#[derive(Debug)]
pub(crate) enum Event {
    /// What the recorder is doing. None if it does not answer.
    Status(Option<Box<DaemonStatus>>),
    /// How a job went: what to say, or why it failed.
    Done { title: &'static str, result: Result<String, String>, icon: ToastIcon },
    /// The settings as they are in the file now.
    Config(Box<ScytheConfig>),
}

pub(super) trait Work {
    fn run(&mut self, job: Job);
    /// Whether anybody looks at the overlay. The recorder is only asked how
    /// it is doing while somebody does.
    fn watch(&mut self, watched: bool);
}

/// How often the recorder is asked while the overlay is open.
const ASK_EVERY: Duration = Duration::from_millis(200);

/// How long a closed overlay takes to be gone from the screen, so it is not
/// in the screenshot.
const GONE_AFTER: Duration = Duration::from_millis(150);

type Watched = Arc<(Mutex<bool>, Condvar)>;

pub(super) struct System {
    events: Arc<dyn Fn(Event) + Send + Sync>,
    /// Settings are written one after another, so a reload never overtakes
    /// the change it is about. Nothing slow may go here.
    saves: Sender<ConfigPatch>,
    watched: Watched,
}

impl System {
    pub(super) fn new(events: impl Fn(Event) + Send + Sync + 'static) -> Self {
        let events: Arc<dyn Fn(Event) + Send + Sync> = Arc::new(events);
        let (saves, patches) = channel::<ConfigPatch>();
        let report = events.clone();
        std::thread::spawn(move || patches.into_iter().for_each(|patch| report(save(&patch))));

        let watched = Watched::default();
        let (report, watching) = (events.clone(), watched.clone());
        std::thread::spawn(move || feed(&watching, || ipc::query_status().ok(), |status| report(Event::Status(status.map(Box::new)))));
        Self { events, saves, watched }
    }
}

impl Work for System {
    fn run(&mut self, job: Job) {
        let events = self.events.clone();
        match job {
            Job::Save(patch) => {
                let _ = self.saves.send(patch);
            }
            Job::Tell { command, title, done, icon } => {
                std::thread::spawn(move || {
                    let result = ipc::send_command(command).map(|()| done).map_err(|e| e.to_string());
                    events(Event::Done { title, result, icon });
                });
            }
            Job::Screenshot(config) => {
                std::thread::spawn(move || {
                    std::thread::sleep(GONE_AFTER);
                    let name = |path: std::path::PathBuf| path.file_name().unwrap_or_default().to_string_lossy().to_string();
                    let result = crate::screenshot::take(&config).map(name);
                    events(Event::Done { title: "SCREENSHOT", result, icon: ToastIcon::Screenshot });
                });
            }
            Job::StartRecorder => crate::platform::spawn_detached(crate::platform::self_command().arg("daemon")),
        }
    }

    fn watch(&mut self, watched: bool) {
        *self.watched.0.lock().unwrap_or_else(PoisonError::into_inner) = watched;
        self.watched.1.notify_all();
    }
}

fn save(patch: &ConfigPatch) -> Event {
    match ScytheConfig::update(patch) {
        Ok(config) => {
            if ["autostart_replay", "autostart_overlay"].iter().any(|setting| patch.changes(setting)) {
                crate::autostart::apply(config.autostart_replay, config.autostart_overlay);
            }
            // Not waited for: a new target or codec restarts the recorder.
            let _ = ipc::start_command(Command::ReloadConfig);
            Event::Config(Box::new(config))
        }
        Err(e) => Event::Done { title: "SETTINGS", result: Err(e.to_string()), icon: ToastIcon::Error },
    }
}

/// Reports the status whenever it changes, while `watched` is set. Sleeps
/// without waking up otherwise.
fn feed(watched: &Watched, mut ask: impl FnMut() -> Option<DaemonStatus>, report: impl Fn(Option<DaemonStatus>)) {
    let (watching, changed) = &**watched;
    let mut last = None;
    loop {
        let mut watching = watching.lock().unwrap_or_else(PoisonError::into_inner);
        while !*watching {
            last = None;
            watching = changed.wait(watching).unwrap_or_else(PoisonError::into_inner);
        }
        drop(watching);
        let mut status = ask();
        if let Some(status) = &mut status {
            // Sound levels change all the time, and nothing shows them here.
            (status.mic_level_peak, status.system_level_peak) = (0.0, 0.0);
        }
        let seen = serde_json::to_string(&status).unwrap_or_default();
        if last.as_ref() != Some(&seen) {
            last = Some(seen);
            report(status);
        }
        std::thread::sleep(ASK_EVERY);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    /// A redraw for every answer would keep the GPU busy while nothing
    /// changes, and asking while hidden would wake the processor for nobody.
    #[test]
    fn test_the_recorder_is_asked_only_while_watched_and_only_news_is_told() {
        let watched = Watched::default();
        let asked = Arc::new(AtomicU32::new(0));
        let (tell, told) = channel();
        let (watching, count) = (watched.clone(), asked.clone());
        std::thread::spawn(move || {
            let ask = || {
                // Starts to record at the third question.
                let recording = count.fetch_add(1, Ordering::SeqCst) >= 2;
                let level = count.load(Ordering::SeqCst) as f32;
                Some(DaemonStatus { is_recording: recording, mic_level_peak: level, ..DaemonStatus::default() })
            };
            feed(&watching, ask, |status| {
                let _ = tell.send(status.unwrap().is_recording);
            });
        });
        std::thread::sleep(ASK_EVERY * 2);
        assert_eq!(asked.load(Ordering::SeqCst), 0, "asked while nobody was looking");

        *watched.0.lock().unwrap() = true;
        watched.1.notify_all();
        let news: Vec<bool> = std::iter::from_fn(|| told.recv_timeout(ASK_EVERY * 5).ok()).collect();
        assert_eq!(news, [false, true]);
    }
}
