use super::*;
use crate::updater::{ReleaseInfo, UpdateStatus};
use egui::accesskit::Role;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;

/// Keeps the effects the overlay asked for instead of having them. Nothing
/// a test does can reach the user's config, recorder or files.
#[derive(Clone, Default)]
struct Recorder(std::rc::Rc<std::cell::RefCell<Vec<Effect>>>);

impl Effects for Recorder {
    fn run(&mut self, effect: Effect) {
        self.0.borrow_mut().push(effect);
    }
}

impl Recorder {
    fn take(&self) -> Vec<Effect> {
        self.0.take()
    }
}

fn test_app(config: ScytheConfig) -> (ScytheOverlayApp, Sender<Event>, Recorder) {
    let (events_tx, events) = channel();
    let effects = Recorder::default();
    let app = ScytheOverlayApp::with(config, events, Box::new(effects.clone()), Default::default());
    (app, events_tx, effects)
}

type OverlayHarness = Harness<'static, ScytheOverlayApp>;

/// The overlay showing `view`, on a 1080p screen.
fn overlay(config: ScytheConfig, view: ShadowPlayView) -> (OverlayHarness, Sender<Event>, Recorder) {
    let (mut app, events, effects) = test_app(config);
    app.current_view = view;
    let harness = Harness::builder()
        .with_size(egui::vec2(1920.0, 1080.0))
        .build_state(|ctx, app: &mut ScytheOverlayApp| app.frame(ctx), app);
    (harness, events, effects)
}

fn press(harness: &mut OverlayHarness, label: &str) {
    harness.get_by_role_and_label(Role::Button, label).click();
    harness.run_steps(3);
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
        let ratio = contrast_ratio(readable_accent(accent), theme::RAISED);
        assert!(ratio >= 4.5, "{} text has a contrast of {:.2} on the panels", label, ratio);
    }
}

/// Labels on the accent were white on every accent darker than a sum of its
/// channels: 2.4:1 on NVIDIA green.
#[test]
fn test_text_on_an_accent_fill_is_readable() {
    for (_, label, accent) in ACCENT_PALETTE {
        let ratio = contrast_ratio(text_on(accent), accent);
        assert!(ratio >= 4.5, "a label on {} has a contrast of {:.2}", label, ratio);
    }
    assert!(contrast_ratio(text_on(theme::RECORD), theme::RECORD) >= 4.5);
}

/// Text needs 4.5:1 and the outline of a control 3:1 (WCAG 2.2, 1.4.3 and
/// 1.4.11), on every surface they are drawn on.
#[test]
fn test_text_and_controls_stand_out_on_every_surface() {
    for surface in [theme::FIELD, theme::SIDEBAR, theme::WINDOW, theme::ROW, theme::BUTTON, theme::RAISED] {
        for text in [theme::TEXT, theme::TEXT_DIM] {
            let ratio = contrast_ratio(text, surface);
            assert!(ratio >= 4.5, "{:?} on {:?} has a contrast of {:.2}", text, surface, ratio);
        }
    }
    for surface in [theme::FIELD, theme::WINDOW, theme::ROW] {
        let ratio = contrast_ratio(theme::CONTROL_STROKE, surface);
        assert!(ratio >= 3.0, "outlines on {:?} have a contrast of {:.2}", surface, ratio);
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

/// The screens people have, from a small laptop to 4K.
const SCREENS: [(f32, f32); 7] =
    [(1024.0, 600.0), (1280.0, 720.0), (1366.0, 768.0), (1920.0, 1080.0), (2560.0, 1080.0), (2560.0, 1440.0), (3840.0, 2160.0)];

#[test]
fn test_windows_fit_under_the_top_bar() {
    for (w, h) in SCREENS {
        let rect = window_rect_for(Vec2::new(w, h));
        assert!(rect.left() >= 0.0 && rect.right() <= w, "{}x{}: window leaves the screen sideways: {:?}", w, h, rect);
        assert!(rect.top() >= TOP_BAR_H && rect.bottom() <= h, "{}x{}: window leaves the screen or covers the top bar: {:?}", w, h, rect);
    }
}

/// The old window showed half of each page on a 1080p screen. Every page
/// has to fit without scrolling.
#[test]
fn test_every_settings_page_fits_its_window() {
    let last = |tab| match tab {
        SettingsTab::Video => (Role::CheckBox, "Low-power encoding"),
        SettingsTab::Audio => (Role::RadioButton, "AAC"),
        SettingsTab::Replay => (Role::CheckBox, "Notify on power changes"),
        SettingsTab::Files => (Role::CheckBox, "Cursor in screenshots"),
        SettingsTab::Livestream => (Role::Button, "Change"),
        SettingsTab::Hotkeys => (Role::Button, "Reset hotkeys"),
        SettingsTab::Scythe => (Role::Button, "Reset to defaults"),
    };
    for (w, h) in SCREENS {
        for tab in SettingsTab::ALL {
            let (mut app, _events, _effects) = test_app(ScytheConfig::default());
            app.current_view = ShadowPlayView::Settings(tab);
            let harness = Harness::builder()
                .with_size(egui::vec2(w, h))
                .build_state(|ctx, app: &mut ScytheOverlayApp| app.frame(ctx), app);
            let (role, label) = last(tab);
            let bounds = harness.get_by_role_and_label(role, label).raw_bounds().expect("bounds");
            let window = harness.state().panel_rect;
            assert!(bounds.y1 as f32 <= window.bottom(), "{}x{}: {:?} ends at {}, its window at {}", w, h, tab, bounds.y1, window.bottom());
            assert!(bounds.x1 as f32 <= window.right(), "{}x{}: {:?} is wider than its window", w, h, tab);
        }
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
    let (mut app, events, _effects) = test_app(config);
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
        events.send(Event::Status(status.clone())).unwrap();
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

    harness.state_mut().open_menu = Some(HudCard::Replay);
    shoot(&mut harness, &busy, "03-hud-replay-menu", &mut failures);
    harness.state_mut().open_menu = Some(HudCard::Record);
    shoot(&mut harness, &busy, "04-hud-record-menu", &mut failures);
    harness.state_mut().open_menu = Some(HudCard::Stream);
    shoot(&mut harness, &busy, "05-hud-stream-menu", &mut failures);
    harness.state_mut().open_menu = None;

    for (name, tab) in [
        ("06-settings-video", SettingsTab::Video),
        ("07-settings-audio", SettingsTab::Audio),
        ("08-settings-replay", SettingsTab::Replay),
        ("09-settings-files", SettingsTab::Files),
        ("10-settings-livestream", SettingsTab::Livestream),
        ("11-settings-scythe", SettingsTab::Scythe),
        ("11b-settings-hotkeys", SettingsTab::Hotkeys),
    ] {
        harness.state_mut().current_view = ShadowPlayView::Settings(tab);
        shoot(&mut harness, &busy, name, &mut failures);
    }

    harness.state_mut().listening_keybind = Some(HotkeyAction::SaveReplay);
    shoot(&mut harness, &busy, "11c-settings-hotkeys-capturing", &mut failures);
    harness.state_mut().listening_keybind = None;

    harness.state_mut().current_view = ShadowPlayView::Gallery;
    shoot(&mut harness, &busy, "12-gallery-empty", &mut failures);
    harness.state_mut().clips = sample_clips();
    shoot(&mut harness, &busy, "13-gallery", &mut failures);
    {
        let app = harness.state_mut();
        app.selected_clip = Some(app.clips[0].path.clone());
        app.clip_duration_sec = 42.0;
        app.trim_start_sec = 6.0;
        app.trim_end_sec = 30.0;
    }
    shoot(&mut harness, &busy, "14-gallery-clip-selected", &mut failures);
    harness.state_mut().selected_clip = None;

    harness.state_mut().current_view = ShadowPlayView::MainHud;
    harness.state_mut().show_hud_notification("INSTANT REPLAY", "Saved to Videos", ToastIcon::Replay);
    // The notification animates on wall-clock time; let it slide in.
    std::thread::sleep(Duration::from_millis(500));
    shoot(&mut harness, &busy, "15-hud-notification", &mut failures);
    harness.state_mut().hud_notification = None;

    *harness.state_mut().update_status.lock().unwrap() = UpdateStatus::Available(ReleaseInfo {
        tag_name: "v0.3.0".to_string(),
        version: "0.3.0".to_string(),
        name: "Scythe v0.3.0".to_string(),
        html_url: "https://github.com/oiupoyt/scythe/releases/tag/v0.3.0".to_string(),
        release_notes: "### Fixed\n- Replays play their sound in step with the picture.\n- Recordings at 240 fps play at the right speed.\n\n### Changed\n- New overlay.".to_string(),
        has_update: true,
        assets: Vec::new(),
    });
    shoot(&mut harness, &busy, "16-update-available", &mut failures);
    *harness.state_mut().update_status.lock().unwrap() = UpdateStatus::Idle;

    harness.set_size(egui::vec2(1280.0, 720.0));
    shoot(&mut harness, &busy, "17-hud-720p", &mut failures);
    harness.state_mut().current_view = ShadowPlayView::Settings(SettingsTab::Video);
    shoot(&mut harness, &busy, "18-settings-video-720p", &mut failures);
    harness.state_mut().current_view = ShadowPlayView::Settings(SettingsTab::Hotkeys);
    shoot(&mut harness, &busy, "19-settings-hotkeys-720p", &mut failures);
    drop(harness);

    for (name, title, subtitle, icon) in [
        ("20-toast-replay", "INSTANT REPLAY", "Saved to Videos", ToastIcon::Replay),
        ("21-toast-recording", "RECORDING", "Recording started", ToastIcon::Record),
        ("22-toast-error", "SCYTHE", "Error: failed to connect to daemon", ToastIcon::Error),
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

/// Two values of a setting that differ from each other and the default.
fn edited_config() -> ScytheConfig {
    ScytheConfig { fps: 30, mic_volume: 0.35, stream_key: "secret".into(), ..ScytheConfig::default() }
}

/// The settings an effect writes, if it writes any.
fn written(effects: &[Effect]) -> Option<ScytheConfig> {
    effects.iter().find_map(|effect| match effect {
        Effect::UpdateConfig(patch) => Some(patch.apply_to(&ScytheConfig::default())),
        _ => None,
    })
}

const PROGRAM: ShadowPlayView = ShadowPlayView::Settings(SettingsTab::Scythe);
const HOTKEYS: ShadowPlayView = ShadowPlayView::Settings(SettingsTab::Hotkeys);
const VIDEO: ShadowPlayView = ShadowPlayView::Settings(SettingsTab::Video);
const LIVESTREAM: ShadowPlayView = ShadowPlayView::Settings(SettingsTab::Livestream);

/// Custom widgets take keyboard focus but drew their highlight only on
/// hover, so Tab moved an invisible focus.
#[test]
fn test_widgets_look_different_with_keyboard_focus() {
    let cases = [
        (ShadowPlayView::MainHud, Role::Button, "Record"),
        (ShadowPlayView::MainHud, Role::Button, "Clips"),
        (ShadowPlayView::MainHud, Role::Button, "Close Scythe"),
        (VIDEO, Role::Button, "Back"),
        (VIDEO, Role::Button, "Done"),
        (VIDEO, Role::CheckBox, "Show the cursor"),
        (VIDEO, Role::RadioButton, "HEVC"),
        (VIDEO, Role::Button, "Increase frame rate"),
        (VIDEO, Role::Button, "Livestream"),
        (ShadowPlayView::Settings(SettingsTab::Audio), Role::Slider, "System volume"),
        (HOTKEYS, Role::Button, "Change Save the replay: Ctrl+Shift+R"),
        (PROGRAM, Role::RadioButton, "Intel Blue"),
        (ShadowPlayView::Gallery, Role::Button, "Replay-21-14-07_12-12-2026.mp4"),
    ];
    for (view, role, label) in cases {
        let (mut harness, _events, _effects) = overlay(ScytheConfig::default(), view);
        harness.state_mut().clips = sample_clips();
        harness.run_steps(3);
        let before = harness.output().shapes.clone();
        harness.get_by_role_and_label(role, label).focus();
        harness.run_steps(3);
        assert!(harness.output().shapes != before, "{} looks the same with and without focus", label);
    }
}

/// The gallery and its trimmer existed, but nothing in the overlay opened
/// them.
#[test]
fn test_clips_open_from_the_hud() {
    let (mut harness, _events, effects) = overlay(ScytheConfig::default(), ShadowPlayView::MainHud);
    press(&mut harness, "Clips");
    assert_eq!(harness.state().current_view, ShadowPlayView::Gallery);
    assert!(effects.take().iter().any(|e| matches!(e, Effect::ListClips(_))), "the list was not refreshed");
}

/// "Save 1 min" and "Save 10 min" both saved the whole buffer, and "Pause"
/// only closed the menu. Every entry must do something.
#[test]
fn test_every_hud_menu_entry_does_something() {
    let entries = [
        ("Instant Replay", vec!["Turn on", "Save replay"]),
        ("Record", vec!["Start recording"]),
        ("Livestream", vec!["Start streaming"]),
    ];
    for (card, rows) in entries {
        for row in rows {
            let config = ScytheConfig { stream_key: "key".into(), ..ScytheConfig::default() };
            let (mut harness, _events, effects) = overlay(config, ShadowPlayView::MainHud);
            press(&mut harness, card);
            press(&mut harness, row);
            let told = harness.state().hud_notification.is_some();
            assert!(!effects.take().is_empty() || told, "{} > {} does nothing", card, row);
            assert_eq!(harness.state().open_menu, None, "{} > {} left the menu open", card, row);
        }
    }
}

/// "Recording saved" and "Saved to Videos" showed even when saving had
/// failed. Nothing is claimed until the recorder has answered.
#[test]
fn test_the_hud_says_what_the_recorder_answered() {
    let (mut harness, events, effects) = overlay(ScytheConfig::default(), ShadowPlayView::MainHud);
    press(&mut harness, "Record");
    press(&mut harness, "Start recording");
    assert!(matches!(effects.take().as_slice(), [Effect::Tell { command: Command::StartRecording, .. }]));
    assert!(harness.state().hud_notification.is_none(), "claimed something before the recorder answered");
    let failed = Event::Told { title: "RECORDING", result: Err("the disk is full".into()), icon: ToastIcon::Record };
    events.send(failed).unwrap();
    harness.run_steps(1);
    assert_eq!(harness.state().hud_notification.as_ref().unwrap().subtitle, "Failed: the disk is full");
}

/// Another process may have switched replay since the overlay read the
/// config. The HUD goes by what the recorder reports, and must write the
/// change even where its own copy already says so.
#[test]
fn test_replay_switch_is_written_when_the_config_copy_is_stale() {
    let config = ScytheConfig { replay_enabled: true, ..ScytheConfig::default() };
    let (mut harness, _events, effects) = overlay(config, ShadowPlayView::MainHud);
    press(&mut harness, "Instant Replay");
    press(&mut harness, "Turn on");
    let effects = effects.take();
    assert!(
        matches!(effects.as_slice(), [Effect::UpdateConfig(patch)] if patch.changes("replay_enabled")),
        "turning replay on wrote nothing: {:?}",
        effects
    );
}

#[test]
fn test_the_recorder_can_be_started_from_the_hud() {
    let (mut harness, _events, effects) = overlay(ScytheConfig::default(), ShadowPlayView::MainHud);
    harness.run_steps(12);
    press(&mut harness, "Start recorder");
    assert!(effects.take().iter().any(|e| matches!(e, Effect::StartRecorder)));
}

/// Leaving Settings by Back, Escape or the close button used to drop the
/// edited fields while the panel kept showing them.
#[test]
fn test_every_way_out_of_settings_applies_the_edits() {
    for exit in ["Done", "Back", "Close Scythe", "Escape", "the menu key"] {
        let (mut harness, events, effects) = overlay(ScytheConfig::default(), VIDEO);
        harness.state_mut().draft = edited_config();
        match exit {
            "Escape" => harness.press_key(egui::Key::Escape),
            "the menu key" => events.send(Event::CloseRequested).unwrap(),
            button => harness.get_by_role_and_label(Role::Button, button).click(),
        }
        harness.run_steps(3);
        let effects = effects.take();
        let saved = written(&effects).unwrap_or_else(|| panic!("{} dropped the edits: {:?}", exit, effects));
        assert_eq!((saved.fps, saved.mic_volume, saved.stream_key.as_str()), (30, 0.35, "secret"), "by {}", exit);
        assert!(matches!(effects[0], Effect::UpdateConfig(_)), "{} did something else first: {:?}", exit, effects);
    }
}

/// Clicks where a widget is, with the mouse. `click` on a node goes past the
/// mouse, so it cannot show what else reacts to the click.
fn mouse_click(harness: &mut OverlayHarness, label: &str) {
    let bounds = harness.get_by_role_and_label(Role::Button, label).raw_bounds().expect("bounds");
    let pos = egui::pos2(((bounds.x0 + bounds.x1) / 2.0) as f32, ((bounds.y0 + bounds.y1) / 2.0) as f32);
    let button = |pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    for event in [egui::Event::PointerMoved(pos), button(true), button(false), egui::Event::PointerGone] {
        harness.input_mut().events.push(event);
        harness.run_steps(1);
    }
    harness.run_steps(2);
}

/// The top bar is outside the window, so a click on Back also counted as a
/// click beside it: the view changed first, and what was then under the
/// mouse got the click. Back closed the overlay.
#[test]
fn test_top_bar_buttons_do_what_they_say_with_the_mouse() {
    let (mut harness, _events, effects) = overlay(ScytheConfig::default(), VIDEO);
    mouse_click(&mut harness, "Back");
    assert_eq!(harness.state().current_view, ShadowPlayView::MainHud);
    assert!(!effects.take().iter().any(|e| matches!(e, Effect::Exit)), "Back closed the overlay");

    let (mut harness, _events, effects) = overlay(ScytheConfig::default(), VIDEO);
    mouse_click(&mut harness, "Close Scythe");
    assert!(effects.take().iter().any(|e| matches!(e, Effect::Exit)), "the close button did not close");
}

/// Browse, Done, and then the choice in the dialog: it was thrown away.
#[test]
fn test_a_folder_picked_after_leaving_settings_counts() {
    let (mut harness, events, effects) = overlay(ScytheConfig::default(), ShadowPlayView::MainHud);
    events.send(Event::FolderPicked(FolderTarget::Recording, Some("/new".into()))).unwrap();
    harness.run_steps(1);
    assert_eq!(written(&effects.take()).expect("nothing was saved").output_directory, "/new");
}

/// A frame rate or codec change restarts the recorder, so looking through
/// Settings must not write anything.
#[test]
fn test_leaving_settings_unchanged_writes_nothing() {
    let (mut harness, _events, effects) = overlay(edited_config(), VIDEO);
    press(&mut harness, "Done");
    assert_eq!(harness.state().current_view, ShadowPlayView::MainHud);
    assert!(written(&effects.take()).is_none());
}

/// Changing tab keeps the edits without writing them, and must end hotkey
/// capture, or the next key typed in another tab (the stream key, say)
/// becomes a global hotkey.
#[test]
fn test_changing_tab_keeps_edits_and_stops_hotkey_capture() {
    let (mut harness, _events, effects) = overlay(ScytheConfig::default(), HOTKEYS);
    harness.state_mut().draft = edited_config();
    harness.state_mut().listening_keybind = Some(HotkeyAction::SaveReplay);
    press(&mut harness, "Livestream");
    assert_eq!(harness.state().current_view, LIVESTREAM);
    assert_eq!(harness.state().listening_keybind, None);
    assert_eq!(harness.state().draft.fps, 30);
    assert!(written(&effects.take()).is_none(), "changing tab wrote the config");
}

/// Reset used to leave the accent, the hotkeys, the audio source and the
/// audio codec as they were.
#[test]
fn test_reset_covers_every_setting() {
    let mut config = edited_config();
    config.accent_color = "pink".into();
    config.audio_mode = "muted".into();
    config.audio_codec = "aac".into();
    config.menu_hotkey = "Alt+M".into();
    config.output_directory = "/tmp/elsewhere".into();
    config.replay_enabled = false;
    let (mut harness, _events, _effects) = overlay(config, PROGRAM);
    press(&mut harness, "Reset to defaults");
    let expected = ScytheConfig { replay_enabled: false, ..ScytheConfig::default() };
    assert!(crate::config::ConfigPatch::between(&expected, &harness.state().draft).is_empty());
}

/// The file is read again when Settings opens. What was typed meanwhile
/// wins over it; what was not touched follows it.
#[test]
fn test_a_config_read_late_keeps_the_edits() {
    let (mut harness, events, _effects) = overlay(ScytheConfig::default(), VIDEO);
    harness.state_mut().draft.fps = 30;
    let on_disk = ScytheConfig { show_cursor: false, fps: 90, ..ScytheConfig::default() };
    events.send(Event::ConfigRead(Box::new(on_disk))).unwrap();
    harness.run_steps(1);
    let app = harness.state();
    assert_eq!((app.draft.fps, app.draft.show_cursor), (30, false));
    assert_eq!((app.config.fps, app.config.show_cursor), (90, false));
}

/// Hotkeys are bound by the recorder when the config is reloaded. The
/// overlay only records the choice, so nothing is bound twice.
#[test]
fn test_a_captured_hotkey_goes_to_the_config_and_nowhere_else() {
    let (mut harness, _events, effects) = overlay(ScytheConfig::default(), HOTKEYS);
    harness.state_mut().listening_keybind = Some(HotkeyAction::ToggleCursor);
    harness.press_key_modifiers(egui::Modifiers::ALT, egui::Key::K);
    harness.run_steps(2);
    assert_eq!(harness.state().draft.cursor_hotkey, "Alt+K");
    assert_eq!(harness.state().listening_keybind, None);
    assert!(effects.take().is_empty(), "capturing a hotkey did something at once");
}

/// Each action must reach a hotkey of its own.
#[test]
fn test_every_action_has_its_own_hotkey_setting() {
    let mut config = ScytheConfig::default();
    for (i, action) in HotkeyAction::ALL.into_iter().enumerate() {
        *action.hotkey(&mut config) = format!("Alt+F{}", i + 1);
    }
    for (i, action) in HotkeyAction::ALL.into_iter().enumerate() {
        assert_eq!(*action.hotkey(&mut config), format!("Alt+F{}", i + 1), "{} shares its setting", action.label());
    }
    reset_hotkeys(&mut config);
    assert!(crate::config::ConfigPatch::between(&config, &ScytheConfig::default()).is_empty());
}

/// Choosing a screenshot folder used to change where recordings go.
#[test]
fn test_a_picked_folder_goes_to_the_setting_it_was_picked_for() {
    let config = ScytheConfig { output_directory: "/rec".into(), screenshot_directory: "/shots".into(), ..ScytheConfig::default() };
    let (mut harness, events, _effects) = overlay(config, ShadowPlayView::Settings(SettingsTab::Files));
    let folders = |harness: &OverlayHarness| {
        let draft = &harness.state().draft;
        (draft.output_directory.clone(), draft.screenshot_directory.clone())
    };
    events.send(Event::FolderPicked(FolderTarget::Screenshot, Some("/new".into()))).unwrap();
    harness.run_steps(1);
    assert_eq!(folders(&harness), ("/rec".into(), "/new".into()));
    events.send(Event::FolderPicked(FolderTarget::Recording, None)).unwrap();
    harness.run_steps(1);
    assert_eq!(folders(&harness), ("/rec".into(), "/new".into()), "a cancelled dialog changed a folder");
}

/// Settings offers four streaming services but knew three: Kick was saved
/// as "custom", and Custom RTMP as "twitch".
#[test]
fn test_every_streaming_service_is_saved_as_itself() {
    for (label, saved) in [("Twitch", "twitch"), ("YouTube", "youtube"), ("Kick", "kick"), ("Custom RTMP", "custom")] {
        let (mut harness, _events, _effects) = overlay(ScytheConfig::default(), LIVESTREAM);
        harness.get_by_role_and_label(Role::RadioButton, label).click();
        harness.run_steps(3);
        assert_eq!(harness.state().draft.stream_service, saved, "{} was saved as another service", label);
    }
}

/// Recordings, replays and streams use one bitrate.
#[test]
fn test_the_bitrate_buttons_change_every_bitrate() {
    let config = ScytheConfig { record_bitrate_kbps: 50_000, ..ScytheConfig::default() };
    let (mut harness, _events, _effects) = overlay(config, VIDEO);
    press(&mut harness, "Increase bitrate");
    let draft = &harness.state().draft;
    assert_eq!((draft.record_bitrate_kbps, draft.replay_bitrate_kbps), (55_000, 55_000));
}

/// A bitrate set by hand to something between two Mbps values must not be
/// rounded just because the tab showing it was opened.
#[test]
fn test_looking_at_the_bitrate_does_not_round_it() {
    let config = ScytheConfig { record_bitrate_kbps: 12_500, replay_bitrate_kbps: 9_000, ..ScytheConfig::default() };
    let (mut harness, _events, effects) = overlay(config, VIDEO);
    press(&mut harness, "Done");
    assert!(written(&effects.take()).is_none());
}

/// Settings offered 15 to 360 fps. The encoders run at 20 to 144, so
/// anything outside that recorded at a rate the user had not chosen.
#[test]
fn test_the_frame_rate_stays_within_what_the_encoders_run_at() {
    for (from, button, to) in [(143, "Increase frame rate", crate::config::MAX_FPS), (22, "Decrease frame rate", crate::config::MIN_FPS)] {
        let config = ScytheConfig { fps: from, ..ScytheConfig::default() };
        let (mut harness, _events, _effects) = overlay(config, VIDEO);
        press(&mut harness, button);
        assert_eq!(harness.state().draft.fps, to, "{}", button);
    }
}

/// A number typed past the limit counts as the limit while it is typed.
#[test]
fn test_a_typed_number_is_brought_into_range() {
    const FIELD: NumberField = NumberField { name: "test", unit: "x", min: 20, max: 144, step: 5 };
    let mut harness = Harness::builder().build_ui_state(|ui, value: &mut u32| FIELD.show(ui, value), 60u32);
    harness.get_by_role(Role::TextInput).focus();
    harness.run_steps(2);
    harness.get_by_role(Role::TextInput).type_text("0");
    harness.run_steps(2);
    assert_eq!(*harness.state(), 144, "600 was not brought down to the limit");
}

/// Settings said "MP4 / H.264 + OPUS" whatever was selected.
#[test]
fn test_settings_name_the_selected_codecs() {
    let config = ScytheConfig { video_codec: "hevc".into(), audio_codec: "aac".into(), ..ScytheConfig::default() };
    let (harness, _events, _effects) = overlay(config, ShadowPlayView::Settings(SettingsTab::Files));
    assert!(harness.query_by_label_contains("HEVC video, AAC audio").is_some(), "other codecs are named");
}

/// Settings showed "(Latest)" beside the version even with an update out.
#[test]
fn test_version_is_not_called_the_latest() {
    let (harness, _events, _effects) = overlay(ScytheConfig::default(), PROGRAM);
    assert!(harness.query_by_label_contains("Latest").is_none(), "nothing checked that this is the latest version");
}

/// ffprobe answers later. An answer for a clip that is no longer selected
/// must not set the trimmer of the one that is.
#[test]
fn test_a_late_clip_length_only_applies_to_its_own_clip() {
    let (mut harness, events, effects) = overlay(ScytheConfig::default(), ShadowPlayView::Gallery);
    let clips = sample_clips();
    harness.state_mut().clips = clips.clone();
    harness.run_steps(1);
    press(&mut harness, &clips[1].filename);
    assert!(matches!(effects.take().as_slice(), [Effect::ProbeClip(path)] if *path == clips[1].path));
    events.send(Event::ClipProbed { path: clips[0].path.clone(), seconds: 12.0 }).unwrap();
    harness.run_steps(1);
    assert_eq!(harness.state().clip_duration_sec, 0.0);
    events.send(Event::ClipProbed { path: clips[1].path.clone(), seconds: 83.0 }).unwrap();
    harness.run_steps(1);
    assert_eq!((harness.state().clip_duration_sec, harness.state().trim_end_sec), (83.0, 83.0));
}

/// Deleting takes two presses.
#[test]
fn test_a_clip_is_deleted_on_the_second_press() {
    let (mut harness, _events, effects) = overlay(ScytheConfig::default(), ShadowPlayView::Gallery);
    let clip = sample_clips().remove(0);
    harness.state_mut().clips = vec![clip.clone()];
    harness.state_mut().selected_clip = Some(clip.path.clone());
    harness.run_steps(1);
    press(&mut harness, "Delete");
    assert!(effects.take().is_empty(), "deleted on the first press");
    press(&mut harness, "Delete this clip?");
    assert!(matches!(effects.take().as_slice(), [Effect::DeleteClip(path)] if *path == clip.path));
}

/// "Close" on a finished update did nothing, and an update chosen with "Do
/// not ask next time" ticked lost its window while it was installing.
#[test]
fn test_update_window_shows_when_it_should() {
    let available = UpdateStatus::Available(ReleaseInfo::default());
    let updating = UpdateStatus::Updating { version: "1".into(), progress: String::new() };
    let updated = UpdateStatus::Updated { version: "1".into(), message: String::new() };
    assert!(update_needs_popup(&available, false, false));
    assert!(!update_needs_popup(&available, true, false));
    assert!(!update_needs_popup(&available, false, true));
    assert!(update_needs_popup(&updating, true, true), "hidden while installing");
    assert!(update_needs_popup(&updated, false, true), "never said it was done");
    assert!(!update_needs_popup(&updated, true, false), "Close does nothing");
    assert!(!update_needs_popup(&UpdateStatus::Idle, false, false));
}

/// GPU Screen Recorder's formula: seconds times kbps over 8192.
#[test]
fn test_replay_size_estimate() {
    assert!((video_size_mb(60, 20) - 146.484).abs() < 0.01);
    assert!((video_size_mb(300, 50) - 1831.054).abs() < 0.01);
}

/// A failed update closed its window and said nothing.
#[test]
fn test_a_failed_update_says_why() {
    let (mut harness, _events, _effects) = overlay(ScytheConfig::default(), ShadowPlayView::MainHud);
    let set = |harness: &OverlayHarness, status| *harness.state().update_status.lock().unwrap() = status;
    // A check nobody asked for fails quietly.
    set(&harness, UpdateStatus::Failed("no network".into()));
    harness.run_steps(1);
    assert!(harness.state().hud_notification.is_none());
    set(&harness, UpdateStatus::Updating { version: "9".into(), progress: String::new() });
    harness.run_steps(1);
    set(&harness, UpdateStatus::Failed("the checksum is wrong".into()));
    harness.run_steps(1);
    assert_eq!(harness.state().hud_notification.as_ref().unwrap().subtitle, "the checksum is wrong");
}

#[test]
fn test_asking_for_updates_always_gets_an_answer() {
    let config = ScytheConfig { do_not_ask_updates: true, ..ScytheConfig::default() };
    let (mut harness, _events, _effects) = overlay(config, PROGRAM);
    press(&mut harness, "Check for updates");
    *harness.state().update_status.lock().unwrap() = UpdateStatus::UpToDate { version: "1.2.3".into() };
    harness.run_steps(1);
    assert_eq!(harness.state().hud_notification.as_ref().unwrap().subtitle, "v1.2.3 is the latest version");
    *harness.state().update_status.lock().unwrap() = UpdateStatus::Available(ReleaseInfo::default());
    harness.run_steps(1);
    assert!(harness.state().update_popup().is_some(), "asked for an update and was not told about it");
}
