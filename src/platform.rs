//! Process helpers shared by the CLI, the daemon, the overlay and the updater.

use std::process::{Command, Stdio};

#[cfg(target_os = "windows")]
pub const CREATE_NO_WINDOW: u32 = 0x08000000;

/// Keeps a child process from opening a console window on Windows.
pub fn no_window(cmd: &mut Command) -> &mut Command {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

/// Where the running program is on disk.
pub fn program() -> std::path::PathBuf {
    let Ok(program) = std::env::current_exe() else { return "scythe".into() };
    replaced_by(&program).unwrap_or(program)
}

/// Linux names a program whose file was replaced, as an update does,
/// "/path/scythe (deleted)". The new file is at the old path.
fn replaced_by(program: &std::path::Path) -> Option<std::path::PathBuf> {
    let path = program.to_str()?.strip_suffix(" (deleted)")?;
    (!program.exists()).then(|| path.into())
}

/// A command that runs this same program. Falls back to `scythe` on PATH
/// when it cannot be found.
pub fn self_command() -> Command {
    let mut cmd = Command::new(program());
    no_window(&mut cmd);
    cmd
}

/// Starts a program without its output, and without leaving a zombie behind
/// in a process that keeps running.
pub fn spawn_detached(cmd: &mut Command) {
    let child = cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn();
    if let Ok(mut child) = child {
        std::thread::spawn(move || child.wait());
    }
}

/// Points WAYLAND_DISPLAY at a running compositor when the process was
/// started without it, by a systemd unit for example.
pub fn ensure_wayland_env() {
    #[cfg(target_os = "linux")]
    {
        if std::env::var("WAYLAND_DISPLAY").is_err()
            && let Ok(runtime_dir) = std::env::var("XDG_RUNTIME_DIR") {
                let candidates = ["wayland-1", "wayland-0", "wayland-2"];
                for c in &candidates {
                    let socket = std::path::Path::new(&runtime_dir).join(c);
                    if socket.exists() {
                        unsafe {
                            std::env::set_var("WAYLAND_DISPLAY", c);
                        }
                        break;
                    }
                }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_self_command_runs_this_executable() {
        let cmd = self_command();
        let exe = std::env::current_exe().expect("current_exe");
        assert_eq!(cmd.get_program(), exe.as_os_str());
        assert_eq!(cmd.get_args().count(), 0, "self_command adds arguments of its own");
    }

    /// After an update nothing could be started any more: no overlay, no
    /// notification, and no new daemon after a change of frame rate.
    #[test]
    fn test_a_replaced_program_is_found_at_its_old_path() {
        let updated = std::path::Path::new("/nowhere/bin/scythe (deleted)");
        assert_eq!(replaced_by(updated), Some("/nowhere/bin/scythe".into()));
        assert_eq!(replaced_by(std::path::Path::new("/nowhere/bin/scythe")), None);
    }

    #[test]
    fn test_no_window_leaves_program_and_arguments_alone() {
        let mut cmd = Command::new("ffmpeg");
        cmd.arg("-version");
        no_window(&mut cmd);
        assert_eq!(cmd.get_program(), "ffmpeg");
        assert_eq!(cmd.get_args().collect::<Vec<_>>(), vec!["-version"]);
    }
}
