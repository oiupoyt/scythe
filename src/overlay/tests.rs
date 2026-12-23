use super::*;
use egui_kittest::kittest::Queryable;

/// The overlay's code, for the tests that still read it as text.
fn overlay_source() -> &'static str {
    concat!(
        include_str!("app.rs"),
        include_str!("clips.rs"),
        include_str!("hud.rs"),
        include_str!("keybind.rs"),
        include_str!("notify.rs"),
        include_str!("platform.rs"),
        include_str!("settings/audio.rs"),
        include_str!("settings/general.rs"),
        include_str!("settings/livestream.rs"),
        include_str!("settings/mod.rs"),
        include_str!("settings/record.rs"),
        include_str!("settings/replay.rs"),
        include_str!("settings/screenshot.rs"),
        include_str!("update_popup.rs"),
        include_str!("widgets.rs"),
    )
}

/// Leaving Settings by Back, Escape or a click outside used to drop the
/// edited fields silently, while the panel kept showing them, so the UI
/// and the daemon disagreed. Any exit from Settings must apply them.
/// Custom widgets sense clicks, so egui makes them keyboard-focusable
/// and activates them with Space or Enter. They painted their highlight
/// only on hover, so Tab moved an invisible focus. Every custom
/// highlight must also show for keyboard focus.
#[test]
fn test_custom_widget_highlights_show_keyboard_focus() {
    let body = overlay_source();
    let hover_only: Vec<&str> = body
        .lines()
        .filter(|l| {
            let t = l.trim_start();
            t.starts_with("let ") && t.contains(".hovered();") && !t.contains("has_focus")
        })
        .collect();
    assert!(hover_only.is_empty(), "highlights that ignore keyboard focus:\n{}", hover_only.join("\n"));
}

/// The toggle switch had no hover or focus state at all.
#[test]
fn test_toggle_switch_shows_hover_and_focus() {
    let src = include_str!("widgets.rs");
    let start = src.find("fn toggle_switch(").expect("toggle_switch");
    let body = &src[start..start + src[start..].find("\n}\n").unwrap()];
    assert!(body.contains("is_highlighted(&response)"), "toggle_switch draws no hover or focus state");
}

/// Two of the eight accent chips in Settings applied a different colour
/// from the one they show: "Charming Blue" gave Intel blue and "Emerald
/// Green" gave NVIDIA green.
#[test]
fn test_every_accent_chip_applies_the_colour_it_shows() {
    for (key, label, shown) in ACCENT_PALETTE {
        assert_eq!(resolve_accent_color(key), shown, "the {} chip applies a different colour", label);
    }
}

/// Status text is drawn in the accent. Intel blue and AMD red are too
/// dark for 12 px text on the panels, under 3:1, so text uses the
/// accent lightened until it reaches 4.5:1.
#[test]
fn test_accent_text_is_readable_on_the_panels() {
    for (_, label, accent) in ACCENT_PALETTE {
        let ratio = contrast_ratio(readable_accent(accent), theme::TEXT_SURFACE);
        assert!(ratio >= 4.5, "{} text has a contrast of {:.2} on the panels", label, ratio);
    }
}

/// An accent that is already readable is the user's colour and stays
/// exactly as chosen.
#[test]
fn test_readable_accents_are_left_alone() {
    let green = Color32::from_rgb(118, 185, 0);
    assert_eq!(readable_accent(green), green);
}

/// With no recorder running the HUD looked exactly as it does when the
/// recorder is idle, and every control silently did nothing.
#[test]
fn test_recorder_is_reported_offline_once_it_stops_answering() {
    // Just opened: the recorder is still being started.
    assert!(!recorder_is_offline(None, 0.4));
    assert!(recorder_is_offline(None, 2.0), "no answer since the overlay opened");
    // It polls about seven times a second.
    assert!(!recorder_is_offline(Some(10.0), 10.9));
    assert!(recorder_is_offline(Some(10.0), 13.0), "no answer for 3 s");
}

#[test]
fn test_folder_label_is_the_last_folder_name() {
    assert_eq!(folder_label("/home/user/Videos"), "Videos");
    assert_eq!(folder_label("/home/user/my stuff/clips/"), "clips");
    assert_eq!(folder_label("~/Videos"), "Videos");
    assert_eq!(folder_label("  /mnt/games  "), "games");
}

#[test]
fn test_durations_and_sizes_read_naturally() {
    assert_eq!(duration_label(45), "45 s");
    assert_eq!(duration_label(60), "1 min");
    assert_eq!(duration_label(150), "2 min 30 s");
    assert_eq!(duration_label(1800), "30 min");
    assert_eq!(clock_label(42.0), "0:42");
    assert_eq!(clock_label(83.0), "1:23");
    assert_eq!(clock_label(3723.0), "1:02:03");
    assert_eq!(clip_size_label(48_300_000), "46.1 MB");
    assert_eq!(clip_size_label(1_920_000_000), "1.79 GB");
}

#[test]
fn test_clip_age_counts_from_when_it_was_written() {
    let now = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000);
    let ago = |secs: u64| now - Duration::from_secs(secs);
    assert_eq!(clip_age_label(ago(20), now), "just now");
    assert_eq!(clip_age_label(ago(5 * 60), now), "5 min ago");
    assert_eq!(clip_age_label(ago(3 * 3600), now), "3 h ago");
    assert_eq!(clip_age_label(ago(30 * 3600), now), "1 day ago");
    assert_eq!(clip_age_label(ago(5 * 86_400), now), "5 days ago");
    // A clock that was set back must not panic or go negative.
    assert_eq!(clip_age_label(now + Duration::from_secs(60), now), "just now");
}

/// The settings and clips windows must fit under the top bar on every
/// screen, and use most of the height: the old fixed 540 px window
/// showed half of each tab on a 1080p screen.
#[test]
fn test_windows_fit_the_screen_and_use_its_height() {
    for (w, h) in [(1024.0_f32, 600.0_f32), (1280.0, 720.0), (1366.0, 768.0), (1920.0, 1080.0), (2560.0, 1440.0), (3840.0, 2160.0)] {
        let rect = modal_rect_for(Vec2::new(w, h));
        assert!(rect.left() >= 0.0 && rect.right() <= w, "{}x{}: window leaves the screen sideways: {:?}", w, h, rect);
        assert!(rect.top() >= 48.0 && rect.bottom() <= h, "{}x{}: window leaves the screen or covers the top bar: {:?}", w, h, rect);
        if (720.0..=1100.0).contains(&h) {
            assert!(rect.height() >= (h - 48.0) * 0.8, "{}x{}: window is only {} px tall", w, h, rect.height());
        }
    }
}

fn hud_source() -> &'static str {
    include_str!("hud.rs")
}

/// The gallery and its trimmer existed, but nothing in the overlay
/// opened them.
#[test]
fn test_gallery_can_be_opened_from_the_hud() {
    assert!(hud_source().contains("ShadowPlayView::Gallery"), "the HUD has no way into the gallery");
}

/// "Save 1 min" and "Save 10 min" both saved the whole buffer, and
/// "Pause" only closed the menu.
#[test]
fn test_hud_menus_offer_only_what_they_do() {
    for fake in ["\"Save 1 min\"", "\"Save 10 min\"", "\"Pause\""] {
        assert!(!hud_source().contains(fake), "the HUD still offers {}", fake);
    }
}

/// The overlay draws on a transparent surface. This puts a stand-in for
/// a game frame behind it, with a bright band, so the translucent parts
/// and the text over them can be judged.
fn composite_over_backdrop(image: &mut image::RgbaImage) {
    let (w, h) = image.dimensions();
    for (x, y, px) in image.enumerate_pixels_mut() {
        let fx = x as f32 / w.max(1) as f32;
        let fy = y as f32 / h.max(1) as f32;
        let band = if (0.30..0.38).contains(&fy) { 70.0 } else { 0.0 };
        let backdrop = [40.0 + 120.0 * fx + band, 70.0 + 90.0 * fy + band, 110.0 + 70.0 * (1.0 - fx) + band];
        // The render target holds premultiplied colour.
        let uncovered = 1.0 - px[3] as f32 / 255.0;
        for (channel, behind) in px.0.iter_mut().take(3).zip(backdrop) {
            *channel = (*channel as f32 + behind * uncovered).min(255.0) as u8;
        }
        px[3] = 255;
    }
}

/// Reference images, committed. A render that differs fails the test;
/// the new render and a diff image are written next to the reference.
const SNAPSHOT_DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/snapshots/overlay");

fn save_shot<State>(
    harness: &mut egui_kittest::Harness<'_, State>,
    dir: &std::path::Path,
    name: &str,
    failures: &mut Vec<String>,
) {
    harness.run_steps(6);
    let mut image = harness.render().unwrap_or_else(|e| panic!("rendering {}: {}", name, e));
    composite_over_backdrop(&mut image);
    image.save(dir.join(format!("{}.png", name))).unwrap_or_else(|e| panic!("saving {}: {}", name, e));
    let options = egui_kittest::SnapshotOptions::new().output_path(SNAPSHOT_DIR);
    if let Err(e) = egui_kittest::try_image_snapshot_options(&image, name, &options) {
        failures.push(format!("{}: {}", name, e));
    }
}

fn sample_clips() -> Vec<VideoClipInfo> {
    // Ages sit in the middle of their display unit, so a render a few
    // seconds later still shows the same label.
    let now = SystemTime::now();
    let minutes = |m: u64| now - Duration::from_secs(m * 60);
    [
        ("Replay-21-14-07_12-12-2026.mp4", 48_300_000u64, true, minutes(12 * 60 + 30)),
        ("Recording-20-58-31_12-12-2026.mp4", 1_920_000_000, false, minutes(12 * 60 + 40)),
        ("Replay-19-02-44_11-12-2026.mp4", 61_700_000, true, minutes(30 * 60)),
        ("Replay-18-40-10_11-12-2026.mp4", 12_100_000, true, minutes(31 * 60)),
        ("Recording-16-22-05_09-12-2026.mp4", 734_000_000, false, minutes((3 * 24 + 2) * 60)),
        ("Replay-23-51-36_05-12-2026.mp4", 97_400_000, true, minutes((7 * 24 + 2) * 60)),
    ]
    .into_iter()
    .map(|(name, size_bytes, is_replay, modified)| VideoClipInfo {
        filename: name.to_string(),
        path: PathBuf::from("/home/user/Videos").join(name),
        size_bytes,
        modified,
        is_replay,
    })
    .collect()
}

/// Renders every overlay view to a PNG so the interface can be reviewed
/// without opening it over a live desktop. It needs a GPU or a software
/// Vulkan driver, so it only runs when SCYTHE_UI_SHOTS names the output
/// directory. CI sets it and uploads the images.
#[test]
fn render_overlay_views_to_png() {
    let Ok(dir) = std::env::var("SCYTHE_UI_SHOTS") else { return };
    let dir = PathBuf::from(dir);
    std::fs::create_dir_all(&dir).expect("screenshot directory");
    let mut failures = Vec::new();

    let config = ScytheConfig {
        output_directory: "/home/user/Videos".to_string(),
        screenshot_directory: "/home/user/Pictures/Screenshots".to_string(),
        ..ScytheConfig::default()
    };
    let (status_tx, status_rx) = channel::<DaemonStatus>();
    let mut app = ScytheOverlayApp::from_config(config, status_rx, Vec::new());
    app.app_version = "0.0.0";
    let mut harness = egui_kittest::Harness::builder()
        .with_size(egui::vec2(1920.0, 1080.0))
        .build_eframe(|cc| {
            setup_custom_fonts(&cc.egui_ctx, false);
            app
        });

    save_shot(&mut harness, &dir, "00-hud-no-daemon", &mut failures);

    let idle = DaemonStatus {
        audio_mode: "system".to_string(),
        show_cursor: true,
        mic_volume: 0.6,
        system_volume: 1.0,
        ..DaemonStatus::default()
    };
    // A running recorder answers several times a second. Each shot
    // steps 1.5 s of overlay time, so it gets a fresh answer first.
    let shoot = |harness: &mut egui_kittest::Harness<'_, ScytheOverlayApp>, status: &DaemonStatus, name: &str, failures: &mut Vec<String>| {
        status_tx.send(status.clone()).unwrap();
        save_shot(harness, &dir, name, failures);
    };
    shoot(&mut harness, &idle, "01-hud-idle", &mut failures);

    let busy = DaemonStatus {
        is_recording: true,
        recording_duration_sec: 83,
        is_replay_active: true,
        mic_level_peak: 0.35,
        system_level_peak: 0.7,
        ..idle.clone()
    };
    shoot(&mut harness, &busy, "02-hud-recording-replay-on", &mut failures);

    harness.press_key(egui::Key::Tab);
    shoot(&mut harness, &busy, "02b-hud-keyboard-focus", &mut failures);
    harness.press_key(egui::Key::Tab);
    harness.press_key(egui::Key::Tab);
    harness.press_key(egui::Key::Tab);

    harness.state_mut().replay_dropdown_open = true;
    shoot(&mut harness, &busy, "03-hud-replay-menu", &mut failures);
    harness.state_mut().replay_dropdown_open = false;
    harness.state_mut().record_dropdown_open = true;
    shoot(&mut harness, &busy, "04-hud-record-menu", &mut failures);
    harness.state_mut().record_dropdown_open = false;
    harness.state_mut().stream_dropdown_open = true;
    shoot(&mut harness, &busy, "05-hud-stream-menu", &mut failures);
    harness.state_mut().stream_dropdown_open = false;

    // Views are set directly: switch_view() saves the config on the way
    // out of Settings, and this test must not write one.
    for (name, tab) in [
        ("06-settings-replay", SettingsTab::Replay),
        ("07-settings-record", SettingsTab::Record),
        ("08-settings-livestream", SettingsTab::Livestream),
        ("09-settings-screenshot", SettingsTab::Screenshot),
        ("10-settings-general", SettingsTab::General),
    ] {
        let app = harness.state_mut();
        app.active_settings_tab = tab;
        app.current_view = ShadowPlayView::Settings(tab);
        shoot(&mut harness, &busy, name, &mut failures);
    }

    harness.state_mut().listening_keybind = Some(KeybindAction::SaveReplay);
    shoot(&mut harness, &busy, "11-settings-general-capturing-hotkey", &mut failures);
    harness.state_mut().listening_keybind = None;

    harness.state_mut().current_view = ShadowPlayView::Gallery;
    shoot(&mut harness, &busy, "12-gallery-empty", &mut failures);
    harness.state_mut().clips = sample_clips();
    shoot(&mut harness, &busy, "13-gallery", &mut failures);
    {
        let app = harness.state_mut();
        app.selected_clip_idx = Some(0);
        app.clip_duration_sec = 42.0;
        app.trim_start_sec = 6.0;
        app.trim_end_sec = 30.0;
    }
    shoot(&mut harness, &busy, "14-gallery-clip-selected", &mut failures);
    harness.state_mut().selected_clip_idx = None;

    harness.state_mut().current_view = ShadowPlayView::MainHud;
    harness.state_mut().show_hud_notification("INSTANT REPLAY", "Saved to Videos", crate::overlay::ToastIcon::Replay);
    // The notification animates on wall-clock time; let it slide in.
    std::thread::sleep(Duration::from_millis(500));
    shoot(&mut harness, &busy, "15-hud-notification", &mut failures);
    harness.state_mut().hud_notification = None;

    *harness.state_mut().update_status.lock().unwrap() = crate::updater::UpdateStatus::Available(crate::updater::ReleaseInfo {
        tag_name: "v0.3.0".to_string(),
        version: "0.3.0".to_string(),
        name: "Scythe v0.3.0".to_string(),
        html_url: "https://github.com/oiupoyt/scythe/releases/tag/v0.3.0".to_string(),
        release_notes: "### Fixed\n- Replays play their sound in step with the picture.\n- Recordings at 240 fps play at the right speed.\n\n### Changed\n- New overlay.".to_string(),
        has_update: true,
        assets: Vec::new(),
    });
    shoot(&mut harness, &busy, "16-update-available", &mut failures);
    *harness.state_mut().update_status.lock().unwrap() = crate::updater::UpdateStatus::Idle;

    harness.set_size(egui::vec2(1280.0, 720.0));
    shoot(&mut harness, &busy, "17-hud-720p", &mut failures);
    {
        let app = harness.state_mut();
        app.active_settings_tab = SettingsTab::Replay;
        app.current_view = ShadowPlayView::Settings(SettingsTab::Replay);
    }
    shoot(&mut harness, &busy, "18-settings-replay-720p", &mut failures);
    {
        let app = harness.state_mut();
        app.active_settings_tab = SettingsTab::General;
        app.current_view = ShadowPlayView::Settings(SettingsTab::General);
    }
    shoot(&mut harness, &busy, "19-settings-general-720p", &mut failures);
    drop(harness);

    for (name, title, subtitle, icon) in [
        ("20-toast-replay", "INSTANT REPLAY", "Saved to Videos", crate::overlay::ToastIcon::Replay),
        ("21-toast-recording", "RECORDING", "Recording started", crate::overlay::ToastIcon::Record),
        ("22-toast-error", "SCYTHE", "Error: failed to connect to daemon", crate::overlay::ToastIcon::Error),
    ] {
        let toast = ShadowPlayToastApp {
            title: title.to_string(),
            subtitle: subtitle.to_string(),
            icon,
            accent: resolve_accent_color(&ScytheConfig::default().accent_color),
            created_at: Instant::now(),
            duration: Duration::from_millis(2800),
            initial_setup: true,
        };
        let mut harness = egui_kittest::Harness::builder()
            .with_size(egui::vec2(380.0, 60.0))
            .build_eframe(|cc| {
                setup_custom_fonts(&cc.egui_ctx, false);
                toast
            });
        std::thread::sleep(Duration::from_millis(400));
        save_shot(&mut harness, &dir, name, &mut failures);
    }
    assert!(
        failures.is_empty(),
        "{} overlay render(s) differ from tests/snapshots/overlay (new and diff images are next to the references):\n{}",
        failures.len(),
        failures.join("\n")
    );
}

/// Settings offered 15 to 360 fps. The encoders run at 20 to 144, so
/// anything outside that recorded at a rate the user had not chosen.
#[test]
fn test_frame_rate_inputs_offer_only_what_the_encoder_runs_at() {
    let body = overlay_source();
    let inputs: Vec<&str> = body.lines().filter(|l| l.contains("numeric_input_box(") && l.contains("&mut self.target_fps,")).collect();
    assert_eq!(inputs.len(), 3, "expected the replay, record and stream frame rate inputs");
    for line in inputs {
        assert!(
            line.contains("&mut self.target_fps, crate::config::MIN_FPS, crate::config::MAX_FPS,"),
            "a frame rate input has its own limits: {}",
            line.trim()
        );
    }
}

#[test]
fn test_leaving_settings_applies_buffered_edits() {
    for leave_to in [ShadowPlayView::MainHud, ShadowPlayView::Gallery] {
        assert!(
            leaving_settings_needs_apply(ShadowPlayView::Settings(SettingsTab::Record), leave_to),
            "exit to {:?} dropped the edits",
            leave_to
        );
    }
}

/// Moving between settings tabs is not leaving Settings.
#[test]
fn test_switching_settings_tabs_does_not_apply() {
    assert!(!leaving_settings_needs_apply(
        ShadowPlayView::Settings(SettingsTab::Record),
        ShadowPlayView::Settings(SettingsTab::Replay),
    ));
}

/// Views that are not Settings have nothing buffered.
#[test]
fn test_leaving_other_views_does_not_apply() {
    assert!(!leaving_settings_needs_apply(ShadowPlayView::MainHud, ShadowPlayView::Gallery));
    assert!(!leaving_settings_needs_apply(ShadowPlayView::Gallery, ShadowPlayView::MainHud));
}

/// Save & Close ran register_hyprland_binds on the UI thread: dozens of
/// sequential hyprctl calls (65-73 on the first save, since rules are
/// set up once per process and the overlay is a new process each time),
/// freezing the overlay. The daemon already re-registers binds when it
/// handles the ReloadConfig that Save sends, so the overlay must not run
/// hyprctl itself.
#[test]
fn test_overlay_never_runs_hyprctl_binds_on_the_ui_thread() {
    let body = overlay_source();
    let sync_call = ["crate::hyprland_binds::register_hyprland_binds", "(&self.config);"].concat();
    assert!(!body.contains(&sync_call), "the overlay still registers Hyprland binds synchronously");
}

fn mods(ctrl: bool, alt: bool, shift: bool) -> egui::Modifiers {
    egui::Modifiers { alt, ctrl, shift, mac_cmd: false, command: ctrl }
}

/// A bare letter bound as a global hotkey hijacks typing everywhere in
/// the session. Capture must require a modifier for ordinary keys.
#[test]
fn test_capture_rejects_bare_letter() {
    assert_eq!(capture_keybind(egui::Key::A, mods(false, false, false)), KeybindCapture::NeedsModifier);
    assert_eq!(capture_keybind(egui::Key::Num5, mods(false, false, false)), KeybindCapture::NeedsModifier);
}

/// Function keys are not typed in text, so a bare F-key is fine.
#[test]
fn test_capture_allows_bare_function_key() {
    assert_eq!(capture_keybind(egui::Key::F9, mods(false, false, false)), KeybindCapture::Bound("F9".into()));
}

#[test]
fn test_capture_builds_modifier_combo() {
    assert_eq!(capture_keybind(egui::Key::R, mods(true, false, true)), KeybindCapture::Bound("Ctrl+Shift+R".into()));
    assert_eq!(capture_keybind(egui::Key::Z, mods(false, true, false)), KeybindCapture::Bound("Alt+Z".into()));
}

/// egui reports `command` equal to `ctrl` on Linux and Windows, so
/// Ctrl+X must not come out as Ctrl+Super+X or Super+X.
#[test]
fn test_capture_does_not_invent_super() {
    assert_eq!(capture_keybind(egui::Key::X, mods(true, false, false)), KeybindCapture::Bound("Ctrl+X".into()));
}

#[test]
fn test_capture_escape_cancels() {
    assert_eq!(capture_keybind(egui::Key::Escape, mods(false, false, false)), KeybindCapture::Cancel);
}

/// Changing settings tab must end capture, or the next key typed in
/// another tab (the stream key field, say) becomes a global hotkey.
#[test]
fn test_settings_tab_click_stops_keybind_capture() {
    let body = overlay_source();
    let direct = ["if btn_resp.clicked() {\n                            self.active_settings_tab = tab;", "\n                            self.current_view"].concat();
    assert!(!body.contains(&direct), "settings tab click bypasses switch_view and leaves keybind capture running");
}

/// No unit test may write the user's real config, rewrite autostart
/// files, run hyprctl or reload the live daemon. The settings-sync test
/// used to build a full ScytheOverlayApp and call save_and_apply_settings,
/// so every `cargo test` on a desktop overwrote ~/.config/scythe and
/// restarted the running recorder.
#[test]
fn test_unit_tests_do_not_touch_the_real_config() {
    let tests = include_str!("tests.rs");
    // Built from parts so this test does not match its own source.
    let forbidden_calls = [
        ["ScytheOverlayApp", "::new()"].concat(),
        [".save_and_apply", "_settings()"].concat(),
    ];
    for forbidden in forbidden_calls.iter() {
        assert!(
            !tests.contains(forbidden.as_str()),
            "a unit test calls {} which has real side effects",
            forbidden
        );
    }
}

/// Dragging a volume slider changes its value on almost every frame.
/// Each committed change saves the config and makes the daemon rebuild
/// audio capture, so committing mid-drag produced dozens of audio
/// restarts per second and dropouts in the recording.
#[test]
fn test_slider_does_not_commit_while_dragging() {
    // A 60-frame drag: value changes every frame, released on the last.
    let mut commits = 0;
    for frame in 0..60 {
        let released = frame == 59;
        if slider_should_commit(true, !released, released) {
            commits += 1;
        }
    }
    assert_eq!(commits, 1, "a single drag committed {} times", commits);
}

/// Changes that are not part of a drag (arrow keys, clicking the track)
/// commit immediately.
#[test]
fn test_slider_commits_on_keyboard_or_click_change() {
    assert!(slider_should_commit(true, false, false));
}

/// Releasing a drag commits, even when the last frame did not change the
/// value.
#[test]
fn test_slider_commits_on_drag_release_without_change() {
    assert!(slider_should_commit(false, false, true));
}

/// Nothing happened: nothing to commit.
#[test]
fn test_slider_idle_does_not_commit() {
    assert!(!slider_should_commit(false, false, false));
}

/// The Screenshot tab's Browse used the same picker channel as the
/// recording folder, and every pick was applied to the recording folder.
/// Choosing a screenshot folder silently moved where recordings go and
/// never changed the screenshot folder.
#[test]
fn test_screenshot_folder_pick_sets_screenshot_dir_only() {
    let mut dirs = PickedDirs { output: "/rec".into(), screenshot: "/shots".into() };
    apply_folder_pick(&mut dirs, FolderTarget::Screenshot, "/new/shots".into());
    assert_eq!(dirs.screenshot, "/new/shots");
    assert_eq!(dirs.output, "/rec", "screenshot pick changed the recording folder");
}

#[test]
fn test_recording_folder_pick_sets_output_dir_only() {
    let mut dirs = PickedDirs { output: "/rec".into(), screenshot: "/shots".into() };
    apply_folder_pick(&mut dirs, FolderTarget::Recording, "/new/rec".into());
    assert_eq!(dirs.output, "/new/rec");
    assert_eq!(dirs.screenshot, "/shots");
}

/// A cancelled picker returns an empty string; nothing changes.
#[test]
fn test_cancelled_pick_changes_nothing() {
    let mut dirs = PickedDirs { output: "/rec".into(), screenshot: "/shots".into() };
    apply_folder_pick(&mut dirs, FolderTarget::Screenshot, String::new());
    assert_eq!((dirs.output.as_str(), dirs.screenshot.as_str()), ("/rec", "/shots"));
}

fn idle_scene() -> RepaintNeeds {
    RepaintNeeds {
        animating: false,
        capturing_keybind: false,
        live_meters_visible: false,
        timer_running: false,
    }
}

/// With nothing moving on screen the overlay must not redraw on a frame
/// timer. Measured on the old code: 7.2% CPU and 557 wakeups/s idle.
/// Daemon status still arrives, so it must wake for that, but no faster
/// than the status poll rate.
#[test]
fn test_idle_overlay_does_not_redraw_at_frame_rate() {
    let wait = repaint_interval(&idle_scene()).expect("must still wake for daemon status");
    assert!(wait >= Duration::from_millis(150), "idle redraw every {:?}", wait);
}

/// A notification sliding in, or a keybind being captured, needs every
/// frame.
#[test]
fn test_animation_redraws_every_frame() {
    let mut s = idle_scene();
    s.animating = true;
    assert_eq!(repaint_interval(&s), Some(Duration::ZERO));
    let mut s = idle_scene();
    s.capturing_keybind = true;
    assert_eq!(repaint_interval(&s), Some(Duration::ZERO));
}

/// Live level meters decay smoothly, so they need a steady frame rate,
/// but not faster than the display.
#[test]
fn test_visible_meters_redraw_at_display_rate() {
    let mut s = idle_scene();
    s.live_meters_visible = true;
    let wait = repaint_interval(&s).unwrap();
    assert!(wait > Duration::ZERO && wait <= Duration::from_millis(17), "meters redraw every {:?}", wait);
}

/// A running recording timer only changes once a second; a 16 ms loop
/// for it is wasted work.
#[test]
fn test_recording_timer_alone_does_not_need_frame_rate() {
    let mut s = idle_scene();
    s.timer_running = true;
    let wait = repaint_interval(&s).unwrap();
    assert!(wait >= Duration::from_millis(100) && wait <= Duration::from_millis(500), "timer redraw every {:?}", wait);
}

#[test]
fn test_palette_accent_colors() {
    assert_eq!(resolve_accent_color("amd"), Color32::from_rgb(221, 0, 49));
    assert_eq!(resolve_accent_color("nvidia"), Color32::from_rgb(118, 185, 0));
    assert_eq!(resolve_accent_color("intel"), Color32::from_rgb(8, 109, 183));
    assert_eq!(resolve_accent_color("green"), Color32::from_rgb(34, 197, 94));
    assert_eq!(resolve_accent_color("blue"), Color32::from_rgb(56, 189, 248));
    assert_eq!(resolve_accent_color("yellow"), Color32::from_rgb(250, 204, 21));
    assert_eq!(resolve_accent_color("purple"), Color32::from_rgb(168, 85, 247));
    assert_eq!(resolve_accent_color("pink"), Color32::from_rgb(244, 63, 94));
    // Hex code parsing
    assert_eq!(resolve_accent_color("#76b900"), Color32::from_rgb(118, 185, 0));
    // Default fallback to AMD red
    assert_eq!(resolve_accent_color("unknown"), Color32::from_rgb(221, 0, 49));
}

#[test]
fn test_overlay_app_options_synchronization() {
    // Pure construction: no config file, poller, scan or update check.
    let (_status_tx, status_rx) = channel::<DaemonStatus>();
    let mut app = ScytheOverlayApp::from_config(ScytheConfig::default(), status_rx, Vec::new());
    app.restart_replay_on_save = false;
    app.video_quality_mode = "vbr".to_string();
    app.color_range = "full".to_string();
    app.config.audio_codec = "opus".to_string();
    app.record_low_power = true;
    app.show_replay_notifications = false;
    app.screenshot_resolution = "1080p".to_string();

    // Only the state-to-config copy; no save, hyprctl or daemon reload.
    app.sync_settings_into_config();

    assert!(!app.config.restart_replay_on_save);
    assert_eq!(app.config.video_quality_mode, "vbr");
    assert_eq!(app.config.color_range, "full");
    assert_eq!(app.config.audio_codec, "opus");
    assert!(app.config.record_low_power);
    assert!(!app.config.show_replay_notifications);
    assert_eq!(app.config.screenshot_resolution, "1080p");

    app.reset_settings_to_defaults();
    assert!(app.restart_replay_on_save);
    assert_eq!(app.video_quality_mode, "cbr");
    assert_eq!(app.color_range, "limited");
    assert_eq!(app.config.audio_codec, "opus");
    assert!(!app.record_low_power);
    assert!(app.show_replay_notifications);
    assert_eq!(app.screenshot_resolution, "native");
}

/// The settings window on one tab, with no daemon and no config file.
fn settings_harness(config: ScytheConfig, tab: SettingsTab) -> egui_kittest::Harness<'static, ScytheOverlayApp> {
    let (_status_tx, status_rx) = channel::<DaemonStatus>();
    let mut app = ScytheOverlayApp::from_config(config, status_rx, Vec::new());
    app.active_settings_tab = tab;
    app.current_view = ShadowPlayView::Settings(tab);
    egui_kittest::Harness::builder()
        .with_size(egui::vec2(1920.0, 1080.0))
        .build_state(|ctx, app: &mut ScytheOverlayApp| app.frame(ctx), app)
}

/// Settings offers four streaming services but knew three: Kick was saved
/// as "custom", and Custom RTMP as "twitch".
#[test]
fn test_every_streaming_service_is_saved_as_itself() {
    for (label, saved) in [("Twitch", "twitch"), ("YouTube", "youtube"), ("Kick", "kick"), ("Custom RTMP", "custom")] {
        let mut harness = settings_harness(ScytheConfig::default(), SettingsTab::Livestream);
        harness.get_by_label(label).click();
        harness.run_steps(2);
        harness.state_mut().sync_settings_into_config();
        assert_eq!(harness.state().config.stream_service, saved, "{} was saved as another service", label);
    }
}

/// The Livestream tab edits the bitrate recordings use, with a limit of
/// 25 Mbps: pressing + there cut a 50 Mbps recording bitrate in half.
#[test]
fn test_livestream_tab_does_not_cut_the_recording_bitrate() {
    let config = ScytheConfig { record_bitrate_kbps: 50_000, ..ScytheConfig::default() };
    let mut harness = settings_harness(config, SettingsTab::Livestream);
    harness.get_all_by_label("+").next().expect("the bitrate + button").click();
    harness.run_steps(2);
    harness.state_mut().sync_settings_into_config();
    assert!(
        harness.state().config.record_bitrate_kbps > 50_000,
        "pressing + set the bitrate to {} kbps",
        harness.state().config.record_bitrate_kbps
    );
}

/// The Record tab said "MP4 / H.264 + OPUS" whatever was selected.
#[test]
fn test_record_tab_names_the_selected_codecs() {
    let config = ScytheConfig { video_codec: "hevc".into(), audio_codec: "aac".into(), ..ScytheConfig::default() };
    let harness = settings_harness(config, SettingsTab::Record);
    assert!(harness.query_by_label_contains("HEVC video, AAC audio").is_some(), "the Record tab names other codecs");
}

/// General showed "(Latest)" beside the version even with an update out.
#[test]
fn test_version_is_not_called_the_latest_when_an_update_is_out() {
    let mut harness = settings_harness(ScytheConfig::default(), SettingsTab::General);
    *harness.state_mut().update_status.lock().unwrap() = crate::updater::UpdateStatus::Available(crate::updater::ReleaseInfo {
        version: "99.0.0".into(),
        has_update: true,
        ..Default::default()
    });
    harness.state_mut().update_dismissed = true;
    harness.run_steps(2);
    assert!(harness.query_by_label_contains("Latest").is_none(), "an outdated version is labelled as the latest");
}
