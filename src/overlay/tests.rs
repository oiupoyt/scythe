//! What the overlay does, driven without a screen.

use super::*;

#[test]
fn test_messages_open_and_close_the_overlay() {
    let mut overlay = Overlay::default();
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
    let mut overlay = Overlay::default();
    overlay.receive(OverlayMessage::Toast { title: "REPLAY".into(), text: "Saved".into(), icon: ToastIcon::Save });
    assert_eq!((overlay.shows(true), overlay.shows(false)), (true, false));
}

#[test]
fn test_folder_label_is_the_last_folder_name() {
    assert_eq!(folder_label("/home/user/Videos"), "Videos");
    assert_eq!(folder_label("/home/user/my stuff/clips/"), "clips");
    assert_eq!(folder_label("  /mnt/games  "), "games");
}

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;

type Bench = Harness<'static, Overlay>;

/// Keeps the jobs instead of doing them.
#[derive(Clone, Default)]
struct Jobs(std::rc::Rc<std::cell::RefCell<Vec<Job>>>);

impl Work for Jobs {
    fn run(&mut self, job: Job) {
        self.0.borrow_mut().push(job);
    }

    fn watch(&mut self, _: Watch) {}
}

fn bench(size: Vec2, set: impl FnOnce(&mut Overlay)) -> Bench {
    let mut overlay = Overlay { open: true, online: true, ..Overlay::default() };
    overlay.config.output_directory = "/home/user/Videos".into();
    set(&mut overlay);
    overlay.draft = overlay.config.clone();
    Harness::builder().with_size(size).with_context_setup(prepare).build_ui_state(|ui, overlay: &mut Overlay| overlay.main_ui(ui), overlay)
}

const FULL_HD: Vec2 = Vec2::new(1920.0, 1080.0);

fn press(bench: &mut Bench, name: &str) {
    bench.get_by_label(name).click();
    bench.run_steps(3);
}

/// One click does the thing, on the tile itself.
#[test]
fn test_the_tiles_do_their_main_action_at_once() {
    let jobs = Jobs::default();
    let work = jobs.clone();
    let mut bench = bench(FULL_HD, |overlay| {
        overlay.work = Some(Box::new(work));
        overlay.status.is_replay_active = true;
        overlay.config.stream_key = "key".into();
    });
    for name in ["Save", "Start", "Go live"] {
        press(&mut bench, name);
    }
    let told: Vec<Command> = jobs.0.take().into_iter().filter_map(|job| if let Job::Tell { command, .. } = job { Some(command) } else { None }).collect();
    assert_eq!(told, [Command::SaveReplay, Command::StartRecording, Command::StartStreaming]);
}

#[test]
fn test_going_live_without_a_key_leads_to_where_it_goes() {
    let mut bench = bench(FULL_HD, |_| {});
    press(&mut bench, "Set up");
    assert_eq!(bench.state().page, Some(Page::Stream));
}

#[test]
fn test_escape_goes_back_and_then_closes() {
    let mut bench = bench(FULL_HD, |_| {});
    press(&mut bench, "Instant Replay");
    assert_eq!(bench.state().page, Some(Page::Replay));
    bench.key_press(egui::Key::Escape);
    bench.run_steps(2);
    assert_eq!((bench.state().page, bench.state().open), (None, true));
    bench.key_press(egui::Key::Escape);
    bench.run_steps(2);
    assert!(!bench.state().open);
}

fn saved(jobs: &Jobs) -> Vec<ConfigPatch> {
    jobs.0.take().into_iter().filter_map(|job| if let Job::Save(patch) = job { Some(patch) } else { None }).collect()
}

/// A change can restart the recorder, so it is written once, on leaving.
#[test]
fn test_a_page_is_saved_when_it_is_left() {
    for leave in ["Back", "Close", "Escape", "the menu key"] {
        let jobs = Jobs::default();
        let work = jobs.clone();
        let mut bench = bench(FULL_HD, |overlay| {
            overlay.work = Some(Box::new(work));
            overlay.page = Some(Page::Replay);
        });
        press(&mut bench, "More: Keep the last");
        press(&mut bench, "More: Keep the last");
        assert!(saved(&jobs).is_empty(), "saved while still editing");
        match leave {
            "Escape" => bench.key_press(egui::Key::Escape),
            "the menu key" => bench.key_press_modifiers(egui::Modifiers::ALT, egui::Key::Z),
            button => bench.get_by_label(button).click(),
        }
        bench.run_steps(3);
        let patches = saved(&jobs);
        assert_eq!(patches.len(), 1, "leaving by {}", leave);
        assert_eq!(patches[0].apply_to(&ScytheConfig::default()).replay_duration_sec, 120, "leaving by {}", leave);
        assert_eq!(bench.state().open, matches!(leave, "Back" | "Escape"), "leaving by {}", leave);
    }
}

#[test]
fn test_looking_at_a_page_saves_nothing() {
    let jobs = Jobs::default();
    let work = jobs.clone();
    let mut bench = bench(FULL_HD, |overlay| overlay.work = Some(Box::new(work)));
    press(&mut bench, "Instant Replay");
    press(&mut bench, "Back");
    assert!(jobs.0.take().is_empty());
}

/// "Saved" may only be said once it is, and a failure has to say why.
#[test]
fn test_what_the_recorder_answers_is_what_is_shown() {
    let mut overlay = Overlay::default();
    let icon = ToastIcon::Save;
    overlay.wake(Wake::Event(Event::Done { title: "RECORDING", result: Err("the disk is full".into()), icon }));
    assert_eq!(overlay.toast.as_ref().unwrap().text, "Failed: the disk is full");
    overlay.wake(Wake::Event(Event::Status(None)));
    assert_eq!(overlay.problem().as_deref(), Some("The recorder is not running."));
}

/// The screenshot must not show the overlay.
#[test]
fn test_a_screenshot_closes_the_overlay_first() {
    let mut bench = bench(FULL_HD, |_| {});
    press(&mut bench, "Screenshot");
    assert!(!bench.state().open);
}

/// Escape ends choosing keys, not the page, and the menu key can be chosen
/// again without closing the overlay.
#[test]
fn test_choosing_a_hotkey_takes_every_key() {
    let mut bench = bench(FULL_HD, |overlay| overlay.page = Some(Page::Hotkeys));
    let choose = "Change: Open or close the overlay";
    press(&mut bench, choose);
    bench.key_press(egui::Key::Escape);
    bench.run_steps(2);
    assert_eq!((bench.state().listening, bench.state().page), (None, Some(Page::Hotkeys)));
    press(&mut bench, choose);
    bench.key_press_modifiers(egui::Modifiers::ALT, egui::Key::Z);
    bench.run_steps(2);
    assert!(bench.state().open, "the keys being chosen closed the overlay");
    press(&mut bench, choose);
    bench.key_press_modifiers(egui::Modifiers::ALT, egui::Key::G);
    bench.run_steps(2);
    assert_eq!(bench.state().draft.menu_hotkey, "Alt+G");
}

#[test]
fn test_a_paused_recording_can_go_on() {
    let jobs = Jobs::default();
    let work = jobs.clone();
    let mut bench = bench(FULL_HD, |overlay| {
        overlay.work = Some(Box::new(work));
        overlay.status.is_recording = true;
        overlay.status.is_paused = true;
    });
    press(&mut bench, "Resume");
    assert!(matches!(jobs.0.take().as_slice(), [Job::Tell { command: Command::ResumeRecording, .. }]));
}

/// Kick was once saved as a custom service without its server.
#[test]
fn test_a_streaming_service_brings_its_server() {
    let mut bench = bench(FULL_HD, |overlay| overlay.page = Some(Page::Stream));
    press(&mut bench, "Kick");
    let draft = &bench.state().draft;
    assert_eq!(draft.stream_service, "kick");
    assert!(draft.stream_url.contains("live-video.net"), "{}", draft.stream_url);
    let server = draft.stream_url.clone();
    press(&mut bench, "Other");
    assert_eq!(bench.state().draft.stream_url, server, "an address of one's own starts from the last one");
}

/// Nobody knows of a setting that has to be scrolled to.
#[test]
fn test_every_page_fits() {
    let last = [
        (Page::Replay, "Tell me when it pauses or resumes"),
        (Page::Record, "Video"),
        (Page::Stream, "Change"),
        (Page::Video, "Low-power encoding"),
        (Page::Audio, "Microphone"),
        (Page::Files, "Show the cursor"),
        (Page::Scythe, "Reset to defaults"),
    ];
    for size in [FULL_HD, Vec2::new(1280.0, 720.0), Vec2::new(2560.0, 1080.0), Vec2::new(3840.0, 2160.0)] {
        for (page, name) in last {
            let bench = bench(size, |overlay| overlay.page = Some(page));
            let bottoms = bench.get_all_by_label(name).map(|node| node.rect().bottom());
            let bottom = bottoms.fold(0.0, f32::max);
            let scale = Look::new(accent(""), size);
            let window = size.y - scale.px(96.0);
            assert!(bottom > 0.0 && bottom < window, "{:?} at {:?}: {} ends at {}", page, size, name, bottom);
        }
    }
}

/// Renders for looking at, with a stand-in for a game behind them. Only made
/// when SCYTHE_UI_SHOTS names a folder, because they need a Vulkan driver.
#[test]
fn render_the_overlay() {
    let Ok(folder) = std::env::var("SCYTHE_UI_SHOTS") else { return };
    let folder = std::path::PathBuf::from(folder);
    std::fs::create_dir_all(&folder).unwrap();
    let shoot = |name: &str, size: Vec2, set: &dyn Fn(&mut Overlay)| {
        let mut bench = bench(size, |overlay| set(overlay));
        bench.run_steps(8);
        let mut image = bench.render().unwrap();
        let (w, h) = image.dimensions();
        for (x, y, pixel) in image.enumerate_pixels_mut() {
            let (x, y) = (x as f32 / w as f32, y as f32 / h as f32);
            let sky = [150.0 - 60.0 * y, 180.0 - 70.0 * y, 210.0 - 60.0 * y];
            let ground = [70.0 + 50.0 * x, 96.0 + 20.0 * x, 60.0];
            let hill = 0.56 + 0.07 * (x * 9.0).sin() + 0.02 * (x * 31.0).sin();
            let behind = if y < hill { sky } else { ground };
            let through = 1.0 - pixel[3] as f32 / 255.0;
            for (channel, behind) in pixel.0.iter_mut().zip(behind) {
                *channel = (*channel as f32 + behind * through).min(255.0) as u8;
            }
            pixel[3] = 255;
        }
        image.save(folder.join(format!("{}.png", name))).unwrap();
    };
    let idle = |_: &mut Overlay| {};
    let busy = |overlay: &mut Overlay| {
        overlay.status.is_replay_active = true;
        overlay.status.is_recording = true;
        overlay.status.recording_duration_sec = 83;
        overlay.config.stream_key = "key".into();
    };
    shoot("01-home-idle", FULL_HD, &idle);
    shoot("02-home-busy", FULL_HD, &busy);
    shoot("03-home-no-recorder", FULL_HD, &|overlay| overlay.online = false);
    shoot("03b-home-problem", FULL_HD, &|overlay| {
        overlay.status.problem = Some("Choose what to record in the screen share dialog".into());
    });
    shoot("04-replay", FULL_HD, &|overlay| overlay.page = Some(Page::Replay));
    let on = |page: Page| move |overlay: &mut Overlay| overlay.page = Some(page);
    shoot("08-record", FULL_HD, &on(Page::Record));
    shoot("09-stream", FULL_HD, &on(Page::Stream));
    shoot("10-video", FULL_HD, &on(Page::Video));
    shoot("11-audio", FULL_HD, &|overlay| {
        overlay.page = Some(Page::Audio);
        (overlay.status.system_level_peak, overlay.status.mic_level_peak) = (0.6, 0.3);
        overlay.sound = Some(Recordable { applications: vec!["Firefox".into(), "Hollow Knight".into()], ..Default::default() });
    });
    shoot("12-files", FULL_HD, &on(Page::Files));
    shoot("13-hotkeys", FULL_HD, &|overlay| {
        overlay.page = Some(Page::Hotkeys);
        overlay.listening = Some(HotkeyAction::SaveReplay);
    });
    shoot("14-scythe", FULL_HD, &on(Page::Scythe));
    shoot("15-audio-720p", Vec2::new(1280.0, 720.0), &on(Page::Audio));
    shoot("05-home-720p", Vec2::new(1280.0, 720.0), &busy);
    shoot("06-replay-720p", Vec2::new(1280.0, 720.0), &|overlay| overlay.page = Some(Page::Replay));
    shoot("07-home-ultrawide", Vec2::new(2560.0, 1080.0), &busy);
}
