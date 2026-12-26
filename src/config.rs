use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;

fn default_true() -> bool { true }
fn default_replay_duration() -> u32 { 60 }
fn default_replay_bitrate() -> u32 { 18000 }
fn default_record_bitrate() -> u32 { 20000 }
fn default_fps() -> u32 { 60 }
fn default_video_codec() -> String { "h264".to_string() }
fn default_audio_device() -> String { "default".to_string() }
fn default_audio_mode() -> String { "system".to_string() }
fn default_save_hotkey() -> String { "Ctrl+Shift+R".to_string() }
fn default_menu_hotkey() -> String { "Alt+Z".to_string() }
fn default_record_hotkey() -> String { "Ctrl+Shift+F9".to_string() }
fn default_cursor_hotkey() -> String { "Ctrl+Shift+F10".to_string() }
fn default_mic_volume() -> f32 { 0.60 }
fn default_system_volume() -> f32 { 1.00 }
fn default_accent_color() -> String { "blue".to_string() }

fn default_stream_service() -> String { "twitch".to_string() }
fn default_stream_url() -> String { "rtmp://live.twitch.tv/app/".to_string() }
fn default_screenshot_hotkey() -> String { "Ctrl+Shift+S".to_string() }
fn default_screenshot_format() -> String { "png".to_string() }
fn default_video_quality_mode() -> String { "cbr".to_string() }
fn default_color_range() -> String { "limited".to_string() }
fn default_audio_codec() -> String { "opus".to_string() }
fn default_screenshot_quality() -> u32 { 90 }
fn default_screenshot_preset() -> String { "balanced".to_string() }
fn default_pause_hotkey() -> String { "Ctrl+Shift+F8".to_string() }
fn default_mute_mic_hotkey() -> String { "Ctrl+Shift+M".to_string() }
fn default_mute_sys_hotkey() -> String { "Ctrl+Shift+N".to_string() }
fn default_screenshot_resolution() -> String { "native".to_string() }
fn default_capture_target() -> String { "screen".to_string() }

/// Frame rates the encoders are opened at. The config, Settings and the
/// recorder clock all stay inside this range, so the timestamps the
/// recorder issues match the time base the encoder was given.
pub const MIN_FPS: u32 = 20;
pub const MAX_FPS: u32 = 144;

/// Something that can be recorded.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum AudioSource {
    /// Everything the system plays.
    System,
    /// The microphone chosen in `audio_device`.
    Microphone,
    /// One application, by name.
    App(String),
    /// One input or output, by the name the sound server gives it.
    Device(String),
}

impl AudioSource {
    fn label(&self) -> &str {
        match self {
            Self::System => "System",
            Self::Microphone => "Microphone",
            Self::App(name) | Self::Device(name) => name,
        }
    }
}

/// A sound track of the recorded files. It mixes its sources.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioTrack {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub sources: Vec<AudioSource>,
}

impl AudioTrack {
    /// The name, or what is in it if it has none.
    pub fn title(&self) -> String {
        if self.name.trim().is_empty() {
            self.sources.iter().map(AudioSource::label).collect::<Vec<_>>().join(", ")
        } else {
            self.name.trim().to_string()
        }
    }
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct ScytheConfig {
    #[serde(default = "default_accent_color")]
    pub accent_color: String,
    #[serde(default = "default_true")]
    pub replay_enabled: bool,
    #[serde(default = "default_replay_duration")]
    pub replay_duration_sec: u32,
    #[serde(default = "default_replay_bitrate")]
    pub replay_bitrate_kbps: u32,
    
    #[serde(default = "default_record_bitrate")]
    pub record_bitrate_kbps: u32,
    #[serde(default = "default_fps")]
    pub fps: u32,
    #[serde(default = "default_video_codec")]
    pub video_codec: String,
    #[serde(default = "ScytheConfig::default_output_directory")]
    pub output_directory: String,
    #[serde(default = "default_true")]
    pub show_cursor: bool,
    #[serde(default = "default_audio_device")]
    pub audio_device: String,
    #[serde(default = "default_audio_mode")]
    pub audio_mode: String,
    #[serde(default = "default_mic_volume")]
    pub mic_volume: f32,
    #[serde(default = "default_system_volume")]
    pub system_volume: f32,
    /// Empty for one track made by `audio_mode`.
    #[serde(default)]
    pub audio_tracks: Vec<AudioTrack>,
    
    #[serde(default)]
    pub autostart: bool,
    #[serde(default)]
    pub autostart_replay: bool,
    #[serde(default)]
    pub autostart_overlay: bool,
    #[serde(default = "default_save_hotkey")]
    pub save_hotkey: String,
    #[serde(default = "default_menu_hotkey")]
    pub menu_hotkey: String,
    #[serde(default = "default_record_hotkey")]
    pub record_hotkey: String,
    #[serde(default = "default_cursor_hotkey")]
    pub cursor_hotkey: String,
    #[serde(default = "default_true")]
    pub auto_check_updates: bool,
    #[serde(default)]
    pub do_not_ask_updates: bool,
    #[serde(default = "default_stream_service")]
    pub stream_service: String,
    #[serde(default = "default_stream_url")]
    pub stream_url: String,
    #[serde(default)]
    pub stream_key: String,

    #[serde(default = "default_screenshot_hotkey")]
    pub screenshot_hotkey: String,
    #[serde(default = "ScytheConfig::default_screenshot_directory")]
    pub screenshot_directory: String,
    #[serde(default = "default_screenshot_format")]
    pub screenshot_format: String,
    #[serde(default)]
    pub screenshot_cursor: bool,

    #[serde(default = "default_video_quality_mode")]
    pub video_quality_mode: String,
    #[serde(default = "default_color_range")]
    pub color_range: String,
    #[serde(default = "default_audio_codec")]
    pub audio_codec: String,
    #[serde(default)]
    pub record_low_power: bool,
    #[serde(default = "default_true")]
    pub show_replay_notifications: bool,

    #[serde(default = "default_true")]
    pub restart_replay_on_save: bool,
    #[serde(default)]
    pub autostart_power_only: bool,

    #[serde(default = "default_screenshot_quality")]
    pub screenshot_quality: u32,
    #[serde(default = "default_screenshot_preset")]
    pub screenshot_preset: String,
    #[serde(default = "default_pause_hotkey")]
    pub pause_hotkey: String,
    #[serde(default = "default_mute_mic_hotkey")]
    pub mute_mic_hotkey: String,
    #[serde(default = "default_mute_sys_hotkey")]
    pub mute_sys_hotkey: String,
    #[serde(default)]
    pub replay_toggle_hotkey: String,
    #[serde(default)]
    pub save_1min_hotkey: String,
    #[serde(default)]
    pub save_10min_hotkey: String,
    #[serde(default)]
    pub stream_hotkey: String,
    /// Whether gamepads can open the overlay and save replays.
    #[serde(default)]
    pub controller_enabled: bool,
    #[serde(default = "default_screenshot_resolution")]
    pub screenshot_resolution: String,
    #[serde(default)]
    pub use_monospace_font: bool,

    /// "screen", "window" or "region".
    #[serde(default = "default_capture_target")]
    pub capture_target: String,
    /// An output name. Empty for the one in use.
    #[serde(default)]
    pub capture_screen: String,
    /// x, y, width and height in pixels of the desktop.
    #[serde(default)]
    pub capture_region: Option<[i32; 4]>,
    /// The X11 window to capture, as "0x3a00007". Empty for the focused one.
    /// Wayland lets the user pick in the portal's dialog instead.
    #[serde(default)]
    pub capture_window: String,
}

impl Default for ScytheConfig {
    fn default() -> Self {
        Self {
            accent_color: default_accent_color(),
            replay_enabled: true,
            replay_duration_sec: default_replay_duration(),
            replay_bitrate_kbps: default_replay_bitrate(),
            
            record_bitrate_kbps: default_record_bitrate(),
            fps: default_fps(),
            video_codec: default_video_codec(),
            output_directory: Self::default_output_directory(),
            show_cursor: true,
            audio_device: default_audio_device(),
            audio_mode: default_audio_mode(),
            mic_volume: default_mic_volume(),
            system_volume: default_system_volume(),
            audio_tracks: Vec::new(),
            
            autostart: false,
            autostart_replay: false,
            autostart_overlay: false,
            save_hotkey: default_save_hotkey(),
            menu_hotkey: default_menu_hotkey(),
            record_hotkey: default_record_hotkey(),
            cursor_hotkey: default_cursor_hotkey(),
            auto_check_updates: true,
            do_not_ask_updates: false,
            stream_service: default_stream_service(),
            stream_url: default_stream_url(),
            stream_key: String::new(),

            screenshot_hotkey: default_screenshot_hotkey(),
            screenshot_directory: Self::default_screenshot_directory(),
            screenshot_format: default_screenshot_format(),
            screenshot_cursor: false,

            video_quality_mode: default_video_quality_mode(),
            color_range: default_color_range(),
            audio_codec: default_audio_codec(),
            record_low_power: false,
            show_replay_notifications: true,

            restart_replay_on_save: true,
            autostart_power_only: false,

            screenshot_quality: default_screenshot_quality(),
            screenshot_preset: default_screenshot_preset(),
            pause_hotkey: default_pause_hotkey(),
            mute_mic_hotkey: default_mute_mic_hotkey(),
            mute_sys_hotkey: default_mute_sys_hotkey(),
            replay_toggle_hotkey: String::new(),
            save_1min_hotkey: String::new(),
            save_10min_hotkey: String::new(),
            stream_hotkey: String::new(),
            controller_enabled: false,
            screenshot_resolution: default_screenshot_resolution(),
            use_monospace_font: false,
            capture_target: default_capture_target(),
            capture_screen: String::new(),
            capture_region: None,
            capture_window: String::new(),
        }
    }
}

/// The settings that differ between two configs.
///
/// The overlay, the CLI and the daemon all write the config file. Writing a
/// whole config back undoes whatever another of them saved since it was
/// read, so changes are written as a patch on top of the current file.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ConfigPatch(serde_json::Map<String, serde_json::Value>);

impl ConfigPatch {
    pub fn between(old: &ScytheConfig, new: &ScytheConfig) -> Self {
        let (Some(old), Some(new)) = (as_fields(old), as_fields(new)) else {
            return Self::default();
        };
        Self(new.into_iter().filter(|(name, value)| old.get(name) != Some(value)).collect())
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Whether the patch changes this setting, named as in the config file.
    pub fn changes(&self, setting: &str) -> bool {
        self.0.contains_key(setting)
    }

    pub fn apply_to(&self, config: &ScytheConfig) -> ScytheConfig {
        let Some(mut fields) = as_fields(config) else {
            return config.clone();
        };
        fields.extend(self.0.clone());
        serde_json::from_value(serde_json::Value::Object(fields)).unwrap_or_else(|_| config.clone())
    }
}

fn as_fields(config: &ScytheConfig) -> Option<serde_json::Map<String, serde_json::Value>> {
    match serde_json::to_value(config) {
        Ok(serde_json::Value::Object(fields)) => Some(fields),
        _ => None,
    }
}

impl ScytheConfig {
    pub fn default_output_directory() -> String {
        if let Some(video) = dirs::video_dir() {
            return video.to_string_lossy().to_string();
        }
        if let Some(home) = dirs::home_dir() {
            return home.join("Videos").to_string_lossy().to_string();
        }
        "~/Videos".to_string()
    }

    pub fn default_screenshot_directory() -> String {
        if let Some(pic) = dirs::picture_dir() {
            return pic.join("Screenshots").to_string_lossy().to_string();
        }
        if let Some(home) = dirs::home_dir() {
            return home.join("Pictures").join("Screenshots").to_string_lossy().to_string();
        }
        Self::default_output_directory()
    }

    pub fn config_path() -> PathBuf {
        let base = dirs::config_dir().unwrap_or_else(|| PathBuf::from("."));
        base.join("scythe").join("config.json")
    }

    pub fn expand_tilde(path: &str) -> PathBuf {
        let trimmed = path.trim();
        if let Some(sub) = trimmed.strip_prefix("~/").or_else(|| trimmed.strip_prefix("~\\")) {
            if let Some(home) = dirs::home_dir() {
                return home.join(sub);
            }
        } else if trimmed == "~"
            && let Some(home) = dirs::home_dir() {
                return home;
        }
        PathBuf::from(trimmed)
    }

    pub fn resolve_save_path(&self, filename: &str) -> String {
        let mut p = Self::expand_tilde(&self.output_directory);
        let _ = fs::create_dir_all(&p);
        p.push(filename);

        if !p.exists() {
            return p.to_string_lossy().to_string();
        }

        let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or("recording");
        let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("mp4");
        let parent = p.parent().unwrap_or_else(|| std::path::Path::new("."));

        for counter in 1..10000 {
            let candidate = parent.join(format!("{}_{}.{}", stem, counter, ext));
            if !candidate.exists() {
                return candidate.to_string_lossy().to_string();
            }
        }

        p.to_string_lossy().to_string()
    }

    pub fn load() -> Self {
        let path = Self::config_path();
        if let Some(cfg) = Self::read_primary(&path) {
            return cfg;
        }
        let default_cfg = Self::default();
        // Only create a config when none exists. A file that exists but
        // failed to parse (mid-edit, hand-edited typo) must not be replaced
        // with defaults, or the stream key, folders and hotkeys are lost.
        if !path.exists() {
            let _ = default_cfg.save();
        }
        default_cfg
    }

    /// Reads the config file. Unlike `load`, this says so when there is a
    /// mistake in it, instead of going on with the defaults.
    pub fn read() -> Result<Self, String> {
        Self::read_file(&Self::config_path())
    }

    fn read_file(path: &std::path::Path) -> Result<Self, String> {
        match Self::read_primary(path) {
            Some(config) => Ok(config),
            None if path.exists() => Err(format!("{} has an error in it. Fix or delete it first.", path.display())),
            None => Ok(Self::default()),
        }
    }

    /// Reads and parses the primary config file, if it exists and is valid.
    fn read_primary(path: &std::path::Path) -> Option<Self> {
        let content = fs::read_to_string(path).ok()?;
        let mut cfg = serde_json::from_str::<Self>(&content).ok()?;
        // The old name of autostart_replay. Left on, it would undo turning
        // autostart_replay off.
        cfg.autostart_replay |= std::mem::take(&mut cfg.autostart);
        cfg.fps = cfg.fps.clamp(MIN_FPS, MAX_FPS);
        Some(cfg)
    }

    pub fn save(&self) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let path = Self::config_path();
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let json = serde_json::to_string_pretty(self)?;
        write_config_file(&path, &json)?;

        Ok(())
    }

    /// Applies a patch to the config file and returns the result.
    pub fn update(patch: &ConfigPatch) -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        Self::update_file(&Self::config_path(), patch)
    }

    fn update_file(path: &std::path::Path, patch: &ConfigPatch) -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        let current = Self::read_file(path)?;
        let config = patch.apply_to(&current);
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        write_config_file(path, &serde_json::to_string_pretty(&config)?)?;
        Ok(config)
    }

    /// The user's own tracks. One without sources would be silent, so it does
    /// not count.
    fn own_tracks(&self) -> impl Iterator<Item = &AudioTrack> {
        self.audio_tracks.iter().filter(|track| !track.sources.is_empty())
    }

    /// Whether `audio_tracks` decides what is recorded, and not `audio_mode`.
    pub fn has_own_tracks(&self) -> bool {
        self.own_tracks().next().is_some()
    }

    /// The sound tracks to record. There is always at least one. The one made
    /// by `audio_mode` has no title.
    pub fn sound_tracks(&self) -> Vec<AudioTrack> {
        if self.has_own_tracks() {
            return self.own_tracks().map(|track| AudioTrack { name: track.title(), sources: track.sources.clone() }).collect();
        }
        let sources = match self.audio_mode.as_str() {
            "muted" => vec![],
            "mic" => vec![AudioSource::Microphone],
            "both" => vec![AudioSource::System, AudioSource::Microphone],
            _ => vec![AudioSource::System],
        };
        vec![AudioTrack { name: String::new(), sources }]
    }

    pub fn is_muted(&self) -> bool {
        !self.has_own_tracks() && self.audio_mode == "muted"
    }

    /// Whether the machine runs on mains power. True where it cannot be told.
    pub fn is_ac_power_connected() -> bool {
        #[cfg(target_os = "linux")]
        {
            if let Ok(entries) = std::fs::read_dir("/sys/class/power_supply") {
                let mut ac_found = false;
                for entry in entries.flatten() {
                    let path = entry.path();
                    let supply_type = std::fs::read_to_string(path.join("type")).unwrap_or_default().trim().to_lowercase();
                    if supply_type == "mains" || supply_type.contains("ac") || supply_type == "usb" {
                        ac_found = true;
                        let online_path = path.join("online");
                        if let Ok(content) = std::fs::read_to_string(&online_path)
                            && content.trim() == "1" {
                                return true;
                        }
                    }
                }
                if ac_found {
                    return false;
                }
                // Fallback check on battery status
                if let Ok(entries) = std::fs::read_dir("/sys/class/power_supply") {
                    for entry in entries.flatten() {
                        let path = entry.path();
                        let supply_type = std::fs::read_to_string(path.join("type")).unwrap_or_default().trim().to_lowercase();
                        if supply_type == "battery" {
                            let status = std::fs::read_to_string(path.join("status")).unwrap_or_default().trim().to_lowercase();
                            if status == "discharging" {
                                return false;
                            } else if status == "charging" || status == "full" {
                                return true;
                            }
                        }
                    }
                }
            }
            true
        }

        #[cfg(target_os = "windows")]
        {
            unsafe {
                use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
                let mut status = SYSTEM_POWER_STATUS::default();
                if GetSystemPowerStatus(&mut status).is_ok() {
                    return status.ACLineStatus == 1;
                }
            }
            true
        }

        #[cfg(not(any(target_os = "linux", target_os = "windows")))]
        true
    }

    /// A name with the local time in it, e.g. "Replay-18-30-00_05-09-2026.mp4".
    pub fn format_video_filename(prefix: &str, ext: &str) -> String {
        unsafe {
            let t = libc::time(std::ptr::null_mut());
            let mut tm = std::mem::zeroed::<libc::tm>();
            #[cfg(unix)]
            libc::localtime_r(&t, &mut tm);
            #[cfg(windows)]
            libc::localtime_s(&mut tm, &t);

            let hour = tm.tm_hour;
            let min = tm.tm_min;
            let sec = tm.tm_sec;
            let day = tm.tm_mday;
            let month = tm.tm_mon + 1;
            let year = tm.tm_year + 1900;

            format!("{}-{:02}-{:02}-{:02}_{:02}-{:02}-{:04}.{}", prefix, hour, min, sec, day, month, year, ext)
        }
    }
}

/// Writes the config JSON to `path` atomically, readable only by the user.
///
/// The JSON goes to a temporary file in the same directory, is flushed to
/// disk, and is then renamed over the target. A concurrent reader sees the
/// old file or the new one, never a truncated one. Writing in place with
/// fs::write let readers hit an empty file, which load() then replaced with
/// defaults.
pub(crate) fn write_config_file(path: &std::path::Path, json: &str) -> std::io::Result<()> {
    use std::io::Write;
    let dir = path.parent().unwrap_or_else(|| std::path::Path::new("."));
    let file_name = path.file_name().and_then(|n| n.to_str()).unwrap_or("config.json");
    // Unique per write, so two threads saving at once in one process do
    // not share a temporary file.
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = dir.join(format!(".{}.{}.{}.tmp", file_name, std::process::id(), seq));

    let mut opts = fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let result = (|| {
        let mut f = opts.open(&tmp)?;
        f.write_all(json.as_bytes())?;
        f.sync_all()?;
        fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch_dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("scythe-cfgtest-{}-{}", tag, std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    /// While a save is in progress, a reader must see either the old file
    /// or the new one, never a truncated one. Readers that saw a truncated
    /// file treated it as missing and wrote defaults over it, wiping the
    /// stream key, output folder and hotkeys.
    #[test]
    fn test_concurrent_readers_never_see_a_partial_config() {
        let dir = scratch_dir("atomic");
        let path = dir.join("config.json");
        let a = ScytheConfig { stream_key: "a".repeat(4096), ..Default::default() };
        let b = ScytheConfig { stream_key: "b".repeat(4096), ..Default::default() };
        let ja = serde_json::to_string_pretty(&a).unwrap();
        let jb = serde_json::to_string_pretty(&b).unwrap();
        write_config_file(&path, &ja).unwrap();

        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let bad = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let readers: Vec<_> = (0..4).map(|_| {
            let (stop, bad, path) = (stop.clone(), bad.clone(), path.clone());
            std::thread::spawn(move || {
                while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                    if ScytheConfig::read_primary(&path).is_none() {
                        bad.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    }
                }
            })
        }).collect();
        for i in 0..400 {
            write_config_file(&path, if i % 2 == 0 { &jb } else { &ja }).unwrap();
        }
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        for r in readers { r.join().unwrap(); }
        let _ = fs::remove_dir_all(&dir);
        assert_eq!(bad.load(std::sync::atomic::Ordering::Relaxed), 0, "readers saw a missing or truncated config");
    }

    /// The config holds the stream key, so other users must not be able to
    /// read it.
    #[cfg(unix)]
    #[test]
    fn test_config_file_is_private() {
        use std::os::unix::fs::PermissionsExt;
        let dir = scratch_dir("perm");
        let path = dir.join("config.json");
        write_config_file(&path, "{}").unwrap();
        let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        let _ = fs::remove_dir_all(&dir);
        assert_eq!(mode & 0o077, 0, "config mode is {:o}", mode);
    }

    /// The encoders are opened at 20 to 144 fps whatever the config says,
    /// while the recorder stamped frames with the configured rate. A 10 s
    /// recording at 240 fps came out with a 16.8 s video track, and at
    /// 15 fps with a 7.4 s one. The rate has to be in range before
    /// anything uses it.
    #[test]
    fn test_frame_rate_outside_the_encoder_range_is_brought_into_it() {
        let dir = scratch_dir("fps");
        let path = dir.join("config.json");
        for (asked, expected) in [(240u32, 144u32), (15, 20), (0, 20), (20, 20), (60, 60), (144, 144)] {
            write_config_file(&path, &format!("{{\"fps\": {}}}", asked)).unwrap();
            let cfg = ScytheConfig::read_primary(&path).expect("config did not load");
            assert_eq!(cfg.fps, expected, "fps {} in the file loaded as {}", asked, cfg.fps);
        }
        let _ = fs::remove_dir_all(&dir);
    }

    /// The overlay kept the config it had read at start and wrote all of it
    /// back, undoing a cursor or audio toggle made by hotkey meanwhile.
    #[test]
    fn test_a_patch_keeps_what_someone_else_saved() {
        let read = ScytheConfig { show_cursor: true, fps: 60, ..ScytheConfig::default() };
        let edited = ScytheConfig { fps: 120, mic_volume: 0.35, ..read.clone() };
        let patch = ConfigPatch::between(&read, &edited);
        // The daemon saved a cursor toggle while the overlay was open.
        let on_disk = ScytheConfig { show_cursor: false, ..read.clone() };
        let result = patch.apply_to(&on_disk);
        assert_eq!((result.fps, result.mic_volume), (120, 0.35), "the edits were lost");
        assert!(!result.show_cursor, "the cursor toggle was undone");
        assert!(patch.changes("fps") && !patch.changes("show_cursor"));
    }

    #[test]
    fn test_equal_configs_need_no_patch() {
        let config = ScytheConfig { mic_volume: 0.6, ..ScytheConfig::default() };
        assert!(ConfigPatch::between(&config, &config.clone()).is_empty());
    }

    /// A config with a typo in it must survive: the stream key, folders and
    /// hotkeys in it are not recoverable once defaults are written over it.
    #[test]
    fn test_update_refuses_to_write_over_a_file_it_cannot_read() {
        let dir = std::env::temp_dir().join(format!("scythe-update-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.json");
        let broken = "{ \"fps\": 60, \"stream_key\": \"secret\",, }";
        fs::write(&path, broken).unwrap();
        let patch = ConfigPatch::between(&ScytheConfig::default(), &ScytheConfig { fps: 30, ..ScytheConfig::default() });
        let result = ScytheConfig::update_file(&path, &patch);
        let left = fs::read_to_string(&path).unwrap();
        fs::remove_dir_all(&dir).unwrap();
        assert!(result.is_err(), "a broken config was accepted");
        assert_eq!(left, broken, "the broken config was overwritten");
    }

    /// Configs from old versions have both keys set. The old one switched
    /// login start back on every time the file was read.
    #[test]
    fn test_login_start_from_an_old_config_can_be_turned_off() {
        let dir = std::env::temp_dir().join(format!("scythe-autostart-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.json");
        fs::write(&path, r#"{ "autostart": true, "autostart_replay": true }"#).unwrap();
        let before = ScytheConfig::read_primary(&path).unwrap();
        let off = ScytheConfig { autostart_replay: false, ..before.clone() };
        ScytheConfig::update_file(&path, &ConfigPatch::between(&before, &off)).unwrap();
        let after = ScytheConfig::read_primary(&path).unwrap();
        fs::remove_dir_all(&dir).unwrap();
        assert!(before.autostart_replay);
        assert!(!after.autostart_replay, "login start is on again");
    }

    #[test]
    fn test_config_defaults_and_json() {
        let cfg = ScytheConfig::default();
        assert_eq!(cfg.accent_color, "blue");
        assert_eq!(cfg.replay_duration_sec, 60);
        assert_eq!(cfg.replay_bitrate_kbps, 18000);
        assert_eq!(cfg.fps, 60);
        assert_eq!(cfg.video_codec, "h264");
        assert_eq!(cfg.audio_mode, "system");
        assert!(cfg.show_cursor);
        let json = serde_json::to_string(&cfg).unwrap();
        let parsed: ScytheConfig = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed.accent_color, "blue");
        assert_eq!(parsed.replay_duration_sec, 60);
        assert_eq!(parsed.audio_mode, "system");
        assert!(parsed.show_cursor);
        assert!((parsed.mic_volume - 0.60).abs() < 1e-4);
        assert!((parsed.system_volume - 1.00).abs() < 1e-4);
        assert!(parsed.auto_check_updates);
        assert!(!parsed.do_not_ask_updates);
        assert_eq!(parsed.stream_service, "twitch");
        assert_eq!(parsed.stream_url, "rtmp://live.twitch.tv/app/");
        assert_eq!(parsed.stream_key, "");

        assert!(parsed.restart_replay_on_save);
        assert!(!parsed.autostart_power_only);
        assert_eq!(parsed.video_quality_mode, "cbr");
        assert_eq!(parsed.color_range, "limited");
        assert_eq!(parsed.audio_codec, "opus");
        assert!(!parsed.record_low_power);
        assert!(parsed.show_replay_notifications);
        assert_eq!(parsed.screenshot_hotkey, "Ctrl+Shift+S");
        assert_eq!(parsed.screenshot_format, "png");
        assert!(!parsed.screenshot_cursor);

        assert_eq!(parsed.screenshot_quality, 90);
        assert_eq!(parsed.screenshot_preset, "balanced");
        assert_eq!(parsed.pause_hotkey, "Ctrl+Shift+F8");
        assert_eq!(parsed.mute_mic_hotkey, "Ctrl+Shift+M");
        assert_eq!(parsed.mute_sys_hotkey, "Ctrl+Shift+N");
        assert_eq!(parsed.screenshot_resolution, "native");
        assert!(!parsed.use_monospace_font);
        assert_eq!(parsed.capture_target, "screen");
        assert_eq!((parsed.capture_screen.as_str(), parsed.capture_region, parsed.capture_window.as_str()), ("", None, ""));
    }

    /// A config written before there was a choice records the screen.
    #[test]
    fn test_an_old_config_captures_the_screen() {
        let config: ScytheConfig = serde_json::from_str(r#"{"fps": 60}"#).unwrap();
        assert_eq!(config.capture_target, "screen");
        assert_eq!(config.capture_region, None);
        let region: ScytheConfig = serde_json::from_str(r#"{"capture_target": "region", "capture_region": [10, -20, 800, 600]}"#).unwrap();
        assert_eq!(region.capture_region, Some([10, -20, 800, 600]));
    }

    #[test]
    fn test_tracks_come_from_the_audio_mode_until_the_user_makes_some() {
        use AudioSource::*;
        for (mode, sources) in [("system", vec![System]), ("mic", vec![Microphone]), ("both", vec![System, Microphone]), ("muted", vec![])] {
            let config = ScytheConfig { audio_mode: mode.into(), ..ScytheConfig::default() };
            assert_eq!(config.sound_tracks(), [AudioTrack { name: String::new(), sources }], "mode {}", mode);
            assert_eq!(config.is_muted(), mode == "muted");
        }
        let track = |name: &str, sources: &[AudioSource]| AudioTrack { name: name.into(), sources: sources.to_vec() };
        let config = ScytheConfig {
            audio_mode: "muted".into(),
            audio_tracks: vec![track("Game", &[App("Doom".into())]), track("Empty", &[]), track(" ", &[System, Microphone])],
            ..ScytheConfig::default()
        };
        let titles: Vec<String> = config.sound_tracks().into_iter().map(|track| track.name).collect();
        assert_eq!(titles, ["Game", "System, Microphone"]);
        assert!(!config.is_muted(), "the mode silences tracks it has nothing to do with");
    }

    #[test]
    fn test_tracks_are_kept_in_the_config_file() {
        let json = r#"{"audio_tracks": [{"name": "Voice", "sources": ["Microphone", {"App": "Discord"}, {"Device": "alsa_input.usb"}]}]}"#;
        let config: ScytheConfig = serde_json::from_str(json).unwrap();
        let expected = [AudioSource::Microphone, AudioSource::App("Discord".into()), AudioSource::Device("alsa_input.usb".into())];
        assert_eq!(config.audio_tracks[0].sources, expected);
        let again: ScytheConfig = serde_json::from_str(&serde_json::to_string(&config).unwrap()).unwrap();
        assert_eq!(again.audio_tracks, config.audio_tracks);
        let old: ScytheConfig = serde_json::from_str("{}").unwrap();
        assert!(old.audio_tracks.is_empty());
    }

    #[test]
    fn test_format_video_filename() {
        let name = ScytheConfig::format_video_filename("Replay", "mp4");
        assert!(name.starts_with("Replay-"));
        assert!(name.ends_with(".mp4"));
        // Check pattern Replay-HH-MM-SS_DD-MM-YYYY.mp4
        let without_ext = name.strip_suffix(".mp4").unwrap();
        let top_parts: Vec<&str> = without_ext.split('_').collect();
        assert_eq!(top_parts.len(), 2, "Filename underscore separation mismatch: {}", name);
        let time_parts: Vec<&str> = top_parts[0].split('-').collect();
        assert_eq!(time_parts.len(), 4, "Time parts mismatch: {}", top_parts[0]);
        assert_eq!(time_parts[0], "Replay");
        for part in &time_parts[1..] {
            assert!(part.chars().all(|c| c.is_ascii_digit()));
        }
        let date_parts: Vec<&str> = top_parts[1].split('-').collect();
        assert_eq!(date_parts.len(), 3, "Date parts mismatch: {}", top_parts[1]);
        for part in &date_parts {
            assert!(part.chars().all(|c| c.is_ascii_digit()));
        }
    }

    #[test]
    fn test_resolve_save_path_collision() {
        let temp_dir = std::env::temp_dir().join(format!("scythe_test_collision_{}", std::process::id()));
        let cfg = ScytheConfig {
            output_directory: temp_dir.to_string_lossy().to_string(),
            ..Default::default()
        };

        let path1 = cfg.resolve_save_path("test_clip.mp4");
        assert!(path1.ends_with("test_clip.mp4"));
        fs::write(&path1, b"dummy").unwrap();

        let path2 = cfg.resolve_save_path("test_clip.mp4");
        assert!(path2.ends_with("test_clip_1.mp4"), "Expected collision to append _1: {}", path2);
        fs::write(&path2, b"dummy2").unwrap();

        let path3 = cfg.resolve_save_path("test_clip.mp4");
        assert!(path3.ends_with("test_clip_2.mp4"), "Expected collision to append _2: {}", path3);

        let _ = fs::remove_dir_all(temp_dir);
    }
}
