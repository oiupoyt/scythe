<div align="center">

<img src="assets/logo/scythe.svg" width="112" alt="Scythe logo">

# Scythe

**GPU screen recorder and instant replay for Linux and Windows.**<br>
ShadowPlay for people who don't own a green GPU.

[![Release](https://img.shields.io/github/v/release/oiupoyt/scythe?style=for-the-badge&label=release&labelColor=14171c&color=76b900)](https://github.com/oiupoyt/scythe/releases/latest)
[![Downloads](https://img.shields.io/github/downloads/oiupoyt/scythe/total?style=for-the-badge&label=downloads&labelColor=14171c&color=76b900)](https://github.com/oiupoyt/scythe/releases)
[![Stars](https://img.shields.io/github/stars/oiupoyt/scythe?style=for-the-badge&label=stars&labelColor=14171c&color=76b900)](https://github.com/oiupoyt/scythe/stargazers)
[![Views](https://hits.sh/github.com/oiupoyt/scythe.svg?style=for-the-badge&label=views&labelColor=14171c&color=76b900)](https://hits.sh/github.com/oiupoyt/scythe/)

[![Build](https://img.shields.io/github/actions/workflow/status/oiupoyt/scythe/ci.yml?branch=main&style=for-the-badge&label=build&labelColor=14171c)](https://github.com/oiupoyt/scythe/actions/workflows/ci.yml)
[![Issues](https://img.shields.io/github/issues/oiupoyt/scythe?style=for-the-badge&label=issues&labelColor=14171c&color=3a4048)](https://github.com/oiupoyt/scythe/issues)
[![Last commit](https://img.shields.io/github/last-commit/oiupoyt/scythe?style=for-the-badge&label=last%20commit&labelColor=14171c&color=3a4048)](https://github.com/oiupoyt/scythe/commits/main)
[![License](https://img.shields.io/badge/license-GPL--3.0-3a4048?style=for-the-badge&labelColor=14171c)](LICENSE)

### Download

[![Windows installer](https://img.shields.io/badge/Windows-installer-76b900?style=for-the-badge&labelColor=14171c)](https://github.com/oiupoyt/scythe/releases/latest/download/scythe-setup.exe)
[![Windows portable](https://img.shields.io/badge/Windows-portable-76b900?style=for-the-badge&labelColor=14171c)](https://github.com/oiupoyt/scythe/releases/latest/download/scythe.exe)
[![Linux AppImage](https://img.shields.io/badge/Linux-AppImage-76b900?style=for-the-badge&logo=linux&logoColor=white&labelColor=14171c)](https://github.com/oiupoyt/scythe/releases/latest/download/scythe-x86_64.AppImage)
[![Linux packages](https://img.shields.io/badge/Linux-deb%20%2F%20rpm%20%2F%20tar.gz-76b900?style=for-the-badge&logo=linux&logoColor=white&labelColor=14171c)](https://github.com/oiupoyt/scythe/releases/latest)

</div>

Scythe records your screen with the GPU's own video encoder and keeps the last few minutes in memory, so one hotkey saves what just happened. It is one binary: a background recorder, a command line, and an overlay you open over whatever is on screen.

It is a work in progress. Releases are 0.2.x, and the [checklist](TODO_CHECKLIST.md) lists what is known to be broken.

## What it does

- **Instant replay.** Keeps the last 5 seconds to 30 minutes in RAM and writes an MP4 when you press the save hotkey. Nothing touches the disk until then.
- **Recording.** MP4 with H.264, HEVC or AV1 video and Opus or AAC audio, at 20 to 144 fps. Can be paused, and survives a crash.
- **Audio.** System sound, microphone, or both mixed, each with its own volume. Or several named tracks, which can also hold single applications (Linux with PipeWire).
- **Overlay.** Opens with `Alt+Z`: replay, record and stream controls, a clip gallery with trimming, screenshots, and settings.
- **Livestreaming.** RTMP to Twitch, YouTube, Kick or a custom server.
- **Hotkeys on every desktop.** Hyprland, Sway and X11 need no setup; KDE and GNOME 48 ask you once. No config file of yours is edited, and nothing runs as root. [How it works](docs/hotkeys.md)
- **Laptops.** Can pause the replay buffer on battery and resume on AC.
- **Updates.** The in-app updater checks every download against the release's `SHA256SUMS`.

| | Capture | Encoders |
|---|---|---|
| **Linux, Wayland** | xdg-desktop-portal and PipeWire | VA-API (Intel, AMD) |
| **Linux, X11** | XCB shared memory | VA-API (Intel, AMD) |
| **Windows** | DXGI Desktop Duplication | NVENC, AMF, Quick Sync, or x264 / x265 / SVT-AV1 on the CPU |

Linux has no CPU fallback: without a working VA-API encoder the recorder does not start.

## Shortcuts

Every shortcut can be changed in Settings. Each has a command you can bind yourself.

| Action | Default | Command |
|---|---|---|
| Open or close the overlay | `Alt+Z` | `scythe --menu` |
| Save instant replay | `Ctrl+Shift+R` | `scythe --save` |
| Start or stop recording | `Ctrl+Shift+F9` | `scythe --record` |
| Pause or resume recording | `Ctrl+Shift+F8` | `scythe --pause` |
| Screenshot | `Ctrl+Shift+S` | `scythe --screenshot` |
| Show or hide the cursor in recordings | `Ctrl+Shift+F10` | `scythe --cursor` |
| Mute or unmute the microphone | `Ctrl+Shift+M` | `scythe --mute-mic` |
| Mute or unmute system audio | `Ctrl+Shift+N` | `scythe --mute-sys` |
| Pause or resume the recording | `Ctrl+Shift+F8` | `scythe --pause` |
| Turn the replay on or off | none | `scythe --replay` |
| Save the last minute | none | `scythe --save-1min` |
| Save the last 10 minutes | none | `scythe --save-10min` |
| Start or stop the livestream | none | `scythe --stream` |

## Install

### Windows

- **Installer:** `scythe-setup.exe` adds Start Menu and Desktop shortcuts.
- **Portable:** `scythe.exe` unpacks itself to `%LOCALAPPDATA%\scythe` and starts.
- **Zip:** `scythe-windows-x86_64.zip`, with the FFmpeg DLLs next to the executable.

### Linux

All packages are on the [releases page](https://github.com/oiupoyt/scythe/releases/latest), and mirrored on [Forgejo](https://git.oiupoyt.space/oiupoyt/scythe/releases).

They run on any distribution with glibc 2.35 or newer: Ubuntu 22.04, Debian 12, Fedora 36 and later, Arch. FFmpeg is inside.

- **Debian / Ubuntu:** `scythe_*_amd64.deb`
- **Fedora / openSUSE:** `scythe-*.x86_64.rpm`
- **AppImage:** `scythe-x86_64.AppImage`
- **Tarball:** `scythe-linux-x86_64.tar.gz`. Unpack it and run `install.sh` in it, or start `scythe` where it is.
- **Arch:** not on the AUR yet. The PKGBUILD is in the repository:

  ```bash
  git clone https://github.com/oiupoyt/scythe.git
  cd scythe/packaging/aur
  makepkg -si
  ```

To record a Wayland desktop you need PipeWire and the portal for it: `xdg-desktop-portal-hyprland`, `-wlr` (Sway), `-kde` or `-gnome`. The first recording asks what to share, and Scythe remembers it. (Sway's portal only does so with `XDPW_PERSIST_MODE=permanent` in its environment.)

Video is encoded on the GPU: with VAAPI on AMD and Intel (`libva-mesa-driver` or `intel-media-driver`), and with NVENC on NVIDIA. Without either the CPU does it, which costs a lot of processor time.

If nothing is recorded, `scythe --status` says why. To start the recorder at login, turn it on in Settings.

For system sound Scythe uses `parec` (`pulseaudio-utils`, or `libpulse` on Arch), and for screenshots on Sway and Hyprland `grim`. Nothing else has to be installed: without Wayland, PipeWire or GPU libraries it still records X11.

### From source

You need Rust 1.85 or newer, `clang`, `pkg-config`, and the development packages for FFmpeg 6 or newer, PipeWire, XCB (with the SHM and XFixes extensions) and ALSA.

```bash
git clone https://github.com/oiupoyt/scythe.git
cd scythe
bash install.sh
```

`install.sh` builds the release binary and installs it to `~/.local/bin`, with a menu entry and a systemd user service that you can turn on.

## Command line

```bash
scythe                  # open the overlay
scythe --status         # show what the recorder is doing
scythe --save           # save the instant replay
scythe --save-last 30   # save only its last 30 seconds
scythe --record         # start or stop a recording
scythe --pause          # pause or resume it
scythe --stream         # start or stop the livestream
scythe --screenshot     # take a screenshot
scythe --reload         # re-read the config
scythe --quit           # stop the background recorder
scythe --help           # everything else
```

## Configuration

Settings live in `~/.config/scythe/config.json` on Linux and `%APPDATA%\scythe\config.json` on Windows. The overlay writes this file; you can edit it too, then run `scythe --reload`.

```json
{
  "fps": 60,
  "record_bitrate_kbps": 20000,
  "replay_enabled": true,
  "replay_duration_sec": 60,
  "replay_bitrate_kbps": 18000,
  "video_codec": "h264",
  "audio_mode": "system",
  "audio_codec": "opus",
  "mic_volume": 0.6,
  "system_volume": 1.0,
  "show_cursor": true,
  "output_directory": "~/Videos",
  "menu_hotkey": "Alt+Z",
  "save_hotkey": "Ctrl+Shift+R",
  "record_hotkey": "Ctrl+Shift+F9"
}
```

`audio_mode` makes one sound track. For more, list them:

```json
"audio_tracks": [
  { "name": "Game", "sources": [{ "App": "Minecraft" }] },
  { "name": "Voice", "sources": ["Microphone", { "App": "Discord" }] },
  { "name": "Everything", "sources": ["System"] }
]
```

A source is `"System"`, `"Microphone"`, `{ "App": "name" }` or `{ "Device": "name" }`, and `scythe --list-audio` lists the names. Livestreams get the first track.

## License

GPL-3.0-only. See [LICENSE](LICENSE), and [NOTICE.md](NOTICE.md) for the third-party pictograms, fonts and notification helper Scythe ships with.
