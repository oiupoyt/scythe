//! The overlay. One process stays loaded and hidden, so opening it only
//! takes making a window and drawing one frame.

#[cfg(target_os = "linux")]
mod clipboard;
#[cfg(target_os = "linux")]
mod server;
#[cfg(target_os = "linux")]
mod shell;

pub use crate::ipc::ToastIcon;

use crate::ipc::OverlayMessage;
use egui::{Color32, FontId, Vec2};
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

/// What the overlay is showing.
#[derive(Default)]
pub(crate) struct Overlay {
    open: bool,
    toast: Option<Toast>,
}

impl Overlay {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Takes in a message. Returns whether to quit.
    pub(crate) fn receive(&mut self, message: OverlayMessage) -> bool {
        match message {
            OverlayMessage::Toggle => self.open = !self.open,
            OverlayMessage::Show => self.open = true,
            OverlayMessage::Hide => self.open = false,
            OverlayMessage::Toast { title, text, icon } => {
                self.toast = Some(Toast { title, text, icon, since: Instant::now() });
            }
            OverlayMessage::Quit => return true,
        }
        false
    }

    pub(crate) fn hide(&mut self) {
        self.open = false;
    }

    /// Whether the overlay, or a notification, should be on screen.
    pub(crate) fn shows(&self, toast: bool) -> bool {
        if toast { self.toast.as_ref().is_some_and(|toast| toast.since.elapsed() < TOAST_TIME) } else { self.open }
    }

    pub(crate) fn main_ui(&mut self, ui: &mut egui::Ui) {
        let screen = ui.max_rect();
        ui.painter().rect_filled(screen, 0.0, Color32::from_black_alpha(120));
        ui.painter().text(screen.center(), egui::Align2::CENTER_CENTER, "Scythe", FontId::proportional(32.0), Color32::WHITE);
        if ui.input(|input| input.key_pressed(egui::Key::Escape) || input.pointer.any_click()) {
            self.hide();
        }
    }

    pub(crate) fn toast_ui(&mut self, ui: &mut egui::Ui) {
        let Some(toast) = &self.toast else { return };
        let area = ui.max_rect();
        ui.painter().rect_filled(area, 0.0, Color32::BLACK);
        let text = format!("{}: {} {:?}", toast.title, toast.text, toast.icon);
        ui.painter().text(area.center(), egui::Align2::CENTER_CENTER, text, FontId::proportional(16.0), Color32::WHITE);
        ui.ctx().request_repaint_after(TOAST_TIME.saturating_sub(toast.since.elapsed()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_messages_open_and_close_the_overlay() {
        let mut overlay = Overlay::new();
        assert!(!overlay.shows(false), "a fresh overlay must start hidden");
        for (message, open) in [
            (OverlayMessage::Toggle, true),
            (OverlayMessage::Toggle, false),
            (OverlayMessage::Show, true),
            (OverlayMessage::Show, true),
            (OverlayMessage::Hide, false),
        ] {
            assert!(!overlay.receive(message));
            assert_eq!(overlay.shows(false), open);
        }
        assert!(overlay.receive(OverlayMessage::Quit));
    }

    #[test]
    fn test_a_notification_does_not_open_the_overlay() {
        let mut overlay = Overlay::new();
        overlay.receive(OverlayMessage::Toast { title: "REPLAY".into(), text: "Saved".into(), icon: ToastIcon::Save });
        assert_eq!((overlay.shows(true), overlay.shows(false)), (true, false));
    }

    #[test]
    fn test_folder_label_is_the_last_folder_name() {
        assert_eq!(folder_label("/home/user/Videos"), "Videos");
        assert_eq!(folder_label("/home/user/my stuff/clips/"), "clips");
        assert_eq!(folder_label("  /mnt/games  "), "games");
    }
}
