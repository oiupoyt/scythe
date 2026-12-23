//! Notifications: the one inside the overlay and the one in its own window.

use super::*;

#[derive(Clone, Debug)]
pub struct HudNotification {
    pub title: String,
    pub subtitle: String,
    pub icon: crate::overlay::ToastIcon,
    pub start_time: Instant,
    pub duration_secs: f32,
}

impl ScytheOverlayApp {
    pub fn show_hud_notification(&mut self, title: &str, subtitle: &str, icon: crate::overlay::ToastIcon) {
        self.hud_notification = Some(HudNotification {
            title: title.to_string(),
            subtitle: subtitle.to_string(),
            icon,
            start_time: Instant::now(),
            duration_secs: 2.8,
        });
    }

    pub(crate) fn render_slide_notification(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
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
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn render_scythe_notification_card(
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
            draw_record_icon(painter, icon_center, 11.5, true);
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

#[cfg(unix)]
fn find_gsr_notify() -> Option<std::path::PathBuf> {
    if let Ok(home) = std::env::var("HOME") {
        let local_bin = std::path::PathBuf::from(home).join(".local/bin/gsr-notify");
        if local_bin.exists() {
            return Some(local_bin);
        }
    }
    let usr_bin = std::path::PathBuf::from("/usr/bin/gsr-notify");
    if usr_bin.exists() {
        return Some(usr_bin);
    }
    let usr_local_bin = std::path::PathBuf::from("/usr/local/bin/gsr-notify");
    if usr_local_bin.exists() {
        return Some(usr_local_bin);
    }
    None
}

pub fn show_shadowplay_toast(title: &str, subtitle: &str, icon: ToastIcon) {
    #[cfg(unix)]
    {
        if let Some(gsr_bin) = find_gsr_notify() {
            let _ = std::process::Command::new("pkill")
                .args(["-SIGINT", "-f", "gsr-notify"])
                .status();

            let cfg = crate::config::ScytheConfig::load();
            let accent = resolve_accent_color(&cfg.accent_color);
            let bg_hex = format!("{:02X}{:02X}{:02X}", accent.r(), accent.g(), accent.b());
            let bg_hex = bg_hex.as_str();

            let (icon_arg, icon_color, bg_color) = match icon {
                ToastIcon::Record => (Some("record"), "FFFFFF", bg_hex),
                ToastIcon::Replay | ToastIcon::Save => (Some("replay"), "FFFFFF", bg_hex),
                ToastIcon::Screenshot => (Some("screenshot"), "FFFFFF", bg_hex),
                ToastIcon::Error => (None, "FF0000", "FF0000"),
                _ => (None, "FFFFFF", bg_hex),
            };

            let text = if subtitle.is_empty() {
                title.to_string()
            } else if title.is_empty() {
                subtitle.to_string()
            } else {
                format!("{}: {}", title, subtitle)
            };

            let mut cmd = std::process::Command::new(gsr_bin);
            cmd.args([
                "--text", &text,
                "--timeout", "3.0",
                "--icon-color", icon_color,
                "--bg-color", bg_color,
            ]);
            if let Some(ic) = icon_arg {
                cmd.args(["--icon", ic]);
            }
            cmd.stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null());

            if cmd.spawn().is_ok() {
                return;
            }
        }
    }

    let icon_str = match icon {
        ToastIcon::Replay => "replay",
        ToastIcon::Record => "record",
        ToastIcon::Save => "save",
        ToastIcon::Cursor => "cursor",
        ToastIcon::Screenshot => "screenshot",
        ToastIcon::Error => "error",
        ToastIcon::Info => "info",
    };
    let toast_argv = ["--toast", title, subtitle, icon_str];
    let _ = crate::platform::self_command()
        .args(toast_argv)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();
}

pub struct ShadowPlayToastApp {
    pub(crate) title: String,
    pub(crate) subtitle: String,
    pub(crate) icon: crate::overlay::ToastIcon,
    pub(crate) accent: Color32,
    pub(crate) created_at: Instant,
    pub(crate) duration: Duration,
    pub(crate) initial_setup: bool,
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
