//! The overlay's state, its settings and its main loop.

use super::*;
use crate::config::ConfigPatch;
use crate::updater::UpdateStatus;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShadowPlayView {
    MainHud,
    Settings(SettingsTab),
    Gallery,
}

impl ShadowPlayView {
    pub(crate) fn is_settings(self) -> bool {
        matches!(self, Self::Settings(_))
    }
}

pub struct ScytheOverlayApp {
    /// The settings as they are in the config file.
    pub(crate) config: ScytheConfig,
    /// What Settings shows and edits. Leaving Settings applies it.
    pub(crate) draft: ScytheConfig,
    pub(crate) status: DaemonStatus,
    /// The version shown in Settings and the update popup.
    pub(crate) app_version: &'static str,
    /// When the recorder last answered, in seconds since the overlay opened.
    pub(crate) last_status_time: Option<f64>,
    pub(crate) on_ac_power: bool,

    pub(crate) current_view: ShadowPlayView,
    /// The HUD card whose menu is open.
    pub(crate) open_menu: Option<HudCard>,
    /// The window or cards on screen; a click outside goes back.
    pub(crate) panel_rect: egui::Rect,
    pub(crate) textures: Option<OverlayTextures>,
    /// Whether the fonts in use are the monospace ones.
    pub(crate) monospace_shown: bool,
    pub(crate) window_prepared: bool,

    pub(crate) mic_vu: f32,
    pub(crate) sys_vu: f32,
    pub(crate) mic_test_active: bool,
    pub(crate) sys_test_active: bool,
    pub(crate) listening_keybind: Option<HotkeyAction>,
    pub(crate) folder_dialog_open: bool,

    pub(crate) clips: Vec<VideoClipInfo>,
    pub(crate) selected_clip: Option<PathBuf>,
    /// 0 until ffprobe has answered.
    pub(crate) clip_duration_sec: f32,
    pub(crate) trim_start_sec: f32,
    pub(crate) trim_end_sec: f32,
    pub(crate) trimming: bool,
    /// What the last trim or delete did.
    pub(crate) clips_notice: Option<(String, Instant)>,
    /// The Delete button in the clips window has been pressed once.
    pub(crate) delete_armed: bool,

    pub(crate) update_status: Arc<std::sync::Mutex<UpdateStatus>>,
    pub(crate) update_dismissed: bool,
    pub(crate) popup_do_not_ask: bool,
    /// The user asked for updates, so the answer is shown whatever it is.
    pub(crate) update_asked: bool,
    /// The update status reacted to last.
    pub(crate) update_seen: UpdateStatus,
    pub(crate) close_requested: bool,
    pub(crate) hud_notification: Option<HudNotification>,

    pub(crate) events: Receiver<Event>,
    pub(crate) effects: Box<dyn Effects>,
}

impl ScytheOverlayApp {
    /// The overlay as the user runs it, with its background threads.
    pub fn new(ctx: &egui::Context) -> Self {
        let config = ScytheConfig::load();
        let (events_tx, events) = channel();
        let update_status = Arc::new(std::sync::Mutex::new(UpdateStatus::Idle));
        let mut effects = SystemEffects::new(events_tx.clone(), update_status.clone());
        effects.run(Effect::ListClips(config.output_directory.clone()));
        if config.auto_check_updates {
            effects.run(Effect::CheckForUpdate);
        }
        #[cfg(unix)]
        close_on_signal(events_tx.clone(), ctx.clone());
        #[cfg(not(unix))]
        let _ = ctx;
        spawn_status_poller(events_tx);
        Self::with(config, events, Box::new(effects), update_status)
    }

    /// The overlay's state for a config. Does nothing outside its own state
    /// except through `effects`.
    pub(crate) fn with(
        config: ScytheConfig,
        events: Receiver<Event>,
        effects: Box<dyn Effects>,
        update_status: Arc<std::sync::Mutex<UpdateStatus>>,
    ) -> Self {
        Self {
            draft: config.clone(),
            monospace_shown: config.use_monospace_font,
            config,
            status: DaemonStatus::default(),
            app_version: crate::updater::CURRENT_VERSION,
            last_status_time: None,
            on_ac_power: true,
            current_view: ShadowPlayView::MainHud,
            open_menu: None,
            panel_rect: egui::Rect::NOTHING,
            textures: None,
            window_prepared: false,
            mic_vu: 0.0,
            sys_vu: 0.0,
            mic_test_active: false,
            sys_test_active: false,
            listening_keybind: None,
            folder_dialog_open: false,
            clips: Vec::new(),
            selected_clip: None,
            clip_duration_sec: 0.0,
            trim_start_sec: 0.0,
            trim_end_sec: 30.0,
            trimming: false,
            clips_notice: None,
            delete_armed: false,
            update_status,
            update_dismissed: false,
            popup_do_not_ask: false,
            update_asked: false,
            update_seen: UpdateStatus::Idle,
            close_requested: false,
            hud_notification: None,
            events,
            effects,
        }
    }

    /// Writes what was edited in Settings, if anything was.
    pub(crate) fn apply_draft(&mut self) {
        let patch = ConfigPatch::between(&self.config, &self.draft);
        if patch.is_empty() {
            return;
        }
        self.config = self.draft.clone();
        self.effects.run(Effect::UpdateConfig(patch));
        self.show_hud_notification("SETTINGS", "Settings saved", ToastIcon::Info);
    }

    /// Changes a setting outside the Settings window and writes it at once.
    pub(crate) fn change_config(&mut self, change: impl FnOnce(&mut ScytheConfig)) {
        let before = self.config.clone();
        change(&mut self.config);
        let patch = ConfigPatch::between(&before, &self.config);
        self.draft = patch.apply_to(&self.draft);
        self.effects.run(Effect::UpdateConfig(patch));
    }

    /// Puts every setting in the draft back to its default. Whether replay
    /// is on is not a setting: the HUD switches it.
    pub(crate) fn reset_draft(&mut self) {
        self.draft = ScytheConfig { replay_enabled: self.draft.replay_enabled, ..ScytheConfig::default() };
        self.show_hud_notification("DEFAULTS", "Settings restored to defaults", ToastIcon::Info);
    }

    /// The accent on screen. Settings previews the one being chosen.
    pub(crate) fn accent_color(&self) -> Color32 {
        let shown = if self.current_view.is_settings() { &self.draft } else { &self.config };
        resolve_accent_color(&shown.accent_color)
    }

    pub(crate) fn list_clips(&mut self) {
        self.effects.run(Effect::ListClips(self.config.output_directory.clone()));
    }

    /// Takes in what background work reported. `now` is the time in seconds
    /// since the overlay opened.
    fn handle_events(&mut self, now: f64) {
        while let Ok(event) = self.events.try_recv() {
            match event {
                Event::Status(status) => {
                    self.last_status_time = Some(now);
                    self.mic_vu = follow_level(self.mic_vu, status.mic_level_peak);
                    self.sys_vu = follow_level(self.sys_vu, status.system_level_peak);
                    self.status = status;
                }
                Event::Told { title, result: Ok(done), icon } => self.show_hud_notification(title, &done, icon),
                Event::Told { title, result: Err(why), .. } => {
                    self.show_hud_notification(title, &format!("Failed: {}", why), ToastIcon::Error);
                }
                Event::AcPower(connected) => self.on_ac_power = connected,
                Event::ConfigRead(config) => {
                    // Edits made while the file was being read stay on top.
                    let edits = ConfigPatch::between(&self.config, &self.draft);
                    self.draft = edits.apply_to(&config);
                    self.config = *config;
                }
                Event::ConfigNotSaved(why) => {
                    self.show_hud_notification("SETTINGS", &format!("Not saved: {}", why), ToastIcon::Error);
                }
                Event::ScreenshotTaken(Ok(name)) => {
                    self.show_hud_notification("SCREENSHOT", &format!("Saved to {}", name), ToastIcon::Screenshot);
                }
                Event::ScreenshotTaken(Err(why)) => {
                    self.show_hud_notification("SCREENSHOT", &format!("Not saved: {}", why), ToastIcon::Error);
                }
                Event::ClipsListed(clips) => self.clips = clips,
                Event::ClipProbed { path, seconds } => {
                    if self.selected_clip.as_ref() == Some(&path) && seconds > 0.0 {
                        self.clip_duration_sec = seconds;
                        self.trim_end_sec = seconds;
                    }
                }
                Event::ClipTrimmed(result) => {
                    self.trimming = false;
                    self.clips_notice = Some((
                        match result {
                            Ok(name) => format!("Saved {}", name),
                            Err(why) => format!("Trim failed: {}", why),
                        },
                        Instant::now(),
                    ));
                    self.list_clips();
                }
                Event::ClipDeleted(result) => {
                    self.clips_notice = Some((
                        match result {
                            Ok(name) => format!("Deleted {}", name),
                            Err(why) => format!("Not deleted: {}", why),
                        },
                        Instant::now(),
                    ));
                    self.list_clips();
                }
                Event::CloseRequested => self.close_requested = true,
                Event::FolderPicked(target, picked) => {
                    self.folder_dialog_open = false;
                    match picked {
                        Some(folder) if self.current_view.is_settings() => *target.setting(&mut self.draft) = folder,
                        // Settings was left while the dialog was open.
                        Some(folder) => self.change_config(|config| *target.setting(config) = folder),
                        None => {}
                    }
                }
            }
        }
    }

    pub(crate) fn switch_view(&mut self, view: ShadowPlayView) {
        match (self.current_view.is_settings(), view.is_settings()) {
            // Every way out of Settings passes through here or close().
            (true, false) => self.apply_draft(),
            (false, true) => {
                // Start from the file: a hotkey may have changed it.
                self.draft = self.config.clone();
                self.effects.run(Effect::ReadConfig);
            }
            _ => {}
        }
        self.current_view = view;
        self.listening_keybind = None;
        self.open_menu = None;
    }

    /// Closes the overlay. Edits in Settings are applied first.
    pub(crate) fn close(&mut self, ctx: &egui::Context) {
        if self.current_view.is_settings() {
            self.apply_draft();
        }
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        self.effects.run(Effect::Exit);
    }

    /// One step back: closes a menu, then a window, then the overlay.
    fn go_back(&mut self, ctx: &egui::Context) {
        if self.open_menu.is_some() {
            self.open_menu = None;
        } else if self.current_view != ShadowPlayView::MainHud {
            self.switch_view(ShadowPlayView::MainHud);
        } else {
            self.close(ctx);
        }
    }

    /// Escape and clicks beside the window or cards.
    fn handle_dismissal(&mut self, ctx: &egui::Context) {
        if self.folder_dialog_open {
            return;
        }
        let escape = ctx.input(|i| i.key_pressed(egui::Key::Escape));
        if let Some(popup) = self.update_popup() {
            // An update being installed cannot be called off.
            if escape && !matches!(popup, UpdateStatus::Updating { .. }) {
                self.update_dismissed = true;
            }
            return;
        }
        let clicked_outside = ctx.input(|i| i.pointer.primary_clicked())
            && self.panel_rect.width() > 10.0
            && ctx
                .input(|i| i.pointer.interact_pos())
                // The top bar has buttons of its own.
                .is_some_and(|pos| pos.y > TOP_BAR_H && !self.panel_rect.expand(6.0).contains(pos));
        if escape || clicked_outside {
            self.go_back(ctx);
        }
    }

    /// Says how a check for updates or an update went.
    fn announce_update_news(&mut self) {
        let status = match self.update_status.lock() {
            Ok(status) if *status != self.update_seen => status.clone(),
            _ => return,
        };
        let was_updating = matches!(self.update_seen, UpdateStatus::Updating { .. });
        match &status {
            UpdateStatus::Failed(why) if was_updating || self.update_asked => {
                self.show_hud_notification("UPDATER", why, ToastIcon::Error);
            }
            UpdateStatus::UpToDate { version } if self.update_asked => {
                self.show_hud_notification("UPDATER", &format!("v{} is the latest version", version), ToastIcon::Info);
            }
            _ => {}
        }
        self.update_seen = status;
    }

    /// Looks for updates because the user wants to know.
    pub(crate) fn check_for_updates(&mut self) {
        self.update_asked = true;
        self.update_dismissed = false;
        self.update_seen = UpdateStatus::Checking;
        self.effects.run(Effect::CheckForUpdate);
        self.show_hud_notification("UPDATER", "Looking for a new version...", ToastIcon::Info);
    }

    /// Reads key presses for the hotkey being changed.
    fn capture_hotkey(&mut self, ctx: &egui::Context, action: HotkeyAction) {
        let pressed: Vec<KeybindCapture> = ctx.input(|i| {
            i.events
                .iter()
                .filter_map(|event| match event {
                    egui::Event::Key { key, pressed: true, modifiers, .. } => Some(capture_keybind(*key, *modifiers)),
                    _ => None,
                })
                .collect()
        });
        match pressed.iter().find(|press| **press != KeybindCapture::NeedsModifier) {
            Some(KeybindCapture::Bound(combo)) => {
                *action.hotkey(&mut self.draft) = combo.clone();
                self.show_hud_notification("KEYBIND", &format!("{}: {}", action.label(), combo), ToastIcon::Info);
                self.listening_keybind = None;
            }
            Some(_) => self.listening_keybind = None,
            None if !pressed.is_empty() => self.show_hud_notification(
                "HOTKEY",
                "Hold Ctrl, Alt or Shift with the key (F-keys work alone)",
                ToastIcon::Error,
            ),
            None => {}
        }
    }

    /// One frame of the overlay. Needs no window, so tests can run it.
    pub(crate) fn frame(&mut self, ctx: &egui::Context) {
        self.ensure_textures(ctx);
        self.handle_events(ctx.input(|i| i.time));
        self.announce_update_news();
        // The window can be closed by the compositor as well.
        if std::mem::take(&mut self.close_requested) || ctx.input(|i| i.viewport().close_requested()) {
            self.close(ctx);
        }
        self.mic_vu = (self.mic_vu * 0.94).max(0.0);
        self.sys_vu = (self.sys_vu * 0.94).max(0.0);
        if self.monospace_shown != self.draft.use_monospace_font {
            self.monospace_shown = self.draft.use_monospace_font;
            setup_custom_fonts(ctx, self.monospace_shown);
        }

        let needs = RepaintNeeds {
            animating: self.hud_notification.is_some(),
            capturing_keybind: self.listening_keybind.is_some(),
            live_meters_visible: matches!(self.current_view, ShadowPlayView::Settings(SettingsTab::Replay | SettingsTab::Record)),
            timer_running: self.status.is_recording || self.status.is_streaming,
        };
        if let Some(wait) = repaint_interval(&needs) {
            ctx.request_repaint_after(wait);
        }

        if !self.window_prepared {
            #[cfg(target_os = "windows")]
            apply_windows_transparency("Scythe");
            ctx.set_visuals(overlay_visuals());
            self.window_prepared = true;
        }

        match self.listening_keybind {
            Some(action) => self.capture_hotkey(ctx, action),
            None => self.handle_dismissal(ctx),
        }

        let accent = self.accent_color();
        if ctx.style().visuals.selection.bg_fill != accent {
            ctx.style_mut(|style| style.visuals.selection.bg_fill = accent);
        }

        // Darken the desktop behind the overlay. On Windows the window has
        // to stay clear for DWM to show through.
        let backdrop = if cfg!(target_os = "windows") {
            Color32::TRANSPARENT
        } else {
            Color32::from_rgba_unmultiplied(0, 0, 0, 120)
        };
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE.fill(backdrop).inner_margin(egui::Margin::ZERO))
            .show(ctx, |ui| {
                self.render_top_bar(ctx, ui);
                match self.current_view {
                    ShadowPlayView::MainHud => self.render_main_hud(ctx, ui),
                    ShadowPlayView::Settings(tab) => self.render_settings_view(ui, tab),
                    ShadowPlayView::Gallery => self.render_gallery_view(ui),
                }
                self.render_slide_notification(ctx, ui);
                self.render_update_popup(ctx, ui);
            });
    }
}

/// A level meter that jumps up with the sound and falls back slowly.
fn follow_level(shown: f32, measured: f32) -> f32 {
    if measured > shown { measured } else { shown * 0.85 + measured * 0.15 }
}

fn overlay_visuals() -> egui::Visuals {
    let mut visuals = egui::Visuals::dark();
    visuals.panel_fill = Color32::TRANSPARENT;
    visuals.window_fill = Color32::TRANSPARENT;
    let widgets = &mut visuals.widgets;
    for state in [&mut widgets.noninteractive, &mut widgets.inactive, &mut widgets.hovered, &mut widgets.active, &mut widgets.open] {
        state.corner_radius = CornerRadius::ZERO;
    }
    visuals
}

/// What on screen currently needs regular redraws.
#[derive(Debug, Clone, Copy)]
pub(crate) struct RepaintNeeds {
    pub(crate) animating: bool,
    pub(crate) capturing_keybind: bool,
    pub(crate) live_meters_visible: bool,
    pub(crate) timer_running: bool,
}

/// How long to wait before the next redraw, given what is on screen.
///
/// egui already redraws on input, so this only covers changes that arrive
/// without input. Redrawing every 16 ms regardless cost 7.2% CPU and 557
/// wakeups per second with nothing moving.
pub(crate) fn repaint_interval(needs: &RepaintNeeds) -> Option<Duration> {
    if needs.capturing_keybind || needs.animating {
        // A slide-in notification or keybind capture changes every frame.
        Some(Duration::ZERO)
    } else if needs.live_meters_visible {
        // Level meters decay smoothly between status updates.
        Some(Duration::from_millis(16))
    } else if needs.timer_running {
        // A recording timer changes once a second; 250 ms keeps the digit
        // flip within a quarter second of the true time.
        Some(Duration::from_millis(250))
    } else {
        // Nothing animates: only pick up new daemon status when it lands.
        Some(STATUS_POLL_INTERVAL)
    }
}

impl eframe::App for ScytheOverlayApp {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        [0.0, 0.0, 0.0, 0.0]
    }

    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.frame(ctx);
    }
}

pub fn run_egui_overlay() {
    let (screen_x, screen_y, screen_w, screen_h) = query_focused_monitor_rect();

    let mut viewport = egui::ViewportBuilder::default()
        .with_title("Scythe")
        .with_app_id("scythe-overlay")
        .with_position([screen_x, screen_y])
        .with_inner_size([screen_w, screen_h])
        .with_maximized(false)
        .with_resizable(false)
        .with_decorations(false)
        .with_transparent(true)
        .with_always_on_top();
    if let Ok(logo) = image::load_from_memory(LOGO_PNG) {
        let logo = logo.to_rgba8();
        viewport = viewport.with_icon(egui::IconData {
            width: logo.width(),
            height: logo.height(),
            rgba: logo.into_raw(),
        });
    }
    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };

    let _ = eframe::run_native(
        "scythe-overlay",
        options,
        Box::new(|cc| {
            let cfg = ScytheConfig::load();
            setup_custom_fonts(&cc.egui_ctx, cfg.use_monospace_font);
            Ok(Box::new(ScytheOverlayApp::new(&cc.egui_ctx)))
        }),
    );

    crate::ipc::clean_overlay_pid();
}
