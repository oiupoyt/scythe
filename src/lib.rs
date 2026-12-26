#![allow(clippy::chunks_exact_to_as_chunks)]

pub mod autostart;
pub mod capture;
pub mod cli;
pub mod client;
#[cfg(target_os = "linux")]
pub mod controller;
pub mod encoder;
pub mod ring;
pub mod muxer;
pub mod hotkey;
#[cfg(target_os = "linux")]
pub mod hotkey_binding;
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
