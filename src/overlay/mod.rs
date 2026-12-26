//! The overlay. One process stays loaded and hidden, so opening it only
//! takes making a window and drawing one frame.

#[cfg(target_os = "linux")]
mod clipboard;
mod controls;
mod home;
mod look;
mod pages;
#[cfg(target_os = "linux")]
mod server;
#[cfg(target_os = "linux")]
mod shell;
#[cfg(test)]
mod tests;

pub use crate::ipc::ToastIcon;

use crate::config::ScytheConfig;
use crate::ipc::{Command, DaemonStatus, OverlayMessage};
use egui::{Align2, Rect, Vec2, pos2, vec2};
use look::*;
use pages::Page;
use std::time::{Duration, Instant};

/// The size of a notification, in points.
pub(crate) const TOAST_SIZE: Vec2 = Vec2::new(400.0, 72.0);
const TOAST_TIME: Duration = Duration::from_millis(2800);

/// Runs the overlay process until it is told to quit. Returns at once if one
/// is running already.
#[cfg(target_os = "linux")]
pub fn run() -> Result<(), String> {
    let Some(server) = server::Server::claim()? else { return Ok(()) };
    let (wakes, events) = smithay_client_toolkit::reexports::calloop::channel::channel();
    server.listen(move |message, at| wakes.send(shell::Wake::Message(message, at)).is_ok());
    shell::run(Overlay::new(), events)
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
    /// What was asked for and has to be carried out.
    asked: Vec<Ask>,
}

impl Overlay {
    pub(crate) fn new() -> Self {
        let config = ScytheConfig::load();
        Self { draft: config.clone(), config, ..Self::default() }
    }

    /// Takes in a message. Returns whether to quit.
    pub(crate) fn receive(&mut self, message: OverlayMessage) -> bool {
        match message {
            OverlayMessage::Toggle => self.open = !self.open,
            OverlayMessage::Show => self.open = true,
            OverlayMessage::Hide => self.hide(),
            OverlayMessage::Toast { title, text, icon } => {
                self.toast = Some(Toast { title, text, icon, since: Instant::now() });
            }
            OverlayMessage::Quit => return true,
        }
        false
    }

    pub(crate) fn hide(&mut self) {
        self.open = false;
        self.page = None;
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
            Ask::Home => self.page = None,
            Ask::Open(page) => self.page = Some(page),
            other => self.asked.push(other),
        }
    }

    pub(crate) fn main_ui(&mut self, ui: &mut egui::Ui) {
        // The whole window, whatever margins the area we are given has.
        let screen = ui.ctx().content_rect();
        ui.set_clip_rect(screen);
        let look = Look::new(accent(&self.draft.accent_color), screen.size());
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

        match self.page {
            None => self.home(ui, look, screen),
            Some(page) => self.page(ui, look, screen, page),
        }
        if response.clicked() {
            self.hide();
        } else if ui.input(|input| input.key_pressed(egui::Key::Escape)) {
            match self.page.take() {
                Some(_) => ui.ctx().request_repaint(),
                None => self.hide(),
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
