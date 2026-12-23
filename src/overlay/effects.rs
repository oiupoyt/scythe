//! Everything the overlay does outside its own window: writing the config,
//! talking to the recorder, running programs and touching files.
//!
//! Drawing code only calls `Effects::run`, which returns at once. Whatever
//! takes time runs on another thread and comes back as an `Event`.

use super::*;
use crate::config::ConfigPatch;
use crate::updater::{ReleaseInfo, UpdateStatus};
use std::thread::JoinHandle;

#[derive(Debug, Clone)]
pub(crate) enum Effect {
    /// Has the recorder do something, and shows `done` once it has.
    Tell { command: Command, title: &'static str, done: String, icon: ToastIcon },
    StartRecorder,
    /// Writes settings to the config file and has the recorder reload it.
    UpdateConfig(ConfigPatch),
    /// Reads the config file again; another process may have changed it.
    ReadConfig,
    TakeScreenshot(Box<ScytheConfig>),
    ListClips(String),
    ProbeClip(PathBuf),
    TrimClip { path: PathBuf, start: f32, end: f32 },
    DeleteClip(PathBuf),
    PlayClip(PathBuf),
    OpenFolder(PathBuf),
    PickFolder { current: String, target: FolderTarget },
    PlayChime,
    CheckForUpdate,
    InstallUpdate(Box<ReleaseInfo>),
    /// Starts Scythe again, after an update.
    Restart,
    /// Ends the overlay once pending config writes are done.
    Exit,
}

#[derive(Debug)]
pub(crate) enum Event {
    Status(DaemonStatus),
    /// How a command went: what to show, or why it failed.
    Told { title: &'static str, result: Result<String, String>, icon: ToastIcon },
    AcPower(bool),
    ConfigRead(Box<ScytheConfig>),
    ConfigNotSaved(String),
    /// The saved file's name, or why there is none.
    ScreenshotTaken(Result<String, String>),
    ClipsListed(Vec<VideoClipInfo>),
    ClipProbed { path: PathBuf, seconds: f32 },
    ClipTrimmed(Result<String, String>),
    ClipDeleted(Result<String, String>),
    /// None when the dialog was cancelled.
    FolderPicked(FolderTarget, Option<String>),
    /// The menu key was pressed again, or the session ends.
    CloseRequested,
}

pub(crate) trait Effects {
    fn run(&mut self, effect: Effect);
}

/// Runs jobs one after another on its own thread, so a reload command never
/// overtakes the config write it announces. No job may wait for the recorder
/// to finish something: the settings behind it would be lost if the overlay
/// was closed meanwhile.
struct JobQueue {
    jobs: Option<Sender<Box<dyn FnOnce() + Send>>>,
    worker: JoinHandle<()>,
}

impl JobQueue {
    fn new() -> Self {
        let (jobs, queued) = channel::<Box<dyn FnOnce() + Send>>();
        let worker = std::thread::spawn(move || {
            for job in queued {
                job();
            }
        });
        Self { jobs: Some(jobs), worker }
    }

    fn push(&self, job: impl FnOnce() + Send + 'static) {
        if let Some(jobs) = &self.jobs {
            let _ = jobs.send(Box::new(job));
        }
    }

    /// Takes no more jobs and waits for the queued ones, up to `limit`.
    fn finish(&mut self, limit: Duration) {
        self.jobs = None;
        wait_for(std::slice::from_ref(&self.worker), limit);
    }
}

/// Waits until all threads have ended, up to `limit`.
fn wait_for(threads: &[JoinHandle<()>], limit: Duration) {
    let deadline = Instant::now() + limit;
    while !threads.iter().all(JoinHandle::is_finished) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// How long exiting waits for config writes, and then for files.
const EXIT_WAIT: Duration = Duration::from_secs(3);

/// The real thing. Tests use a recorder instead.
pub(crate) struct SystemEffects {
    events: Sender<Event>,
    update_status: Arc<std::sync::Mutex<UpdateStatus>>,
    queue: JobQueue,
    /// Threads writing files.
    writers: Vec<JoinHandle<()>>,
}

impl SystemEffects {
    pub(crate) fn new(events: Sender<Event>, update_status: Arc<std::sync::Mutex<UpdateStatus>>) -> Self {
        Self { events, update_status, queue: JobQueue::new(), writers: Vec::new() }
    }

    fn in_background(&self, work: impl FnOnce() -> Event + Send + 'static) -> JoinHandle<()> {
        let events = self.events.clone();
        std::thread::spawn(move || {
            let _ = events.send(work());
        })
    }

    /// Finishes what must not be cut off when the process ends.
    fn finish(&mut self) {
        self.queue.finish(EXIT_WAIT);
        wait_for(&self.writers, EXIT_WAIT);
    }
}

impl Effects for SystemEffects {
    fn run(&mut self, effect: Effect) {
        match effect {
            Effect::Tell { command, title, done, icon } => {
                let events = self.events.clone();
                self.queue.push(move || {
                    let sent = ipc::start_command(command);
                    std::thread::spawn(move || {
                        let result = sent.and_then(ipc::Pending::wait).map(|()| done).map_err(|e| e.to_string());
                        let _ = events.send(Event::Told { title, result, icon });
                    });
                });
            }
            Effect::StartRecorder => spawn_daemon_process(),
            Effect::UpdateConfig(patch) => {
                let events = self.events.clone();
                self.queue.push(move || {
                    let _ = events.send(match ScytheConfig::update(&patch) {
                        Ok(config) => {
                            apply_autostart(&patch, &config);
                            let _ = ipc::start_command(Command::ReloadConfig);
                            Event::ConfigRead(Box::new(config))
                        }
                        Err(e) => Event::ConfigNotSaved(e.to_string()),
                    });
                });
            }
            Effect::ReadConfig => {
                let events = self.events.clone();
                self.queue.push(move || {
                    let _ = events.send(Event::ConfigRead(Box::new(ScytheConfig::load())));
                });
            }
            Effect::TakeScreenshot(config) => {
                let writer = self.in_background(move || Event::ScreenshotTaken(crate::screenshot::take(&config).map(|path| file_name(&path))));
                self.writers.push(writer);
            }
            Effect::ListClips(folder) => {
                self.in_background(move || Event::ClipsListed(scan_recordings(&folder)));
            }
            Effect::ProbeClip(path) => {
                self.in_background(move || {
                    let seconds = probe_duration_sec(&path);
                    Event::ClipProbed { path, seconds }
                });
            }
            Effect::TrimClip { path, start, end } => {
                let writer = self.in_background(move || Event::ClipTrimmed(trim_clip(&path, start, end).map(|copy| file_name(&copy))));
                self.writers.push(writer);
            }
            Effect::DeleteClip(path) => {
                self.in_background(move || {
                    let name = file_name(&path);
                    Event::ClipDeleted(std::fs::remove_file(&path).map(|()| name).map_err(|e| e.to_string()))
                });
            }
            Effect::PlayClip(path) => play_clip(&path),
            Effect::OpenFolder(path) => open_folder(&path),
            Effect::PickFolder { current, target } => {
                self.in_background(move || Event::FolderPicked(target, pick_folder(&current)));
            }
            Effect::PlayChime => play_chime(),
            Effect::CheckForUpdate => crate::updater::spawn_update_check(self.update_status.clone()),
            Effect::InstallUpdate(release) => crate::updater::spawn_auto_update(*release, self.update_status.clone()),
            Effect::Restart => {
                self.finish();
                crate::updater::restart_application();
            }
            Effect::Exit => {
                self.finish();
                ipc::clean_overlay_pid();
                std::process::exit(0);
            }
        }
    }
}

/// Has the overlay close itself when it is told to, which is how the menu key
/// closes it. Ending at once would lose what was changed in Settings.
#[cfg(unix)]
pub(crate) fn close_on_signal(events: Sender<Event>, ctx: egui::Context) {
    use tokio::signal::unix::{SignalKind, signal};
    std::thread::spawn(move || {
        let Ok(runtime) = tokio::runtime::Builder::new_current_thread().enable_all().build() else { return };
        let told = runtime.block_on(async {
            match signal(SignalKind::terminate()) {
                Ok(mut signal) => signal.recv().await.is_some(),
                Err(_) => false,
            }
        });
        if told {
            let _ = events.send(Event::CloseRequested);
            ctx.request_repaint();
            // A compositor draws no frames for a window nobody sees, and
            // without frames the overlay cannot react.
            std::thread::sleep(EXIT_WAIT * 2);
            std::process::exit(0);
        }
    });
}

/// Brings login autostart in line with the config when a patch changed it.
fn apply_autostart(patch: &ConfigPatch, config: &ScytheConfig) {
    if !(patch.changes("autostart_replay") || patch.changes("autostart_overlay")) {
        return;
    }
    crate::autostart::apply(config.autostart_replay, config.autostart_overlay);
    if patch.changes("autostart_replay") && config.autostart_replay {
        spawn_daemon_process();
    }
}

fn file_name(path: &std::path::Path) -> String {
    path.file_name().unwrap_or_default().to_string_lossy().to_string()
}

/// How often the status poller asks the recorder for its state.
pub(crate) const STATUS_POLL_INTERVAL: Duration = Duration::from_millis(150);
/// Every how many status polls the AC adapter is looked at: about once a
/// second.
const POLLS_PER_AC_CHECK: u32 = 7;

/// Reports the recorder's status and the AC adapter for as long as someone
/// listens.
pub(crate) fn spawn_status_poller(events: Sender<Event>) {
    std::thread::spawn(move || {
        for poll in (0..POLLS_PER_AC_CHECK).cycle() {
            if poll == 0 && events.send(Event::AcPower(ScytheConfig::is_ac_power_connected())).is_err() {
                return;
            }
            if let Ok(status) = ipc::query_status()
                && events.send(Event::Status(status)).is_err()
            {
                return;
            }
            std::thread::sleep(STATUS_POLL_INTERVAL);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The reload used to be sent from its own thread and could reach the
    /// recorder before the config was on disk.
    #[test]
    fn test_queued_jobs_run_in_order_and_finish_waits_for_them() {
        let (done, results) = channel();
        let mut queue = JobQueue::new();
        for i in 0..5u64 {
            let done = done.clone();
            queue.push(move || {
                std::thread::sleep(Duration::from_millis(20 - i * 4));
                done.send(i).unwrap();
            });
        }
        queue.finish(Duration::from_secs(5));
        assert_eq!(results.try_iter().collect::<Vec<_>>(), vec![0, 1, 2, 3, 4]);
    }

    /// Closing the overlay must not hang on a recorder that does not answer.
    #[test]
    fn test_finish_gives_up_after_its_limit() {
        let mut queue = JobQueue::new();
        queue.push(|| std::thread::sleep(Duration::from_secs(20)));
        let start = Instant::now();
        queue.finish(Duration::from_millis(100));
        assert!(start.elapsed() < Duration::from_secs(5));
    }
}
