//! Starting Scythe at login on Linux. Windows has no equivalent yet, so
//! nothing happens there.

#[cfg(target_os = "linux")]
use std::path::Path;

/// Turns login start on or off for the recorder and the overlay.
#[cfg(target_os = "linux")]
pub fn apply(recorder: bool, overlay: bool) {
    let _ = std::process::Command::new("systemctl")
        .args(["--user", if recorder { "enable" } else { "disable" }, "scythe-daemon.service"])
        .status();
    let Some(config) = dirs::config_dir() else { return };
    let entries = config.join("autostart");
    let _ = std::fs::create_dir_all(&entries);
    set_entry(&entries.join("scythe-daemon.desktop"), recorder, "Scythe Recorder", "scythe daemon");
    set_entry(&entries.join("scythe-overlay.desktop"), overlay, "Scythe Overlay", "scythe --menu");

    // Some Hyprland setups ignore the entries above and start programs from
    // this file.
    let hyprland = config.join("hypr").join("hyprland").join("execs.lua");
    if let Ok(before) = std::fs::read_to_string(&hyprland) {
        let after = with_command(&with_command(&before, "scythe daemon", recorder), "scythe --menu", overlay);
        if after != before {
            let _ = std::fs::write(&hyprland, after);
        }
    }
}

#[cfg(not(target_os = "linux"))]
pub fn apply(_recorder: bool, _overlay: bool) {}

#[cfg(target_os = "linux")]
fn set_entry(path: &Path, on: bool, name: &str, command: &str) {
    if on {
        let entry = format!(
            "[Desktop Entry]\nType=Application\nName={}\nIcon=scythe\nExec={}\nTerminal=false\nX-GNOME-Autostart-enabled=true\n",
            name, command
        );
        let _ = std::fs::write(path, entry);
    } else {
        let _ = std::fs::remove_file(path);
    }
}

/// The Hyprland startup file with `command` started from it, or not. Only a
/// line that does nothing but start the command is ever removed.
#[cfg(target_os = "linux")]
fn with_command(text: &str, command: &str, on: bool) -> String {
    let call = format!("hl.exec_cmd(\"{}\")", command);
    let starts_it = |line: &str| line.trim().trim_end_matches([',', ';']) == call;
    // Started some other way in this file already, with a path or options.
    let mentioned = text.lines().any(|line| !line.trim_start().starts_with("--") && line.contains(command));
    if on && !mentioned {
        // The file is one function; the call goes before its end.
        match text.rfind("end)") {
            Some(end) => format!("{}    {}\n{}", &text[..end], call, &text[end..]),
            None => text.to_string(),
        }
    } else if !on {
        text.split_inclusive('\n').filter(|line| !(starts_it(line) || line.contains(command))).collect()
    } else {
        text.to_string()
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    const FILE: &str = "hl.on(\"start\", function()\n    -- scythe daemon is started by systemd\n    hl.exec_cmd(\"waybar\")\nend)\n";

    #[test]
    fn test_a_command_is_added_once_and_removed_again() {
        let on = with_command(FILE, "scythe daemon", true);
        assert!(on.contains("    hl.exec_cmd(\"scythe daemon\")\nend)"), "{}", on);
        assert_eq!(with_command(&on, "scythe daemon", true), on, "added twice");
        assert_eq!(with_command(&on, "scythe daemon", false), FILE, "turning it off did not restore the file");
    }

    /// Turning autostart off removed every line that mentioned the command,
    /// comments and longer commands included.
    #[test]
    fn test_other_lines_that_mention_scythe_stay() {
        let text = FILE.replace("waybar", "sleep 5 && scythe daemon --verbose");
        assert_eq!(with_command(&text, "scythe daemon", false), text);
    }
}
