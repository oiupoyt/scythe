//! Moving through the overlay with a pad.

use super::{Button, Input, Listener, Pad};
use std::collections::HashSet;
use std::time::{Duration, Instant};

/// One step in a menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Navigation {
    Up,
    Down,
    Left,
    Right,
    /// The lower button: A, or the cross.
    Confirm,
    /// The right button: B, or the circle.
    Back,
}

/// How long a direction is held before it repeats, and how fast it does then.
const FIRST_REPEAT: Duration = Duration::from_millis(400);
const NEXT_REPEAT: Duration = Duration::from_millis(110);

/// The same step on another pad within this time is the same controller:
/// Steam shows one a second time.
const SAME_PRESS: Duration = Duration::from_millis(100);

fn step_of(button: Button) -> Option<Navigation> {
    Some(match button {
        Button::Up => Navigation::Up,
        Button::Down => Navigation::Down,
        Button::Left => Navigation::Left,
        Button::Right => Navigation::Right,
        Button::South => Navigation::Confirm,
        Button::East => Navigation::Back,
        Button::Home | Button::Other(_) => return None,
    })
}

#[derive(Default)]
pub(super) struct Steps {
    /// The direction being held, on which pad, and when it repeats.
    held: Option<(Navigation, Pad, Instant)>,
    /// Pads with Home down. What is pressed with it is a hotkey.
    home: HashSet<Pad>,
    last: Option<(Navigation, Pad, Instant)>,
}

impl Listener for Steps {
    type Heard = Navigation;

    fn input(&mut self, pad: Pad, input: Input, now: Instant) -> Option<Navigation> {
        if input.button == Button::Home {
            if input.pressed {
                self.home.insert(pad);
                self.held = self.held.filter(|(_, by, _)| *by != pad);
            } else {
                self.home.remove(&pad);
            }
            return None;
        }
        let step = step_of(input.button)?;
        if !input.pressed {
            self.held = self.held.filter(|(held, by, _)| (*held, *by) != (step, pad));
            return None;
        }
        let twin = self.last.is_some_and(|(last, by, at)| last == step && by != pad && now.duration_since(at) < SAME_PRESS);
        if twin || self.home.contains(&pad) {
            return None;
        }
        self.last = Some((step, pad, now));
        let direction = !matches!(step, Navigation::Confirm | Navigation::Back);
        self.held = direction.then_some((step, pad, now + FIRST_REPEAT));
        Some(step)
    }

    fn forget(&mut self, pad: Pad) {
        self.home.remove(&pad);
        self.held = self.held.filter(|(_, by, _)| *by != pad);
    }

    fn tick(&mut self, now: Instant) -> Option<Navigation> {
        let (step, _, at) = self.held.as_mut().filter(|(_, _, at)| *at <= now)?;
        *at = now + NEXT_REPEAT;
        Some(*step)
    }

    fn wake_at(&self) -> Option<Instant> {
        self.held.map(|(_, _, at)| at)
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests_support::*;
    use super::*;
    use std::time::Duration;

    /// Plays inputs, each after a number of milliseconds, and returns the
    /// steps.
    fn steps(inputs: &[(u64, Pad, Input)], then_wait: u64) -> Vec<Navigation> {
        let (mut steps, mut now, mut heard) = (Steps::default(), Instant::now(), Vec::new());
        let mut pass = |steps: &mut Steps, heard: &mut Vec<Navigation>, milliseconds| {
            let until = now + Duration::from_millis(milliseconds);
            while let Some(at) = steps.wake_at().filter(|at| *at <= until) {
                heard.extend(steps.tick(at));
                assert!(steps.wake_at().is_none_or(|next| next > at), "wakes up for ever");
            }
            now = until;
            now
        };
        for (after, pad, input) in inputs {
            let at = pass(&mut steps, &mut heard, *after);
            heard.extend(steps.input(*pad, *input, at));
        }
        pass(&mut steps, &mut heard, then_wait);
        heard
    }

    #[test]
    fn test_directions_confirm_and_back() {
        use Navigation::*;
        let taps = [Button::Up, Button::Down, Button::Left, Button::Right, Button::South, Button::East];
        let inputs: Vec<_> = taps.iter().flat_map(|button| [(50, 1, press(*button)), (50, 1, release(*button))]).collect();
        assert_eq!(steps(&inputs, 1000), [Up, Down, Left, Right, Confirm, Back]);
    }

    #[test]
    fn test_the_stick_moves_too() {
        let push = |pressed| Input { button: Button::Down, pressed, by_stick: true };
        assert_eq!(steps(&[(0, 1, push(true)), (100, 1, push(false))], 1000), [Navigation::Down]);
    }

    #[test]
    fn test_a_held_direction_repeats_after_a_pause() {
        let held = steps(&[(0, 1, press(Button::Down))], 300);
        assert_eq!(held.len(), 1, "repeats before the thumb can leave");
        let held = steps(&[(0, 1, press(Button::Down)), (1000, 1, release(Button::Down))], 1000);
        assert!((4..=9).contains(&held.len()), "{} steps in a second", held.len());
        assert!(held.iter().all(|step| *step == Navigation::Down));
    }

    #[test]
    fn test_a_held_confirm_does_not_repeat() {
        assert_eq!(steps(&[(0, 1, press(Button::South))], 3000), [Navigation::Confirm]);
    }

    #[test]
    fn test_letting_go_of_another_button_does_not_stop_the_repeat() {
        let inputs = [(0, 1, press(Button::Down)), (10, 1, press(Button::Other(0x136))), (10, 1, release(Button::Other(0x136)))];
        assert!(steps(&inputs, 1000).len() > 2);
    }

    /// Home and a direction is a hotkey, also while the overlay is open.
    #[test]
    fn test_hotkeys_do_not_move_the_menu() {
        let inputs = [(0, 1, press(Button::Home)), (50, 1, press(Button::Down)), (50, 1, release(Button::Down)), (50, 1, release(Button::Home))];
        assert_eq!(steps(&inputs, 1000), []);
        // The stick may not start moving things either once Home is up.
        assert_eq!(steps(&[&inputs[..], &[(50, 1, press(Button::Down))]].concat(), 100), [Navigation::Down]);
    }

    #[test]
    fn test_the_same_step_on_two_pads_counts_once() {
        let inputs = [(0, 1, press(Button::South)), (15, 2, press(Button::South)), (100, 1, release(Button::South)), (0, 2, release(Button::South))];
        assert_eq!(steps(&inputs, 1000), [Navigation::Confirm]);
        assert_eq!(steps(&[&inputs[..], &[(500, 2, press(Button::South))]].concat(), 0), [Navigation::Confirm, Navigation::Confirm]);
    }

    #[test]
    fn test_an_unplugged_pad_stops_repeating() {
        let mut steps = Steps::default();
        let now = Instant::now();
        assert_eq!(steps.input(1, press(Button::Down), now), Some(Navigation::Down));
        steps.forget(1);
        assert_eq!(steps.wake_at(), None);
    }
}
