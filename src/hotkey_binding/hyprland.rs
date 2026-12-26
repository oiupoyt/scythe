//! Hotkeys on Hyprland, added to the running compositor without touching its
//! config file. A press comes back as an event on the socket the daemon
//! listens to anyway, so no program has to start for it.

use super::service::Message;
use super::{Answer, Binder, Hotkey, OnPress, action_of, event_name};
use crate::hotkey::{Combo, ModifierNames, modifier};
use crossbeam_channel::Sender;
use serde::Deserialize;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// How long Hyprland may take to answer. It answers between two frames.
const ANSWER_LIMIT: Duration = Duration::from_secs(2);

const MODIFIERS: ModifierNames = ModifierNames { ctrl: "CONTROL", alt: "ALT", shift: "SHIFT", super_: "SUPER" };

pub(super) struct Hyprland {
    /// Where the sockets are.
    dir: PathBuf,
    /// Whether it takes Lua. Versions before 0.55, and later ones with an old
    /// config file, take keywords.
    lua: bool,
    bound: Vec<Combo>,
    /// Adds the window rules, which a config reload drops as well.
    add_rules: fn(),
    rules_added: bool,
}

/// A bind as Hyprland lists it.
#[derive(Deserialize)]
struct Bind {
    modmask: u16,
    key: String,
    #[serde(default)]
    submap: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    dispatcher: String,
    #[serde(default)]
    arg: String,
}

impl Bind {
    fn is_on(&self, combo: &Combo) -> bool {
        self.submap.is_empty() && self.modmask == combo.modifiers && self.key.eq_ignore_ascii_case(&combo.key)
    }

    /// Whether this is a bind of Scythe's: from here, from an earlier run
    /// that crashed, or in the user's config.
    fn is_ours(&self) -> bool {
        [&self.description, &self.dispatcher, &self.arg].iter().any(|text| text.to_lowercase().contains("scythe"))
    }
}

impl Hyprland {
    pub(super) fn open(on_press: OnPress, messages: Sender<Message>) -> Result<Self, String> {
        let dir = instance_dir().ok_or("no Hyprland in this session")?;
        let mut hyprland = Self::open_in(&dir, on_press, messages)?;
        hyprland.add_rules = crate::hyprland_binds::add_window_rules;
        Ok(hyprland)
    }

    fn open_in(dir: &Path, on_press: OnPress, messages: Sender<Message>) -> Result<Self, String> {
        // Listening starts first, or an early press would be lost.
        let events = UnixStream::connect(dir.join(".socket2.sock")).map_err(|e| format!("no events from Hyprland: {}", e))?;
        let mut hyprland = Self { dir: dir.to_path_buf(), lua: false, bound: Vec::new(), add_rules: || {}, rules_added: false };
        hyprland.lua = hyprland.request("/eval return 1")?.starts_with("ok");
        std::thread::spawn(move || {
            listen(events, &on_press, &messages);
            let _ = messages.send(Message::Lost);
        });
        Ok(hyprland)
    }

    fn request(&self, request: &str) -> Result<String, String> {
        let ask = || {
            let mut socket = UnixStream::connect(self.dir.join(".socket.sock"))?;
            socket.set_read_timeout(Some(ANSWER_LIMIT))?;
            socket.set_write_timeout(Some(ANSWER_LIMIT))?;
            socket.write_all(request.as_bytes())?;
            let mut answer = Vec::new();
            socket.read_to_end(&mut answer)?;
            Ok::<_, std::io::Error>(String::from_utf8_lossy(&answer).trim().to_string())
        };
        ask().map_err(|e| format!("Hyprland does not answer: {}", e))
    }

    /// Sends a command that is answered with "ok".
    fn command(&self, command: &str) -> Result<(), String> {
        let answer = self.request(command)?;
        if answer.starts_with("ok") { Ok(()) } else { Err(format!("Hyprland says: {}", answer)) }
    }

    fn binds_on(&self, combo: &Combo) -> Vec<Bind> {
        let binds = self.request("j/binds").ok().and_then(|answer| serde_json::from_str::<Vec<Bind>>(&answer).ok());
        binds.unwrap_or_default().into_iter().filter(|bind| bind.is_on(combo)).collect()
    }

    fn bind_one(&self, hotkey: &Hotkey) -> Result<(), String> {
        let there = self.binds_on(&hotkey.combo);
        if let Some(other) = there.iter().find(|bind| !bind.is_ours()) {
            let what = if other.description.is_empty() { String::new() } else { format!(" for \"{}\"", other.description) };
            return Err(format!("Your Hyprland config uses this key{}.", what));
        }
        // A key bound twice would do its thing twice.
        self.unbind_one(&hotkey.combo);
        if self.lua && !there.is_empty() && !self.binds_on(&hotkey.combo).is_empty() {
            // The user's config writes these keys another way.
            for keys in lua_spellings(&hotkey.combo).chunks(SPELLINGS_AT_ONCE) {
                let unbind: Vec<_> = keys.iter().map(|keys| format!("hl.unbind({})", lua_string(keys))).collect();
                self.command(&format!("/eval {}", unbind.join("; ")))?;
            }
            if !self.binds_on(&hotkey.combo).is_empty() {
                return Err("Your Hyprland config has a bind for Scythe on this key that cannot be replaced. Remove it there.".to_string());
            }
        }
        let description = format!("Scythe: {}", hotkey.action.label());
        let event = event_name(hotkey.action);
        let program = crate::platform::program().to_string_lossy().replace('\'', "'\\''");
        let command = format!("'{}' {}", program, hotkey.action.command());
        let tries = if self.lua {
            let bind = |what: String| {
                // Games may ask for every key; these are still ours then.
                format!("/eval hl.bind({}, {}, {{ description = {}, dont_inhibit = true }})", lua_string(&lua_keys(&hotkey.combo)), what, lua_string(&description))
            };
            vec![bind(format!("hl.dsp.event({})", lua_string(&event))), bind(format!("hl.dsp.exec_cmd({})", lua_string(&command)))]
        } else {
            let keys = keyword_keys(&hotkey.combo);
            // A comma would start the next part.
            let description = description.replace(',', "");
            vec![
                format!("/keyword bindd {}, {}, event, {}", keys, description, event),
                // Before there was an event to send.
                format!("/keyword bindd {}, {}, exec, {}", keys, description, command),
                // Before binds had a description.
                format!("/keyword bind {}, exec, {}", keys, command),
            ]
        };
        let mut result = Err(String::new());
        for request in &tries {
            result = self.command(request);
            if result.is_ok() {
                break;
            }
        }
        result
    }

    fn unbind_one(&self, combo: &Combo) {
        let _ = if self.lua {
            self.command(&format!("/eval hl.unbind({})", lua_string(&lua_keys(combo))))
        } else {
            self.command(&format!("/keyword unbind {}", keyword_keys(combo)))
        };
    }
}

/// Hyprland writes single letters in upper case, and so do people's configs.
fn key_name(combo: &Combo) -> String {
    if combo.key.len() == 1 { combo.key.to_uppercase() } else { combo.key.clone() }
}

/// "CONTROL + SHIFT + R", for Lua.
fn lua_keys(combo: &Combo) -> String {
    let mut keys: Vec<_> = combo.modifier_names(&MODIFIERS).into_iter().map(String::from).collect();
    keys.push(key_name(combo));
    keys.join(" + ")
}

/// Hyprland takes requests of a limited length.
const SPELLINGS_AT_ONCE: usize = 16;

/// Every way to write a hotkey in Lua. `hl.unbind` compares what was written,
/// but for case and spaces.
fn lua_spellings(combo: &Combo) -> Vec<String> {
    const NAMES: [(u16, &[&str]); 4] = [
        (modifier::CTRL, &["CTRL", "CONTROL"]),
        (modifier::ALT, &["ALT", "MOD1"]),
        (modifier::SHIFT, &["SHIFT"]),
        (modifier::SUPER, &["SUPER", "MOD4", "WIN", "LOGO", "META"]),
    ];
    // Beginnings, with the modifiers they still lack.
    let mut unfinished = vec![(String::new(), combo.modifiers)];
    let mut spellings = Vec::new();
    while let Some((start, lacking)) = unfinished.pop() {
        if lacking == 0 {
            spellings.push(format!("{}{}", start, combo.key));
            continue;
        }
        for (bit, names) in NAMES.iter().filter(|(bit, _)| lacking & bit != 0) {
            unfinished.extend(names.iter().map(|name| (format!("{}{}+", start, name), lacking & !bit)));
        }
    }
    spellings
}

/// "CONTROL_SHIFT, R", for keywords.
fn keyword_keys(combo: &Combo) -> String {
    format!("{}, {}", combo.modifier_names(&MODIFIERS).join("_"), key_name(combo))
}

/// A text as a Lua string.
fn lua_string(text: &str) -> String {
    format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""))
}

/// The folder with the sockets of the Hyprland this session runs in.
fn instance_dir() -> Option<PathBuf> {
    let instance = std::env::var("HYPRLAND_INSTANCE_SIGNATURE").ok()?;
    [crate::ipc::runtime_dir().join("hypr"), "/tmp/hypr".into()].into_iter().map(|dir| dir.join(&instance)).find(|dir| dir.exists())
}

/// Reads events until Hyprland ends.
fn listen(events: UnixStream, on_press: &OnPress, messages: &Sender<Message>) {
    let mut events = BufReader::new(events);
    let mut line = Vec::new();
    // Not read as text: window titles are cut off in the middle of letters.
    while events.read_until(b'\n', &mut line).is_ok_and(|read| read > 0) {
        let event = String::from_utf8_lossy(&line);
        let event = event.trim_end();
        if let Some(action) = event.strip_prefix("custom>>").and_then(action_of) {
            on_press(action);
        } else if event.starts_with("configreloaded>>") {
            let _ = messages.send(Message::Dropped);
        }
        line.clear();
    }
}

impl Binder for Hyprland {
    fn bind(&mut self, hotkeys: &[Hotkey]) -> Answer {
        for combo in std::mem::take(&mut self.bound) {
            if !hotkeys.iter().any(|hotkey| hotkey.combo == combo) {
                self.unbind_one(&combo);
            }
        }
        let mut refused = Vec::new();
        for hotkey in hotkeys {
            match self.bind_one(hotkey) {
                Ok(()) => self.bound.push(hotkey.combo.clone()),
                Err(e) => refused.push((hotkey.action, e)),
            }
        }
        if !std::mem::replace(&mut self.rules_added, true) {
            std::thread::spawn(self.add_rules);
        }
        Answer::Done(refused)
    }

    fn unbind(&mut self) {
        for combo in std::mem::take(&mut self.bound) {
            self.unbind_one(&combo);
        }
    }

    fn forget(&mut self) {
        self.bound.clear();
        self.rules_added = false;
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests_support::*;
    use super::*;
    use crate::hotkey::HotkeyAction;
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
        /// The keys as written. `hl.unbind` looks for nothing else.
        written: String,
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
            if code.contains("hl.unbind(") {
                self.binds.retain(|bind| !texts.iter().any(|text| as_compared(text) == as_compared(&bind.written)));
                return "ok".into();
            }
            let (modifiers, key) = read_keys(&texts[0].split('+').map(str::trim).collect::<Vec<_>>());
            assert!(code.starts_with("hl.bind("), "unexpected Lua: {}", code);
            if code.contains("hl.dsp.event(") && !self.events {
                return "error: attempt to call a nil value (field 'event')".into();
            }
            let kind = if code.contains("hl.dsp.event(") { "event" } else { "exec_cmd" };
            let description = texts.get(2).unwrap_or(&"").to_string();
            self.binds.push(Bind { modifiers, key, does: format!("{} {}", kind, texts[1]), description, written: texts[0].into() });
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
                "bindd" => self.binds.push(Bind { modifiers, key, does: format!("{} {}", fields[3], fields[4]), description: fields[2].into(), written: String::new() }),
                other => return format!("no such keyword: {}", other),
            }
            "ok".into()
        }
    }

    /// Hyprland ignores case and spaces when it compares keys.
    fn as_compared(keys: &str) -> String {
        keys.to_lowercase().replace(' ', "")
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
        Bind { modifiers, key: key.into(), does: "exec_cmd".into(), description: description.into(), written: format!("{} + {}", modifiers, key) }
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

    /// People bind Scythe's commands in their own config too, and write the
    /// keys their own way. Both binds on one key would start a recording and
    /// stop it again.
    #[test]
    fn test_a_bind_for_scythe_in_the_users_config_is_replaced() {
        for written in ["CONTROL + SHIFT + F9", "ctrl+shift+f9", "SHIFT + CTRL + F9"] {
            let theirs = Bind { written: written.into(), ..foreign(5, "F9", "scythe: Toggle normal recording") };
            let fake = Fake::new("hypr-own", Compositor { binds: vec![theirs], ..lua() });
            let (mut binder, _presses) = fake.open();
            assert_eq!(refused(binder.bind(&[hotkey(HotkeyAction::ToggleRecord, "Ctrl+Shift+F9")])), [], "written {}", written);
            let does: Vec<_> = fake.binds().into_iter().map(|bind| bind.does).collect();
            assert_eq!(does, ["event scythe:record"], "written {}", written);
        }
    }

    /// Hyprland takes keys written in ways nobody can guess. The hotkey does
    /// not work then, and must not count as bound.
    #[test]
    fn test_a_bind_that_cannot_be_replaced_is_reported() {
        let theirs = Bind { written: "code:75 + CTRL + SHIFT".into(), ..foreign(5, "F9", "scythe: record") };
        let fake = Fake::new("hypr-stuck", Compositor { binds: vec![theirs.clone()], ..lua() });
        let (mut binder, _presses) = fake.open();
        let refused = refused(binder.bind(&[hotkey(HotkeyAction::ToggleRecord, "Ctrl+Shift+F9")]));
        assert_eq!(refused.iter().map(|(action, _)| *action).collect::<Vec<_>>(), [HotkeyAction::ToggleRecord]);
        assert_eq!(fake.binds(), [theirs]);
    }

    #[test]
    fn test_text_stays_inside_its_lua_string() {
        assert_eq!(lua_string("ALT + \" ) os.exit() --"), "\"ALT + \\\" ) os.exit() --\"");
        assert_eq!(lua_string("a\\"), "\"a\\\\\"");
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
