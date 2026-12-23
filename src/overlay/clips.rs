//! The clips window: listing, playing, trimming and deleting recordings.

use super::*;

pub(crate) fn probe_duration_sec(path: &std::path::Path) -> f32 {
    let mut cmd = std::process::Command::new("ffprobe");
    cmd.args([
        "-v", "error",
        "-show_entries", "format=duration",
        "-of", "default=noprint_wrappers=1:nokey=1",
    ])
    .arg(path);
    crate::platform::no_window(&mut cmd);
    let out = cmd.output();
    if let Ok(out) = out {
        let text = String::from_utf8_lossy(&out.stdout);
        if let Ok(val) = text.trim().parse::<f32>() {
            return val;
        }
    }
    0.0
}

pub(crate) fn trim_clip(
    input_path: &std::path::Path,
    start_sec: f32,
    end_sec: f32,
) -> Result<PathBuf, String> {
    let stem = input_path.file_stem().unwrap_or_default().to_string_lossy();
    let ext = input_path.extension().unwrap_or_default().to_string_lossy();
    let parent = input_path.parent().unwrap_or_else(|| std::path::Path::new("."));
    let mut out_path = parent.join(format!("{}_trimmed.{}", stem, ext));
    let mut counter = 1;
    while out_path.exists() {
        out_path = parent.join(format!("{}_trimmed_{}.{}", stem, counter, ext));
        counter += 1;
    }

    let mut cmd = std::process::Command::new("ffmpeg");
    cmd.args([
        "-y",
        "-ss", &format!("{:.2}", start_sec),
        "-to", &format!("{:.2}", end_sec),
        "-i",
    ])
    .arg(input_path)
    .args([
        "-c", "copy",
        "-avoid_negative_ts", "make_zero",
    ])
    .arg(&out_path);
    crate::platform::no_window(&mut cmd);

    let res = cmd.output().map_err(|e| format!("Failed to spawn ffmpeg: {}", e))?;
    if res.status.success() {
        Ok(out_path)
    } else {
        let err_str = String::from_utf8_lossy(&res.stderr);
        Err(format!("FFmpeg trim failed: {}", err_str.lines().last().unwrap_or("Unknown error")))
    }
}

pub(crate) fn play_clip(path: &std::path::Path) {
    let p = path.to_path_buf();
    std::thread::spawn(move || {
        #[cfg(target_os = "windows")]
        {
            use windows::core::HSTRING;
            use windows::Win32::UI::Shell::ShellExecuteW;
            use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

            let path_str = p.to_string_lossy().to_string();
            unsafe {
                let _ = ShellExecuteW(
                    None,
                    windows::core::w!("open"),
                    &HSTRING::from(&path_str),
                    None,
                    None,
                    SW_SHOWNORMAL,
                );
            }
        }
        #[cfg(not(target_os = "windows"))]
        {
            if std::process::Command::new("mpv").arg(&p).spawn().is_err()
                && std::process::Command::new("vlc").arg(&p).spawn().is_err()
            {
                let _ = std::process::Command::new("xdg-open").arg(&p).spawn();
            }
        }
    });
}

#[derive(Debug, Clone)]
pub struct VideoClipInfo {
    pub filename: String,
    pub path: PathBuf,
    pub size_bytes: u64,
    pub modified: SystemTime,
    pub is_replay: bool,
}

pub(crate) fn scan_recordings(dir_str: &str) -> Vec<VideoClipInfo> {
    let dir = ScytheConfig::expand_tilde(dir_str);
    let mut clips = Vec::new();
    if let Ok(entries) = std::fs::read_dir(&dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_file()
                && let Some(ext) = path.extension() {
                    let ext_str = ext.to_string_lossy().to_lowercase();
                    if ext_str == "mp4" || ext_str == "mkv" {
                        let filename = path.file_name().unwrap_or_default().to_string_lossy().to_string();
                        let is_replay = filename.to_lowercase().starts_with("replay");
                        let size_bytes = entry.metadata().map(|m| m.len()).unwrap_or(0);
                        let modified = entry.metadata().and_then(|m| m.modified()).unwrap_or(SystemTime::UNIX_EPOCH);
                        clips.push(VideoClipInfo {
                            filename,
                            path,
                            size_bytes,
                            modified,
                            is_replay,
                        });
                    }
            }
        }
    }
    clips.sort_by_key(|b| std::cmp::Reverse(b.modified));
    clips
}

impl ScytheOverlayApp {
    pub(crate) fn render_gallery_view(&mut self, _ctx: &egui::Context, ui: &mut egui::Ui) {
        let accent = self.accent_color();
        let modal = modal_rect_for(Vec2::new(ui.available_width(), ui.available_height()));
        self.panel_rect = modal;

        let painter = ui.painter();
        draw_window_shadow(painter, modal, 1.0);
        painter.rect_filled(modal, CornerRadius::ZERO, theme::WINDOW);
        painter.rect_stroke(modal, CornerRadius::ZERO, Stroke::new(1.0_f32, theme::WINDOW_STROKE), egui::StrokeKind::Inside);

        let inner = modal.shrink2(egui::vec2(20.0, 16.0));
        let header = egui::Rect::from_min_size(inner.min, egui::vec2(inner.width(), 30.0));
        ui.allocate_new_ui(egui::UiBuilder::new().max_rect(header), |ui| {
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("Clips").size(15.0).strong().color(Color32::WHITE));
                ui.add_space(8.0);
                ui.label(
                    egui::RichText::new(format!("{} in {}", self.clips.len(), folder_label(&self.output_dir)))
                        .size(11.5)
                        .color(theme::TEXT_FAINT),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if squared_button(ui, "Refresh", false, accent) {
                        self.refresh_clips();
                    }
                    ui.add_space(4.0);
                    if squared_button(ui, "Open folder", false, accent) {
                        open_folder(&ScytheConfig::expand_tilde(&self.output_dir));
                    }
                });
            });
        });

        // What the last trim or delete did.
        let mut body_top = header.bottom() + 10.0;
        if let Some((msg, at)) = &self.trim_status_msg
            && at.elapsed() < Duration::from_secs(4) {
                let line = egui::Rect::from_min_size(egui::pos2(inner.left(), body_top), egui::vec2(inner.width(), 28.0));
                let painter = ui.painter();
                painter.rect_filled(line, CornerRadius::ZERO, theme::ROW);
                painter.rect_filled(egui::Rect::from_min_size(line.min, egui::vec2(3.0, line.height())), CornerRadius::ZERO, accent);
                painter.text(
                    egui::pos2(line.left() + 12.0, line.center().y),
                    egui::Align2::LEFT_CENTER,
                    msg,
                    FontId::proportional(12.0),
                    Color32::WHITE,
                );
                body_top = line.bottom() + 10.0;
                ui.ctx().request_repaint_after(Duration::from_millis(500));
        }

        let list_w = (inner.width() * 0.38).clamp(260.0, 360.0);
        let list_rect = egui::Rect::from_min_max(egui::pos2(inner.left(), body_top), egui::pos2(inner.left() + list_w, inner.bottom()));
        let detail_rect = egui::Rect::from_min_max(egui::pos2(list_rect.right() + 16.0, body_top), inner.max);

        // Left: every clip in the folder, newest first.
        let mut clicked_clip: Option<usize> = None;
        ui.allocate_new_ui(egui::UiBuilder::new().max_rect(list_rect), |ui| {
            if self.clips.is_empty() {
                ui.add_space(8.0);
                ui.label(egui::RichText::new("No clips yet").size(13.0).strong().color(theme::TEXT_DIM));
                ui.add_space(4.0);
                ui.label(
                    egui::RichText::new(format!(
                        "Save a replay with {} or start a recording with {}.",
                        self.config.save_hotkey, self.config.record_hotkey
                    ))
                    .size(11.5)
                    .color(theme::TEXT_FAINT),
                );
                return;
            }
            let replay_tag = readable_accent(accent);
            let record_tag = readable_accent(theme::RECORD);
            let now = SystemTime::now();
            egui::ScrollArea::vertical()
                .id_salt("gallery_clips_scroll")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    for (idx, clip) in self.clips.iter().enumerate() {
                        let (row, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 46.0), egui::Sense::click());
                        let selected = self.selected_clip_idx == Some(idx);
                        let painter = ui.painter();
                        let fill = if selected {
                            Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 40)
                        } else if resp.hovered() {
                            theme::ROW_HOVER
                        } else {
                            theme::ROW
                        };
                        painter.rect_filled(row, CornerRadius::ZERO, fill);
                        if selected {
                            painter.rect_filled(egui::Rect::from_min_size(row.min, egui::vec2(3.0, row.height())), CornerRadius::ZERO, accent);
                        }
                        let (tag, tag_colour) = if clip.is_replay { ("REPLAY", replay_tag) } else { ("RECORDING", record_tag) };
                        painter.text(
                            egui::pos2(row.left() + 12.0, row.top() + 14.0),
                            egui::Align2::LEFT_CENTER,
                            tag,
                            FontId::proportional(10.0),
                            tag_colour,
                        );
                        painter.text(
                            egui::pos2(row.right() - 10.0, row.top() + 14.0),
                            egui::Align2::RIGHT_CENTER,
                            format!("{}   {}", clip_size_label(clip.size_bytes), clip_age_label(clip.modified, now)),
                            FontId::proportional(10.5),
                            theme::TEXT_FAINT,
                        );
                        painter.text(
                            egui::pos2(row.left() + 12.0, row.bottom() - 14.0),
                            egui::Align2::LEFT_CENTER,
                            &clip.filename,
                            FontId::proportional(12.0),
                            Color32::WHITE,
                        );
                        if resp.clicked() {
                            clicked_clip = Some(idx);
                        }
                        ui.add_space(4.0);
                    }
                });
        });
        if let Some(idx) = clicked_clip {
            self.selected_clip_idx = Some(idx);
            self.delete_armed = false;
            let dur = probe_duration_sec(&self.clips[idx].path);
            self.clip_duration_sec = dur;
            self.trim_start_sec = 0.0;
            self.trim_end_sec = if dur > 0.0 { dur } else { 30.0 };
        }

        // Right: the selected clip.
        let selected = self.selected_clip_idx.and_then(|i| self.clips.get(i).cloned());
        ui.allocate_new_ui(egui::UiBuilder::new().max_rect(detail_rect), |ui| {
            ui.set_width(detail_rect.width());
            let Some(clip) = selected else {
                render_section_card(ui, "", |ui| {
                    ui.add_space(28.0);
                    ui.vertical_centered(|ui| {
                        ui.label(egui::RichText::new("Select a clip").size(13.0).strong().color(theme::TEXT_DIM));
                        ui.add_space(4.0);
                        ui.label(egui::RichText::new("Play it, trim it or delete it.").size(11.5).color(theme::TEXT_FAINT));
                    });
                    ui.add_space(28.0);
                });
                return;
            };

            render_section_card(ui, &clip.filename, |ui| {
                let mut facts = clip_size_label(clip.size_bytes);
                if self.clip_duration_sec > 0.0 {
                    facts = format!("{}   {}", clock_label(self.clip_duration_sec), facts);
                }
                ui.label(egui::RichText::new(facts).size(11.5).color(theme::TEXT_DIM));
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if squared_button_sized(ui, "Play", true, accent, Some(egui::vec2(84.0, 28.0))) {
                        play_clip(&clip.path);
                    }
                    if squared_button_sized(ui, "Show in folder", false, accent, Some(egui::vec2(120.0, 28.0))) {
                        open_folder(&clip.path);
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        // Deleting takes two presses of the same button.
                        let red = readable_accent(theme::RECORD);
                        let label = if self.delete_armed { "Delete this clip?" } else { "Delete" };
                        let delete = egui::Button::new(egui::RichText::new(label).size(11.5).strong().color(if self.delete_armed { Color32::WHITE } else { red }))
                            .fill(if self.delete_armed { theme::RECORD } else { Color32::from_rgba_unmultiplied(229, 35, 46, 24) })
                            .stroke(Stroke::new(1.0_f32, theme::RECORD))
                            .corner_radius(CornerRadius::ZERO)
                            .min_size(egui::vec2(if self.delete_armed { 130.0 } else { 84.0 }, 28.0));
                        if ui.add(delete).clicked() {
                            if self.delete_armed {
                                let _ = std::fs::remove_file(&clip.path);
                                self.trim_status_msg = Some((format!("Deleted {}", clip.filename), Instant::now()));
                                self.selected_clip_idx = None;
                                self.delete_armed = false;
                                self.refresh_clips();
                            } else {
                                self.delete_armed = true;
                            }
                        }
                    });
                });
            });

            ui.add_space(10.0);

            render_section_card(ui, "Trim", |ui| {
                let max_dur = if self.clip_duration_sec > 0.0 { self.clip_duration_sec } else { 300.0 };
                // Long enough to place a cut within a clip of several minutes.
                ui.spacing_mut().slider_width = (ui.available_width() - 130.0).max(120.0);
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new("Start").size(11.5).color(theme::TEXT_DIM));
                    let mut start = self.trim_start_sec;
                    if ui.add(egui::Slider::new(&mut start, 0.0..=max_dur).suffix(" s")).changed() {
                        self.trim_start_sec = start.min(self.trim_end_sec);
                    }
                });
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new("End").size(11.5).color(theme::TEXT_DIM));
                    ui.add_space(6.0);
                    let mut end = self.trim_end_sec;
                    if ui.add(egui::Slider::new(&mut end, 0.0..=max_dur).suffix(" s")).changed() {
                        self.trim_end_sec = end.max(self.trim_start_sec);
                    }
                });

                let kept = (self.trim_end_sec - self.trim_start_sec).max(0.0);
                ui.add_space(6.0);
                ui.label(
                    egui::RichText::new(format!(
                        "Keeps {}. Saved as a new file without re-encoding, so cuts land on the nearest second. The original is not changed.",
                        clock_label(kept)
                    ))
                    .size(11.0)
                    .color(theme::TEXT_FAINT),
                );
                ui.add_space(8.0);
                let full_width = ui.available_width();
                let save = egui::Button::new(egui::RichText::new("Save trimmed copy").size(11.5).strong().color(text_on(accent)))
                    .fill(accent)
                    .stroke(Stroke::NONE)
                    .corner_radius(CornerRadius::ZERO);
                if ui.add_sized([full_width, 30.0], save).clicked() {
                    match trim_clip(&clip.path, self.trim_start_sec, self.trim_end_sec) {
                        Ok(out) => {
                            let fname = out.file_name().unwrap_or_default().to_string_lossy().to_string();
                            self.trim_status_msg = Some((format!("Saved {}", fname), Instant::now()));
                            self.refresh_clips();
                        }
                        Err(e) => {
                            self.trim_status_msg = Some((format!("Trim failed: {}", e), Instant::now()));
                        }
                    }
                }
            });
        });
    }
}
