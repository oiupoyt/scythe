#![allow(clippy::chunks_exact_to_as_chunks)]

pub mod autostart;
pub mod capture;
pub mod cli;
pub mod client;
pub mod encoder;
pub mod ring;
pub mod muxer;
pub mod hotkey;
pub mod hotkey_loop;
pub mod ipc;
pub mod overlay;
pub mod config;
pub mod hyprland_binds;
pub mod updater;
pub mod daemon;
pub mod pidfile;
pub mod platform;
pub mod screenshot;
#[cfg(target_os = "linux")]
pub mod session;

/// Microseconds of the monotonic clock, for the trace.
pub fn trace(what: std::fmt::Arguments) {
    let mut now = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut now) };
    eprintln!("TRACE {} {}", now.tv_sec * 1_000_000 + now.tv_nsec / 1000, what);
}
