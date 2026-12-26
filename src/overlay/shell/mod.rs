//! The windows the overlay is drawn in. They only exist while there is
//! something to see; the GPU context and everything loaded into it stay.

mod canvas;
mod gpu;
mod keys;
mod wayland;

use super::Overlay;
use smithay_client_toolkit::reexports::calloop::channel::Channel;
use std::time::Instant;

/// What other threads tell the overlay.
pub(super) enum Wake {
    Message(crate::ipc::OverlayMessage, Instant),
}

/// The two things that can be on screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Part {
    /// Covers the screen and takes all input.
    Main,
    /// A notification in the corner. Input goes through it.
    Toast,
}

/// Runs the overlay until it is told to quit.
pub(super) fn run(overlay: Overlay, wakes: Channel<Wake>) -> Result<(), String> {
    wayland::run(overlay, wakes)
}
