# New overlay, and the features it needs

The overlay is deleted and written again. The recorder gets the features GPU
Screen Recorder has and Scythe lacks. Linux first, on every desktop; Windows
follows once Linux is done. Until then `main` keeps the old overlay.

What the user said about the old one: poorly built from the start, wonky,
clunky and cluttered. The new one has to be fast, plain and complete.

## 1. Overlay

**Process.** `scythe overlay` stays loaded and hidden. The daemon starts it.
It listens on `$XDG_RUNTIME_DIR/scythe-overlay.sock`; `scythe --menu` only
sends it a message. It shows the notifications too. If it is not running,
`--menu` and notifications start it.

**Surface.** One trait, two implementations:

| Session | Surface |
|---|---|
| Wayland with `zwlr_layer_shell_v1` (Hyprland, Sway, KDE, niri, river) | layer surface, overlay layer, exclusive keyboard |
| X11 | override-redirect window with pointer and keyboard grab |
| Wayland without layer shell (GNOME) | the X11 surface through XWayland; a normal fullscreen window if a Wayland window has the focus, because XWayland cannot grab input then |

Chosen by what the compositor offers, not by its name. No compositor rules.

**Later, on GNOME:** an xdg-shell fullscreen window instead of the XWayland
one, for when a Wayland window has the focus. It would be sharp with
fractional scaling, open on the monitor the pointer is really on (XWayland
only knows where it was over an X11 window), and not keep GNOME's on-demand
Xwayland running: today the overlay holds an X connection from the start. It
costs a second EGL display, and the focus is only certain with an activation
token handed from `--menu` to the overlay. The XWayland window stays for X11
games, which keep their focus under the grab.

**X11 results of 26 December that are void:** everything reported that day as
"XWayland under KWin" ran on the user's live Hyprland Xwayland, which a test
helper took for the headless session's display. That is the X11 bench in both
modes, the fullscreen fallback, the check that a game below is not minimised,
the first round's notification and HiDPI checks, and the second round's
XWayland input checks. What ran on the nested rootful Xwayland stands. All of
it is redone on private servers, each checked by the pid in its lock file, by
`tests/overlay_x11.sh`.

**Speed targets**, measured on the maintainer's laptop (Vega APU, 1080p60):

- from the hotkey message to the first frame: under 50 ms
- hidden: no wakeups, 0% CPU, no surface, under 60 MB resident
- shown and still: no redraws. The recorder is asked for its state five times a
  second meanwhile, which costs no measurable CPU time

**First screen**, as in classic ShadowPlay: the desktop dimmed, a slim bar on
top, and three large buttons in the middle of the upper half: Instant Replay,
Record, Livestream. Each shows its state, and opens its actions below it. Small
buttons beside them: screenshot, clips, settings.

**Pages** cover the screen's middle, one at a time, Escape goes back.

- Each of the three buttons has a settings page of its own, holding only what
  belongs to it, and one page holds what they share.
- Every control does something and says what it did.
- Mouse, keyboard and controller reach everything. Focus is always visible.

## 2. Names everyone builds against

`Command` (src/ipc.rs), all answered with `Reply`:

| Command | Does |
|---|---|
| `PauseRecording`, `ResumeRecording`, `TogglePause` | an error if nothing is recorded |
| `SaveReplayLast(u32)` | saves the last n seconds; `SaveReplay` saves everything |
| `SetReplay(bool)` | turns replay on or off and writes the setting |

`DaemonStatus`, all `#[serde(default)]`:

| Field | Meaning |
|---|---|
| `is_paused: bool` | the recording is paused; its duration stands still |
| `replay_buffered_sec: u32` | how much a save would hold now |
| `capturing: String` | what is captured, for people: "eDP-1", "Firefox", "Region 800x600" |
| `problem: Option<String>` | why the recorder cannot record. The daemon stays up and says so |

`ScytheConfig`, all with defaults that keep today's behaviour:

| Setting | Values |
|---|---|
| `capture_target: String` | `screen`, `window`, `region` |
| `capture_screen: String` | output name, empty for the one in use |
| `capture_region: Option<[i32; 4]>` | x, y, width, height in pixels of the desktop |
| `audio_tracks: Vec<AudioTrack>` | empty means one track made by `audio_mode` |
| `replay_toggle_hotkey`, `save_1min_hotkey`, `save_10min_hotkey`, `stream_hotkey` | empty by default |
| `controller_enabled: bool` | off by default |

    pub struct AudioTrack { pub name: String, pub sources: Vec<AudioSource> }
    pub enum AudioSource { System, Microphone, App(String), Device(String) }

`HotkeyAction` gets `ToggleReplay`, `SaveLastMinute`, `SaveLastTenMinutes` and
`ToggleStream`. `PauseRecord` really pauses from now on; the second recording
key it used to be goes away.

## 3. Who owns what

| Branch | Owner | Files |
|---|---|---|
| `core/launch` | core-launch | session detection, encoder choice, restore token, `problem`, packaging |
| `core/recording` | recording | pause, `SaveReplayLast`, `SetReplay`, audio tracks; `daemon/`, `capture/audio/`, `muxer.rs`, `encoder/audio.rs` |
| `core/targets` | targets | screen, window and region; `capture/wayland*.rs`, `capture/x11.rs`, cropping |
| `core/hotkeys` | hotkeys | global hotkeys on every desktop, controller; `hotkey*.rs`, `hyprland_binds.rs` |
| `ui/fresh` | lead | `overlay/`, everything the user sees |

Each owner adds the names above that belong to them. In shared files
(`ipc.rs`, `config.rs`, `cli.rs`, `client.rs`, `daemon/recorder.rs`) keep edits
small and additive. The lead merges, in the order of the table.
