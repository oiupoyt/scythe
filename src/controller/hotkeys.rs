//! Which buttons do what while a game runs.

use super::{Button, Input, Listener, Pad};
use crate::hotkey::HotkeyAction;
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

/// How long Home is held to open the overlay. Longer than any tap, which
/// Steam and desktops use, and shorter than what turns a pad off.
const HOLD: Duration = Duration::from_millis(600);

/// The same press on another pad within this time is the same controller:
/// Steam shows one a second time.
const SAME_PRESS: Duration = Duration::from_millis(300);

fn with_home(button: Button) -> Option<HotkeyAction> {
    match button {
        Button::Down => Some(HotkeyAction::SaveReplay),
        Button::Up => Some(HotkeyAction::Screenshot),
        Button::Left => Some(HotkeyAction::ToggleRecord),
        _ => None,
    }
}

#[derive(Default)]
struct Held {
    /// All but Home.
    buttons: HashSet<Button>,
    home: bool,
    /// When Home will have been held long enough. None once another button
    /// was pressed, or it has opened the overlay.
    opens_at: Option<Instant>,
}

#[derive(Default)]
pub(super) struct Hotkeys {
    pads: HashMap<Pad, Held>,
    last: Option<(HotkeyAction, Pad, Instant)>,
}

impl Hotkeys {
    /// An action, unless another pad has just done the same.
    fn once(&mut self, action: HotkeyAction, pad: Pad, now: Instant) -> Option<HotkeyAction> {
        let again = self.last.is_some_and(|(last, by, at)| last == action && by != pad && now.duration_since(at) < SAME_PRESS);
        if again {
            return None;
        }
        self.last = Some((action, pad, now));
        Some(action)
    }
}

impl Listener for Hotkeys {
    type Heard = HotkeyAction;

    fn input(&mut self, pad: Pad, input: Input, now: Instant) -> Option<HotkeyAction> {
        let held = self.pads.entry(pad).or_default();
        match (input.button, input.pressed) {
            (Button::Home, pressed) => {
                held.home = pressed;
                // With other buttons down it was pressed by accident.
                held.opens_at = (pressed && held.buttons.is_empty()).then(|| now + HOLD);
                None
            }
            (button, true) => {
                held.opens_at = None;
                let alone = held.buttons.is_empty();
                held.buttons.insert(button);
                let action = with_home(button).filter(|_| held.home && alone)?;
                self.once(action, pad, now)
            }
            (button, false) => {
                held.buttons.remove(&button);
                None
            }
        }
    }

    fn forget(&mut self, pad: Pad) {
        self.pads.remove(&pad);
    }

    fn tick(&mut self, now: Instant) -> Option<HotkeyAction> {
        let (pad, held) = self.pads.iter_mut().find(|(_, held)| held.opens_at.is_some_and(|at| at <= now))?;
        held.opens_at = None;
        let pad = *pad;
        self.once(HotkeyAction::Menu, pad, now)
    }

    fn wake_at(&self) -> Option<Instant> {
        self.pads.values().filter_map(|held| held.opens_at).min()
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests_support::*;
    use super::*;
    use std::time::Duration;

    /// Pads with a clock that only moves when told to.
    struct Bench {
        hotkeys: Hotkeys,
        now: Instant,
        heard: Vec<HotkeyAction>,
    }

    impl Bench {
        fn new() -> Self {
            Self { hotkeys: Hotkeys::default(), now: Instant::now(), heard: Vec::new() }
        }

        fn on(&mut self, pad: Pad, input: Input) -> &mut Self {
            self.heard.extend(self.hotkeys.input(pad, input, self.now));
            self
        }

        fn press(&mut self, button: Button) -> &mut Self {
            self.on(1, press(button))
        }

        fn release(&mut self, button: Button) -> &mut Self {
            self.on(1, release(button))
        }

        /// Lets time pass, waking the hotkeys when they asked for it.
        fn wait(&mut self, milliseconds: u64) -> &mut Self {
            let until = self.now + Duration::from_millis(milliseconds);
            while let Some(at) = self.hotkeys.wake_at().filter(|at| *at <= until) {
                self.now = self.now.max(at);
                self.heard.extend(self.hotkeys.tick(self.now));
                assert!(self.hotkeys.wake_at().is_none_or(|next| next > at), "wakes up for ever");
            }
            self.now = until;
            self
        }
    }

    #[test]
    fn test_holding_home_opens_the_overlay_once() {
        let mut bench = Bench::new();
        bench.press(Button::Home).wait(300);
        assert_eq!(bench.heard, []);
        bench.wait(5000).release(Button::Home).wait(1000);
        assert_eq!(bench.heard, [HotkeyAction::Menu]);
    }

    /// Steam and the desktop have their own use for a tap.
    #[test]
    fn test_a_tap_on_home_does_nothing() {
        let mut bench = Bench::new();
        bench.press(Button::Home).wait(200).release(Button::Home).wait(5000);
        assert_eq!(bench.heard, []);
    }

    #[test]
    fn test_home_and_a_direction_act_at_once() {
        for (button, action) in [(Button::Down, HotkeyAction::SaveReplay), (Button::Up, HotkeyAction::Screenshot), (Button::Left, HotkeyAction::ToggleRecord)] {
            let mut bench = Bench::new();
            bench.press(Button::Home).wait(50).press(button);
            assert_eq!(bench.heard, [action]);
            // Home is still down, but it has done its part.
            bench.wait(5000).release(button).release(Button::Home);
            assert_eq!(bench.heard, [action], "and more after {:?}", button);
        }
    }

    #[test]
    fn test_a_direction_can_be_pressed_twice_while_home_is_held() {
        let mut bench = Bench::new();
        bench.press(Button::Home).press(Button::Down).release(Button::Down).wait(1000).press(Button::Down);
        assert_eq!(bench.heard, [HotkeyAction::SaveReplay, HotkeyAction::SaveReplay]);
    }

    /// Everything a player does without Home, or with a hand full of
    /// buttons, belongs to the game.
    #[test]
    fn test_nothing_happens_during_play() {
        let mut bench = Bench::new();
        let buttons = [Button::South, Button::East, Button::Up, Button::Down, Button::Left, Button::Right, Button::Other(0x137)];
        for button in buttons {
            bench.press(button).wait(2000);
        }
        // Home by accident, with the others still down.
        bench.press(Button::Home).wait(3000).release(Button::Home);
        for button in buttons {
            bench.release(button);
        }
        assert_eq!(bench.heard, []);
    }

    /// A thumb rolls from one direction to the next. That is one wish.
    #[test]
    fn test_rolling_over_the_pad_does_one_thing() {
        let mut bench = Bench::new();
        bench.press(Button::Home).press(Button::Down).press(Button::Left).release(Button::Down).release(Button::Left);
        assert_eq!(bench.heard, [HotkeyAction::SaveReplay]);
    }

    #[test]
    fn test_another_button_calls_the_overlay_off() {
        let mut bench = Bench::new();
        bench.press(Button::Home).wait(100).press(Button::South).release(Button::South).wait(5000);
        assert_eq!(bench.heard, []);
    }

    /// Steam shows a controller a second time as a pad of its own.
    #[test]
    fn test_the_same_press_on_two_pads_counts_once() {
        let mut bench = Bench::new();
        for pad in [1, 2] {
            bench.on(pad, press(Button::Home));
        }
        bench.wait(100).on(1, press(Button::Down)).wait(20).on(2, press(Button::Down));
        assert_eq!(bench.heard, [HotkeyAction::SaveReplay]);
        // Later it is somebody else.
        bench.on(2, release(Button::Down)).wait(1000).on(2, press(Button::Down));
        assert_eq!(bench.heard.len(), 2);
    }

    #[test]
    fn test_buttons_of_two_pads_do_not_mix() {
        let mut bench = Bench::new();
        bench.on(1, press(Button::Home)).wait(50).on(2, press(Button::Down));
        assert_eq!(bench.heard, []);
    }

    #[test]
    fn test_a_pad_unplugged_with_home_held_opens_nothing() {
        let mut bench = Bench::new();
        bench.press(Button::Home).wait(100);
        bench.hotkeys.forget(1);
        bench.wait(5000);
        assert_eq!(bench.heard, []);
    }
}
