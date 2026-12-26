//! Window rules on Hyprland, added to the running compositor without touching
//! its config file. The hotkeys are in `hotkey_binding::hyprland`.

#[cfg(unix)]
use std::env;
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
fn run_lua(script: &str) {
    let Ok(out) = Command::new("hyprctl").args(["eval", script]).output() else { return };
    let answer = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if !(out.status.success() && answer.starts_with("ok")) {
        eprintln!("Hyprland refused `{}`: {}", script, answer);
    }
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

/// Adds the window rules to the running Hyprland. Takes a program start for
/// each rule.
#[cfg(unix)]
pub fn add_window_rules() {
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
}

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    use super::*;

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
}
