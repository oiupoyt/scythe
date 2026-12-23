//! Text for folders, durations, sizes, ages and codecs.

use super::*;

/// The last component of a folder path, for messages like "Saved to Videos".
pub(crate) fn folder_label(dir: &str) -> String {
    let trimmed = dir.trim().trim_end_matches(['/', '\\']);
    std::path::Path::new(trimmed)
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| dir.trim().to_string())
}

/// "45 s", "2 min" or "2 min 30 s".
pub(crate) fn duration_label(seconds: u32) -> String {
    match (seconds / 60, seconds % 60) {
        (0, s) => format!("{} s", s),
        (m, 0) => format!("{} min", m),
        (m, s) => format!("{} min {} s", m, s),
    }
}

/// A length of video as a clock: "0:42", "12:05", "1:02:03".
pub(crate) fn clock_label(seconds: f32) -> String {
    let total = seconds.max(0.0).round() as u32;
    if total >= 3600 {
        format!("{}:{:02}:{:02}", total / 3600, (total / 60) % 60, total % 60)
    } else {
        format!("{}:{:02}", total / 60, total % 60)
    }
}

pub(crate) fn clip_size_label(bytes: u64) -> String {
    let mb = bytes as f64 / (1024.0 * 1024.0);
    if mb >= 1024.0 {
        format!("{:.2} GB", mb / 1024.0)
    } else {
        format!("{:.1} MB", mb)
    }
}

/// How long ago a clip was written, to the nearest unit below.
pub(crate) fn clip_age_label(modified: SystemTime, now: SystemTime) -> String {
    let minutes = now.duration_since(modified).map(|d| d.as_secs() / 60).unwrap_or(0);
    match minutes {
        0 => "just now".to_string(),
        m if m < 60 => format!("{} min ago", m),
        m if m < 60 * 24 => format!("{} h ago", m / 60),
        m if m < 60 * 48 => "1 day ago".to_string(),
        m => format!("{} days ago", m / (60 * 24)),
    }
}

pub(crate) fn video_codec_label(codec: &str) -> &'static str {
    match codec.to_lowercase().as_str() {
        "hevc" | "h265" => "HEVC",
        "av1" => "AV1",
        _ => "H.264",
    }
}
