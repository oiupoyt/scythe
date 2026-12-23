//! Taking a screenshot, for the command line, the hotkey and the overlay.

use crate::config::ScytheConfig;
use std::path::{Path, PathBuf};

/// Takes a screenshot the way the config asks and returns the saved file.
pub fn take(config: &ScytheConfig) -> Result<PathBuf, String> {
    let dir = ScytheConfig::expand_tilde(&config.screenshot_directory);
    std::fs::create_dir_all(&dir).map_err(|e| format!("Cannot create {}: {}", dir.display(), e))?;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let jpeg = matches!(config.screenshot_format.to_lowercase().as_str(), "jpg" | "jpeg");
    let path = dir.join(format!("Screenshot_{}.{}", now, if jpeg { "jpg" } else { "png" }));

    capture_screen(&path, jpeg, config.screenshot_cursor);
    if !path.exists() {
        return Err("No screenshot tool could capture the screen".to_string());
    }
    if let Some(size) = scaled_size(&config.screenshot_resolution) {
        scale_in_place(&path, |input, output| {
            let mut cmd = std::process::Command::new("ffmpeg");
            cmd.args(["-v", "error", "-nostdin", "-y", "-i"])
                .arg(input)
                .args(["-vf", &format!("scale={}:flags=lanczos", size)])
                .arg(output);
            crate::platform::no_window(&mut cmd).status().is_ok_and(|s| s.success())
        });
    }
    Ok(path)
}

/// The ffmpeg size for a resolution preset. None keeps the captured size.
fn scaled_size(preset: &str) -> Option<&'static str> {
    match preset {
        "720p" => Some("1280:720"),
        "1080p" => Some("1920:1080"),
        "1440p" => Some("2560:1440"),
        "2160p" => Some("3840:2160"),
        _ => None,
    }
}

/// Replaces an image with a scaled copy made by `scale(input, output)`,
/// which returns whether it worked. If it did not, the image stays as it is.
fn scale_in_place(path: &Path, scale: impl FnOnce(&Path, &Path) -> bool) {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    // Same extension, so ffmpeg writes the same format.
    let scaled = path.with_file_name(format!("tmp_{}", name));
    if !(scale(path, &scaled) && std::fs::rename(&scaled, path).is_ok()) {
        eprintln!("Could not resize {}; keeping it at full size", path.display());
        let _ = std::fs::remove_file(&scaled);
    }
}

#[cfg(target_os = "linux")]
fn capture_screen(path: &Path, jpeg: bool, cursor: bool) {
    let mut grim = std::process::Command::new("grim");
    if cursor {
        grim.arg("-c");
    }
    if jpeg {
        grim.args(["-t", "jpeg", "-q", "90"]);
    }
    let _ = grim.arg(path).status();
    if !path.exists() {
        let _ = std::process::Command::new("import").args(["-window", "root"]).arg(path).status();
    }
}

#[cfg(target_os = "windows")]
fn capture_screen(path: &Path, _jpeg: bool, _cursor: bool) {
    let script = format!(
        "Add-Type -AssemblyName System.Windows.Forms,System.Drawing; \
         $b = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds; \
         $bmp = New-Object System.Drawing.Bitmap $b.Width, $b.Height; \
         $g = [System.Drawing.Graphics]::FromImage($bmp); \
         $g.CopyFromScreen($b.Location, [System.Drawing.Point]::Empty, $b.Size); \
         $bmp.Save('{}'); $g.Dispose(); $bmp.Dispose()",
        path.to_string_lossy().replace('/', "\\").replace('\'', "''")
    );
    let mut cmd = std::process::Command::new("powershell");
    cmd.args(["-NoProfile", "-NonInteractive", "-WindowStyle", "Hidden", "-Command", &script]);
    let _ = crate::platform::no_window(&mut cmd).status();
}

#[cfg(not(any(target_os = "linux", target_os = "windows")))]
fn capture_screen(_path: &Path, _jpeg: bool, _cursor: bool) {}

#[cfg(test)]
mod tests {
    use super::*;

    fn shot(name: &str) -> (PathBuf, PathBuf) {
        let dir = std::env::temp_dir().join(format!("scythe-shot-{}-{}", name, std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("Screenshot_1.png");
        std::fs::write(&path, "captured").unwrap();
        (dir, path)
    }

    /// With a resolution preset set and ffmpeg missing or failing, the
    /// screenshot was deleted and reported as saved.
    #[test]
    fn test_a_failed_resize_keeps_the_screenshot() {
        let (dir, path) = shot("fail");
        scale_in_place(&path, |_, _| false);
        let left = std::fs::read_to_string(&path).ok();
        let files = std::fs::read_dir(&dir).unwrap().count();
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(left.as_deref(), Some("captured"), "the screenshot is gone");
        assert_eq!(files, 1, "a temporary file was left behind");
    }

    #[test]
    fn test_a_resize_replaces_the_screenshot() {
        let (dir, path) = shot("ok");
        scale_in_place(&path, |_, output| std::fs::write(output, "scaled").is_ok());
        let left = std::fs::read_to_string(&path).ok();
        let files = std::fs::read_dir(&dir).unwrap().count();
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(left.as_deref(), Some("scaled"));
        assert_eq!(files, 1, "a temporary file was left behind");
    }
}
