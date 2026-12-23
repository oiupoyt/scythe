//! Turning a key press into a hotkey.

use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeybindAction {
    Menu,
    SaveReplay,
    ToggleRecord,
    PauseRecord,
    Screenshot,
    ToggleCursor,
    MuteMic,
    MuteSystem,
}

pub(crate) fn format_egui_key(key: egui::Key) -> Option<String> {
    match key {
        egui::Key::Escape => None,
        egui::Key::Space => Some("Space".to_string()),
        egui::Key::Tab => Some("Tab".to_string()),
        egui::Key::Enter => Some("Return".to_string()),
        egui::Key::Backspace => Some("BackSpace".to_string()),
        egui::Key::Insert => Some("Insert".to_string()),
        egui::Key::Delete => Some("Delete".to_string()),
        egui::Key::Home => Some("Home".to_string()),
        egui::Key::End => Some("End".to_string()),
        egui::Key::PageUp => Some("Page_Up".to_string()),
        egui::Key::PageDown => Some("Page_Down".to_string()),
        _ => {
            let name = format!("{:?}", key);
            if name.starts_with("Num") && name.len() > 3 {
                Some(name[3..].to_string())
            } else {
                Some(name)
            }
        }
    }
}

/// Outcome of one key press while a hotkey is being captured.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum KeybindCapture {
    Bound(String),
    NeedsModifier,
    Cancel,
}

/// Turns a key press into a hotkey string.
///
/// Ordinary keys need at least one of Ctrl, Alt or Shift: a bare letter or
/// digit bound globally would swallow that key for typing everywhere.
/// Function keys may be bound on their own. Super is not offered because
/// egui on Linux and Windows reports `command` equal to `ctrl`, so it
/// cannot be told apart from Ctrl.
pub(crate) fn capture_keybind(key: egui::Key, modifiers: egui::Modifiers) -> KeybindCapture {
    if key == egui::Key::Escape {
        return KeybindCapture::Cancel;
    }
    let Some(key_name) = format_egui_key(key) else {
        return KeybindCapture::NeedsModifier;
    };
    let is_function_key = key_name.len() >= 2
        && key_name.starts_with('F')
        && key_name[1..].chars().all(|c| c.is_ascii_digit());
    if !(modifiers.ctrl || modifiers.alt || modifiers.shift || is_function_key) {
        return KeybindCapture::NeedsModifier;
    }
    let mut parts: Vec<&str> = Vec::new();
    if modifiers.ctrl { parts.push("Ctrl"); }
    if modifiers.alt { parts.push("Alt"); }
    if modifiers.shift { parts.push("Shift"); }
    parts.push(&key_name);
    KeybindCapture::Bound(parts.join("+"))
}
