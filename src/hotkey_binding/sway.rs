//! Hotkeys on Sway, added to the running compositor over its IPC socket. The
//! binds do nothing themselves: Sway reports every one that is pressed.

use super::service::Message;
use super::{Answer, Binder, Hotkey, OnPress};
use crossbeam_channel::Sender;
use std::os::unix::net::UnixStream;
use std::path::Path;

pub(super) struct Sway {
    _commands: UnixStream,
}

impl Sway {
    pub(super) fn open(on_press: OnPress, messages: Sender<Message>) -> Result<Self, String> {
        let socket = std::env::var_os("SWAYSOCK").ok_or("no Sway in this session")?;
        Self::open_at(Path::new(&socket), on_press, messages)
    }

    fn open_at(socket: &Path, _on_press: OnPress, _messages: Sender<Message>) -> Result<Self, String> {
        Ok(Self { _commands: UnixStream::connect(socket).map_err(|e| e.to_string())? })
    }
}

impl Binder for Sway {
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
    use std::path::PathBuf;
    use std::sync::mpsc::{Receiver, channel};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    const COMMAND: u32 = 0;
    const SUBSCRIBE: u32 = 2;
    const WORKSPACE_EVENT: u32 = 0x8000_0000;
    const BINDING_EVENT: u32 = 0x8000_0005;

    fn read_message(connection: &mut UnixStream) -> Option<(u32, String)> {
        let mut head = [0u8; 14];
        connection.read_exact(&mut head).ok()?;
        assert_eq!(&head[..6], b"i3-ipc");
        let number = |at: usize| u32::from_ne_bytes(head[at..at + 4].try_into().unwrap());
        let mut payload = vec![0; number(6) as usize];
        connection.read_exact(&mut payload).ok()?;
        Some((number(10), String::from_utf8(payload).unwrap()))
    }

    fn write_message(connection: &mut UnixStream, kind: u32, payload: &str) {
        let mut wire = b"i3-ipc".to_vec();
        wire.extend((payload.len() as u32).to_ne_bytes());
        wire.extend(kind.to_ne_bytes());
        wire.extend(payload.as_bytes());
        connection.write_all(&wire).unwrap();
    }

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
                        while let Some((kind, payload)) = read_message(&mut connection) {
                            match kind {
                                COMMAND => {
                                    let known = !payload.contains("NoSuchKey");
                                    log.lock().unwrap().push(payload);
                                    let answer = if known { r#"[{"success":true}]"# } else { r#"[{"success":false,"parse_error":false,"error":"Unknown key 'NoSuchKey'"}]"# };
                                    write_message(&mut connection, COMMAND, answer);
                                }
                                SUBSCRIBE => {
                                    assert!(payload.contains("\"binding\"") && payload.contains("\"workspace\""), "{}", payload);
                                    write_message(&mut connection, SUBSCRIBE, r#"{"success":true}"#);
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
    /// and stop thirty recordings. `--to-code`: works in every layout.
    #[test]
    fn test_a_bind_reports_and_runs_nothing() {
        let fake = Fake::new("sway-bind");
        let (mut binder, _presses) = fake.open();
        assert_eq!(refused(binder.bind(&[hotkey(HotkeyAction::ToggleRecord, "Ctrl+Alt+Super+Shift+F9")])), []);
        let commands = fake.commands();
        assert_eq!(commands.len(), 1, "{:?}", commands);
        let words: Vec<&str> = commands[0].split(' ').collect();
        assert_eq!(words[0], "bindsym");
        for flag in ["--no-repeat", "--to-code", "--no-warn"] {
            assert!(words.contains(&flag), "{} is missing: {}", flag, commands[0]);
        }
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
        write_message(&mut events, BINDING_EVENT, r#"{"change":"run","binding":{"command":"exec foot","symbol":"Return"}}"#);
        write_message(&mut events, BINDING_EVENT, r#"{"change":"run","binding":{"command":"nop scythe:save","symbol":null}}"#);
        assert_eq!(presses.next(), Some(HotkeyAction::SaveReplay));
        assert!(presses.is_empty());
    }

    #[test]
    fn test_a_config_reload_and_the_end_of_sway_are_noticed() {
        let fake = Fake::new("sway-reload");
        let (_binder, presses) = fake.open();
        let mut events = fake.events.recv_timeout(Duration::from_secs(5)).expect("nobody subscribed");
        write_message(&mut events, WORKSPACE_EVENT, r#"{"change":"focus"}"#);
        write_message(&mut events, WORKSPACE_EVENT, r#"{"change":"reload"}"#);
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
