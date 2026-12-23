//! The overlay's state, its settings and its main loop.

use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShadowPlayView {
    MainHud,
    Settings(SettingsTab),
    Gallery,
}

pub struct ScytheOverlayApp {
    pub(crate) config: ScytheConfig,
    pub(crate) status: DaemonStatus,
    /// The version shown in Settings and the update popup.
    pub(crate) app_version: &'static str,
    /// When the recorder last answered, in seconds since the overlay opened.
    pub(crate) last_status_time: Option<f64>,
    /// The Delete button in the clips window has been pressed once.
    pub(crate) delete_armed: bool,
    pub(crate) current_view: ShadowPlayView,
    pub(crate) replay_dropdown_open: bool,
    pub(crate) record_dropdown_open: bool,
    pub(crate) stream_dropdown_open: bool,
    pub(crate) stream_service_idx: usize,
    pub(crate) stream_key: String,
    pub(crate) stream_url: String,
    pub(crate) textures: Option<OverlayTextures>,
    pub(crate) output_dir: String,
    pub(crate) replay_sec: u32,
    pub(crate) bitrate_mbps: u32,
    pub(crate) target_fps: u32,
    pub(crate) video_codec: String,
    pub(crate) audio_mode_idx: usize,
    pub(crate) show_cursor: bool,
    pub(crate) mic_volume_pct: u32,
    pub(crate) system_volume_pct: u32,
    pub(crate) mic_vu: f32,
    pub(crate) sys_vu: f32,
    pub(crate) selected_clip_idx: Option<usize>,
    pub(crate) trim_start_sec: f32,
    pub(crate) trim_end_sec: f32,
    pub(crate) trim_status_msg: Option<(String, Instant)>,
    pub(crate) clip_duration_sec: f32,
    pub(crate) status_rx: Receiver<DaemonStatus>,
    pub(crate) folder_tx: Sender<(FolderTarget, String)>,
    pub(crate) folder_rx: Receiver<(FolderTarget, String)>,
    pub(crate) folder_picking_active: Arc<AtomicBool>,
    pub(crate) clips: Vec<VideoClipInfo>,
    pub(crate) initial_pos_set: bool,
    pub(crate) listening_keybind: Option<KeybindAction>,
    pub(crate) fps_input_str: String,
    pub(crate) bitrate_input_str: String,
    pub(crate) replay_sec_input_str: String,
    pub(crate) panel_rect: egui::Rect,
    pub(crate) update_status: Arc<std::sync::Mutex<crate::updater::UpdateStatus>>,
    pub(crate) update_dismissed: bool,
    pub(crate) popup_do_not_ask: bool,
    pub(crate) auto_check_updates: bool,
    pub(crate) autostart_replay: bool,
    pub(crate) autostart_overlay: bool,
    pub(crate) hud_notification: Option<HudNotification>,
    pub active_settings_tab: SettingsTab,
    pub screenshot_dir: String,
    pub screenshot_format: String,
    pub screenshot_cursor: bool,
    pub video_quality_mode: String,
    pub color_range: String,
    pub record_low_power: bool,
    pub show_replay_notifications: bool,
    pub restart_replay_on_save: bool,
    pub autostart_power_only: bool,
    pub screenshot_quality: u32,
    pub screenshot_preset: String,
    pub screenshot_resolution: String,
    pub use_monospace_font: bool,
    pub mic_test_active: bool,
    pub sys_test_active: bool,
}

impl Default for ScytheOverlayApp {
    fn default() -> Self {
        Self::new()
    }
}

impl ScytheOverlayApp {
    pub fn new() -> Self {
        let config = ScytheConfig::load();

        let (status_tx, status_rx) = channel::<DaemonStatus>();
        std::thread::spawn(move || {
            loop {
                if let Ok(s) = ipc::query_status() {
                    let _ = status_tx.send(s);
                }
                std::thread::sleep(STATUS_POLL_INTERVAL);
            }
        });

        let clips = scan_recordings(&config.output_directory);
        let app = Self::from_config(config, status_rx, clips);
        if app.auto_check_updates {
            crate::updater::spawn_update_check(app.update_status.clone());
        }
        app
    }

    /// Builds the overlay state from a config, with no I/O: no config file
    /// read, no status poller, no directory scan, no update check.
    pub(crate) fn from_config(config: ScytheConfig, status_rx: Receiver<DaemonStatus>, clips: Vec<VideoClipInfo>) -> Self {
        let replay_sec = config.replay_duration_sec;
        let bitrate_mbps = (config.record_bitrate_kbps / 1000).max(1);
        let target_fps = config.fps;
        let output_dir = config.output_directory.clone();
        let show_cursor = config.show_cursor;
        let video_codec = config.video_codec.clone();
        let mic_volume_pct = (config.mic_volume * 100.0).round().clamp(0.0, 200.0) as u32;
        let system_volume_pct = (config.system_volume * 100.0).round().clamp(0.0, 200.0) as u32;
        let audio_mode_idx = match config.audio_mode.as_str() {
            "mic" => 1,
            "both" => 2,
            "muted" => 3,
            _ => 0,
        };

        let stream_service_idx = match config.stream_service.as_str() {
            "youtube" => 1,
            "custom" => 2,
            _ => 0,
        };
        let stream_key = config.stream_key.clone();
        let stream_url = if config.stream_url.is_empty() {
            "rtmp://live.twitch.tv/app/".to_string()
        } else {
            config.stream_url.clone()
        };

        let (folder_tx, folder_rx) = channel::<(FolderTarget, String)>();
        let folder_picking_active = Arc::new(AtomicBool::new(false));
        let fps_input_str = target_fps.to_string();
        let bitrate_input_str = bitrate_mbps.to_string();
        let replay_sec_input_str = replay_sec.to_string();

        let auto_check_updates = config.auto_check_updates;
        let autostart_replay = config.autostart_replay;
        let autostart_overlay = config.autostart_overlay;
        let screenshot_dir = config.screenshot_directory.clone();
        let screenshot_format = config.screenshot_format.clone();
        let screenshot_cursor = config.screenshot_cursor;
        let video_quality_mode = config.video_quality_mode.clone();
        let color_range = config.color_range.clone();
        let record_low_power = config.record_low_power;
        let show_replay_notifications = config.show_replay_notifications;

        let restart_replay_on_save = config.restart_replay_on_save;
        let autostart_power_only = config.autostart_power_only;
        let screenshot_quality = config.screenshot_quality;
        let screenshot_preset = config.screenshot_preset.clone();
        let screenshot_resolution = config.screenshot_resolution.clone();
        let use_monospace_font = config.use_monospace_font;

        let update_status = Arc::new(std::sync::Mutex::new(crate::updater::UpdateStatus::Idle));

        Self {
            config,
            status: DaemonStatus::default(),
            app_version: crate::updater::CURRENT_VERSION,
            last_status_time: None,
            delete_armed: false,
            current_view: ShadowPlayView::MainHud,
            replay_dropdown_open: false,
            record_dropdown_open: false,
            stream_dropdown_open: false,
            stream_service_idx,
            stream_key,
            stream_url,
            textures: None,
            output_dir,
            replay_sec,
            bitrate_mbps,
            target_fps,
            video_codec,
            audio_mode_idx,
            show_cursor,
            mic_volume_pct,
            system_volume_pct,
            mic_vu: 0.0,
            sys_vu: 0.0,
            selected_clip_idx: None,
            trim_start_sec: 0.0,
            trim_end_sec: 30.0,
            trim_status_msg: None,
            clip_duration_sec: 0.0,
            status_rx,
            folder_tx,
            folder_rx,
            folder_picking_active,
            clips,
            initial_pos_set: false,
            listening_keybind: None,
            fps_input_str,
            bitrate_input_str,
            replay_sec_input_str,
            panel_rect: egui::Rect::NOTHING,
            update_status,
            update_dismissed: false,
            popup_do_not_ask: false,
            auto_check_updates,
            autostart_replay,
            autostart_overlay,
            hud_notification: None,
            active_settings_tab: SettingsTab::Replay,
            screenshot_dir,
            screenshot_format,
            screenshot_cursor,
            video_quality_mode,
            color_range,
            record_low_power,
            show_replay_notifications,
            restart_replay_on_save,
            autostart_power_only,
            screenshot_quality,
            screenshot_preset,
            screenshot_resolution,
            use_monospace_font,
            mic_test_active: false,
            sys_test_active: false,
        }
    }

    pub fn save_and_apply_settings(&mut self) {
        self.sync_settings_into_config();
        let _ = self.config.save();
        // The daemon re-registers Hyprland binds while handling this reload
        // when a hotkey changed; running hyprctl here froze the overlay.
        crate::config::ScytheConfig::notify_daemon_reload();
    }

    /// Copies the settings panel's buffered fields into `self.config`.
    /// No I/O: saving and notifying the daemon is the caller's job.
    pub(crate) fn sync_settings_into_config(&mut self) {
        self.config.show_cursor = self.show_cursor;
        self.config.fps = self.target_fps;
        self.config.record_bitrate_kbps = self.bitrate_mbps * 1000;
        self.config.replay_bitrate_kbps = self.bitrate_mbps * 1000;
        self.config.video_codec = self.video_codec.clone();
        self.config.replay_duration_sec = self.replay_sec;
        self.config.output_directory = self.output_dir.clone();
        self.config.mic_volume = self.mic_volume_pct as f32 / 100.0;
        self.config.system_volume = self.system_volume_pct as f32 / 100.0;
        self.config.audio_mode = match self.audio_mode_idx {
            1 => "mic".to_string(),
            2 => "both".to_string(),
            3 => "muted".to_string(),
            _ => "system".to_string(),
        };
        self.config.stream_service = match self.stream_service_idx {
            1 => "youtube".to_string(),
            2 => "custom".to_string(),
            _ => "twitch".to_string(),
        };
        self.config.stream_url = self.stream_url.clone();
        self.config.stream_key = self.stream_key.clone();
        self.config.auto_check_updates = self.auto_check_updates;
        self.config.autostart_replay = self.autostart_replay;
        self.config.autostart_overlay = self.autostart_overlay;
        self.config.autostart = self.autostart_replay;
        self.config.screenshot_directory = self.screenshot_dir.clone();
        self.config.screenshot_format = self.screenshot_format.clone();
        self.config.screenshot_cursor = self.screenshot_cursor;
        self.config.video_quality_mode = self.video_quality_mode.clone();
        self.config.color_range = self.color_range.clone();
        self.config.record_low_power = self.record_low_power;
        self.config.show_replay_notifications = self.show_replay_notifications;
        self.config.restart_replay_on_save = self.restart_replay_on_save;
        self.config.autostart_power_only = self.autostart_power_only;
        self.config.screenshot_quality = self.screenshot_quality;
        self.config.screenshot_preset = self.screenshot_preset.clone();
        self.config.screenshot_resolution = self.screenshot_resolution.clone();
        self.config.use_monospace_font = self.use_monospace_font;
    }

    pub fn reset_settings_to_defaults(&mut self) {
        let def = ScytheConfig::default();
        self.target_fps = def.fps;
        self.fps_input_str = def.fps.to_string();
        self.bitrate_mbps = def.record_bitrate_kbps / 1000;
        self.bitrate_input_str = self.bitrate_mbps.to_string();
        self.replay_sec = def.replay_duration_sec;
        self.replay_sec_input_str = def.replay_duration_sec.to_string();
        self.video_codec = def.video_codec;
        self.show_cursor = def.show_cursor;
        self.mic_volume_pct = (def.mic_volume * 100.0) as u32;
        self.system_volume_pct = (def.system_volume * 100.0) as u32;
        self.autostart_replay = def.autostart_replay;
        self.autostart_overlay = def.autostart_overlay;
        self.stream_service_idx = 0;
        self.stream_url = "rtmp://live.twitch.tv/app/".to_string();
        self.stream_key.clear();
        self.screenshot_dir = def.screenshot_directory;
        self.screenshot_format = def.screenshot_format;
        self.screenshot_cursor = def.screenshot_cursor;
        self.video_quality_mode = def.video_quality_mode;
        self.color_range = def.color_range;
        self.record_low_power = def.record_low_power;
        self.show_replay_notifications = def.show_replay_notifications;
        self.restart_replay_on_save = def.restart_replay_on_save;
        self.autostart_power_only = def.autostart_power_only;
        self.screenshot_quality = def.screenshot_quality;
        self.screenshot_preset = def.screenshot_preset;
        self.screenshot_resolution = def.screenshot_resolution;
        self.use_monospace_font = def.use_monospace_font;
        self.show_hud_notification("DEFAULTS", "Settings restored to defaults", crate::overlay::ToastIcon::Info);
    }

    pub fn take_screenshot(&mut self) {
        let dir = ScytheConfig::expand_tilde(&self.screenshot_dir);
        let _ = std::fs::create_dir_all(&dir);
        let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default().as_secs();
        let ext = if self.screenshot_format.to_lowercase() == "jpg" || self.screenshot_format.to_lowercase() == "jpeg" { "jpg" } else { "png" };
        let fname = format!("Screenshot_{}.{}", now, ext);
        let out_path = dir.join(&fname);

        #[cfg(target_os = "linux")]
        {
            let mut grim = std::process::Command::new("grim");
            if self.screenshot_cursor {
                grim.arg("-c");
            }
            if ext == "jpg" {
                grim.args(["-t", "jpeg", "-q", "90"]);
            }
            grim.arg(&out_path);
            let res = grim.status();
            if res.is_err() || !out_path.exists() {
                let _ = std::process::Command::new("import").args(["-window", "root"]).arg(&out_path).status();
            }
        }

        #[cfg(target_os = "windows")]
        {
            let ps_cmd = format!(
                "Add-Type -AssemblyName System.Windows.Forms,System.Drawing; \
                 $b = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds; \
                 $bmp = New-Object System.Drawing.Bitmap $b.Width, $b.Height; \
                 $g = [System.Drawing.Graphics]::FromImage($bmp); \
                 $g.CopyFromScreen($b.Location, [System.Drawing.Point]::Empty, $b.Size); \
                 $bmp.Save('{}'); $g.Dispose(); $bmp.Dispose()",
                out_path.to_string_lossy().replace('/', "\\")
            );
            let _ = std::process::Command::new("powershell")
                .args(["-NoProfile", "-NonInteractive", "-WindowStyle", "Hidden", "-Command", &ps_cmd])
                .status();
        }

        let scale_dims = match self.screenshot_resolution.as_str() {
            "720p" => Some("1280:720"),
            "1080p" => Some("1920:1080"),
            "1440p" => Some("2560:1440"),
            "2160p" => Some("3840:2160"),
            _ => None,
        };
        if let Some(scale) = scale_dims
            && out_path.exists() {
                let tmp_path = dir.join(format!("tmp_{}", fname));
                if std::fs::rename(&out_path, &tmp_path).is_ok() {
                    let _ = std::process::Command::new("ffmpeg")
                        .args(["-v", "error", "-y", "-i", &tmp_path.to_string_lossy(), "-vf", &format!("scale={}:flags=lanczos", scale), &out_path.to_string_lossy()])
                        .status();
                    let _ = std::fs::remove_file(&tmp_path);
                }
        }

        self.show_hud_notification("SCREENSHOT", &format!("Saved to {}", fname), crate::overlay::ToastIcon::Screenshot);
    }

    pub fn accent_color(&self) -> Color32 {
        resolve_accent_color(&self.config.accent_color)
    }

    pub fn refresh_clips(&mut self) {
        self.clips = scan_recordings(&self.output_dir);
    }

    /// `now` is the time in seconds since the overlay opened.
    pub(crate) fn poll_async_events(&mut self, now: f64) {
        while let Ok(s) = self.status_rx.try_recv() {
            self.last_status_time = Some(now);
            let target_mic = s.mic_level_peak;
            let target_sys = s.system_level_peak;
            self.mic_vu = if target_mic > self.mic_vu {
                target_mic
            } else {
                self.mic_vu * 0.85 + target_mic * 0.15
            };
            self.sys_vu = if target_sys > self.sys_vu {
                target_sys
            } else {
                self.sys_vu * 0.85 + target_sys * 0.15
            };
            self.status = s;
        }

        while let Ok((target, picked)) = self.folder_rx.try_recv() {
            let mut dirs = PickedDirs { output: self.output_dir.clone(), screenshot: self.screenshot_dir.clone() };
            if !apply_folder_pick(&mut dirs, target, picked) {
                continue;
            }
            self.output_dir = dirs.output;
            self.screenshot_dir = dirs.screenshot;
            match target {
                FolderTarget::Recording => {
                    self.config.output_directory = self.output_dir.clone();
                    let _ = self.config.save();
                    // The daemon writes recordings, so it needs the new path.
                    async_send_command(Command::ReloadConfig);
                    self.refresh_clips();
                }
                FolderTarget::Screenshot => {
                    // Only the screenshot command reads this; no daemon reload.
                    self.config.screenshot_directory = self.screenshot_dir.clone();
                    let _ = self.config.save();
                }
            }
        }
    }

    pub fn switch_view(&mut self, view: ShadowPlayView, _ctx: &egui::Context) {
        // Every way out of Settings (Back, Escape, click outside, Save &
        // Close) passes through here, so the panel's edits are applied once,
        // here, instead of being dropped by all exits but one.
        if leaving_settings_needs_apply(self.current_view, view) {
            self.save_and_apply_settings();
        }
        match view {
            ShadowPlayView::Settings(tab) => {
                self.active_settings_tab = tab;
                self.current_view = ShadowPlayView::Settings(tab);
            }
            other => {
                self.current_view = other;
            }
        }
        self.listening_keybind = None;
        self.replay_dropdown_open = false;
        self.record_dropdown_open = false;
        self.stream_dropdown_open = false;
    }
}

/// Whether switching from `from` to `to` leaves the settings panel, so its
/// buffered edits must be applied first.
pub(crate) fn leaving_settings_needs_apply(from: ShadowPlayView, to: ShadowPlayView) -> bool {
    matches!(from, ShadowPlayView::Settings(_)) && !matches!(to, ShadowPlayView::Settings(_))
}

/// Whether a slider interaction should be saved and pushed to the daemon.
///
/// A commit saves the config and makes the daemon rebuild audio capture, so
/// it happens once when a drag ends, or right away for a change that is not
/// part of a drag (arrow keys, a click on the track). The slider still shows
/// the live value while dragging; only the commit waits.
pub(crate) fn slider_should_commit(changed: bool, dragging: bool, drag_stopped: bool) -> bool {
    drag_stopped || (changed && !dragging)
}

/// What on screen currently needs regular redraws.
#[derive(Debug, Clone, Copy)]
pub(crate) struct RepaintNeeds {
    pub(crate) animating: bool,
    pub(crate) capturing_keybind: bool,
    pub(crate) live_meters_visible: bool,
    pub(crate) timer_running: bool,
}

/// How often the status poller thread asks the daemon for its state.
pub(crate) const STATUS_POLL_INTERVAL: Duration = Duration::from_millis(150);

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

impl ScytheOverlayApp {
    /// One frame of the overlay. Needs no window, so tests can run it.
    pub(crate) fn frame(&mut self, ctx: &egui::Context) {
        self.ensure_textures(ctx);
        self.poll_async_events(ctx.input(|i| i.time));
        self.mic_vu = (self.mic_vu * 0.94).max(0.0);
        self.sys_vu = (self.sys_vu * 0.94).max(0.0);
        let meters_tab_open = matches!(self.current_view, ShadowPlayView::Settings(_))
            && matches!(self.active_settings_tab, SettingsTab::Replay | SettingsTab::Record);
        let needs = RepaintNeeds {
            animating: self.hud_notification.is_some(),
            capturing_keybind: self.listening_keybind.is_some(),
            live_meters_visible: meters_tab_open,
            timer_running: self.status.is_recording || self.status.is_streaming,
        };
        if let Some(wait) = repaint_interval(&needs) {
            ctx.request_repaint_after(wait);
        }

        // Apply transparency smoothly on first frame
        if !self.initial_pos_set {
            #[cfg(target_os = "windows")]
            apply_windows_transparency("Scythe");
            self.initial_pos_set = true;
        }

        // Handle interactive keybind recording mode
        if let Some(action) = self.listening_keybind {
            let mut captured_combo: Option<String> = None;
            let mut rejected_bare_key = false;
            ctx.input(|i| {
                for event in &i.events {
                    if let egui::Event::Key { key, pressed: true, modifiers, .. } = event {
                        match capture_keybind(*key, *modifiers) {
                            KeybindCapture::Cancel => {
                                captured_combo = Some("CANCEL".to_string());
                                break;
                            }
                            KeybindCapture::Bound(combo) => {
                                captured_combo = Some(combo);
                                break;
                            }
                            KeybindCapture::NeedsModifier => rejected_bare_key = true,
                        }
                    }
                }
            });
            if captured_combo.is_none() && rejected_bare_key {
                self.show_hud_notification(
                    "HOTKEY",
                    "Hold Ctrl, Alt or Shift with the key (F-keys work alone)",
                    crate::overlay::ToastIcon::Error,
                );
            }

            if let Some(combo) = captured_combo {
                if combo == "CANCEL" {
                    self.listening_keybind = None;
                } else {
                    let (action_name, old_key) = match action {
                        KeybindAction::Menu => {
                            let old = self.config.menu_hotkey.clone();
                            self.config.menu_hotkey = combo.clone();
                            ("Menu Overlay", old)
                        }
                        KeybindAction::SaveReplay => {
                            let old = self.config.save_hotkey.clone();
                            self.config.save_hotkey = combo.clone();
                            ("Instant Replay", old)
                        }
                        KeybindAction::ToggleRecord => {
                            let old = self.config.record_hotkey.clone();
                            self.config.record_hotkey = combo.clone();
                            ("Record Toggle", old)
                        }
                        KeybindAction::ToggleCursor => {
                            let old = self.config.cursor_hotkey.clone();
                            self.config.cursor_hotkey = combo.clone();
                            ("Cursor Toggle", old)
                        }
                        KeybindAction::PauseRecord => {
                            let old = self.config.pause_hotkey.clone();
                            self.config.pause_hotkey = combo.clone();
                            ("Pause Toggle", old)
                        }
                        KeybindAction::Screenshot => {
                            let old = self.config.screenshot_hotkey.clone();
                            self.config.screenshot_hotkey = combo.clone();
                            ("Screenshot", old)
                        }
                        KeybindAction::MuteMic => {
                            let old = self.config.mute_mic_hotkey.clone();
                            self.config.mute_mic_hotkey = combo.clone();
                            ("Mute Microphone", old)
                        }
                        KeybindAction::MuteSystem => {
                            let old = self.config.mute_sys_hotkey.clone();
                            self.config.mute_sys_hotkey = combo.clone();
                            ("Mute System", old)
                        }
                    };
                    crate::hyprland_binds::unbind_hotkey_async(&old_key);
                    let _ = self.config.save();
                    crate::hyprland_binds::register_hyprland_binds_async(&self.config);
                    crate::config::ScytheConfig::notify_daemon_reload();
                    self.show_hud_notification("KEYBIND", &format!("Bound {}: {}", action_name, combo), crate::overlay::ToastIcon::Info);
                    self.listening_keybind = None;
                }
            }
        } else {
            let modal_active = {
                let cur = self.update_status.lock().ok().map(|g| g.clone()).unwrap_or_default();
                matches!(
                    cur,
                    crate::updater::UpdateStatus::Available(_)
                        | crate::updater::UpdateStatus::Updating { .. }
                        | crate::updater::UpdateStatus::Updated { .. }
                ) && !self.update_dismissed
                    && !self.config.do_not_ask_updates
            };

            // Normal Escape handling
            if !self.folder_picking_active.load(Ordering::SeqCst) && ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
                if modal_active {
                    self.update_dismissed = true;
                } else if self.replay_dropdown_open || self.record_dropdown_open || self.stream_dropdown_open {
                    self.replay_dropdown_open = false;
                    self.record_dropdown_open = false;
                    self.stream_dropdown_open = false;
                } else if self.current_view != ShadowPlayView::MainHud {
                    self.switch_view(ShadowPlayView::MainHud, ctx);
                } else {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    crate::ipc::clean_overlay_pid();
                    std::process::exit(0);
                }
            }

            // Click outside active panel on darkened background to dismiss
            if !modal_active && !self.folder_picking_active.load(Ordering::SeqCst) && ctx.input(|i| i.pointer.primary_clicked())
                && let Some(pos) = ctx.input(|i| i.pointer.interact_pos())
                    && self.panel_rect.width() > 10.0 && !self.panel_rect.expand(6.0).contains(pos) {
                        if self.replay_dropdown_open || self.record_dropdown_open || self.stream_dropdown_open {
                            self.replay_dropdown_open = false;
                            self.record_dropdown_open = false;
                            self.stream_dropdown_open = false;
                        } else if self.current_view != ShadowPlayView::MainHud {
                            self.switch_view(ShadowPlayView::MainHud, ctx);
                        } else {
                            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                            crate::ipc::clean_overlay_pid();
                            std::process::exit(0);
                        }
                    }
        }

        let mut visuals = egui::Visuals::dark();
        visuals.panel_fill = Color32::TRANSPARENT;
        visuals.window_fill = Color32::TRANSPARENT;
        visuals.widgets.noninteractive.corner_radius = CornerRadius::ZERO;
        visuals.widgets.inactive.corner_radius = CornerRadius::ZERO;
        visuals.widgets.hovered.corner_radius = CornerRadius::ZERO;
        visuals.widgets.active.corner_radius = CornerRadius::ZERO;
        visuals.widgets.open.corner_radius = CornerRadius::ZERO;
        visuals.selection.bg_fill = self.accent_color();
        ctx.set_visuals(visuals);

        // Background screen darkening scrim: on Windows use Color32::TRANSPARENT so DWM displays true per-pixel glass transparency without black screen
        let bg_fill = if cfg!(target_os = "windows") {
            Color32::TRANSPARENT
        } else {
            Color32::from_rgba_unmultiplied(0, 0, 0, 120)
        };

        egui::CentralPanel::default()
            .frame(egui::Frame::NONE.fill(bg_fill).inner_margin(egui::Margin::ZERO))
            .show(ctx, |ui| {
                self.render_top_bar(ctx, ui);
                match self.current_view {
                    ShadowPlayView::MainHud => self.render_main_hud(ctx, ui),
                    ShadowPlayView::Settings(_) => self.render_settings_view(ctx, ui),
                    ShadowPlayView::Gallery => self.render_gallery_view(ctx, ui),
                }
                self.render_slide_notification(ctx, ui);
                self.render_update_popup(ctx, ui);
            });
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
            Ok(Box::new(ScytheOverlayApp::new()))
        }),
    );

    crate::ipc::clean_overlay_pid();
}
