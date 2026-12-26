//! Hotkeys and window rules on Hyprland, added to the running compositor
//! without touching its config file.

use crate::config::ScytheConfig;
#[cfg(unix)]
use crate::hotkey::HotkeyAction;
#[cfg(unix)]
use std::env;
#[cfg(unix)]
use std::io::{BufRead, BufReader};
#[cfg(unix)]
use std::os::unix::net::UnixStream;
#[cfg(unix)]
use std::path::PathBuf;
#[cfg(unix)]
use std::process::Command;

pub fn is_hyprland() -> bool {
    #[cfg(unix)]
    {
        env::var("HYPRLAND_INSTANCE_SIGNATURE").is_ok()
            || env::var("XDG_CURRENT_DESKTOP")
                .map(|d| d.to_lowercase().contains("hyprland"))
                .unwrap_or(false)
    }
    #[cfg(not(unix))]
    {
        false
    }
}

/// The modifiers, in Hyprland's names, and the key of a hotkey such as
/// "Ctrl+Shift+R".
fn split_hotkey(hotkey: &str) -> Option<(Vec<&'static str>, &str)> {
    let mut parts: Vec<&str> = hotkey.split('+').map(str::trim).collect();
    let key = parts.pop().filter(|key| !key.is_empty())?;
    let modifiers = parts
        .into_iter()
        .filter_map(|part| match part.to_lowercase().as_str() {
            "ctrl" | "control" => Some("CONTROL"),
            "shift" => Some("SHIFT"),
            "alt" => Some("ALT"),
            "super" | "win" | "windows" | "meta" | "cmd" => Some("SUPER"),
            _ => None,
        })
        .collect();
    Some((modifiers, key))
}

/// "Ctrl+Shift+R" as ("CONTROL_SHIFT", "R"), for `hyprctl keyword bind`.
pub fn hotkey_to_hyprland(hotkey: &str) -> Option<(String, String)> {
    split_hotkey(hotkey).map(|(modifiers, key)| (modifiers.join("_"), key.to_string()))
}

/// "Ctrl+Shift+R" as "CONTROL + SHIFT + R", for Hyprland's Lua API.
pub fn hotkey_to_hyprland_lua(hotkey: &str) -> Option<String> {
    split_hotkey(hotkey).map(|(mut parts, key)| {
        parts.push(key);
        parts.join(" + ")
    })
}

/// Window rules for Hyprland 0.55 and later, as arguments to
/// `hl.window_rule`. Hyprland refuses a whole rule for one field it does not
/// know, and then none of it applies.
#[cfg(unix)]
const LUA_RULES: [&str; 5] = [
    r#"match = { class = "^(scythe-overlay)$" }, float = true, pin = true, move = {"0", "0"}, size = {"100%", "100%"}, no_anim = true, border_size = 0, no_shadow = true, rounding = 0"#,
    r#"match = { class = "^(scythe-toast)$" }, float = true, pin = true, move = {"(monitor_w-380)", "16"}, no_anim = true, border_size = 0, no_shadow = true, rounding = 0"#,
    r#"match = { title = "^(Select a folder for Scythe)$" }, float = true, pin = true, stay_focused = true, center = true"#,
    r#"match = { class = "^(kdialog)$" }, float = true, pin = true, stay_focused = true, center = true"#,
    r#"match = { class = "^(org.kde.kdialog)$" }, float = true, pin = true, stay_focused = true, center = true"#,
];

/// The same rules for older versions: what they apply to, and the rules.
#[cfg(unix)]
const LEGACY_RULES: [(&str, &[&str]); 5] = [
    ("class:^(scythe-overlay)$", &["float", "pin", "move 0 0", "size 100% 100%", "noborder", "noshadow", "rounding 0", "stayfocused"]),
    ("class:^(scythe-toast)$", &["float", "pin", "move 100%-w 16", "noborder"]),
    ("title:^(Select a folder for Scythe)$", &["float", "pin", "stayfocused", "center"]),
    ("class:^(kdialog)$", &["float", "pin", "stayfocused", "center"]),
    ("class:^(org.kde.kdialog)$", &["float", "pin", "stayfocused", "center"]),
];

/// Runs a line of Lua in Hyprland. Says so when Hyprland refuses it.
#[cfg(unix)]
fn run_lua(script: &str) -> bool {
    let Ok(out) = Command::new("hyprctl").args(["eval", script]).output() else { return false };
    let answer = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let accepted = out.status.success() && answer.starts_with("ok");
    if !accepted {
        eprintln!("Hyprland refused `{}`: {}", script, answer);
    }
    accepted
}

#[cfg(unix)]
fn set_keyword(keyword: &str, value: &str) {
    let _ = Command::new("hyprctl").args(["keyword", keyword, value]).output();
}

/// Whether this Hyprland takes Lua. Older ones only know keywords.
#[cfg(unix)]
fn speaks_lua() -> bool {
    use std::sync::atomic::{AtomicBool, Ordering};
    // Only a yes is remembered: a no can be a Hyprland that is not up yet.
    static LUA: AtomicBool = AtomicBool::new(false);
    if !LUA.load(Ordering::Relaxed) {
        let answer = Command::new("hyprctl").args(["eval", "return 1"]).output();
        LUA.store(answer.is_ok_and(|out| out.status.success() && out.stdout.starts_with(b"ok")), Ordering::Relaxed);
    }
    LUA.load(Ordering::Relaxed)
}

/// A text as a Lua string.
#[cfg(unix)]
fn lua_string(text: &str) -> String {
    format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""))
}

/// The hotkeys this process has bound. Locked while they change, so a config
/// reload and a changed hotkey do not undo each other's half-done work.
#[cfg(unix)]
static BOUND: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

#[cfg(unix)]
fn bound() -> std::sync::MutexGuard<'static, Vec<String>> {
    BOUND.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Adds the window rules and the hotkeys to the running Hyprland.
#[cfg(unix)]
pub fn register_hyprland_binds(config: &ScytheConfig) {
    if !is_hyprland() {
        return;
    }
    if speaks_lua() {
        for rule in LUA_RULES {
            run_lua(&format!("hl.window_rule({{ {} }})", rule));
        }
    } else {
        for (window, rules) in LEGACY_RULES {
            for rule in rules {
                set_keyword("windowrulev2", &format!("{}, {}", rule, window));
            }
        }
    }
    bind_all(config, &mut bound());
}

#[cfg(unix)]
fn bind_all(config: &ScytheConfig, bound: &mut Vec<String>) {
    *bound = hotkeys_of(config);
    let mut config = config.clone();
    for action in HotkeyAction::ALL {
        let hotkey = action.hotkey(&mut config).clone();
        let command = format!("scythe-ui {}", action.command());
        // A key bound twice would run its command twice.
        unbind_hotkey(&hotkey);
        if speaks_lua() {
            if let Some(combo) = hotkey_to_hyprland_lua(&hotkey) {
                run_lua(&format!("hl.bind({}, hl.dsp.exec_cmd({}))", lua_string(&combo), lua_string(&command)));
            }
        } else if let Some((modifiers, key)) = hotkey_to_hyprland(&hotkey) {
            set_keyword("bind", &format!("{}, {}, exec, {}", modifiers, key, command));
        }
    }
}

/// Unbinds the hotkeys that `config` no longer uses, then binds the ones it
/// does. The daemon alone does this: with the overlay binding too, a key
/// could end up unbound, or bound twice.
#[cfg(unix)]
pub fn rebind_hyprland(config: &ScytheConfig) {
    if !is_hyprland() {
        return;
    }
    let mut bound = bound();
    for hotkey in stale_hotkeys(&bound, config) {
        unbind_hotkey(&hotkey);
    }
    bind_all(config, &mut bound);
}

/// Removes every hotkey this process has bound.
#[cfg(unix)]
pub fn unregister_hyprland_binds() {
    for hotkey in bound().drain(..) {
        unbind_hotkey(&hotkey);
    }
}

#[cfg(unix)]
fn unbind_hotkey(hotkey: &str) {
    if speaks_lua() {
        if let Some(combo) = hotkey_to_hyprland_lua(hotkey) {
            // Earlier runs may have left it bound more than once.
            run_lua(&format!("for i = 1, 10 do pcall(function() hl.unbind({}) end) end", lua_string(&combo)));
        }
    } else if let Some((modifiers, key)) = hotkey_to_hyprland(hotkey) {
        set_keyword("unbind", &format!("{}, {}", modifiers, key));
    }
}

/// Bound hotkeys that `config` does not use.
#[cfg(unix)]
fn stale_hotkeys(bound: &[String], config: &ScytheConfig) -> Vec<String> {
    let used = hotkeys_of(config);
    bound.iter().filter(|hotkey| !used.contains(hotkey)).cloned().collect()
}

#[cfg(unix)]
fn hotkeys_of(config: &ScytheConfig) -> Vec<String> {
    let mut config = config.clone();
    HotkeyAction::ALL.iter().map(|action| action.hotkey(&mut config).clone()).collect()
}

#[cfg(not(unix))]
pub fn register_hyprland_binds(_config: &ScytheConfig) {}
#[cfg(not(unix))]
pub fn rebind_hyprland(_config: &ScytheConfig) {}
#[cfg(not(unix))]
pub fn unregister_hyprland_binds() {}

#[cfg(unix)]
/// Find Hyprland socket2 for live event listening
fn get_hyprland_socket2() -> Option<PathBuf> {
    let sig = env::var("HYPRLAND_INSTANCE_SIGNATURE").ok()?;
    let path = crate::ipc::runtime_dir().join("hypr").join(&sig).join(".socket2.sock");
    if path.exists() {
        return Some(path);
    }
    let fallback = PathBuf::from(format!("/tmp/hypr/{}/.socket2.sock", sig));
    if fallback.exists() {
        return Some(fallback);
    }
    None
}

#[cfg(unix)]
/// Puts the binds and window rules back whenever Hyprland reloads its
/// config, which drops everything added while it runs.
pub fn spawn_hyprland_reload_watcher() {
    if !is_hyprland() {
        return;
    }

    std::thread::spawn(|| {
        loop {
            if let Some(sock_path) = get_hyprland_socket2()
                && let Ok(stream) = UnixStream::connect(&sock_path) {
                    let reader = BufReader::new(stream);
                    for line in reader.lines().map_while(Result::ok) {
                        if line.starts_with("configreloaded") {
                            println!("Hyprland reloaded its config; adding the hotkeys and window rules again");
                            let config = ScytheConfig::load();
                            register_hyprland_binds(&config);
                        }
                    }
            }
            std::thread::sleep(std::time::Duration::from_secs(3));
        }
    });
}

#[cfg(not(unix))]
pub fn spawn_hyprland_reload_watcher() {}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    /// The daemon bound the new keys and left the old ones, so both opened
    /// the overlay until the overlay's own unbinding won the race.
    #[test]
    fn test_a_changed_hotkey_is_unbound_and_a_reused_one_is_not() {
        let old = ScytheConfig { menu_hotkey: "Alt+Z".into(), save_hotkey: "Alt+S".into(), ..ScytheConfig::default() };
        // The menu moves to the key that saved replays; saving gets a new one.
        let new = ScytheConfig { menu_hotkey: "Alt+S".into(), save_hotkey: "Alt+R".into(), ..old.clone() };
        assert_eq!(stale_hotkeys(&hotkeys_of(&old), &new), vec!["Alt+Z"]);
        assert!(stale_hotkeys(&hotkeys_of(&old), &old).is_empty());
    }

    /// Hyprland 0.57 refused the rules for the overlay and notifications
    /// because of `border` and `shadow`, so neither was ever floated, pinned
    /// or placed. These are the fields it accepts, tried on 0.57.2.
    #[cfg(unix)]
    #[test]
    fn test_window_rules_use_only_fields_hyprland_knows() {
        let known = ["match", "float", "pin", "move", "size", "no_anim", "border_size", "no_shadow", "rounding", "stay_focused", "center"];
        for rule in LUA_RULES {
            // Take out nested tables and strings, then read `name = value`.
            let mut depth = 0;
            let mut quoted = false;
            let flat: String = rule
                .chars()
                .filter(|c| {
                    match c {
                        '"' => quoted = !quoted,
                        '{' if !quoted => depth += 1,
                        '}' if !quoted => depth -= 1,
                        _ => return depth == 0 && !quoted,
                    }
                    false
                })
                .collect();
            for field in flat.split(',').map(|field| field.split('=').next().unwrap_or("").trim()) {
                assert!(known.contains(&field), "Hyprland does not know `{}` in: {}", field, rule);
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn test_text_from_the_config_stays_inside_its_lua_string() {
        assert_eq!(lua_string("ALT + \" ) os.exit() --"), "\"ALT + \\\" ) os.exit() --\"");
        assert_eq!(lua_string("a\\"), "\"a\\\\\"");
    }

    #[test]
    fn test_hotkey_to_hyprland_conversion() {
        assert_eq!(
            hotkey_to_hyprland("Ctrl+Shift+R"),
            Some(("CONTROL_SHIFT".to_string(), "R".to_string()))
        );
        assert_eq!(
            hotkey_to_hyprland("Alt+Z"),
            Some(("ALT".to_string(), "Z".to_string()))
        );
        assert_eq!(
            hotkey_to_hyprland("Ctrl+Shift+F9"),
            Some(("CONTROL_SHIFT".to_string(), "F9".to_string()))
        );
        assert_eq!(
            hotkey_to_hyprland("F12"),
            Some(("".to_string(), "F12".to_string()))
        );
        assert_eq!(
            hotkey_to_hyprland("Super+Alt+S"),
            Some(("SUPER_ALT".to_string(), "S".to_string()))
        );
    }

    #[test]
    fn test_hotkey_to_hyprland_lua_conversion() {
        assert_eq!(
            hotkey_to_hyprland_lua("Ctrl+Shift+R"),
            Some("CONTROL + SHIFT + R".to_string())
        );
        assert_eq!(
            hotkey_to_hyprland_lua("Alt+Z"),
            Some("ALT + Z".to_string())
        );
        assert_eq!(
            hotkey_to_hyprland_lua("F12"),
            Some("F12".to_string())
        );
        assert_eq!(
            hotkey_to_hyprland_lua("Super+Alt+S"),
            Some("SUPER + ALT + S".to_string())
        );
    }
}


