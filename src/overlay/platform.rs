//! Talking to the desktop: folders, dialogs, monitors and the recorder process.

use super::*;

/// Opens a folder, or the folder a file is in with the file selected.
pub(crate) fn open_folder(path: &std::path::Path) {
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
            let mut cmd = std::process::Command::new("explorer.exe");
            if is_file {
                let p_str = p.to_string_lossy().replace('/', "\\");
                cmd.arg(format!("/select,{}", p_str));
            } else {
                let f_str = folder.to_string_lossy().replace('/', "\\");
                cmd.arg(&f_str);
            }
            let _ = crate::platform::no_window(&mut cmd).spawn();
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

/// Which setting a folder picker result belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FolderTarget {
    Recording,
    Screenshot,
}

impl FolderTarget {
    /// The setting that holds this folder.
    pub(crate) fn setting(self, config: &mut ScytheConfig) -> &mut String {
        match self {
            Self::Recording => &mut config.output_directory,
            Self::Screenshot => &mut config.screenshot_directory,
        }
    }
}

const PICKER_TITLE: &str = "Select a folder for Scythe";

/// Shows the system's folder dialog and waits for it. None if it was
/// cancelled.
#[cfg(target_os = "windows")]
pub(crate) fn pick_folder(current: &str) -> Option<String> {
    use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx};
    use windows::Win32::UI::Shell::{FOS_FORCEFILESYSTEM, FOS_PICKFOLDERS, FileOpenDialog, IFileOpenDialog, SIGDN_FILESYSPATH};

    let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    if let Ok(dialog) = unsafe { CoCreateInstance::<_, IFileOpenDialog>(&FileOpenDialog, None, CLSCTX_INPROC_SERVER) } {
        unsafe {
            let _ = dialog.SetTitle(&windows::core::HSTRING::from(PICKER_TITLE));
            if dialog.SetOptions(FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM).is_ok()
                && dialog.Show(None).is_ok()
                && let Ok(item) = dialog.GetResult()
                && let Ok(name) = item.GetDisplayName(SIGDN_FILESYSPATH)
            {
                let folder = name.to_string().unwrap_or_default();
                if !folder.is_empty() {
                    return Some(folder);
                }
            }
        }
    }

    // Fallback to PowerShell if the COM dialog is unavailable.
    let start = current.replace('/', "\\").replace('\'', "''");
    let script = format!(
        "[System.Reflection.Assembly]::LoadWithPartialName('System.Windows.Forms') | Out-Null; \
         $f = New-Object System.Windows.Forms.FolderBrowserDialog; \
         $f.Description = '{}'; \
         $f.UseDescriptionForTitle = $true; \
         if (Test-Path '{}') {{ $f.SelectedPath = '{}' }}; \
         if ($f.ShowDialog() -eq [System.Windows.Forms.DialogResult]::OK) {{ Write-Output $f.SelectedPath }}",
        PICKER_TITLE, start, start
    );
    let mut cmd = std::process::Command::new("powershell.exe");
    cmd.args(["-NoProfile", "-NonInteractive", "-WindowStyle", "Hidden", "-STA", "-Command", &script]);
    picked_folder(crate::platform::no_window(&mut cmd))
}

/// Shows the system's folder dialog and waits for it. None if it was
/// cancelled.
#[cfg(not(target_os = "windows"))]
pub(crate) fn pick_folder(current: &str) -> Option<String> {
    // Hyprland would tile the dialog behind the overlay.
    for window in [format!("title = \"{}\"", PICKER_TITLE), "class = \"org.kde.kdialog\"".into(), "class = \"kdialog\"".into()] {
        let rule = format!("hl.window_rule({{ match = {{ {} }}, float = true, pin = true, stay_focused = true, center = true }})", window);
        let _ = std::process::Command::new("hyprctl").args(["eval", &rule]).output();
    }

    let mut kdialog = std::process::Command::new("kdialog");
    kdialog.args(["--title", PICKER_TITLE, "--getexistingdirectory", current]);
    let mut zenity = std::process::Command::new("zenity");
    zenity.args(["--title", PICKER_TITLE, "--file-selection", "--directory", &format!("--filename={}", current)]);
    for dialog in [&mut kdialog, &mut zenity] {
        // Only a dialog that could not open falls through to the next.
        // Cancelling, which both report as 1, must not open another.
        if let Ok(out) = dialog.output()
            && matches!(out.status.code(), Some(0 | 1))
        {
            return non_empty(&out.stdout);
        }
    }
    None
}

#[cfg(target_os = "windows")]
fn picked_folder(dialog: &mut std::process::Command) -> Option<String> {
    dialog.output().ok().and_then(|out| non_empty(&out.stdout))
}

fn non_empty(output: &[u8]) -> Option<String> {
    let text = String::from_utf8_lossy(output).trim().to_string();
    (!text.is_empty()).then_some(text)
}

/// Plays a short sound, to check that system audio is picked up.
pub(crate) fn play_chime() {
    std::thread::spawn(|| {
        #[cfg(target_os = "linux")]
        {
            let sounds = ["audio-channel-front-center.oga", "complete.oga", "bell.oga"];
            let sound = sounds
                .iter()
                .map(|name| std::path::Path::new("/usr/share/sounds/freedesktop/stereo").join(name))
                .find(|path| path.exists());
            if let Some(path) = sound {
                let _ = std::process::Command::new("paplay").arg(path).status();
            }
        }
        #[cfg(target_os = "windows")]
        {
            let mut cmd = std::process::Command::new("powershell");
            cmd.args(["-NoProfile", "-Command", "[console]::beep(880, 250)"]);
            let _ = crate::platform::no_window(&mut cmd).status();
        }
    });
}

/// Starts the recorder. A second one exits by itself.
pub(crate) fn spawn_daemon_process() {
    let mut cmd = crate::platform::self_command();
    cmd.arg("daemon");

    let _ = cmd
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();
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
