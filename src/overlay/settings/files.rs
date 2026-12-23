//! Settings > Files.

use super::*;

impl ScytheOverlayApp {
    pub(super) fn files_page(&mut self, ui: &mut egui::Ui) {
        self.folder_setting(ui, "Recordings and replays", FolderTarget::Recording);
        let codecs = format!(
            "MP4, {} video, {} audio",
            video_codec_label(&self.draft.video_codec),
            if self.draft.audio_codec == "aac" { "AAC" } else { "Opus" }
        );
        setting_row(ui, "Saved as", None, |ui| row_value(ui, &codecs));

        self.folder_setting(ui, "Screenshots", FolderTarget::Screenshot);
        choice_row(ui, "Screenshot format", None, &mut self.draft.screenshot_format, &[("png", "PNG"), ("jpg", "JPEG")]);
        let sizes = [("native", "Native"), ("720p", "720p"), ("1080p", "1080p"), ("1440p", "1440p"), ("2160p", "4K")];
        choice_row(ui, "Screenshot size", None, &mut self.draft.screenshot_resolution, &sizes);
        switch_row(ui, "Cursor in screenshots", None, &mut self.draft.screenshot_cursor);
    }

    /// A folder: type a path, browse for one, or open it.
    fn folder_setting(&mut self, ui: &mut egui::Ui, name: &str, target: FolderTarget) {
        let accent = self.accent_color();
        let folder = target.setting(&mut self.draft);
        let (mut browse, mut open) = (false, false);
        setting_row(ui, name, None, |ui| {
            open = squared_button(ui, "Open", false, accent);
            browse = squared_button(ui, "Browse", false, accent);
            text_field(ui, folder, ui.available_width(), false);
        });
        if browse {
            let current = folder.clone();
            self.folder_dialog_open = true;
            self.effects.run(Effect::PickFolder { current, target });
        }
        if open {
            let path = ScytheConfig::expand_tilde(target.setting(&mut self.draft));
            self.effects.run(Effect::OpenFolder(path));
        }
    }
}
