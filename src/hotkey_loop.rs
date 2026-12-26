//! `scythe --hotkeys`: listening for global hotkeys in a process of its own.
//! Windows needs one. On Linux the recorder listens, and this is for using
//! the hotkeys without it.

#[cfg(not(target_os = "windows"))]
use crate::client;
use std::time::Duration;

#[cfg(target_os = "windows")]
pub use windows_loop::{is_running, run};

/// How often the config is checked for changed hotkeys.
const CONFIG_CHECK: Duration = Duration::from_millis(800);

#[cfg(target_os = "linux")]
pub fn run() -> client::Outcome {
    use crate::config::ScytheConfig;
    if crate::ipc::is_daemon_running() {
        println!("The recorder is running and listens for the hotkeys. There is nothing to do here.");
        return Ok(());
    }
    let mut config = ScytheConfig::load();
    crate::hotkey_binding::start(&config, |action| {
        println!("Pressed: {}", action.label());
        std::thread::spawn(move || {
            if let Err(e) = client::act(action) {
                eprintln!("{}: {}", action.label(), e);
            }
        });
    });
    tokio::runtime::Builder::new_current_thread().enable_all().build()?.block_on(async {
        use tokio::signal::unix::{SignalKind, signal};
        let mut ended = signal(SignalKind::terminate())?;
        let mut check = tokio::time::interval(CONFIG_CHECK);
        loop {
            tokio::select! {
                _ = tokio::signal::ctrl_c() => break,
                _ = ended.recv() => break,
                _ = check.tick() => {
                    let new = ScytheConfig::load();
                    if crate::hotkey::hotkeys_changed(&config, &new) {
                        crate::hotkey_binding::apply(&new);
                        config = new;
                    }
                }
            }
        }
        Ok::<(), std::io::Error>(())
    })?;
    // Binds in a compositor outlive this process.
    crate::hotkey_binding::stop();
    Ok(())
}

#[cfg(not(any(target_os = "linux", target_os = "windows")))]
pub fn run() -> client::Outcome {
    Err("global hotkeys are not supported on this system".into())
}

#[cfg(target_os = "windows")]
mod windows_loop {
    use super::CONFIG_CHECK;
    use crate::client;
    use crate::config::ScytheConfig;
    use crate::hotkey::{Combo, HotkeyAction, hotkeys_changed};
    use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState, hotkey::HotKey};
    use std::time::{Duration, Instant};

    fn parse_hotkey(text: &str) -> Option<HotKey> {
        Combo::parse(text).ok()?.for_windows()
    }

    pub fn run() -> client::Outcome {
        let _running = match claim_single_instance() {
            Some(mutex) => mutex,
            None => return Ok(()),
        };

        let mut config = ScytheConfig::load();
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
                let new = ScytheConfig::load();
                if hotkeys_changed(&config, &new) {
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

    /// Registers every hotkey that is set. One that cannot be read falls back to
    /// its default, with a message.
    fn register(manager: &GlobalHotKeyManager, config: &mut ScytheConfig) -> Vec<(HotKey, HotkeyAction)> {
        let mut registered = Vec::new();
        for action in HotkeyAction::ALL {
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

    /// Hotkeys arrive as window messages, so the queue has to be pumped.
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

    const INSTANCE_MUTEX: windows::core::PCWSTR = windows::core::w!("Local\\scythe_hotkeys_single_instance");

    /// Takes the mutex that marks a running loop. None if there is one already.
    fn claim_single_instance() -> Option<windows::Win32::Foundation::HANDLE> {
        use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError};
        use windows::Win32::System::Threading::CreateMutexW;
        unsafe {
            let mutex = CreateMutexW(None, true, INSTANCE_MUTEX).ok()?;
            (GetLastError() != ERROR_ALREADY_EXISTS).then_some(mutex)
        }
    }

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
}
