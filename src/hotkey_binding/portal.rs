//! Hotkeys through org.freedesktop.portal.GlobalShortcuts, which KDE and
//! GNOME have. The user is asked once and can change the keys in the
//! desktop's own settings.

use super::service::Message;
use super::{Answer, Binder, Hotkey, OnPress};
use crossbeam_channel::Sender;
use std::path::PathBuf;

pub(super) struct Portal {}

impl Portal {
    pub(super) fn open(on_press: OnPress, messages: Sender<Message>) -> Result<Self, String> {
        // Portals refuse the name without it, and GNOME refuses programs
        // without a name.
        let _ = crate::platform::ensure_desktop_entry();
        let declined = crate::ipc::runtime_dir().join("scythe-hotkeys-declined");
        Self::open_at(None, declined, on_press, messages)
    }

    /// `address` is the bus to use instead of the session's. `declined`
    /// remembers until logout what the user did not allow.
    fn open_at(_address: Option<String>, _declined: PathBuf, _on_press: OnPress, _messages: Sender<Message>) -> Result<Self, String> {
        Ok(Self {})
    }
}

impl Binder for Portal {
    fn bind(&mut self, _hotkeys: &[Hotkey]) -> Answer {
        Answer::Later
    }

    fn unbind(&mut self) {}
}

#[cfg(test)]
mod tests {
    use super::super::tests_support::*;
    use super::*;
    use crate::hotkey::HotkeyAction;
    use ashpd::zbus::zvariant::{ObjectPath, OwnedValue, Value};
    use ashpd::zbus::{self, MessageStream, message::Type};
    use futures_util::StreamExt;
    use std::collections::HashMap;
    use std::io::BufRead;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    /// A bus of its own, so no test reaches the user's desktop.
    struct Bus {
        daemon: std::process::Child,
        address: String,
    }

    impl Bus {
        fn new() -> Self {
            let mut daemon = std::process::Command::new("dbus-daemon")
                .args(["--session", "--nofork", "--print-address=1"])
                .stdout(std::process::Stdio::piped())
                .spawn()
                .expect("dbus-daemon");
            let mut address = String::new();
            std::io::BufReader::new(daemon.stdout.take().unwrap()).read_line(&mut address).unwrap();
            Self { daemon, address: address.trim().to_string() }
        }
    }

    impl Drop for Bus {
        fn drop(&mut self) {
            let _ = self.daemon.kill();
            let _ = self.daemon.wait();
        }
    }

    /// How the user answers the desktop's dialog.
    #[derive(Clone, Copy, PartialEq)]
    enum User {
        Allows,
        /// Allows all but the first.
        LeavesOneOut,
        Declines,
        /// Leaves the dialog open.
        IsAway,
    }

    #[derive(Default)]
    struct Seen {
        app: String,
        /// Id and key of each hotkey, for every time the user was asked.
        asked: Vec<Vec<(String, String)>>,
        open_sessions: Vec<String>,
        client: String,
    }

    struct Fake {
        seen: Arc<Mutex<Seen>>,
        press: tokio::sync::mpsc::UnboundedSender<String>,
        _runtime: tokio::runtime::Runtime,
    }

    type Shortcuts<'a> = Vec<(String, HashMap<String, Value<'a>>)>;

    impl Fake {
        fn new(bus: &Bus, user: User) -> Self {
            let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(1).enable_all().build().unwrap();
            let seen = Arc::<Mutex<Seen>>::default();
            let (press, mut presses) = tokio::sync::mpsc::unbounded_channel::<String>();
            let connection = runtime.block_on(async {
                zbus::connection::Builder::address(bus.address.as_str()).unwrap().name("org.freedesktop.portal.Desktop").unwrap().build().await.unwrap()
            });
            let (calls, shared) = (connection.clone(), Arc::clone(&seen));
            runtime.spawn(async move {
                let mut stream = MessageStream::from(&calls);
                while let Some(Ok(message)) = stream.next().await {
                    if message.message_type() == Type::MethodCall {
                        answer(&calls, &message, &shared, user).await;
                    }
                }
            });
            let shared = Arc::clone(&seen);
            runtime.spawn(async move {
                while let Some(id) = presses.recv().await {
                    let (client, session) = {
                        let seen = shared.lock().unwrap();
                        (seen.client.clone(), seen.open_sessions.last().cloned().unwrap())
                    };
                    let body = (ObjectPath::try_from(session).unwrap(), id, 0u64, HashMap::<String, Value>::new());
                    connection
                        .emit_signal(Some(client.as_str()), "/org/freedesktop/portal/desktop", "org.freedesktop.portal.GlobalShortcuts", "Activated", &body)
                        .await
                        .unwrap();
                }
            });
            Self { seen, press, _runtime: runtime }
        }

        /// The hotkeys of the last dialog, as "id key".
        fn asked(&self) -> Vec<Vec<(String, String)>> {
            self.seen.lock().unwrap().asked.clone()
        }

        fn press(&self, n: usize) {
            let id = self.asked().last().unwrap()[n].0.clone();
            self.press.send(id).unwrap();
        }
    }

    /// Does what xdg-desktop-portal does, as far as Scythe can tell.
    async fn answer(connection: &zbus::Connection, message: &zbus::Message, seen: &Mutex<Seen>, user: User) {
        let header = message.header();
        let sender = header.sender().unwrap().to_string();
        let path_of = |kind: &str, token: &str| format!("/org/freedesktop/portal/desktop/{}/{}/{}", kind, sender[1..].replace('.', "_"), token);
        let token = |options: &HashMap<String, OwnedValue>, name: &str| <&str>::try_from(&*options[name]).unwrap().to_string();
        let member = header.member().unwrap().to_string();
        // The request to answer, how, and with what.
        let (request, code, results) = match member.as_str() {
            "Get" => return connection.reply(&header, &Value::from(2u32)).await.unwrap(),
            "Register" => {
                seen.lock().unwrap().app = message.body().deserialize::<(String, HashMap<String, OwnedValue>)>().unwrap().0;
                return connection.reply(&header, &()).await.unwrap();
            }
            "Close" => {
                let path = header.path().unwrap().to_string();
                seen.lock().unwrap().open_sessions.retain(|session| *session != path);
                return connection.reply(&header, &()).await.unwrap();
            }
            "CreateSession" => {
                let options: HashMap<String, OwnedValue> = message.body().deserialize().unwrap();
                let session = path_of("session", &token(&options, "session_handle_token"));
                let mut seen = seen.lock().unwrap();
                seen.client = sender.clone();
                seen.open_sessions.push(session.clone());
                (path_of("request", &token(&options, "handle_token")), 0u32, HashMap::from([("session_handle", Value::from(session))]))
            }
            "ListShortcuts" => {
                let body = message.body();
                let (_, options): (ObjectPath, HashMap<String, OwnedValue>) = body.deserialize().unwrap();
                (path_of("request", &token(&options, "handle_token")), 0, HashMap::from([("shortcuts", Value::from(Vec::<(String, HashMap<String, Value>)>::new()))]))
            }
            "BindShortcuts" => {
                let body = message.body();
                let (_, wanted, _, options): (ObjectPath, Vec<(String, HashMap<String, OwnedValue>)>, String, HashMap<String, OwnedValue>) = body.deserialize().unwrap();
                let wanted: Vec<_> = wanted.into_iter().map(|(id, info)| (id, token(&info, "preferred_trigger"))).collect();
                seen.lock().unwrap().asked.push(wanted.clone());
                let bound: Shortcuts = wanted
                    .into_iter()
                    .enumerate()
                    .filter(|(n, _)| user == User::Allows || *n > 0)
                    .map(|(_, (id, key))| (id, HashMap::from([("description".to_string(), Value::from("")), ("trigger_description".to_string(), Value::from(key))])))
                    .collect();
                let request = path_of("request", &token(&options, "handle_token"));
                match user {
                    User::IsAway => return connection.reply(&header, &ObjectPath::try_from(request).unwrap()).await.unwrap(),
                    User::Declines => (request, 1, HashMap::new()),
                    _ => (request, 0, HashMap::from([("shortcuts", Value::from(bound))])),
                }
            }
            _ => return,
        };
        let request = ObjectPath::try_from(request).unwrap();
        connection.reply(&header, &request).await.unwrap();
        connection.emit_signal(Some(sender.as_str()), &request, "org.freedesktop.portal.Request", "Response", &(code, results)).await.unwrap();
    }

    /// What the binder reported about its hotkeys.
    fn refused_later(presses: &Presses) -> Vec<super::super::Refusal> {
        match presses.message() {
            Some(Message::Refused(refused)) => refused,
            Some(_) => panic!("something else happened"),
            None => panic!("no answer"),
        }
    }

    struct Bench {
        fake: Fake,
        portal: Portal,
        presses: Presses,
        declined: PathBuf,
        bus: Bus,
    }

    impl Bench {
        fn new(user: User) -> Self {
            let bus = Bus::new();
            let fake = Fake::new(&bus, user);
            let declined = scratch("portal").join("declined");
            let presses = Presses::new();
            let portal = Portal::open_at(Some(bus.address.clone()), declined.clone(), presses.on_press(), presses.messages.clone()).unwrap();
            Self { fake, portal, presses, declined, bus }
        }
    }

    impl Drop for Bench {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(self.declined.parent().unwrap());
        }
    }

    fn two_hotkeys() -> [Hotkey; 2] {
        [hotkey(HotkeyAction::Menu, "Alt+Z"), hotkey(HotkeyAction::SaveReplay, "Ctrl+Shift+Super+F9")]
    }

    #[test]
    fn test_allowed_hotkeys_work() {
        let mut bench = Bench::new(User::Allows);
        assert!(matches!(bench.portal.bind(&two_hotkeys()), Answer::Later));
        assert_eq!(refused_later(&bench.presses), []);
        assert_eq!(bench.fake.seen.lock().unwrap().app, "com.scythe.Scythe");
        let keys: Vec<_> = bench.fake.asked()[0].iter().map(|(_, key)| key.clone()).collect();
        assert_eq!(keys, ["ALT+z", "CTRL+SHIFT+LOGO+F9"]);
        bench.fake.press(1);
        assert_eq!(bench.presses.next(), Some(HotkeyAction::SaveReplay));
        bench.fake.press(0);
        assert_eq!(bench.presses.next(), Some(HotkeyAction::Menu));
    }

    #[test]
    fn test_a_hotkey_left_without_a_key_is_named() {
        let mut bench = Bench::new(User::LeavesOneOut);
        bench.portal.bind(&two_hotkeys());
        let refused = refused_later(&bench.presses);
        assert_eq!(refused.iter().map(|(action, _)| *action).collect::<Vec<_>>(), [HotkeyAction::Menu]);
        bench.fake.press(1);
        assert_eq!(bench.presses.next(), Some(HotkeyAction::SaveReplay));
    }

    /// KDE keeps the keys it has for an id and never looks at the ones asked
    /// for again. A changed hotkey needs a new id, or nothing changes.
    #[test]
    fn test_a_changed_hotkey_is_asked_for_under_a_new_id() {
        let mut bench = Bench::new(User::Allows);
        bench.portal.bind(&[hotkey(HotkeyAction::Menu, "Alt+Z")]);
        refused_later(&bench.presses);
        bench.portal.bind(&[hotkey(HotkeyAction::Menu, "Alt+X")]);
        refused_later(&bench.presses);
        bench.portal.bind(&[hotkey(HotkeyAction::Menu, "Alt+Z")]);
        refused_later(&bench.presses);
        let ids: Vec<_> = bench.fake.asked().iter().map(|asked| asked[0].0.clone()).collect();
        assert_ne!(ids[0], ids[1]);
        assert_eq!(ids[0], ids[2], "the user is asked again for a key that was allowed");
        // Hotkeys can be bound once per session.
        assert_eq!(bench.fake.seen.lock().unwrap().open_sessions.len(), 1, "old sessions stay open");
    }

    #[test]
    fn test_a_setting_changed_while_the_dialog_is_open_is_not_held_up() {
        let mut bench = Bench::new(User::IsAway);
        bench.portal.bind(&[hotkey(HotkeyAction::Menu, "Alt+Z")]);
        while bench.fake.asked().is_empty() {
            std::thread::sleep(Duration::from_millis(10));
        }
        bench.portal.bind(&[hotkey(HotkeyAction::Menu, "Alt+X")]);
        for _ in 0..300 {
            if bench.fake.asked().len() == 2 && bench.fake.seen.lock().unwrap().open_sessions.len() == 1 {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("the first dialog blocks the second: {:?}", bench.fake.asked());
    }

    /// The daemon restarts when the frame rate changes. A user who said no
    /// must not be asked again each time.
    #[test]
    fn test_a_no_holds_until_logout_or_another_key() {
        let mut bench = Bench::new(User::Declines);
        bench.portal.bind(&two_hotkeys());
        assert_eq!(refused_later(&bench.presses).len(), 2);
        // A new daemon.
        let presses = Presses::new();
        let mut again = Portal::open_at(Some(bench.bus.address.clone()), bench.declined.clone(), presses.on_press(), presses.messages.clone()).unwrap();
        again.bind(&two_hotkeys());
        assert_eq!(refused_later(&presses).len(), 2);
        assert_eq!(bench.fake.asked().len(), 1, "asked again after a no");
        again.bind(&[hotkey(HotkeyAction::Menu, "Alt+X")]);
        assert_eq!(refused_later(&presses).len(), 1);
        assert_eq!(bench.fake.asked().len(), 2, "never asks again");
    }

    #[test]
    fn test_unbinding_closes_the_session() {
        let mut bench = Bench::new(User::Allows);
        bench.portal.bind(&two_hotkeys());
        refused_later(&bench.presses);
        bench.portal.unbind();
        for _ in 0..300 {
            if bench.fake.seen.lock().unwrap().open_sessions.is_empty() {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("the hotkeys are still bound");
    }

    #[test]
    fn test_a_desktop_without_the_portal_is_an_error() {
        let bus = Bus::new();
        let presses = Presses::new();
        let opened = Portal::open_at(Some(bus.address.clone()), "/nowhere".into(), presses.on_press(), presses.messages.clone());
        assert!(opened.is_err());
    }

    #[test]
    fn test_a_portal_that_ends_is_noticed() {
        let mut bench = Bench::new(User::Allows);
        bench.portal.bind(&two_hotkeys());
        refused_later(&bench.presses);
        let gone = Fake::new(&Bus::new(), User::Allows);
        drop(std::mem::replace(&mut bench.fake, gone));
        assert!(matches!(bench.presses.message(), Some(Message::Lost)));
    }
}
