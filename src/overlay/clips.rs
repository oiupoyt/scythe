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
        "-v", "error",
        "-nostdin",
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
    pub(crate) fn render_gallery_view(&mut self, ui: &mut egui::Ui) {
        let accent = self.accent_color();
        let ctx = ui.ctx().clone();
        let s = scale(&ctx);
        let size = |at_1080p: f32| text_size(&ctx, at_1080p);
        let modal = window_rect_for(ctx.screen_rect().size());
        self.panel_rect = modal;

        let painter = ui.painter();
        draw_window_shadow(painter, modal, 1.0);
        painter.rect_filled(modal, CornerRadius::ZERO, theme::WINDOW);

        let inner = modal.shrink2(egui::vec2(32.0 * s, 24.0 * s));
        let header = egui::Rect::from_min_size(inner.min, egui::vec2(inner.width(), 38.0 * s));
        ui.allocate_new_ui(egui::UiBuilder::new().max_rect(header), |ui| {
            button_line(ui, |ui| {
                ui.label(egui::RichText::new("Clips").size(22.0 * s).strong().color(theme::TEXT));
                ui.add_space(8.0);
                ui.label(
                    egui::RichText::new(format!("{} in {}", self.clips.len(), folder_label(&self.config.output_directory)))
                        .size(size(15.0))
                        .color(theme::TEXT_DIM),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if squared_button(ui, "Refresh", false, accent) {
                        self.list_clips();
                    }
                    ui.add_space(4.0);
                    if squared_button(ui, "Open folder", false, accent) {
                        self.effects.run(Effect::OpenFolder(ScytheConfig::expand_tilde(&self.config.output_directory)));
                    }
                });
            });
        });

        // What the last trim or delete did.
        let mut body_top = header.bottom() + 16.0 * s;
        if let Some((msg, at)) = &self.clips_notice
            && at.elapsed() < Duration::from_secs(4) {
                let line = egui::Rect::from_min_size(egui::pos2(inner.left(), body_top), egui::vec2(inner.width(), 40.0 * s));
                let painter = ui.painter();
                painter.rect_filled(line, CornerRadius::ZERO, theme::ROW);
                painter.rect_filled(egui::Rect::from_min_size(line.min, egui::vec2(3.0, line.height())), CornerRadius::ZERO, accent);
                painter.text(
                    egui::pos2(line.left() + 12.0, line.center().y),
                    egui::Align2::LEFT_CENTER,
                    msg,
                    FontId::proportional(size(15.0)),
                    theme::TEXT,
                );
                body_top = line.bottom() + 12.0 * s;
                ui.ctx().request_repaint_after(Duration::from_millis(500));
        }

        let list_w = (inner.width() * 0.44).floor();
        let list_rect = egui::Rect::from_min_max(egui::pos2(inner.left(), body_top), egui::pos2(inner.left() + list_w, inner.bottom()));
        let detail_rect = egui::Rect::from_min_max(egui::pos2(list_rect.right() + 20.0 * s, body_top), inner.max);

        // Left: every clip in the folder, newest first.
        let mut clicked_clip: Option<PathBuf> = None;
        ui.allocate_new_ui(egui::UiBuilder::new().max_rect(list_rect), |ui| {
            if self.clips.is_empty() {
                ui.add_space(8.0);
                ui.label(egui::RichText::new("No clips yet").size(size(17.0)).strong().color(theme::TEXT_DIM));
                ui.add_space(4.0);
                ui.label(
                    egui::RichText::new(format!(
                        "Save a replay with {} or start a recording with {}.",
                        self.config.save_hotkey, self.config.record_hotkey
                    ))
                    .size(size(15.0))
                    .color(theme::TEXT_DIM),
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
                    for clip in &self.clips {
                        let (row, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), (60.0 * s).round()), egui::Sense::click());
                        resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::SelectableLabel, true, &clip.filename));
                        let selected = self.selected_clip.as_ref() == Some(&clip.path);
                        let painter = ui.painter();
                        let fill = if selected {
                            tinted(accent)
                        } else if is_highlighted(&resp) {
                            theme::RAISED
                        } else {
                            theme::ROW
                        };
                        painter.rect_filled(row, CornerRadius::ZERO, fill);
                        if selected {
                            painter.rect_filled(egui::Rect::from_min_size(row.min, egui::vec2(3.0, row.height())), CornerRadius::ZERO, accent);
                        }
                        let (tag, tag_colour) = if clip.is_replay { ("Replay", replay_tag) } else { ("Recording", record_tag) };
                        painter.text(
                            egui::pos2(row.left() + 16.0 * s, row.top() + 19.0 * s),
                            egui::Align2::LEFT_CENTER,
                            tag,
                            FontId::proportional(size(13.0)),
                            tag_colour,
                        );
                        painter.text(
                            egui::pos2(row.right() - 14.0 * s, row.top() + 19.0 * s),
                            egui::Align2::RIGHT_CENTER,
                            format!("{}   {}", clip_size_label(clip.size_bytes), clip_age_label(clip.modified, now)),
                            FontId::proportional(size(13.0)),
                            theme::TEXT_DIM,
                        );
                        painter.text(
                            egui::pos2(row.left() + 16.0 * s, row.bottom() - 19.0 * s),
                            egui::Align2::LEFT_CENTER,
                            &clip.filename,
                            FontId::proportional(size(15.0)),
                            theme::TEXT,
                        );
                        if resp.clicked() {
                            clicked_clip = Some(clip.path.clone());
                        }
                        ui.add_space(4.0);
                    }
                });
        });
        if let Some(path) = clicked_clip {
            self.delete_armed = false;
            // Until ffprobe answers, the trimmer offers the first 30 s.
            self.clip_duration_sec = 0.0;
            self.trim_start_sec = 0.0;
            self.trim_end_sec = 30.0;
            self.selected_clip = Some(path.clone());
            self.effects.run(Effect::ProbeClip(path));
        }

        // Right: the selected clip.
        let selected = self.clips.iter().find(|clip| self.selected_clip.as_ref() == Some(&clip.path)).cloned();
        ui.allocate_new_ui(egui::UiBuilder::new().max_rect(detail_rect), |ui| {
            ui.set_width(detail_rect.width());
            let Some(clip) = selected else {
                render_section_card(ui, "", |ui| {
                    ui.add_space(28.0);
                    ui.vertical_centered(|ui| {
                        ui.label(egui::RichText::new("Select a clip").size(size(17.0)).strong().color(theme::TEXT_DIM));
                        ui.add_space(4.0);
                        ui.label(egui::RichText::new("Play it, trim it or delete it.").size(size(15.0)).color(theme::TEXT_DIM));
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
                ui.label(egui::RichText::new(facts).size(size(15.0)).color(theme::TEXT_DIM));
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if squared_button_sized(ui, "Play", true, accent, 100.0) {
                        self.effects.run(Effect::PlayClip(clip.path.clone()));
                    }
                    if squared_button_sized(ui, "Show in folder", false, accent, 0.0) {
                        self.effects.run(Effect::OpenFolder(clip.path.clone()));
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        // Deleting takes two presses of the same button.
                        let (label, fill, text) = if self.delete_armed {
                            ("Delete this clip?", theme::RECORD, text_on(theme::RECORD))
                        } else {
                            ("Delete", theme::BUTTON, readable_accent(theme::RECORD))
                        };
                        if filled_button(ui, label, fill, text, theme::RECORD, 0.0) {
                            if self.delete_armed {
                                self.effects.run(Effect::DeleteClip(clip.path.clone()));
                                self.selected_clip = None;
                                self.delete_armed = false;
                            } else {
                                self.delete_armed = true;
                            }
                        }
                    });
                });
            });

            ui.add_space(12.0 * s);

            render_section_card(ui, "Trim", |ui| {
                let max_dur = if self.clip_duration_sec > 0.0 { self.clip_duration_sec } else { 300.0 };
                // Long enough to place a cut within a clip of several minutes.
                ui.spacing_mut().slider_width = (ui.available_width() - 130.0 * s).max(120.0);
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new("Start").size(size(15.0)).color(theme::TEXT_DIM));
                    let mut start = self.trim_start_sec;
                    if ui.add(egui::Slider::new(&mut start, 0.0..=max_dur).suffix(" s")).changed() {
                        self.trim_start_sec = start.min(self.trim_end_sec);
                    }
                });
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new("End").size(size(15.0)).color(theme::TEXT_DIM));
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
                    .size(size(13.5))
                    .color(theme::TEXT_DIM),
                );
                ui.add_space(8.0);
                let label = if self.trimming { "Saving..." } else { "Save trimmed copy" };
                let full_width = ui.available_width() / s;
                if squared_button_sized(ui, label, true, accent, full_width) && !self.trimming {
                    self.trimming = true;
                    self.effects.run(Effect::TrimClip {
                        path: clip.path.clone(),
                        start: self.trim_start_sec,
                        end: self.trim_end_sec,
                    });
                }
            });
        });
    }
}
