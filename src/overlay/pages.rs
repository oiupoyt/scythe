//! The pages behind the first screen: what a page is about on the left, its
//! settings on the right.

use super::controls::*;
use super::home::duration;
use super::region::Picking;
use super::look::*;
use super::{Ask, Overlay};
use crate::config::{AudioSource, AudioTrack, ScytheConfig};
use crate::hotkey::{Combo, HotkeyAction, modifier, reset_hotkeys};
use crate::ipc::Command;
use crate::updater::UpdateStatus;
use egui::{Align2, Rect, Ui, pos2, vec2};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Page {
    Replay,
    Record,
    Stream,
    Clips,
    Video,
    Audio,
    Files,
    Hotkeys,
    Scythe,
}

/// The pages behind "Settings", listed beside each other.
const SETTINGS: [(Page, &str); 5] = [
    (Page::Video, "Video"),
    (Page::Audio, "Audio"),
    (Page::Files, "Files"),
    (Page::Hotkeys, "Hotkeys"),
    (Page::Scythe, "Scythe"),
];

/// The lengths a replay can have, in seconds.
const LENGTHS: [u32; 12] = [15, 30, 45, 60, 90, 120, 180, 300, 600, 900, 1200, 1800];
const RATES: [u32; 6] = [24, 30, 48, 60, 120, 144];
const BITRATES: [u32; 11] = [5, 8, 12, 16, 20, 30, 40, 50, 75, 100, 150];

/// Where the streaming services take streams. Any other service keeps the
/// address typed in.
const SERVERS: [(&str, &str); 3] = [
    ("twitch", "rtmp://live.twitch.tv/app/"),
    ("youtube", "rtmp://a.rtmp.youtube.com/live2/"),
    ("kick", "rtmp://fa723fc1b171.global-contribute.live-video.net/app/"),
];

/// The next value up or down in a list, from any value.
fn next_of(values: &[u32], from: u32, step: i32) -> u32 {
    let next = if step > 0 { values.iter().find(|value| **value > from) } else { values.iter().rev().find(|value| **value < from) };
    next.copied().unwrap_or(from)
}

/// What video takes, in memory or on disk.
fn megabytes(seconds: u32, kbps: u32) -> f64 {
    seconds as f64 * kbps as f64 / 8192.0
}

/// What the first track holds: the sound chosen for the whole recording.
fn mix_of(mode: &str) -> Vec<AudioSource> {
    match mode {
        "mic" => vec![AudioSource::Microphone],
        "both" => vec![AudioSource::System, AudioSource::Microphone],
        "muted" => Vec::new(),
        _ => vec![AudioSource::System],
    }
}

/// Whether a source has a track of its own, after the mix.
fn has_own_track(config: &ScytheConfig, source: &AudioSource) -> bool {
    config.audio_tracks.iter().skip(1).any(|track| track.sources.as_slice() == std::slice::from_ref(source))
}

/// Gives a source a track of its own, or takes it away. Tracks made by hand
/// in the config file are left alone.
fn set_own_track(config: &mut ScytheConfig, source: AudioSource, name: &str, on: bool) {
    if on {
        if config.audio_tracks.is_empty() {
            config.audio_tracks.push(AudioTrack { name: "Mix".into(), sources: mix_of(&config.audio_mode) });
        }
        config.audio_tracks.push(AudioTrack { name: name.into(), sources: vec![source] });
        return;
    }
    let own = [source];
    let mut index = 0;
    config.audio_tracks.retain(|track| {
        index += 1;
        index == 1 || track.sources.as_slice() != own.as_slice()
    });
    // One track is what there is without any.
    if config.audio_tracks.len() == 1 {
        config.audio_tracks.clear();
    }
}

/// What a key press means while a hotkey is being chosen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Chosen {
    Keys(String),
    Nothing,
    Cancel,
    /// A key that is typed with cannot be a hotkey alone.
    NeedsModifier,
    /// Not a key hotkeys can have.
    Unusable,
}

pub(super) fn choose_keys(key: egui::Key, held: egui::Modifiers) -> Chosen {
    use egui::Key;
    let plain = !(held.ctrl || held.alt || held.shift);
    match key {
        Key::Escape => return Chosen::Cancel,
        Key::Backspace if plain => return Chosen::Nothing,
        _ => {}
    }
    let name = key_name(key);
    // The desktop would not know what to listen for.
    if Combo::parse(&name).ok().and_then(|combo| combo.keysym).is_none() {
        return Chosen::Unusable;
    }
    let is_function = name.len() > 1 && name.starts_with('F') && name[1..].chars().all(|c| c.is_ascii_digit());
    if plain && !is_function {
        return Chosen::NeedsModifier;
    }
    let modifiers = [(held.ctrl, "Ctrl"), (held.alt, "Alt"), (held.shift, "Shift")];
    let parts = modifiers.iter().filter(|(held, _)| *held).map(|(_, name)| *name).chain([name.as_str()]);
    Chosen::Keys(parts.collect::<Vec<_>>().join("+"))
}

/// A key as hotkeys are written in the config.
fn key_name(key: egui::Key) -> String {
    use egui::Key;
    let name = format!("{:?}", key);
    match key {
        Key::Enter => "Return",
        Key::Backspace => "BackSpace",
        Key::PageUp => "Page_Up",
        Key::PageDown => "Page_Down",
        _ => name.strip_prefix("Num").or(name.strip_prefix("Arrow")).unwrap_or(&name),
    }
    .to_string()
}

/// Whether a hotkey has just been pressed. `super_held` is not among the
/// modifiers egui knows.
pub(super) fn pressed(input: &egui::InputState, hotkey: &str, super_held: bool) -> bool {
    let Ok(wanted) = Combo::parse(hotkey) else { return false };
    let held = input.modifiers;
    let held = [(held.ctrl, modifier::CTRL), (held.alt, modifier::ALT), (held.shift, modifier::SHIFT), (super_held, modifier::SUPER)];
    let held: u16 = held.iter().filter(|(held, _)| *held).map(|(_, bit)| bit).sum();
    held == wanted.modifiers
        && input.events.iter().any(|event| match event {
            egui::Event::Key { key, pressed: true, .. } => Combo::parse(&key_name(*key)).is_ok_and(|combo| combo.key == wanted.key),
            _ => false,
        })
}

impl Overlay {
    pub(super) fn page(&mut self, ui: &mut Ui, look: Look, screen: Rect, page: Page) {
        let size = vec2(look.px(1120.0).min(screen.width() - look.px(48.0)), look.px(820.0).min(screen.height() - look.px(96.0)));
        let left = (screen.center().x - size.x * 0.5).round();
        let top = (screen.top() + look.px(56.0) + (screen.height() - look.px(56.0) - size.y) * 0.4).round();
        let window = Rect::from_min_size(pos2(left, top), size);
        let side = window.with_max_x(window.left() + look.px(264.0));
        ui.painter().rect_filled(window, 0.0, PAGE);
        ui.painter().rect_filled(side, 0.0, PAGE_SIDE);

        if SETTINGS.iter().any(|(topic, _)| *topic == page) {
            self.topics(ui, look, side, page);
        } else {
            about(ui, look, side, page);
        }
        let back = Rect::from_min_max(pos2(side.left(), side.bottom() - look.px(56.0)), side.max);
        if button_at(ui, look, back, "Back", Some(look.accent)) {
            self.ask(Ask::Home);
        }

        let content = Rect::from_min_max(pos2(side.right(), window.top()), window.max).shrink2(vec2(look.px(36.0), look.px(12.0)));
        if page == Page::Clips {
            return self.clips_page(ui, look, content);
        }
        ui.scope_builder(egui::UiBuilder::new().max_rect(content), |ui| {
            egui::ScrollArea::vertical().id_salt(("page", page as u8)).auto_shrink([false, false]).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                let mut rows = Rows { ui, look, height: 66.0 };
                match page {
                    Page::Replay => self.replay_page(&mut rows),
                    Page::Record => self.record_page(&mut rows),
                    Page::Stream => self.stream_page(&mut rows),
                    // Drawn above, it scrolls by itself.
                    Page::Clips => {}
                    Page::Video => self.video_page(&mut rows),
                    Page::Audio => self.audio_page(&mut rows),
                    Page::Files => self.files_page(&mut rows),
                    Page::Hotkeys => self.hotkeys_page(&mut rows),
                    Page::Scythe => self.program_page(&mut rows),
                }
            });
        });
    }

    fn topics(&mut self, ui: &mut Ui, look: Look, side: Rect, page: Page) {
        let height = look.px(52.0);
        for (i, (topic, name)) in SETTINGS.into_iter().enumerate() {
            let rect = Rect::from_min_size(side.min + vec2(0.0, look.px(16.0) + height * i as f32), vec2(side.width(), height));
            if topic_at(ui, look, rect, name, topic == page) && topic != page {
                self.ask(Ask::Open(topic));
            }
        }
    }

    fn replay_page(&mut self, rows: &mut Rows) {
        let draft = &mut self.draft;
        rows.heading("Length");
        let memory = format!("Takes about {:.0} MB of memory", megabytes(draft.replay_duration_sec, draft.replay_bitrate_kbps));
        let step = rows.stepper("Keep the last", &memory, &duration(draft.replay_duration_sec));
        if step != 0 {
            draft.replay_duration_sec = next_of(&LENGTHS, draft.replay_duration_sec, step);
        }
        let parts = [(60, "Last minute"), (600, "Last 10 minutes")];
        let mut shown: Vec<&str> = parts.iter().filter(|(length, _)| *length < draft.replay_duration_sec).map(|(_, name)| *name).collect();
        shown.push("Everything");
        let saved = if self.status.is_replay_active { rows.buttons("Save now", "", &shown) } else { None };

        rows.heading("When it runs");
        let draft = &mut self.draft;
        rows.switch("Replay is on", "", &mut draft.replay_enabled);
        rows.switch("Turn on when I log in", "", &mut draft.autostart_replay);
        rows.switch("Only while plugged in", "Pauses on battery", &mut draft.autostart_power_only);
        rows.switch("Tell me when it pauses or resumes", "", &mut draft.show_replay_notifications);
        if let Some(which) = saved {
            let length = parts.iter().find(|(_, name)| *name == shown[which]);
            self.ask(Ask::Tell(length.map_or(Command::SaveReplay, |(seconds, _)| Command::SaveReplayLast(*seconds))));
        }
    }

    fn record_page(&mut self, rows: &mut Rows) {
        rows.heading("What is recorded");
        let targets = [("screen", "Screen"), ("window", "Window"), ("region", "Region")];
        let note = if self.status.capturing.is_empty() { String::new() } else { format!("Now: {}", self.status.capturing) };
        let before = self.draft.capture_target.clone();
        rows.choice("Record", &note, &mut self.draft.capture_target, &targets);
        let chose = self.draft.capture_target != before;
        match self.draft.capture_target.as_str() {
            "region" => {
                let size = self.draft.capture_region.map_or(String::new(), |[_, _, w, h]| format!("{} x {}", w, h));
                let again = rows.buttons("Which part", &size, &["Choose"]).is_some();
                if again || (chose && self.draft.capture_region.is_none()) {
                    self.picking = Some(Picking::default());
                }
            }
            "window" if self.windows.is_empty() => {
                rows.note("Your desktop asks which window when you leave this page.");
            }
            "window" => {
                let mut choices = vec![(String::new(), "The one in front".to_string())];
                choices.extend(self.windows.iter().map(|window| (format!("{:#x}", window.id), window.title.clone())));
                for (id, title) in choices {
                    let mut chosen = self.draft.capture_window == id;
                    rows.switch(&title, "", &mut chosen);
                    if chosen {
                        self.draft.capture_window = id;
                    }
                }
            }
            _ if self.screens.len() > 1 => {
                let screens: Vec<(&str, &str)> = self.screens.iter().map(|screen| (screen.name.as_str(), screen.name.as_str())).collect();
                rows.choice("Which screen", "", &mut self.draft.capture_screen, &screens);
            }
            _ => {}
        }
        rows.switch("Show the cursor", "", &mut self.draft.show_cursor);
        rows.heading("Where it goes");
        self.folder(rows, "Recordings and replays", |config| &mut config.output_directory);
        rows.heading("Quality");
        let quality = format!("{} FPS, {} Mbps", self.draft.fps, self.draft.record_bitrate_kbps / 1000);
        if let Some(which) = rows.buttons("Picture and sound", &quality, &["Video", "Audio"]) {
            self.ask(Ask::Open([Page::Video, Page::Audio][which]));
        }
    }

    fn stream_page(&mut self, rows: &mut Rows) {
        let draft = &mut self.draft;
        rows.heading("Where it goes");
        let before = draft.stream_service.clone();
        let services = [("twitch", "Twitch"), ("youtube", "YouTube"), ("kick", "Kick"), ("custom", "Other")];
        rows.choice("Service", "", &mut draft.stream_service, &services);
        if draft.stream_service != before
            && let Some((_, server)) = SERVERS.iter().find(|(service, _)| *service == draft.stream_service)
        {
            draft.stream_url = server.to_string();
        }
        rows.text("Server", "", &mut draft.stream_url, false);
        rows.text("Stream key", "Anyone who has it can stream as you", &mut draft.stream_key, true);
        rows.heading("Quality");
        let quality = format!("{} FPS, {} Mbps, as in recordings", draft.fps, draft.record_bitrate_kbps / 1000);
        if rows.buttons("Picture", &quality, &["Change"]).is_some() {
            self.ask(Ask::Open(Page::Video));
        }
    }

    fn video_page(&mut self, rows: &mut Rows) {
        let draft = &mut self.draft;
        rows.heading("For recordings, replays and streams");
        let step = rows.stepper("Frame rate", "", &format!("{} FPS", draft.fps));
        if step != 0 {
            draft.fps = next_of(&RATES, draft.fps, step);
        }
        let mbps = draft.record_bitrate_kbps / 1000;
        let size = format!("One minute takes about {:.0} MB", megabytes(60, draft.record_bitrate_kbps));
        let step = rows.stepper("Bitrate", &size, &format!("{} Mbps", mbps));
        if step != 0 {
            draft.record_bitrate_kbps = next_of(&BITRATES, mbps, step) * 1000;
            draft.replay_bitrate_kbps = draft.record_bitrate_kbps;
        }
        rows.choice("Bitrate mode", "", &mut draft.video_quality_mode, &[("cbr", "Constant"), ("vbr", "Variable")]);
        rows.choice("Codec", "H.264 plays everywhere", &mut draft.video_codec, &[("h264", "H.264"), ("hevc", "HEVC"), ("av1", "AV1")]);
        rows.choice("Color range", "", &mut draft.color_range, &[("limited", "Limited"), ("full", "Full")]);
        rows.switch("Low-power encoding", "If the GPU has an encoder for it", &mut draft.record_low_power);
    }

    fn audio_page(&mut self, rows: &mut Rows) {
        rows.heading("What is heard");
        let modes = [("system", "System"), ("mic", "Microphone"), ("both", "Both"), ("muted", "Nothing")];
        let before = self.draft.audio_mode.clone();
        rows.choice("Record sound from", "", &mut self.draft.audio_mode, &modes);
        if self.draft.audio_mode != before
            && let Some(mix) = self.draft.audio_tracks.first_mut()
        {
            mix.sources = mix_of(&self.draft.audio_mode);
        }
        rows.volume("System volume", &mut self.draft.system_volume, self.status.system_level_peak);
        rows.volume("Microphone volume", &mut self.draft.mic_volume, self.status.mic_level_peak);
        rows.choice("Codec", "", &mut self.draft.audio_codec, &[("opus", "Opus"), ("aac", "AAC")]);

        rows.heading("Tracks of their own, for editing");
        let mut sources = vec![(AudioSource::System, "System sound".to_string()), (AudioSource::Microphone, "Microphone".to_string())];
        // The ones playing something now, and the ones chosen before.
        let chosen = self.draft.audio_tracks.iter().skip(1).flat_map(|track| &track.sources);
        let chosen = chosen.filter_map(|source| if let AudioSource::App(name) = source { Some(name.clone()) } else { None });
        let mut applications: Vec<String> = self.sound.iter().flat_map(|sound| sound.applications.clone()).chain(chosen).collect();
        applications.sort();
        applications.dedup();
        sources.extend(applications.into_iter().map(|name| (AudioSource::App(name.clone()), name)));
        for (source, name) in sources {
            let mut own = has_own_track(&self.draft, &source);
            let before = own;
            let note = if matches!(source, AudioSource::App(_)) { "Application" } else { "" };
            rows.switch(&name, note, &mut own);
            if own != before {
                set_own_track(&mut self.draft, source, &name, own);
            }
        }
        rows.note("Applications are listed while they play something. Another number of tracks ends a running recording.");
    }

    fn files_page(&mut self, rows: &mut Rows) {
        rows.heading("Folders");
        self.folder(rows, "Recordings and replays", |config| &mut config.output_directory);
        self.folder(rows, "Screenshots", |config| &mut config.screenshot_directory);
        rows.heading("Screenshots");
        rows.choice("Format", "", &mut self.draft.screenshot_format, &[("png", "PNG"), ("jpg", "JPEG")]);
        let sizes = [("native", "Full"), ("720p", "720p"), ("1080p", "1080p"), ("1440p", "1440p"), ("2160p", "4K")];
        rows.choice("Size", "", &mut self.draft.screenshot_resolution, &sizes);
        rows.switch("Show the cursor", "", &mut self.draft.screenshot_cursor);
    }

    fn folder(&mut self, rows: &mut Rows, name: &str, setting: fn(&mut ScytheConfig) -> &mut String) {
        if rows.text_and_button(name, "", setting(&mut self.draft), false, Some("Open")) {
            let folder = ScytheConfig::expand_tilde(setting(&mut self.draft));
            self.ask(Ask::OpenFolder(folder));
        }
    }

    fn hotkeys_page(&mut self, rows: &mut Rows) {
        rows.heading("Press one to change it");
        rows.height = 52.0;
        for action in HotkeyAction::ALL {
            let listening = self.listening == Some(action);
            let note = match (listening, self.needs_modifier) {
                (true, true) => "Hold Ctrl, Alt or Shift, and press a common key",
                (true, false) => "Escape cancels, Backspace leaves it empty",
                // Why it does not work, if it does not.
                (false, _) => self.status.hotkey_problems.iter().find(|problem| problem.action == action.label()).map_or("", |problem| &problem.reason),
            };
            let note = note.to_string();
            let keys = action.hotkey(&mut self.draft).clone();
            if rows.keys(action.label(), &note, &keys, listening) {
                self.listening = (!listening).then_some(action);
                self.needs_modifier = false;
            }
        }
        if rows.buttons("All hotkeys", "", &["Reset"]).is_some() {
            reset_hotkeys(&mut self.draft);
        }
    }

    /// Takes the keys pressed for the hotkey being changed. Returns whether
    /// one is, because then no key means anything else.
    pub(super) fn listen(&mut self, ui: &Ui) -> bool {
        let Some(action) = self.listening else { return false };
        let press = ui.input_mut(|input| {
            let press = input.events.iter().find_map(|event| match event {
                egui::Event::Key { key, pressed: true, repeat: false, modifiers, .. } => Some((*key, *modifiers)),
                _ => None,
            });
            // Enter would press the button that has the focus as well.
            input.events.retain(|event| !matches!(event, egui::Event::Key { .. }));
            press
        });
        let Some((key, held)) = press else { return true };
        match choose_keys(key, held) {
            Chosen::Keys(keys) => *action.hotkey(&mut self.draft) = keys,
            Chosen::Nothing => action.hotkey(&mut self.draft).clear(),
            Chosen::Cancel => {}
            Chosen::NeedsModifier | Chosen::Unusable => {
                self.needs_modifier = true;
                return true;
            }
        }
        self.listening = None;
        true
    }

    fn program_page(&mut self, rows: &mut Rows) {
        rows.heading("Look");
        let name = ACCENTS.iter().find(|(id, _, _)| self.draft.accent_color.eq_ignore_ascii_case(id)).map_or("", |(_, name, _)| name);
        rows.swatches("Accent color", name, &mut self.draft.accent_color, &ACCENTS);
        rows.heading("Controller");
        let problem = self.status.controller_problem.clone().unwrap_or("Hold the home button to open the overlay".into());
        rows.switch("Use a controller", &problem, &mut self.draft.controller_enabled);
        rows.heading("Updates");
        rows.switch("Look for updates by itself", "", &mut self.draft.auto_check_updates);
        let version = format!("Version {}", crate::updater::CURRENT_VERSION);
        let (note, action, ask) = match &self.update {
            UpdateStatus::Checking => ("Looking...".to_string(), None, None),
            UpdateStatus::UpToDate { .. } => ("This is the latest version".to_string(), Some("Check again"), Some(Ask::CheckUpdate)),
            UpdateStatus::Available(info) => (format!("Version {} is available", info.version), Some("Update"), Some(Ask::Update)),
            UpdateStatus::Updating { progress, .. } => (progress.clone(), None, None),
            UpdateStatus::Updated { version, .. } => (format!("Version {} is installed", version), Some("Restart Scythe"), Some(Ask::Restart)),
            UpdateStatus::Failed(why) => (why.clone(), Some("Try again"), Some(Ask::CheckUpdate)),
            UpdateStatus::Idle => (String::new(), Some("Check for updates"), Some(Ask::CheckUpdate)),
        };
        if rows.buttons(&version, &note, action.as_slice()).is_some()
            && let Some(ask) = ask
        {
            self.ask(ask);
        }
        rows.heading("Everything");
        if rows.buttons("All settings", "Replay stays on or off as it is", &["Reset to defaults"]).is_some() {
            let replay_enabled = self.draft.replay_enabled;
            self.draft = ScytheConfig { replay_enabled, ..ScytheConfig::default() };
        }
    }
}

/// What a page is about: its picture, name and one sentence.
fn about(ui: &Ui, look: Look, side: Rect, page: Page) {
    let pictures = Pictures::of(ui.ctx());
    let (title, icon, about) = match page {
        Page::Record => ("Record", &pictures.record, "Records until you stop it."),
        Page::Stream => ("Livestream", &pictures.stream, "Sends your screen to a streaming service."),
        Page::Clips => ("Clips", &pictures.clips, "What you have recorded."),
        _ => ("Instant Replay", &pictures.replay, "Keeps the last moments in memory, so you can save them after they happened."),
    };
    let x = side.center().x;
    picture(ui, icon, pos2(x, side.top() + look.px(96.0)), look.px(88.0), TEXT);
    ui.painter().text(pos2(x, side.top() + look.px(176.0)), Align2::CENTER_CENTER, title, look.font(22.0), TEXT);
    let mut text = egui::text::LayoutJob::simple(about.to_string(), look.note(), TEXT_DIM, side.width() - look.px(48.0));
    text.halign = egui::Align::Center;
    let text = ui.painter().layout_job(text);
    ui.painter().galley(pos2(x, side.top() + look.px(200.0)), text, TEXT_DIM);
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Key, Modifiers};

    #[test]
    fn test_values_step_from_anywhere() {
        assert_eq!((next_of(&LENGTHS, 60, 1), next_of(&LENGTHS, 60, -1)), (90, 45));
        assert_eq!((next_of(&LENGTHS, 100, 1), next_of(&LENGTHS, 100, -1)), (120, 90), "a length set by hand");
        assert_eq!((next_of(&LENGTHS, 1800, 1), next_of(&LENGTHS, 15, -1)), (1800, 15), "past the ends");
        assert!(RATES.iter().all(|rate| (crate::config::MIN_FPS..=crate::config::MAX_FPS).contains(rate)));
    }

    #[test]
    fn test_hotkeys_are_written_as_the_config_has_them() {
        let ctrl_shift = Modifiers::CTRL | Modifiers::SHIFT;
        assert_eq!(choose_keys(Key::R, ctrl_shift), Chosen::Keys("Ctrl+Shift+R".into()));
        assert_eq!(choose_keys(Key::Num5, Modifiers::ALT), Chosen::Keys("Alt+5".into()));
        assert_eq!(choose_keys(Key::ArrowUp, Modifiers::ALT), Chosen::Keys("Alt+Up".into()));
        assert_eq!(choose_keys(Key::F9, Modifiers::NONE), Chosen::Keys("F9".into()));
        // Alone they would be taken away from typing, everywhere.
        for key in [Key::F, Key::Num1, Key::Space, Key::Enter] {
            assert_eq!(choose_keys(key, Modifiers::NONE), Chosen::NeedsModifier, "{:?}", key);
        }
        // Whatever can be chosen, the desktop has to understand.
        for key in Key::ALL {
            if let Chosen::Keys(keys) = choose_keys(*key, Modifiers::ALT) {
                assert!(Combo::parse(&keys).is_ok_and(|combo| combo.keysym.is_some()), "{}", keys);
            }
        }
        assert_eq!(choose_keys(Key::BrowserBack, Modifiers::ALT), Chosen::Unusable);
        assert_eq!(choose_keys(Key::Escape, ctrl_shift), Chosen::Cancel);
        assert_eq!(choose_keys(Key::Backspace, Modifiers::NONE), Chosen::Nothing);
    }

    #[test]
    fn test_tracks_come_after_the_mix_and_go_without_a_trace() {
        let mut config = ScytheConfig { audio_mode: "both".into(), ..ScytheConfig::default() };
        let game = AudioSource::App("Game".into());
        set_own_track(&mut config, game.clone(), "Game", true);
        set_own_track(&mut config, AudioSource::Microphone, "Microphone", true);
        assert_eq!(config.audio_tracks.len(), 3);
        assert_eq!(config.audio_tracks[0].sources, [AudioSource::System, AudioSource::Microphone]);
        assert!(has_own_track(&config, &game) && !has_own_track(&config, &AudioSource::System));
        set_own_track(&mut config, game, "Game", false);
        set_own_track(&mut config, AudioSource::Microphone, "Microphone", false);
        assert!(config.audio_tracks.is_empty(), "a file with one track must not depend on how it got there");
    }

    /// With only the microphone in the mix, its own track looks the same as
    /// the mix, which has to stay.
    #[test]
    fn test_the_mix_is_never_taken_for_an_own_track() {
        let mut config = ScytheConfig { audio_mode: "mic".into(), ..ScytheConfig::default() };
        set_own_track(&mut config, AudioSource::System, "System sound", true);
        assert!(!has_own_track(&config, &AudioSource::Microphone));
        set_own_track(&mut config, AudioSource::Microphone, "Microphone", true);
        set_own_track(&mut config, AudioSource::Microphone, "Microphone", false);
        assert_eq!(config.audio_tracks[0].sources, [AudioSource::Microphone]);
        assert_eq!(config.audio_tracks.len(), 2);
    }
}
