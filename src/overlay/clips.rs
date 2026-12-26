//! The clips page: what was recorded, to play, cut and delete.

use super::controls::*;
use super::home::clock;
use super::look::*;
use super::{Job, Overlay};
use egui::{Align2, Rect, Stroke, Ui, pos2, vec2};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::SystemTime;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Clip {
    pub(super) path: PathBuf,
    pub(super) bytes: u64,
    pub(super) modified: SystemTime,
}

impl Clip {
    fn name(&self) -> String {
        file_name(&self.path)
    }
}

/// The clip being looked at.
pub(super) struct Selected {
    pub(super) path: PathBuf,
    /// Unknown until ffprobe has answered.
    pub(super) seconds: Option<f32>,
    pub(super) image: Option<egui::ColorImage>,
    pub(super) texture: Option<egui::TextureHandle>,
    pub(super) start: f32,
    pub(super) end: f32,
    /// Delete was pressed once.
    pub(super) deleting: bool,
}

impl Selected {
    pub(super) fn new(path: PathBuf) -> Self {
        Self { path, seconds: None, image: None, texture: None, start: 0.0, end: 0.0, deleting: false }
    }
}

pub(super) fn file_name(path: &Path) -> String {
    path.file_name().unwrap_or_default().to_string_lossy().to_string()
}

/// The videos in a folder, newest first.
pub(super) fn list(folder: &Path) -> Vec<Clip> {
    let videos = ["mp4", "mkv", "webm", "mov"];
    let mut clips: Vec<Clip> = std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            let extension = path.extension()?.to_string_lossy().to_lowercase();
            let about = entry.metadata().ok()?;
            let video = about.is_file() && videos.contains(&extension.as_str()) && !file_name(&path).starts_with('.');
            video.then(|| Clip { path, bytes: about.len(), modified: about.modified().unwrap_or(SystemTime::UNIX_EPOCH) })
        })
        .collect();
    clips.sort_by(|a, b| b.modified.cmp(&a.modified).then_with(|| a.path.cmp(&b.path)));
    clips
}

/// How long a video is.
pub(super) fn length(path: &Path) -> Option<f32> {
    let mut probe = Command::new("ffprobe");
    probe.args(["-v", "error", "-show_entries", "format=duration", "-of", "csv=p=0"]).arg(path).stdin(Stdio::null());
    String::from_utf8_lossy(&probe.output().ok()?.stdout).trim().parse().ok()
}

/// A picture from a video, `at` seconds in.
pub(super) fn still(path: &Path, at: f32) -> Option<egui::ColorImage> {
    let mut grab = Command::new("ffmpeg");
    grab.args(["-v", "error", "-nostdin", "-ss", &format!("{:.2}", at), "-i"]).arg(path);
    grab.args(["-frames:v", "1", "-vf", "scale=640:-2", "-f", "image2pipe", "-c:v", "png", "-"]).stdin(Stdio::null());
    let image = image::load_from_memory(&grab.output().ok()?.stdout).ok()?.to_rgba8();
    Some(egui::ColorImage::from_rgba_unmultiplied([image.width() as usize, image.height() as usize], image.as_raw()))
}

/// Where a cut copy goes, without overwriting anything.
fn copy_name(path: &Path) -> PathBuf {
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    let extension = path.extension().unwrap_or_default().to_string_lossy();
    let name = |n: u32| if n == 1 { format!("{}_cut.{}", stem, extension) } else { format!("{}_cut{}.{}", stem, n, extension) };
    (1..).map(|n| path.with_file_name(name(n))).find(|copy| !copy.exists()).unwrap_or_default()
}

/// Copies a part of a video, without encoding it again.
pub(super) fn cut(path: &Path, start: f32, end: f32) -> Result<PathBuf, String> {
    let copy = copy_name(path);
    let mut cut = Command::new("ffmpeg");
    cut.args(["-v", "error", "-nostdin", "-n", "-ss", &format!("{:.2}", start), "-to", &format!("{:.2}", end), "-i"]).arg(path);
    cut.args(["-map", "0", "-c", "copy", "-avoid_negative_ts", "make_zero"]).arg(&copy);
    let output = cut.output().map_err(|e| format!("cannot run ffmpeg: {}", e))?;
    if output.status.success() {
        return Ok(copy);
    }
    let _ = std::fs::remove_file(&copy);
    Err(String::from_utf8_lossy(&output.stderr).lines().last().unwrap_or("ffmpeg gave up").to_string())
}

fn size(bytes: u64) -> String {
    let megabytes = bytes as f64 / 1_048_576.0;
    if megabytes >= 1024.0 { format!("{:.1} GB", megabytes / 1024.0) } else { format!("{:.0} MB", megabytes.max(1.0)) }
}

fn age(modified: SystemTime, now: SystemTime) -> String {
    match now.duration_since(modified).map_or(0, |age| age.as_secs() / 60) {
        0 => "just now".to_string(),
        m if m < 60 => format!("{} min ago", m),
        m if m < 60 * 24 => format!("{} h ago", m / 60),
        m if m < 60 * 48 => "yesterday".to_string(),
        m => format!("{} days ago", m / (60 * 24)),
    }
}

impl Overlay {
    pub(super) fn clips_page(&mut self, ui: &mut Ui, look: Look, area: Rect) {
        let Some(clips) = &self.clips else { return };
        if clips.is_empty() {
            let text = "Nothing recorded yet";
            ui.painter().text(area.center(), Align2::CENTER_CENTER, text, look.body(), TEXT_DIM);
            return;
        }
        let list = area.with_max_x(area.left() + (area.width() * 0.46).round());
        let mut chosen = None;
        let now = SystemTime::now();
        ui.scope_builder(egui::UiBuilder::new().max_rect(list), |ui| {
            let height = look.px(64.0);
            ui.spacing_mut().item_spacing.y = 0.0;
            egui::ScrollArea::vertical().id_salt("clips").auto_shrink([false, false]).show_rows(ui, height, clips.len(), |ui, shown| {
                for clip in &clips[shown] {
                    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), egui::Sense::hover());
                    let name = clip.name();
                    let response = clickable(ui, rect, &name);
                    let current = self.selected.as_ref().is_some_and(|selected| selected.path == clip.path);
                    if current || is_lit(&response) {
                        ui.painter().rect_filled(rect, 0.0, if current { BUTTON } else { FIELD });
                    }
                    if current {
                        ui.painter().rect_filled(rect.with_max_x(rect.left() + look.px(4.0)), 0.0, look.accent);
                    }
                    let text = rect.left_center() + vec2(look.px(16.0), 0.0);
                    let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
                    painter.text(text, Align2::LEFT_BOTTOM, &name, look.font(15.0), TEXT);
                    let about = format!("{}, {}", size(clip.bytes), age(clip.modified, now));
                    painter.text(text + vec2(0.0, look.px(3.0)), Align2::LEFT_TOP, about, look.note(), TEXT_DIM);
                    ui.painter().hline(rect.x_range(), rect.bottom(), Stroke::new(1.0, LINE));
                    if response.has_focus() {
                        focus_ring(ui, look, rect.shrink(look.px(4.0)));
                    }
                    if response.clicked() {
                        chosen = Some(clip.path.clone());
                    }
                }
            });
        });
        if let Some(path) = chosen {
            self.selected = Some(Selected::new(path.clone()));
            self.run(Job::LookAt(path));
        }
        let details = area.with_min_x(list.right() + look.px(24.0));
        self.clip_details(ui, look, details);
    }

    fn clip_details(&mut self, ui: &mut Ui, look: Look, area: Rect) {
        let Some(clip) = &mut self.selected else {
            ui.painter().text(area.center(), Align2::CENTER_CENTER, "Choose a clip", look.body(), TEXT_DIM);
            return;
        };
        let frame = Rect::from_min_size(area.min + vec2(0.0, look.px(8.0)), vec2(area.width(), (area.width() * 9.0 / 16.0).round()));
        ui.painter().rect_filled(frame, 0.0, FIELD);
        if let Some(image) = clip.image.take() {
            clip.texture = Some(ui.ctx().load_texture("clip", image, egui::TextureOptions::LINEAR));
        }
        if let Some(texture) = &clip.texture {
            let size = texture.resolution_vec2();
            let scale = (frame.width() / size.x.max(1.0)).min(frame.height() / size.y.max(1.0));
            picture(ui, texture, frame.center(), size.y * scale, UNTINTED);
        }

        let height = look.px(40.0);
        let gap = look.px(8.0);
        let half = ((area.width() - gap) * 0.5).round();
        let mut top = frame.bottom() + look.px(12.0);
        let left = Rect::from_min_size(pos2(area.left(), top), vec2(half, height));
        let right = left.translate(vec2(half + gap, 0.0));
        let play = button_at(ui, look, left, "Play", Some(look.accent));
        let (label, fill) = if clip.deleting { ("Really delete", Some(RED)) } else { ("Delete", None) };
        let delete = button_at(ui, look, right, label, fill);
        top += height + look.px(24.0);

        let mut cut = false;
        if let Some(seconds) = clip.seconds.filter(|seconds| *seconds > 1.0) {
            for (name, value) in [("Start", &mut clip.start), ("End", &mut clip.end)] {
                let text = format!("{} {}", name, clock(*value as u64));
                ui.painter().text(pos2(area.left(), top + height * 0.5), Align2::LEFT_CENTER, text, look.body(), TEXT);
                let place = Rect::from_min_size(pos2(area.left() + look.px(110.0), top), vec2(area.width() - look.px(110.0), height));
                let mut share = *value / seconds;
                slider_at(ui, look, place, name, &mut share, 1.0 / seconds);
                *value = share * seconds;
                top += height;
            }
            // At least a second stays.
            clip.end = clip.end.clamp(1.0, seconds);
            clip.start = clip.start.clamp(0.0, clip.end - 1.0);
            let place = Rect::from_min_size(pos2(area.left(), top + look.px(12.0)), vec2(area.width(), height));
            let label = format!("Save these {} as a copy", clock((clip.end - clip.start).round() as u64));
            cut = button_at(ui, look, place, &label, None);
        }

        let job = if play {
            Some(Job::Play(clip.path.clone()))
        } else if cut {
            Some(Job::Cut { path: clip.path.clone(), start: clip.start, end: clip.end })
        } else if delete && clip.deleting {
            Some(Job::Delete(clip.path.clone()))
        } else {
            clip.deleting = delete || (clip.deleting && !play && !cut);
            None
        };
        match job {
            Some(Job::Play(path)) => {
                // The player opens a window, which would be behind this one.
                self.hide();
                self.run(Job::Play(path));
            }
            Some(Job::Delete(path)) => {
                self.selected = None;
                self.run(Job::Delete(path));
            }
            Some(job) => self.run(job),
            None => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn test_clips_are_the_videos_newest_first() {
        let folder = std::env::temp_dir().join(format!("scythe-clips-{}", std::process::id()));
        std::fs::create_dir_all(folder.join("folder.mp4")).unwrap();
        let start = SystemTime::now() - Duration::from_secs(1000);
        for (age, name) in [(0, "old.mp4"), (500, "new.MKV"), (900, "notes.txt"), (900, ".half.mp4")] {
            let file = std::fs::File::create(folder.join(name)).unwrap();
            file.set_modified(start + Duration::from_secs(age)).unwrap();
        }
        let names: Vec<String> = list(&folder).iter().map(Clip::name).collect();
        std::fs::write(folder.join("old_cut.mp4"), "").unwrap();
        let copy = copy_name(&folder.join("old.mp4"));
        std::fs::remove_dir_all(&folder).unwrap();
        assert_eq!(names, ["new.MKV", "old.mp4"]);
        assert_eq!(file_name(&copy), "old_cut2.mp4", "an earlier copy would be overwritten");
        assert!(list(&folder).is_empty(), "a folder that does not exist yet");
    }

    #[test]
    fn test_sizes_and_ages_read_naturally() {
        assert_eq!((size(48_300_000).as_str(), size(1_920_000_000).as_str(), size(10).as_str()), ("46 MB", "1.8 GB", "1 MB"));
        let now = SystemTime::now();
        let ages: Vec<String> = [5, 120, 7200, 100_000, 400_000].map(|seconds| age(now - Duration::from_secs(seconds), now)).into();
        assert_eq!(ages, ["just now", "2 min ago", "2 h ago", "yesterday", "4 days ago"]);
    }
}
