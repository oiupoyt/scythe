//! Settings > Hotkeys.

use super::*;

impl ScytheOverlayApp {
    pub(super) fn hotkeys_page(&mut self, ui: &mut egui::Ui) {
        // The window has room for these; the new overlay lists them all.
        for action in HotkeyAction::ALL.into_iter().take(8) {
            let listening = self.listening_keybind == Some(action);
            let note = listening.then_some("Esc cancels");
            let keys = action.hotkey(&mut self.draft).clone();
            setting_row(ui, action.label(), note, |ui| {
                if hotkey_button(ui, action.label(), &keys, listening) {
                    self.listening_keybind = (!listening).then_some(action);
                }
            });
        }
        setting_row(ui, "All hotkeys", None, |ui| {
            if squared_button(ui, "Reset hotkeys", false, self.accent_color()) {
                reset_hotkeys(&mut self.draft);
            }
        });
    }
}
