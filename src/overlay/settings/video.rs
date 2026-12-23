//! Settings > Video. Recordings, replays and livestreams share these.

use super::*;

/// The encoders run at these rates.
const FRAME_RATE: NumberField =
    NumberField { name: "frame rate", unit: "FPS", min: crate::config::MIN_FPS, max: crate::config::MAX_FPS, step: 5 };
const BITRATE: NumberField = NumberField { name: "bitrate", unit: "Mbps", min: 2, max: 150, step: 5 };

/// The bitrate setting in Mbps. Recordings and the replay share it.
pub(super) fn bitrate_mbps(config: &ScytheConfig) -> u32 {
    (config.record_bitrate_kbps / 1000).max(1)
}

/// What video of this length and bitrate takes, in memory or on disk.
pub(crate) fn video_size_mb(seconds: u32, mbps: u32) -> f64 {
    seconds as f64 * mbps as f64 * 1000.0 / 8192.0
}

impl ScytheOverlayApp {
    pub(super) fn video_page(&mut self, ui: &mut egui::Ui) {
        let draft = &mut self.draft;
        setting_row(ui, "Frame rate", None, |ui| FRAME_RATE.show(ui, &mut draft.fps));

        let before = bitrate_mbps(draft);
        let mut mbps = before;
        let note = format!("One minute takes about {:.0} MB", video_size_mb(60, mbps));
        setting_row(ui, "Bitrate", Some(&note), |ui| BITRATE.show(ui, &mut mbps));
        if mbps != before {
            draft.record_bitrate_kbps = mbps * 1000;
            draft.replay_bitrate_kbps = mbps * 1000;
        }

        choice_row(ui, "Bitrate mode", None, &mut draft.video_quality_mode, &[("cbr", "Constant"), ("vbr", "Variable")]);
        choice_row(ui, "Codec", None, &mut draft.video_codec, &[("h264", "H.264"), ("hevc", "HEVC"), ("av1", "AV1")]);
        choice_row(ui, "Color range", None, &mut draft.color_range, &[("full", "Full"), ("limited", "Limited")]);
        switch_row(ui, "Show the cursor", None, &mut draft.show_cursor);
        switch_row(ui, "Low-power encoding", Some("If the GPU has an encoder for it"), &mut draft.record_low_power);
    }
}
