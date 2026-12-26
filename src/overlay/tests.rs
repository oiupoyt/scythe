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
    let mut bench = bench(FULL_HD, |overlay| {
        overlay.status.is_replay_active = true;
        overlay.config.stream_key = "key".into();
    });
    for name in ["Save", "Start", "Go live"] {
        press(&mut bench, name);
    }
    let asked: Vec<Ask> = [Command::SaveReplay, Command::StartRecording, Command::StartStreaming].map(Ask::Tell).into();
    assert_eq!(bench.state().asked, asked);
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
    shoot("05-home-720p", Vec2::new(1280.0, 720.0), &busy);
    shoot("06-replay-720p", Vec2::new(1280.0, 720.0), &|overlay| overlay.page = Some(Page::Replay));
    shoot("07-home-ultrawide", Vec2::new(2560.0, 1080.0), &busy);
}
