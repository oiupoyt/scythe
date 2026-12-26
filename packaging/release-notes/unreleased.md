### Changed
- New Settings window: seven short pages with one row per setting, larger, and scaled with the screen. Each setting is in one place now. The size and frame rate of streams are on the Video page, and the "Take Screenshot" button is on the first screen only.
- The overlay's colours are consistent and easier to read. The clips and update windows match.
- Buttons and switches show which one has the keyboard.
- Settings apply together when you leave them, by Done, Back, Escape or the close button. "Reset to defaults" covers every setting, hotkeys and accent included, and nothing is written if nothing changed.
- `scythe --status` says when the recorder is not running, instead of starting it.
- An empty hotkey in the config file is left unbound.
- The pause hotkey (Ctrl+Shift+F8 unless you changed it) and `scythe --pause` really pause now. They used to be a second way to start and stop recording.
- Stopping a recording takes no time however long it is. (With FFmpeg 8.1 or later. The AppImage has an older one and still has to go over the file once.)

- `--pause` pauses and resumes the recording. It used to start and stop one, like `--record`.
- On Hyprland, a key your own config uses for something else is left alone and reported. Scythe used to take it over.

- The Linux packages run on any distribution with glibc 2.35 or newer. FFmpeg is inside the program.
- `install.sh` no longer starts the recorder at login by itself, and works from the unpacked tarball too.

### Added
- Recording on NVIDIA cards with NVENC, and on the CPU where no GPU can encode.
- The recorder says why it cannot record, in `scythe --status` and in the answer to every command, and tries again when that may have changed.
- Scythe remembers which screen you shared. The dialog no longer comes back at every start.
- Packages bring a systemd user service. "Start on login" works from the tarball and the AppImage too.
- Hotkeys on KDE, GNOME 48 and later, Sway and X11, whenever the recorder runs. KDE and GNOME ask you once. Elsewhere on Wayland they work over X11 programs, as most games are. See `docs/hotkeys.md`.
- Hotkeys and commands to turn the replay on or off (`--replay`), and to save the last minute (`--save-1min`) or 10 minutes (`--save-10min`). The livestream can have a hotkey too.
- Controllers: hold Home to open the overlay, or press it with the D-pad to save the replay, take a screenshot or record. Off by default; set `controller_enabled` to true.
- `scythe --version`, and a help text that lists every command.
- Recordings can be paused and resumed. The file has no gap, and replay and livestream go on meanwhile.
- `scythe --save-last <seconds>` saves only the end of the replay.
- Several sound tracks in one file, each with its own name and mix of system sound, microphones, devices and single applications. An application is recorded from the moment it plays something, also if it is started later. This needs PipeWire. Until Settings has a page for it, tracks are set in the config file, and `scythe --list-audio` lists the names to use:
  `"audio_tracks": [{"name": "Game", "sources": [{"App": "Minecraft"}]}, {"name": "Voice", "sources": ["Microphone", {"App": "Discord"}]}]`
- A recording survives a crash of Scythe, up to about its last second. If the computer itself goes down, more of the end can be missing. It is repaired at the next start, with a notification.

### Fixed
- The tarball, and updates from inside Scythe, only started on Ubuntu 24.04. An update that does not start is now refused, and the old version stays.
- The AppImage could not use the GPU outside Debian and Ubuntu.
- On Sway, and any compositor started from a console, recordings were black.
- Intel Arc and Core Ultra GPUs could not record with the default settings.
- Laptops with an NVIDIA card in front of an Intel or AMD GPU could not record.
- The recorder ended when the desktop or its portal was not up yet at login, or the share dialog was cancelled.
- Red and blue were swapped, or nothing was recorded, where the desktop shares its screen in another pixel format.
- Screenshots on GNOME and KDE. On X11 they no longer need ImageMagick.
- Logging out while the share dialog was open took a minute.
- `scythe --quit` ended the recorder for two seconds only when it ran as a service.
- Recording works without `XDG_RUNTIME_DIR` and systemd.
- Recordings and livestreams started with their sound a few frames ahead of the picture.
- Sound that was not ready when Scythe started at login stayed off.
- Replays saved after a recording had their sound seconds early.
- Changing a hotkey could leave the old one bound, or the new one unbound.
- Kick was saved as a custom service and Custom RTMP as Twitch.
- The Livestream tab cut the recording bitrate to 25 Mbps.
- A hotkey that toggles the cursor or the audio source was undone by the overlay when it was open at the time.
- Trimming or selecting a clip froze the overlay.
- A screenshot was deleted, and reported as saved, when resizing it failed.
- Notifications in their own window were cut off at the right and bottom.
- The menu key could close another program that had been given the process id of an overlay that had crashed.
- A config file with a mistake in it is no longer written over.
- Clicking Back in the overlay went back and closed it at the same time.
- Pressing the menu key while Settings is open keeps your changes.
- Recording keeps working after the screen resolution changes.
- Sound comes back by itself after the sound server restarts.
- A replay that is still being written is finished before Scythe restarts or quits.
- "Restart now" after an update really starts the new version, and a failed update says why.
- On Windows, the installer no longer ends itself during an update from inside Scythe.
- "Saved" and "Recording started" are only said once they are true. If saving fails, the notification says why.
- Changing a setting that has nothing to do with sound no longer leaves a gap in a running recording.
- Stopping a livestream and starting another one right away could end the new one.
- A Windows update that fails halfway puts the old version back. Updates on Linux are unpacked where other users cannot reach them.

### Removed
- The old `vrec` names are gone: the `vrec`, `vrec-ui` and `vrec-daemon` commands, the `vrec.desktop` entry, and the fallbacks to `vrec.sock`, `vrec-ipc.port` and `~/.config/vrec`. Use `scythe`, `scythe-ui` and `scythe-daemon`. If your settings still live only in `~/.config/vrec/config.json`, copy that file to `~/.config/scythe/config.json` before updating, or Scythe starts with default settings. Keybinds or scripts that call a `vrec` command need to call `scythe` instead. Links made by older versions of `install.sh` or the updater are not removed for you; delete them with `rm -f ~/.local/bin/vrec ~/.local/bin/vrec-ui ~/.local/bin/vrec-daemon ~/.local/share/applications/vrec.desktop`. Left in place, `vrec-daemon` now opens the overlay instead of starting the daemon.
