//! Global hotkeys where no compositor binds them for us: X11 and Windows.

use crate::client;
use crate::config::ScytheConfig;
use crate::hotkey::{HotkeyAction, parse_hotkey};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState, hotkey::HotKey};
use std::time::{Duration, Instant};

/// How often the config is checked for changed hotkeys.
const CONFIG_CHECK: Duration = Duration::from_millis(800);

pub fn run() -> client::Outcome {
    #[cfg(target_os = "windows")]
    let _running = match claim_single_instance() {
        Some(mutex) => mutex,
        None => return Ok(()),
    };

    let mut config = ScytheConfig::load();
    announce_session(&config);
    let manager = match GlobalHotKeyManager::new() {
        Ok(manager) => manager,
        Err(e) => {
            eprintln!("Global hotkeys are not available: {}", e);
            return Ok(());
        }
    };
    let mut registered = register(&manager, &mut config);

    let events = GlobalHotKeyEvent::receiver();
    let mut checked = Instant::now();
    loop {
        if checked.elapsed() > CONFIG_CHECK {
            checked = Instant::now();
            let mut new = ScytheConfig::load();
            if HotkeyAction::ALL.iter().any(|action| action.hotkey(&mut new) != action.hotkey(&mut config)) {
                for (hotkey, _) in registered.drain(..) {
                    let _ = manager.unregister(hotkey);
                }
                config = new;
                registered = register(&manager, &mut config);
            }
        }
        while let Ok(event) = events.try_recv() {
            let pressed = registered.iter().find(|(hotkey, _)| hotkey.id() == event.id);
            if let Some((_, action)) = pressed
                && event.state == HotKeyState::Pressed
            {
                let action = *action;
                std::thread::spawn(move || {
                    let _ = client::act(action);
                });
            }
        }
        wait_for_input();
    }
}

fn announce_session(config: &ScytheConfig) {
    let wayland = std::env::var("XDG_SESSION_TYPE").is_ok_and(|session| session.eq_ignore_ascii_case("wayland"));
    if crate::hyprland_binds::is_hyprland() {
        crate::hyprland_binds::register_hyprland_binds(config);
        crate::hyprland_binds::spawn_hyprland_reload_watcher();
    } else if wayland {
        println!("This compositor may not allow global hotkeys. Bind `scythe --menu` and `scythe --save` in its settings.");
    }
    println!("Listening for global hotkeys (overlay: {}, replay: {}, record: {})", config.menu_hotkey, config.save_hotkey, config.record_hotkey);
}

/// Registers every hotkey that is set. One that cannot be read falls back to
/// its default, with a message.
fn register(manager: &GlobalHotKeyManager, config: &mut ScytheConfig) -> Vec<(HotKey, HotkeyAction)> {
    let mut registered = Vec::new();
    for action in HotkeyAction::ALL {
        // Hyprland has this one bound already.
        if action == HotkeyAction::Menu && crate::hyprland_binds::is_hyprland() {
            continue;
        }
        let combo = action.hotkey(config).clone();
        if combo.trim().is_empty() {
            continue;
        }
        let hotkey = parse_hotkey(&combo).or_else(|| {
            let default = action.hotkey(&mut ScytheConfig::default()).clone();
            eprintln!("Cannot use \"{}\" for {}; using {}", combo, action.label(), default);
            parse_hotkey(&default)
        });
        let Some(hotkey) = hotkey else { continue };
        match manager.register(hotkey) {
            Ok(()) => registered.push((hotkey, action)),
            Err(e) => eprintln!("Cannot register {} for {}: {}", combo, action.label(), e),
        }
    }
    registered
}

#[cfg(not(target_os = "windows"))]
fn wait_for_input() {
    std::thread::sleep(Duration::from_millis(30));
}

/// Hotkeys arrive as window messages, so the queue has to be pumped.
#[cfg(target_os = "windows")]
fn wait_for_input() {
    use windows::Win32::UI::WindowsAndMessaging::{
        DispatchMessageW, MSG, MWMO_INPUTAVAILABLE, MsgWaitForMultipleObjectsEx, PM_REMOVE, PeekMessageW, QS_ALLINPUT, TranslateMessage,
    };
    unsafe {
        let _ = MsgWaitForMultipleObjectsEx(None, 200, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
        let mut message = MSG::default();
        while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
}

#[cfg(target_os = "windows")]
const INSTANCE_MUTEX: windows::core::PCWSTR = windows::core::w!("Local\\scythe_hotkeys_single_instance");

/// Takes the mutex that marks a running loop. None if there is one already.
#[cfg(target_os = "windows")]
fn claim_single_instance() -> Option<windows::Win32::Foundation::HANDLE> {
    use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError};
    use windows::Win32::System::Threading::CreateMutexW;
    unsafe {
        let mutex = CreateMutexW(None, true, INSTANCE_MUTEX).ok()?;
        (GetLastError() != ERROR_ALREADY_EXISTS).then_some(mutex)
    }
}

#[cfg(target_os = "windows")]
pub fn is_running() -> bool {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{OpenMutexW, SYNCHRONIZATION_ACCESS_RIGHTS};
    unsafe {
        OpenMutexW(SYNCHRONIZATION_ACCESS_RIGHTS(0x0010_0000), false, INSTANCE_MUTEX)
            .map(|mutex| {
                let _ = CloseHandle(mutex);
            })
            .is_ok()
    }
}
