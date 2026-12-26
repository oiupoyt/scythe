//! Hotkeys on Hyprland, added to the running compositor without touching its
//! config file. A press comes back as an event on the socket the daemon
//! listens to anyway, so no program has to start for it.

use super::service::Message;
use super::{Answer, Binder, Hotkey, OnPress};
use crossbeam_channel::Sender;
use std::path::{Path, PathBuf};

pub(super) struct Hyprland {
    /// Where the sockets are.
    _dir: PathBuf,
}

impl Hyprland {
    pub(super) fn open(on_press: OnPress, messages: Sender<Message>) -> Result<Self, String> {
        let dir = instance_dir().ok_or("no Hyprland in this session")?;
        Self::open_in(&dir, on_press, messages)
    }

    fn open_in(dir: &Path, _on_press: OnPress, _messages: Sender<Message>) -> Result<Self, String> {
        Ok(Self { _dir: dir.to_path_buf() })
    }
}

/// The folder with the sockets of the Hyprland this session runs in.
fn instance_dir() -> Option<PathBuf> {
    let instance = std::env::var("HYPRLAND_INSTANCE_SIGNATURE").ok()?;
    [crate::ipc::runtime_dir().join("hypr"), "/tmp/hypr".into()].into_iter().map(|dir| dir.join(&instance)).find(|dir| dir.exists())
}

impl Binder for Hyprland {
    fn bind(&mut self, _hotkeys: &[Hotkey]) -> Answer {
        Answer::Done(Vec::new())
    }

    fn unbind(&mut self) {}
}

#[cfg(test)]
mod tests {
    use super::super::tests_support::*;
    use super::*;
    use crate::hotkey::HotkeyAction;
    use std::io::{Read, Write};
    use std::os::unix::net::UnixListener;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    /// A bind in the fake compositor.
    #[derive(Debug, Clone, PartialEq)]
    struct Bind {
        modifiers: u16,
        key: String,
        /// What it does, as Hyprland lists it.
        does: String,
        description: String,
    }

    #[derive(Default)]
    struct Compositor {
        lua: bool,
        /// Whether it can send events for a bind.
        events: bool,
        binds: Vec<Bind>,
    }

    /// Answers the way Hyprland 0.57 (Lua) and older ones (keywords) do.
    impl Compositor {
        fn answer(&mut self, request: &str) -> String {
            if request == "j/binds" {
                let binds: Vec<_> = self
                    .binds
                    .iter()
                    .map(|b| serde_json::json!({"modmask": b.modifiers, "key": b.key, "keycode": 0, "submap": "", "description": b.description, "dispatcher": b.does, "arg": "7"}))
                    .collect();
                return serde_json::to_string(&binds).unwrap();
            }
            if let Some(code) = request.strip_prefix("/eval ") {
                return if self.lua { self.eval(code) } else { "eval is only supported with the lua config manager".into() };
            }
            match request.strip_prefix("/keyword ") {
                Some(_) if self.lua => "keyword can't work with non-legacy parsers".into(),
                Some(keyword) => self.keyword(keyword),
                None => "unknown request".into(),
            }
        }

        fn eval(&mut self, code: &str) -> String {
            let texts: Vec<&str> = code.split('"').skip(1).step_by(2).collect();
            if code.starts_with("return") {
                return "ok".into();
            }
            let (modifiers, key) = read_keys(&texts[0].split('+').map(str::trim).collect::<Vec<_>>());
            if code.contains("hl.unbind(") {
                self.binds.retain(|b| (b.modifiers, b.key.to_lowercase()) != (modifiers, key.to_lowercase()));
                return "ok".into();
            }
            assert!(code.starts_with("hl.bind("), "unexpected Lua: {}", code);
            if code.contains("hl.dsp.event(") && !self.events {
                return "error: attempt to call a nil value (field 'event')".into();
            }
            let kind = if code.contains("hl.dsp.event(") { "event" } else { "exec_cmd" };
            let description = texts.get(2).unwrap_or(&"").to_string();
            self.binds.push(Bind { modifiers, key, does: format!("{} {}", kind, texts[1]), description });
            "ok".into()
        }

        fn keyword(&mut self, keyword: &str) -> String {
            let (kind, value) = keyword.split_once(' ').unwrap();
            let fields: Vec<&str> = value.splitn(5, ',').map(str::trim).collect();
            let modifiers: Vec<&str> = fields[0].split('_').filter(|m| !m.is_empty()).chain([fields[1]]).collect();
            let (modifiers, key) = read_keys(&modifiers);
            match kind {
                "unbind" => self.binds.retain(|b| (b.modifiers, b.key.to_lowercase()) != (modifiers, key.to_lowercase())),
                "bindd" if fields[3] == "event" && !self.events => return "Invalid dispatcher, requested \"event\" does not exist".into(),
                "bindd" => self.binds.push(Bind { modifiers, key, does: format!("{} {}", fields[3], fields[4]), description: fields[2].into() }),
                other => return format!("no such keyword: {}", other),
            }
            "ok".into()
        }
    }

    fn read_keys(keys: &[&str]) -> (u16, String) {
        let (key, modifiers) = keys.split_last().unwrap();
        let bit = |name: &&str| match *name {
            "SHIFT" => 1,
            "CONTROL" => 4,
            "ALT" => 8,
            "SUPER" => 64,
            other => panic!("Hyprland knows no modifier {}", other),
        };
        (modifiers.iter().map(bit).sum(), key.to_string())
    }

    struct Fake {
        dir: PathBuf,
        compositor: Arc<Mutex<Compositor>>,
        events: std::sync::mpsc::Receiver<std::os::unix::net::UnixStream>,
    }

    impl Fake {
        fn new(name: &str, compositor: Compositor) -> Self {
            let dir = scratch(name);
            let compositor = Arc::new(Mutex::new(compositor));
            let requests = UnixListener::bind(dir.join(".socket.sock")).unwrap();
            let shared = Arc::clone(&compositor);
            std::thread::spawn(move || {
                for connection in requests.incoming() {
                    let mut connection = connection.unwrap();
                    let mut buffer = [0u8; 4096];
                    let n = connection.read(&mut buffer).unwrap();
                    let answer = shared.lock().unwrap().answer(std::str::from_utf8(&buffer[..n]).unwrap());
                    let _ = connection.write_all(answer.as_bytes());
                }
            });
            let listener = UnixListener::bind(dir.join(".socket2.sock")).unwrap();
            let (connected, events) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                for connection in listener.incoming() {
                    let _ = connected.send(connection.unwrap());
                }
            });
            Self { dir, compositor, events }
        }

        fn binds(&self) -> Vec<Bind> {
            self.compositor.lock().unwrap().binds.clone()
        }

        fn open(&self) -> (Hyprland, Presses) {
            let presses = Presses::new();
            let binder = Hyprland::open_in(&self.dir, presses.on_press(), presses.messages.clone()).unwrap();
            (binder, presses)
        }
    }

    impl Drop for Fake {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn lua() -> Compositor {
        Compositor { lua: true, events: true, ..Compositor::default() }
    }

    fn foreign(modifiers: u16, key: &str, description: &str) -> Bind {
        Bind { modifiers, key: key.into(), does: "exec_cmd".into(), description: description.into() }
    }

    #[test]
    fn test_a_hotkey_sends_an_event_instead_of_starting_a_program() {
        for lua in [true, false] {
            let fake = Fake::new("hypr-bind", Compositor { lua, events: true, ..Compositor::default() });
            let (mut binder, _presses) = fake.open();
            assert_eq!(refused(binder.bind(&[hotkey(HotkeyAction::SaveReplay, "Ctrl+Shift+R")])), []);
            let binds = fake.binds();
            assert_eq!(binds.len(), 1, "with Lua {}: {:?}", lua, binds);
            assert_eq!((binds[0].modifiers, binds[0].key.as_str(), binds[0].does.as_str()), (5, "R", "event scythe:save"));
            assert!(binds[0].description.contains("Scythe"), "nobody can tell whose bind this is: {:?}", binds[0]);
        }
    }

    #[test]
    fn test_an_older_hyprland_runs_the_command() {
        for lua in [true, false] {
            let fake = Fake::new("hypr-old", Compositor { lua, events: false, ..Compositor::default() });
            let (mut binder, _presses) = fake.open();
            assert_eq!(refused(binder.bind(&[hotkey(HotkeyAction::SaveReplay, "Alt+S")])), []);
            let binds = fake.binds();
            assert_eq!(binds.len(), 1, "with Lua {}: {:?}", lua, binds);
            assert!(binds[0].does.starts_with("exec") && binds[0].does.ends_with(" --save"), "{:?}", binds[0]);
        }
    }

    #[test]
    fn test_a_press_arrives_and_other_events_do_not() {
        let fake = Fake::new("hypr-press", lua());
        let (mut binder, presses) = fake.open();
        binder.bind(&[hotkey(HotkeyAction::Menu, "Alt+Z")]);
        let mut events = fake.events.recv_timeout(Duration::from_secs(5)).expect("nobody listens for events");
        events.write_all(b"workspace>>3\ncustom>>something:else\ncustom>>scythe:menu\n").unwrap();
        assert_eq!(presses.next(), Some(HotkeyAction::Menu));
        assert!(presses.is_empty());
    }

    #[test]
    fn test_a_config_reload_and_the_end_of_hyprland_are_noticed() {
        let fake = Fake::new("hypr-reload", lua());
        let (_binder, presses) = fake.open();
        let mut events = fake.events.recv_timeout(Duration::from_secs(5)).expect("nobody listens for events");
        events.write_all(b"configreloaded>>\n").unwrap();
        assert!(matches!(presses.message(), Some(Message::Dropped)));
        drop(events);
        assert!(matches!(presses.message(), Some(Message::Lost)));
    }

    /// Scythe used to unbind the key and take it, and the user's own bind
    /// was gone until the next reload.
    #[test]
    fn test_a_key_the_user_bound_to_something_else_stays_theirs() {
        let theirs = foreign(8, "Z", "Zoom in");
        let fake = Fake::new("hypr-foreign", Compositor { binds: vec![theirs.clone()], ..lua() });
        let (mut binder, _presses) = fake.open();
        let refused = refused(binder.bind(&[hotkey(HotkeyAction::Menu, "Alt+Z"), hotkey(HotkeyAction::SaveReplay, "Alt+S")]));
        assert_eq!(refused.len(), 1);
        assert_eq!(refused[0].0, HotkeyAction::Menu);
        assert!(refused[0].1.contains("Zoom in"), "{}", refused[0].1);
        assert!(fake.binds().contains(&theirs));
        assert_eq!(fake.binds().len(), 2);
    }

    /// People bind Scythe's commands in their own config too. Both binds on
    /// one key would start a recording and stop it again.
    #[test]
    fn test_a_bind_for_scythe_in_the_users_config_is_replaced() {
        let theirs = foreign(5, "F9", "scythe: Toggle normal recording");
        let fake = Fake::new("hypr-own", Compositor { binds: vec![theirs], ..lua() });
        let (mut binder, _presses) = fake.open();
        assert_eq!(refused(binder.bind(&[hotkey(HotkeyAction::ToggleRecord, "Ctrl+Shift+F9")])), []);
        let binds = fake.binds();
        assert_eq!(binds.len(), 1, "one press does two things: {:?}", binds);
        assert_eq!(binds[0].does, "event scythe:record");
    }

    #[test]
    fn test_keys_no_longer_used_are_given_back() {
        let fake = Fake::new("hypr-change", lua());
        let (mut binder, _presses) = fake.open();
        binder.bind(&[hotkey(HotkeyAction::Menu, "Alt+Z"), hotkey(HotkeyAction::SaveReplay, "Alt+S")]);
        // The menu moves to the key that saved replays; saving gets a new one.
        binder.bind(&[hotkey(HotkeyAction::Menu, "Alt+S"), hotkey(HotkeyAction::SaveReplay, "Alt+R")]);
        let mut binds: Vec<_> = fake.binds().into_iter().map(|b| (b.key, b.does)).collect();
        binds.sort();
        assert_eq!(binds, [("R".into(), "event scythe:save".into()), ("S".into(), "event scythe:menu".into())]);
        binder.unbind();
        assert_eq!(fake.binds(), []);
    }
}
