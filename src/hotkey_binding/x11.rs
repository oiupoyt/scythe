//! Hotkeys on X11, by grabbing keys.

use super::service::Message;
use super::{Answer, Binder, Hotkey, OnPress, by_hand};
use crate::hotkey::HotkeyAction;
use crate::hotkey::modifier::{ALT, CTRL, SHIFT, SUPER};
use crossbeam_channel::Sender;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use xcb::{Connection, x};

const CAPS_LOCK: u16 = 2;
const NUM_LOCK_KEYSYM: u32 = 0xff7f;

pub(super) struct X11 {
    connection: Arc<Connection>,
    root: x::Window,
    keys: Arc<Mutex<Keys>>,
    everywhere: bool,
}

fn lock(keys: &Mutex<Keys>) -> MutexGuard<'_, Keys> {
    keys.lock().unwrap_or_else(PoisonError::into_inner)
}

impl X11 {
    /// `everywhere` is false below a Wayland compositor, where a grab only
    /// works over X11 programs.
    pub(super) fn open(on_press: OnPress, messages: Sender<Message>, everywhere: bool) -> Result<Self, String> {
        let (connection, screen) = Connection::connect(None).map_err(|e| format!("no X11 display: {}", e))?;
        let root = connection.get_setup().roots().nth(screen as usize).ok_or("X11 has no screen")?.root();
        let (connection, keys) = (Arc::new(connection), Arc::<Mutex<Keys>>::default());
        let (events, pressed) = (Arc::clone(&connection), Arc::clone(&keys));
        std::thread::spawn(move || {
            loop {
                match events.wait_for_event() {
                    Ok(xcb::Event::X(x::Event::KeyPress(event))) => {
                        let action = lock(&pressed).pressed(event.detail(), event.state().bits() as u16, event.time());
                        if let Some(action) = action {
                            on_press(action);
                        }
                    }
                    Ok(xcb::Event::X(x::Event::KeyRelease(event))) => lock(&pressed).released(event.detail(), event.time()),
                    // Another layout: the symbols may be on other keys now.
                    Ok(xcb::Event::X(x::Event::MappingNotify(_))) => {
                        let _ = messages.send(Message::Dropped);
                    }
                    Ok(_) | Err(xcb::Error::Protocol(_)) => {}
                    Err(xcb::Error::Connection(_)) => break,
                }
            }
            let _ = messages.send(Message::Lost);
        });
        Ok(Self { connection, root, keys, everywhere })
    }

    fn keyboard(&self) -> xcb::Result<Keyboard> {
        let setup = self.connection.get_setup();
        let (first_keycode, last) = (setup.min_keycode(), setup.max_keycode());
        let mapping = self.connection.send_request(&x::GetKeyboardMapping { first_keycode, count: last - first_keycode + 1 });
        let modifiers = self.connection.send_request(&x::GetModifierMapping {});
        let mapping = self.connection.wait_for_reply(mapping)?;
        let modifiers = self.connection.wait_for_reply(modifiers)?;
        Ok(Keyboard::new(first_keycode, mapping.keysyms_per_keycode() as usize, mapping.keysyms().to_vec(), modifiers.keycodes()))
    }

    fn grab(&self, key: u8, modifiers: u16) -> Result<(), String> {
        let grab = self.connection.send_request_checked(&x::GrabKey {
            owner_events: false,
            grab_window: self.root,
            modifiers: x::ModMask::from_bits_truncate(modifiers.into()),
            key,
            pointer_mode: x::GrabMode::Async,
            keyboard_mode: x::GrabMode::Async,
        });
        self.connection.check_request(grab).map_err(|e| match e {
            xcb::ProtocolError::X(x::Error::Access(_), _) => "Another program has this key.".to_string(),
            e => format!("X11 refused the key: {}", e),
        })
    }

    fn release(&self, key: u8, modifiers: u16) {
        let modifiers = x::ModMask::from_bits_truncate(modifiers.into());
        let release = self.connection.send_request_checked(&x::UngrabKey { key, grab_window: self.root, modifiers });
        let _ = self.connection.check_request(release);
    }

    fn bind_one(&self, keyboard: &Keyboard, hotkey: &Hotkey) -> Result<(), String> {
        let keysym = hotkey.combo.keysym.ok_or_else(|| format!("X11 knows no key called \"{}\".", hotkey.combo.key))?;
        let key = keyboard.keycode(keysym).ok_or("Your keyboard has no such key.")?;
        let masks = keyboard.with_locks(hotkey.combo.modifiers);
        for (n, mask) in masks.iter().enumerate() {
            if let Err(e) = self.grab(key, *mask) {
                for taken in &masks[..n] {
                    self.release(key, *taken);
                }
                return Err(e);
            }
        }
        let mut keys = lock(&self.keys);
        keys.bound.insert((key, hotkey.combo.modifiers), hotkey.action);
        keys.grabs.extend(masks.into_iter().map(|mask| (key, mask)));
        Ok(())
    }
}

impl Binder for X11 {
    fn bind(&mut self, hotkeys: &[Hotkey]) -> Answer {
        self.unbind();
        let keyboard = match self.keyboard() {
            Ok(keyboard) => keyboard,
            Err(e) => return Answer::Done(hotkeys.iter().map(|hotkey| (hotkey.action, format!("X11 does not answer: {}", e))).collect()),
        };
        let mut refused = Vec::new();
        for hotkey in hotkeys {
            match self.bind_one(&keyboard, hotkey) {
                Ok(()) if self.everywhere => {}
                Ok(()) => refused.push((hotkey.action, format!("It only works over X11 programs, as most games are. {}", by_hand(hotkey.action)))),
                Err(e) => refused.push((hotkey.action, e)),
            }
        }
        Answer::Done(refused)
    }

    fn unbind(&mut self) {
        let grabs = {
            let mut keys = lock(&self.keys);
            keys.bound.clear();
            std::mem::take(&mut keys.grabs)
        };
        for (key, modifiers) in grabs {
            self.release(key, modifiers);
        }
    }

    /// X11 keeps grabs by key, whatever symbols the keys make now.
    fn forget(&mut self) {
        self.unbind();
    }
}

/// Which key makes which symbol, and which modifier Num Lock is.
struct Keyboard {
    first_keycode: u8,
    /// Symbols for each key: plain, with Shift, and so on.
    per_key: usize,
    keysyms: Vec<u32>,
    /// 0 if there is none.
    num_lock: u16,
}

impl Keyboard {
    /// `modifiers` holds the keycodes of the eight modifiers, the same
    /// number for each.
    fn new(first_keycode: u8, per_key: usize, keysyms: Vec<u32>, modifiers: &[u8]) -> Self {
        let mut keyboard = Self { first_keycode, per_key: per_key.max(1), keysyms, num_lock: 0 };
        if let Some(num_lock) = keyboard.keycode(NUM_LOCK_KEYSYM) {
            let keys_of_each = (modifiers.len() / 8).max(1);
            let modifier = modifiers.chunks(keys_of_each).position(|keys| keys.contains(&num_lock));
            keyboard.num_lock = modifier.map_or(0, |modifier| 1 << modifier);
        }
        keyboard
    }

    /// The key that makes a symbol, in whichever layout has it.
    fn keycode(&self, keysym: u32) -> Option<u8> {
        // A key that makes it without Shift comes first.
        let found = (0..self.per_key).find_map(|column| self.keysyms.chunks(self.per_key).position(|key| keysym != 0 && key.get(column) == Some(&keysym)));
        found.and_then(|n| u8::try_from(self.first_keycode as usize + n).ok())
    }

    /// `modifiers` with every state of the lock keys. To X11 those are
    /// different combinations, so one grab stops working with Caps Lock on.
    fn with_locks(&self, modifiers: u16) -> Vec<u16> {
        let mut masks = vec![modifiers, modifiers | CAPS_LOCK];
        if self.num_lock != 0 {
            masks.extend([modifiers | self.num_lock, modifiers | CAPS_LOCK | self.num_lock]);
        }
        masks
    }
}

/// Turns key events into presses.
#[derive(Default)]
struct Keys {
    /// By key and modifiers, without the locks.
    bound: HashMap<(u8, u16), HotkeyAction>,
    grabs: Vec<(u8, u16)>,
    /// The key released last, and when.
    released: Option<(u8, u32)>,
}

impl Keys {
    fn pressed(&mut self, key: u8, state: u16, time: u32) -> Option<HotkeyAction> {
        // A repeat of a held key comes as a release and a press at once.
        let repeats = self.released.take().is_some_and(|(released, at)| released == key && time.wrapping_sub(at) <= 1);
        if repeats {
            return None;
        }
        self.bound.get(&(key, state & (SHIFT | CTRL | ALT | SUPER))).copied()
    }

    fn released(&mut self, key: u8, time: u32) {
        self.released = Some((key, time));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NUM_LOCK: u32 = NUM_LOCK_KEYSYM;

    /// Keys 8 to 11: z in a US layout with a Russian one beside it, r, F9 and
    /// Num Lock, which is on the fifth modifier (Mod2).
    fn keyboard() -> Keyboard {
        let keysyms = vec![
            0x7a, 0x5a, 0x6d1, 0x6f1, // z Z, Cyrillic ya
            0x72, 0x52, 0x6cb, 0x6eb, // r R, Cyrillic ka
            0xffc6, 0, 0, 0, // F9
            NUM_LOCK, 0, 0, 0,
        ];
        let mut modifiers = [0u8; 16];
        modifiers[8] = 11;
        Keyboard::new(8, 4, keysyms, &modifiers)
    }

    #[test]
    fn test_a_key_is_found_by_its_symbol() {
        let keyboard = keyboard();
        assert_eq!([keyboard.keycode(0x7a), keyboard.keycode(0x72), keyboard.keycode(0xffc6)], [Some(8), Some(9), Some(10)]);
        assert_eq!(keyboard.keycode(0x6d1), Some(8), "keys of the second layout are not found");
        assert_eq!(keyboard.keycode(0x61), None);
        assert_eq!(keyboard.keycode(0), None, "an unused place counts as a key");
    }

    #[test]
    fn test_a_grab_covers_caps_lock_and_num_lock() {
        let mut masks = keyboard().with_locks(CTRL | SHIFT);
        masks.sort();
        assert_eq!(masks, [5, 5 | CAPS_LOCK, 5 | 16, 5 | CAPS_LOCK | 16]);
    }

    /// Num Lock is not on Mod2 everywhere, and may be nowhere.
    #[test]
    fn test_num_lock_is_looked_up() {
        let mut modifiers = [0u8; 16];
        modifiers[14] = 11;
        let elsewhere = Keyboard::new(8, 1, vec![0x7a, 0x72, 0xffc6, NUM_LOCK], &modifiers);
        assert!(elsewhere.with_locks(ALT).contains(&(ALT | 128)));
        let nowhere = Keyboard::new(8, 1, vec![0x7a], &[0; 16]);
        assert_eq!(nowhere.with_locks(ALT), [ALT, ALT | CAPS_LOCK]);
    }

    fn keys() -> Keys {
        Keys { bound: HashMap::from([((8, ALT), HotkeyAction::Menu), ((8, ALT | SHIFT), HotkeyAction::Screenshot)]), ..Keys::default() }
    }

    #[test]
    fn test_a_press_counts_whatever_locks_and_layout_are_on() {
        // The bits above the modifiers hold the layout and mouse buttons.
        for extra in [0, CAPS_LOCK, 16, CAPS_LOCK | 16, 1 << 13, 1 << 8] {
            assert_eq!(keys().pressed(8, ALT | extra, 1000), Some(HotkeyAction::Menu), "with {:#x}", extra);
        }
        assert_eq!(keys().pressed(8, ALT | SHIFT, 1000), Some(HotkeyAction::Screenshot));
        assert_eq!(keys().pressed(8, ALT | SUPER, 1000), None);
        assert_eq!(keys().pressed(9, ALT, 1000), None);
    }

    /// X11 repeats a held key as a release and a press at the same time. The
    /// record key would start and stop recordings while it is held.
    #[test]
    fn test_a_held_key_is_one_press() {
        let mut keys = keys();
        assert!(keys.pressed(8, ALT, 1000).is_some());
        for time in [1500, 1533, 1566] {
            keys.released(8, time);
            assert_eq!(keys.pressed(8, ALT, time), None, "a repeat counted");
        }
        keys.released(8, 1600);
        assert!(keys.pressed(8, ALT, 1690).is_some(), "a quick second press was lost");
    }
}
