//! Hotkeys through org.freedesktop.portal.GlobalShortcuts, which KDE and
//! GNOME have. The user is asked once and can change the keys in the
//! desktop's own settings.
//!
//! This speaks to the portal itself instead of through ashpd: that one ends
//! the program if a desktop names a session differently than expected, and
//! refuses GNOME's answer about a hotkey without a key.

use super::service::Message;
use super::{Answer, Binder, Hotkey, OnPress, Refusal, action_of, event_name};
use crate::hotkey::{Combo, HotkeyAction, ModifierNames};
use ashpd::zbus::zvariant::{DynamicType, ObjectPath, OwnedObjectPath, OwnedValue, Value};
use ashpd::zbus::{self, Connection, Proxy, connection, proxy::CacheProperties};
use crossbeam_channel::Sender;
use futures_util::StreamExt;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

const DESKTOP: &str = "org.freedesktop.portal.Desktop";
const DESKTOP_PATH: &str = "/org/freedesktop/portal/desktop";
const SHORTCUTS: &str = "org.freedesktop.portal.GlobalShortcuts";

/// How long the portal may take to start. The desktop starts it when it is
/// first asked for something.
const START_LIMIT: Duration = Duration::from_secs(20);
const CLOSE_LIMIT: Duration = Duration::from_secs(1);

const MODIFIERS: ModifierNames = ModifierNames { ctrl: "CTRL", alt: "ALT", shift: "SHIFT", super_: "LOGO" };

const DECLINED: &str = "You did not allow it. Scythe asks again when you change the key, or after the next login.";
const NO_KEY: &str = "Your desktop gave it no key. Set one for Scythe in the desktop's keyboard settings.";

pub(super) struct Portal {
    /// Takes the hotkeys to have from now on.
    wanted: UnboundedSender<Vec<Hotkey>>,
}

impl Portal {
    pub(super) fn open(on_press: OnPress, messages: Sender<Message>) -> Result<Self, String> {
        // Portals refuse the name without it, and GNOME refuses programs
        // without a name.
        if let Err(e) = crate::platform::ensure_desktop_entry() {
            eprintln!("Could not write a desktop file: {}", e);
        }
        let declined = crate::ipc::runtime_dir().join("scythe-hotkeys-declined");
        Self::open_at(None, declined, on_press, messages)
    }

    /// `address` is the bus to use instead of the session's. `declined`
    /// remembers until logout what the user did not allow.
    fn open_at(address: Option<String>, declined: PathBuf, on_press: OnPress, messages: Sender<Message>) -> Result<Self, String> {
        let (wanted, requests) = unbounded_channel();
        let (opened, result) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let runtime = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
                Ok(runtime) => runtime,
                Err(e) => return drop(opened.send(Err(e.to_string()))),
            };
            runtime.block_on(async {
                match Desktop::connect(address, declined).await {
                    Ok(desktop) => {
                        let _ = opened.send(Ok(()));
                        if let Err(e) = desktop.serve(requests, &on_press, &messages).await {
                            eprintln!("Hotkeys: lost the portal: {}", e);
                            let _ = messages.send(Message::Lost);
                        }
                    }
                    Err(e) => drop(opened.send(Err(format!("no portal for hotkeys: {}", e)))),
                }
            });
        });
        result.recv_timeout(START_LIMIT).unwrap_or_else(|_| Err("the portal does not answer".to_string()))?;
        Ok(Self { wanted })
    }
}

impl Binder for Portal {
    fn bind(&mut self, hotkeys: &[Hotkey]) -> Answer {
        let _ = self.wanted.send(hotkeys.to_vec());
        Answer::Later
    }

    fn unbind(&mut self) {
        let _ = self.wanted.send(Vec::new());
    }
}

/// How the portal writes a hotkey: "CTRL+SHIFT+r".
fn trigger(combo: &Combo) -> String {
    let mut keys = combo.modifier_names(&MODIFIERS);
    keys.push(&combo.key);
    keys.join("+")
}

/// Names a hotkey to the desktop. The keys are part of it: a desktop keeps
/// what it has for a name, so a changed hotkey needs another one.
fn id_of(hotkey: &Hotkey) -> String {
    format!("{}:{}", event_name(hotkey.action), trigger(&hotkey.combo))
}

fn action_of_id(id: &str) -> Option<HotkeyAction> {
    // The event's name has one colon itself.
    let (end, _) = id.match_indices(':').nth(1)?;
    action_of(&id[..end])
}

/// What a request was answered with: 0 for yes, 1 if the user said no.
type Response = (u32, HashMap<String, OwnedValue>);

/// A text, which dictionaries wrap once more.
fn text<'a>(value: &'a Value) -> Option<&'a str> {
    match value {
        Value::Str(text) => Some(text.as_str()),
        Value::Value(inner) => self::text(inner),
        _ => None,
    }
}

/// The ids in a response that have a key.
fn ids_with_a_key((_, results): &Response) -> Vec<String> {
    let Some(Value::Array(shortcuts)) = results.get("shortcuts").map(|value| &**value) else { return Vec::new() };
    let with_a_key = |shortcut: &Value| {
        let Value::Structure(shortcut) = shortcut else { return None };
        let [id, Value::Dict(info)] = shortcut.fields() else { return None };
        let has_key = info.iter().any(|(name, value)| text(name) == Some("trigger_description") && text(value).is_some_and(|keys| !keys.trim().is_empty()));
        text(id).filter(|_| has_key).map(String::from)
    };
    shortcuts.iter().filter_map(with_a_key).collect()
}

struct Desktop {
    connection: Connection,
    shortcuts: Proxy<'static>,
    declined: PathBuf,
}

type Binding<'a> = Pin<Box<dyn Future<Output = Vec<Refusal>> + 'a>>;

impl Desktop {
    async fn connect(address: Option<String>, declined: PathBuf) -> zbus::Result<Self> {
        let builder = match &address {
            Some(address) => connection::Builder::address(address.as_str())?,
            None => connection::Builder::session()?,
        };
        let connection = builder.build().await?;
        // Has to be the first thing asked of the portal. Older ones do not
        // know it and find a name by themselves, or go without.
        let app = (crate::platform::APP_ID, HashMap::<&str, Value>::new());
        if let Err(e) = connection.call_method(Some(DESKTOP), DESKTOP_PATH, Some("org.freedesktop.host.portal.Registry"), "Register", &app).await {
            eprintln!("Hotkeys: the portal did not take the name {}: {}", crate::platform::APP_ID, e);
        }
        let shortcuts = Self::proxy(&connection, DESKTOP_PATH.to_string(), SHORTCUTS).await?;
        // Fails if the desktop has no such portal.
        shortcuts.get_property::<u32>("version").await?;
        Ok(Self { connection, shortcuts, declined })
    }

    async fn proxy(connection: &Connection, path: String, interface: &'static str) -> zbus::Result<Proxy<'static>> {
        zbus::proxy::Builder::new(connection)
            .destination(DESKTOP)?
            .path(path)?
            .interface(interface)?
            .cache_properties(CacheProperties::No)
            .build()
            .await
    }

    /// Until the portal is gone or nobody wants hotkeys any more.
    async fn serve(&self, mut requests: UnboundedReceiver<Vec<Hotkey>>, on_press: &OnPress, messages: &Sender<Message>) -> zbus::Result<()> {
        let mut presses = self.shortcuts.receive_signal("Activated").await?;
        let mut owners = self.shortcuts.receive_owner_changed().await?;
        let mut session: Option<String> = None;
        // Runs for as long as the user looks at the dialog.
        let mut binding: Option<Binding> = None;
        loop {
            let bound = async {
                match &mut binding {
                    Some(binding) => binding.await,
                    None => std::future::pending().await,
                }
            };
            tokio::select! {
                hotkeys = requests.recv() => {
                    let Some(hotkeys) = hotkeys else { return Ok(()) };
                    binding = None;
                    // Hotkeys can be bound once in each session.
                    if let Some(old) = session.take() {
                        self.close(&old).await;
                    }
                    if !hotkeys.is_empty() {
                        let token = new_token();
                        session = Some(self.object("session", &token));
                        binding = Some(Box::pin(self.bind(hotkeys, token)));
                    }
                }
                refused = bound => {
                    binding = None;
                    let _ = messages.send(Message::Refused(refused));
                }
                Some(press) = presses.next() => {
                    let body = press.body();
                    if let Ok((from, id, _, _)) = body.deserialize::<(OwnedObjectPath, String, u64, HashMap<String, OwnedValue>)>()
                        && session.as_deref() == Some(from.as_str())
                        && let Some(action) = action_of_id(&id)
                    {
                        on_press(action);
                    }
                }
                owner = owners.next() => {
                    if !matches!(owner, Some(Some(_))) {
                        return Err(zbus::Error::Failure("it ended".to_string()));
                    }
                }
            }
        }
    }

    /// The path of an object the portal makes for a token.
    fn object(&self, kind: &str, token: &str) -> String {
        let name = self.connection.unique_name().map(|name| name.trim_start_matches(':').replace('.', "_")).unwrap_or_default();
        format!("{}/{}/{}/{}", DESKTOP_PATH, kind, name, token)
    }

    async fn request(&self, method: &'static str, token: &str, body: &(impl serde::Serialize + DynamicType)) -> zbus::Result<Response> {
        // Listening before asking, or a quick answer would be missed.
        let request = Self::proxy(&self.connection, self.object("request", token), "org.freedesktop.portal.Request").await?;
        let mut responses = request.receive_signal("Response").await?;
        self.connection.call_method(Some(DESKTOP), DESKTOP_PATH, Some(SHORTCUTS), method, body).await?;
        let response = responses.next().await.ok_or_else(|| zbus::Error::Failure("no answer".to_string()))?;
        response.body().deserialize::<Response>()
    }

    async fn close(&self, session: &str) {
        let close = self.connection.call_method(Some(DESKTOP), session, Some("org.freedesktop.portal.Session"), "Close", &());
        let _ = tokio::time::timeout(CLOSE_LIMIT, close).await;
    }

    /// Asks for the hotkeys. Returns those that did not get a key.
    async fn bind(&self, hotkeys: Vec<Hotkey>, session_token: String) -> Vec<Refusal> {
        match self.ask(&hotkeys, &session_token).await {
            Ok(refused) => refused,
            Err(e) => hotkeys.iter().map(|hotkey| (hotkey.action, format!("The desktop did not bind it: {}", e))).collect(),
        }
    }

    async fn ask(&self, hotkeys: &[Hotkey], session_token: &str) -> zbus::Result<Vec<Refusal>> {
        let all_refused = |reason: &str| hotkeys.iter().map(|hotkey| (hotkey.action, reason.to_string())).collect();
        let token = new_token();
        let options = HashMap::from([("handle_token", Value::from(token.as_str())), ("session_handle_token", Value::from(session_token))]);
        let (code, _) = self.request("CreateSession", &token, &options).await?;
        if code != 0 {
            return Err(zbus::Error::Failure("it opened no session".to_string()));
        }
        let path = self.object("session", session_token);
        let session = ObjectPath::try_from(path.as_str())?;

        let ids: Vec<String> = hotkeys.iter().map(id_of).collect();
        if was_declined(&self.declined, &ids) {
            // Unless keys were set in the desktop's settings since.
            let token = new_token();
            let known = self.request("ListShortcuts", &token, &(&session, HashMap::from([("handle_token", Value::from(token.as_str()))]))).await?;
            if !ids_with_a_key(&known).iter().any(|id| ids.contains(id)) {
                return Ok(all_refused(DECLINED));
            }
        }

        let wanted: Vec<(&str, HashMap<&str, Value>)> = hotkeys
            .iter()
            .zip(&ids)
            .map(|(hotkey, id)| {
                let info = [("description", Value::from(hotkey.action.label())), ("preferred_trigger", Value::from(trigger(&hotkey.combo)))];
                (id.as_str(), HashMap::from(info))
            })
            .collect();
        let token = new_token();
        let body = (&session, wanted, "", HashMap::from([("handle_token", Value::from(token.as_str()))]));
        let response = self.request("BindShortcuts", &token, &body).await?;
        match response.0 {
            0 => {
                let _ = std::fs::remove_file(&self.declined);
                let bound = ids_with_a_key(&response);
                let without_a_key = hotkeys.iter().zip(&ids).filter(|(_, id)| !bound.contains(id));
                Ok(without_a_key.map(|(hotkey, _)| (hotkey.action, NO_KEY.to_string())).collect())
            }
            1 => {
                let _ = std::fs::write(&self.declined, ids.join("\n"));
                Ok(all_refused(DECLINED))
            }
            _ => Err(zbus::Error::Failure("it was refused".to_string())),
        }
    }
}

fn was_declined(file: &Path, ids: &[String]) -> bool {
    std::fs::read_to_string(file).is_ok_and(|declined| declined == ids.join("\n"))
}

/// A name for one request or session.
fn new_token() -> String {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    format!("scythe_{}_{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed))
}

#[cfg(test)]
mod tests {
    use super::super::tests_support::*;
    use super::*;
    use ashpd::zbus::{MessageStream, message::Type};
    use std::io::BufRead;
    use std::sync::{Arc, Mutex};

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
    type Options = HashMap<String, OwnedValue>;
    /// Session, hotkeys, window and options.
    type BindCall<'a> = (ObjectPath<'a>, Vec<(String, Options)>, String, Options);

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
                let (_, wanted, _, options) = body.deserialize::<BindCall>().unwrap();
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

    /// Whether something becomes true within a few seconds.
    fn soon(mut happened: impl FnMut() -> bool) -> bool {
        (0..300).any(|_| happened() || { std::thread::sleep(Duration::from_millis(10)); false })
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
        assert!(soon(|| bench.fake.asked().len() == 1), "the dialog did not open");
        bench.portal.bind(&[hotkey(HotkeyAction::Menu, "Alt+X")]);
        let replaced = || bench.fake.asked().len() == 2 && bench.fake.seen.lock().unwrap().open_sessions.len() == 1;
        assert!(soon(replaced), "the first dialog blocks the second: {:?}", bench.fake.asked());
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
        assert!(soon(|| bench.fake.seen.lock().unwrap().open_sessions.is_empty()), "the hotkeys are still bound");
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
