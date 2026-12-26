//! Hotkeys on Sway, added to the running compositor over its IPC socket. The
//! binds do nothing themselves: Sway reports every one that is pressed.

use super::service::Message;
use super::{Answer, Binder, Hotkey, OnPress, action_of, event_name};
use crate::hotkey::{Combo, ModifierNames};
use crossbeam_channel::Sender;
use serde::Deserialize;
use std::io::{Error, ErrorKind, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::Duration;

/// Starts every message of the protocol, which i3 introduced.
const MAGIC: &[u8; 6] = b"i3-ipc";
const COMMAND: u32 = 0;
const SUBSCRIBE: u32 = 2;
const WORKSPACE_EVENT: u32 = 0x8000_0000;
const BINDING_EVENT: u32 = 0x8000_0005;

const ANSWER_LIMIT: Duration = Duration::from_secs(2);

const MODIFIERS: ModifierNames = ModifierNames { ctrl: "Control", alt: "Mod1", shift: "Shift", super_: "Mod4" };

/// Works in games that ask for all keys, and makes the bind an entry of its
/// own beside one the user has on the same key. Sway then takes the user's,
/// which came first. With `--to-code` it would not: it looks through those
/// binds before all others.
const FLAGS: &str = "--inhibited";

pub(super) struct Sway {
    commands: UnixStream,
    bound: Vec<Combo>,
}

#[derive(Deserialize)]
struct Success {
    success: bool,
    #[serde(default)]
    error: String,
}

#[derive(Deserialize)]
struct Event {
    change: String,
    binding: Option<Pressed>,
}

#[derive(Deserialize)]
struct Pressed {
    command: String,
}

fn write_message(socket: &mut UnixStream, kind: u32, payload: &str) -> std::io::Result<()> {
    let mut message = MAGIC.to_vec();
    message.extend((payload.len() as u32).to_ne_bytes());
    message.extend(kind.to_ne_bytes());
    message.extend(payload.as_bytes());
    socket.write_all(&message)
}

fn read_message(socket: &mut UnixStream) -> std::io::Result<(u32, Vec<u8>)> {
    let mut head = [0u8; 14];
    socket.read_exact(&mut head)?;
    let [length, kind] = [6, 10].map(|at| u32::from_ne_bytes([head[at], head[at + 1], head[at + 2], head[at + 3]]));
    // An event lists one workspace at most.
    if &head[..6] != MAGIC || length > 1 << 24 {
        return Err(ErrorKind::InvalidData.into());
    }
    let mut payload = vec![0; length as usize];
    socket.read_exact(&mut payload)?;
    Ok((kind, payload))
}

impl Sway {
    pub(super) fn open(on_press: OnPress, messages: Sender<Message>) -> Result<Self, String> {
        let socket = std::env::var_os("SWAYSOCK").ok_or("no Sway in this session")?;
        Self::open_at(Path::new(&socket), on_press, messages)
    }

    fn open_at(socket: &Path, on_press: OnPress, messages: Sender<Message>) -> Result<Self, String> {
        let connect = || {
            let connection = UnixStream::connect(socket)?;
            connection.set_read_timeout(Some(ANSWER_LIMIT))?;
            connection.set_write_timeout(Some(ANSWER_LIMIT))?;
            Ok::<_, Error>(connection)
        };
        let subscribe = || {
            let mut events = connect()?;
            // A reload shows as a change of workspaces.
            write_message(&mut events, SUBSCRIBE, r#"["binding","workspace"]"#)?;
            let (_, answer) = read_message(&mut events)?;
            if !serde_json::from_slice::<Success>(&answer).is_ok_and(|answer| answer.success) {
                return Err(Error::other("it reports no key presses"));
            }
            events.set_read_timeout(None)?;
            Ok((events, connect()?))
        };
        let (mut events, commands) = subscribe().map_err(|e: Error| format!("Sway does not answer: {}", e))?;
        std::thread::spawn(move || {
            while let Ok((kind, payload)) = read_message(&mut events) {
                let Ok(event) = serde_json::from_slice::<Event>(&payload) else { continue };
                if kind == BINDING_EVENT {
                    let command = event.binding.map(|binding| binding.command).unwrap_or_default();
                    if let Some(action) = command.strip_prefix("nop ").and_then(action_of) {
                        on_press(action);
                    }
                } else if kind == WORKSPACE_EVENT && event.change == "reload" {
                    let _ = messages.send(Message::Dropped);
                }
            }
            let _ = messages.send(Message::Lost);
        });
        Ok(Self { commands, bound: Vec::new() })
    }

    fn command(&mut self, command: &str) -> Result<(), String> {
        let mut ask = || {
            write_message(&mut self.commands, COMMAND, command)?;
            read_message(&mut self.commands)
        };
        let (_, answer) = ask().map_err(|e| format!("Sway does not answer: {}", e))?;
        let answers: Vec<Success> = serde_json::from_slice(&answer).map_err(|e| format!("Sway gave an unknown answer: {}", e))?;
        match answers.into_iter().find(|answer| !answer.success) {
            Some(failed) => Err(format!("Sway says: {}", failed.error)),
            None => Ok(()),
        }
    }
}

fn keys(combo: &Combo) -> String {
    let mut keys = combo.modifier_names(&MODIFIERS);
    keys.push(&combo.key);
    keys.join("+")
}

impl Binder for Sway {
    fn bind(&mut self, hotkeys: &[Hotkey]) -> Answer {
        self.unbind();
        let mut refused = Vec::new();
        for hotkey in hotkeys {
            let bind = format!("bindsym --no-warn --no-repeat {} {} nop {}", FLAGS, keys(&hotkey.combo), event_name(hotkey.action));
            match self.command(&bind) {
                Ok(()) => self.bound.push(hotkey.combo.clone()),
                Err(e) => refused.push((hotkey.action, e)),
            }
        }
        Answer::Done(refused)
    }

    fn unbind(&mut self) {
        for combo in std::mem::take(&mut self.bound) {
            let _ = self.command(&format!("unbindsym {} {}", FLAGS, keys(&combo)));
        }
    }

    fn forget(&mut self) {
        self.bound.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests_support::*;
    use super::*;
    use crate::hotkey::HotkeyAction;
    use std::os::unix::net::UnixListener;
    use std::path::PathBuf;
    use std::sync::mpsc::{Receiver, channel};
    use std::sync::{Arc, Mutex};

    /// Answers like Sway and keeps the commands it was given. The connection
    /// that subscribes to events comes out of `events`.
    struct Fake {
        dir: PathBuf,
        commands: Arc<Mutex<Vec<String>>>,
        events: Receiver<UnixStream>,
    }

    impl Fake {
        fn new(name: &str) -> Self {
            let dir = scratch(name);
            let listener = UnixListener::bind(dir.join("sway.sock")).unwrap();
            let commands = Arc::<Mutex<Vec<String>>>::default();
            let (subscribed, events) = channel();
            let log = Arc::clone(&commands);
            std::thread::spawn(move || {
                for connection in listener.incoming() {
                    let (mut connection, log, subscribed) = (connection.unwrap(), Arc::clone(&log), subscribed.clone());
                    std::thread::spawn(move || {
                        while let Ok((kind, payload)) = read_message(&mut connection) {
                            let payload = String::from_utf8(payload).unwrap();
                            match kind {
                                COMMAND => {
                                    let known = !payload.contains("NoSuchKey");
                                    log.lock().unwrap().push(payload);
                                    let answer = if known { r#"[{"success":true}]"# } else { r#"[{"success":false,"parse_error":false,"error":"Unknown key 'NoSuchKey'"}]"# };
                                    write_message(&mut connection, COMMAND, answer).unwrap();
                                }
                                SUBSCRIBE => {
                                    assert!(payload.contains("\"binding\"") && payload.contains("\"workspace\""), "{}", payload);
                                    write_message(&mut connection, SUBSCRIBE, r#"{"success":true}"#).unwrap();
                                    let _ = subscribed.send(connection.try_clone().unwrap());
                                    return;
                                }
                                other => panic!("unexpected request {}", other),
                            }
                        }
                    });
                }
            });
            Self { dir, commands, events }
        }

        fn open(&self) -> (Sway, Presses) {
            let presses = Presses::new();
            let binder = Sway::open_at(&self.dir.join("sway.sock"), presses.on_press(), presses.messages.clone()).unwrap();
            (binder, presses)
        }

        fn commands(&self) -> Vec<String> {
            std::mem::take(&mut self.commands.lock().unwrap())
        }
    }

    impl Drop for Fake {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    /// `--no-repeat`: held for a second, the record key would otherwise start
    /// and stop thirty recordings. `--inhibited`: does not replace a bind the
    /// user has on the key. `--to-code` would go before it.
    #[test]
    fn test_a_bind_reports_and_runs_nothing() {
        let fake = Fake::new("sway-bind");
        let (mut binder, _presses) = fake.open();
        assert_eq!(refused(binder.bind(&[hotkey(HotkeyAction::ToggleRecord, "Ctrl+Alt+Super+Shift+F9")])), []);
        let commands = fake.commands();
        assert_eq!(commands.len(), 1, "{:?}", commands);
        let words: Vec<&str> = commands[0].split(' ').collect();
        assert_eq!(words[0], "bindsym");
        for flag in ["--no-repeat", "--no-warn", "--inhibited"] {
            assert!(words.contains(&flag), "{} is missing: {}", flag, commands[0]);
        }
        assert!(!words.contains(&"--to-code"), "{}", commands[0]);
        assert!(commands[0].ends_with(" Control+Mod1+Shift+Mod4+F9 nop scythe:record"), "{}", commands[0]);
    }

    #[test]
    fn test_a_key_sway_does_not_know_is_refused_with_its_words() {
        let fake = Fake::new("sway-unknown");
        let (mut binder, _presses) = fake.open();
        let refused = refused(binder.bind(&[hotkey(HotkeyAction::Menu, "Alt+NoSuchKey"), hotkey(HotkeyAction::SaveReplay, "Alt+S")]));
        assert_eq!(refused, [(HotkeyAction::Menu, "Sway says: Unknown key 'NoSuchKey'".to_string())]);
        assert_eq!(fake.commands().len(), 2, "one bad key stopped the others");
    }

    #[test]
    fn test_a_press_arrives_and_other_binds_do_not() {
        let fake = Fake::new("sway-press");
        let (_binder, presses) = fake.open();
        let mut events = fake.events.recv_timeout(Duration::from_secs(5)).expect("nobody subscribed");
        write_message(&mut events, BINDING_EVENT, r#"{"change":"run","binding":{"command":"exec foot","symbol":"Return"}}"#).unwrap();
        write_message(&mut events, BINDING_EVENT, r#"{"change":"run","binding":{"command":"nop scythe:save","symbol":null}}"#).unwrap();
        assert_eq!(presses.next(), Some(HotkeyAction::SaveReplay));
        assert!(presses.is_empty());
    }

    #[test]
    fn test_a_config_reload_and_the_end_of_sway_are_noticed() {
        let fake = Fake::new("sway-reload");
        let (_binder, presses) = fake.open();
        let mut events = fake.events.recv_timeout(Duration::from_secs(5)).expect("nobody subscribed");
        write_message(&mut events, WORKSPACE_EVENT, r#"{"change":"focus"}"#).unwrap();
        write_message(&mut events, WORKSPACE_EVENT, r#"{"change":"reload"}"#).unwrap();
        assert!(matches!(presses.message(), Some(Message::Dropped)));
        drop(events);
        assert!(matches!(presses.message(), Some(Message::Lost)));
    }

    #[test]
    fn test_keys_no_longer_used_are_given_back() {
        let fake = Fake::new("sway-change");
        let (mut binder, _presses) = fake.open();
        binder.bind(&[hotkey(HotkeyAction::Menu, "Alt+Z")]);
        fake.commands();
        binder.bind(&[hotkey(HotkeyAction::Menu, "Alt+X")]);
        let commands = fake.commands();
        assert_eq!(commands.len(), 2, "{:?}", commands);
        assert!(commands[0].starts_with("unbindsym ") && commands[0].ends_with(" Mod1+z"), "{}", commands[0]);
        assert!(commands[1].contains(" Mod1+x nop "), "{}", commands[1]);
        // After a reload there is nothing to give back.
        binder.forget();
        binder.unbind();
        assert_eq!(fake.commands(), Vec::<String>::new());
    }
}
