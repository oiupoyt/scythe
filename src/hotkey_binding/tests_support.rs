//! What the tests of the binders share.

use super::service::Message;
use super::{Answer, Hotkey, OnPress, Refusal};
use crate::hotkey::{Combo, HotkeyAction};
use crossbeam_channel::{Receiver, Sender, unbounded};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

/// An empty folder of its own. Short, because socket paths are limited.
pub(super) fn scratch(name: &str) -> PathBuf {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let dir = std::env::temp_dir().join(format!("scythe-{}-{}-{}", name, std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

pub(super) fn hotkey(action: HotkeyAction, text: &str) -> Hotkey {
    // Written out, so these tests do not depend on how hotkeys are read.
    let (modifiers, key) = text.rsplit_once('+').unwrap_or(("", text));
    let bit = |name: &str| match name {
        "Shift" => 1,
        "Ctrl" => 4,
        "Alt" => 8,
        "Super" => 64,
        other => panic!("{}", other),
    };
    let modifiers = modifiers.split('+').filter(|name| !name.is_empty()).map(bit).sum();
    let key = if key.len() == 1 { key.to_lowercase() } else { key.to_string() };
    Hotkey { action, combo: Combo { modifiers, key, keysym: None }, text: text.to_string() }
}

pub(super) fn refused(answer: Answer) -> Vec<Refusal> {
    match answer {
        Answer::Done(refused) => refused,
        Answer::Later => panic!("the answer is not in yet"),
    }
}

/// Collects what a binder reports.
pub(super) struct Presses {
    pressed: Receiver<HotkeyAction>,
    press: Sender<HotkeyAction>,
    pub(super) messages: Sender<Message>,
    inbox: Receiver<Message>,
}

impl Presses {
    pub(super) fn new() -> Self {
        let (press, pressed) = unbounded();
        let (messages, inbox) = unbounded();
        Self { pressed, press, messages, inbox }
    }

    pub(super) fn on_press(&self) -> OnPress {
        let press = self.press.clone();
        Arc::new(move |action| {
            let _ = press.send(action);
        })
    }

    pub(super) fn next(&self) -> Option<HotkeyAction> {
        self.pressed.recv_timeout(Duration::from_secs(5)).ok()
    }

    pub(super) fn message(&self) -> Option<Message> {
        self.inbox.recv_timeout(Duration::from_secs(5)).ok()
    }

    /// Whether nothing more was pressed, after a moment for it to arrive.
    pub(super) fn is_empty(&self) -> bool {
        self.pressed.recv_timeout(Duration::from_millis(100)).is_err()
    }
}
