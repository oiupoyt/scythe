//! Gamepads: hotkeys while playing, and moving through the overlay.
//!
//! The pad is only read, never taken from the game. For hotkeys everything
//! starts with the Home button, which games do not use:
//!
//! | Buttons           | Does                              |
//! |-------------------|-----------------------------------|
//! | hold Home         | opens or closes the overlay       |
//! | Home + D-pad down | saves the replay                  |
//! | Home + D-pad up   | takes a screenshot                |
//! | Home + D-pad left | starts or stops a recording       |

mod evdev;
mod hotkeys;
mod navigation;

use crate::hotkey::HotkeyAction;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Instant;

pub use navigation::Navigation;

/// Buttons, named by where they are: South is A on an Xbox pad and the cross
/// on a PlayStation one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Button {
    Home,
    South,
    East,
    Up,
    Down,
    Left,
    Right,
    /// Any other, by its number in the kernel.
    Other(u16),
}

/// Something that happened on a pad.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Input {
    button: Button,
    pressed: bool,
    /// The left stick was pushed that way instead of the D-pad.
    by_stick: bool,
}

/// Tells pads apart.
type Pad = u32;

/// Makes something of what happens on the pads.
trait Listener {
    type Heard;
    fn input(&mut self, pad: Pad, input: Input, now: Instant) -> Option<Self::Heard>;
    /// The pad is gone, or its state is unknown.
    fn forget(&mut self, pad: Pad);
    /// Called at `wake_at`.
    fn tick(&mut self, now: Instant) -> Option<Self::Heard>;
    fn wake_at(&self) -> Option<Instant>;
}

/// Reads the pads until it is dropped.
#[must_use]
pub struct Controllers {
    _stop: evdev::Stop,
}

/// Moves through a menu with any pad. `on_step` runs on a thread of its own
/// for each step, and must return at once. The game below sees the buttons
/// as well.
pub fn navigate(on_step: impl FnMut(Navigation) + Send + 'static) -> Result<Controllers, String> {
    Controllers::start(navigation::Steps::default(), true, on_step, |_| {})
}

impl Controllers {
    fn start<L: Listener + Send + 'static>(
        listener: L,
        sticks: bool,
        heard: impl FnMut(L::Heard) + Send + 'static,
        problem: impl FnMut(Option<String>) + Send + 'static,
    ) -> Result<Self, String> {
        let open = move |path: &std::path::Path| evdev::open(path, sticks);
        Ok(Self { _stop: evdev::watch("/dev/input".as_ref(), open, listener, heard, problem)? })
    }
}

#[derive(Default)]
struct Running {
    controllers: Option<Controllers>,
    problem: Arc<Mutex<Option<String>>>,
}

static RUNNING: Mutex<Option<Running>> = Mutex::new(None);

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Listens for hotkeys on controllers from now on, or no longer.
pub fn listen(enabled: bool, on_press: impl Fn(HotkeyAction) + Send + 'static) {
    let mut running = lock(&RUNNING);
    if !enabled {
        *running = None;
        return;
    }
    let running = running.get_or_insert_default();
    if running.controllers.is_some() {
        return;
    }
    let shown = Arc::clone(&running.problem);
    let show = move |problem: Option<String>| {
        if let Some(problem) = &problem {
            eprintln!("Controllers: {}", problem);
        }
        *lock(&shown) = problem;
    };
    match Controllers::start(hotkeys::Hotkeys::default(), false, on_press, show) {
        Ok(controllers) => running.controllers = Some(controllers),
        Err(e) => {
            eprintln!("Controllers: {}", e);
            *lock(&running.problem) = Some(e);
        }
    }
}

/// Why controllers do not work, if they should.
pub fn problem() -> Option<String> {
    lock(&RUNNING).as_ref().and_then(|running| lock(&running.problem).clone())
}

#[cfg(test)]
mod tests_support {
    use super::{Button, Input};

    pub(super) fn press(button: Button) -> Input {
        Input { button, pressed: true, by_stick: false }
    }

    pub(super) fn release(button: Button) -> Input {
        Input { button, pressed: false, by_stick: false }
    }
}
