//! Hotkeys on X11, by grabbing keys.

use super::service::Message;
use super::{Answer, Binder, Hotkey, OnPress};
use crate::hotkey::HotkeyAction;
use crossbeam_channel::Sender;
use std::collections::HashMap;

pub(super) struct X11 {}

impl X11 {
    /// `everywhere` is false below a Wayland compositor, where a grab only
    /// works over X11 programs.
    pub(super) fn open(_on_press: OnPress, _messages: Sender<Message>, _everywhere: bool) -> Result<Self, String> {
        Err("not yet".to_string())
    }
}

impl Binder for X11 {
    fn bind(&mut self, _hotkeys: &[Hotkey]) -> Answer {
        Answer::Done(Vec::new())
    }

    fn unbind(&mut self) {}
}

/// Which key makes which symbol, and which modifier Num Lock is.
struct Keyboard {
    first_keycode: u8,
    /// Symbols for each key: plain, with Shift, and so on.
    per_key: usize,
    keysyms: Vec<u32>,
    num_lock: u16,
}

impl Keyboard {
    /// `modifiers` holds the keycodes of the eight modifiers, the same
    /// number for each.
    fn new(first_keycode: u8, per_key: usize, keysyms: Vec<u32>, _modifiers: &[u8]) -> Self {
        Self { first_keycode, per_key, keysyms, num_lock: 0 }
    }

    /// The key that makes a symbol, in whichever layout has it.
    fn keycode(&self, _keysym: u32) -> Option<u8> {
        let _ = (self.first_keycode, self.per_key, &self.keysyms);
        None
    }

    /// `modifiers` with every state of the lock keys. To X11 those are
    /// different combinations, so one grab stops working with Caps Lock on.
    fn with_locks(&self, modifiers: u16) -> Vec<u16> {
        let _ = self.num_lock;
        vec![modifiers]
    }
}

/// Turns key events into presses.
#[derive(Default)]
struct Keys {
    bound: HashMap<(u8, u16), HotkeyAction>,
    /// The key released last, and when.
    _released: Option<(u8, u32)>,
}

impl Keys {
    fn pressed(&mut self, _keycode: u8, _state: u16, _time: u32) -> Option<HotkeyAction> {
        let _ = &self.bound;
        None
    }

    fn released(&mut self, _keycode: u8, _time: u32) {}
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hotkey::modifier::{ALT, CTRL, SHIFT, SUPER};

    const NUM_LOCK: u32 = 0xff7f;
    const CAPS_LOCK: u16 = 2;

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
