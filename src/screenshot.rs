//! Taking a screenshot, for the command line, the hotkey and the overlay.

use crate::capture::Frame;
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

    capture_screen(&path, jpeg, config.screenshot_cursor)?;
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

/// Writes a captured picture, as a PNG or a JPEG by the name of the file.
pub fn save(frame: &Frame, path: &Path) -> Result<(), String> {
    let Frame::Raw { width, height, stride, data } = frame else {
        return Err("the picture is on the GPU".to_string());
    };
    let row = *width as usize * 4;
    if *stride as usize == 0 || data.len() < (*stride as usize * (*height as usize).saturating_sub(1)) + row {
        return Err("the picture is not complete".to_string());
    }
    let mut pixels = Vec::with_capacity(*width as usize * *height as usize * 3);
    for line in data.chunks(*stride as usize).take(*height as usize) {
        for bgrx in line[..row].chunks_exact(4) {
            pixels.extend_from_slice(&[bgrx[2], bgrx[1], bgrx[0]]);
        }
    }
    let picture = image::RgbImage::from_raw(*width, *height, pixels).ok_or("the picture is not complete")?;
    write(&picture, path).map_err(|e| {
        let _ = std::fs::remove_file(path);
        e.to_string()
    })
}

fn write(picture: &image::RgbImage, path: &Path) -> image::ImageResult<()> {
    let mut file = std::io::BufWriter::new(std::fs::File::create(path)?);
    let is_jpeg = path.extension().is_some_and(|extension| extension == "jpg");
    if is_jpeg {
        picture.write_with_encoder(image::codecs::jpeg::JpegEncoder::new_with_quality(&mut file, 90))?;
    } else {
        picture.write_with_encoder(image::codecs::png::PngEncoder::new(&mut file))?;
    }
    std::io::Write::flush(&mut file)?;
    Ok(())
}

#[cfg(target_os = "linux")]
fn capture_screen(path: &Path, jpeg: bool, cursor: bool) -> Result<(), String> {
    if crate::session::current() == Some(crate::session::Session::X11) {
        use crate::capture::FrameSource;
        // The screen in use, as the recorder would capture it.
        let screen = crate::capture::target::Target::Screen { output: String::new() };
        let frame = crate::capture::x11::X11Capture::open(screen, 60, cursor).and_then(|mut screen| screen.next_frame());
        return save(&frame.map_err(|e| e.to_string())?, path);
    }
    // Sway, Hyprland and their kind. It leaves the cursor out if asked to.
    let mut grim = std::process::Command::new("grim");
    if cursor {
        grim.arg("-c");
    }
    if jpeg {
        grim.args(["-t", "jpeg", "-q", "90"]);
    }
    if grim.arg(path).stderr(std::process::Stdio::null()).status().is_ok_and(|status| status.success()) {
        return Ok(());
    }
    // The recorder has the screen already, without a dialog or a flash.
    let recorder_works = crate::ipc::query_status().is_ok_and(|status| status.problem.is_none());
    if recorder_works && crate::ipc::send_command(crate::ipc::Command::Screenshot(path.to_string_lossy().into_owned())).is_ok() {
        return Ok(());
    }
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|e| e.to_string())?;
    let taken = runtime.block_on(ask_portal()).map_err(|e| format!("the desktop took none: {}", e))?;
    let moved = move_picture(&taken, path);
    let _ = std::fs::remove_file(&taken);
    moved
}

/// Has the desktop take a screenshot. Returns the file.
#[cfg(target_os = "linux")]
async fn ask_portal() -> ashpd::Result<PathBuf> {
    crate::capture::wayland::name_ourselves().await;
    let request = ashpd::desktop::screenshot::Screenshot::request().interactive(false).modal(false);
    Ok(path_of(request.send().await?.response()?.uri().as_str()))
}

/// The path in a file:// address, where special characters are written as %20.
#[cfg(target_os = "linux")]
fn path_of(uri: &str) -> PathBuf {
    use std::os::unix::ffi::OsStringExt;
    let mut rest = uri.strip_prefix("file://").unwrap_or(uri).as_bytes();
    let mut path = Vec::new();
    while let Some((&byte, after)) = rest.split_first() {
        let code = after.get(..2).and_then(|hex| u8::from_str_radix(std::str::from_utf8(hex).ok()?, 16).ok());
        match code {
            Some(code) if byte == b'%' => {
                path.push(code);
                rest = &after[2..];
            }
            _ => {
                path.push(byte);
                rest = after;
            }
        }
    }
    std::ffi::OsString::from_vec(path).into()
}

/// Copies a picture, in the format that the new name asks for.
#[cfg(target_os = "linux")]
fn move_picture(from: &Path, to: &Path) -> Result<(), String> {
    if from.extension() == to.extension() {
        return std::fs::copy(from, to).map(|_| ()).map_err(|e| e.to_string());
    }
    let picture = image::open(from).map_err(|e| e.to_string())?;
    write(&picture.to_rgb8(), to).map_err(|e| e.to_string())
}

#[cfg(target_os = "windows")]
fn capture_screen(path: &Path, _jpeg: bool, _cursor: bool) -> Result<(), String> {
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
    Ok(())
}

#[cfg(not(any(target_os = "linux", target_os = "windows")))]
fn capture_screen(_path: &Path, _jpeg: bool, _cursor: bool) -> Result<(), String> {
    Err("not supported on this system".to_string())
}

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

    #[test]
    fn test_a_captured_picture_keeps_its_colours() {
        let (dir, _) = shot("save");
        // Two rows of blue and red as BGRX, each with padding after it.
        let row = [255, 0, 0, 0, 0, 0, 255, 0, 9, 9, 9, 9];
        let frame = Frame::Raw { width: 2, height: 2, stride: 12, data: std::sync::Arc::new(row.repeat(2)) };
        let path = dir.join("picture.png");
        save(&frame, &path).unwrap();
        let picture = image::open(&path).unwrap().to_rgb8();
        let short = Frame::Raw { width: 2, height: 2, stride: 12, data: std::sync::Arc::new(vec![0; 12]) };
        let refused = save(&short, &path);
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(picture.dimensions(), (2, 2));
        assert_eq!((picture.get_pixel(0, 1).0, picture.get_pixel(1, 1).0), ([0, 0, 255], [255, 0, 0]));
        assert!(refused.is_err());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn test_portal_addresses_become_paths() {
        assert_eq!(path_of("file:///home/me/Bild%20schirm%C3%A9.png"), Path::new("/home/me/Bild schirm\u{e9}.png"));
        assert_eq!(path_of("file:///100%"), Path::new("/100%"));
    }
}
