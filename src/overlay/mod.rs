//! The overlay. One process stays loaded and hidden, so opening it only
//! takes making a window and drawing one frame.

#[cfg(target_os = "linux")]
mod clipboard;
mod clips;
mod controls;
mod home;
mod look;
mod pages;
mod region;
#[cfg(target_os = "linux")]
mod server;
#[cfg(target_os = "linux")]
mod shell;
#[cfg(test)]
mod tests;
mod work;

pub use crate::ipc::ToastIcon;

use crate::config::{ConfigPatch, ScytheConfig};
use crate::ipc::{Command, DaemonStatus, OverlayMessage};
use egui::{Align2, Rect, Vec2, pos2, vec2};
use crate::capture::audio::Recordable;
use crate::capture::target::{Monitor, WindowInfo};
use crate::hotkey::HotkeyAction;
use crate::updater::UpdateStatus;
use look::*;
use pages::Page;
use region::{Desktop, Picking};
use work::{Event, Job, Watch, Work};
use std::time::{Duration, Instant};

/// The size of a notification, in points.
pub(crate) const TOAST_SIZE: Vec2 = Vec2::new(400.0, 72.0);
const TOAST_TIME: Duration = Duration::from_millis(2800);
const CHECK_UPDATES_EVERY: Duration = Duration::from_secs(6 * 3600);

/// Runs the overlay process until it is told to quit. Returns at once if one
/// is running already.
#[cfg(target_os = "linux")]
pub fn run() -> Result<(), String> {
    let Some(server) = server::Server::claim()? else { return Ok(()) };
    let (wakes, events) = smithay_client_toolkit::reexports::calloop::channel::channel();
    let messages = wakes.clone();
    server.listen(move |message, at| messages.send(Wake::Message(message, at)).is_ok());
    let work = work::System::new(move |event| drop(wakes.send(Wake::Event(event))));
    shell::run(Overlay { work: Some(Box::new(work)), ..Overlay::default() }, events)
}

#[cfg(not(target_os = "linux"))]
pub fn run() -> Result<(), String> {
    Err("the new overlay does not run on Windows yet".to_string())
}

/// Shows a notification.
pub fn show_shadowplay_toast(title: &str, text: &str, icon: ToastIcon) {
    #[cfg(unix)]
    {
        let message = OverlayMessage::Toast { title: title.to_string(), text: text.to_string(), icon };
        if let Err(e) = crate::ipc::send_overlay_message(&message) {
            eprintln!("{}: {} (not shown: {})", title, text, e);
        }
    }
    #[cfg(not(unix))]
    println!("{}: {} ({:?})", title, text, icon);
}

/// The last component of a folder path, for messages like "Saved to Videos".
pub(crate) fn folder_label(folder: &str) -> String {
    let trimmed = folder.trim().trim_end_matches(['/', '\\']);
    std::path::Path::new(trimmed)
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| folder.trim().to_string())
}

/// Sets up fonts, for every window.
pub(crate) fn prepare(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::empty();
    let regular = egui::FontData::from_static(include_bytes!("../../assets/fonts/AdwaitaSans-Regular.ttf"));
    fonts.font_data.insert("regular".to_owned(), std::sync::Arc::new(regular));
    for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
        fonts.families.insert(family, vec!["regular".to_owned()]);
    }
    ctx.set_fonts(fonts);
    ctx.all_styles_mut(|style| style.visuals.panel_fill = egui::Color32::TRANSPARENT);
}

/// Gives what a closed window used back to the system.
pub(crate) fn return_memory() {
    #[cfg(target_os = "linux")]
    unsafe {
        libc::malloc_trim(0);
    }
}

/// With SCYTHE_TIMING set, says how long something took.
pub(crate) fn log_timing(what: &str, since: Instant) {
    if std::env::var_os("SCYTHE_TIMING").is_some() {
        eprintln!("timing: {} after {:.1} ms", what, since.elapsed().as_secs_f64() * 1000.0);
    }
}

/// What other threads tell the overlay.
pub(crate) enum Wake {
    Message(OverlayMessage, Instant),
    Event(Event),
}

struct Toast {
    title: String,
    text: String,
    icon: ToastIcon,
    since: Instant,
}

/// What a control asks for.
#[derive(Debug, Clone, PartialEq)]
enum Ask {
    Home,
    Open(Page),
    /// Has the recorder do something.
    Tell(Command),
    SetReplay(bool),
    Screenshot,
    StartRecorder,
    OpenFolder(std::path::PathBuf),
    CheckUpdate,
    Update,
    Restart,
}

/// What the overlay is showing.
#[derive(Default)]
pub(crate) struct Overlay {
    open: bool,
    toast: Option<Toast>,
    /// None is the first screen.
    page: Option<Page>,
    /// The settings as they are in the config file, and as being edited.
    config: ScytheConfig,
    draft: ScytheConfig,
    status: DaemonStatus,
    /// Whether the recorder answers.
    online: bool,
    /// The hotkey being changed, and whether a key alone was tried for it.
    listening: Option<HotkeyAction>,
    needs_modifier: bool,
    /// What sound can be recorded, once it is known.
    sound: Option<Recordable>,
    /// What can be recorded, where the desktop does not ask by itself.
    screens: Vec<Monitor>,
    windows: Vec<WindowInfo>,
    desktop: Desktop,
    picking: Option<Picking>,
    /// None until they have been listed.
    clips: Option<Vec<clips::Clip>>,
    selected: Option<clips::Selected>,
    update: UpdateStatus,
    update_checked: Option<Instant>,
    super_held: bool,
    /// Steps of a controller, as the keys that do the same.
    steps: Vec<egui::Key>,
    work: Option<Box<dyn Work>>,
}

impl Overlay {
    /// Takes in what another thread says. Returns whether to quit.
    pub(crate) fn wake(&mut self, wake: Wake) -> bool {
        match wake {
            Wake::Message(message, _) => return self.receive(message),
            Wake::Event(Event::Status(status)) => {
                self.online = status.is_some();
                self.status = status.map(|status| *status).unwrap_or_default();
            }
            Wake::Event(Event::Done { title, result, icon }) => match result {
                Ok(done) => self.notify(title, done, icon),
                Err(why) => self.notify(title, format!("Failed: {}", why), ToastIcon::Error),
            },
            Wake::Event(Event::Step(key)) => self.steps.push(key),
            Wake::Event(Event::Sound(sound)) => self.sound = Some(sound),
            Wake::Event(Event::Update(update)) => self.update = update,
            Wake::Event(Event::Targets { screens, windows }) => (self.screens, self.windows) = (screens, windows),
            Wake::Event(Event::Clips(clips)) => self.clips = Some(clips),
            Wake::Event(Event::Clip { path, seconds, image }) => {
                // An answer about a clip chosen before is of no use.
                if let Some(selected) = self.selected.as_mut().filter(|selected| selected.path == path) {
                    selected.seconds = seconds;
                    selected.image = image;
                    selected.end = seconds.unwrap_or(0.0);
                }
            }
            Wake::Event(Event::Config(config)) => {
                // What is being edited stays.
                if self.page.is_none() {
                    self.draft = (*config).clone();
                }
                self.config = *config;
            }
        }
        false
    }

    fn notify(&mut self, title: &str, text: String, icon: ToastIcon) {
        self.toast = Some(Toast { title: title.to_string(), text, icon, since: Instant::now() });
    }

    fn receive(&mut self, message: OverlayMessage) -> bool {
        match message {
            OverlayMessage::Toggle if self.open => self.hide(),
            OverlayMessage::Toggle | OverlayMessage::Show => self.show(),
            OverlayMessage::Hide => self.hide(),
            OverlayMessage::Toast { title, text, icon } => {
                self.notify(&title, text, icon);
            }
            OverlayMessage::Quit => return true,
        }
        false
    }

    fn show(&mut self) {
        if self.open {
            return;
        }
        self.open = true;
        // Until it is known, better no word than a false alarm.
        self.online = true;
        if let Some(work) = &mut self.work {
            // Another program may have changed the file.
            self.config = ScytheConfig::load();
            self.draft = self.config.clone();
            work.watch(Watch::State);
        }
        if self.config.controller_enabled {
            self.run(Job::Controller(true));
        }
        let due = self.update_checked.is_none_or(|at| at.elapsed() > CHECK_UPDATES_EVERY);
        if due && self.config.auto_check_updates && matches!(self.update, UpdateStatus::Idle | UpdateStatus::UpToDate { .. } | UpdateStatus::Failed(_)) {
            self.ask(Ask::CheckUpdate);
        }
    }

    pub(crate) fn hide(&mut self) {
        self.save();
        self.open = false;
        self.turn_to(None);
        self.steps.clear();
        if self.config.controller_enabled {
            self.run(Job::Controller(false));
        }
        if let Some(work) = &mut self.work {
            work.watch(Watch::Not);
        }
    }

    fn turn_to(&mut self, page: Option<Page>) {
        self.page = page;
        self.listening = None;
        let audio = page == Some(Page::Audio);
        if let Some(work) = &mut self.work {
            work.watch(if audio { Watch::Levels } else { Watch::State });
        }
        self.picking = None;
        self.selected = None;
        match page {
            Some(Page::Audio) => self.run(Job::ListSound),
            Some(Page::Record) => self.run(Job::ListTargets),
            Some(Page::Clips) => {
                let folder = ScytheConfig::expand_tilde(&self.config.output_directory);
                self.run(Job::ListClips(folder));
            }
            _ => {}
        }
    }

    fn run(&mut self, job: Job) {
        if let Some(work) = &mut self.work {
            work.run(job);
        }
    }

    /// Writes what was changed on a page. Leaving one does this, because a
    /// change can restart the recorder and should not for every step.
    fn save(&mut self) {
        let patch = ConfigPatch::between(&self.config, &self.draft);
        if !patch.is_empty() {
            self.config = self.draft.clone();
            self.run(Job::Save(patch));
        }
    }

    /// Whether the overlay, or a notification, should be on screen.
    pub(crate) fn shows(&self, toast: bool) -> bool {
        if toast { self.toast.as_ref().is_some_and(|toast| toast.since.elapsed() < TOAST_TIME) } else { self.open }
    }

    /// Why nothing can be recorded now.
    fn problem(&self) -> Option<String> {
        if self.online { self.status.problem.clone() } else { Some("The recorder is not running.".to_string()) }
    }

    fn ask(&mut self, ask: Ask) {
        match ask {
            Ask::Home => {
                self.save();
                self.turn_to(None);
            }
            Ask::Open(page) => {
                self.save();
                self.turn_to(Some(page));
            }
            Ask::SetReplay(on) => {
                self.draft.replay_enabled = on;
                // The recorder decides what is on, and the file may be out of
                // date: the change is written either way.
                self.config.replay_enabled = !on;
                self.save();
                self.status.is_replay_active = on;
            }
            Ask::Screenshot => {
                self.hide();
                self.run(Job::Screenshot(Box::new(self.config.clone())));
            }
            Ask::StartRecorder => self.run(Job::StartRecorder),
            Ask::OpenFolder(folder) => {
                // It opens in a window, which would be behind this one.
                self.hide();
                self.run(Job::OpenFolder(folder));
            }
            Ask::CheckUpdate => {
                self.update_checked = Some(Instant::now());
                self.run(Job::CheckUpdate);
            }
            Ask::Update => {
                if let UpdateStatus::Available(release) = &self.update {
                    let release = Box::new(release.clone());
                    self.run(Job::Update(release));
                }
            }
            Ask::Restart => self.run(Job::Restart),
            Ask::Tell(command) => {
                let saved = format!("Saved to {}", folder_label(&self.config.output_directory));
                let (title, done, icon) = match command {
                    Command::SaveReplay | Command::SaveReplayLast(_) => ("INSTANT REPLAY", saved, ToastIcon::Replay),
                    Command::StopRecording => ("RECORDING", saved, ToastIcon::Save),
                    Command::StartRecording => ("RECORDING", "Recording started".to_string(), ToastIcon::Record),
                    Command::PauseRecording => ("RECORDING", "Paused".to_string(), ToastIcon::Record),
                    Command::ResumeRecording => ("RECORDING", "Going on".to_string(), ToastIcon::Record),
                    Command::StartStreaming => ("LIVESTREAM", "You are live".to_string(), ToastIcon::Record),
                    Command::StopStreaming => ("LIVESTREAM", "Stream ended".to_string(), ToastIcon::Info),
                    _ => ("SCYTHE", "Done".to_string(), ToastIcon::Info),
                };
                self.run(Job::Tell { command, title, done, icon });
            }
        }
    }

    /// Where the window is on the desktop, and how many of its pixels make a
    /// point.
    pub(crate) fn set_desktop(&mut self, origin: (i32, i32), per_point: f32) {
        self.desktop = Desktop { origin, per_point };
    }

    /// Super is held or not, which egui does not say.
    pub(crate) fn set_super(&mut self, held: bool) {
        self.super_held = held;
    }

    /// Input that did not come from the window.
    pub(crate) fn take_events(&mut self) -> Vec<egui::Event> {
        let press = |key| [true, false].map(|pressed| egui::Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: egui::Modifiers::NONE });
        self.steps.drain(..).flat_map(press).collect()
    }

    pub(crate) fn main_ui(&mut self, ui: &mut egui::Ui) {
        // The whole window, whatever margins the area we are given has.
        let screen = ui.ctx().content_rect();
        ui.set_clip_rect(screen);
        let look = Look::new(accent(&self.draft.accent_color), screen.size());
        if self.picking.is_some() {
            return self.pick_region(ui, look, screen);
        }
        ui.painter().rect_filled(screen, 0.0, DIM);

        let bar = screen.with_max_y(screen.top() + look.px(56.0));
        ui.painter().rect_filled(bar, 0.0, TOP_BAR);
        let pictures = Pictures::of(ui.ctx());
        controls::picture(ui, &pictures.logo, pos2(bar.left() + look.px(32.0), bar.center().y), look.px(34.0), egui::Color32::WHITE);
        ui.painter().text(pos2(bar.left() + look.px(62.0), bar.center().y), Align2::LEFT_CENTER, "Scythe", look.font(19.0), TEXT);
        let close = Rect::from_min_max(pos2(bar.right() - bar.height(), bar.top()), bar.max);
        let response = controls::clickable(ui, close, "Close");
        if controls::is_lit(&response) {
            ui.painter().rect_filled(close, 0.0, RED);
        }
        controls::picture(ui, &pictures.close, close.center(), look.px(16.0), TEXT);

        let listening = self.listen(ui);
        // The arrows go from what has the focus, so something has to have it.
        let arrows = [egui::Key::ArrowUp, egui::Key::ArrowDown, egui::Key::ArrowLeft, egui::Key::ArrowRight];
        if ui.input(|input| arrows.iter().any(|key| input.key_pressed(*key))) && ui.memory(|memory| memory.focused().is_none()) {
            ui.memory_mut(|memory| memory.move_focus(egui::FocusDirection::Next));
        }
        match self.page {
            None => self.home(ui, look, screen),
            Some(page) => self.page(ui, look, screen, page),
        }
        if listening && !response.clicked() {
            return;
        }
        // While X11 windows have the keyboard, the recorder does not see its
        // hotkeys. The one that opened the overlay has to close it.
        if response.clicked() || ui.input(|input| pages::pressed(input, &self.config.menu_hotkey, self.super_held)) {
            self.hide();
        } else if ui.input(|input| input.key_pressed(egui::Key::Escape)) {
            if self.page.is_some() {
                self.ask(Ask::Home);
                ui.ctx().request_repaint();
            } else {
                self.hide();
            }
        }
    }

    pub(crate) fn toast_ui(&mut self, ui: &mut egui::Ui) {
        let look = Look::new(accent(&self.config.accent_color), vec2(1920.0, 1080.0));
        let pictures = Pictures::of(ui.ctx());
        let Some(toast) = &self.toast else { return };
        let area = ui.max_rect();
        let (icon, colour) = match toast.icon {
            ToastIcon::Record => (&pictures.record, RED),
            ToastIcon::Error => (&pictures.close, RED),
            ToastIcon::Replay | ToastIcon::Save => (&pictures.replay, look.accent),
            ToastIcon::Screenshot => (&pictures.screenshot, look.accent),
            ToastIcon::Cursor | ToastIcon::Info => (&pictures.settings, look.accent),
        };
        ui.painter().rect_filled(area, 0.0, TILE_ACTIVE);
        ui.painter().rect_filled(area.with_max_x(area.left() + 4.0), 0.0, colour);
        controls::picture(ui, icon, pos2(area.left() + 40.0, area.center().y), 32.0, TEXT);
        let text = pos2(area.left() + 74.0, area.center().y);
        ui.painter().text(text - vec2(0.0, 1.0), Align2::LEFT_BOTTOM, &toast.title, look.note(), TEXT_DIM);
        ui.painter().text(text + vec2(0.0, 1.0), Align2::LEFT_TOP, &toast.text, look.body(), TEXT);
        ui.ctx().request_repaint_after(TOAST_TIME.saturating_sub(toast.since.elapsed()));
    }
}
