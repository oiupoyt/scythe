//! Carries out what the command line and the hotkeys ask for, and tells the
//! user how it went.

use crate::cli::{self, Request};
use crate::config::{ConfigPatch, ScytheConfig};
use crate::hotkey::HotkeyAction;
use crate::ipc::{Command, query_status, send_command};
use crate::overlay::{ToastIcon, folder_label, show_shadowplay_toast};
use crate::pidfile;
use std::time::Duration;

pub type Outcome = Result<(), Box<dyn std::error::Error + Send + Sync>>;

pub fn run(request: Request) -> Outcome {
    match request {
        Request::Daemon => crate::daemon::run_daemon(),
        Request::ToggleOverlay => {
            start_daemon(false);
            start_hotkey_loop();
            toggle_overlay();
            Ok(())
        }
        Request::ShowOverlay => {
            start_daemon(true);
            // The daemon opens it; without one, open it here.
            if send_command(Command::ShowOverlay).is_err() {
                start_hotkey_loop();
                toggle_overlay();
            }
            Ok(())
        }
        Request::HotkeyLoop => crate::hotkey_loop::run(),
        Request::Act(action) => act(action),
        Request::StartRecording => tell(Command::StartRecording, "RECORDING", "Recording started", ToastIcon::Record),
        Request::StopRecording => tell(Command::StopRecording, "RECORDING", &saved_to(), ToastIcon::Save),
        Request::Reload => {
            start_daemon(true);
            send_command(Command::ReloadConfig)
        }
        Request::Status => print_status(),
        Request::Quit => send_command(Command::StopDaemon),
        Request::Toast { title, subtitle, icon } => {
            crate::overlay::run_egui_toast(&title, &subtitle, ToastIcon::from_name(&icon));
            Ok(())
        }
        Request::Help => {
            print!("{}", cli::help());
            Ok(())
        }
        Request::Version => {
            println!("scythe {}", crate::updater::CURRENT_VERSION);
            Ok(())
        }
    }
}

/// Does what a hotkey is for, and returns at once.
pub fn act_in_background(action: HotkeyAction) {
    std::thread::spawn(move || {
        println!("Hotkey: {}", action.label());
        if let Err(e) = act(action) {
            eprintln!("{}: {}", action.label(), e);
        }
    });
}

/// Does what a hotkey is for.
pub fn act(action: HotkeyAction) -> Outcome {
    match action {
        // From the hotkey loop, which must keep running: a process of its own.
        HotkeyAction::Menu => {
            start_daemon(true);
            crate::platform::spawn_detached(crate::platform::self_command().arg("--menu"));
            Ok(())
        }
        HotkeyAction::SaveReplay => save_replay(),
        HotkeyAction::ToggleRecord => toggle_recording(),
        HotkeyAction::PauseRecord => toggle_pause(),
        HotkeyAction::ToggleReplay => toggle_replay(),
        HotkeyAction::SaveLastMinute => save_last(60),
        HotkeyAction::SaveLastTenMinutes => save_last(600),
        HotkeyAction::ToggleStream => toggle_streaming(),
        HotkeyAction::Screenshot => screenshot(),
        HotkeyAction::ToggleCursor => toggle_cursor(),
        HotkeyAction::MuteMic => toggle_mute("MICROPHONE", 0.60, |config| &mut config.mic_volume),
        HotkeyAction::MuteSystem => toggle_mute("SYSTEM AUDIO", 1.00, |config| &mut config.system_volume),
    }
}

/// How long an overlay may take to save its settings before it is ended.
const OVERLAY_CLOSES_IN: Duration = Duration::from_secs(7);

/// Two triggers for one key press can arrive together. An overlay younger
/// than this is that same press, not a request to close it.
const JUST_OPENED: Duration = Duration::from_millis(400);

fn toggle_overlay() {
    let path = crate::ipc::get_overlay_pid_path();
    let age = std::fs::metadata(&path).and_then(|m| m.modified()).ok().and_then(|at| at.elapsed().ok());
    if age.is_some_and(|age| age < JUST_OPENED) {
        return;
    }
    if let Some(open) = pidfile::other_owner(&path) {
        pidfile::end(open, OVERLAY_CLOSES_IN);
        let _ = std::fs::remove_file(&path);
        return;
    }
    pidfile::claim(&path);
    crate::overlay::run_egui_overlay();
}

/// Starts the recorder if it is not running, and waits until it answers if
/// `wait` is set.
fn start_daemon(wait: bool) {
    if query_status().is_ok() {
        return;
    }
    #[cfg(target_os = "linux")]
    if crate::hyprland_binds::is_hyprland() {
        let _ = std::process::Command::new("systemctl")
            .args(["--user", "start", "xdg-desktop-portal-hyprland"])
            .status();
    }
    crate::platform::spawn_detached(crate::platform::self_command().arg("daemon"));
    if !wait {
        return;
    }
    for _ in 0..25 {
        std::thread::sleep(Duration::from_millis(100));
        if query_status().is_ok() {
            return;
        }
    }
}

/// Starts the process that listens for hotkeys, unless one is running.
/// Only Windows needs it: on Linux the recorder listens.
fn start_hotkey_loop() {
    #[cfg(target_os = "windows")]
    if !crate::hotkey_loop::is_running() {
        crate::platform::spawn_detached(crate::platform::self_command().arg("--hotkeys"));
    }
}

/// Has the recorder do something and says `done`, or why it did not work.
fn tell(command: Command, title: &str, done: &str, icon: ToastIcon) -> Outcome {
    start_daemon(true);
    let result = send_command(command);
    match &result {
        Ok(()) => show_shadowplay_toast(title, done, icon),
        Err(e) => show_shadowplay_toast(title, &format!("Failed: {}", e), ToastIcon::Error),
    }
    result
}

/// "Saved to Videos", with the folder recordings really go to.
fn saved_to() -> String {
    format!("Saved to {}", folder_label(&ScytheConfig::load().output_directory))
}

fn save_replay() -> Outcome {
    tell(Command::SaveReplay, "INSTANT REPLAY", &saved_to(), ToastIcon::Replay)
}

fn save_last(seconds: u32) -> Outcome {
    tell(Command::SaveReplayLast(seconds), "INSTANT REPLAY", &saved_to(), ToastIcon::Replay)
}

fn toggle_replay() -> Outcome {
    start_daemon(true);
    let on = !query_status().is_ok_and(|status| status.is_replay_active);
    tell(Command::SetReplay(on), "INSTANT REPLAY", if on { "Replay is on" } else { "Replay is off" }, ToastIcon::Replay)
}

fn toggle_recording() -> Outcome {
    start_daemon(true);
    if query_status().is_ok_and(|status| status.is_recording) {
        tell(Command::StopRecording, "RECORDING", &saved_to(), ToastIcon::Save)
    } else {
        tell(Command::StartRecording, "RECORDING", "Recording started", ToastIcon::Record)
    }
}

fn toggle_pause() -> Outcome {
    let (done, icon) = if query_status().is_ok_and(|status| status.is_paused) {
        ("Recording resumed", ToastIcon::Record)
    } else {
        ("Recording paused", ToastIcon::Info)
    };
    tell(Command::TogglePause, "RECORDING", done, icon)
}

fn toggle_streaming() -> Outcome {
    start_daemon(true);
    let (done, icon) = if query_status().is_ok_and(|status| status.is_streaming) {
        ("Stream stopped", ToastIcon::Info)
    } else {
        ("Livestream started", ToastIcon::Record)
    };
    tell(Command::ToggleStreaming, "LIVESTREAM", done, icon)
}

fn toggle_cursor() -> Outcome {
    start_daemon(true);
    let shown = query_status().map(|status| status.show_cursor).unwrap_or_else(|_| ScytheConfig::load().show_cursor);
    let done = if shown { "Hidden from recording" } else { "Visible in recording" };
    tell(Command::ToggleCursor, "MOUSE CURSOR", done, ToastIcon::Cursor)
}

fn screenshot() -> Outcome {
    match crate::screenshot::take(&ScytheConfig::load()) {
        Ok(path) => {
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            show_shadowplay_toast("SCREENSHOT", &format!("Saved to {}", name), ToastIcon::Screenshot);
            Ok(())
        }
        Err(e) => {
            show_shadowplay_toast("SCREENSHOT", &format!("Not saved: {}", e), ToastIcon::Error);
            Err(e.into())
        }
    }
}

/// Sets a volume to 0, or back to its usual level.
fn toggle_mute(title: &str, usual: f32, volume: fn(&mut ScytheConfig) -> &mut f32) -> Outcome {
    let before = ScytheConfig::load();
    let mut after = before.clone();
    let muted = *volume(&mut after) < 0.05;
    *volume(&mut after) = if muted { usual } else { 0.0 };
    if let Err(e) = ScytheConfig::update(&ConfigPatch::between(&before, &after)) {
        show_shadowplay_toast(title, &format!("Not changed: {}", e), ToastIcon::Error);
        return Err(e);
    }
    // Sent before returning: from a thread, this process could end first.
    // Without a recorder there is nothing to tell; it reads the file later.
    let _ = send_command(Command::ReloadConfig);
    show_shadowplay_toast(title, if muted { "Unmuted" } else { "Muted" }, ToastIcon::Info);
    Ok(())
}

/// Asking for the status must not start a recorder to ask.
fn print_status() -> Outcome {
    let status = query_status().map_err(|_| "the recorder is not running")?;
    let since = |on: bool, seconds: u64, off: &str, label: &str| if on { format!("{} ({}s)", label, seconds) } else { off.to_string() };
    println!("Daemon Status:");
    println!("  State: {}", since(status.is_recording, status.recording_duration_sec, "IDLE", "RECORDING"));
    println!("  Livestream: {}", since(status.is_streaming, status.streaming_duration_sec, "OFF", "STREAMING"));
    println!("  Instant Replay: {}", if status.is_replay_active { "ACTIVE" } else { "OFF" });
    println!("  Audio Mode: {}", status.audio_mode);
    println!("  Mic Volume: {:.0}%", status.mic_volume * 100.0);
    println!("  System Volume: {:.0}%", status.system_volume * 100.0);
    println!("  Show Cursor: {}", status.show_cursor);
    Ok(())
}
