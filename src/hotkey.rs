//! The global hotkeys: what they do, and how they are written.

use crate::config::ScytheConfig;

/// What a global hotkey can do.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HotkeyAction {
    Menu,
    SaveReplay,
    ToggleRecord,
    PauseRecord,
    Screenshot,
    ToggleCursor,
    MuteMic,
    MuteSystem,
    ToggleReplay,
    SaveLastMinute,
    SaveLastTenMinutes,
    ToggleStream,
}

impl HotkeyAction {
    /// Every action, in the order Settings lists them.
    pub const ALL: [Self; 12] = [
        Self::Menu,
        Self::SaveReplay,
        Self::ToggleRecord,
        Self::PauseRecord,
        Self::Screenshot,
        Self::ToggleCursor,
        Self::MuteMic,
        Self::MuteSystem,
        Self::ToggleReplay,
        Self::SaveLastMinute,
        Self::SaveLastTenMinutes,
        Self::ToggleStream,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Menu => "Open or close the overlay",
            Self::SaveReplay => "Save the replay",
            Self::ToggleRecord => "Start or stop recording",
            Self::PauseRecord => "Start or stop recording, second key",
            Self::Screenshot => "Take a screenshot",
            Self::ToggleCursor => "Show or hide the cursor",
            Self::MuteMic => "Mute the microphone",
            Self::MuteSystem => "Mute system sound",
            Self::ToggleReplay => "Turn the replay on or off",
            Self::SaveLastMinute => "Save the last minute",
            Self::SaveLastTenMinutes => "Save the last 10 minutes",
            Self::ToggleStream => "Start or stop the livestream",
        }
    }

    /// The `scythe` argument that does this.
    pub fn command(self) -> &'static str {
        match self {
            Self::Menu => "--menu",
            Self::SaveReplay => "--save",
            Self::ToggleRecord => "--record",
            Self::PauseRecord => "--pause",
            Self::Screenshot => "--screenshot",
            Self::ToggleCursor => "--cursor",
            Self::MuteMic => "--mute-mic",
            Self::MuteSystem => "--mute-sys",
            Self::ToggleReplay => "--replay",
            Self::SaveLastMinute => "--save-1min",
            Self::SaveLastTenMinutes => "--save-10min",
            Self::ToggleStream => "--stream",
        }
    }

    /// The setting that holds this action's hotkey.
    pub fn hotkey(self, config: &mut ScytheConfig) -> &mut String {
        match self {
            Self::Menu => &mut config.menu_hotkey,
            Self::SaveReplay => &mut config.save_hotkey,
            Self::ToggleRecord => &mut config.record_hotkey,
            Self::PauseRecord => &mut config.pause_hotkey,
            Self::Screenshot => &mut config.screenshot_hotkey,
            Self::ToggleCursor => &mut config.cursor_hotkey,
            Self::MuteMic => &mut config.mute_mic_hotkey,
            Self::MuteSystem => &mut config.mute_sys_hotkey,
            Self::ToggleReplay => &mut config.replay_toggle_hotkey,
            Self::SaveLastMinute => &mut config.save_1min_hotkey,
            Self::SaveLastTenMinutes => &mut config.save_10min_hotkey,
            Self::ToggleStream => &mut config.stream_hotkey,
        }
    }
}

/// Puts every hotkey back to its default.
pub fn reset_hotkeys(config: &mut ScytheConfig) {
    let mut defaults = ScytheConfig::default();
    for action in HotkeyAction::ALL {
        *action.hotkey(config) = std::mem::take(action.hotkey(&mut defaults));
    }
}

/// Whether two configs differ in what listens for hotkeys: the keys, or
/// whether controllers count.
pub fn hotkeys_changed(old: &ScytheConfig, new: &ScytheConfig) -> bool {
    let (mut old, mut new) = (old.clone(), new.clone());
    old.controller_enabled != new.controller_enabled || HotkeyAction::ALL.iter().any(|action| action.hotkey(&mut old) != action.hotkey(&mut new))
}

/// The modifiers of a hotkey. The bits are those of X11, which Hyprland uses
/// as well.
pub mod modifier {
    pub const SHIFT: u16 = 1;
    pub const CTRL: u16 = 4;
    pub const ALT: u16 = 8;
    pub const SUPER: u16 = 64;
}

/// A key with the modifiers held for it, read from text such as
/// "Ctrl+Shift+R".
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Combo {
    /// A sum of the `modifier` bits.
    pub modifiers: u16,
    /// The key's name in X11 and xkbcommon.
    pub key: String,
    /// Its number there. None for a key only the compositor may know.
    pub keysym: Option<u32>,
}

/// Names for the modifiers, in the order they are written.
pub struct ModifierNames {
    pub ctrl: &'static str,
    pub alt: &'static str,
    pub shift: &'static str,
    pub super_: &'static str,
}

impl Combo {
    /// Reads a hotkey. The error says what is wrong with it.
    pub fn parse(text: &str) -> Result<Self, String> {
        let mut modifiers = 0;
        let mut key = None;
        for part in text.split('+').map(str::trim) {
            match part.to_lowercase().as_str() {
                "ctrl" | "control" => modifiers |= modifier::CTRL,
                "alt" => modifiers |= modifier::ALT,
                "shift" => modifiers |= modifier::SHIFT,
                "super" | "win" | "windows" | "meta" | "cmd" | "logo" => modifiers |= modifier::SUPER,
                // Hyprland and Sway get this text in commands, so nothing
                // that could end a word may pass. Hyprland names mouse
                // buttons "mouse:274".
                name if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == ':') => {
                    return Err(format!("\"{}\" is not a key", part));
                }
                _ if key.is_some() => return Err("Only one key can be pressed with Ctrl, Alt, Shift or Super".to_string()),
                _ => key = Some(part),
            }
        }
        let key = key.ok_or("There is no key besides Ctrl, Alt, Shift or Super")?;
        let (key, keysym) = match known_key(key) {
            Some((name, keysym)) => (name, Some(keysym)),
            None => (key.to_string(), None),
        };
        Ok(Self { modifiers, key, keysym })
    }

    /// The names of the modifiers held.
    pub fn modifier_names(&self, names: &ModifierNames) -> Vec<&'static str> {
        [(modifier::CTRL, names.ctrl), (modifier::ALT, names.alt), (modifier::SHIFT, names.shift), (modifier::SUPER, names.super_)]
            .into_iter()
            .filter(|(bit, _)| self.modifiers & bit != 0)
            .map(|(_, name)| name)
            .collect()
    }
}

/// Keys with a name: what they are called in hotkeys (lower case), in
/// xkbcommon, their X11 number, and in the web's names, which the library
/// for Windows uses.
const KEYS: [(&[&str], &str, u32, &str); 31] = [
    (&["space"], "space", 0x20, "Space"),
    (&["quote", "apostrophe"], "apostrophe", 0x27, "Quote"),
    (&["comma"], "comma", 0x2c, "Comma"),
    (&["minus"], "minus", 0x2d, "Minus"),
    (&["period"], "period", 0x2e, "Period"),
    (&["slash"], "slash", 0x2f, "Slash"),
    (&["semicolon"], "semicolon", 0x3b, "Semicolon"),
    (&["equals", "equal"], "equal", 0x3d, "Equal"),
    (&["openbracket", "bracketleft"], "bracketleft", 0x5b, "BracketLeft"),
    (&["backslash"], "backslash", 0x5c, "Backslash"),
    (&["closebracket", "bracketright"], "bracketright", 0x5d, "BracketRight"),
    (&["backtick", "grave", "backquote"], "grave", 0x60, "Backquote"),
    (&["backspace"], "BackSpace", 0xff08, "Backspace"),
    (&["tab"], "Tab", 0xff09, "Tab"),
    (&["return", "enter"], "Return", 0xff0d, "Enter"),
    (&["pause"], "Pause", 0xff13, "Pause"),
    (&["scrolllock", "scroll_lock"], "Scroll_Lock", 0xff14, "ScrollLock"),
    (&["escape", "esc"], "Escape", 0xff1b, "Escape"),
    (&["home"], "Home", 0xff50, "Home"),
    (&["left", "arrowleft"], "Left", 0xff51, "ArrowLeft"),
    (&["up", "arrowup"], "Up", 0xff52, "ArrowUp"),
    (&["right", "arrowright"], "Right", 0xff53, "ArrowRight"),
    (&["down", "arrowdown"], "Down", 0xff54, "ArrowDown"),
    (&["pageup", "page_up", "pgup", "prior"], "Page_Up", 0xff55, "PageUp"),
    (&["pagedown", "page_down", "pgdn", "next"], "Page_Down", 0xff56, "PageDown"),
    (&["end"], "End", 0xff57, "End"),
    (&["print", "printscreen"], "Print", 0xff61, "PrintScreen"),
    (&["insert"], "Insert", 0xff63, "Insert"),
    (&["menu"], "Menu", 0xff67, "ContextMenu"),
    (&["delete", "del"], "Delete", 0xffff, "Delete"),
    (&["plus"], "plus", 0x2b, "NumpadAdd"),
];

/// The number in "F1" to "F24".
fn function_key(name: &str) -> Option<u32> {
    let number = name.strip_prefix(['F', 'f'])?.parse().ok()?;
    (1..=24).contains(&number).then_some(number)
}

/// A key's name in xkbcommon and its number in X11.
fn known_key(name: &str) -> Option<(String, u32)> {
    let lower = name.to_lowercase();
    if let [character] = lower.as_bytes() {
        return Some((lower.clone(), *character as u32));
    }
    if let Some(number) = function_key(name) {
        return Some((format!("F{}", number), 0xffbd + number));
    }
    KEYS.iter().find(|(names, ..)| names.contains(&lower.as_str())).map(|(_, name, keysym, _)| (name.to_string(), *keysym))
}

#[cfg(any(windows, test))]
impl Combo {
    /// The same hotkey for the library that listens on Windows.
    pub fn for_windows(&self) -> Option<global_hotkey::hotkey::HotKey> {
        use global_hotkey::hotkey::{HotKey, Modifiers};
        let code = match self.key.as_bytes() {
            [character] if character.is_ascii_digit() => format!("Digit{}", self.key),
            [_] => format!("Key{}", self.key.to_uppercase()),
            _ if function_key(&self.key).is_some() => self.key.clone(),
            _ => KEYS.iter().find(|(_, name, ..)| *name == self.key)?.3.to_string(),
        };
        let bits = [
            (modifier::CTRL, Modifiers::CONTROL),
            (modifier::ALT, Modifiers::ALT),
            (modifier::SHIFT, Modifiers::SHIFT),
            (modifier::SUPER, Modifiers::META),
        ];
        let modifiers = bits.into_iter().filter(|(bit, _)| self.modifiers & bit != 0).map(|(_, modifier)| modifier).collect();
        Some(HotKey::new(Some(modifiers), code.parse().ok()?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parsed(text: &str) -> (u16, String) {
        let combo = Combo::parse(text).unwrap_or_else(|e| panic!("{}: {}", text, e));
        (combo.modifiers, combo.key)
    }

    #[test]
    fn test_a_hotkey_is_read_however_it_is_written() {
        use modifier::*;
        for text in ["Ctrl+Shift+R", "shift + control + r", "CTRL+SHIFT+r"] {
            assert_eq!(parsed(text), (CTRL | SHIFT, "r".into()), "{}", text);
        }
        for name in ["Super", "Win", "windows", "Meta", "cmd", "Logo"] {
            assert_eq!(parsed(&format!("{}+Alt+F12", name)), (SUPER | ALT, "F12".into()));
        }
        assert_eq!(parsed("F9"), (0, "F9".into()));
        assert_eq!(parsed("Alt+1"), (ALT, "1".into()));
    }

    /// The overlay writes keys as egui names them. Some of those could be
    /// saved but not read again, and the default key was used instead.
    #[test]
    fn test_keys_are_known_by_the_names_the_overlay_writes() {
        let names = [
            ("ArrowUp", "Up"),
            ("Page_Up", "Page_Up"),
            ("PageDown", "Page_Down"),
            ("Return", "Return"),
            ("BackSpace", "BackSpace"),
            ("Minus", "minus"),
            ("Equals", "equal"),
            ("Comma", "comma"),
            ("OpenBracket", "bracketleft"),
            ("Backtick", "grave"),
            ("Quote", "apostrophe"),
            ("F20", "F20"),
            ("Print", "Print"),
            ("Esc", "Escape"),
        ];
        for (written, name) in names {
            let combo = Combo::parse(&format!("Ctrl+{}", written)).unwrap();
            assert_eq!(combo.key, name);
            assert!(combo.keysym.is_some(), "{} has no number", written);
        }
    }

    #[test]
    fn test_keysyms_are_those_of_x11() {
        let keysym = |key: &str| Combo::parse(key).unwrap().keysym;
        assert_eq!([keysym("R"), keysym("7"), keysym("F1"), keysym("F12")], [Some(0x72), Some(0x37), Some(0xffbe), Some(0xffc9)]);
        assert_eq!([keysym("Space"), keysym("Return"), keysym("Left")], [Some(0x20), Some(0xff0d), Some(0xff51)]);
    }

    /// Hyprland and Sway know more keys than this table, media keys for one.
    #[test]
    fn test_an_unknown_key_is_left_to_the_compositor() {
        let combo = Combo::parse("Super+XF86AudioMute").unwrap();
        assert_eq!((combo.key.as_str(), combo.keysym), ("XF86AudioMute", None));
    }

    #[test]
    fn test_what_is_no_hotkey_is_refused() {
        for text in ["", "Ctrl+Shift", "Ctrl+A+B", "Ctrl++", "Alt+\"); os.exit()", "Alt+Z, exec, rm"] {
            assert!(Combo::parse(text).is_err(), "{:?} was read as a hotkey", text);
        }
    }

    #[test]
    fn test_modifiers_are_written_in_one_order() {
        const NAMES: ModifierNames = ModifierNames { ctrl: "C", alt: "A", shift: "S", super_: "L" };
        let combo = Combo::parse("Shift+Super+Alt+Ctrl+X").unwrap();
        assert_eq!(combo.modifier_names(&NAMES), ["C", "A", "S", "L"]);
        assert!(Combo::parse("X").unwrap().modifier_names(&NAMES).is_empty());
    }

    /// Binding hotkeys again takes dozens of requests, so a reload that did
    /// not change any must not do it.
    #[test]
    fn test_only_a_changed_hotkey_counts_as_a_change() {
        let old = ScytheConfig::default();
        assert!(!hotkeys_changed(&old, &ScytheConfig { mic_volume: 0.3, ..old.clone() }));
        for action in HotkeyAction::ALL {
            let mut new = old.clone();
            *action.hotkey(&mut new) = "Ctrl+F12".into();
            assert!(hotkeys_changed(&old, &new), "{} is not looked at", action.label());
        }
        assert!(hotkeys_changed(&old, &ScytheConfig { controller_enabled: true, ..old.clone() }), "controllers are not looked at");
    }

    #[test]
    fn test_every_default_hotkey_can_be_registered() {
        let mut defaults = ScytheConfig::default();
        for action in HotkeyAction::ALL {
            let text = action.hotkey(&mut defaults).clone();
            if !text.is_empty() {
                let combo = Combo::parse(&text).unwrap_or_else(|e| panic!("{} for {}: {}", text, action.label(), e));
                assert!(combo.for_windows().is_some(), "Windows cannot listen for {}", text);
            }
        }
    }

    #[test]
    fn test_windows_gets_the_same_keys() {
        use global_hotkey::hotkey::{Code, HotKey, Modifiers};
        let expected = [
            ("Ctrl+Shift+R", Modifiers::CONTROL | Modifiers::SHIFT, Code::KeyR),
            ("Super+7", Modifiers::META, Code::Digit7),
            ("Alt+F11", Modifiers::ALT, Code::F11),
            ("Alt+Backtick", Modifiers::ALT, Code::Backquote),
        ];
        for (text, modifiers, code) in expected {
            let hotkey = Combo::parse(text).unwrap().for_windows();
            assert_eq!(hotkey.map(|h| h.id()), Some(HotKey::new(Some(modifiers), code).id()), "{}", text);
        }
    }
}
