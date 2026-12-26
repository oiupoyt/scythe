//! The windows the overlay is drawn in. They only exist while there is
//! something to see; the GPU context and everything loaded into it stay.

mod canvas;
mod gpu;
mod keys;
mod wayland;
mod x11;

use super::{Overlay, Wake};
use smithay_client_toolkit::reexports::calloop::channel::Channel;

/// The two things that can be on screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Part {
    /// Covers the screen and takes all input.
    Main,
    /// A notification in the corner. Input goes through it.
    Toast,
}

/// The window systems the overlay can show itself on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Backend {
    Wayland,
    X11,
}

/// Runs the overlay until it is told to quit.
pub(super) fn run(overlay: Overlay, wakes: Channel<Wake>) -> Result<(), String> {
    let forced = std::env::var("SCYTHE_OVERLAY").ok();
    match choose(forced.as_deref(), wayland_has_layer_shell, x11::available)? {
        Backend::Wayland => wayland::run(overlay, wakes),
        Backend::X11 => x11::run(overlay, wakes),
    }
}

/// Picks by what the session offers. `forced` is SCYTHE_OVERLAY, for tests
/// and for working around a compositor that offers something broken.
fn choose(forced: Option<&str>, layer_shell: impl FnOnce() -> bool, x11: impl FnOnce() -> bool) -> Result<Backend, String> {
    match forced.map(str::trim).filter(|name| !name.is_empty()) {
        Some("wayland") => Ok(Backend::Wayland),
        Some("x11") => Ok(Backend::X11),
        Some(other) => Err(format!("SCYTHE_OVERLAY is {:?}; it can be wayland or x11", other)),
        None if layer_shell() => Ok(Backend::Wayland),
        None if x11() => Ok(Backend::X11),
        None => Err("the overlay needs a Wayland compositor with layer shell, or an X server".to_string()),
    }
}

/// Whether a Wayland compositor is there and offers layer surfaces. One
/// round trip on a connection of its own.
fn wayland_has_layer_shell() -> bool {
    use smithay_client_toolkit::reexports::client::globals::{GlobalListContents, registry_queue_init};
    use smithay_client_toolkit::reexports::client::protocol::wl_registry;
    use smithay_client_toolkit::reexports::client::{Connection, Dispatch, QueueHandle};

    struct Probe;
    impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for Probe {
        fn event(
            _: &mut Self,
            _: &wl_registry::WlRegistry,
            _: wl_registry::Event,
            _: &GlobalListContents,
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }

    // Loaded at run time. An X11 desktop may have neither.
    if crate::platform::library(c"libxkbcommon.so.0").is_err() || !wayland_egl::is_available() {
        return false;
    }
    let Ok(connection) = Connection::connect_to_env() else { return false };
    let Ok((globals, _)) = registry_queue_init::<Probe>(&connection) else { return false };
    globals.contents().with_list(|list| list.iter().any(|global| global.interface == "zwlr_layer_shell_v1"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn never() -> bool {
        panic!("probed although the choice was made already")
    }

    #[test]
    fn test_layer_shell_wins_and_x11_is_the_fallback() {
        assert_eq!(choose(None, || true, never), Ok(Backend::Wayland));
        assert_eq!(choose(None, || false, || true), Ok(Backend::X11), "GNOME: Wayland without layer shell, X11 through XWayland");
        assert!(choose(None, || false, || false).is_err(), "nothing to show the overlay on");
    }

    #[test]
    fn test_a_forced_backend_is_not_probed_for() {
        assert_eq!(choose(Some("x11"), never, never), Ok(Backend::X11));
        assert_eq!(choose(Some("wayland"), never, never), Ok(Backend::Wayland));
        assert_eq!(choose(Some(" "), || false, || true), Ok(Backend::X11), "blank is not set");
        assert!(choose(Some("mir"), never, never).is_err(), "an unknown name must say so, not guess");
    }
}
