//! The overlay: a transparent full-screen window drawn over the desktop,
//! and the notifications Scythe shows.

use crate::config::ScytheConfig;
use crate::ipc::{self, Command, DaemonStatus};
use eframe::egui;
use egui::{Color32, CornerRadius, FontId, Margin, Stroke, Vec2};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant, SystemTime};

mod app;
mod clips;
mod effects;
mod hud;
mod icons;
mod keybind;
mod labels;
mod notify;
mod platform;
mod settings;
mod theme;
mod update_popup;
mod widgets;

#[cfg(test)]
mod tests;

use app::*;
use clips::*;
use effects::*;
use hud::*;
use icons::*;
use keybind::*;
use labels::*;
use notify::*;
use platform::*;
use settings::*;
use theme::*;
#[cfg(test)]
use update_popup::*;
use widgets::*;

pub use crate::ipc::ToastIcon;
pub use app::run_egui_overlay;
pub(crate) use labels::folder_label;
pub use notify::{run_egui_toast, show_shadowplay_toast};
