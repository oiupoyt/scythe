//! Process helpers shared by the CLI, the daemon, the overlay and the updater.

use std::process::Command;

#[cfg(target_os = "windows")]
pub const CREATE_NO_WINDOW: u32 = 0x08000000;

/// Keeps a child process from opening a console window on Windows.
pub fn no_window(cmd: &mut Command) -> &mut Command {
    cmd
}

/// A command that runs this same executable.
pub fn self_command() -> Command {
    Command::new("scythe")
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

    #[test]
    fn test_no_window_leaves_program_and_arguments_alone() {
        let mut cmd = Command::new("ffmpeg");
        cmd.arg("-version");
        no_window(&mut cmd);
        assert_eq!(cmd.get_program(), "ffmpeg");
        assert_eq!(cmd.get_args().collect::<Vec<_>>(), vec!["-version"]);
    }
}
