//! Global hotkeys on Linux: asks whatever this session offers for the keys,
//! and carries out what is pressed. The daemon runs it, so hotkeys work
//! whenever Scythe runs.
//!
//! What each way can and cannot do is in docs/hotkeys.md.

mod hyprland;
mod portal;
mod service;
mod sway;
#[cfg(test)]
mod tests_support;
mod x11;

use crate::config::ScytheConfig;
use crate::hotkey::{Combo, HotkeyAction};
use crate::ipc::HotkeyProblem;
use crate::session::Session;
use crossbeam_channel::{Sender, bounded};
use service::{Message, Service};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

/// A hotkey to bind.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Hotkey {
    action: HotkeyAction,
    combo: Combo,
    /// As written in the config.
    text: String,
}

/// A hotkey that does not work, and why.
type Refusal = (HotkeyAction, String);

/// Called for every hotkey pressed. Must return at once.
type OnPress = Arc<dyn Fn(HotkeyAction) + Send + Sync>;

/// What came of binding.
enum Answer {
    Done(Vec<Refusal>),
    /// The user is being asked; a `Message::Refused` follows.
    Later,
}

/// One way of getting at keys that are pressed in other programs.
trait Binder: Send {
    /// Binds these hotkeys, and no others that were bound before.
    fn bind(&mut self, hotkeys: &[Hotkey]) -> Answer;
    fn unbind(&mut self);
    /// The other side dropped every bind by itself.
    fn forget(&mut self) {}
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Method {
    Hyprland,
    Sway,
    Portal,
    X11,
    /// X11 below a Wayland compositor. Keys arrive only while an X11 program
    /// has the focus, which most games are.
    X11Programs,
}

/// The ways to try, best first. A compositor asks nothing and knows every
/// key. X11 asks nothing either, but on Wayland it sees only its own
/// programs.
fn methods(session: Option<Session>) -> &'static [Method] {
    match session {
        Some(Session::Wayland) => &[Method::Hyprland, Method::Sway, Method::Portal, Method::X11Programs],
        Some(Session::X11) => &[Method::X11, Method::Portal],
        None => &[],
    }
}

/// The first way that works here.
fn open_first<T>(methods: &[Method], mut open: impl FnMut(Method) -> Result<T, String>) -> Result<T, String> {
    let mut reasons = Vec::new();
    for method in methods {
        match open(*method) {
            Ok(opened) => return Ok(opened),
            Err(e) => reasons.push(format!("{:?}: {}", method, e)),
        }
    }
    Err(reasons.join("; "))
}

fn open(method: Method, on_press: &OnPress, messages: &Sender<Message>) -> Result<Box<dyn Binder>, String> {
    let (on_press, messages) = (Arc::clone(on_press), messages.clone());
    Ok(match method {
        Method::Hyprland => Box::new(hyprland::Hyprland::open(on_press, messages)?),
        Method::Sway => Box::new(sway::Sway::open(on_press, messages)?),
        Method::Portal => Box::new(portal::Portal::open(on_press, messages)?),
        Method::X11 => Box::new(x11::X11::open(on_press, messages, true)?),
        Method::X11Programs => Box::new(x11::X11::open(on_press, messages, false)?),
    })
}

/// The hotkeys a config asks for, and what is wrong with the others.
fn wanted(config: &ScytheConfig) -> (Vec<Hotkey>, Vec<HotkeyProblem>) {
    let mut config = config.clone();
    let (mut hotkeys, mut problems) = (Vec::<Hotkey>::new(), Vec::new());
    for action in HotkeyAction::ALL {
        let text = action.hotkey(&mut config).trim().to_string();
        if text.is_empty() {
            continue;
        }
        match Combo::parse(&text) {
            Err(e) => problems.push(problem(action, &text, format!("{}.", e))),
            Ok(combo) => match hotkeys.iter().find(|other| other.combo == combo) {
                Some(other) => problems.push(problem(action, &text, format!("\"{}\" has the same keys.", other.action.label()))),
                None => hotkeys.push(Hotkey { action, combo, text }),
            },
        }
    }
    (hotkeys, problems)
}

fn problem(action: HotkeyAction, hotkey: &str, reason: String) -> HotkeyProblem {
    HotkeyProblem { action: action.label().to_string(), hotkey: hotkey.to_string(), reason }
}

/// What to do about a hotkey that Scythe cannot bind.
fn by_hand(action: HotkeyAction) -> String {
    format!("Bind `scythe {}` in the keyboard settings of your desktop.", action.command())
}

/// The name a compositor sends back when a hotkey is pressed.
fn event_name(action: HotkeyAction) -> String {
    format!("scythe:{}", action.command().trim_start_matches('-'))
}

fn action_of(event: &str) -> Option<HotkeyAction> {
    HotkeyAction::ALL.into_iter().find(|action| event_name(*action) == event)
}

struct Handle {
    messages: Sender<Message>,
    problems: Arc<Mutex<Vec<HotkeyProblem>>>,
    on_press: OnPress,
}

static RUNNING: Mutex<Option<Handle>> = Mutex::new(None);

fn running() -> std::sync::MutexGuard<'static, Option<Handle>> {
    RUNNING.lock().unwrap_or_else(PoisonError::into_inner)
}

/// How long stopping waits for the keys to be given back.
const STOP_LIMIT: Duration = Duration::from_secs(1);

/// Starts listening for the hotkeys of a config.
pub fn start(config: &ScytheConfig, on_press: impl Fn(HotkeyAction) + Send + Sync + 'static) {
    let problems = Arc::new(Mutex::new(Vec::new()));
    let (messages, inbox) = crossbeam_channel::unbounded();
    let on_press: OnPress = Arc::new(on_press);
    let controller_press = Arc::clone(&on_press);
    let sender = messages.clone();
    let open = move || open_first(methods(crate::session::current()), |method| {
        let opened = open(method, &on_press, &sender);
        if opened.is_ok() {
            println!("Hotkeys: using {:?}", method);
        }
        opened
    });
    let service = Service::new(config.clone(), Box::new(open), Arc::clone(&problems));
    std::thread::spawn(move || service.run(&inbox));
    listen_on_controllers(config, &controller_press);
    *running() = Some(Handle { messages, problems, on_press: controller_press });
}

fn listen_on_controllers(config: &ScytheConfig, on_press: &OnPress) {
    let on_press = Arc::clone(on_press);
    crate::controller::listen(config.controller_enabled, move |action| on_press(action));
}

/// Takes over a changed config.
pub fn apply(config: &ScytheConfig) {
    if let Some(handle) = &*running() {
        let _ = handle.messages.send(Message::Settings(Box::new(config.clone())));
        listen_on_controllers(config, &handle.on_press);
    }
}

/// Gives every key back.
pub fn stop() {
    let Some(handle) = running().take() else { return };
    let (done, stopped) = bounded(1);
    if handle.messages.send(Message::Stop(done)).is_ok() {
        let _ = stopped.recv_timeout(STOP_LIMIT);
    }
}

/// The hotkeys that do not work as set.
pub fn problems() -> Vec<HotkeyProblem> {
    let running = running();
    running.as_ref().map(|handle| handle.problems.lock().unwrap_or_else(PoisonError::into_inner).clone()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_a_compositor_is_asked_before_the_portal_and_x11_last_on_wayland() {
        use Method::*;
        assert_eq!(methods(Some(Session::Wayland)), [Hyprland, Sway, Portal, X11Programs]);
        // No dialog where none is needed.
        assert_eq!(methods(Some(Session::X11)), [X11, Portal]);
    }

    /// systemd can start the recorder before the desktop. Asking the portal
    /// then would start it without one, and it stays that way. The recorder
    /// starts over once there is a desktop.
    #[test]
    fn test_nobody_is_asked_before_there_is_a_desktop() {
        assert_eq!(methods(None), []);
    }

    #[test]
    fn test_the_first_way_that_works_is_used() {
        let mut tried = Vec::new();
        let opened = open_first(&[Method::Hyprland, Method::Sway, Method::Portal, Method::X11Programs], |method| {
            tried.push(method);
            if method == Method::Portal { Ok("portal") } else { Err("not here".to_string()) }
        });
        assert_eq!(opened, Ok("portal"));
        assert_eq!(tried, [Method::Hyprland, Method::Sway, Method::Portal]);
    }

    #[test]
    fn test_no_way_at_all_is_an_error() {
        let none = open_first::<()>(&[Method::X11], |_| Err("no display".to_string()));
        assert!(none.unwrap_err().contains("no display"));
    }

    fn wanted_with(change: impl FnOnce(&mut ScytheConfig)) -> (Vec<String>, Vec<HotkeyProblem>) {
        let mut config = ScytheConfig::default();
        for action in HotkeyAction::ALL {
            action.hotkey(&mut config).clear();
        }
        change(&mut config);
        let (hotkeys, problems) = wanted(&config);
        (hotkeys.into_iter().map(|hotkey| format!("{:?} {}", hotkey.action, hotkey.text)).collect(), problems)
    }

    #[test]
    fn test_only_hotkeys_that_are_set_are_wanted() {
        let (hotkeys, problems) = wanted_with(|config| config.save_hotkey = "Alt+S".into());
        assert_eq!(hotkeys, ["SaveReplay Alt+S"]);
        assert!(problems.is_empty());
    }

    #[test]
    fn test_a_hotkey_that_cannot_be_read_is_named() {
        let (hotkeys, problems) = wanted_with(|config| config.menu_hotkey = "Alt+Z+X".into());
        assert!(hotkeys.is_empty());
        assert_eq!((problems.len(), problems[0].hotkey.as_str()), (1, "Alt+Z+X"));
        assert_eq!(problems[0].action, HotkeyAction::Menu.label());
    }

    /// Both would run on one press, and starting and stopping a recording at
    /// once does nothing.
    #[test]
    fn test_one_key_does_one_thing() {
        let (hotkeys, problems) = wanted_with(|config| {
            config.save_hotkey = "Ctrl+Shift+R".into();
            config.record_hotkey = "shift+ctrl+r".into();
        });
        assert_eq!(hotkeys, ["SaveReplay Ctrl+Shift+R"]);
        assert_eq!(problems.len(), 1);
        assert!(problems[0].reason.contains(HotkeyAction::SaveReplay.label()), "{}", problems[0].reason);
    }

    #[test]
    fn test_every_action_comes_back_from_its_event() {
        for action in HotkeyAction::ALL {
            assert_eq!(action_of(&event_name(action)), Some(action));
        }
        assert_eq!(event_name(HotkeyAction::SaveReplay), "scythe:save");
        assert_eq!(action_of("workspace"), None);
    }
}
