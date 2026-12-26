//! The command line: what can be asked for, and the help text. Nothing here
//! does anything; see `client` for that.

use crate::hotkey::HotkeyAction;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Request {
    Daemon,
    /// Opens the overlay, or closes it if it is open.
    ToggleOverlay,
    /// Opens the overlay unless it is open already.
    ShowOverlay,
    /// Keeps the overlay loaded, hidden until it is asked for.
    Overlay,
    /// Listens for global hotkeys until it is stopped.
    HotkeyLoop,
    Act(HotkeyAction),
    StartRecording,
    StopRecording,
    /// Saves the last seconds of the replay.
    SaveReplayLast(u32),
    /// Prints the names that sound tracks can be made of.
    ListAudio,
    Reload,
    Status,
    Quit,
    Toast { title: String, subtitle: String, icon: String },
    Help,
    Version,
}

struct Entry {
    /// The first name is the one shown in the help.
    names: &'static [&'static str],
    /// None for names that are only kept working.
    help: Option<&'static str>,
    request: fn(&[String]) -> Request,
}

fn argument(rest: &[String], index: usize, default: &str) -> String {
    rest.get(index).cloned().unwrap_or_else(|| default.to_string())
}

fn toast(title: &str, subtitle: &str, icon: &str) -> Request {
    Request::Toast { title: title.into(), subtitle: subtitle.into(), icon: icon.into() }
}

const ENTRIES: &[Entry] = &[
    Entry {
        names: &["--menu", "menu", "--egui", "--gtk"],
        help: Some("Open the overlay, or close it if it is open (default)"),
        request: |_| Request::ToggleOverlay,
    },
    Entry { names: &["--show-overlay", "--open"], help: Some("Open the overlay unless it is open"), request: |_| Request::ShowOverlay },
    Entry { names: &["--save", "save", "--save-replay"], help: Some("Save the instant replay"), request: |_| Request::Act(HotkeyAction::SaveReplay) },
    Entry {
        names: &["--save-last"],
        help: Some("Save the last seconds of the replay: --save-last <seconds>"),
        // 0 is refused in `parse`.
        request: |rest| Request::SaveReplayLast(rest.first().and_then(|seconds| seconds.parse().ok()).unwrap_or(0)),
    },
    Entry { names: &["--save-1min"], help: Some("Save the last minute of the replay"), request: |_| Request::Act(HotkeyAction::SaveLastMinute) },
    Entry { names: &["--save-10min"], help: Some("Save the last 10 minutes of the replay"), request: |_| Request::Act(HotkeyAction::SaveLastTenMinutes) },
    Entry { names: &["--replay"], help: Some("Turn the replay on or off"), request: |_| Request::Act(HotkeyAction::ToggleReplay) },
    Entry { names: &["--record", "record", "--toggle"], help: Some("Start or stop recording"), request: |_| Request::Act(HotkeyAction::ToggleRecord) },
    Entry { names: &["--start"], help: Some("Start recording"), request: |_| Request::StartRecording },
    Entry { names: &["--stop"], help: Some("Stop recording"), request: |_| Request::StopRecording },
    Entry { names: &["--pause"], help: Some("Pause or resume the recording"), request: |_| Request::Act(HotkeyAction::PauseRecord) },
    Entry { names: &["--stream", "--toggle-stream"], help: Some("Start or stop the livestream"), request: |_| Request::Act(HotkeyAction::ToggleStream) },
    Entry { names: &["--screenshot", "screenshot"], help: Some("Take a screenshot"), request: |_| Request::Act(HotkeyAction::Screenshot) },
    Entry { names: &["--cursor", "--toggle-cursor"], help: Some("Show or hide the cursor in recordings"), request: |_| Request::Act(HotkeyAction::ToggleCursor) },
    Entry { names: &["--mute-mic"], help: Some("Mute or unmute the microphone"), request: |_| Request::Act(HotkeyAction::MuteMic) },
    Entry { names: &["--mute-sys"], help: Some("Mute or unmute system audio"), request: |_| Request::Act(HotkeyAction::MuteSystem) },
    Entry { names: &["--status", "status"], help: Some("Show what the recorder is doing"), request: |_| Request::Status },
    Entry { names: &["--list-audio"], help: Some("List the applications and devices that can be recorded"), request: |_| Request::ListAudio },
    Entry { names: &["--reload"], help: Some("Have the recorder read its settings again"), request: |_| Request::Reload },
    Entry { names: &["--quit", "quit"], help: Some("Stop the recorder"), request: |_| Request::Quit },
    Entry { names: &["daemon", "--daemon", "--mock"], help: Some("Run the recorder in this process"), request: |_| Request::Daemon },
    Entry { names: &["overlay"], help: Some("Keep the overlay loaded, hidden until it is opened"), request: |_| Request::Overlay },
    Entry { names: &["--hotkeys", "--background"], help: Some("Listen for global hotkeys without the recorder"), request: |_| Request::HotkeyLoop },
    Entry {
        names: &["--toast"],
        help: Some("Show a notification: --toast <title> <text> [icon]"),
        request: |rest| Request::Toast {
            title: argument(rest, 0, "SCYTHE"),
            subtitle: argument(rest, 1, ""),
            icon: argument(rest, 2, "info"),
        },
    },
    Entry { names: &["--help", "-h", "help"], help: Some("Show this help"), request: |_| Request::Help },
    Entry { names: &["--version", "-V"], help: Some("Show the version"), request: |_| Request::Version },
    Entry { names: &["--notify-save"], help: None, request: |_| toast("INSTANT REPLAY", "Saved to Videos", "replay") },
    Entry { names: &["--notify-start"], help: None, request: |_| toast("RECORDING", "Recording started", "record") },
    Entry { names: &["--notify-stop"], help: None, request: |_| toast("RECORDING", "Recording saved", "save") },
];

/// What was asked for. `invoked_as` is the program's name without folder or
/// extension; `args` is what follows it.
pub fn parse(invoked_as: &str, args: &[String]) -> Result<Request, String> {
    if invoked_as == "scythe-daemon" {
        return Ok(Request::Daemon);
    }
    let Some(name) = args.first() else {
        return Ok(Request::ToggleOverlay);
    };
    let entry = ENTRIES.iter().find(|entry| entry.names.contains(&name.as_str())).ok_or_else(|| format!("unknown argument '{}'", name))?;
    match (entry.request)(&args[1..]) {
        Request::SaveReplayLast(0) => Err(format!("{} needs a number of seconds, as in 'scythe {} 30'", name, name)),
        request => Ok(request),
    }
}

pub fn help() -> String {
    let mut text = format!(
        "scythe {}: GPU screen recorder with instant replay and an in-game overlay\n\nUsage: scythe [command]\n\n",
        crate::updater::CURRENT_VERSION
    );
    for entry in ENTRIES {
        if let Some(help) = entry.help {
            text.push_str(&format!("  {:<15} {}\n", entry.names[0], help));
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_one(arg: &str) -> Result<Request, String> {
        parse("scythe", &[arg.to_string()])
    }

    #[test]
    fn test_no_name_means_two_things() {
        let mut seen = std::collections::HashSet::new();
        for name in ENTRIES.iter().flat_map(|entry| entry.names) {
            assert!(seen.insert(name), "{} is listed twice", name);
        }
    }

    /// Hyprland and the hotkey loop start Scythe with these.
    #[test]
    fn test_every_hotkey_command_is_understood() {
        for action in HotkeyAction::ALL {
            let expected = if action == HotkeyAction::Menu { Request::ToggleOverlay } else { Request::Act(action) };
            assert_eq!(parse_one(action.command()), Ok(expected));
        }
    }

    #[test]
    fn test_the_daemon_is_chosen_by_name_or_command() {
        assert_eq!(parse("scythe-daemon", &[]), Ok(Request::Daemon));
        assert_eq!(parse("scythe", &["daemon".into(), "--mock".into()]), Ok(Request::Daemon));
        assert_eq!(parse("scythe-ui", &[]), Ok(Request::ToggleOverlay));
        assert_eq!(parse("scythe", &[]), Ok(Request::ToggleOverlay));
    }

    #[test]
    fn test_toast_arguments_have_defaults() {
        let args = ["--toast", "TITLE"].map(String::from);
        assert_eq!(parse("scythe", &args), Ok(Request::Toast { title: "TITLE".into(), subtitle: "".into(), icon: "info".into() }));
    }

    #[test]
    fn test_save_last_needs_a_number() {
        let parse = |args: &[&str]| parse("scythe", &args.iter().map(|arg| arg.to_string()).collect::<Vec<_>>());
        assert_eq!(parse(&["--save-last", "30"]), Ok(Request::SaveReplayLast(30)));
        for wrong in [&["--save-last"][..], &["--save-last", "0"], &["--save-last", "-5"], &["--save-last", "soon"]] {
            assert!(parse(wrong).unwrap_err().contains("--save-last 30"));
        }
    }

    #[test]
    fn test_unknown_arguments_are_refused_by_name() {
        assert!(parse_one("--recrod").unwrap_err().contains("--recrod"));
    }

    #[test]
    fn test_help_lists_the_commands() {
        let help = help();
        for name in ["--save", "--screenshot", "--mute-mic", "--status", "daemon", "--version"] {
            assert!(help.contains(name), "{} is missing from the help", name);
        }
    }
}
