//! Starting Scythe at login on Linux. Windows has no equivalent yet, so
//! nothing happens there.

#[cfg(target_os = "linux")]
use crate::platform::{desktop_exec, installed_program};
#[cfg(target_os = "linux")]
use std::path::Path;

#[cfg(target_os = "linux")]
const UNIT: &str = "scythe-daemon.service";

/// What packages install. Anything else gets it with another path.
#[cfg(target_os = "linux")]
const UNIT_FILE: &str = include_str!("../packaging/linux/scythe-daemon.service");

/// Turns login start on or off for the recorder and the overlay.
///
/// The recorder starts through systemd where there is one: Sway and Hyprland
/// do not start autostart entries. The daemon waits for the desktop itself.
#[cfg(target_os = "linux")]
pub fn apply(recorder: bool, overlay: bool) {
    let Some(config) = dirs::config_dir() else { return };
    let program = installed_program();
    let by_systemd = has_systemd() && set_unit(&config.join("systemd").join("user"), &program, recorder);

    let entries = config.join("autostart");
    let _ = std::fs::create_dir_all(&entries);
    let exec = desktop_exec(&program);
    set_entry(&entries.join("scythe-daemon.desktop"), recorder && !by_systemd, "Scythe Recorder", &format!("{} daemon", exec));
    set_entry(&entries.join("scythe-overlay.desktop"), overlay, "Scythe Overlay", &format!("{} --menu", exec));

    // Some Hyprland setups ignore the entries above and start programs from
    // this file.
    let hyprland = config.join("hypr").join("hyprland").join("execs.lua");
    if let Ok(before) = std::fs::read_to_string(&hyprland) {
        let after = with_command(&with_command(&before, "scythe daemon", recorder && !by_systemd), "scythe --menu", overlay);
        if after != before {
            let _ = std::fs::write(&hyprland, after);
        }
    }
}

#[cfg(not(target_os = "linux"))]
pub fn apply(_recorder: bool, _overlay: bool) {}

#[cfg(target_os = "linux")]
fn systemctl(args: &[&str]) -> bool {
    std::process::Command::new("systemctl").arg("--user").args(args).status().is_ok_and(|status| status.success())
}

#[cfg(target_os = "linux")]
fn has_systemd() -> bool {
    Path::new("/run/systemd/system").exists() && systemctl(&["--quiet", "show-environment"])
}

/// Turns the service on or off. Returns whether systemd took it.
#[cfg(target_os = "linux")]
fn set_unit(folder: &Path, program: &Path, on: bool) -> bool {
    if !on {
        systemctl(&["disable", UNIT]);
        return false;
    }
    let packaged = ["/etc/systemd/user", "/usr/local/lib/systemd/user", "/usr/lib/systemd/user", "/lib/systemd/user"]
        .iter()
        .any(|dir| Path::new(dir).join(UNIT).exists());
    if let Err(e) = write_unit(folder, program, packaged) {
        eprintln!("Cannot write {}: {}", folder.join(UNIT).display(), e);
        return false;
    }
    // One that install.sh wrote before may be linked to other targets.
    systemctl(&["daemon-reload"]) && systemctl(&["reenable", UNIT])
}

/// Writes the service for this program, unless a package has brought one or
/// the user wrote their own.
#[cfg(target_os = "linux")]
fn write_unit(folder: &Path, program: &Path, packaged: bool) -> std::io::Result<()> {
    let path = folder.join(UNIT);
    let present = std::fs::read_to_string(&path).ok();
    let ours = present.as_ref().is_some_and(|text| text.contains("Description=Scythe "));
    if packaged {
        // The user's folder comes first and would hide the package's.
        return if ours { std::fs::remove_file(&path) } else { Ok(()) };
    }
    if present.is_some() && !ours {
        return Ok(());
    }
    std::fs::create_dir_all(folder)?;
    std::fs::write(&path, unit_for(program))
}

#[cfg(target_os = "linux")]
fn unit_for(program: &Path) -> String {
    let path = program.to_string_lossy().replace('\\', "\\\\").replace('"', "\\\"").replace('%', "%%");
    UNIT_FILE.replace("ExecStart=/usr/bin/scythe ", &format!("ExecStart=\"{}\" ", path))
}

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
        text.split_inclusive('\n').filter(|line| !starts_it(line)).collect()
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

    /// The unit named one user's runtime folder, and Hyprland on Wayland. It
    /// failed for everyone else.
    #[test]
    fn test_the_unit_fits_every_user_and_desktop() {
        assert!(!UNIT_FILE.contains("Environment"), "{}", UNIT_FILE);
        let unit = unit_for(Path::new("/home/me/my 100% apps/scythe"));
        assert!(unit.contains("\nExecStart=\"/home/me/my 100%% apps/scythe\" daemon\n"), "{}", unit);
    }

    #[test]
    fn test_only_our_own_unit_is_replaced() {
        let dir = std::env::temp_dir().join(format!("scythe-unit-{}", std::process::id()));
        let path = dir.join(UNIT);
        let program = Path::new("/opt/scythe");
        let read = || std::fs::read_to_string(&path).ok();
        write_unit(&dir, program, false).unwrap();
        let written = read();
        write_unit(&dir, program, true).unwrap();
        let with_package = read();
        std::fs::write(&path, "[Service]\nExecStart=my-script\n").unwrap();
        write_unit(&dir, program, false).unwrap();
        let own = read();
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(written, Some(unit_for(program)));
        assert_eq!(with_package, None, "hides the unit of the package");
        assert_eq!(own.as_deref(), Some("[Service]\nExecStart=my-script\n"));
    }
}
