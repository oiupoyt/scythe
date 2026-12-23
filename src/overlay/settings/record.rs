//! Settings > Record.

use super::*;

impl ScytheOverlayApp {
    pub(crate) fn render_tab_record(&mut self, ui: &mut egui::Ui, accent: Color32) {
        self.render_audio_controls(ui, accent);

        ui.add_space(10.0);

        render_section_card(ui, "Video", |ui| {
            ui.horizontal(|ui| {
                field_label(ui, "Video quality:");
                let modes = [("cbr", "Constant bitrate (Recommended)"), ("vbr", "Variable bitrate")];
                choice(ui, &mut self.draft.video_quality_mode, &modes, accent);
            });

            ui.add_space(8.0);
            ui.horizontal(|ui| {
                self.bitrate_setting(ui, 5, accent);
                ui.add_space(16.0);
                self.frame_rate_setting(ui, accent);
                ui.add_space(16.0);
                labelled(ui, "Color range:", |ui| {
                    ui.horizontal(|ui| choice(ui, &mut self.draft.color_range, &[("full", "Full"), ("limited", "Limited")], accent));
                });
            });

            ui.add_space(8.0);
            toggle_row(ui, &mut self.draft.show_cursor, "Record cursor", accent);
        });

        ui.add_space(10.0);

        render_section_card(ui, "File info", |ui| {
            self.folder_setting(ui, "Directory to save recordings:", FolderTarget::Recording, accent);
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                field_label(ui, "Output:");
                ui.label(egui::RichText::new(self.output_label()).size(11.5).color(theme::TEXT_FAINT));
            });
        });
    }
}
