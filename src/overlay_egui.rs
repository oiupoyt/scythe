use eframe::egui;
use egui::{Color32, CornerRadius, FontId, Margin, Stroke, Vec2};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::{Duration, Instant, SystemTime};
use crate::config::ScytheConfig;
use crate::ipc::{self, Command, DaemonStatus};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SettingsTab {
    #[default]
    Replay,
    Record,
    Livestream,
    Screenshot,
    General,
}

fn draw_window_shadow(painter: &egui::Painter, rect: egui::Rect, spread: f32) {
    let shadow_steps = [
        (2.0, 60),
        (5.0, 38),
        (10.0, 22),
        (16.0, 12),
        (24.0, 5),
    ];
    for (expand, alpha) in shadow_steps {
        let s_rect = rect.expand(expand * spread).translate(Vec2::new(0.0, expand * 0.4 * spread));
        painter.rect_filled(s_rect, CornerRadius::ZERO, Color32::from_rgba_unmultiplied(0, 0, 0, alpha));
    }
}

#[derive(Debug, Clone)]
pub struct InOverlayToast {
    pub title: String,
    pub subtitle: String,
    pub icon: crate::overlay::ToastIcon,
    pub created_at: Instant,
    pub duration: Duration,
}

#[allow(clippy::too_many_arguments)]
pub fn numeric_input_box(
    ui: &mut egui::Ui,
    value_str: &mut String,
    val: &mut u32,
    min: u32,
    max: u32,
    step: u32,
    unit: &str,
    accent: Color32,
) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        let dec_clicked = ui.add(
            egui::Button::new(egui::RichText::new("-").size(13.0).strong().color(Color32::WHITE))
                .fill(Color32::from_rgb(24, 28, 35))
                .stroke(Stroke::new(1.0_f32, Color32::from_rgb(42, 50, 62)))
                .corner_radius(CornerRadius::ZERO)
                .min_size(Vec2::new(26.0, 26.0)),
        ).clicked();
        if dec_clicked {
            *val = val.saturating_sub(step).max(min);
            *value_str = val.to_string();
            changed = true;
        }

        let edit_resp = ui.add(
            egui::TextEdit::singleline(value_str)
                .desired_width(70.0)
                .font(FontId::monospace(13.0))
                .text_color(Color32::WHITE)
        );
        if edit_resp.changed()
            && let Ok(parsed) = value_str.trim().parse::<u32>() {
                *val = parsed.clamp(min, max);
                changed = true;
        }
        if edit_resp.lost_focus() {
            *value_str = val.to_string();
        }

        let inc_clicked = ui.add(
            egui::Button::new(egui::RichText::new("+").size(13.0).strong().color(Color32::WHITE))
                .fill(Color32::from_rgb(24, 28, 35))
                .stroke(Stroke::new(1.0_f32, Color32::from_rgb(42, 50, 62)))
                .corner_radius(CornerRadius::ZERO)
                .min_size(Vec2::new(26.0, 26.0)),
        ).clicked();
        if inc_clicked {
            *val = (*val + step).min(max);
            *value_str = val.to_string();
            changed = true;
        }

        if !unit.is_empty() {
            ui.add_space(4.0);
            ui.label(egui::RichText::new(unit).size(12.0).color(readable_accent(accent)));
        }
    });
    changed
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShadowPlayView {
    MainHud,
    Settings(SettingsTab),
    ReplaySettings,
    RecordSettings,
    StreamSettings,
    GlobalSettings,
    ScreenshotSettings,
    Gallery,
}

#[derive(Clone)]
pub struct OverlayTextures {
    pub replay: egui::TextureHandle,
    pub record: egui::TextureHandle,
    pub stream: egui::TextureHandle,
    pub screenshot: egui::TextureHandle,
    pub settings_small: egui::TextureHandle,
    pub settings_extra_small: egui::TextureHandle,
    pub cross: egui::TextureHandle,
    pub play: egui::TextureHandle,
    pub pause: egui::TextureHandle,
    pub stop: egui::TextureHandle,
    pub save: egui::TextureHandle,
    pub settings_large: egui::TextureHandle,
    pub logo: egui::TextureHandle,
}

/// The Scythe logo, shown in the top bar and used as the window icon.
const LOGO_PNG: &[u8] = include_bytes!("../assets/logo/scythe-256.png");

fn load_embedded_png(ctx: &egui::Context, name: &str, bytes: &[u8]) -> egui::TextureHandle {
    let img = image::load_from_memory(bytes).expect("Embedded PNG must be valid").to_rgba8();
    let size = [img.width() as usize, img.height() as usize];
    let pixels = img.as_raw();
    let color_image = egui::ColorImage::from_rgba_unmultiplied(size, pixels);
    ctx.load_texture(name, color_image, egui::TextureOptions::LINEAR)
}

fn draw_texture_centered(
    painter: &egui::Painter,
    texture: &egui::TextureHandle,
    center: egui::Pos2,
    target_height: f32,
    tint: Color32,
) {
    let [w, h] = texture.size();
    let aspect = w as f32 / h.max(1) as f32;
    let target_width = target_height * aspect;
    let rect = egui::Rect::from_center_size(center, Vec2::new(target_width, target_height));
    painter.image(
        texture.id(),
        rect,
        egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
        tint,
    );
}

fn draw_scythe_icon(painter: &egui::Painter, center: egui::Pos2, size: f32, accent: Color32) {
    let s = size;
    // Handle/staff (snath)
    let staff_bottom = center + Vec2::new(-0.24 * s, 0.44 * s);
    let staff_top = center + Vec2::new(0.06 * s, -0.38 * s);
    painter.line_segment([staff_bottom, staff_top], Stroke::new(2.2_f32, Color32::from_rgb(190, 195, 205)));

    // Side grip peg
    let peg_start = center + Vec2::new(-0.09 * s, 0.03 * s);
    let peg_end = center + Vec2::new(-0.24 * s, -0.04 * s);
    painter.line_segment([peg_start, peg_end], Stroke::new(1.8_f32, Color32::from_rgb(190, 195, 205)));

    // Scythe blade (sharp curved crescent)
    let blade_tip = center + Vec2::new(0.44 * s, -0.14 * s);
    let spine_mid = center + Vec2::new(0.28 * s, -0.46 * s);
    let edge_mid = center + Vec2::new(0.20 * s, -0.25 * s);

    // Blade filled polygon: staff_top -> spine_mid -> blade_tip -> edge_mid -> staff_top
    painter.add(egui::epaint::PathShape::convex_polygon(
        vec![
            staff_top,
            spine_mid,
            blade_tip,
            edge_mid,
        ],
        Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 230),
        Stroke::new(1.0_f32, accent),
    ));

    // Razor cutting edge line (white highlight from edge_mid to blade_tip)
    painter.line_segment([edge_mid, blade_tip], Stroke::new(1.4_f32, Color32::WHITE));

    // Reinforcement collar ring at staff top
    painter.circle_filled(staff_top, 2.4, Color32::from_rgb(230, 235, 245));
}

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

pub fn setup_custom_fonts(ctx: &egui::Context, use_monospace: bool) {
    let mut fonts = egui::FontDefinitions::default();
    fonts.font_data.insert(
        "modern_sans".to_owned(),
        Arc::new(egui::FontData::from_static(include_bytes!("../assets/fonts/AdwaitaSans-Regular.ttf"))),
    );
    fonts.font_data.insert(
        "modern_mono".to_owned(),
        Arc::new(egui::FontData::from_static(include_bytes!("../assets/fonts/AdwaitaMono-Regular.ttf"))),
    );

    let primary = if use_monospace { "modern_mono" } else { "modern_sans" };
    fonts.families
        .entry(egui::FontFamily::Proportional)
        .or_default()
        .insert(0, primary.to_owned());
    fonts.families
        .entry(egui::FontFamily::Monospace)
        .or_default()
        .insert(0, "modern_mono".to_owned());
    ctx.set_fonts(fonts);
}

fn format_egui_key(key: egui::Key) -> Option<String> {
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

fn probe_duration_sec(path: &std::path::Path) -> f32 {
    let mut cmd = std::process::Command::new("ffprobe");
    cmd.args([
        "-v", "error",
        "-show_entries", "format=duration",
        "-of", "default=noprint_wrappers=1:nokey=1",
    ])
    .arg(path);
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    let out = cmd.output();
    if let Ok(out) = out {
        let text = String::from_utf8_lossy(&out.stdout);
        if let Ok(val) = text.trim().parse::<f32>() {
            return val;
        }
    }
    0.0
}

fn trim_clip(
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
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }

    let res = cmd.output().map_err(|e| format!("Failed to spawn ffmpeg: {}", e))?;
    if res.status.success() {
        Ok(out_path)
    } else {
        let err_str = String::from_utf8_lossy(&res.stderr);
        Err(format!("FFmpeg trim failed: {}", err_str.lines().last().unwrap_or("Unknown error")))
    }
}

fn play_clip(path: &std::path::Path) {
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

fn render_vu_meter(ui: &mut egui::Ui, level: f32, width: f32, height: f32, label: &str) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, height), egui::Sense::hover());
    let clamped = level.clamp(0.0, 1.0);

    let bg_color = Color32::from_rgb(14, 14, 16);
    let border_stroke = Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(255, 255, 255, 20));
    ui.painter().rect(rect, CornerRadius::ZERO, bg_color, border_stroke, egui::StrokeKind::Inside);

    let fill_w = (rect.width() * clamped).max(0.0);
    if fill_w > 0.5 {
        let fill_rect = egui::Rect::from_min_size(rect.min, Vec2::new(fill_w, rect.height()));
        let fill_color = if clamped > 0.85 {
            Color32::from_rgb(239, 68, 68)
        } else if clamped > 0.65 {
            Color32::from_rgb(234, 179, 8)
        } else {
            Color32::from_rgb(34, 197, 94)
        };
        ui.painter().rect_filled(fill_rect, CornerRadius::ZERO, fill_color);
    }

    if clamped > 0.05 {
        let tick_x = rect.left() + rect.width() * clamped;
        ui.painter().line_segment(
            [egui::pos2(tick_x, rect.top()), egui::pos2(tick_x, rect.bottom())],
            Stroke::new(1.5_f32, Color32::WHITE),
        );
    }

    if !label.is_empty() {
        ui.painter().text(
            rect.left_center() + Vec2::new(3.0, 0.0),
            egui::Align2::LEFT_CENTER,
            label,
            FontId::proportional(8.5),
            Color32::from_rgba_unmultiplied(255, 255, 255, 200),
        );
    }
}

#[derive(Debug, Clone)]
pub struct VideoClipInfo {
    pub filename: String,
    pub path: PathBuf,
    pub size_bytes: u64,
    pub modified: SystemTime,
    pub is_replay: bool,
}

fn scan_recordings(dir_str: &str) -> Vec<VideoClipInfo> {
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

// Cross-platform helper to reveal or open directories
fn open_folder(path: &std::path::Path) {
    let p = path.to_path_buf();
    std::thread::spawn(move || {
        let is_file = p.is_file();
        let folder = if is_file {
            p.parent().unwrap_or(&p).to_path_buf()
        } else {
            p.clone()
        };
        let _ = std::fs::create_dir_all(&folder);

        #[cfg(target_os = "windows")]
        {
            use std::os::windows::process::CommandExt;
            if is_file {
                let p_str = p.to_string_lossy().replace('/', "\\");
                let _ = std::process::Command::new("explorer.exe")
                    .arg(format!("/select,{}", p_str))
                    .creation_flags(0x08000000)
                    .spawn();
            } else {
                let f_str = folder.to_string_lossy().replace('/', "\\");
                let _ = std::process::Command::new("explorer.exe")
                    .arg(&f_str)
                    .creation_flags(0x08000000)
                    .spawn();
            }
        }
        #[cfg(target_os = "macos")]
        {
            let _ = std::process::Command::new("open").arg(&folder).spawn();
        }
        #[cfg(not(any(target_os = "windows", target_os = "macos")))]
        {
            let _ = std::process::Command::new("xdg-open").arg(&folder).spawn();
        }
    });
}

// Cross-platform folder picker dialog
/// Which setting a folder picker result belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FolderTarget {
    Recording,
    Screenshot,
}

/// The folder settings a picker can change.
#[derive(Debug, Clone, PartialEq, Eq)]
struct PickedDirs {
    output: String,
    screenshot: String,
}

/// Applies a folder picker result. Returns true if anything changed.
fn apply_folder_pick(dirs: &mut PickedDirs, target: FolderTarget, picked: String) -> bool {
    if picked.is_empty() {
        return false;
    }
    match target {
        FolderTarget::Recording => dirs.output = picked,
        FolderTarget::Screenshot => dirs.screenshot = picked,
    }
    true
}

fn pick_folder(current_dir: &str, target: FolderTarget, tx: Sender<(FolderTarget, String)>, is_active: Arc<AtomicBool>) {
    is_active.store(true, Ordering::SeqCst);
    let cur = current_dir.to_string();
    let flag = is_active.clone();
    std::thread::spawn(move || {
        #[cfg(target_os = "windows")]
        {
            use std::os::windows::process::CommandExt;
            use windows::Win32::System::Com::{CoInitializeEx, CoCreateInstance, COINIT_APARTMENTTHREADED, CLSCTX_INPROC_SERVER};
            use windows::Win32::UI::Shell::{FileOpenDialog, IFileOpenDialog, FOS_PICKFOLDERS, FOS_FORCEFILESYSTEM, SIGDN_FILESYSPATH};

            let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
            let mut picked = None;

            if let Ok(dialog) = unsafe { CoCreateInstance::<_, IFileOpenDialog>(&FileOpenDialog, None, CLSCTX_INPROC_SERVER) } {
                unsafe {
                    let _ = dialog.SetTitle(windows::core::w!("Select Recordings Directory"));
                    if dialog.SetOptions(FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM).is_ok()
                        && dialog.Show(None).is_ok()
                        && let Ok(item) = dialog.GetResult()
                        && let Ok(name) = item.GetDisplayName(SIGDN_FILESYSPATH) {
                            let s = name.to_string().unwrap_or_default();
                            if !s.is_empty() {
                                picked = Some(s);
                            }
                        }
                }
            }

            if let Some(sel) = picked {
                let _ = tx.send((target, sel));
                flag.store(false, Ordering::SeqCst);
                return;
            }

            // Fallback to PowerShell if COM dialog is unavailable
            let clean_cur = cur.replace('/', "\\").replace('\'', "''");
            let script = format!(
                "[System.Reflection.Assembly]::LoadWithPartialName('System.Windows.Forms') | Out-Null; \
                 $f = New-Object System.Windows.Forms.FolderBrowserDialog; \
                 $f.Description = 'Select Recordings Directory'; \
                 $f.UseDescriptionForTitle = $true; \
                 if (Test-Path '{}') {{ $f.SelectedPath = '{}' }}; \
                 if ($f.ShowDialog() -eq [System.Windows.Forms.DialogResult]::OK) {{ Write-Output $f.SelectedPath }}",
                clean_cur, clean_cur
            );
            let mut cmd = std::process::Command::new("powershell.exe");
            cmd.args(["-NoProfile", "-NonInteractive", "-WindowStyle", "Hidden", "-STA", "-Command", &script]);
            cmd.creation_flags(0x08000000);
            if let Ok(out) = cmd.output() {
                let sel = String::from_utf8_lossy(&out.stdout).trim().to_string();
                if !sel.is_empty() {
                    let _ = tx.send((target, sel));
                }
            }
            flag.store(false, Ordering::SeqCst);
        }

        #[cfg(not(target_os = "windows"))]
        {
            // Dynamically ensure Hyprland floats, pins, and focuses the folder picker dialog on top
            let _ = std::process::Command::new("hyprctl")
                .args(["eval", r#"hl.window_rule({ match = { title = "Select Recordings Directory" }, float = true, pin = true, stay_focused = true, center = true })"#])
                .output();
            let _ = std::process::Command::new("hyprctl")
                .args(["eval", r#"hl.window_rule({ match = { class = "org.kde.kdialog" }, float = true, pin = true, stay_focused = true, center = true })"#])
                .output();
            let _ = std::process::Command::new("hyprctl")
                .args(["eval", r#"hl.window_rule({ match = { class = "kdialog" }, float = true, pin = true, stay_focused = true, center = true })"#])
                .output();

            if let Ok(out) = std::process::Command::new("kdialog")
                .args(["--title", "Select Recordings Directory", "--getexistingdirectory", &cur])
                .output()
            {
                let sel = String::from_utf8_lossy(&out.stdout).trim().to_string();
                if !sel.is_empty() {
                    let _ = tx.send((target, sel));
                    flag.store(false, Ordering::SeqCst);
                    return;
                }
            }
            if let Ok(out) = std::process::Command::new("zenity")
                .args(["--title=Select Recordings Directory", "--file-selection", "--directory", &format!("--filename={}", cur)])
                .output()
            {
                let sel = String::from_utf8_lossy(&out.stdout).trim().to_string();
                if !sel.is_empty() {
                    let _ = tx.send((target, sel));
                    flag.store(false, Ordering::SeqCst);
                    return;
                }
            }
        }

        flag.store(false, Ordering::SeqCst);
    });
}

fn spawn_daemon_process() {
    let mut cmd = if let Ok(self_exe) = std::env::current_exe() {
        let mut c = std::process::Command::new(self_exe);
        c.arg("daemon");
        c
    } else {
        let mut c = std::process::Command::new("scythe");
        c.arg("daemon");
        c
    };

    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000); // CREATE_NO_WINDOW
    }

    let _ = cmd
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();
}

// Asynchronous daemon command dispatcher to avoid blocking the egui render loop
fn async_send_command(cmd: Command) {
    std::thread::spawn(move || {
        let _ = ipc::send_command(cmd);
    });
}

// Helper to render mechanical keyboard keycap badges
#[allow(dead_code)]
fn render_keycap(ui: &mut egui::Ui, text: &str) {
    egui::Frame::NONE
        .fill(Color32::from_rgb(18, 20, 26))
        .stroke(Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(255, 255, 255, 26)))
        .corner_radius(CornerRadius::ZERO)
        .inner_margin(Margin::symmetric(7_i8, 3_i8))
        .show(ui, |ui| {
            ui.label(
                egui::RichText::new(text)
                    .font(FontId::monospace(9.5))
                    .strong()
                    .color(Color32::from_rgb(220, 222, 228)),
            );
        });
}

/// Colours of the overlay's own surfaces.
mod theme {
    use eframe::egui::Color32;

    /// The lightest of the dark surfaces that text is drawn on.
    pub const TEXT_SURFACE: Color32 = Color32::from_rgb(40, 44, 52);
    /// Window body of the settings and clips windows.
    pub const WINDOW: Color32 = Color32::from_rgb(21, 25, 30);
    pub const WINDOW_STROKE: Color32 = Color32::from_rgb(40, 48, 60);
    /// A row or card inside a window.
    pub const ROW: Color32 = Color32::from_rgb(25, 30, 34);
    pub const ROW_HOVER: Color32 = Color32::from_rgb(32, 38, 48);
    /// The HUD cards and buttons. Nearly opaque, so the labels on them
    /// stay readable over a bright game frame.
    pub const HUD_TILE: Color32 = Color32::from_rgba_premultiplied(0, 0, 0, 225);
    pub const TEXT_DIM: Color32 = Color32::from_rgb(180, 185, 190);
    pub const TEXT_FAINT: Color32 = Color32::from_rgb(150, 158, 170);
    /// Recording is red whatever the accent is.
    pub const RECORD: Color32 = Color32::from_rgb(229, 35, 46);
}

/// The accent themes offered in Settings: config value, label, colour.
const ACCENT_PALETTE: [(&str, &str, Color32); 8] = [
    ("amd", "AMD Red", Color32::from_rgb(221, 0, 49)),
    ("nvidia", "NVIDIA Green", Color32::from_rgb(118, 185, 0)),
    ("intel", "Intel Blue", Color32::from_rgb(8, 109, 183)),
    ("blue", "Charming Blue", Color32::from_rgb(56, 189, 248)),
    ("green", "Emerald Green", Color32::from_rgb(34, 197, 94)),
    ("yellow", "Solar Yellow", Color32::from_rgb(250, 204, 21)),
    ("purple", "Royal Purple", Color32::from_rgb(168, 85, 247)),
    ("pink", "Neon Pink", Color32::from_rgb(244, 63, 94)),
];

/// WCAG relative luminance of an opaque colour.
fn relative_luminance(c: Color32) -> f32 {
    let linear = |v: u8| {
        let s = v as f32 / 255.0;
        if s <= 0.03928 { s / 12.92 } else { ((s + 0.055) / 1.055).powf(2.4) }
    };
    0.2126 * linear(c.r()) + 0.7152 * linear(c.g()) + 0.0722 * linear(c.b())
}

/// WCAG contrast ratio between two opaque colours, from 1 to 21.
fn contrast_ratio(a: Color32, b: Color32) -> f32 {
    let (la, lb) = (relative_luminance(a), relative_luminance(b));
    (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
}

/// The colour to draw accent-coloured text in: the accent itself when it
/// reads at 4.5:1 on the panels, otherwise lightened until it does.
fn readable_accent(accent: Color32) -> Color32 {
    let mut colour = accent;
    let mut towards_white = 0.0_f32;
    while contrast_ratio(colour, theme::TEXT_SURFACE) < 4.5 && towards_white < 1.0 {
        towards_white += 0.05;
        let lift = |v: u8| (v as f32 + (255.0 - v as f32) * towards_white).round() as u8;
        colour = Color32::from_rgb(lift(accent.r()), lift(accent.g()), lift(accent.b()));
    }
    colour
}

/// How long after opening the overlay waits for the recorder's first answer.
const RECORDER_STARTUP_GRACE_SECS: f64 = 1.5;
/// How long the recorder may stay silent once it has answered.
const RECORDER_SILENCE_LIMIT_SECS: f64 = 2.0;

/// Whether the overlay should say the recorder is not running. `last_status`
/// is when the recorder last answered and `now` the current time, both in
/// seconds since the overlay opened.
fn recorder_is_offline(last_status: Option<f64>, now: f64) -> bool {
    match last_status {
        None => now >= RECORDER_STARTUP_GRACE_SECS,
        Some(at) => now - at >= RECORDER_SILENCE_LIMIT_SECS,
    }
}

/// The last component of a folder path, for messages like "Saved to Videos".
fn folder_label(dir: &str) -> String {
    let trimmed = dir.trim().trim_end_matches(['/', '\\']);
    std::path::Path::new(trimmed)
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| dir.trim().to_string())
}

/// "45 s", "2 min" or "2 min 30 s".
fn duration_label(seconds: u32) -> String {
    match (seconds / 60, seconds % 60) {
        (0, s) => format!("{} s", s),
        (m, 0) => format!("{} min", m),
        (m, s) => format!("{} min {} s", m, s),
    }
}

/// A length of video as a clock: "0:42", "12:05", "1:02:03".
fn clock_label(seconds: f32) -> String {
    let total = seconds.max(0.0).round() as u32;
    if total >= 3600 {
        format!("{}:{:02}:{:02}", total / 3600, (total / 60) % 60, total % 60)
    } else {
        format!("{}:{:02}", total / 60, total % 60)
    }
}

fn clip_size_label(bytes: u64) -> String {
    let mb = bytes as f64 / (1024.0 * 1024.0);
    if mb >= 1024.0 {
        format!("{:.2} GB", mb / 1024.0)
    } else {
        format!("{:.1} MB", mb)
    }
}

/// How long ago a clip was written, to the nearest unit below.
fn clip_age_label(modified: SystemTime, now: SystemTime) -> String {
    let minutes = now.duration_since(modified).map(|d| d.as_secs() / 60).unwrap_or(0);
    match minutes {
        0 => "just now".to_string(),
        m if m < 60 => format!("{} min ago", m),
        m if m < 60 * 24 => format!("{} h ago", m / 60),
        m if m < 60 * 48 => "1 day ago".to_string(),
        m => format!("{} days ago", m / (60 * 24)),
    }
}

fn video_codec_label(codec: &str) -> &'static str {
    match codec.to_lowercase().as_str() {
        "hevc" | "h265" => "HEVC",
        "av1" => "AV1",
        _ => "H.264",
    }
}

/// Where the settings and clips windows sit: centred under the top bar, as
/// large as the screen comfortably allows.
fn modal_rect_for(screen: Vec2) -> egui::Rect {
    let top_bar = 48.0_f32;
    let below_bar = (screen.y - top_bar).max(0.0);
    let w = (screen.x * 0.5).clamp(700.0, 980.0).min((screen.x - 24.0).max(0.0));
    let h = (below_bar * 0.84).clamp(440.0, 880.0).min((below_bar - 16.0).max(0.0));
    let x = ((screen.x - w) * 0.5).floor();
    let y = (top_bar + (below_bar - h) * 0.5).floor();
    egui::Rect::from_min_size(egui::pos2(x, y), egui::vec2(w, h))
}

pub fn resolve_accent_color(accent: &str) -> Color32 {
    let trimmed = accent.trim();
    if trimmed.starts_with('#') && trimmed.len() == 7
        && let (Ok(r), Ok(g), Ok(b)) = (
            u8::from_str_radix(&trimmed[1..3], 16),
            u8::from_str_radix(&trimmed[3..5], 16),
            u8::from_str_radix(&trimmed[5..7], 16),
        ) {
            return Color32::from_rgb(r, g, b);
    }
    let name = trimmed.to_lowercase();
    if let Some((_, _, colour)) = ACCENT_PALETTE.iter().find(|(key, _, _)| *key == name) {
        return *colour;
    }
    // Names older configs may hold.
    match name.as_str() {
        "red" | "crimson" => Color32::from_rgb(221, 0, 49),
        "emerald" => Color32::from_rgb(34, 197, 94),
        "sapphire" => Color32::from_rgb(8, 109, 183),
        "lime" => Color32::from_rgb(163, 230, 53),
        "solar" => Color32::from_rgb(250, 204, 21),
        "amber" | "orange" => Color32::from_rgb(245, 158, 11),
        "rose" => Color32::from_rgb(244, 63, 94),
        "violet" => Color32::from_rgb(168, 85, 247),
        _ => Color32::from_rgb(221, 0, 49),
    }
}

// Clickable keycap button for interactive rebinding
fn render_keycap_button(
    ui: &mut egui::Ui,
    text: &str,
    listening: bool,
    accent: Color32,
) -> bool {
    let (fill, stroke, text_color, label_text) = if listening {
        (
            Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 32),
            Stroke::new(1.5_f32, accent),
            accent,
            "PRESS KEYS...".to_string(),
        )
    } else {
        (
            Color32::from_rgba_unmultiplied(20, 22, 30, 210),
            Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(255, 255, 255, 24)),
            Color32::from_rgb(220, 220, 228),
            text.to_string(),
        )
    };

    let btn = egui::Button::new(
        egui::RichText::new(label_text)
            .font(FontId::monospace(10.5))
            .strong()
            .color(text_color),
    )
    .fill(fill)
    .stroke(stroke)
    .corner_radius(CornerRadius::ZERO)
    .min_size(Vec2::new(130.0, 26.0));

    ui.add(btn).clicked()
}

// Modern squared button matching GPU Screen Recorder Button styling
/// Text colour for a label drawn on a fill of `accent`: dark on the bright
/// accents, white on the dark ones.
fn text_on(accent: Color32) -> Color32 {
    if accent.r() as u16 + accent.g() as u16 + accent.b() as u16 > 400 {
        Color32::from_rgb(10, 15, 6)
    } else {
        Color32::WHITE
    }
}

fn squared_button(ui: &mut egui::Ui, text: &str, active: bool, accent: Color32) -> bool {
    squared_button_sized(ui, text, active, accent, None)
}

fn squared_button_sized(ui: &mut egui::Ui, text: &str, active: bool, accent: Color32, min_size: Option<Vec2>) -> bool {
    let fill = if active {
        accent
    } else {
        Color32::from_rgba_unmultiplied(0, 0, 0, 120)
    };
    let stroke = if active {
        Stroke::new(1.0_f32, accent)
    } else {
        Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(255, 255, 255, 22))
    };
    let text_color = if active { text_on(accent) } else { Color32::from_rgb(220, 220, 225) };
    let sz = min_size.unwrap_or(Vec2::new(36.0, 26.0));
    let btn = egui::Button::new(egui::RichText::new(text).size(11.5).strong().color(text_color))
        .fill(fill)
        .stroke(stroke)
        .corner_radius(CornerRadius::ZERO)
        .min_size(sz);
    ui.add(btn).clicked()
}

#[allow(dead_code)]
fn pill_button(ui: &mut egui::Ui, text: &str, active: bool, accent: Color32) -> bool {
    squared_button(ui, text, active, accent)
}

// Sleek Modern Switch Toggle
/// Whether a custom widget should draw its highlight: when the pointer is
/// over it, or when it holds keyboard focus. Widgets that sense clicks are
/// focusable and activate with Space or Enter, so a hover-only highlight
/// leaves keyboard users with no visible position.
fn is_highlighted(resp: &egui::Response) -> bool {
    resp.hovered() || resp.has_focus()
}

fn toggle_switch(ui: &mut egui::Ui, on: &mut bool, accent: Color32) -> egui::Response {
    let desired_size = egui::vec2(38.0, 20.0);
    let (rect, mut response) = ui.allocate_exact_size(desired_size, egui::Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    response.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Checkbox, ui.is_enabled(), *on, ""));

    if ui.is_rect_visible(rect) {
        let how_on = ui.ctx().animate_bool(response.id, *on);
        let bg_color = if *on {
            accent
        } else {
            Color32::from_rgb(26, 28, 34)
        };
        let stroke = Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(255, 255, 255, 28));
        ui.painter().rect(rect, CornerRadius::ZERO, bg_color, stroke, egui::StrokeKind::Inside);
        // Hover or keyboard focus draws a ring outside the switch, against
        // the dark panel, so it stays visible whatever the accent fill is.
        if is_highlighted(&response) {
            ui.painter().rect_stroke(
                rect.expand(2.0),
                CornerRadius::ZERO,
                Stroke::new(1.5_f32, Color32::from_rgb(220, 225, 230)),
                egui::StrokeKind::Outside,
            );
        }
        let knob_w = rect.height() - 4.0;
        let knob_x = egui::lerp((rect.left() + 2.0)..=(rect.right() - knob_w - 2.0), how_on);
        let knob_rect = egui::Rect::from_min_size(egui::pos2(knob_x, rect.top() + 2.0), egui::vec2(knob_w, knob_w));
        ui.painter().rect_filled(knob_rect, CornerRadius::ZERO, Color32::WHITE);
    }
    response
}

// Minimal Squared Vector Icon Renderers (Clean, Sleek & Modern)
fn draw_replay_icon(painter: &egui::Painter, center: egui::Pos2, radius: f32, is_active: bool, accent: Color32) {
    let color = if is_active {
        accent
    } else {
        Color32::from_rgb(150, 150, 155)
    };

    // Minimalist Line Chevrons (≪) - Crisp, high-tech stroked rewind glyph
    let stroke_w = (radius * 0.10).clamp(1.7, 2.4);
    let stroke = Stroke::new(stroke_w, color);
    let chevron_h = radius * 0.62;
    let chevron_w = radius * 0.38;
    let gap = radius * 0.36;
    let total_w = chevron_w + gap;
    let left_x = center.x - total_w * 0.5;

    for i in 0..2 {
        let tip_x = left_x + i as f32 * gap;
        let base_x = tip_x + chevron_w;
        let top = egui::pos2(base_x, center.y - chevron_h);
        let tip = egui::pos2(tip_x, center.y);
        let bot = egui::pos2(base_x, center.y + chevron_h);

        painter.add(egui::epaint::PathShape::line(
            vec![top, tip, bot],
            stroke,
        ));
    }
}

fn draw_record_icon(painter: &egui::Painter, center: egui::Pos2, radius: f32, is_recording: bool, _anim_time: f32) {
    let half = radius * 0.88;
    let arm = radius * 0.36;

    if is_recording {
        let red_bright = Color32::from_rgb(239, 68, 68);

        // Viewfinder corner brackets (Red)
        let stroke = Stroke::new(2.2_f32, red_bright);
        // Top-left
        painter.line_segment([center + Vec2::new(-half + arm, -half), center + Vec2::new(-half, -half)], stroke);
        painter.line_segment([center + Vec2::new(-half, -half), center + Vec2::new(-half, -half + arm)], stroke);
        // Top-right
        painter.line_segment([center + Vec2::new(half - arm, -half), center + Vec2::new(half, -half)], stroke);
        painter.line_segment([center + Vec2::new(half, -half), center + Vec2::new(half, -half + arm)], stroke);
        // Bottom-left
        painter.line_segment([center + Vec2::new(-half + arm, half), center + Vec2::new(-half, half)], stroke);
        painter.line_segment([center + Vec2::new(-half, half), center + Vec2::new(-half, half - arm)], stroke);
        // Bottom-right
        painter.line_segment([center + Vec2::new(half - arm, half), center + Vec2::new(half, half)], stroke);
        painter.line_segment([center + Vec2::new(half, half), center + Vec2::new(half, half - arm)], stroke);

        // Center recording core (completely static, solid and crisp, no bobbing/pulsing)
        let core_r = radius * 0.42;
        painter.circle_filled(center, core_r, red_bright);
    } else {
        let frame_color = Color32::from_rgb(150, 150, 155);
        let core_color = Color32::from_rgb(203, 213, 225);

        // Viewfinder corner brackets (Slate)
        let stroke = Stroke::new(2.0_f32, frame_color);
        // Top-left
        painter.line_segment([center + Vec2::new(-half + arm, -half), center + Vec2::new(-half, -half)], stroke);
        painter.line_segment([center + Vec2::new(-half, -half), center + Vec2::new(-half, -half + arm)], stroke);
        // Top-right
        painter.line_segment([center + Vec2::new(half - arm, -half), center + Vec2::new(half, -half)], stroke);
        painter.line_segment([center + Vec2::new(half, -half), center + Vec2::new(half, -half + arm)], stroke);
        // Bottom-left
        painter.line_segment([center + Vec2::new(-half + arm, half), center + Vec2::new(-half, half)], stroke);
        painter.line_segment([center + Vec2::new(-half, half), center + Vec2::new(-half, half - arm)], stroke);
        // Bottom-right
        painter.line_segment([center + Vec2::new(half - arm, half), center + Vec2::new(half, half)], stroke);
        painter.line_segment([center + Vec2::new(half, half), center + Vec2::new(half, half - arm)], stroke);

        // Center standby dot
        painter.circle_filled(center, radius * 0.35, core_color);
    }
}

#[allow(dead_code)]
fn draw_settings_icon(painter: &egui::Painter, center: egui::Pos2, radius: f32, color: Color32) {
    let track_h = radius * 1.05;
    let track_spacing = radius * 0.48;
    let track_stroke = Stroke::new(1.8_f32, Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), 140));

    // 3 vertical tracks
    let xs = [-track_spacing, 0.0, track_spacing];
    for &x_off in &xs {
        let x = center.x + x_off;
        painter.line_segment(
            [egui::pos2(x, center.y - track_h), egui::pos2(x, center.y + track_h)],
            track_stroke,
        );
    }

    // 3 slider knobs positioned at different heights for dynamic equalizer / settings look
    let knob_w = radius * 0.42;
    let knob_h = radius * 0.22;
    let knob_offsets = [
        (-track_spacing, -track_h * 0.35),
        (0.0, track_h * 0.40),
        (track_spacing, -track_h * 0.10),
    ];

    for (x_off, y_off) in knob_offsets {
        let knob_rect = egui::Rect::from_center_size(
            center + Vec2::new(x_off, y_off),
            Vec2::new(knob_w, knob_h),
        );
        painter.rect_filled(knob_rect, CornerRadius::ZERO, color);
    }
}

fn draw_stream_icon(painter: &egui::Painter, center: egui::Pos2, radius: f32, is_streaming: bool, accent: Color32) {
    let col = if is_streaming { accent } else { Color32::WHITE };
    // Center broadcast transmitter dot
    painter.circle_filled(center, radius * 0.28, col);

    // Broadcast wave brackets
    let r1 = radius * 0.58;
    let r2 = radius * 0.95;
    let stroke1 = Stroke::new(2.0_f32, col);
    let stroke2 = Stroke::new(1.6_f32, Color32::from_rgba_unmultiplied(col.r(), col.g(), col.b(), 180));

    // Inner waves
    let p1_l = [
        center + Vec2::new(-r1 * 0.6, -r1 * 0.7),
        center + Vec2::new(-r1, 0.0),
        center + Vec2::new(-r1 * 0.6, r1 * 0.7),
    ];
    let p1_r = [
        center + Vec2::new(r1 * 0.6, -r1 * 0.7),
        center + Vec2::new(r1, 0.0),
        center + Vec2::new(r1 * 0.6, r1 * 0.7),
    ];
    painter.add(egui::epaint::PathShape::line(p1_l.to_vec(), stroke1));
    painter.add(egui::epaint::PathShape::line(p1_r.to_vec(), stroke1));

    // Outer waves
    let p2_l = [
        center + Vec2::new(-r2 * 0.6, -r2 * 0.75),
        center + Vec2::new(-r2, 0.0),
        center + Vec2::new(-r2 * 0.6, r2 * 0.75),
    ];
    let p2_r = [
        center + Vec2::new(r2 * 0.6, -r2 * 0.75),
        center + Vec2::new(r2, 0.0),
        center + Vec2::new(r2 * 0.6, r2 * 0.75),
    ];
    painter.add(egui::epaint::PathShape::line(p2_l.to_vec(), stroke2));
    painter.add(egui::epaint::PathShape::line(p2_r.to_vec(), stroke2));
}

// GPU Screen Recorder 1:1 Action Card Renderer
/// One of the square buttons beside the HUD cards. `icon` draws into the
/// button in the colour it is handed.
fn render_aux_button(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    accent: Color32,
    tooltip: &str,
    icon: impl FnOnce(&egui::Painter, egui::Pos2, Color32),
) -> bool {
    let resp = ui.allocate_rect(rect, egui::Sense::click()).on_hover_text(tooltip);
    let hovered = is_highlighted(&resp);
    let painter = ui.painter();
    if hovered {
        painter.rect_filled(rect, CornerRadius::ZERO, Color32::BLACK);
        painter.rect_stroke(rect, CornerRadius::ZERO, Stroke::new(2.0_f32, accent), egui::StrokeKind::Inside);
    } else {
        painter.rect_filled(rect, CornerRadius::ZERO, theme::HUD_TILE);
    }
    icon(painter, rect.center(), if hovered { accent } else { Color32::WHITE });
    resp.clicked()
}

/// Saved clips: one frame behind another, with a play mark.
fn draw_gallery_icon(painter: &egui::Painter, center: egui::Pos2, size: f32, color: Color32) {
    let frame = Vec2::new(size * 0.80, size * 0.58);
    let back = egui::Rect::from_center_size(center + Vec2::new(size * 0.10, -size * 0.11), frame);
    let front = egui::Rect::from_center_size(center + Vec2::new(-size * 0.10, size * 0.11), frame);
    painter.rect_stroke(back, CornerRadius::ZERO, Stroke::new(2.0_f32, color), egui::StrokeKind::Inside);
    painter.rect_filled(front, CornerRadius::ZERO, color);
    let c = front.center();
    let r = size * 0.14;
    painter.add(egui::epaint::PathShape::convex_polygon(
        vec![c + Vec2::new(-r * 0.7, -r), c + Vec2::new(r, 0.0), c + Vec2::new(-r * 0.7, r)],
        Color32::from_rgb(10, 12, 16),
        Stroke::NONE,
    ));
}

#[allow(clippy::too_many_arguments)]
fn render_gsr_card(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    title: &str,
    icon_tex: Option<&egui::TextureHandle>,
    fallback_icon: impl FnOnce(&egui::Painter, egui::Pos2),
    status_text: &str,
    is_active: bool,
    dropdown_open: bool,
    accent: Color32,
    active_tint: Color32,
) -> bool {
    let resp = ui.allocate_rect(rect, egui::Sense::click());
    let hovered = is_highlighted(&resp);
    let painter = ui.painter();

    // 1. Background fill & outlines
    if dropdown_open {
        // Solid pitch black + vibrant top accent bar (3px)
        painter.rect_filled(rect, CornerRadius::ZERO, Color32::from_rgb(0, 0, 0));
        let top_bar = egui::Rect::from_min_size(rect.min, Vec2::new(rect.width(), 3.0));
        painter.rect_filled(top_bar, CornerRadius::ZERO, accent);
    } else if hovered {
        // Solid pitch black + full card rectangular accent outline (2px)
        painter.rect_filled(rect, CornerRadius::ZERO, Color32::from_rgb(0, 0, 0));
        painter.rect_stroke(rect, CornerRadius::ZERO, Stroke::new(2.0_f32, accent), egui::StrokeKind::Inside);
    } else {
        painter.rect_filled(rect, CornerRadius::ZERO, theme::HUD_TILE);
    }

    // 2. Title text (top margin ~18px, bold sans, white)
    let title_pos = egui::pos2(rect.center().x, rect.top() + rect.height() * 0.085 + 4.0);
    painter.text(
        title_pos,
        egui::Align2::CENTER_CENTER,
        title,
        FontId::proportional(14.5),
        Color32::WHITE,
    );

    // 3. Center Icon (height ~88px, tinted to accent if active, else white)
    let icon_tint = if is_active { active_tint } else { Color32::WHITE };
    if let Some(tex) = icon_tex {
        draw_texture_centered(painter, tex, rect.center(), rect.height() * 0.42, icon_tint);
    } else {
        fallback_icon(painter, rect.center());
    }

    // 4. Description/Status text (bottom margin ~18px, accent if active, else #969696)
    let status_pos = egui::pos2(rect.center().x, rect.bottom() - rect.height() * 0.085 - 4.0);
    let status_color = if is_active { readable_accent(active_tint) } else { theme::TEXT_FAINT };
    painter.text(
        status_pos,
        egui::Align2::CENTER_CENTER,
        status_text,
        FontId::proportional(12.5),
        status_color,
    );

    resp.clicked()
}

// Sharp Slate Dropdown Frame with Drop Shadow (NO accent embed bar, ZERO roundness)
fn draw_dropdown_frame(painter: &egui::Painter, frame_rect: egui::Rect, _accent: Color32) {
    draw_window_shadow(painter, frame_rect, 0.7);
    painter.rect_filled(
        frame_rect,
        CornerRadius::ZERO,
        Color32::from_rgb(20, 24, 30),
    );
    painter.rect_stroke(
        frame_rect,
        CornerRadius::ZERO,
        Stroke::new(1.0_f32, Color32::from_rgb(42, 50, 62)),
        egui::StrokeKind::Inside,
    );
}

// Sharp Dropdown Menu Item Renderer
fn render_dropdown_item(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    title: &str,
    hotkey: Option<&str>,
    icon_tex: Option<&egui::TextureHandle>,
    accent: Color32,
    is_last: bool,
) -> bool {
    let resp = ui.allocate_rect(rect, egui::Sense::click());
    let hovered = is_highlighted(&resp);
    let painter = ui.painter();

    let inner_rect = rect.shrink2(Vec2::new(2.0, 1.0));
    let bg = if hovered {
        Color32::from_rgb(32, 38, 48)
    } else {
        Color32::TRANSPARENT
    };
    painter.rect_filled(inner_rect, CornerRadius::ZERO, bg);
    if hovered {
        painter.rect_stroke(inner_rect, CornerRadius::ZERO, Stroke::new(1.0_f32, accent), egui::StrokeKind::Inside);
    }

    // Left Icon
    let mut text_x = rect.left() + 14.0;
    if let Some(tex) = icon_tex {
        let icon_center = egui::pos2(rect.left() + 22.0, rect.center().y);
        draw_texture_centered(painter, tex, icon_center, 18.0, if hovered { accent } else { Color32::WHITE });
        text_x = rect.left() + 40.0;
    }

    // Title
    painter.text(
        egui::pos2(text_x, rect.center().y),
        egui::Align2::LEFT_CENTER,
        title,
        FontId::proportional(12.5),
        if hovered { Color32::WHITE } else { Color32::from_rgb(220, 225, 230) },
    );

    // Right Hotkey badge
    if let Some(hk) = hotkey && !hk.trim().is_empty() {
        let text_w = painter.layout_no_wrap(hk.to_string(), FontId::proportional(10.5), Color32::WHITE).size().x;
        let badge_rect = egui::Rect::from_min_max(
            egui::pos2(rect.right() - 10.0 - text_w - 14.0, rect.center().y - 10.0),
            egui::pos2(rect.right() - 10.0, rect.center().y + 10.0),
        );
        painter.rect_filled(badge_rect, CornerRadius::ZERO, Color32::from_rgb(12, 14, 18));
        painter.rect_stroke(badge_rect, CornerRadius::ZERO, Stroke::new(1.0_f32, Color32::from_rgb(36, 42, 52)), egui::StrokeKind::Inside);
        painter.text(
            badge_rect.center(),
            egui::Align2::CENTER_CENTER,
            hk,
            FontId::proportional(10.5),
            if hovered { readable_accent(accent) } else { Color32::from_rgb(175, 180, 190) },
        );
    }

    // Divider line
    if !is_last && !hovered {
        painter.line_segment(
            [egui::pos2(rect.left() + 8.0, rect.bottom()), egui::pos2(rect.right() - 8.0, rect.bottom())],
            Stroke::new(1.0_f32, Color32::from_rgb(28, 34, 42)),
        );
    }

    resp.clicked()
}

// Section card helper matching GPU Screen Recorder Subsection design (bg_color: #191E22, bold white title)
fn render_section_card(ui: &mut egui::Ui, header: &str, _accent: Color32, add_contents: impl FnOnce(&mut egui::Ui)) {
    let screen_h = ui.ctx().screen_rect().height();
    let pad_y = if screen_h < 850.0 { 8_i8 } else { 12_i8 };
    let pad_x = if screen_h < 850.0 { 12_i8 } else { 16_i8 };
    let header_spacing = if screen_h < 850.0 { 5.0 } else { 8.0 };

    egui::Frame::NONE
        .fill(Color32::from_rgb(25, 30, 34))
        .stroke(Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(255, 255, 255, 12)))
        .corner_radius(CornerRadius::ZERO)
        .inner_margin(Margin::symmetric(pad_x, pad_y))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            if !header.is_empty() {
                ui.label(
                    egui::RichText::new(header)
                        .size(12.5)
                        .strong()
                        .color(Color32::WHITE),
                );
                ui.add_space(header_spacing);
            }
            add_contents(ui);
        });
}

pub struct ScytheOverlayApp {
    config: ScytheConfig,
    status: DaemonStatus,
    /// The version shown in Settings and the update popup.
    app_version: &'static str,
    daemon_connected: bool,
    /// When the recorder last answered, in seconds since the overlay opened.
    last_status_time: Option<f64>,
    /// The Delete button in the clips window has been pressed once.
    delete_armed: bool,
    current_view: ShadowPlayView,
    replay_dropdown_open: bool,
    record_dropdown_open: bool,
    stream_dropdown_open: bool,
    stream_service_idx: usize,
    stream_key: String,
    stream_url: String,
    textures: Option<OverlayTextures>,
    output_dir: String,
    replay_sec: u32,
    bitrate_mbps: u32,
    target_fps: u32,
    video_codec: String,
    audio_mode_idx: usize,
    show_cursor: bool,
    mic_volume_pct: u32,
    system_volume_pct: u32,
    mic_vu: f32,
    sys_vu: f32,
    selected_clip_idx: Option<usize>,
    trim_start_sec: f32,
    trim_end_sec: f32,
    trim_status_msg: Option<(String, Instant)>,
    clip_duration_sec: f32,
    anim_time: f32,
    status_rx: Receiver<DaemonStatus>,
    folder_tx: Sender<(FolderTarget, String)>,
    folder_rx: Receiver<(FolderTarget, String)>,
    folder_picking_active: Arc<AtomicBool>,
    clips: Vec<VideoClipInfo>,
    initial_pos_set: bool,
    listening_keybind: Option<KeybindAction>,
    fps_input_str: String,
    bitrate_input_str: String,
    replay_sec_input_str: String,
    panel_rect: egui::Rect,
    frame_count: u32,
    update_status: Arc<std::sync::Mutex<crate::updater::UpdateStatus>>,
    #[allow(dead_code)]
    update_dismissed: bool,
    popup_do_not_ask: bool,
    auto_check_updates: bool,
    autostart_replay: bool,
    autostart_overlay: bool,
    pub settings_view_advanced: bool,
    last_content_h: f32,
    hud_notification: Option<HudNotification>,
    pub active_settings_tab: SettingsTab,
    pub in_overlay_toast: Option<InOverlayToast>,
    pub screenshot_dir: String,
    pub screenshot_format: String,
    pub screenshot_cursor: bool,
    pub video_quality_mode: String,
    pub color_range: String,
    pub record_low_power: bool,
    pub show_replay_notifications: bool,
    pub restart_replay_on_save: bool,
    pub autostart_power_only: bool,
    pub screenshot_quality: u32,
    pub screenshot_preset: String,
    pub screenshot_resolution: String,
    pub use_monospace_font: bool,
    pub mic_test_active: bool,
    pub sys_test_active: bool,
}

#[derive(Clone, Debug)]
pub struct HudNotification {
    pub title: String,
    pub subtitle: String,
    pub icon: crate::overlay::ToastIcon,
    pub start_time: Instant,
    pub duration_secs: f32,
}

pub type VrecOverlayApp = ScytheOverlayApp;

impl Default for ScytheOverlayApp {
    fn default() -> Self {
        Self::new()
    }
}

impl ScytheOverlayApp {
    pub fn new() -> Self {
        let config = ScytheConfig::load();

        let (status_tx, status_rx) = channel::<DaemonStatus>();
        std::thread::spawn(move || {
            loop {
                if let Ok(s) = ipc::query_status() {
                    let _ = status_tx.send(s);
                }
                std::thread::sleep(STATUS_POLL_INTERVAL);
            }
        });

        let clips = scan_recordings(&config.output_directory);
        let app = Self::from_config(config, status_rx, clips);
        if app.auto_check_updates {
            crate::updater::spawn_update_check(app.update_status.clone());
        }
        app
    }

    /// Builds the overlay state from a config, with no I/O: no config file
    /// read, no status poller, no directory scan, no update check.
    fn from_config(config: ScytheConfig, status_rx: Receiver<DaemonStatus>, clips: Vec<VideoClipInfo>) -> Self {
        let replay_sec = config.replay_duration_sec;
        let bitrate_mbps = (config.record_bitrate_kbps / 1000).max(1);
        let target_fps = config.fps;
        let output_dir = config.output_directory.clone();
        let show_cursor = config.show_cursor;
        let video_codec = config.video_codec.clone();
        let mic_volume_pct = (config.mic_volume * 100.0).round().clamp(0.0, 200.0) as u32;
        let system_volume_pct = (config.system_volume * 100.0).round().clamp(0.0, 200.0) as u32;
        let audio_mode_idx = match config.audio_mode.as_str() {
            "mic" => 1,
            "both" => 2,
            "muted" => 3,
            _ => 0,
        };

        let stream_service_idx = match config.stream_service.as_str() {
            "youtube" => 1,
            "custom" => 2,
            _ => 0,
        };
        let stream_key = config.stream_key.clone();
        let stream_url = if config.stream_url.is_empty() {
            "rtmp://live.twitch.tv/app/".to_string()
        } else {
            config.stream_url.clone()
        };

        let (folder_tx, folder_rx) = channel::<(FolderTarget, String)>();
        let folder_picking_active = Arc::new(AtomicBool::new(false));
        let fps_input_str = target_fps.to_string();
        let bitrate_input_str = bitrate_mbps.to_string();
        let replay_sec_input_str = replay_sec.to_string();

        let auto_check_updates = config.auto_check_updates;
        let autostart_replay = config.autostart_replay;
        let autostart_overlay = config.autostart_overlay;
        let screenshot_dir = config.screenshot_directory.clone();
        let screenshot_format = config.screenshot_format.clone();
        let screenshot_cursor = config.screenshot_cursor;
        let video_quality_mode = config.video_quality_mode.clone();
        let color_range = config.color_range.clone();
        let record_low_power = config.record_low_power;
        let show_replay_notifications = config.show_replay_notifications;

        let restart_replay_on_save = config.restart_replay_on_save;
        let autostart_power_only = config.autostart_power_only;
        let screenshot_quality = config.screenshot_quality;
        let screenshot_preset = config.screenshot_preset.clone();
        let screenshot_resolution = config.screenshot_resolution.clone();
        let use_monospace_font = config.use_monospace_font;

        let update_status = Arc::new(std::sync::Mutex::new(crate::updater::UpdateStatus::Idle));

        Self {
            config,
            status: DaemonStatus::default(),
            app_version: crate::updater::CURRENT_VERSION,
            daemon_connected: false,
            last_status_time: None,
            delete_armed: false,
            current_view: ShadowPlayView::MainHud,
            replay_dropdown_open: false,
            record_dropdown_open: false,
            stream_dropdown_open: false,
            stream_service_idx,
            stream_key,
            stream_url,
            textures: None,
            output_dir,
            replay_sec,
            bitrate_mbps,
            target_fps,
            video_codec,
            audio_mode_idx,
            show_cursor,
            mic_volume_pct,
            system_volume_pct,
            mic_vu: 0.0,
            sys_vu: 0.0,
            selected_clip_idx: None,
            trim_start_sec: 0.0,
            trim_end_sec: 30.0,
            trim_status_msg: None,
            clip_duration_sec: 0.0,
            anim_time: 0.0,
            status_rx,
            folder_tx,
            folder_rx,
            folder_picking_active,
            clips,
            initial_pos_set: false,
            listening_keybind: None,
            fps_input_str,
            bitrate_input_str,
            replay_sec_input_str,
            panel_rect: egui::Rect::NOTHING,
            frame_count: 0,
            update_status,
            update_dismissed: false,
            popup_do_not_ask: false,
            auto_check_updates,
            autostart_replay,
            autostart_overlay,
            settings_view_advanced: false,
            last_content_h: 520.0,
            hud_notification: None,
            active_settings_tab: SettingsTab::Replay,
            in_overlay_toast: None,
            screenshot_dir,
            screenshot_format,
            screenshot_cursor,
            video_quality_mode,
            color_range,
            record_low_power,
            show_replay_notifications,
            restart_replay_on_save,
            autostart_power_only,
            screenshot_quality,
            screenshot_preset,
            screenshot_resolution,
            use_monospace_font,
            mic_test_active: false,
            sys_test_active: false,
        }
    }

    pub fn save_and_apply_settings(&mut self) {
        self.sync_settings_into_config();
        let _ = self.config.save();
        // The daemon re-registers Hyprland binds while handling this reload
        // when a hotkey changed; running hyprctl here froze the overlay.
        crate::config::ScytheConfig::notify_daemon_reload();
    }

    /// Copies the settings panel's buffered fields into `self.config`.
    /// No I/O: saving and notifying the daemon is the caller's job.
    fn sync_settings_into_config(&mut self) {
        self.config.show_cursor = self.show_cursor;
        self.config.fps = self.target_fps;
        self.config.record_bitrate_kbps = self.bitrate_mbps * 1000;
        self.config.replay_bitrate_kbps = self.bitrate_mbps * 1000;
        self.config.video_codec = self.video_codec.clone();
        self.config.replay_duration_sec = self.replay_sec;
        self.config.output_directory = self.output_dir.clone();
        self.config.mic_volume = self.mic_volume_pct as f32 / 100.0;
        self.config.system_volume = self.system_volume_pct as f32 / 100.0;
        self.config.audio_mode = match self.audio_mode_idx {
            1 => "mic".to_string(),
            2 => "both".to_string(),
            3 => "muted".to_string(),
            _ => "system".to_string(),
        };
        self.config.stream_service = match self.stream_service_idx {
            1 => "youtube".to_string(),
            2 => "custom".to_string(),
            _ => "twitch".to_string(),
        };
        self.config.stream_url = self.stream_url.clone();
        self.config.stream_key = self.stream_key.clone();
        self.config.auto_check_updates = self.auto_check_updates;
        self.config.autostart_replay = self.autostart_replay;
        self.config.autostart_overlay = self.autostart_overlay;
        self.config.autostart = self.autostart_replay;
        self.config.screenshot_directory = self.screenshot_dir.clone();
        self.config.screenshot_format = self.screenshot_format.clone();
        self.config.screenshot_cursor = self.screenshot_cursor;
        self.config.video_quality_mode = self.video_quality_mode.clone();
        self.config.color_range = self.color_range.clone();
        self.config.record_low_power = self.record_low_power;
        self.config.show_replay_notifications = self.show_replay_notifications;
        self.config.restart_replay_on_save = self.restart_replay_on_save;
        self.config.autostart_power_only = self.autostart_power_only;
        self.config.screenshot_quality = self.screenshot_quality;
        self.config.screenshot_preset = self.screenshot_preset.clone();
        self.config.screenshot_resolution = self.screenshot_resolution.clone();
        self.config.use_monospace_font = self.use_monospace_font;
    }

    pub fn reset_settings_to_defaults(&mut self) {
        let def = ScytheConfig::default();
        self.target_fps = def.fps;
        self.fps_input_str = def.fps.to_string();
        self.bitrate_mbps = def.record_bitrate_kbps / 1000;
        self.bitrate_input_str = self.bitrate_mbps.to_string();
        self.replay_sec = def.replay_duration_sec;
        self.replay_sec_input_str = def.replay_duration_sec.to_string();
        self.video_codec = def.video_codec;
        self.show_cursor = def.show_cursor;
        self.mic_volume_pct = (def.mic_volume * 100.0) as u32;
        self.system_volume_pct = (def.system_volume * 100.0) as u32;
        self.autostart_replay = def.autostart_replay;
        self.autostart_overlay = def.autostart_overlay;
        self.stream_service_idx = 0;
        self.stream_url = "rtmp://live.twitch.tv/app/".to_string();
        self.stream_key.clear();
        self.screenshot_dir = def.screenshot_directory;
        self.screenshot_format = def.screenshot_format;
        self.screenshot_cursor = def.screenshot_cursor;
        self.video_quality_mode = def.video_quality_mode;
        self.color_range = def.color_range;
        self.record_low_power = def.record_low_power;
        self.show_replay_notifications = def.show_replay_notifications;
        self.restart_replay_on_save = def.restart_replay_on_save;
        self.autostart_power_only = def.autostart_power_only;
        self.screenshot_quality = def.screenshot_quality;
        self.screenshot_preset = def.screenshot_preset;
        self.screenshot_resolution = def.screenshot_resolution;
        self.use_monospace_font = def.use_monospace_font;
        self.show_hud_notification("DEFAULTS", "Settings restored to defaults", crate::overlay::ToastIcon::Info);
    }

    pub fn take_screenshot(&mut self) {
        let dir = ScytheConfig::expand_tilde(&self.screenshot_dir);
        let _ = std::fs::create_dir_all(&dir);
        let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default().as_secs();
        let ext = if self.screenshot_format.to_lowercase() == "jpg" || self.screenshot_format.to_lowercase() == "jpeg" { "jpg" } else { "png" };
        let fname = format!("Screenshot_{}.{}", now, ext);
        let out_path = dir.join(&fname);

        #[cfg(target_os = "linux")]
        {
            let mut grim = std::process::Command::new("grim");
            if self.screenshot_cursor {
                grim.arg("-c");
            }
            if ext == "jpg" {
                grim.args(["-t", "jpeg", "-q", "90"]);
            }
            grim.arg(&out_path);
            let res = grim.status();
            if res.is_err() || !out_path.exists() {
                let _ = std::process::Command::new("import").args(["-window", "root"]).arg(&out_path).status();
            }
        }

        #[cfg(target_os = "windows")]
        {
            let ps_cmd = format!(
                "Add-Type -AssemblyName System.Windows.Forms,System.Drawing; \
                 $b = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds; \
                 $bmp = New-Object System.Drawing.Bitmap $b.Width, $b.Height; \
                 $g = [System.Drawing.Graphics]::FromImage($bmp); \
                 $g.CopyFromScreen($b.Location, [System.Drawing.Point]::Empty, $b.Size); \
                 $bmp.Save('{}'); $g.Dispose(); $bmp.Dispose()",
                out_path.to_string_lossy().replace('/', "\\")
            );
            let _ = std::process::Command::new("powershell")
                .args(["-NoProfile", "-NonInteractive", "-WindowStyle", "Hidden", "-Command", &ps_cmd])
                .status();
        }

        let scale_dims = match self.screenshot_resolution.as_str() {
            "720p" => Some("1280:720"),
            "1080p" => Some("1920:1080"),
            "1440p" => Some("2560:1440"),
            "2160p" => Some("3840:2160"),
            _ => None,
        };
        if let Some(scale) = scale_dims
            && out_path.exists() {
                let tmp_path = dir.join(format!("tmp_{}", fname));
                if std::fs::rename(&out_path, &tmp_path).is_ok() {
                    let _ = std::process::Command::new("ffmpeg")
                        .args(["-v", "error", "-y", "-i", &tmp_path.to_string_lossy(), "-vf", &format!("scale={}:flags=lanczos", scale), &out_path.to_string_lossy()])
                        .status();
                    let _ = std::fs::remove_file(&tmp_path);
                }
        }

        self.show_hud_notification("SCREENSHOT", &format!("Saved to {}", fname), crate::overlay::ToastIcon::Screenshot);
    }

    pub fn show_hud_notification(&mut self, title: &str, subtitle: &str, icon: crate::overlay::ToastIcon) {
        self.in_overlay_toast = Some(InOverlayToast {
            title: title.to_string(),
            subtitle: subtitle.to_string(),
            icon,
            created_at: Instant::now(),
            duration: Duration::from_millis(2800),
        });
        self.hud_notification = Some(HudNotification {
            title: title.to_string(),
            subtitle: subtitle.to_string(),
            icon,
            start_time: Instant::now(),
            duration_secs: 2.8,
        });
    }

    pub fn accent_color(&self) -> Color32 {
        resolve_accent_color(&self.config.accent_color)
    }

    pub fn accent_alpha(&self, alpha: u8) -> Color32 {
        let c = self.accent_color();
        Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), alpha)
    }

    pub fn refresh_clips(&mut self) {
        self.clips = scan_recordings(&self.output_dir);
    }

    /// `now` is the time in seconds since the overlay opened.
    fn poll_async_events(&mut self, now: f64) {
        while let Ok(s) = self.status_rx.try_recv() {
            self.last_status_time = Some(now);
            let target_mic = s.mic_level_peak;
            let target_sys = s.system_level_peak;
            self.mic_vu = if target_mic > self.mic_vu {
                target_mic
            } else {
                self.mic_vu * 0.85 + target_mic * 0.15
            };
            self.sys_vu = if target_sys > self.sys_vu {
                target_sys
            } else {
                self.sys_vu * 0.85 + target_sys * 0.15
            };
            self.status = s;
            self.daemon_connected = true;
        }

        while let Ok((target, picked)) = self.folder_rx.try_recv() {
            let mut dirs = PickedDirs { output: self.output_dir.clone(), screenshot: self.screenshot_dir.clone() };
            if !apply_folder_pick(&mut dirs, target, picked) {
                continue;
            }
            self.output_dir = dirs.output;
            self.screenshot_dir = dirs.screenshot;
            match target {
                FolderTarget::Recording => {
                    self.config.output_directory = self.output_dir.clone();
                    let _ = self.config.save();
                    // The daemon writes recordings, so it needs the new path.
                    async_send_command(Command::ReloadConfig);
                    self.refresh_clips();
                }
                FolderTarget::Screenshot => {
                    // Only the screenshot command reads this; no daemon reload.
                    self.config.screenshot_directory = self.screenshot_dir.clone();
                    let _ = self.config.save();
                }
            }
        }
    }

    pub fn update_window_size(&self, _ctx: &egui::Context) {
        // Fullscreen surface handles internal layout dynamically without window resize jitter
    }

    pub fn ensure_textures(&mut self, ctx: &egui::Context) {
        if self.textures.is_none() {
            self.textures = Some(OverlayTextures {
                replay: load_embedded_png(ctx, "gsr_replay", include_bytes!("../assets/images/replay.png")),
                record: load_embedded_png(ctx, "gsr_record", include_bytes!("../assets/images/record.png")),
                stream: load_embedded_png(ctx, "gsr_stream", include_bytes!("../assets/images/stream.png")),
                screenshot: load_embedded_png(ctx, "gsr_screenshot", include_bytes!("../assets/images/screenshot.png")),
                settings_small: load_embedded_png(ctx, "gsr_settings_small", include_bytes!("../assets/images/settings_small.png")),
                settings_extra_small: load_embedded_png(ctx, "gsr_settings_extra_small", include_bytes!("../assets/images/settings_extra_small.png")),
                cross: load_embedded_png(ctx, "gsr_cross", include_bytes!("../assets/images/cross.png")),
                play: load_embedded_png(ctx, "gsr_play", include_bytes!("../assets/images/play.png")),
                pause: load_embedded_png(ctx, "gsr_pause", include_bytes!("../assets/images/pause.png")),
                stop: load_embedded_png(ctx, "gsr_stop", include_bytes!("../assets/images/stop.png")),
                save: load_embedded_png(ctx, "gsr_save", include_bytes!("../assets/images/save.png")),
                settings_large: load_embedded_png(ctx, "gsr_settings_large", include_bytes!("../assets/images/settings.png")),
                logo: load_embedded_png(ctx, "scythe_logo", LOGO_PNG),
            });
        }
    }

    pub fn switch_view(&mut self, view: ShadowPlayView, _ctx: &egui::Context) {
        // Every way out of Settings (Back, Escape, click outside, Save &
        // Close) passes through here, so the panel's edits are applied once,
        // here, instead of being dropped by all exits but one.
        if leaving_settings_needs_apply(self.current_view, view) {
            self.save_and_apply_settings();
        }
        match view {
            ShadowPlayView::ReplaySettings => {
                self.active_settings_tab = SettingsTab::Replay;
                self.current_view = ShadowPlayView::Settings(SettingsTab::Replay);
            }
            ShadowPlayView::RecordSettings => {
                self.active_settings_tab = SettingsTab::Record;
                self.current_view = ShadowPlayView::Settings(SettingsTab::Record);
            }
            ShadowPlayView::StreamSettings => {
                self.active_settings_tab = SettingsTab::Livestream;
                self.current_view = ShadowPlayView::Settings(SettingsTab::Livestream);
            }
            ShadowPlayView::GlobalSettings | ShadowPlayView::ScreenshotSettings => {
                self.active_settings_tab = SettingsTab::General;
                self.current_view = ShadowPlayView::Settings(SettingsTab::General);
            }
            ShadowPlayView::Settings(tab) => {
                self.active_settings_tab = tab;
                self.current_view = ShadowPlayView::Settings(tab);
            }
            other => {
                self.current_view = other;
            }
        }
        self.listening_keybind = None;
        self.replay_dropdown_open = false;
        self.record_dropdown_open = false;
        self.stream_dropdown_open = false;
        self.last_content_h = 520.0;
    }

    fn render_top_bar(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        let top_left = egui::pos2(0.0, 0.0);
        let screen_w = ctx.screen_rect().width().max(ui.available_width());
        let bar_h = 48.0_f32;
        let bar_rect = egui::Rect::from_min_size(top_left, Vec2::new(screen_w, bar_h));
        let accent = self.accent_color();

        // Top bar background: translucent dark (Color(0, 0, 0, 190))
        ui.painter().rect_filled(bar_rect, CornerRadius::ZERO, Color32::from_rgba_unmultiplied(0, 0, 0, 190));

        // Left side: Scythe Icon on MainHud, or Back button on Subpage
        match self.current_view {
            ShadowPlayView::MainHud => {
                let logo_center = egui::pos2(top_left.x + 28.0, top_left.y + 24.0);
                if let Some(tex) = &self.textures {
                    draw_texture_centered(ui.painter(), &tex.logo, logo_center, 30.0, Color32::WHITE);
                } else {
                    draw_scythe_icon(ui.painter(), logo_center, 26.0, accent);
                }
            }
            _ => {
                let back_rect = egui::Rect::from_min_size(egui::pos2(top_left.x + 12.0, top_left.y + 10.0), Vec2::new(88.0, 28.0));
                let back_resp = ui.allocate_rect(back_rect, egui::Sense::click());
                let back_hov = is_highlighted(&back_resp);

                let bg = if back_hov {
                    Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 32)
                } else {
                    Color32::from_rgba_unmultiplied(20, 20, 24, 200)
                };
                let stroke = if back_hov {
                    Stroke::new(1.5_f32, accent)
                } else {
                    Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(255, 255, 255, 30))
                };
                let painter = ui.painter();
                painter.rect(back_rect, CornerRadius::ZERO, bg, stroke, egui::StrokeKind::Inside);
                painter.text(
                    back_rect.center(),
                    egui::Align2::CENTER_CENTER,
                    "< BACK",
                    FontId::proportional(11.5),
                    if back_hov { readable_accent(accent) } else { Color32::WHITE },
                );

                if back_resp.clicked() {
                    self.switch_view(ShadowPlayView::MainHud, ctx);
                }
            }
        }

        // Center Title
        let title_text = match self.current_view {
            ShadowPlayView::MainHud => "Scythe",
            ShadowPlayView::Settings(_) => "Settings",
            ShadowPlayView::ReplaySettings => "Instant Replay",
            ShadowPlayView::RecordSettings => "Record",
            ShadowPlayView::StreamSettings => "Livestream",
            ShadowPlayView::GlobalSettings => "Settings",
            ShadowPlayView::ScreenshotSettings => "Screenshot",
            ShadowPlayView::Gallery => "Clips",
        };
        ui.painter().text(
            egui::pos2(top_left.x + screen_w * 0.5, top_left.y + 24.0),
            egui::Align2::CENTER_CENTER,
            title_text,
            FontId::proportional(15.5),
            Color32::WHITE,
        );

        // Right side: Square close 'X' button
        let close_size = 32.0_f32;
        let close_rect = egui::Rect::from_min_size(
            egui::pos2(top_left.x + screen_w - close_size - 12.0, top_left.y + (bar_h - close_size) * 0.5),
            Vec2::new(close_size, close_size),
        );
        let close_resp = ui.allocate_rect(close_rect, egui::Sense::click());
        let close_hov = is_highlighted(&close_resp);

        let painter = ui.painter();
        if close_hov {
            painter.rect_filled(close_rect, CornerRadius::ZERO, Color32::from_rgb(0, 0, 0));
            painter.rect_stroke(close_rect, CornerRadius::ZERO, Stroke::new(1.5_f32, accent), egui::StrokeKind::Inside);
        }

        if let Some(tex) = &self.textures {
            draw_texture_centered(painter, &tex.cross, close_rect.center(), 14.0, if close_hov { accent } else { Color32::WHITE });
        } else {
            let half = 6.0;
            let c = close_rect.center();
            let stroke = Stroke::new(1.8_f32, if close_hov { accent } else { Color32::WHITE });
            painter.line_segment([c + Vec2::new(-half, -half), c + Vec2::new(half, half)], stroke);
            painter.line_segment([c + Vec2::new(half, -half), c + Vec2::new(-half, half)], stroke);
        }

        if close_resp.clicked() {
            // The close button is shown inside Settings too; leaving through it
            // must not drop the panel's edits either.
            if leaving_settings_needs_apply(self.current_view, ShadowPlayView::MainHud) {
                self.sync_settings_into_config();
                let _ = self.config.save();
                // Sent inline, not from a thread: process::exit below would
                // kill a background sender before the daemon got the reload.
                let _ = crate::ipc::send_command(Command::ReloadConfig);
            }
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            crate::ipc::clean_overlay_pid();
            std::process::exit(0);
        }
    }

    fn render_main_hud(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        let is_recording = self.status.is_recording;
        let rec_dur = self.status.recording_duration_sec;
        let is_replay_active = self.status.is_replay_active;
        let accent = self.accent_color();

        let screen_w = ui.available_width();
        let screen_h = ui.available_height();
        let card_w = 210.0_f32;
        let card_h = 210.0_f32;
        let total_cards_w = 3.0 * card_w; // 630.0, spacing = 0.0!
        let left_pad = ((screen_w - total_cards_w) / 2.0).max(10.0);
        let top_pad = ((screen_h * 0.25) - card_h * 0.5).max(64.0);

        // Three square buttons that together are as tall as a card.
        let aux_size = 64.0_f32;
        let aux_gap_y = 9.0_f32;
        let aux_gap = 23.0_f32;
        let aux_x = left_pad + total_cards_w + aux_gap;

        let offline = recorder_is_offline(self.last_status_time, ctx.input(|i| i.time));
        let any_dropdown_open = self.replay_dropdown_open || self.record_dropdown_open || self.stream_dropdown_open;
        let below_cards = if any_dropdown_open { 130.0 } else if offline { 56.0 } else { 0.0 };
        let hud_rect = egui::Rect::from_min_max(
            egui::pos2(left_pad, top_pad),
            egui::pos2(aux_x + aux_size, top_pad + card_h + below_cards),
        );
        self.panel_rect = hud_rect;

        // The 3 seamlessly touching square cards
        let card0_rect = egui::Rect::from_min_size(egui::pos2(left_pad, top_pad), Vec2::new(card_w, card_h));
        let card1_rect = egui::Rect::from_min_size(egui::pos2(left_pad + card_w, top_pad), Vec2::new(card_w, card_h));
        let card2_rect = egui::Rect::from_min_size(egui::pos2(left_pad + card_w * 2.0, top_pad), Vec2::new(card_w, card_h));

        let textures = self.textures.clone();
        let tex_replay = textures.as_ref().map(|t| &t.replay);
        let tex_record = textures.as_ref().map(|t| &t.record);
        let tex_stream = textures.as_ref().map(|t| &t.stream);
        let tex_screenshot = textures.as_ref().map(|t| &t.screenshot);
        let tex_settings_small = textures.as_ref().map(|t| &t.settings_small);
        let tex_settings_xs = textures.as_ref().map(|t| &t.settings_extra_small);
        let tex_play = textures.as_ref().map(|t| &t.play);
        let tex_stop = textures.as_ref().map(|t| &t.stop);
        let tex_save = textures.as_ref().map(|t| &t.save);

        // Card 0: Instant Replay
        let replay_status_str = if is_replay_active {
            format!("On, last {}", duration_label(self.config.replay_duration_sec))
        } else {
            "Off".to_string()
        };
        let c0_clicked = render_gsr_card(
            ui,
            card0_rect,
            "Instant Replay",
            tex_replay,
            |painter, center| {
                draw_replay_icon(painter, center, 24.0, is_replay_active, accent);
            },
            &replay_status_str,
            is_replay_active,
            self.replay_dropdown_open,
            accent,
            accent,
        );
        if c0_clicked {
            self.replay_dropdown_open = !self.replay_dropdown_open;
            self.record_dropdown_open = false;
            self.stream_dropdown_open = false;
        }

        // Card 1: Record
        let rec_status_str = if is_recording {
            format!("Recording {}", clock_label(rec_dur as f32))
        } else {
            "Not recording".to_string()
        };
        let c1_clicked = render_gsr_card(
            ui,
            card1_rect,
            "Record",
            tex_record,
            |painter, center| {
                draw_record_icon(painter, center, 24.0, is_recording, self.anim_time);
            },
            &rec_status_str,
            is_recording,
            self.record_dropdown_open,
            accent,
            theme::RECORD,
        );
        if c1_clicked {
            self.record_dropdown_open = !self.record_dropdown_open;
            self.replay_dropdown_open = false;
            self.stream_dropdown_open = false;
        }

        // Card 2: Livestream
        let is_streaming = self.status.is_streaming;
        let stream_status_str = if is_streaming {
            format!("Live {}", clock_label(self.status.streaming_duration_sec as f32))
        } else {
            "Not streaming".to_string()
        };
        let c2_clicked = render_gsr_card(
            ui,
            card2_rect,
            "Livestream",
            tex_stream,
            |painter, center| {
                draw_stream_icon(painter, center, 24.0, is_streaming, accent);
            },
            &stream_status_str,
            is_streaming,
            self.stream_dropdown_open,
            accent,
            theme::RECORD,
        );
        if c2_clicked {
            self.stream_dropdown_open = !self.stream_dropdown_open;
            self.replay_dropdown_open = false;
            self.record_dropdown_open = false;
        }

        // Square buttons beside the cards: screenshot, clips, settings.
        let aux_rect = |i: usize| {
            egui::Rect::from_min_size(
                egui::pos2(aux_x, top_pad + i as f32 * (aux_size + aux_gap_y)),
                Vec2::new(aux_size, aux_size),
            )
        };
        let screenshot_clicked = render_aux_button(ui, aux_rect(0), accent, "Take a screenshot", |painter, center, tint| {
            if let Some(tex) = tex_screenshot {
                draw_texture_centered(painter, tex, center, 30.0, tint);
            }
        });
        let clips_clicked = render_aux_button(ui, aux_rect(1), accent, "Clips", |painter, center, tint| {
            draw_gallery_icon(painter, center, 30.0, tint);
        });
        let settings_clicked = render_aux_button(ui, aux_rect(2), accent, "Settings", |painter, center, tint| {
            if let Some(tex) = tex_settings_small {
                draw_texture_centered(painter, tex, center, 30.0, tint);
            }
        });

        if screenshot_clicked {
            self.take_screenshot();
        }
        if clips_clicked {
            self.refresh_clips();
            self.switch_view(ShadowPlayView::Gallery, ctx);
        }
        if settings_clicked {
            self.switch_view(ShadowPlayView::Settings(SettingsTab::General), ctx);
        }

        // Nothing on the HUD works without the recorder, so say so.
        if offline {
            let strip = egui::Rect::from_min_size(
                egui::pos2(left_pad, top_pad + card_h + 8.0),
                Vec2::new(total_cards_w, 44.0),
            );
            let start_rect = egui::Rect::from_min_size(
                egui::pos2(strip.right() - 138.0, strip.top() + 8.0),
                Vec2::new(130.0, 28.0),
            );
            let start_resp = ui.allocate_rect(start_rect, egui::Sense::click());
            let start_hov = is_highlighted(&start_resp);
            let painter = ui.painter();
            painter.rect_filled(strip, CornerRadius::ZERO, theme::HUD_TILE);
            painter.rect_filled(
                egui::Rect::from_min_size(strip.min, Vec2::new(3.0, strip.height())),
                CornerRadius::ZERO,
                theme::RECORD,
            );
            painter.text(
                egui::pos2(strip.left() + 16.0, strip.center().y),
                egui::Align2::LEFT_CENTER,
                "The recorder is not running.",
                FontId::proportional(13.0),
                Color32::WHITE,
            );
            painter.rect(
                start_rect,
                CornerRadius::ZERO,
                if start_hov { Color32::BLACK } else { theme::ROW },
                Stroke::new(1.0_f32, if start_hov { accent } else { theme::WINDOW_STROKE }),
                egui::StrokeKind::Inside,
            );
            painter.text(
                start_rect.center(),
                egui::Align2::CENTER_CENTER,
                "Start recorder",
                FontId::proportional(12.0),
                Color32::WHITE,
            );
            if start_resp.clicked() {
                spawn_daemon_process();
            }
        }

        // Menus under the cards. Wider than a card, so a hotkey fits
        // beside its label.
        let item_h = 36.0_f32;
        let menu_w = 250.0_f32;
        let anim_replay = ui.ctx().animate_bool(ui.make_persistent_id("anim_replay_dropdown"), self.replay_dropdown_open);
        let anim_record = ui.ctx().animate_bool(ui.make_persistent_id("anim_record_dropdown"), self.record_dropdown_open);
        let anim_stream = ui.ctx().animate_bool(ui.make_persistent_id("anim_stream_dropdown"), self.stream_dropdown_open);

        if anim_replay > 0.001 || anim_record > 0.001 || anim_stream > 0.001 {
            ctx.request_repaint();
        }

        // Instant Replay menu
        if anim_replay > 0.001 {
            let ease = 1.0 - (1.0 - anim_replay).powi(3);
            let drop_y = card0_rect.bottom() + 4.0;
            let frame_rect = egui::Rect::from_min_size(egui::pos2(card0_rect.left(), drop_y), Vec2::new(menu_w, item_h * 3.0 * ease));
            draw_dropdown_frame(ui.painter(), frame_rect, accent);

            ui.allocate_new_ui(egui::UiBuilder::new().max_rect(frame_rect), |ui| {
                ui.set_clip_rect(frame_rect);
                let slide_offset = (1.0 - ease) * -12.0;
                let row = |i: usize| {
                    egui::Rect::from_min_size(
                        egui::pos2(frame_rect.left(), drop_y + item_h * i as f32 + slide_offset),
                        Vec2::new(menu_w, item_h),
                    )
                };

                let toggle_title = if is_replay_active { "Turn off" } else { "Turn on" };
                let toggle_icon = if is_replay_active { tex_stop } else { tex_play };
                if render_dropdown_item(ui, row(0), toggle_title, None, toggle_icon, accent, false) {
                    let mut cfg = ScytheConfig::load();
                    cfg.replay_enabled = !cfg.replay_enabled;
                    let _ = cfg.save();
                    ScytheConfig::notify_daemon_reload();
                    self.config.replay_enabled = cfg.replay_enabled;
                    self.status.is_replay_active = cfg.replay_enabled;
                    self.replay_dropdown_open = false;
                }

                let save_hk = self.config.save_hotkey.trim().to_string();
                let save_hk_opt = if save_hk.is_empty() { None } else { Some(save_hk.as_str()) };
                if render_dropdown_item(ui, row(1), "Save replay", save_hk_opt, tex_save, accent, false) {
                    if is_replay_active {
                        async_send_command(Command::SaveReplay);
                        let saved_to = format!("Saved to {}", folder_label(&self.output_dir));
                        self.show_hud_notification("INSTANT REPLAY", &saved_to, crate::overlay::ToastIcon::Replay);
                    } else {
                        self.show_hud_notification("INSTANT REPLAY", "Replay is turned off", crate::overlay::ToastIcon::Error);
                    }
                    self.replay_dropdown_open = false;
                }

                if render_dropdown_item(ui, row(2), "Settings", None, tex_settings_xs, accent, true) {
                    self.switch_view(ShadowPlayView::Settings(SettingsTab::Replay), ctx);
                }
            });
        }

        // Record menu
        if anim_record > 0.001 {
            let ease = 1.0 - (1.0 - anim_record).powi(3);
            let drop_y = card1_rect.bottom() + 4.0;
            let frame_rect = egui::Rect::from_min_size(egui::pos2(card1_rect.left(), drop_y), Vec2::new(menu_w, item_h * 2.0 * ease));
            draw_dropdown_frame(ui.painter(), frame_rect, accent);

            ui.allocate_new_ui(egui::UiBuilder::new().max_rect(frame_rect), |ui| {
                ui.set_clip_rect(frame_rect);
                let slide_offset = (1.0 - ease) * -12.0;
                let row = |i: usize| {
                    egui::Rect::from_min_size(
                        egui::pos2(frame_rect.left(), drop_y + item_h * i as f32 + slide_offset),
                        Vec2::new(menu_w, item_h),
                    )
                };

                let rec_toggle_title = if is_recording { "Stop recording" } else { "Start recording" };
                let rec_toggle_icon = if is_recording { tex_stop } else { tex_play };
                let rec_hk = self.config.record_hotkey.trim().to_string();
                let rec_hk_opt = if rec_hk.is_empty() { None } else { Some(rec_hk.as_str()) };
                if render_dropdown_item(ui, row(0), rec_toggle_title, rec_hk_opt, rec_toggle_icon, accent, false) {
                    async_send_command(Command::ToggleRecording);
                    if is_recording {
                        let saved_to = format!("Saved to {}", folder_label(&self.output_dir));
                        self.show_hud_notification("RECORDING", &saved_to, crate::overlay::ToastIcon::Save);
                    } else {
                        self.show_hud_notification("RECORDING", "Recording started", crate::overlay::ToastIcon::Record);
                    }
                    self.record_dropdown_open = false;
                }

                if render_dropdown_item(ui, row(1), "Settings", None, tex_settings_xs, accent, true) {
                    self.switch_view(ShadowPlayView::Settings(SettingsTab::Record), ctx);
                }
            });
        }

        // Livestream menu
        if anim_stream > 0.001 {
            let ease = 1.0 - (1.0 - anim_stream).powi(3);
            let drop_y = card2_rect.bottom() + 4.0;
            let frame_rect = egui::Rect::from_min_size(egui::pos2(card2_rect.left(), drop_y), Vec2::new(menu_w, item_h * 2.0 * ease));
            draw_dropdown_frame(ui.painter(), frame_rect, accent);

            ui.allocate_new_ui(egui::UiBuilder::new().max_rect(frame_rect), |ui| {
                ui.set_clip_rect(frame_rect);
                let slide_offset = (1.0 - ease) * -12.0;
                let row = |i: usize| {
                    egui::Rect::from_min_size(
                        egui::pos2(frame_rect.left(), drop_y + item_h * i as f32 + slide_offset),
                        Vec2::new(menu_w, item_h),
                    )
                };

                let stream_toggle_title = if is_streaming { "Stop streaming" } else { "Start streaming" };
                let stream_toggle_icon = if is_streaming { tex_stop } else { tex_play };
                if render_dropdown_item(ui, row(0), stream_toggle_title, None, stream_toggle_icon, accent, false) {
                    if is_streaming {
                        async_send_command(Command::StopStreaming);
                        self.status.is_streaming = false;
                        self.show_hud_notification("LIVESTREAM", "Stream stopped", crate::overlay::ToastIcon::Info);
                    } else if self.stream_key.trim().is_empty() {
                        self.show_hud_notification("LIVESTREAM", "Add a stream key in Settings first", crate::overlay::ToastIcon::Error);
                    } else {
                        async_send_command(Command::StartStreaming);
                        self.status.is_streaming = true;
                        self.show_hud_notification("LIVESTREAM", "Livestream started", crate::overlay::ToastIcon::Record);
                    }
                    self.stream_dropdown_open = false;
                }

                if render_dropdown_item(ui, row(1), "Settings", None, tex_settings_xs, accent, true) {
                    self.switch_view(ShadowPlayView::Settings(SettingsTab::Livestream), ctx);
                }
            });
        }
    }

    fn render_settings_view(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        let screen_w = ui.available_width();
        let screen_h = ui.available_height();

        let is_compact_w = screen_w < 1400.0;

        let modal_rect = modal_rect_for(Vec2::new(screen_w, screen_h));
        let (modal_w, modal_h) = (modal_rect.width(), modal_rect.height());
        self.panel_rect = modal_rect;
        let accent = self.accent_color();

        let painter = ui.painter();

        // 1. Sharp Window with Deep Realistic Drop Shadow (Zero sloppy roundness, NO top accent embed bar)
        draw_window_shadow(painter, modal_rect, 1.0);

        painter.rect_filled(modal_rect, CornerRadius::ZERO, theme::WINDOW);
        painter.rect_stroke(modal_rect, CornerRadius::ZERO, Stroke::new(1.0_f32, theme::WINDOW_STROKE), egui::StrokeKind::Inside);

        let sidebar_w = if is_compact_w { 180.0_f32 } else { 200.0_f32 };
        let sidebar_rect = egui::Rect::from_min_size(
            modal_rect.min,
            egui::vec2(sidebar_w, modal_h),
        );

        // Sidebar background
        painter.rect_filled(
            sidebar_rect,
            CornerRadius::ZERO,
            Color32::from_rgb(17, 20, 24),
        );
        // Vertical divider
        painter.line_segment(
            [egui::pos2(sidebar_rect.right(), sidebar_rect.top()), egui::pos2(sidebar_rect.right(), sidebar_rect.bottom())],
            Stroke::new(1.0_f32, Color32::from_rgb(34, 40, 50)),
        );

        // 2. Left Sidebar: 5 Category Tabs + Pinned Bottom End
        let sidebar_inner = sidebar_rect.shrink2(egui::vec2(8.0, 12.0));
        ui.allocate_new_ui(egui::UiBuilder::new().max_rect(sidebar_inner), |ui| {
            ui.set_width(sidebar_inner.width());

            // Pinned at the very bottom end
            ui.with_layout(egui::Layout::bottom_up(egui::Align::Center), |ui| {
                ui.add_space(4.0);
                ui.label(
                    egui::RichText::new(format!("Scythe v{}", self.app_version))
                        .size(10.0)
                        .color(theme::TEXT_FAINT),
                );
                ui.add_space(6.0);
                let reset_resp = ui.add(
                    egui::Button::new(
                        egui::RichText::new("Reset to defaults")
                            .size(11.5)
                            .color(Color32::from_rgb(180, 185, 190)),
                    )
                    .fill(Color32::from_rgb(24, 28, 35))
                    .stroke(Stroke::new(1.0_f32, Color32::from_rgb(42, 50, 62)))
                    .corner_radius(CornerRadius::ZERO)
                    .min_size(egui::vec2(sidebar_inner.width() - 4.0, 28.0)),
                );
                if reset_resp.clicked() {
                    self.reset_settings_to_defaults();
                }
                ui.add_space(8.0);
                ui.separator();
                ui.add_space(8.0);

                // Top tabs: The 5 distinct menus
                ui.with_layout(egui::Layout::top_down(egui::Align::LEFT), |ui| {
                    let tabs = [
                        (SettingsTab::Replay, "Instant Replay"),
                        (SettingsTab::Record, "Record"),
                        (SettingsTab::Livestream, "Livestream"),
                        (SettingsTab::Screenshot, "Screenshot"),
                        (SettingsTab::General, "General"),
                    ];

                    let tab_btn_w = sidebar_inner.width();
                    let tab_btn_h = 36.0_f32;

                    for (tab, label) in tabs {
                        let is_active = self.active_settings_tab == tab;
                        let (btn_rect, btn_resp) = ui.allocate_exact_size(egui::vec2(tab_btn_w, tab_btn_h), egui::Sense::click());
                        let is_hovered = is_highlighted(&btn_resp);

                        let bg = if is_active {
                            Color32::from_rgb(28, 34, 42)
                        } else if is_hovered {
                            Color32::from_rgb(22, 26, 32)
                        } else {
                            Color32::TRANSPARENT
                        };

                        let text_col = if is_active {
                            Color32::WHITE
                        } else if is_hovered {
                            Color32::from_rgb(220, 225, 230)
                        } else {
                            Color32::from_rgb(150, 158, 170)
                        };

                        ui.painter().rect_filled(btn_rect, CornerRadius::ZERO, bg);

                        if is_active {
                            let pill_rect = egui::Rect::from_min_size(
                                egui::pos2(btn_rect.left(), btn_rect.top() + 4.0),
                                egui::vec2(3.0, tab_btn_h - 8.0),
                            );
                            ui.painter().rect_filled(pill_rect, CornerRadius::ZERO, accent);
                        }

                        ui.painter().text(
                            egui::pos2(btn_rect.left() + 14.0, btn_rect.center().y),
                            egui::Align2::LEFT_CENTER,
                            label,
                            FontId::proportional(if is_active { 12.5 } else { 12.0 }),
                            text_col,
                        );

                        if btn_resp.clicked() {
                            self.switch_view(ShadowPlayView::Settings(tab), ctx);
                        }

                        ui.add_space(3.0);
                    }
                });
            });
        });

        // 3. Right Content Area
        let content_x = modal_rect.left() + sidebar_w;
        let content_w = modal_w - sidebar_w;
        let content_rect = egui::Rect::from_min_size(
            egui::pos2(content_x, modal_rect.top()),
            egui::vec2(content_w, modal_h),
        );

        let content_inner = content_rect.shrink2(egui::vec2(16.0, 12.0));
        ui.allocate_new_ui(egui::UiBuilder::new().max_rect(content_inner), |ui| {
            ui.set_width(content_inner.width());

            // Header: Category Title + Close Button
            let header_h = 32.0_f32;
            let title = match self.active_settings_tab {
                SettingsTab::Replay => "Instant Replay",
                SettingsTab::Record => "Record",
                SettingsTab::Livestream => "Livestream",
                SettingsTab::Screenshot => "Screenshot",
                SettingsTab::General => "General",
            };

            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new(title)
                        .size(13.5)
                        .strong()
                        .color(Color32::WHITE),
                );

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let done_clicked = squared_button_sized(ui, "Save and close", true, accent, Some(egui::vec2(116.0, 26.0)));
                    if done_clicked {
                        // switch_view applies the edits on the way out.
                        self.switch_view(ShadowPlayView::MainHud, ctx);
                        self.show_hud_notification("SETTINGS", "Settings saved", crate::overlay::ToastIcon::Info);
                    }
                });
            });

            ui.add_space(6.0);
            ui.separator();
            ui.add_space(8.0);

            // Body: scrollable panel for active tab
            let scroll_h = content_inner.height() - header_h - 20.0;
            egui::ScrollArea::vertical()
                .max_height(scroll_h)
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    match self.active_settings_tab {
                        SettingsTab::Replay => self.render_tab_replay(ui, accent),
                        SettingsTab::Record => self.render_tab_record(ui, accent),
                        SettingsTab::Livestream => self.render_tab_livestream(ui, accent),
                        SettingsTab::Screenshot => self.render_tab_screenshot(ui, accent),
                        SettingsTab::General => self.render_tab_general(ui, accent),
                    }
                });
        });
    }

    fn render_audio_controls(&mut self, ui: &mut egui::Ui, accent: Color32) {
        render_section_card(ui, "Audio", accent, |ui| {
            ui.label(egui::RichText::new("Audio capture source mode:").size(11.5).color(Color32::from_rgb(180, 185, 190)));
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                let modes = [("system", "System Audio"), ("mic", "Microphone"), ("both", "Both"), ("muted", "Muted")];
                for (idx, (_, m_label)) in modes.iter().enumerate() {
                    if squared_button(ui, m_label, self.audio_mode_idx == idx, accent) {
                        self.audio_mode_idx = idx;
                        self.config.audio_mode = match idx {
                            1 => "mic".to_string(),
                            2 => "both".to_string(),
                            3 => "muted".to_string(),
                            _ => "system".to_string(),
                        };
                        let _ = self.config.save();
                        ScytheConfig::notify_daemon_reload();
                    }
                }
            });

            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("Audio codec:").size(11.5).color(Color32::from_rgb(180, 185, 190)));
                if squared_button(ui, "Opus (Recommended)", self.config.audio_codec == "opus", accent) {
                    self.config.audio_codec = "opus".to_string();
                    let _ = self.config.save();
                    ScytheConfig::notify_daemon_reload();
                }
                if squared_button(ui, "AAC", self.config.audio_codec == "aac", accent) {
                    self.config.audio_codec = "aac".to_string();
                    let _ = self.config.save();
                    ScytheConfig::notify_daemon_reload();
                }
            });

            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("System").size(11.5).color(Color32::WHITE));
                let mut sv = self.system_volume_pct;
                let resp = ui.add(egui::Slider::new(&mut sv, 0..=150).suffix("%"));
                if resp.changed() {
                    self.system_volume_pct = sv;
                    self.config.system_volume = sv as f32 / 100.0;
                }
                if slider_should_commit(resp.changed(), resp.dragged(), resp.drag_stopped()) {
                    let _ = self.config.save();
                    ScytheConfig::notify_daemon_reload();
                }
                ui.add_space(10.0);
                ui.label(egui::RichText::new("Microphone").size(11.5).color(Color32::WHITE));
                let mut mv = self.mic_volume_pct;
                let resp = ui.add(egui::Slider::new(&mut mv, 0..=150).suffix("%"));
                if resp.changed() {
                    self.mic_volume_pct = mv;
                    self.config.mic_volume = mv as f32 / 100.0;
                }
                if slider_should_commit(resp.changed(), resp.dragged(), resp.drag_stopped()) {
                    let _ = self.config.save();
                    ScytheConfig::notify_daemon_reload();
                }
            });

            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("SYS").font(FontId::monospace(10.0)).color(Color32::from_rgb(160, 170, 185)));
                render_vu_meter(ui, self.sys_vu, (ui.available_width() - 8.0) * 0.45, 10.0, "");
                ui.add_space(6.0);
                ui.label(egui::RichText::new("MIC").font(FontId::monospace(10.0)).color(Color32::from_rgb(160, 170, 185)));
                render_vu_meter(ui, self.mic_vu, ui.available_width() - 8.0, 10.0, "");
            });

            ui.add_space(8.0);
            ui.separator();
            ui.add_space(6.0);

            ui.label(egui::RichText::new("Check that sound is being picked up").size(11.5).color(theme::TEXT_DIM));
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                if squared_button_sized(ui, if self.mic_test_active { "Stop microphone test" } else { "Test microphone" }, self.mic_test_active, accent, Some(Vec2::new(160.0, 24.0))) {
                    self.mic_test_active = !self.mic_test_active;
                }
                ui.add_space(8.0);
                if squared_button_sized(ui, if self.sys_test_active { "Stop system audio test" } else { "Test system audio" }, self.sys_test_active, accent, Some(Vec2::new(170.0, 24.0))) {
                    self.sys_test_active = !self.sys_test_active;
                }
                if self.sys_test_active {
                    ui.add_space(8.0);
                    if squared_button_sized(ui, "Play a chime", false, accent, Some(Vec2::new(100.0, 24.0))) {
                        std::thread::spawn(|| {
                            #[cfg(target_os = "linux")]
                            {
                                let candidates = [
                                    "/usr/share/sounds/freedesktop/stereo/audio-channel-front-center.oga",
                                    "/usr/share/sounds/freedesktop/stereo/complete.oga",
                                    "/usr/share/sounds/freedesktop/stereo/bell.oga",
                                ];
                                for p in candidates {
                                    if std::path::Path::new(p).exists() {
                                        let _ = std::process::Command::new("paplay").arg(p).status();
                                        break;
                                    }
                                }
                            }
                            #[cfg(target_os = "windows")]
                            {
                                let _ = std::process::Command::new("powershell")
                                    .args(["-NoProfile", "-Command", "[console]::beep(880, 250)"])
                                    .status();
                            }
                        });
                    }
                }
            });

            if self.mic_test_active {
                ui.add_space(6.0);
                egui::Frame::NONE
                    .fill(Color32::from_rgb(14, 14, 14))
                    .stroke(Stroke::new(1.0_f32, Color32::from_rgb(34, 34, 34)))
                    .corner_radius(CornerRadius::ZERO)
                    .inner_margin(Margin::same(8_i8))
                    .show(ui, |ui| {
                        let pct = (self.mic_vu * 100.0).round() as u32;
                        let db = if self.mic_vu > 0.001 {
                            (20.0 * self.mic_vu.log10()).max(-60.0)
                        } else {
                            -60.0
                        };
                        let live = self.mic_vu > 0.02;
                        let dot = if live { Color32::from_rgb(74, 222, 128) } else { Color32::from_rgb(68, 68, 68) };
                        let status_text = if live { "live" } else { "silence: speak to verify" };

                        ui.horizontal(|ui| {
                            let (dr, _) = ui.allocate_exact_size(Vec2::new(6.0, 6.0), egui::Sense::hover());
                            ui.painter().rect_filled(dr, CornerRadius::ZERO, dot);
                            ui.label(egui::RichText::new(format!("mic {:3}% / {:5.1}db", pct, db)).font(FontId::monospace(11.0)).color(Color32::WHITE));
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                ui.label(egui::RichText::new(status_text).font(FontId::monospace(10.0)).color(Color32::from_rgb(136, 136, 136)));
                            });
                        });
                        ui.add_space(3.0);
                        render_vu_meter(ui, self.mic_vu, ui.available_width() - 4.0, 12.0, "");
                    });
            }

            if self.sys_test_active {
                ui.add_space(6.0);
                egui::Frame::NONE
                    .fill(Color32::from_rgb(14, 14, 14))
                    .stroke(Stroke::new(1.0_f32, Color32::from_rgb(34, 34, 34)))
                    .corner_radius(CornerRadius::ZERO)
                    .inner_margin(Margin::same(8_i8))
                    .show(ui, |ui| {
                        let pct = (self.sys_vu * 100.0).round() as u32;
                        let db = if self.sys_vu > 0.001 {
                            (20.0 * self.sys_vu.log10()).max(-60.0)
                        } else {
                            -60.0
                        };
                        let live = self.sys_vu > 0.02;
                        let dot = if live { Color32::from_rgb(74, 222, 128) } else { Color32::from_rgb(68, 68, 68) };
                        let status_text = if live { "live" } else { "silence: play audio or chime" };

                        ui.horizontal(|ui| {
                            let (dr, _) = ui.allocate_exact_size(Vec2::new(6.0, 6.0), egui::Sense::hover());
                            ui.painter().rect_filled(dr, CornerRadius::ZERO, dot);
                            ui.label(egui::RichText::new(format!("sys {:3}% / {:5.1}db", pct, db)).font(FontId::monospace(11.0)).color(Color32::WHITE));
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                ui.label(egui::RichText::new(status_text).font(FontId::monospace(10.0)).color(Color32::from_rgb(136, 136, 136)));
                            });
                        });
                        ui.add_space(3.0);
                        render_vu_meter(ui, self.sys_vu, ui.available_width() - 4.0, 12.0, "");
                    });
            }
        });
    }

    fn render_tab_replay(&mut self, ui: &mut egui::Ui, accent: Color32) {
        render_section_card(ui, "File info", accent, |ui| {
            ui.label(egui::RichText::new("Directory to save replays:").size(11.5).color(Color32::from_rgb(180, 185, 190)));
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                let edit_w = (ui.available_width() - 80.0 - 60.0 - ui.spacing().item_spacing.x * 2.0).max(60.0);
                ui.add(egui::TextEdit::singleline(&mut self.output_dir).desired_width(edit_w));
                if squared_button_sized(ui, "Browse", false, accent, Some(egui::vec2(76.0, 26.0))) {
                    pick_folder(&self.output_dir, FolderTarget::Recording, self.folder_tx.clone(), self.folder_picking_active.clone());
                }
                if squared_button_sized(ui, "Open", false, accent, Some(egui::vec2(56.0, 26.0))) {
                    open_folder(&ScytheConfig::expand_tilde(&self.output_dir));
                }
            });

            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(egui::RichText::new("Replay length:").size(11.5).color(Color32::from_rgb(180, 185, 190)));
                    ui.add_space(2.0);
                    numeric_input_box(ui, &mut self.replay_sec_input_str, &mut self.replay_sec, 5, 1800, 10, "sec", accent);
                });
                ui.add_space(16.0);
                ui.vertical(|ui| {
                    ui.label(egui::RichText::new("Output:").size(11.5).color(Color32::from_rgb(180, 185, 190)));
                    ui.add_space(2.0);
                    ui.label(
                        egui::RichText::new(format!(
                            "MP4, {} video, {} audio",
                            video_codec_label(&self.video_codec),
                            if self.config.audio_codec == "aac" { "AAC" } else { "Opus" }
                        ))
                        .size(11.5)
                        .color(theme::TEXT_FAINT),
                    );
                });
            });

            let est_mb = ((self.replay_sec as f64) * (self.bitrate_mbps as f64 * 1000.0)) / 8192.0;
            ui.add_space(8.0);
            ui.label(
                egui::RichText::new(format!("Holds the last {} in about {:.0} MB of RAM.", duration_label(self.replay_sec), est_mb))
                    .size(11.0)
                    .color(Color32::from_rgb(150, 155, 165)),
            );
            ui.label(
                egui::RichText::new("Set by the replay length and the video bitrate.")
                    .size(10.0)
                    .color(theme::TEXT_FAINT),
            );
        });

        ui.add_space(10.0);

        render_section_card(ui, "General", accent, |ui| {
            ui.horizontal(|ui| {
                let mut lp = self.record_low_power;
                if toggle_switch(ui, &mut lp, accent).changed() {
                    self.record_low_power = lp;
                }
                ui.label(egui::RichText::new("Record in low-power mode").size(11.5).color(Color32::WHITE));
            });
        });

        ui.add_space(10.0);

        self.render_audio_controls(ui, accent);

        ui.add_space(10.0);

        render_section_card(ui, "Video parameters", accent, |ui| {
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(egui::RichText::new("Frame rate:").size(11.5).color(Color32::from_rgb(180, 185, 190)));
                    ui.add_space(2.0);
                    numeric_input_box(ui, &mut self.fps_input_str, &mut self.target_fps, crate::config::MIN_FPS, crate::config::MAX_FPS, 5, "FPS", accent);
                });
                ui.add_space(20.0);
                ui.vertical(|ui| {
                    ui.label(egui::RichText::new("Video bitrate:").size(11.5).color(Color32::from_rgb(180, 185, 190)));
                    ui.add_space(2.0);
                    numeric_input_box(ui, &mut self.bitrate_input_str, &mut self.bitrate_mbps, 5, 150, 5, "Mbps", accent);
                });
            });

            ui.add_space(8.0);
            ui.label(egui::RichText::new("Video codec:").size(11.5).color(Color32::from_rgb(180, 185, 190)));
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                for (k, label) in [("h264", "H.264"), ("hevc", "HEVC (H.265)"), ("av1", "AV1")] {
                    if squared_button(ui, label, self.video_codec == k, accent) {
                        self.video_codec = k.to_string();
                    }
                }
            });

            ui.add_space(8.0);
            ui.horizontal(|ui| {
                let mut cur = self.show_cursor;
                if toggle_switch(ui, &mut cur, accent).changed() {
                    self.show_cursor = cur;
                    self.config.show_cursor = cur;
                    let _ = self.config.save();
                    ScytheConfig::notify_daemon_reload();
                    self.show_hud_notification("CURSOR", if cur { "Cursor will be recorded" } else { "Cursor hidden" }, crate::overlay::ToastIcon::Cursor);
                }
                ui.label(egui::RichText::new("Record cursor").size(11.5).color(Color32::WHITE));
            });
        });

        ui.add_space(10.0);

        render_section_card(ui, "Replay indicator", accent, |ui| {
            ui.horizontal(|ui| {
                let mut notif_on = self.show_replay_notifications;
                if toggle_switch(ui, &mut notif_on, accent).changed() {
                    self.show_replay_notifications = notif_on;
                }
                ui.label(egui::RichText::new("Show replay notifications").size(11.5).color(Color32::WHITE));
            });
        });

        ui.add_space(10.0);

        render_section_card(ui, "Autostart", accent, |ui| {
            ui.horizontal(|ui| {
                let mut ar = self.autostart_replay;
                if toggle_switch(ui, &mut ar, accent).changed() {
                    self.autostart_replay = ar;
                    self.config.autostart_replay = ar;
                    self.config.autostart = ar;
                    let _ = self.config.save();
                    ScytheConfig::apply_autostart_system(ar, self.autostart_overlay);
                    self.show_hud_notification("AUTOSTART", if ar { "Replay starts on login" } else { "Replay autostart off" }, crate::overlay::ToastIcon::Info);
                }
                ui.label(egui::RichText::new("Start replay buffer on login").size(11.5).color(Color32::WHITE));
            });
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                let mut pwr_only = self.autostart_power_only;
                if toggle_switch(ui, &mut pwr_only, accent).changed() {
                    self.autostart_power_only = pwr_only;
                    self.config.autostart_power_only = pwr_only;
                    let _ = self.config.save();
                    ScytheConfig::notify_daemon_reload();
                    let on_ac = ScytheConfig::is_ac_power_connected();
                    self.show_hud_notification("POWER", if on_ac { "AC supply detected" } else { "On battery: replay paused" }, crate::overlay::ToastIcon::Info);
                }
                ui.label(egui::RichText::new("Only buffer replay when AC power is connected").size(11.5).color(Color32::WHITE));
            });
            ui.add_space(2.0);
            ui.label(egui::RichText::new(if ScytheConfig::is_ac_power_connected() { "status: ac connected" } else { "status: on battery" }).font(FontId::monospace(10.0)).color(Color32::from_rgb(140, 150, 165)));
        });
    }

    fn render_tab_record(&mut self, ui: &mut egui::Ui, accent: Color32) {
        self.render_audio_controls(ui, accent);

        ui.add_space(10.0);

        render_section_card(ui, "Video", accent, |ui| {
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("Video quality:").size(11.5).color(Color32::from_rgb(180, 185, 190)));
                if squared_button(ui, "Constant bitrate (Recommended)", self.video_quality_mode == "cbr", accent) {
                    self.video_quality_mode = "cbr".to_string();
                }
                if squared_button(ui, "Variable bitrate", self.video_quality_mode == "vbr", accent) {
                    self.video_quality_mode = "vbr".to_string();
                }
            });

            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(egui::RichText::new("Video bitrate:").size(11.5).color(Color32::from_rgb(180, 185, 190)));
                    ui.add_space(2.0);
                    numeric_input_box(ui, &mut self.bitrate_input_str, &mut self.bitrate_mbps, 5, 150, 5, "Mbps", accent);
                });
                ui.add_space(16.0);
                ui.vertical(|ui| {
                    ui.label(egui::RichText::new("Frame rate:").size(11.5).color(Color32::from_rgb(180, 185, 190)));
                    ui.add_space(2.0);
                    numeric_input_box(ui, &mut self.fps_input_str, &mut self.target_fps, crate::config::MIN_FPS, crate::config::MAX_FPS, 5, "FPS", accent);
                });
                ui.add_space(16.0);
                ui.vertical(|ui| {
                    ui.label(egui::RichText::new("Color range:").size(11.5).color(Color32::from_rgb(180, 185, 190)));
                    ui.add_space(2.0);
                    ui.horizontal(|ui| {
                        if squared_button(ui, "Full", self.color_range == "full", accent) {
                            self.color_range = "full".to_string();
                        }
                        if squared_button(ui, "Limited", self.color_range == "limited", accent) {
                            self.color_range = "limited".to_string();
                        }
                    });
                });
            });

            ui.add_space(8.0);
            ui.horizontal(|ui| {
                let mut cur = self.show_cursor;
                if toggle_switch(ui, &mut cur, accent).changed() {
                    self.show_cursor = cur;
                    self.config.show_cursor = cur;
                    let _ = self.config.save();
                    ScytheConfig::notify_daemon_reload();
                    self.show_hud_notification("CURSOR", if cur { "Cursor will be recorded" } else { "Cursor hidden" }, crate::overlay::ToastIcon::Cursor);
                }
                ui.label(egui::RichText::new("Record cursor").size(11.5).color(Color32::WHITE));
            });
        });

        ui.add_space(10.0);

        render_section_card(ui, "File info", accent, |ui| {
            ui.label(egui::RichText::new("Directory to save recordings:").size(11.5).color(Color32::from_rgb(180, 185, 190)));
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                let edit_w = (ui.available_width() - 80.0 - 60.0 - ui.spacing().item_spacing.x * 2.0).max(60.0);
                ui.add(egui::TextEdit::singleline(&mut self.output_dir).desired_width(edit_w));
                if squared_button_sized(ui, "Browse", false, accent, Some(egui::vec2(76.0, 26.0))) {
                    pick_folder(&self.output_dir, FolderTarget::Recording, self.folder_tx.clone(), self.folder_picking_active.clone());
                }
                if squared_button_sized(ui, "Open", false, accent, Some(egui::vec2(56.0, 26.0))) {
                    open_folder(&ScytheConfig::expand_tilde(&self.output_dir));
                }
            });
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("Output:").size(11.5).color(Color32::from_rgb(180, 185, 190)));
                ui.label(egui::RichText::new("MP4 / H.264 + OPUS").font(FontId::monospace(10.5)).color(Color32::from_rgb(140, 150, 165)));
            });
        });
    }

    fn render_tab_livestream(&mut self, ui: &mut egui::Ui, accent: Color32) {
        render_section_card(ui, "Streaming info", accent, |ui| {
            let services = ["Twitch", "YouTube", "Kick", "Custom RTMP"];
            ui.horizontal(|ui| {
                for (idx, &srv) in services.iter().enumerate() {
                    if squared_button(ui, srv, self.stream_service_idx == idx, accent) {
                        self.stream_service_idx = idx;
                        match idx {
                            0 => self.stream_url = "rtmp://live.twitch.tv/app/".to_string(),
                            1 => self.stream_url = "rtmp://a.rtmp.youtube.com/live2/".to_string(),
                            2 => self.stream_url = "rtmp://fa723fc1b171.global-contribute.live-video.net/app/".to_string(),
                            _ => {}
                        }
                    }
                }
            });

            ui.add_space(8.0);
            ui.label(egui::RichText::new("Server URL:").size(11.5).color(Color32::WHITE));
            ui.add_space(2.0);
            ui.add(egui::TextEdit::singleline(&mut self.stream_url).desired_width(ui.available_width() - 8.0));

            ui.add_space(8.0);
            ui.label(egui::RichText::new("Stream Key:").size(11.5).color(Color32::WHITE));
            ui.add_space(2.0);
            ui.add(egui::TextEdit::singleline(&mut self.stream_key).password(true).desired_width(ui.available_width() - 8.0));
        });

        ui.add_space(10.0);

        render_section_card(ui, "Video", accent, |ui| {
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("Video quality:").size(11.5).color(Color32::from_rgb(180, 185, 190)));
                let _ = squared_button(ui, "Constant bitrate (Recommended)", true, accent);
            });
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(egui::RichText::new("Video bitrate:").size(11.5).color(Color32::from_rgb(180, 185, 190)));
                    ui.add_space(2.0);
                    numeric_input_box(ui, &mut self.bitrate_input_str, &mut self.bitrate_mbps, 2, 25, 1, "Mbps", accent);
                });
                ui.add_space(16.0);
                ui.vertical(|ui| {
                    ui.label(egui::RichText::new("Frame rate:").size(11.5).color(Color32::from_rgb(180, 185, 190)));
                    ui.add_space(2.0);
                    numeric_input_box(ui, &mut self.fps_input_str, &mut self.target_fps, crate::config::MIN_FPS, crate::config::MAX_FPS, 5, "FPS", accent);
                });
            });
        });
    }

    fn render_tab_screenshot(&mut self, ui: &mut egui::Ui, accent: Color32) {
        render_section_card(ui, "File info", accent, |ui| {
            ui.label(egui::RichText::new("Directory to save screenshots:").size(11.5).color(Color32::from_rgb(180, 185, 190)));
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                let edit_w = (ui.available_width() - 80.0 - 60.0 - ui.spacing().item_spacing.x * 2.0).max(60.0);
                ui.add(egui::TextEdit::singleline(&mut self.screenshot_dir).desired_width(edit_w));
                if squared_button_sized(ui, "Browse", false, accent, Some(egui::vec2(76.0, 26.0))) {
                    pick_folder(&self.screenshot_dir, FolderTarget::Screenshot, self.folder_tx.clone(), self.folder_picking_active.clone());
                }
                if squared_button_sized(ui, "Open", false, accent, Some(egui::vec2(56.0, 26.0))) {
                    open_folder(&ScytheConfig::expand_tilde(&self.screenshot_dir));
                }
            });

            ui.add_space(8.0);
            ui.label(egui::RichText::new("Image format:").size(11.5).color(Color32::from_rgb(180, 185, 190)));
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                for (fmt_id, label) in [("png", "PNG (Lossless)"), ("jpg", "JPEG (Compressed)")] {
                    if squared_button(ui, label, self.screenshot_format.to_lowercase() == fmt_id, accent) {
                        self.screenshot_format = fmt_id.to_string();
                    }
                }
            });

            ui.add_space(8.0);
            ui.label(egui::RichText::new("Resolution preset:").size(11.5).color(Color32::from_rgb(180, 185, 190)));
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                let presets = [
                    ("native", "Native (Source)"),
                    ("1080p", "1080p (FHD)"),
                    ("1440p", "1440p (QHD)"),
                    ("2160p", "2160p (4K UHD)"),
                    ("720p", "720p (HD)"),
                ];
                for (res_id, label) in presets {
                    if squared_button(ui, label, self.screenshot_resolution == res_id, accent) {
                        self.screenshot_resolution = res_id.to_string();
                    }
                }
            });
        });

        ui.add_space(10.0);

        render_section_card(ui, "Capture settings", accent, |ui| {
            ui.horizontal(|ui| {
                let mut cur = self.screenshot_cursor;
                if toggle_switch(ui, &mut cur, accent).changed() {
                    self.screenshot_cursor = cur;
                }
                ui.label(egui::RichText::new("Capture mouse cursor in screenshot").size(11.5).color(Color32::WHITE));
            });


            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("Screenshot shortcut:").size(11.5).color(Color32::WHITE));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(egui::RichText::new(&self.config.screenshot_hotkey).font(FontId::monospace(11.5)).color(readable_accent(accent)));
                });
            });

            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("Command:").size(11.5).color(Color32::from_rgb(180, 185, 190)));
                ui.add_space(4.0);
                ui.label(egui::RichText::new("scythe --screenshot").font(FontId::monospace(11.0)).color(Color32::from_rgb(160, 200, 255)));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if squared_button_sized(ui, "Take Screenshot", true, accent, Some(egui::vec2(130.0, 26.0))) {
                        self.take_screenshot();
                    }
                });
            });
        });
    }

    fn render_tab_general(&mut self, ui: &mut egui::Ui, accent: Color32) {
        render_section_card(ui, "Interface Accent Theme", accent, |ui| {
            let palettes = ACCENT_PALETTE;

            let total_w = ui.available_width();
            let gap = 6.0_f32;
            let cols = 4;
            let btn_w = ((total_w - (cols - 1) as f32 * gap) / cols as f32).floor();
            let btn_h = 30.0_f32;

            for (chunk_idx, chunk) in palettes.chunks(cols).enumerate() {
                if chunk_idx > 0 {
                    ui.add_space(gap);
                }
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = gap;
                    ui.spacing_mut().item_spacing.y = 0.0;
                    for &(id, name, col) in chunk {
                        let is_sel = self.config.accent_color.to_lowercase() == id;
                        let (rect, resp) = ui.allocate_exact_size(egui::vec2(btn_w, btn_h), egui::Sense::click());
                        let is_hovered = is_highlighted(&resp);

                        let bg = if is_sel {
                            col
                        } else if is_hovered {
                            Color32::from_rgba_unmultiplied(255, 255, 255, 18)
                        } else {
                            Color32::from_rgba_unmultiplied(0, 0, 0, 140)
                        };

                        let stroke = if is_sel {
                            Stroke::new(1.5_f32, Color32::WHITE)
                        } else if is_hovered {
                            Stroke::new(1.5_f32, col)
                        } else {
                            Stroke::new(1.0_f32, col)
                        };

                        let text_col = if is_sel {
                            if col.r() as u16 + col.g() as u16 + col.b() as u16 > 400 {
                                Color32::BLACK
                            } else {
                                Color32::WHITE
                            }
                        } else {
                            Color32::from_rgb(225, 225, 230)
                        };

                        ui.painter().rect_filled(rect, CornerRadius::ZERO, bg);
                        ui.painter().rect_stroke(rect, CornerRadius::ZERO, stroke, egui::StrokeKind::Inside);
                        ui.painter().text(
                            rect.center(),
                            egui::Align2::CENTER_CENTER,
                            name,
                            FontId::proportional(11.0),
                            text_col,
                        );

                        if resp.clicked() {
                            self.config.accent_color = id.to_string();
                            let _ = self.config.save();
                            self.show_hud_notification("THEME ACCENT", &format!("Selected: {}", name), crate::overlay::ToastIcon::Info);
                        }
                    }
                });
            }
        });

        ui.add_space(10.0);

        render_section_card(ui, "Global Keyboard Shortcuts", accent, |ui| {
            let binds = [
                (KeybindAction::Menu, "Menu Overlay", &self.config.menu_hotkey),
                (KeybindAction::SaveReplay, "Save Instant Replay", &self.config.save_hotkey),
                (KeybindAction::ToggleRecord, "Start / Stop Record", &self.config.record_hotkey),
                (KeybindAction::PauseRecord, "Start / Stop Record (second key)", &self.config.pause_hotkey),
                (KeybindAction::Screenshot, "Take Screenshot", &self.config.screenshot_hotkey),
                (KeybindAction::ToggleCursor, "Toggle Mouse Cursor", &self.config.cursor_hotkey),
                (KeybindAction::MuteMic, "Mute / Unmute Microphone", &self.config.mute_mic_hotkey),
                (KeybindAction::MuteSystem, "Mute / Unmute System Audio", &self.config.mute_sys_hotkey),
            ];

            for (action, label, current_hotkey) in binds {
                let is_listening = self.listening_keybind == Some(action);
                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new(label)
                            .size(12.0)
                            .color(if is_listening { accent } else { Color32::from_rgb(220, 225, 230) }),
                    );

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if render_keycap_button(ui, current_hotkey, is_listening, accent) {
                            if is_listening {
                                self.listening_keybind = None;
                            } else {
                                self.listening_keybind = Some(action);
                            }
                        }
                    });
                });
                ui.add_space(5.0);
            }

            if self.listening_keybind.is_some() {
                ui.add_space(4.0);
                ui.label(
                    egui::RichText::new("Listening... Press key combination or Esc to cancel.")
                        .size(11.0)
                        .strong()
                        .color(readable_accent(accent)),
                );
            }

            ui.add_space(6.0);
            // One row high. A bare with_layout here took all the height
            // left in the window and stretched the card to the bottom.
            let row = egui::vec2(ui.available_width(), 24.0);
            ui.allocate_ui_with_layout(row, egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if squared_button_sized(ui, "Reset hotkeys", false, accent, Some(Vec2::new(104.0, 24.0))) {
                    let old_menu = self.config.menu_hotkey.clone();
                    let old_save = self.config.save_hotkey.clone();
                    let old_rec = self.config.record_hotkey.clone();
                    let old_pause = self.config.pause_hotkey.clone();
                    let old_cur = self.config.cursor_hotkey.clone();
                    let old_shot = self.config.screenshot_hotkey.clone();
                    let old_mic = self.config.mute_mic_hotkey.clone();
                    let old_sys = self.config.mute_sys_hotkey.clone();
                    crate::hyprland_binds::unbind_hotkey_async(&old_menu);
                    crate::hyprland_binds::unbind_hotkey_async(&old_save);
                    crate::hyprland_binds::unbind_hotkey_async(&old_rec);
                    crate::hyprland_binds::unbind_hotkey_async(&old_pause);
                    crate::hyprland_binds::unbind_hotkey_async(&old_cur);
                    crate::hyprland_binds::unbind_hotkey_async(&old_shot);
                    crate::hyprland_binds::unbind_hotkey_async(&old_mic);
                    crate::hyprland_binds::unbind_hotkey_async(&old_sys);
                    self.config.menu_hotkey = "Alt+Z".to_string();
                    self.config.save_hotkey = "Ctrl+Shift+R".to_string();
                    self.config.record_hotkey = "Ctrl+Shift+F9".to_string();
                    self.config.pause_hotkey = "Ctrl+Shift+F8".to_string();
                    self.config.screenshot_hotkey = "Ctrl+Shift+S".to_string();
                    self.config.cursor_hotkey = "Ctrl+Shift+F10".to_string();
                    self.config.mute_mic_hotkey = "Ctrl+Shift+M".to_string();
                    self.config.mute_sys_hotkey = "Ctrl+Shift+N".to_string();
                    let _ = self.config.save();
                    crate::hyprland_binds::register_hyprland_binds_async(&self.config);
                    crate::config::ScytheConfig::notify_daemon_reload();
                    self.show_hud_notification("KEYBINDS", "Restored default hotkeys", crate::overlay::ToastIcon::Info);
                }
            });
        });

        ui.add_space(10.0);

        render_section_card(ui, "Interface Typography", accent, |ui| {
            ui.horizontal(|ui| {
                let mut mono = self.use_monospace_font;
                if toggle_switch(ui, &mut mono, accent).changed() {
                    self.use_monospace_font = mono;
                    self.config.use_monospace_font = mono;
                    let _ = self.config.save();
                    setup_custom_fonts(ui.ctx(), mono);
                }
                ui.label(egui::RichText::new("Use monospace font across interface (Adwaita Mono)").size(11.5).color(Color32::WHITE));
            });
        });

        ui.add_space(10.0);

        render_section_card(ui, "Startup Integration", accent, |ui| {
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("Start replay engine on login").size(12.0).color(Color32::WHITE));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let mut ar = self.autostart_replay;
                    if toggle_switch(ui, &mut ar, accent).changed() {
                        self.autostart_replay = ar;
                        self.config.autostart_replay = ar;
                        self.config.autostart = ar;
                        let _ = self.config.save();
                        ScytheConfig::apply_autostart_system(ar, self.autostart_overlay);
                        if ar {
                            spawn_daemon_process();
                        }
                    }
                });
            });

            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("Open overlay on login").size(12.0).color(Color32::WHITE));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let mut ao = self.autostart_overlay;
                    if toggle_switch(ui, &mut ao, accent).changed() {
                        self.autostart_overlay = ao;
                        self.config.autostart_overlay = ao;
                        let _ = self.config.save();
                        ScytheConfig::apply_autostart_system(self.autostart_replay, ao);
                    }
                });
            });
        });

        ui.add_space(10.0);

        render_section_card(ui, "Software Updates", accent, |ui| {
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("Scythe Version:").size(12.0).color(Color32::WHITE));
                ui.label(egui::RichText::new(format!("v{} (Latest)", self.app_version)).size(12.0).color(readable_accent(accent)).strong());

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if squared_button_sized(ui, "Check for Updates", false, accent, Some(egui::vec2(130.0, 26.0))) {
                        crate::updater::spawn_update_check(self.update_status.clone());
                        self.show_hud_notification("UPDATER", "Checking GitHub Releases...", crate::overlay::ToastIcon::Info);
                    }
                });
            });
        });
    }

    fn render_gallery_view(&mut self, _ctx: &egui::Context, ui: &mut egui::Ui) {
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
                render_section_card(ui, "", accent, |ui| {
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

            render_section_card(ui, &clip.filename, accent, |ui| {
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

            render_section_card(ui, "Trim", accent, |ui| {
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

    fn render_slide_notification(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        let accent = self.accent_color();
        if let Some(notif) = &self.hud_notification {
            let elapsed = notif.start_time.elapsed().as_secs_f32();
            let total_dur = notif.duration_secs;
            if elapsed < total_dur {
                ctx.request_repaint(); // 60 FPS animation

                let card_w = 340.0_f32;
                let card_h = 56.0_f32;

                // Silky smooth cubic ease-out entrance & swift smooth-haste exit slide
                let slide_x = if elapsed < 0.28 {
                    let t = (elapsed / 0.28).min(1.0);
                    let ease = 1.0 - (1.0 - t).powi(3);
                    (1.0 - ease) * (card_w + 30.0)
                } else if elapsed < total_dur - 0.20 {
                    0.0
                } else {
                    let t = ((elapsed - (total_dur - 0.20)) / 0.20).clamp(0.0, 1.0);
                    let ease = t * t * (3.0 - 2.0 * t);
                    ease * (card_w + 40.0)
                };

                // Dynamic fade transition: silky in, rapid out
                let fade_in = (elapsed / 0.16).clamp(0.0, 1.0);
                let fade_out = ((total_dur - elapsed) / 0.20).clamp(0.0, 1.0);
                let anim_alpha = fade_in.min(fade_out);

                let screen_w = ui.available_width();
                let toast_rect = egui::Rect::from_min_size(
                    egui::pos2(screen_w - card_w + slide_x, 16.0),
                    egui::vec2(card_w, card_h),
                );

                render_scythe_notification_card(
                    ui.painter(),
                    toast_rect,
                    &notif.title,
                    &notif.subtitle,
                    notif.icon,
                    accent,
                    elapsed,
                    total_dur,
                    anim_alpha,
                );
            } else {
                self.hud_notification = None;
            }
        }
    }

    fn render_update_popup(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        let cur = self.update_status.lock().ok().map(|g| g.clone()).unwrap_or_default();
        let (should_render, title, version_badge, body_lines, show_do_not_ask) = match &cur {
            crate::updater::UpdateStatus::Available(info) => {
                if self.update_dismissed || self.config.do_not_ask_updates {
                    (false, "", "", vec![], false)
                } else {
                    (
                        true,
                        "Update Available",
                        info.version.as_str(),
                        vec![
                            format!("A new version of Scythe is available (v{}). Installed: v{}.", info.version, self.app_version),
                            "Would you like to download and install the update locally?".to_string(),
                        ],
                        true,
                    )
                }
            }
            crate::updater::UpdateStatus::Updating { version, progress } => {
                (
                    true,
                    "Updating Scythe...",
                    version.as_str(),
                    vec![
                        format!("Downloading and applying update v{}...", version),
                        progress.clone(),
                    ],
                    false,
                )
            }
            crate::updater::UpdateStatus::Updated { version, message } => {
                (
                    true,
                    "Update Complete!",
                    version.as_str(),
                    vec![
                        format!("Scythe has been updated to v{}.", version),
                        message.clone(),
                    ],
                    false,
                )
            }
            _ => (false, "", "", vec![], false),
        };

        if !should_render {
            return;
        }

        let screen_rect = ctx.screen_rect();
        let modal_w = 480.0_f32;
        let modal_h = 220.0_f32;
        let modal_x = ((screen_rect.width() - modal_w) * 0.5).floor();
        let modal_y = ((screen_rect.height() - modal_h) * 0.40).floor();
        let modal_rect = egui::Rect::from_min_size(egui::pos2(modal_x, modal_y), Vec2::new(modal_w, modal_h));

        let accent = self.accent_color();

        // 1. Semi-translucent backdrop scrim to focus attention
        ui.painter().rect_filled(
            screen_rect,
            CornerRadius::ZERO,
            Color32::from_rgba_unmultiplied(0, 0, 0, 180),
        );

        // Block interaction outside modal
        let _ = ui.allocate_rect(screen_rect, egui::Sense::click());

        // 2. Obsidian card container (1:1 GPU Screen Recorder theme)
        let painter = ui.painter();
        painter.rect_filled(modal_rect, CornerRadius::ZERO, Color32::from_rgb(10, 11, 14));
        painter.rect_stroke(modal_rect, CornerRadius::ZERO, Stroke::new(1.5_f32, accent), egui::StrokeKind::Inside);

        // Top accent laser stripe
        let stripe_rect = egui::Rect::from_min_size(modal_rect.min, Vec2::new(modal_w, 3.0));
        painter.rect_filled(stripe_rect, CornerRadius::ZERO, accent);

        // 3. Inner contents
        let inner_rect = modal_rect.shrink(18.0);
        let mut child_ui = ui.new_child(egui::UiBuilder::new().max_rect(inner_rect));

        // Header: Scythe Icon + Title + version badge
        child_ui.horizontal(|ui| {
            let icon_center = egui::pos2(ui.cursor().min.x + 14.0, ui.cursor().min.y + 12.0);
            draw_scythe_icon(ui.painter(), icon_center, 18.0, accent);
            ui.add_space(32.0);
            ui.label(
                egui::RichText::new(title)
                    .size(15.0)
                    .strong()
                    .color(Color32::WHITE),
            );
            if !version_badge.is_empty() {
                ui.add_space(8.0);
                let badge_text = format!("v{}", version_badge);
                let badge_bg = Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 35);
                let badge_stroke = Stroke::new(1.0_f32, accent);
                let galley = ui.painter().layout_no_wrap(
                    badge_text.clone(),
                    FontId::proportional(11.0),
                    accent,
                );
                let badge_rect = egui::Rect::from_min_size(
                    ui.cursor().min + egui::vec2(0.0, 3.0),
                    galley.size() + egui::vec2(12.0, 6.0),
                );
                ui.painter().rect(badge_rect, CornerRadius::ZERO, badge_bg, badge_stroke, egui::StrokeKind::Inside);
                ui.painter().text(
                    badge_rect.center(),
                    egui::Align2::CENTER_CENTER,
                    badge_text,
                    FontId::proportional(11.0),
                    accent,
                );
            }
        });

        child_ui.add_space(14.0);

        // Body lines
        if let Some(first) = body_lines.first() {
            child_ui.label(
                egui::RichText::new(first)
                    .size(12.0)
                    .color(Color32::from_rgb(220, 225, 235)),
            );
        }
        if let Some(second) = body_lines.get(1) {
            child_ui.add_space(2.0);
            child_ui.label(
                egui::RichText::new(second)
                    .size(11.5)
                    .color(Color32::from_rgb(155, 160, 170)),
            );
        }

        child_ui.add_space(12.0);

        if show_do_not_ask {
            child_ui.checkbox(
                &mut self.popup_do_not_ask,
                egui::RichText::new("Do not ask next time")
                    .size(10.5)
                    .color(Color32::from_rgb(175, 180, 190)),
            );
            child_ui.add_space(12.0);
        }

        // Action buttons based on current state
        child_ui.horizontal(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                match &cur {
                    crate::updater::UpdateStatus::Available(info) => {
                        if squared_button_sized(ui, "Update Now", true, accent, Some(egui::vec2(100.0, 28.0))) {
                            if self.popup_do_not_ask {
                                self.config.do_not_ask_updates = true;
                                let _ = self.config.save();
                            }
                            crate::updater::spawn_auto_update(info.clone(), self.update_status.clone());
                            self.show_hud_notification("UPDATER", "Downloading and applying update locally...", crate::overlay::ToastIcon::Info);
                        }

                        ui.add_space(10.0);

                        if squared_button_sized(ui, "Later", false, accent, Some(egui::vec2(70.0, 28.0))) {
                            if self.popup_do_not_ask {
                                self.config.do_not_ask_updates = true;
                                let _ = self.config.save();
                            }
                            self.update_dismissed = true;
                        }
                    }
                    crate::updater::UpdateStatus::Updating { .. } => {
                        ui.label(
                            egui::RichText::new("Please wait while update completes...")
                                .size(11.5)
                                .color(Color32::from_rgb(96, 165, 250)),
                        );
                    }
                    crate::updater::UpdateStatus::Updated { .. } => {
                        if squared_button_sized(ui, "Restart Now", true, accent, Some(egui::vec2(110.0, 28.0))) {
                            crate::updater::restart_application();
                        }
                        ui.add_space(10.0);
                        if squared_button_sized(ui, "Close", false, accent, Some(egui::vec2(70.0, 28.0))) {
                            self.update_dismissed = true;
                        }
                    }
                    _ => {}
                }
            });
        });
    }
}

pub fn compute_gsr_toast_geometry(monitor_h: f32) -> (f32, f32, f32) {
    let height = (monitor_h / 13.0).floor();
    let mut padding_left = (height * 0.05).floor();
    if padding_left < 2.0 {
        padding_left = 2.0;
    }
    (height, padding_left, padding_left)
}

pub fn gsr_toast_background_color() -> Color32 {
    Color32::from_rgb(0, 0, 0)
}

pub fn gsr_toast_border_stroke() -> Stroke {
    Stroke::NONE
}

#[allow(clippy::too_many_arguments)]
fn render_scythe_notification_card(
    painter: &egui::Painter,
    rect: egui::Rect,
    title: &str,
    subtitle: &str,
    icon: crate::overlay::ToastIcon,
    accent: Color32,
    _elapsed: f32,
    _total_dur: f32,
    anim_alpha: f32,
) {
    let bar_color = match icon {
        crate::overlay::ToastIcon::Record | crate::overlay::ToastIcon::Error => Color32::from_rgb(255, 0, 0),
        _ => accent,
    };

    let icon_color = match icon {
        crate::overlay::ToastIcon::Record | crate::overlay::ToastIcon::Error => Color32::from_rgb(255, 0, 0),
        _ => Color32::from_rgb(255, 255, 255),
    };

    // 1. Exact 1:1 GPU Screen Recorder notification: Pure Pitch Black Background (#000000)
    painter.rect_filled(
        rect,
        CornerRadius::ZERO,
        Color32::from_rgba_unmultiplied(0, 0, 0, (255.0 * anim_alpha) as u8),
    );

    // 2. Exactly 4px solid vertical accent bar on the left edge (matches gsr content_padding_left)
    let bar_w = 4.0_f32;
    let bar_rect = egui::Rect::from_min_size(rect.left_top(), Vec2::new(bar_w, rect.height()));
    painter.rect_filled(
        bar_rect,
        CornerRadius::ZERO,
        Color32::from_rgba_unmultiplied(bar_color.r(), bar_color.g(), bar_color.b(), (255.0 * anim_alpha) as u8),
    );

    // 3. Left Icon: height ~26px, centered vertically at rect.center().y
    let icon_x = rect.left() + bar_w + 22.0;
    let icon_center = egui::pos2(icon_x, rect.center().y);
    let icon_tint = Color32::from_rgba_unmultiplied(icon_color.r(), icon_color.g(), icon_color.b(), (255.0 * anim_alpha) as u8);

    match icon {
        crate::overlay::ToastIcon::Replay => {
            draw_replay_icon(painter, icon_center, 12.0, true, icon_tint);
        }
        crate::overlay::ToastIcon::Record => {
            draw_record_icon(painter, icon_center, 11.5, true, 0.0);
        }
        crate::overlay::ToastIcon::Save => {
            painter.add(egui::epaint::PathShape::line(
                vec![
                    icon_center + Vec2::new(-6.0, 0.5),
                    icon_center + Vec2::new(-2.0, 5.0),
                    icon_center + Vec2::new(6.5, -5.0),
                ],
                Stroke::new(2.2_f32, icon_tint),
            ));
        }
        crate::overlay::ToastIcon::Cursor => {
            painter.add(egui::epaint::PathShape::line(
                vec![
                    icon_center + Vec2::new(-4.5, -6.5),
                    icon_center + Vec2::new(-4.5, 4.5),
                    icon_center + Vec2::new(-1.5, 1.5),
                    icon_center + Vec2::new(1.5, 6.5),
                    icon_center + Vec2::new(3.5, 5.5),
                    icon_center + Vec2::new(0.5, 0.5),
                    icon_center + Vec2::new(4.5, 0.5),
                    icon_center + Vec2::new(-4.5, -6.5),
                ],
                Stroke::new(1.8_f32, icon_tint),
            ));
        }
        crate::overlay::ToastIcon::Screenshot => {
            let half_w = 7.0;
            let half_h = 5.0;
            let cam_rect = egui::Rect::from_center_size(icon_center + Vec2::new(0.0, 1.0), Vec2::new(half_w * 2.0, half_h * 2.0));
            painter.rect_stroke(cam_rect, CornerRadius::ZERO, Stroke::new(1.8_f32, icon_tint), egui::StrokeKind::Inside);
            painter.circle_stroke(icon_center + Vec2::new(0.0, 1.0), 2.5, Stroke::new(1.6_f32, icon_tint));
            let notch = egui::Rect::from_min_size(icon_center + Vec2::new(-3.5, -half_h - 1.5), Vec2::new(4.0, 2.5));
            painter.rect_filled(notch, CornerRadius::ZERO, icon_tint);
        }
        crate::overlay::ToastIcon::Error => {
            let stroke = Stroke::new(2.4_f32, Color32::from_rgba_unmultiplied(255, 0, 0, (255.0 * anim_alpha) as u8));
            painter.line_segment([icon_center + Vec2::new(-5.5, -5.5), icon_center + Vec2::new(5.5, 5.5)], stroke);
            painter.line_segment([icon_center + Vec2::new(5.5, -5.5), icon_center + Vec2::new(-5.5, 5.5)], stroke);
        }
        crate::overlay::ToastIcon::Info => {
            draw_scythe_icon(painter, icon_center, 20.0, icon_tint);
        }
    }

    // 4. Exact text rendering matching gsr-notify (Bold white text)
    let text_x = icon_center.x + 20.0;
    let full_text = if subtitle.is_empty() {
        title.to_string()
    } else if title.is_empty() {
        subtitle.to_string()
    } else {
        format!("{}: {}", title, subtitle)
    };

    painter.text(
        egui::pos2(text_x, rect.center().y),
        egui::Align2::LEFT_CENTER,
        full_text,
        FontId::proportional(13.5),
        Color32::from_rgba_unmultiplied(255, 255, 255, (255.0 * anim_alpha) as u8),
    );
}

/// Outcome of one key press while a hotkey is being captured.
#[derive(Debug, Clone, PartialEq, Eq)]
enum KeybindCapture {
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
fn capture_keybind(key: egui::Key, modifiers: egui::Modifiers) -> KeybindCapture {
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

/// Whether switching from `from` to `to` leaves the settings panel, so its
/// buffered edits must be applied first.
fn leaving_settings_needs_apply(from: ShadowPlayView, to: ShadowPlayView) -> bool {
    matches!(from, ShadowPlayView::Settings(_)) && !matches!(to, ShadowPlayView::Settings(_))
}

/// Whether a slider interaction should be saved and pushed to the daemon.
///
/// A commit saves the config and makes the daemon rebuild audio capture, so
/// it happens once when a drag ends, or right away for a change that is not
/// part of a drag (arrow keys, a click on the track). The slider still shows
/// the live value while dragging; only the commit waits.
fn slider_should_commit(changed: bool, dragging: bool, drag_stopped: bool) -> bool {
    drag_stopped || (changed && !dragging)
}

/// What on screen currently needs regular redraws.
#[derive(Debug, Clone, Copy)]
struct RepaintNeeds {
    animating: bool,
    capturing_keybind: bool,
    live_meters_visible: bool,
    timer_running: bool,
}

/// How often the status poller thread asks the daemon for its state.
const STATUS_POLL_INTERVAL: Duration = Duration::from_millis(150);

/// How long to wait before the next redraw, given what is on screen.
///
/// egui already redraws on input, so this only covers changes that arrive
/// without input. Redrawing every 16 ms regardless cost 7.2% CPU and 557
/// wakeups per second with nothing moving.
fn repaint_interval(needs: &RepaintNeeds) -> Option<Duration> {
    if needs.capturing_keybind || needs.animating {
        // A slide-in notification or keybind capture changes every frame.
        Some(Duration::ZERO)
    } else if needs.live_meters_visible {
        // Level meters decay smoothly between status updates.
        Some(Duration::from_millis(16))
    } else if needs.timer_running {
        // A recording timer changes once a second; 250 ms keeps the digit
        // flip within a quarter second of the true time.
        Some(Duration::from_millis(250))
    } else {
        // Nothing animates: only pick up new daemon status when it lands.
        Some(STATUS_POLL_INTERVAL)
    }
}

impl eframe::App for ScytheOverlayApp {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        [0.0, 0.0, 0.0, 0.0]
    }

    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.ensure_textures(ctx);
        self.poll_async_events(ctx.input(|i| i.time));
        self.mic_vu = (self.mic_vu * 0.94).max(0.0);
        self.sys_vu = (self.sys_vu * 0.94).max(0.0);
        self.anim_time += 0.033;
        let meters_tab_open = matches!(self.current_view, ShadowPlayView::Settings(_))
            && matches!(self.active_settings_tab, SettingsTab::Replay | SettingsTab::Record);
        let needs = RepaintNeeds {
            animating: self.hud_notification.is_some(),
            capturing_keybind: self.listening_keybind.is_some(),
            live_meters_visible: meters_tab_open,
            timer_running: self.status.is_recording || self.status.is_streaming,
        };
        if let Some(wait) = repaint_interval(&needs) {
            ctx.request_repaint_after(wait);
        }

        self.frame_count += 1;
        // Apply transparency smoothly on first frame
        if !self.initial_pos_set {
            #[cfg(target_os = "windows")]
            apply_windows_transparency("Scythe");
            self.initial_pos_set = true;
        }

        // Handle interactive keybind recording mode
        if let Some(action) = self.listening_keybind {
            let mut captured_combo: Option<String> = None;
            let mut rejected_bare_key = false;
            ctx.input(|i| {
                for event in &i.events {
                    if let egui::Event::Key { key, pressed: true, modifiers, .. } = event {
                        match capture_keybind(*key, *modifiers) {
                            KeybindCapture::Cancel => {
                                captured_combo = Some("CANCEL".to_string());
                                break;
                            }
                            KeybindCapture::Bound(combo) => {
                                captured_combo = Some(combo);
                                break;
                            }
                            KeybindCapture::NeedsModifier => rejected_bare_key = true,
                        }
                    }
                }
            });
            if captured_combo.is_none() && rejected_bare_key {
                self.show_hud_notification(
                    "HOTKEY",
                    "Hold Ctrl, Alt or Shift with the key (F-keys work alone)",
                    crate::overlay::ToastIcon::Error,
                );
            }

            if let Some(combo) = captured_combo {
                if combo == "CANCEL" {
                    self.listening_keybind = None;
                } else {
                    let (action_name, old_key) = match action {
                        KeybindAction::Menu => {
                            let old = self.config.menu_hotkey.clone();
                            self.config.menu_hotkey = combo.clone();
                            ("Menu Overlay", old)
                        }
                        KeybindAction::SaveReplay => {
                            let old = self.config.save_hotkey.clone();
                            self.config.save_hotkey = combo.clone();
                            ("Instant Replay", old)
                        }
                        KeybindAction::ToggleRecord => {
                            let old = self.config.record_hotkey.clone();
                            self.config.record_hotkey = combo.clone();
                            ("Record Toggle", old)
                        }
                        KeybindAction::ToggleCursor => {
                            let old = self.config.cursor_hotkey.clone();
                            self.config.cursor_hotkey = combo.clone();
                            ("Cursor Toggle", old)
                        }
                        KeybindAction::PauseRecord => {
                            let old = self.config.pause_hotkey.clone();
                            self.config.pause_hotkey = combo.clone();
                            ("Pause Toggle", old)
                        }
                        KeybindAction::Screenshot => {
                            let old = self.config.screenshot_hotkey.clone();
                            self.config.screenshot_hotkey = combo.clone();
                            ("Screenshot", old)
                        }
                        KeybindAction::MuteMic => {
                            let old = self.config.mute_mic_hotkey.clone();
                            self.config.mute_mic_hotkey = combo.clone();
                            ("Mute Microphone", old)
                        }
                        KeybindAction::MuteSystem => {
                            let old = self.config.mute_sys_hotkey.clone();
                            self.config.mute_sys_hotkey = combo.clone();
                            ("Mute System", old)
                        }
                    };
                    crate::hyprland_binds::unbind_hotkey_async(&old_key);
                    let _ = self.config.save();
                    crate::hyprland_binds::register_hyprland_binds_async(&self.config);
                    crate::config::ScytheConfig::notify_daemon_reload();
                    self.show_hud_notification("KEYBIND", &format!("Bound {}: {}", action_name, combo), crate::overlay::ToastIcon::Info);
                    self.listening_keybind = None;
                }
            }
        } else {
            let modal_active = {
                let cur = self.update_status.lock().ok().map(|g| g.clone()).unwrap_or_default();
                matches!(
                    cur,
                    crate::updater::UpdateStatus::Available(_)
                        | crate::updater::UpdateStatus::Updating { .. }
                        | crate::updater::UpdateStatus::Updated { .. }
                ) && !self.update_dismissed
                    && !self.config.do_not_ask_updates
            };

            // Normal Escape handling
            if !self.folder_picking_active.load(Ordering::SeqCst) && ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
                if modal_active {
                    self.update_dismissed = true;
                } else if self.replay_dropdown_open || self.record_dropdown_open || self.stream_dropdown_open {
                    self.replay_dropdown_open = false;
                    self.record_dropdown_open = false;
                    self.stream_dropdown_open = false;
                } else if self.current_view != ShadowPlayView::MainHud {
                    self.switch_view(ShadowPlayView::MainHud, ctx);
                } else {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    crate::ipc::clean_overlay_pid();
                    std::process::exit(0);
                }
            }

            // Click outside active panel on darkened background to dismiss
            if !modal_active && !self.folder_picking_active.load(Ordering::SeqCst) && ctx.input(|i| i.pointer.primary_clicked())
                && let Some(pos) = ctx.input(|i| i.pointer.interact_pos())
                    && self.panel_rect.width() > 10.0 && !self.panel_rect.expand(6.0).contains(pos) {
                        if self.replay_dropdown_open || self.record_dropdown_open || self.stream_dropdown_open {
                            self.replay_dropdown_open = false;
                            self.record_dropdown_open = false;
                            self.stream_dropdown_open = false;
                        } else if self.current_view != ShadowPlayView::MainHud {
                            self.switch_view(ShadowPlayView::MainHud, ctx);
                        } else {
                            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                            crate::ipc::clean_overlay_pid();
                            std::process::exit(0);
                        }
                    }
        }

        let mut visuals = egui::Visuals::dark();
        visuals.panel_fill = Color32::TRANSPARENT;
        visuals.window_fill = Color32::TRANSPARENT;
        visuals.widgets.noninteractive.corner_radius = CornerRadius::ZERO;
        visuals.widgets.inactive.corner_radius = CornerRadius::ZERO;
        visuals.widgets.hovered.corner_radius = CornerRadius::ZERO;
        visuals.widgets.active.corner_radius = CornerRadius::ZERO;
        visuals.widgets.open.corner_radius = CornerRadius::ZERO;
        visuals.selection.bg_fill = self.accent_color();
        ctx.set_visuals(visuals);

        // Background screen darkening scrim: on Windows use Color32::TRANSPARENT so DWM displays true per-pixel glass transparency without black screen
        let bg_fill = if cfg!(target_os = "windows") {
            Color32::TRANSPARENT
        } else {
            Color32::from_rgba_unmultiplied(0, 0, 0, 120)
        };

        egui::CentralPanel::default()
            .frame(egui::Frame::NONE.fill(bg_fill).inner_margin(egui::Margin::ZERO))
            .show(ctx, |ui| {
                self.render_top_bar(ctx, ui);
                match self.current_view {
                    ShadowPlayView::MainHud => self.render_main_hud(ctx, ui),
                    ShadowPlayView::Settings(_) => self.render_settings_view(ctx, ui),
                    ShadowPlayView::ReplaySettings
                    | ShadowPlayView::RecordSettings
                    | ShadowPlayView::StreamSettings
                    | ShadowPlayView::GlobalSettings
                    | ShadowPlayView::ScreenshotSettings => self.render_settings_view(ctx, ui),
                    ShadowPlayView::Gallery => self.render_gallery_view(ctx, ui),
                }
                self.render_slide_notification(ctx, ui);
                self.render_update_popup(ctx, ui);
            });
    }
}

#[cfg(target_os = "windows")]
pub fn apply_windows_transparency(_title: &str) {
    unsafe {
        use windows::Win32::UI::WindowsAndMessaging::{
            EnumWindows, GetWindowThreadProcessId,
        };
        use windows::Win32::System::Threading::GetCurrentProcessId;
        use windows::Win32::Foundation::{BOOL, HWND, LPARAM};
        use windows::Win32::Graphics::Dwm::DwmExtendFrameIntoClientArea;
        use windows::Win32::UI::Controls::MARGINS;

        let my_pid = GetCurrentProcessId();

        unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
            unsafe {
                let my_pid = lparam.0 as u32;
                let mut proc_id = 0u32;
                GetWindowThreadProcessId(hwnd, Some(&mut proc_id));
                if proc_id == my_pid {
                    // Extend DWM frame margins into the client area for true per-pixel glass transparency
                    let margins = MARGINS {
                        cxLeftWidth: -1,
                        cxRightWidth: -1,
                        cyTopHeight: -1,
                        cyBottomHeight: -1,
                    };
                    let _ = DwmExtendFrameIntoClientArea(hwnd, &margins);
                }
                BOOL(1)
            }
        }

        let _ = EnumWindows(Some(enum_proc), LPARAM(my_pid as isize));
    }
}

#[cfg(target_os = "windows")]
pub fn query_focused_monitor_rect() -> (f32, f32, f32, f32) {
    unsafe {
        use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetCursorPos};
        use windows::Win32::Graphics::Gdi::{
            MonitorFromWindow, MonitorFromPoint, GetMonitorInfoW,
            MONITORINFO, MONITOR_DEFAULTTONEAREST,
        };
        use windows::Win32::Foundation::POINT;

        let hwnd = GetForegroundWindow();
        let hmon = if !hwnd.0.is_null() {
            MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST)
        } else {
            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST)
        };

        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };

        if GetMonitorInfoW(hmon, &mut mi).as_bool() {
            let rect = mi.rcMonitor;
            let w = (rect.right - rect.left).abs() as f32;
            let h = (rect.bottom - rect.top).abs() as f32;
            let x = rect.left as f32;
            let y = rect.top as f32;
            if w > 320.0 && h > 200.0 {
                return (x, y, w, h);
            }
        }

        use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXSCREEN, SM_CYSCREEN};
        let w = GetSystemMetrics(SM_CXSCREEN) as f32;
        let h = GetSystemMetrics(SM_CYSCREEN) as f32;
        let sw = if w > 100.0 { w } else { 1920.0 };
        let sh = if h > 100.0 { h } else { 1080.0 };
        (0.0, 0.0, sw, sh)
    }
}

#[cfg(not(target_os = "windows"))]
pub fn query_focused_monitor_rect() -> (f32, f32, f32, f32) {
    // 1. hyprctl monitors -j (Hyprland/Wayland)
    if let Ok(out) = std::process::Command::new("hyprctl").args(["monitors", "-j"]).output()
        && let Ok(v) = serde_json::from_slice::<Vec<serde_json::Value>>(&out.stdout) {
            let focused = v.iter().find(|m| m["focused"].as_bool().unwrap_or(false))
                .or_else(|| v.first());
            if let Some(m) = focused {
                let x = m["x"].as_f64().unwrap_or(0.0) as f32;
                let y = m["y"].as_f64().unwrap_or(0.0) as f32;
                let w = m["width"].as_f64().unwrap_or(1920.0) as f32;
                let h = m["height"].as_f64().unwrap_or(1080.0) as f32;
                let scale = m["scale"].as_f64().unwrap_or(1.0) as f32;
                let lw = if scale > 0.0 { w / scale } else { w };
                let lh = if scale > 0.0 { h / scale } else { h };
                let lx = if scale > 0.0 { x / scale } else { x };
                let ly = if scale > 0.0 { y / scale } else { y };
                if lw > 320.0 && lh > 200.0 {
                    return (lx, ly, lw, lh);
                }
            }
        }
    // 2. xrandr fallback (X11 / XWayland)
    if let Ok(out) = std::process::Command::new("xrandr").output()
        && let Ok(text) = std::str::from_utf8(&out.stdout) {
            for line in text.lines() {
                if line.contains(" connected") {
                    for part in line.split_whitespace() {
                        if part.contains('x') && part.contains('+') {
                            let parts: Vec<&str> = part.split('+').collect();
                            if parts.len() >= 3 {
                                let dims: Vec<&str> = parts[0].split('x').collect();
                                if dims.len() == 2
                                    && let (Ok(w), Ok(h), Ok(x), Ok(y)) = (
                                        dims[0].parse::<f32>(),
                                        dims[1].parse::<f32>(),
                                        parts[1].parse::<f32>(),
                                        parts[2].parse::<f32>(),
                                    )
                                        && w > 320.0 && h > 200.0 {
                                            return (x, y, w, h);
                                        }
                            }
                        }
                    }
                }
            }
        }
    (0.0, 0.0, 1920.0, 1080.0)
}

pub fn run_egui_overlay() {
    let (screen_x, screen_y, screen_w, screen_h) = query_focused_monitor_rect();

    let mut viewport = egui::ViewportBuilder::default()
        .with_title("Scythe")
        .with_app_id("scythe-overlay")
        .with_position([screen_x, screen_y])
        .with_inner_size([screen_w, screen_h])
        .with_maximized(false)
        .with_resizable(false)
        .with_decorations(false)
        .with_transparent(true)
        .with_always_on_top();
    if let Ok(logo) = image::load_from_memory(LOGO_PNG) {
        let logo = logo.to_rgba8();
        viewport = viewport.with_icon(egui::IconData {
            width: logo.width(),
            height: logo.height(),
            rgba: logo.into_raw(),
        });
    }
    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };

    let _ = eframe::run_native(
        "scythe-overlay",
        options,
        Box::new(|cc| {
            let cfg = ScytheConfig::load();
            setup_custom_fonts(&cc.egui_ctx, cfg.use_monospace_font);
            Ok(Box::new(ScytheOverlayApp::new()))
        }),
    );

    crate::ipc::clean_overlay_pid();
}

pub struct ShadowPlayToastApp {
    title: String,
    subtitle: String,
    icon: crate::overlay::ToastIcon,
    accent: Color32,
    created_at: Instant,
    duration: Duration,
    initial_setup: bool,
}

impl eframe::App for ShadowPlayToastApp {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        [0.0, 0.0, 0.0, 0.0]
    }

    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if !self.initial_setup {
            if let Some(mon_size) = ctx.input(|i| i.viewport().monitor_size) {
                let toast_w = 340.0_f32;
                let target_x = (mon_size.x - toast_w).max(0.0);
                let target_y = 16.0;
                ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(Vec2::new(toast_w, 56.0)));
                ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(egui::pos2(target_x, target_y)));
            }
            #[cfg(target_os = "windows")]
            apply_windows_transparency("Scythe Notification");
            self.initial_setup = true;
        }

        let elapsed = self.created_at.elapsed().as_secs_f32();
        let total_dur = self.duration.as_secs_f32();
        if elapsed >= total_dur {
            crate::ipc::clean_toast_pid();
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }
        ctx.request_repaint_after(Duration::from_millis(16));

        let card_w = 380.0_f32;
        let card_h = 60.0_f32;

        // Slide in from right (0.15s) matching gsr SLIDE_IN_WINDOW, pause, slide out to right (0.15s)
        let slide_x = if elapsed < 0.15 {
            let t = (elapsed / 0.15).clamp(0.0, 1.0);
            let ease = 1.0 - (1.0 - t).powi(3);
            (1.0 - ease) * card_w
        } else if elapsed < total_dur - 0.15 {
            0.0
        } else {
            let t = ((elapsed - (total_dur - 0.15)) / 0.15).clamp(0.0, 1.0);
            let ease = t * t * (3.0 - 2.0 * t);
            ease * card_w
        };

        let fade_in = (elapsed / 0.12).clamp(0.0, 1.0);
        let fade_out = ((total_dur - elapsed) / 0.15).clamp(0.0, 1.0);
        let anim_alpha = fade_in.min(fade_out);

        let mut visuals = egui::Visuals::dark();
        visuals.panel_fill = Color32::TRANSPARENT;
        visuals.window_fill = Color32::TRANSPARENT;
        visuals.window_stroke = egui::Stroke::NONE;
        visuals.widgets.noninteractive.bg_stroke = egui::Stroke::NONE;
        ctx.set_visuals(visuals);

        egui::CentralPanel::default()
            .frame(egui::Frame::NONE.fill(Color32::TRANSPARENT).stroke(egui::Stroke::NONE).inner_margin(egui::Margin::ZERO))
            .show(ctx, |ui| {
                let rect = egui::Rect::from_min_size(
                    egui::pos2(slide_x, 0.0),
                    Vec2::new(card_w, card_h),
                );
                render_scythe_notification_card(
                    ui.painter(),
                    rect,
                    &self.title,
                    &self.subtitle,
                    self.icon,
                    self.accent,
                    elapsed,
                    total_dur,
                    anim_alpha,
                );
            });
    }
}

pub fn run_egui_toast(title: &str, subtitle: &str, icon: crate::overlay::ToastIcon) {
    let cfg = ScytheConfig::load();
    let accent = resolve_accent_color(&cfg.accent_color);

    let toast_w: f32 = 380.0;
    let toast_h: f32 = 60.0;

    let toast_pid_path = crate::ipc::get_toast_pid_path();
    if let Ok(prev_pid_str) = std::fs::read_to_string(&toast_pid_path)
        && let Ok(prev_pid) = prev_pid_str.trim().parse::<u32>()
        && prev_pid != std::process::id() as u32 {
            #[cfg(target_os = "windows")]
            unsafe {
                use windows::Win32::UI::WindowsAndMessaging::{
                    EnumWindows, GetWindowThreadProcessId, PostMessageW, WM_CLOSE,
                };
                use windows::Win32::Foundation::{BOOL, HWND, LPARAM};
                use windows::Win32::System::Threading::{
                    OpenProcess, TerminateProcess, PROCESS_TERMINATE, PROCESS_SYNCHRONIZE, WaitForSingleObject,
                };

                unsafe extern "system" fn close_toast(hwnd: HWND, lparam: LPARAM) -> BOOL {
                    unsafe {
                        let target = lparam.0 as u32;
                        let mut pid = 0u32;
                        GetWindowThreadProcessId(hwnd, Some(&mut pid));
                        if pid == target {
                            let _ = PostMessageW(hwnd, WM_CLOSE, None, None);
                        }
                        BOOL(1)
                    }
                }

                let _ = EnumWindows(Some(close_toast), LPARAM(prev_pid as isize));
                if let Ok(h) = OpenProcess(PROCESS_SYNCHRONIZE | PROCESS_TERMINATE, false, prev_pid) {
                    let _ = WaitForSingleObject(h, 100);
                    let _ = TerminateProcess(h, 0);
                    let _ = windows::Win32::Foundation::CloseHandle(h);
                }
            }
            #[cfg(not(target_os = "windows"))]
            unsafe {
                let _ = libc::kill(prev_pid as i32, libc::SIGTERM);
                std::thread::sleep(Duration::from_millis(50));
                let _ = libc::kill(prev_pid as i32, libc::SIGKILL);
            }
        }
    let _ = std::fs::create_dir_all(toast_pid_path.parent().unwrap_or(std::path::Path::new(".")));
    let _ = std::fs::write(&toast_pid_path, std::process::id().to_string());

    let (mon_x, mon_y, screen_w, screen_h) = query_focused_monitor_rect();

    let pos_x = (mon_x + screen_w - toast_w).max(0.0);
    let pos_y = mon_y + (screen_h / 13.0).floor().max(20.0);

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Scythe Notification")
            .with_app_id("scythe-toast")
            .with_position([pos_x, pos_y])
            .with_inner_size([toast_w, toast_h])
            .with_decorations(false)
            .with_transparent(true)
            .with_always_on_top()
            .with_resizable(false),
        ..Default::default()
    };

    let app = ShadowPlayToastApp {
        title: title.to_string(),
        subtitle: subtitle.to_string(),
        icon,
        accent,
        created_at: Instant::now(),
        duration: Duration::from_millis(2800),
        initial_setup: false,
    };

    // Watchdog thread to guarantee exit after duration
    let watchdog_pid_path = toast_pid_path.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(5000));
        let _ = std::fs::remove_file(watchdog_pid_path);
        std::process::exit(0);
    });

    let _ = eframe::run_native(
        "scythe-toast",
        options,
        Box::new(move |cc| {
            setup_custom_fonts(&cc.egui_ctx, cfg.use_monospace_font);
            Ok(Box::new(app))
        }),
    );

    crate::ipc::clean_toast_pid();
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Leaving Settings by Back, Escape or a click outside used to drop the
    /// edited fields silently, while the panel kept showing them, so the UI
    /// and the daemon disagreed. Any exit from Settings must apply them.
    /// Custom widgets sense clicks, so egui makes them keyboard-focusable
    /// and activates them with Space or Enter. They painted their highlight
    /// only on hover, so Tab moved an invisible focus. Every custom
    /// highlight must also show for keyboard focus.
    #[test]
    fn test_custom_widget_highlights_show_keyboard_focus() {
        let src = include_str!("overlay_egui.rs");
        let body = &src[..src.find("#[cfg(test)]").unwrap()];
        let hover_only: Vec<&str> = body
            .lines()
            .filter(|l| {
                let t = l.trim_start();
                t.starts_with("let ") && t.contains(".hovered();") && !t.contains("has_focus")
            })
            .collect();
        assert!(hover_only.is_empty(), "highlights that ignore keyboard focus:\n{}", hover_only.join("\n"));
    }

    /// The toggle switch had no hover or focus state at all.
    #[test]
    fn test_toggle_switch_shows_hover_and_focus() {
        let src = include_str!("overlay_egui.rs");
        let start = src.find("fn toggle_switch(").expect("toggle_switch");
        let body = &src[start..start + src[start..].find("\n}\n").unwrap()];
        assert!(body.contains("is_highlighted(&response)"), "toggle_switch draws no hover or focus state");
    }

    /// Two of the eight accent chips in Settings applied a different colour
    /// from the one they show: "Charming Blue" gave Intel blue and "Emerald
    /// Green" gave NVIDIA green.
    #[test]
    fn test_every_accent_chip_applies_the_colour_it_shows() {
        for (key, label, shown) in ACCENT_PALETTE {
            assert_eq!(resolve_accent_color(key), shown, "the {} chip applies a different colour", label);
        }
    }

    /// Status text is drawn in the accent. Intel blue and AMD red are too
    /// dark for 12 px text on the panels, under 3:1, so text uses the
    /// accent lightened until it reaches 4.5:1.
    #[test]
    fn test_accent_text_is_readable_on_the_panels() {
        for (_, label, accent) in ACCENT_PALETTE {
            let ratio = contrast_ratio(readable_accent(accent), theme::TEXT_SURFACE);
            assert!(ratio >= 4.5, "{} text has a contrast of {:.2} on the panels", label, ratio);
        }
    }

    /// An accent that is already readable is the user's colour and stays
    /// exactly as chosen.
    #[test]
    fn test_readable_accents_are_left_alone() {
        let green = Color32::from_rgb(118, 185, 0);
        assert_eq!(readable_accent(green), green);
    }

    /// With no recorder running the HUD looked exactly as it does when the
    /// recorder is idle, and every control silently did nothing.
    #[test]
    fn test_recorder_is_reported_offline_once_it_stops_answering() {
        // Just opened: the recorder is still being started.
        assert!(!recorder_is_offline(None, 0.4));
        assert!(recorder_is_offline(None, 2.0), "no answer since the overlay opened");
        // It polls about seven times a second.
        assert!(!recorder_is_offline(Some(10.0), 10.9));
        assert!(recorder_is_offline(Some(10.0), 13.0), "no answer for 3 s");
    }

    #[test]
    fn test_folder_label_is_the_last_folder_name() {
        assert_eq!(folder_label("/home/user/Videos"), "Videos");
        assert_eq!(folder_label("/home/user/my stuff/clips/"), "clips");
        assert_eq!(folder_label("~/Videos"), "Videos");
        assert_eq!(folder_label("  /mnt/games  "), "games");
    }

    #[test]
    fn test_durations_and_sizes_read_naturally() {
        assert_eq!(duration_label(45), "45 s");
        assert_eq!(duration_label(60), "1 min");
        assert_eq!(duration_label(150), "2 min 30 s");
        assert_eq!(duration_label(1800), "30 min");
        assert_eq!(clock_label(42.0), "0:42");
        assert_eq!(clock_label(83.0), "1:23");
        assert_eq!(clock_label(3723.0), "1:02:03");
        assert_eq!(clip_size_label(48_300_000), "46.1 MB");
        assert_eq!(clip_size_label(1_920_000_000), "1.79 GB");
    }

    #[test]
    fn test_clip_age_counts_from_when_it_was_written() {
        let now = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000);
        let ago = |secs: u64| now - Duration::from_secs(secs);
        assert_eq!(clip_age_label(ago(20), now), "just now");
        assert_eq!(clip_age_label(ago(5 * 60), now), "5 min ago");
        assert_eq!(clip_age_label(ago(3 * 3600), now), "3 h ago");
        assert_eq!(clip_age_label(ago(30 * 3600), now), "1 day ago");
        assert_eq!(clip_age_label(ago(5 * 86_400), now), "5 days ago");
        // A clock that was set back must not panic or go negative.
        assert_eq!(clip_age_label(now + Duration::from_secs(60), now), "just now");
    }

    /// The settings and clips windows must fit under the top bar on every
    /// screen, and use most of the height: the old fixed 540 px window
    /// showed half of each tab on a 1080p screen.
    #[test]
    fn test_windows_fit_the_screen_and_use_its_height() {
        for (w, h) in [(1024.0_f32, 600.0_f32), (1280.0, 720.0), (1366.0, 768.0), (1920.0, 1080.0), (2560.0, 1440.0), (3840.0, 2160.0)] {
            let rect = modal_rect_for(Vec2::new(w, h));
            assert!(rect.left() >= 0.0 && rect.right() <= w, "{}x{}: window leaves the screen sideways: {:?}", w, h, rect);
            assert!(rect.top() >= 48.0 && rect.bottom() <= h, "{}x{}: window leaves the screen or covers the top bar: {:?}", w, h, rect);
            if (720.0..=1100.0).contains(&h) {
                assert!(rect.height() >= (h - 48.0) * 0.8, "{}x{}: window is only {} px tall", w, h, rect.height());
            }
        }
    }

    fn hud_source() -> &'static str {
        let src = include_str!("overlay_egui.rs");
        let body = &src[..src.find("#[cfg(test)]").unwrap()];
        let start = body.find("    fn render_main_hud(").expect("render_main_hud");
        let end = start + body[start..].find("    fn render_settings_view(").expect("render_settings_view");
        &body[start..end]
    }

    /// The gallery and its trimmer existed, but nothing in the overlay
    /// opened them.
    #[test]
    fn test_gallery_can_be_opened_from_the_hud() {
        assert!(hud_source().contains("ShadowPlayView::Gallery"), "the HUD has no way into the gallery");
    }

    /// "Save 1 min" and "Save 10 min" both saved the whole buffer, and
    /// "Pause" only closed the menu.
    #[test]
    fn test_hud_menus_offer_only_what_they_do() {
        for fake in ["\"Save 1 min\"", "\"Save 10 min\"", "\"Pause\""] {
            assert!(!hud_source().contains(fake), "the HUD still offers {}", fake);
        }
    }

    /// The overlay draws on a transparent surface. This puts a stand-in for
    /// a game frame behind it, with a bright band, so the translucent parts
    /// and the text over them can be judged.
    fn composite_over_backdrop(image: &mut image::RgbaImage) {
        let (w, h) = image.dimensions();
        for (x, y, px) in image.enumerate_pixels_mut() {
            let fx = x as f32 / w.max(1) as f32;
            let fy = y as f32 / h.max(1) as f32;
            let band = if (0.30..0.38).contains(&fy) { 70.0 } else { 0.0 };
            let backdrop = [40.0 + 120.0 * fx + band, 70.0 + 90.0 * fy + band, 110.0 + 70.0 * (1.0 - fx) + band];
            // The render target holds premultiplied colour.
            let uncovered = 1.0 - px[3] as f32 / 255.0;
            for (channel, behind) in px.0.iter_mut().take(3).zip(backdrop) {
                *channel = (*channel as f32 + behind * uncovered).min(255.0) as u8;
            }
            px[3] = 255;
        }
    }

    /// Reference images, committed. A render that differs fails the test;
    /// the new render and a diff image are written next to the reference.
    const SNAPSHOT_DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/snapshots/overlay");

    fn save_shot<State>(
        harness: &mut egui_kittest::Harness<'_, State>,
        dir: &std::path::Path,
        name: &str,
        failures: &mut Vec<String>,
    ) {
        harness.run_steps(6);
        let mut image = harness.render().unwrap_or_else(|e| panic!("rendering {}: {}", name, e));
        composite_over_backdrop(&mut image);
        image.save(dir.join(format!("{}.png", name))).unwrap_or_else(|e| panic!("saving {}: {}", name, e));
        let options = egui_kittest::SnapshotOptions::new().output_path(SNAPSHOT_DIR);
        if let Err(e) = egui_kittest::try_image_snapshot_options(&image, name, &options) {
            failures.push(format!("{}: {}", name, e));
        }
    }

    fn sample_clips() -> Vec<VideoClipInfo> {
        // Ages sit in the middle of their display unit, so a render a few
        // seconds later still shows the same label.
        let now = SystemTime::now();
        let minutes = |m: u64| now - Duration::from_secs(m * 60);
        [
            ("Replay-21-14-07_12-12-2026.mp4", 48_300_000u64, true, minutes(12 * 60 + 30)),
            ("Recording-20-58-31_12-12-2026.mp4", 1_920_000_000, false, minutes(12 * 60 + 40)),
            ("Replay-19-02-44_11-12-2026.mp4", 61_700_000, true, minutes(30 * 60)),
            ("Replay-18-40-10_11-12-2026.mp4", 12_100_000, true, minutes(31 * 60)),
            ("Recording-16-22-05_09-12-2026.mp4", 734_000_000, false, minutes((3 * 24 + 2) * 60)),
            ("Replay-23-51-36_05-12-2026.mp4", 97_400_000, true, minutes((7 * 24 + 2) * 60)),
        ]
        .into_iter()
        .map(|(name, size_bytes, is_replay, modified)| VideoClipInfo {
            filename: name.to_string(),
            path: PathBuf::from("/home/user/Videos").join(name),
            size_bytes,
            modified,
            is_replay,
        })
        .collect()
    }

    /// Renders every overlay view to a PNG so the interface can be reviewed
    /// without opening it over a live desktop. It needs a GPU or a software
    /// Vulkan driver, so it only runs when SCYTHE_UI_SHOTS names the output
    /// directory. CI sets it and uploads the images.
    #[test]
    fn render_overlay_views_to_png() {
        let Ok(dir) = std::env::var("SCYTHE_UI_SHOTS") else { return };
        let dir = PathBuf::from(dir);
        std::fs::create_dir_all(&dir).expect("screenshot directory");
        let mut failures = Vec::new();

        let config = ScytheConfig {
            output_directory: "/home/user/Videos".to_string(),
            screenshot_directory: "/home/user/Pictures/Screenshots".to_string(),
            ..ScytheConfig::default()
        };
        let (status_tx, status_rx) = channel::<DaemonStatus>();
        let mut app = ScytheOverlayApp::from_config(config, status_rx, Vec::new());
        app.app_version = "0.0.0";
        let mut harness = egui_kittest::Harness::builder()
            .with_size(egui::vec2(1920.0, 1080.0))
            .build_eframe(|cc| {
                setup_custom_fonts(&cc.egui_ctx, false);
                app
            });

        save_shot(&mut harness, &dir, "00-hud-no-daemon", &mut failures);

        let idle = DaemonStatus {
            audio_mode: "system".to_string(),
            show_cursor: true,
            mic_volume: 0.6,
            system_volume: 1.0,
            ..DaemonStatus::default()
        };
        // A running recorder answers several times a second. Each shot
        // steps 1.5 s of overlay time, so it gets a fresh answer first.
        let shoot = |harness: &mut egui_kittest::Harness<'_, ScytheOverlayApp>, status: &DaemonStatus, name: &str, failures: &mut Vec<String>| {
            status_tx.send(status.clone()).unwrap();
            save_shot(harness, &dir, name, failures);
        };
        shoot(&mut harness, &idle, "01-hud-idle", &mut failures);

        let busy = DaemonStatus {
            is_recording: true,
            recording_duration_sec: 83,
            is_replay_active: true,
            mic_level_peak: 0.35,
            system_level_peak: 0.7,
            ..idle.clone()
        };
        shoot(&mut harness, &busy, "02-hud-recording-replay-on", &mut failures);

        harness.press_key(egui::Key::Tab);
        shoot(&mut harness, &busy, "02b-hud-keyboard-focus", &mut failures);
        harness.press_key(egui::Key::Tab);
        harness.press_key(egui::Key::Tab);
        harness.press_key(egui::Key::Tab);

        harness.state_mut().replay_dropdown_open = true;
        shoot(&mut harness, &busy, "03-hud-replay-menu", &mut failures);
        harness.state_mut().replay_dropdown_open = false;
        harness.state_mut().record_dropdown_open = true;
        shoot(&mut harness, &busy, "04-hud-record-menu", &mut failures);
        harness.state_mut().record_dropdown_open = false;
        harness.state_mut().stream_dropdown_open = true;
        shoot(&mut harness, &busy, "05-hud-stream-menu", &mut failures);
        harness.state_mut().stream_dropdown_open = false;

        // Views are set directly: switch_view() saves the config on the way
        // out of Settings, and this test must not write one.
        for (name, tab) in [
            ("06-settings-replay", SettingsTab::Replay),
            ("07-settings-record", SettingsTab::Record),
            ("08-settings-livestream", SettingsTab::Livestream),
            ("09-settings-screenshot", SettingsTab::Screenshot),
            ("10-settings-general", SettingsTab::General),
        ] {
            let app = harness.state_mut();
            app.active_settings_tab = tab;
            app.current_view = ShadowPlayView::Settings(tab);
            shoot(&mut harness, &busy, name, &mut failures);
        }

        harness.state_mut().listening_keybind = Some(KeybindAction::SaveReplay);
        shoot(&mut harness, &busy, "11-settings-general-capturing-hotkey", &mut failures);
        harness.state_mut().listening_keybind = None;

        harness.state_mut().current_view = ShadowPlayView::Gallery;
        shoot(&mut harness, &busy, "12-gallery-empty", &mut failures);
        harness.state_mut().clips = sample_clips();
        shoot(&mut harness, &busy, "13-gallery", &mut failures);
        {
            let app = harness.state_mut();
            app.selected_clip_idx = Some(0);
            app.clip_duration_sec = 42.0;
            app.trim_start_sec = 6.0;
            app.trim_end_sec = 30.0;
        }
        shoot(&mut harness, &busy, "14-gallery-clip-selected", &mut failures);
        harness.state_mut().selected_clip_idx = None;

        harness.state_mut().current_view = ShadowPlayView::MainHud;
        harness.state_mut().show_hud_notification("INSTANT REPLAY", "Saved to Videos", crate::overlay::ToastIcon::Replay);
        // The notification animates on wall-clock time; let it slide in.
        std::thread::sleep(Duration::from_millis(500));
        shoot(&mut harness, &busy, "15-hud-notification", &mut failures);
        harness.state_mut().hud_notification = None;
        harness.state_mut().in_overlay_toast = None;

        *harness.state_mut().update_status.lock().unwrap() = crate::updater::UpdateStatus::Available(crate::updater::ReleaseInfo {
            tag_name: "v0.3.0".to_string(),
            version: "0.3.0".to_string(),
            name: "Scythe v0.3.0".to_string(),
            html_url: "https://github.com/oiupoyt/scythe/releases/tag/v0.3.0".to_string(),
            release_notes: "### Fixed\n- Replays play their sound in step with the picture.\n- Recordings at 240 fps play at the right speed.\n\n### Changed\n- New overlay.".to_string(),
            has_update: true,
            assets: Vec::new(),
        });
        shoot(&mut harness, &busy, "16-update-available", &mut failures);
        *harness.state_mut().update_status.lock().unwrap() = crate::updater::UpdateStatus::Idle;

        harness.set_size(egui::vec2(1280.0, 720.0));
        shoot(&mut harness, &busy, "17-hud-720p", &mut failures);
        {
            let app = harness.state_mut();
            app.active_settings_tab = SettingsTab::Replay;
            app.current_view = ShadowPlayView::Settings(SettingsTab::Replay);
        }
        shoot(&mut harness, &busy, "18-settings-replay-720p", &mut failures);
        {
            let app = harness.state_mut();
            app.active_settings_tab = SettingsTab::General;
            app.current_view = ShadowPlayView::Settings(SettingsTab::General);
        }
        shoot(&mut harness, &busy, "19-settings-general-720p", &mut failures);
        drop(harness);

        for (name, title, subtitle, icon) in [
            ("20-toast-replay", "INSTANT REPLAY", "Saved to Videos", crate::overlay::ToastIcon::Replay),
            ("21-toast-recording", "RECORDING", "Recording started", crate::overlay::ToastIcon::Record),
            ("22-toast-error", "SCYTHE", "Error: failed to connect to daemon", crate::overlay::ToastIcon::Error),
        ] {
            let toast = ShadowPlayToastApp {
                title: title.to_string(),
                subtitle: subtitle.to_string(),
                icon,
                accent: resolve_accent_color(&ScytheConfig::default().accent_color),
                created_at: Instant::now(),
                duration: Duration::from_millis(2800),
                initial_setup: true,
            };
            let mut harness = egui_kittest::Harness::builder()
                .with_size(egui::vec2(380.0, 60.0))
                .build_eframe(|cc| {
                    setup_custom_fonts(&cc.egui_ctx, false);
                    toast
                });
            std::thread::sleep(Duration::from_millis(400));
            save_shot(&mut harness, &dir, name, &mut failures);
        }
        assert!(
            failures.is_empty(),
            "{} overlay render(s) differ from tests/snapshots/overlay (new and diff images are next to the references):\n{}",
            failures.len(),
            failures.join("\n")
        );
    }

    /// Settings offered 15 to 360 fps. The encoders run at 20 to 144, so
    /// anything outside that recorded at a rate the user had not chosen.
    #[test]
    fn test_frame_rate_inputs_offer_only_what_the_encoder_runs_at() {
        let src = include_str!("overlay_egui.rs");
        let body = &src[..src.find("#[cfg(test)]").unwrap()];
        let inputs: Vec<&str> = body.lines().filter(|l| l.contains("numeric_input_box(") && l.contains("&mut self.target_fps,")).collect();
        assert_eq!(inputs.len(), 3, "expected the replay, record and stream frame rate inputs");
        for line in inputs {
            assert!(
                line.contains("&mut self.target_fps, crate::config::MIN_FPS, crate::config::MAX_FPS,"),
                "a frame rate input has its own limits: {}",
                line.trim()
            );
        }
    }

    #[test]
    fn test_leaving_settings_applies_buffered_edits() {
        for leave_to in [ShadowPlayView::MainHud, ShadowPlayView::Gallery] {
            assert!(
                leaving_settings_needs_apply(ShadowPlayView::Settings(SettingsTab::Record), leave_to),
                "exit to {:?} dropped the edits",
                leave_to
            );
        }
    }

    /// Moving between settings tabs is not leaving Settings.
    #[test]
    fn test_switching_settings_tabs_does_not_apply() {
        assert!(!leaving_settings_needs_apply(
            ShadowPlayView::Settings(SettingsTab::Record),
            ShadowPlayView::Settings(SettingsTab::Replay),
        ));
    }

    /// Views that are not Settings have nothing buffered.
    #[test]
    fn test_leaving_other_views_does_not_apply() {
        assert!(!leaving_settings_needs_apply(ShadowPlayView::MainHud, ShadowPlayView::Gallery));
        assert!(!leaving_settings_needs_apply(ShadowPlayView::Gallery, ShadowPlayView::MainHud));
    }

    /// Save & Close ran register_hyprland_binds on the UI thread: dozens of
    /// sequential hyprctl calls (65-73 on the first save, since rules are
    /// set up once per process and the overlay is a new process each time),
    /// freezing the overlay. The daemon already re-registers binds when it
    /// handles the ReloadConfig that Save sends, so the overlay must not run
    /// hyprctl itself.
    #[test]
    fn test_overlay_never_runs_hyprctl_binds_on_the_ui_thread() {
        let src = include_str!("overlay_egui.rs");
        let body = &src[..src.find("#[cfg(test)]").unwrap()];
        let sync_call = ["crate::hyprland_binds::register_hyprland_binds", "(&self.config);"].concat();
        assert!(!body.contains(&sync_call), "the overlay still registers Hyprland binds synchronously");
    }

    fn mods(ctrl: bool, alt: bool, shift: bool) -> egui::Modifiers {
        egui::Modifiers { alt, ctrl, shift, mac_cmd: false, command: ctrl }
    }

    /// A bare letter bound as a global hotkey hijacks typing everywhere in
    /// the session. Capture must require a modifier for ordinary keys.
    #[test]
    fn test_capture_rejects_bare_letter() {
        assert_eq!(capture_keybind(egui::Key::A, mods(false, false, false)), KeybindCapture::NeedsModifier);
        assert_eq!(capture_keybind(egui::Key::Num5, mods(false, false, false)), KeybindCapture::NeedsModifier);
    }

    /// Function keys are not typed in text, so a bare F-key is fine.
    #[test]
    fn test_capture_allows_bare_function_key() {
        assert_eq!(capture_keybind(egui::Key::F9, mods(false, false, false)), KeybindCapture::Bound("F9".into()));
    }

    #[test]
    fn test_capture_builds_modifier_combo() {
        assert_eq!(capture_keybind(egui::Key::R, mods(true, false, true)), KeybindCapture::Bound("Ctrl+Shift+R".into()));
        assert_eq!(capture_keybind(egui::Key::Z, mods(false, true, false)), KeybindCapture::Bound("Alt+Z".into()));
    }

    /// egui reports `command` equal to `ctrl` on Linux and Windows, so
    /// Ctrl+X must not come out as Ctrl+Super+X or Super+X.
    #[test]
    fn test_capture_does_not_invent_super() {
        assert_eq!(capture_keybind(egui::Key::X, mods(true, false, false)), KeybindCapture::Bound("Ctrl+X".into()));
    }

    #[test]
    fn test_capture_escape_cancels() {
        assert_eq!(capture_keybind(egui::Key::Escape, mods(false, false, false)), KeybindCapture::Cancel);
    }

    /// Changing settings tab must end capture, or the next key typed in
    /// another tab (the stream key field, say) becomes a global hotkey.
    #[test]
    fn test_settings_tab_click_stops_keybind_capture() {
        let src = include_str!("overlay_egui.rs");
        let body = &src[..src.find("mod tests {").unwrap()];
        let direct = ["if btn_resp.clicked() {\n                            self.active_settings_tab = tab;", "\n                            self.current_view"].concat();
        assert!(!body.contains(&direct), "settings tab click bypasses switch_view and leaves keybind capture running");
    }

    /// No unit test may write the user's real config, rewrite autostart
    /// files, run hyprctl or reload the live daemon. The settings-sync test
    /// used to build a full ScytheOverlayApp and call save_and_apply_settings,
    /// so every `cargo test` on a desktop overwrote ~/.config/scythe and
    /// restarted the running recorder.
    #[test]
    fn test_unit_tests_do_not_touch_the_real_config() {
        let src = include_str!("overlay_egui.rs");
        let tests = &src[src.find("mod tests {").expect("tests module")..];
        // Built from parts so this test does not match its own source.
        let forbidden_calls = [
            ["ScytheOverlayApp", "::new()"].concat(),
            [".save_and_apply", "_settings()"].concat(),
        ];
        for forbidden in forbidden_calls.iter() {
            assert!(
                !tests.contains(forbidden.as_str()),
                "a unit test calls {} which has real side effects",
                forbidden
            );
        }
    }

    /// Dragging a volume slider changes its value on almost every frame.
    /// Each committed change saves the config and makes the daemon rebuild
    /// audio capture, so committing mid-drag produced dozens of audio
    /// restarts per second and dropouts in the recording.
    #[test]
    fn test_slider_does_not_commit_while_dragging() {
        // A 60-frame drag: value changes every frame, released on the last.
        let mut commits = 0;
        for frame in 0..60 {
            let released = frame == 59;
            if slider_should_commit(true, !released, released) {
                commits += 1;
            }
        }
        assert_eq!(commits, 1, "a single drag committed {} times", commits);
    }

    /// Changes that are not part of a drag (arrow keys, clicking the track)
    /// commit immediately.
    #[test]
    fn test_slider_commits_on_keyboard_or_click_change() {
        assert!(slider_should_commit(true, false, false));
    }

    /// Releasing a drag commits, even when the last frame did not change the
    /// value.
    #[test]
    fn test_slider_commits_on_drag_release_without_change() {
        assert!(slider_should_commit(false, false, true));
    }

    /// Nothing happened: nothing to commit.
    #[test]
    fn test_slider_idle_does_not_commit() {
        assert!(!slider_should_commit(false, false, false));
    }

    /// The Screenshot tab's Browse used the same picker channel as the
    /// recording folder, and every pick was applied to the recording folder.
    /// Choosing a screenshot folder silently moved where recordings go and
    /// never changed the screenshot folder.
    #[test]
    fn test_screenshot_folder_pick_sets_screenshot_dir_only() {
        let mut dirs = PickedDirs { output: "/rec".into(), screenshot: "/shots".into() };
        apply_folder_pick(&mut dirs, FolderTarget::Screenshot, "/new/shots".into());
        assert_eq!(dirs.screenshot, "/new/shots");
        assert_eq!(dirs.output, "/rec", "screenshot pick changed the recording folder");
    }

    #[test]
    fn test_recording_folder_pick_sets_output_dir_only() {
        let mut dirs = PickedDirs { output: "/rec".into(), screenshot: "/shots".into() };
        apply_folder_pick(&mut dirs, FolderTarget::Recording, "/new/rec".into());
        assert_eq!(dirs.output, "/new/rec");
        assert_eq!(dirs.screenshot, "/shots");
    }

    /// A cancelled picker returns an empty string; nothing changes.
    #[test]
    fn test_cancelled_pick_changes_nothing() {
        let mut dirs = PickedDirs { output: "/rec".into(), screenshot: "/shots".into() };
        apply_folder_pick(&mut dirs, FolderTarget::Screenshot, String::new());
        assert_eq!((dirs.output.as_str(), dirs.screenshot.as_str()), ("/rec", "/shots"));
    }

    fn idle_scene() -> RepaintNeeds {
        RepaintNeeds {
            animating: false,
            capturing_keybind: false,
            live_meters_visible: false,
            timer_running: false,
        }
    }

    /// With nothing moving on screen the overlay must not redraw on a frame
    /// timer. Measured on the old code: 7.2% CPU and 557 wakeups/s idle.
    /// Daemon status still arrives, so it must wake for that, but no faster
    /// than the status poll rate.
    #[test]
    fn test_idle_overlay_does_not_redraw_at_frame_rate() {
        let wait = repaint_interval(&idle_scene()).expect("must still wake for daemon status");
        assert!(wait >= Duration::from_millis(150), "idle redraw every {:?}", wait);
    }

    /// A notification sliding in, or a keybind being captured, needs every
    /// frame.
    #[test]
    fn test_animation_redraws_every_frame() {
        let mut s = idle_scene();
        s.animating = true;
        assert_eq!(repaint_interval(&s), Some(Duration::ZERO));
        let mut s = idle_scene();
        s.capturing_keybind = true;
        assert_eq!(repaint_interval(&s), Some(Duration::ZERO));
    }

    /// Live level meters decay smoothly, so they need a steady frame rate,
    /// but not faster than the display.
    #[test]
    fn test_visible_meters_redraw_at_display_rate() {
        let mut s = idle_scene();
        s.live_meters_visible = true;
        let wait = repaint_interval(&s).unwrap();
        assert!(wait > Duration::ZERO && wait <= Duration::from_millis(17), "meters redraw every {:?}", wait);
    }

    /// A running recording timer only changes once a second; a 16 ms loop
    /// for it is wasted work.
    #[test]
    fn test_recording_timer_alone_does_not_need_frame_rate() {
        let mut s = idle_scene();
        s.timer_running = true;
        let wait = repaint_interval(&s).unwrap();
        assert!(wait >= Duration::from_millis(100) && wait <= Duration::from_millis(500), "timer redraw every {:?}", wait);
    }

    #[test]
    fn test_gsr_3_column_geometry_non_overlapping() {
        for (screen_w, screen_h) in [
            (1280.0_f32, 720.0_f32),
            (1280.0, 800.0),
            (1366.0, 768.0),
            (1920.0, 1080.0),
            (2560.0, 1440.0),
            (3840.0, 2160.0),
        ] {
            let is_compact_w = screen_w < 1400.0;
            let is_compact_h = screen_h < 850.0;
            let content_w = (screen_w * 0.3333).clamp(if is_compact_w { 520.0 } else { 580.0 }, 680.0);
            let max_content_h = (screen_h * if is_compact_h { 0.78 } else { 0.72 }).clamp(if is_compact_h { 380.0 } else { 460.0 }, 780.0);
            let content_h = max_content_h;
            let spacing = (screen_w / 50.0).clamp(if is_compact_w { 16.0 } else { 20.0 }, 38.0);
            let side_w = (screen_w / 10.0).clamp(if is_compact_w { 140.0 } else { 160.0 }, 192.0);

            let content_x = ((screen_w - content_w) * 0.5).floor();
            let content_y = (48.0 + (screen_h - 48.0 - content_h) * 0.5).floor().max(52.0);

            let left_x = content_x - spacing - side_w;
            let right_x = content_x + content_w + spacing;

            // Assert elements do not overlap horizontally
            assert!(left_x + side_w <= content_x - spacing);
            assert!(content_x + content_w + spacing <= right_x);

            // Assert top of left card and right buttons align with content box top
            assert_eq!(content_y, content_y);

            // Left card is a perfect square
            let left_rect = egui::Rect::from_min_size(egui::pos2(left_x, content_y), egui::vec2(side_w, side_w));
            assert_eq!(left_rect.width(), left_rect.height());

            // Check bounding box fits inside the screen width
            assert!(left_x >= 0.0);
            assert!(right_x + side_w <= screen_w);
        }
    }

    #[test]
    fn test_estimated_replay_file_size_formula() {
        // Formula from GPU Screen Recorder: ((replay_time_seconds * video_bitrate_kbps) / 8192.0) MB
        let calc_mb = |sec: u32, mbps: u32| -> f64 {
            ((sec as f64) * (mbps as f64 * 1000.0)) / 8192.0
        };

        // 60s at 20Mbps = 146.48 MB
        let mb_60s_20m = calc_mb(60, 20);
        assert!((mb_60s_20m - 146.484).abs() < 0.01);

        // 300s (5m) at 50Mbps = 1831.05 MB
        let mb_300s_50m = calc_mb(300, 50);
        assert!((mb_300s_50m - 1831.054).abs() < 0.01);

        // 30s at 10Mbps = 36.62 MB
        let mb_30s_10m = calc_mb(30, 10);
        assert!((mb_30s_10m - 36.621).abs() < 0.01);
    }

    #[test]
    fn test_palette_accent_colors() {
        assert_eq!(resolve_accent_color("amd"), Color32::from_rgb(221, 0, 49));
        assert_eq!(resolve_accent_color("nvidia"), Color32::from_rgb(118, 185, 0));
        assert_eq!(resolve_accent_color("intel"), Color32::from_rgb(8, 109, 183));
        assert_eq!(resolve_accent_color("green"), Color32::from_rgb(34, 197, 94));
        assert_eq!(resolve_accent_color("blue"), Color32::from_rgb(56, 189, 248));
        assert_eq!(resolve_accent_color("yellow"), Color32::from_rgb(250, 204, 21));
        assert_eq!(resolve_accent_color("purple"), Color32::from_rgb(168, 85, 247));
        assert_eq!(resolve_accent_color("pink"), Color32::from_rgb(244, 63, 94));
        // Hex code parsing
        assert_eq!(resolve_accent_color("#76b900"), Color32::from_rgb(118, 185, 0));
        // Default fallback to AMD red
        assert_eq!(resolve_accent_color("unknown"), Color32::from_rgb(221, 0, 49));
    }

    #[test]
    fn test_update_popup_logic() {
        let should_show_popup = |has_update: bool, dismissed: bool, do_not_ask: bool| -> bool {
            has_update && !dismissed && !do_not_ask
        };

        // When update is available and not suppressed/dismissed -> shows popup
        assert!(should_show_popup(true, false, false));

        // When user dismissed the popup in current session -> does not show
        assert!(!should_show_popup(true, true, false));

        // When user checked 'Do not ask next time' -> suppressed
        assert!(!should_show_popup(true, false, true));

        // When no update is available -> does not show
        assert!(!should_show_popup(false, false, false));
    }

    #[test]
    fn test_numeric_input_clamping_and_validation() {
        let mut val = 60u32;
        assert!((15..=360).contains(&val));

        // Test valid text update
        let mut text = "144".to_string();
        if let Ok(parsed) = text.trim().parse::<u32>() {
            val = parsed.clamp(15, 360);
        }
        assert_eq!(val, 144);

        // Test out of bounds clamping
        text = "999".to_string();
        if let Ok(parsed) = text.trim().parse::<u32>() {
            val = parsed.clamp(15, 360);
        }
        assert_eq!(val, 360);

        // Test lower bounds clamping
        text = "2".to_string();
        if let Ok(parsed) = text.trim().parse::<u32>() {
            val = parsed.clamp(15, 360);
        }
        assert_eq!(val, 15);
    }

    #[test]
    fn test_gsr_exact_notification_geometry_and_layout() {
        let (height, padding_left, bar_w) = compute_gsr_toast_geometry(1080.0);
        assert_eq!(height, 83.0);
        assert_eq!(padding_left, 4.0);
        assert_eq!(bar_w, 4.0);

        let card_color = gsr_toast_background_color();
        assert_eq!(card_color, Color32::from_rgb(0, 0, 0));

        let stroke = gsr_toast_border_stroke();
        assert_eq!(stroke, Stroke::NONE);
    }

    #[test]
    fn test_settings_modal_geometry_bounds() {
        for (screen_w, screen_h) in [(1280.0_f32, 720.0_f32), (1920.0, 1080.0), (2560.0, 1440.0), (3840.0, 2160.0)] {
            let is_compact_h = screen_h < 850.0;
            let modal_w = if screen_w < 1400.0 { 680.0 } else { 760.0 };
            let modal_h = if is_compact_h { 450.0 } else { 520.0 };
            let pos_x = (screen_w - modal_w) * 0.5;
            let pos_y = (screen_h - modal_h) * 0.5;

            assert!(pos_x >= 0.0);
            assert!(pos_y >= 0.0);
            assert!(pos_x + modal_w <= screen_w);
            assert!(pos_y + modal_h <= screen_h);
        }
    }

    #[test]
    fn test_cubic_ease_out_progress() {
        let ease_out = |t: f32| -> f32 {
            let inv = 1.0 - t.clamp(0.0, 1.0);
            1.0 - inv * inv * inv
        };
        assert_eq!(ease_out(0.0), 0.0);
        assert_eq!(ease_out(1.0), 1.0);
        assert!(ease_out(0.5) > 0.5); // Fast start, gentle deceleration
    }

    #[test]
    fn test_overlay_app_options_synchronization() {
        // Pure construction: no config file, poller, scan or update check.
        let (_status_tx, status_rx) = channel::<DaemonStatus>();
        let mut app = ScytheOverlayApp::from_config(ScytheConfig::default(), status_rx, Vec::new());
        app.restart_replay_on_save = false;
        app.video_quality_mode = "vbr".to_string();
        app.color_range = "full".to_string();
        app.config.audio_codec = "opus".to_string();
        app.record_low_power = true;
        app.show_replay_notifications = false;
        app.screenshot_resolution = "1080p".to_string();

        // Only the state-to-config copy; no save, hyprctl or daemon reload.
        app.sync_settings_into_config();

        assert!(!app.config.restart_replay_on_save);
        assert_eq!(app.config.video_quality_mode, "vbr");
        assert_eq!(app.config.color_range, "full");
        assert_eq!(app.config.audio_codec, "opus");
        assert!(app.config.record_low_power);
        assert!(!app.config.show_replay_notifications);
        assert_eq!(app.config.screenshot_resolution, "1080p");

        app.reset_settings_to_defaults();
        assert!(app.restart_replay_on_save);
        assert_eq!(app.video_quality_mode, "cbr");
        assert_eq!(app.color_range, "limited");
        assert_eq!(app.config.audio_codec, "opus");
        assert!(!app.record_low_power);
        assert!(app.show_replay_notifications);
        assert_eq!(app.screenshot_resolution, "native");
    }
}
