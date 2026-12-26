//! What the overlay does outside its window: talking to the recorder and
//! writing files. Nothing here may be waited for while drawing, so it runs on
//! other threads and comes back as an `Event`.

use super::clips::{self, Clip};
use crate::capture::audio::Recordable;
use crate::capture::target::{Monitor, WindowInfo};
use crate::config::{ConfigPatch, ScytheConfig};
use crate::ipc::{self, Command, DaemonStatus, ToastIcon};
use crate::updater::{ReleaseInfo, UpdateStatus};
use std::path::{Path, PathBuf};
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
    /// Listens to controllers, or stops.
    Controller(bool),
    OpenFolder(PathBuf),
    /// Lists what sound can be recorded.
    ListSound,
    /// Lists the screens and windows that can be recorded, where the
    /// desktop does not ask by itself.
    ListTargets,
    ListClips(PathBuf),
    /// Finds out about a clip.
    LookAt(PathBuf),
    Play(PathBuf),
    Cut { path: PathBuf, start: f32, end: f32 },
    Delete(PathBuf),
    CheckUpdate,
    Update(Box<ReleaseInfo>),
    /// Starts the program again after an update, recorder included.
    Restart,
}

#[derive(Debug)]
pub(crate) enum Event {
    /// What the recorder is doing. None if it does not answer.
    Status(Option<Box<DaemonStatus>>),
    /// How a job went: what to say, or why it failed.
    Done { title: &'static str, result: Result<String, String>, icon: ToastIcon },
    /// The settings as they are in the file now.
    Config(Box<ScytheConfig>),
    /// A controller asks for what this key does.
    Step(egui::Key),
    Sound(Recordable),
    Targets { screens: Vec<Monitor>, windows: Vec<WindowInfo> },
    Clips(Vec<Clip>),
    Clip { path: PathBuf, seconds: Option<f32>, image: Option<egui::ColorImage> },
    Update(UpdateStatus),
}

/// How closely the recorder is watched.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Watch {
    /// Nobody looks at the overlay.
    #[default]
    Not,
    State,
    /// Sound levels are on screen, and they change all the time.
    Levels,
}

pub(super) trait Work {
    fn run(&mut self, job: Job);
    /// The recorder is only asked how it is doing while somebody looks.
    fn watch(&mut self, watch: Watch);
}

/// How often the recorder is asked while the overlay is open.
const ASK_EVERY: Duration = Duration::from_millis(200);
const LEVELS_EVERY: Duration = Duration::from_millis(50);

/// How long a closed overlay takes to be gone from the screen, so it is not
/// in the screenshot.
const GONE_AFTER: Duration = Duration::from_millis(150);

type Watched = Arc<(Mutex<Watch>, Condvar)>;

pub(super) struct System {
    events: Arc<dyn Fn(Event) + Send + Sync>,
    /// Settings are written one after another, so a reload never overtakes
    /// the change it is about. Nothing slow may go here.
    saves: Sender<ConfigPatch>,
    watched: Watched,
    #[cfg(target_os = "linux")]
    controllers: Option<crate::controller::Controllers>,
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
        Self {
            events,
            saves,
            watched,
            #[cfg(target_os = "linux")]
            controllers: None,
        }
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
            #[cfg(target_os = "linux")]
            Job::Controller(on) => {
                self.controllers = None;
                if on {
                    // Why not, if not, is in the recorder's status.
                    self.controllers = crate::controller::navigate(move |step| events(Event::Step(key_for(step)))).ok();
                }
            }
            #[cfg(not(target_os = "linux"))]
            Job::Controller(_) => {}
            Job::OpenFolder(folder) => {
                let _ = std::fs::create_dir_all(&folder);
                crate::platform::spawn_detached(std::process::Command::new("xdg-open").arg(folder));
            }
            Job::ListSound => {
                std::thread::spawn(move || {
                    if let Ok(sound) = crate::capture::audio::recordable() {
                        events(Event::Sound(sound));
                    }
                });
            }
            Job::ListTargets => {
                std::thread::spawn(move || {
                    #[cfg(target_os = "linux")]
                    let ours = crate::session::current() == Some(crate::session::Session::X11);
                    #[cfg(not(target_os = "linux"))]
                    let ours = true;
                    let screens = if ours { crate::capture::list_screens() } else { Vec::new() };
                    let windows = if ours { crate::capture::list_windows() } else { Vec::new() };
                    events(Event::Targets { screens, windows });
                });
            }
            Job::ListClips(folder) => {
                std::thread::spawn(move || events(Event::Clips(clips::list(&folder))));
            }
            Job::LookAt(path) => {
                std::thread::spawn(move || {
                    let seconds = clips::length(&path);
                    let image = clips::still(&path, seconds.unwrap_or(0.0).min(2.0) * 0.5);
                    events(Event::Clip { path, seconds, image });
                });
            }
            Job::Play(path) => crate::platform::spawn_detached(std::process::Command::new("xdg-open").arg(path)),
            Job::Cut { path, start, end } => {
                std::thread::spawn(move || {
                    let result = clips::cut(&path, start, end).map(|copy| format!("Saved {}", clips::file_name(&copy)));
                    changed(&*events, &path, result, ToastIcon::Save);
                });
            }
            Job::Delete(path) => {
                std::thread::spawn(move || {
                    let result = std::fs::remove_file(&path).map(|()| "Deleted".to_string()).map_err(|e| e.to_string());
                    changed(&*events, &path, result, ToastIcon::Info);
                });
            }
            Job::CheckUpdate => {
                std::thread::spawn(move || follow(&*events, crate::updater::spawn_update_check));
            }
            Job::Update(release) => {
                std::thread::spawn(move || follow(&*events, |status| crate::updater::spawn_auto_update(*release, status)));
            }
            Job::Restart => restart(),
        }
    }

    fn watch(&mut self, watch: Watch) {
        *self.watched.0.lock().unwrap_or_else(PoisonError::into_inner) = watch;
        self.watched.1.notify_all();
    }
}

/// The key that does what a controller asks for.
#[cfg(target_os = "linux")]
fn key_for(step: crate::controller::Navigation) -> egui::Key {
    use crate::controller::Navigation;
    match step {
        Navigation::Up => egui::Key::ArrowUp,
        Navigation::Down => egui::Key::ArrowDown,
        Navigation::Left => egui::Key::ArrowLeft,
        Navigation::Right => egui::Key::ArrowRight,
        Navigation::Confirm => egui::Key::Enter,
        Navigation::Back => egui::Key::Escape,
    }
}

/// Says how a change to a clip went, and lists its folder again.
fn changed(events: &dyn Fn(Event), path: &Path, result: Result<String, String>, icon: ToastIcon) {
    events(Event::Done { title: "CLIPS", result, icon });
    events(Event::Clips(clips::list(path.parent().unwrap_or(Path::new(".")))));
}

/// Becomes the new version. The window, the socket and the lock go with this
/// one.
fn restart() {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        crate::daemon::replace_running();
        // The path of the running program is inside the old image.
        let mut program = match std::env::var_os("APPIMAGE") {
            Some(image) => std::process::Command::new(image),
            None => crate::platform::self_command(),
        };
        eprintln!("Could not start the new version: {}", program.arg("overlay").exec());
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
        while *watching == Watch::Not {
            last = None;
            watching = changed.wait(watching).unwrap_or_else(PoisonError::into_inner);
        }
        let levels = *watching == Watch::Levels;
        drop(watching);
        let mut status = ask();
        if let Some(status) = &mut status
            && !levels
        {
            // Sound levels change all the time, and nothing shows them here.
            (status.mic_level_peak, status.system_level_peak) = (0.0, 0.0);
        }
        let seen = serde_json::to_string(&status).unwrap_or_default();
        if last.as_ref() != Some(&seen) {
            last = Some(seen);
            report(status);
        }
        std::thread::sleep(if levels { LEVELS_EVERY } else { ASK_EVERY });
    }
}

/// Reports an update's progress until it is over.
fn follow(events: &dyn Fn(Event), start: impl FnOnce(Arc<Mutex<UpdateStatus>>)) {
    let status = Arc::new(Mutex::new(UpdateStatus::Idle));
    start(status.clone());
    let mut last = UpdateStatus::Idle;
    loop {
        let now = status.lock().unwrap_or_else(PoisonError::into_inner).clone();
        if now != last {
            last = now.clone();
            events(Event::Update(now));
        }
        if !matches!(last, UpdateStatus::Idle | UpdateStatus::Checking | UpdateStatus::Updating { .. }) {
            return;
        }
        std::thread::sleep(Duration::from_millis(100));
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

        *watched.0.lock().unwrap() = Watch::State;
        watched.1.notify_all();
        let news: Vec<bool> = std::iter::from_fn(|| told.recv_timeout(ASK_EVERY * 5).ok()).collect();
        assert_eq!(news, [false, true]);
    }
}
