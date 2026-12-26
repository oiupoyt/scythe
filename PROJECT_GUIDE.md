# Scythe: Comprehensive Project & Architecture Guide

This document is the definitive technical reference for developers and AI agents working on the Scythe codebase. It outlines the project's design philosophy, unified binary architecture, hardware encoding pathways, audio subsystem, power management, HUD overlay, and development standards.

---

## 1. Project Overview & Current Status

**Current Version:** `v0.2.24`  
**License:** GPL-3.0-only (see `NOTICE.md` for third-party assets)  

### Repository Topology

| Remote | URL | Role | Status |
|---|---|---|---|
| `forgejo` | `https://git.oiupoyt.space/oiupoyt/scythe.git` | Self-hosted primary; source of truth, release assets | Active |
| `origin` | `https://oiupoyt@github.com/oiupoyt/scythe.git` | **GitHub primary** (the `oiupoyt` account) | Active |
| `spearzificial` | `https://spearzificial@github.com/spearzificial/scythe.git` | GitHub mirror under the `spearzificial` account | Active |
| `gitlab` | `https://gitlab.com/oiupoyt.cat/scythe.git` | Optional mirror | Optional / stale |

**GitHub account policy:** two GitHub accounts are authenticated in the credential store, `oiupoyt` and `spearzificial`, and both have a repository for this project. `origin` is the `oiupoyt` repository; `spearzificial` is the mirror. Always name the account in the remote URL (`https://oiupoyt@github.com/...`, `https://spearzificial@github.com/...`) so Git selects the matching stored credential instead of guessing between them.

The two GitHub repositories started as separate histories. They diverged once, on the commit that added the LICENSE files, which was authored independently on both sides with byte-identical content. They are now joined by a merge commit, so a push to either one is a fast-forward from the other.

### Dual-Push Rule

Every push must reach every active remote:

```bash
git push origin main
git push forgejo main
git push spearzificial main
```


Scythe is a cross-platform, ultra-low-overhead desktop screen recorder, instant replay buffer, and livestreamer written in Rust. It delivers functionality comparable to NVIDIA ShadowPlay and GPU Screen Recorder with minimal CPU and GPU overhead.

### Core Capabilities:
1. **Unified Multicall Binary Architecture**: UI overlay, CLI client, and headless daemon engine are consolidated into a single executable ([`src/main.rs`](file:///home/oiupoyt/my%20stuff%20yea/projects/scythe/src/main.rs)) with subcommands (`scythe daemon`, `scythe record`, `scythe save`, etc.) and backward-compatible symlinks (`scythe-daemon`, `scythe-ui`).
2. **Zero-Copy Hardware Video Encoding**:
   - **Linux**: FFmpeg VA-API (`h264_vaapi`, `hevc_vaapi`, `av1_vaapi`) for Intel and AMD GPUs, NVENC for NVIDIA, and x264 on the CPU where neither works.
   - **Windows**: Native NVENC, AMD AMF, Intel QuickSync (QSV), and multithreaded software fallbacks via DirectX Graphics Infrastructure (DXGI) desktop duplication.
3. **High-Fidelity Audio Engine**:
   - Multi-source routing: System Audio, Microphone, Both, or Muted.
   - Dual codec support: Native Opus (`AV_CODEC_ID_OPUS`, 48 kHz stereo, 160 kbps, `AV_SAMPLE_FMT_FLT`) as recommended default, with native AAC (`AV_CODEC_ID_AAC`, 48 kHz stereo, 192 kbps, `AV_SAMPLE_FMT_FLTP`) as universal fallback.
   - Interactive sound verification suite with live dB / percentage VU meters and test tone playback.
4. **Lock-Free Circular RAM Replay Buffer**:
   - Continuous lock-free packet ring buffer in system RAM (configurable from 5 seconds to 30 minutes).
   - Keyframe-aware draining ensures saved MP4 clips begin cleanly on IDR boundaries with zero decoder corruption.
5. **Smart Power Management**:
   - AC power connectivity monitoring via Linux `/sys/class/power_supply` and Windows Win32 `GetSystemPowerStatus`.
   - Dedicated 1-second background power poller thread.
   - "Power-only" replay mode automatically drains and pauses the replay buffer on battery power to conserve battery life, and seamlessly resumes with keyframe forced resync upon AC connection.
6. **KAT Square Minimalist Interface**:
   - Strictly conforms to `DESIGN.md` guidelines: `border-radius: 0 !important;` across all windows, inputs, buttons, and badges.
   - Obsidian dark palette (`#0b0b0b` / `#111111`) with hairline `#222222` framing and restrained functional accents.
   - Borderless, shadowless terminal-style notification toasts.
   - Monospace typography option with integrated `Adwaita Mono` font.
7. **Screenshot Resolution Presets**:
   - Intuitive presets: `Native (Source)`, `1080p (FHD)`, `1440p (QHD)`, `2160p (4K UHD)`, `720p (HD)` with hardware-accelerated Lanczos scaling via FFmpeg.
8. **In-App Auto-Updater**:
   - Synchronizes against Forgejo releases API (`https://git.oiupoyt.space/api/v1/repos/oiupoyt/scythe/releases/latest`) with automated binary replacement.

---

## 2. High-Level Architecture & Process Model

Scythe uses a unified multicall binary dispatch model:

```
                         +-----------------------------------+
                         |           scythe binary           |
                         +-----------------+-----------------+
                                           |
               Inspects argv[0] and first CLI argument
                                           |
         +---------------------------------+---------------------------------+
         |                                                                   |
         v                                                                   v
   "scythe daemon"                                                   "scythe [command]"
  or argv[0] == "scythe-daemon"                                     or argv[0] == "scythe-ui"
         |                                                                   |
+--------v-------------------------+                               +---------v-----------------------+
|    Headless Daemon Engine        |                               |      Client CLI & Overlay       |
|      (src/daemon/)               | <--- Unix Domain Socket / --- |          (src/overlay/)         |
| - Screen Capture (PipeWire/DXGI) |      Local TCP IPC Loop       | - egui HUD Overlay (Alt+Z)      |
| - Hardware Video Encoder         |                               | - Audio Diagnostics & VU Meters |
| - Native Opus/AAC Audio Encoder  |                               | - Clip Trimmer & Gallery        |
| - Lock-Free Circular Ring Buffer |                               | - Terminal Notification Toasts  |
| - AC Power Watcher Thread        |                               | - Global Hotkey Listener Pump   |
| - MP4 Muxer & RTMP Streamer      |                               +---------------------------------+
+----------------------------------+
```

### Multicall Dispatching:
- **Daemon Mode**: Invoked when `args[1] == "daemon"`, `args[1] == "--mock"`, or when executed via the symlink `scythe-daemon`. Runs the headless capture and recording engine ([`src/daemon/`](src/daemon/)).
- **Dispatch uses argv[0], not `current_exe()`**: `current_exe()` reads `/proc/self/exe`, which resolves symlinks to the real file. Every installed alias would therefore report `scythe` and dispatch to the client, so `scythe-daemon` would open the HUD instead of starting the engine. `invoked_stem()` reads argv[0] and falls back to `current_exe()` only when argv[0] has no usable stem.
- **Client / UI Mode**: Invoked when executed as `scythe`, `scythe-ui`, or with client arguments (`save`, `record`, `screenshot`, `status`, `menu`, etc.). Runs [`src/main.rs`](file:///home/oiupoyt/my%20stuff%20yea/projects/scythe/src/main.rs) and launches [`src/overlay/`](src/overlay/).

---

## 3. Inter-Process Communication (IPC)

The protocol is implemented in [`src/ipc.rs`](file:///home/oiupoyt/my%20stuff%20yea/projects/scythe/src/ipc.rs).

### Transport Layer:
- **Linux**: Unix Domain Socket at `$XDG_RUNTIME_DIR/scythe.sock`.
- **Windows**: Local TCP socket on `127.0.0.1` binding to candidate ports `42069`–`42072` and persisting the active port in `%TEMP%\scythe-ipc.port`.

### Replies:
- Every command is answered with `Ok` or the reason it failed (`Reply`), once it has been carried out: a start when the file is open, a stop or save when the file is finished. `GetStatus` is answered with `DaemonStatus`.
- Old daemons close the connection without an answer. The client then asks for the status: a daemon that is still there took the command.
- A daemon that is restarting turns commands away. One that is still starting makes them wait for up to 10 s.
- A daemon that cannot record stays up. `DaemonStatus.problem` says why, and commands fail with the same text. See "Starting" in section 4.

### Message Payload:
Packets are framed with a 4-byte little-endian length prefix followed by JSON-serialized structs:
- **Command (`Command`)**:
  - `SaveReplay`: Drains the circular buffer and muxes an MP4 replay.
  - `StartRecording` / `StopRecording` / `ToggleRecording`: Controls manual recording.
  - `StartStreaming` / `StopStreaming` / `ToggleStreaming`: Controls RTMP broadcasting.
  - `CycleAudioMode`: Cycles through System -> Mic -> Both -> Muted.
  - `ToggleCursor`: Inverts cursor visibility state and triggers capture synchronization.
  - `ShowOverlay`: Opens the HUD overlay via the daemon if it is not already running (`scythe --show-overlay`). Distinct from `--menu`, which toggles an already-open overlay closed.
  - `ReloadConfig`: Live-reloads configuration changes without restarting the daemon unless video parameters change.
  - `PowerStateChanged(bool)`: Internal notification dispatched by the power poller when AC state transitions.
  - `GetStatus`: Requests the current `DaemonStatus`.
  - `StopDaemon`: Triggers clean daemon shutdown.
- **DaemonStatus (`DaemonStatus`)**:
  - `is_recording`: bool
  - `recording_duration_sec`: u64
  - `is_replay_active`: bool
  - `audio_muted`: bool
  - `audio_mode`: String ("system", "mic", "both", "muted")
  - `show_cursor`: bool
  - `mic_volume` / `system_volume`: f32
  - `mic_level_peak` / `system_level_peak`: f32 (0.0 to 1.0 real-time peak values)
  - `is_streaming`: bool
  - `streaming_duration_sec`: u64

---

## 4. Video Capture Subsystem

Capture sources implement the [`FrameSource`](file:///home/oiupoyt/my%20stuff%20yea/projects/scythe/src/capture/mod.rs#L21) trait located in [`src/capture/mod.rs`](file:///home/oiupoyt/my%20stuff%20yea/projects/scythe/src/capture/mod.rs).

### Frame Representation:
```rust
pub enum Frame {
    /// A buffer on the GPU, from PipeWire (Linux only).
    DmaBuf(DmaBuf),
    /// Pixels in memory.
    Raw { width: u32, height: u32, stride: u32, data: Arc<Vec<u8>> },
}
```
Pixels are BGRA. `DmaBuf` owns a duplicate of PipeWire's file descriptor, so the buffer cannot disappear before it is encoded.

### Starting (`src/daemon/mod.rs`, `src/daemon/capture.rs`, `src/session.rs`):
- The display decides what the session is, not `XDG_SESSION_TYPE`: that is `tty` for a compositor started from a console.
- A daemon without a session waits for one. It then runs itself again in the same process with that session's environment, taken from systemd or from the sockets in `$XDG_RUNTIME_DIR`. When a session ends it goes back to waiting.
- What does not open is a `Failure` with a `Retry`: `Soon` for a desktop or portal that is not up yet, `WhenAsked` for a share dialog that was cancelled (only starting a recording or stream opens it again), `WhenChanged` for the encoder.
- `tests/launch.sh` starts the daemon in every such state with a private D-Bus and a fake portal. `tests/desktop.sh` logs in and out of X11 and Sway with the systemd unit. Both run in CI.

### Platform Implementations:
1. **Wayland ([`src/capture/wayland.rs`](file:///home/oiupoyt/my%20stuff%20yea/projects/scythe/src/capture/wayland.rs) & [`src/capture/wayland_stream.rs`](file:///home/oiupoyt/my%20stuff%20yea/projects/scythe/src/capture/wayland_stream.rs))**:
   - Uses `xdg-desktop-portal` and PipeWire screencast stream.
   - Takes shared memory or DMA-BUF, whichever the portal sends. Portals send shared memory, because no modifiers are asked for. `to_bgrx` converts every other pixel format that is asked for.
   - The user's choice is kept: the portal's restore token is in `~/.local/state/scythe/screen-share.json` and changes at every start. Sway's portal gives none unless `XDPW_PERSIST_MODE=permanent` is set for it.
   - A share that the user stopped on GNOME or KDE is not opened again until they start a recording.
   - Opens the screencast again when it ends, waiting longer after every try until a frame arrives.
2. **X11 ([`src/capture/x11.rs`](file:///home/oiupoyt/my%20stuff%20yea/projects/scythe/src/capture/x11.rs))**:
   - Uses MIT-SHM (`xcb::shm`) for direct shared-memory frame transfer from the X server.
   - One screen through RandR, not the whole root; a region is read from the root directly. Follows mode changes.
   - A window through XComposite, so it shows while covered; it follows moves, picks up a new size once the resize has settled for 150 ms, and says when it closes.
   - Frames at the configured rate. The cursor is drawn from XFixes when `show_cursor` is on.
3. **Windows ([`src/capture/windows.rs`](file:///home/oiupoyt/my%20stuff%20yea/projects/scythe/src/capture/windows.rs))**:
   - Uses the DirectX Graphics Infrastructure (DXGI) Desktop Duplication API (`IDXGIOutputDuplication`).
   - Iterates through all display adapters and outputs to probe and select the active desktop.
   - Uses a single Direct3D 11 staging texture (`D3D11_USAGE_STAGING`) with `D3D11_CPU_ACCESS_READ` for low-latency GPU readback.
   - Tightly packs rows into BGRA format if GPU pitch padding is detected.
   - Ensures fallback / idle frames generate opaque black (`[0, 0, 0, 255]`) to prevent uninitialized green chroma artifacts.
4. **Mock Capture ([`src/capture/mock.rs`](file:///home/oiupoyt/my%20stuff%20yea/projects/scythe/src/capture/mock.rs))**:
   - Generates simulated 1080p frames for headless unit tests and CI runners where no display server is attached.
   - Follows `capture_target`: a region is cropped as on Wayland, and a window changes size every two seconds.

### What is captured

[`src/capture/target.rs`](src/capture/target.rs) turns `capture_target`, `capture_screen`, `capture_region` and `capture_window` into a `Target`. Each source says what it shows (`FrameSource::capturing`): a label for `DaemonStatus.capturing`, a crop, or that its frames change size. From that and the first frame the daemon builds a `Framing`: the size the encoder is opened at, and for every frame a `View`, the part of the frame to read and where it goes on that canvas.

- **Screen**: the whole frame, less an odd last row or column.
- **Region**: on Wayland a crop of the screen the portal shares, mapped through the position and size the portal gives (scaled desktops included). On X11 only the region is read. The part outside the screen is left out, and the label says so.
- **Window**: a fixed canvas, the window's size when capture starts, or the screen's when the window is under half of it. Later sizes are scaled to fit and letterboxed, so a resize neither restarts the daemon nor changes the resolution of the file.
- Every canvas is scaled to between 160 and 4096 pixels a side, sizes all hardware encoders take.
- Cropping and scaling run on the GPU (`crop` and `scale_vaapi` in one filter graph) where it can, else in swscale. The bars of a letterboxed picture are painted on the CPU: `pad_vaapi` left them green on radeonsi.
- A frame of another size from a screen or region means its mode changed, and the daemon restarts. So does a change of target: a running recording is finished first, the reload's reply waits for it, and a toast names the new target.
- `capture::list_screens()` and `capture::list_windows()` feed the overlay's pickers (X11 or Xwayland; on Wayland the portal picks the window).

---

## 5. Video Encoding Pipeline

The encoders are in [`src/encoder/`](src/encoder/): `choice.rs` picks the video encoder, `vaapi.rs` and `memory.rs` are the two kinds, `audio.rs`, `gpu.rs` (colour conversion with `scale_vaapi`), `dmabuf.rs` (reading GPU buffers through the CPU) and `ffi.rs` (FFmpeg objects that free themselves).

### Linux Encoder (`VaapiEncoder`):
- FFmpeg with VA-API: `h264_vaapi`, `hevc_vaapi`, `av1_vaapi`, on the first GPU in `/dev/dri` that has them. Low power and full are both tried: new Intel GPUs have only the first.
- Colour conversion runs on the GPU, or with swscale where the driver cannot. `SCYTHE_CPU_CONVERSION=1` forces swscale.
- BT.709 with the range set in Settings.

### Pictures in memory (`MemoryEncoder`):
- Linux, after VA-API: `h264_nvenc` (and HEVC, AV1), then H.264 on the hardware, then `libx264`, `libopenh264`, `libsvtav1`. `SCYTHE_ENCODER=vaapi`, `nvidia` or `software` tries only those.
- Windows:
  - H.264: `h264_nvenc` -> `h264_amf` -> `h264_qsv` -> `libx264`
  - HEVC: `hevc_nvenc` -> `hevc_amf` -> `hevc_qsv` -> `libx265`
  - AV1: `av1_nvenc` -> `av1_amf` -> `av1_qsv` -> `libsvtav1`
- Standardized Pixel Format: NV12 (`AV_PIX_FMT_NV12`) across hardware encoders, with YUV420P fallback.
- Color Conversion: Converts captured BGRA to NV12 using `sws_scale` configured with ITU-R BT.709 matrix and full-range to limited-range mapping (`sws_setColorspaceDetails`), eliminating washed-out colors and green screen bugs.
- Low Latency Settings: Rate control VBR with burst ceiling, zero B-frames (`max_b_frames = 0`), ultrafast tuning, and 1-second GOP size (`gop_size = fps`).

---

## 6. Audio Subsystem

Capture is in [`src/capture/audio/`](src/capture/audio/): `parec.rs`, `devices.rs` (cpal), `mixer.rs`, `convert.rs` and `levels.rs`. Encoding is in [`src/encoder/audio.rs`](src/encoder/audio.rs).

### Pipeline:
1. **Capture**:
   - **Linux**: Uses PulseAudio/PipeWire `parec` targeting `@DEFAULT_MONITOR@` (for system audio loopback) and `@DEFAULT_SOURCE@` (for microphone input) with a 20ms low-latency buffer.
   - **Windows**: Direct WASAPI loopback capture using the `cpal` crate.
2. **Channel Downmixing & Resampling**:
   - Downmixes 5.1 and 7.1 surround sound to stereo using center and surround coefficients:
     ```
     L = FL + 0.707 * C + 0.707 * SL + 0.5 * LFE
     R = FR + 0.707 * C + 0.707 * SR + 0.5 * LFE
     ```
   - Resamples arbitrary input sample rates to 48,000 Hz using linear interpolation and soft-clipping limiting (`tanh` curve).
3. **Encoding (`AudioEncoder`)**:
   - **Opus (`AV_CODEC_ID_OPUS`)**: Native Opus stereo at 160 kbps, 48 kHz with float sample format (`AV_SAMPLE_FMT_FLT`). Primary recommended standard.
   - **AAC (`AV_CODEC_ID_AAC`)**: Native AAC stereo at 192 kbps, 48 kHz with planar float format (`AV_SAMPLE_FMT_FLTP`). Universal fallback standard.
   - Microsecond-accurate PTS rebasing aligns audio packets against video IDR keyframes.
4. **Interactive Verification & Live VU Meters**:
   - The UI includes live decibel / percentage VU meters for both system sound and microphone.
   - Integrated test suite (`test mic` and `test sys` with automated chime playback) allows users to immediately verify sound capture without running external applications.

---

## 7. Lock-Free RAM Ring Buffer & Power Management

Implemented in [`src/ring.rs`](file:///home/oiupoyt/my%20stuff%20yea/projects/scythe/src/ring.rs), [`src/daemon/`](src/daemon/), and [`src/config.rs`](file:///home/oiupoyt/my%20stuff%20yea/projects/scythe/src/config.rs).

### Buffer Mechanics:
- Keeps encoded video and audio packets in RAM without writing to disk during active buffer mode.
- Fixed Capacity: Capacity is calculated dynamically from duration (seconds) * target framerate * safety factor. On low-power hardware, capacity is tightly bounded to conserve memory.
- **Keyframe-Aware Pruning**:
  - Replay clips must always begin with an IDR keyframe to prevent visual corruption.
  - When the circular buffer reaches maximum capacity, packets are dropped starting from the oldest non-keyframe sequence up to the next IDR keyframe boundary.
- Drain Operation: When `Command::SaveReplay` is received, the buffer packets are cloned into an asynchronous channel without blocking the capture and encoding threads.

### The daemon's parts (`src/daemon/`):
- `recorder.rs`: the loop that takes frames, sound and commands. It reaches the outside only through the `Encoders` and `Host` traits, so `recorder_tests.rs` runs it with neither GPU nor files.
- `segment.rs`: where a recording or livestream starts. `replay.rs`: the buffer and cutting a replay out of it. `livestream.rs`: the RTMP thread. `clock.rs`: timestamps.
- `host.rs`: files, audio capture and restarts. `ipc_server.rs`, `capture.rs`, `lifecycle.rs`, `state.rs`.

### AC Power Management:
- **Connectivity Detection**: `ScytheConfig::is_ac_power_connected()` inspects `/sys/class/power_supply/*/online` on Linux and calls `GetSystemPowerStatus` on Windows.
- **Poller Thread**: A dedicated 1-second background thread continuously monitors AC power changes.
- **Automatic Buffer Gating**: When `autostart_power_only` is enabled:
  - On battery power loss: The replay buffer is automatically paused, drained of existing frames, and a toast notification (`power lost, replay paused`) is dispatched.
  - On AC connection restore: Replay buffering automatically resumes, forces an encoder keyframe, and dispatches a notification (`power restored, replay resumed`).

---

## 8. Muxer & Livestreaming

Implemented in [`src/muxer.rs`](file:///home/oiupoyt/my%20stuff%20yea/projects/scythe/src/muxer.rs).

### MP4 Container Muxing (`Muxer`):
- Wraps FFmpeg libavformat to produce universal MP4 files (`.mp4`) containing H.264/HEVC/AV1 video and Opus/AAC audio.
- Emits faststart headers (`+faststart`) to place the `moov` atom at the beginning of the file for instant streaming and playback.
- Rebases PTS and DTS timestamps to zero for both video and audio streams at file initialization.
- Automatic Collision Handling: Formats filenames as `Replay-HH-MM-SS_DD-MM-YYYY.mp4` or `Recording-HH-MM-SS_DD-MM-YYYY.mp4` and resolves conflicts via incremental suffixes (`_1`, `_2`).

### RTMP Livestreaming (`src/daemon/livestream.rs`):
- Connects to RTMP endpoints (Twitch, YouTube, Kick, Custom RTMP).
- Encapsulates video and audio NAL units into FLV/RTMP transport on a dedicated worker thread with non-blocking channel dispatch.

---

## 9. In-Game HUD Overlay & Notifications

Implemented in [`src/overlay/`](src/overlay/).

### Look:
- In the style of ShadowPlay and GPU Screen Recorder: dark, square corners, one accent colour the user picks, red for recording.
- Every colour is named in [`theme.rs`](src/overlay/theme.rs). CI refuses colour values anywhere else in the overlay. Tests hold text at 4.5:1 and control outlines at 3:1.
- Sizes are for a 1080p screen and multiplied by `scale()`, from 0.75 at 720p to 2 at 4K.
- Controls live in [`widgets.rs`](src/overlay/widgets.rs) and show hover and keyboard focus.

### Views:
- **Main HUD**: three cards with a menu each, and buttons for a screenshot, Clips and Settings.
- **Settings**: a list of seven topics and a page for each, made of `setting_row`s: the name on the left, the control on the right. A setting appears in one place only, and every page fits its window without scrolling (tested from 1024x600 to 4K).
  - Video: frame rate, bitrate, codec, color range, cursor, low-power encoding. Recordings, replays and streams share them.
  - Audio: source, volumes with live levels, a test chime, codec.
  - Instant Replay: length, start on login, only when plugged in.
  - Files: folders, screenshot format and size.
  - Livestream: service, server, stream key.
  - Hotkeys, and Scythe for the accent, font, updates and reset.
- **Clips**: the saved videos, with play, trim and delete.
- **Notification Toasts (`ShadowPlayToastApp`)**:
  - Rebuilt from scratch replicating the 1:1 visual architecture of `gpu-screen-recorder-ui` (`gsr-notify`).
  - Borderless, shadowless pitch-black (`#000000`) background card with zero rounding (`border-radius: 0`).
  - 4px vertical accent bar on left edge, left icon matching notification type, bold text label, and smooth 0.15s cubic ease-out sliding animation with automatic fade out.

---

## 10. Global Hotkeys & Window Hooks

Implemented in `src/hotkey.rs` (what there is), `src/hotkey_binding/` (Linux), `src/hotkey_loop.rs` (Windows) and `src/controller/`. See `docs/hotkeys.md`.

### Keybind Registry:
1. Open or close the overlay: `Alt+Z`
2. Save the replay: `Ctrl+Shift+R`
3. Start or stop recording: `Ctrl+Shift+F9`; pause it: `Ctrl+Shift+F8`
4. Take a screenshot: `Ctrl+Shift+S`
5. Show or hide the cursor: `Ctrl+Shift+F10`
6. Mute the microphone: `Ctrl+Shift+M`
7. Mute system sound: `Ctrl+Shift+N`

### Dispatch Strategies:
1. **Linux**: the daemon asks Hyprland, Sway, the GlobalShortcuts portal or X11, whichever the session has, and carries out what is pressed.
2. **Windows**: `scythe --hotkeys` listens through the `global-hotkey` crate.

---

## 11. Configuration Management

Implemented in [`src/config.rs`](file:///home/oiupoyt/my%20stuff%20yea/projects/scythe/src/config.rs).

### File Locations:
- Linux: `~/.config/scythe/config.json`
- Windows: `%APPDATA%\scythe\config.json`

### Autostart Integration:
`ScytheConfig::apply_autostart_system(enable_replay, enable_overlay)` manages:
1. The systemd user service [`packaging/linux/scythe-daemon.service`](packaging/linux/scythe-daemon.service). Packages install it; for a tarball or AppImage it is written to `~/.config/systemd/user` with their path.
2. XDG autostart entries, for the recorder only where there is no systemd.

Linux only. The Windows path is a no-op: there is no registry `Run` key write in either the overlay toggle or the NSIS installer, so the autostart switch in the UI currently has no effect on Windows.

### Retired Settings (v0.2.18 cleanup):
These keys were accepted by the settings UI and persisted to disk, but nothing in the capture, encoder, or daemon paths ever read them. They were removed from `ScytheConfig` and the corresponding UI controls were deleted, so the overlay no longer presents options that do nothing:

| Retired key | Why it was removed |
|---|---|
| `capture_source` | Capture always selected the focused monitor; window/region modes were never implemented |
| `replay_storage` | Replay buffer is always RAM-backed; the disk path was never built |
| `change_resolution`, `resolution_w`, `resolution_h` | Encoder always used native capture dimensions |
| `container_format` | Muxer always writes MP4 |
| `show_scroll_lock_led` | No LED driver integration existed |
| `autostart_on_game` | No game-detection layer existed |
| `save_folder_by_game`, `name_by_game` | No game detection; filenames are timestamp-based |
| `language`, `ui_color_theme` | No translation layer or theme engine; `accent_color` drives the real palette |
| `record_enabled` | Dead field superseded by runtime `is_recording` state |

Unknown keys in an existing `config.json` are ignored by serde, so upgrading does not break saved configurations. `scythe` rewrites the file without these keys on the next save.

---

## 12. In-App Auto-Updater

Implemented in [`src/updater.rs`](file:///home/oiupoyt/my%20stuff%20yea/projects/scythe/src/updater.rs).

### Workflow:
1. Queries the self-hosted Forgejo release API:
   `GET https://git.oiupoyt.space/api/v1/repos/oiupoyt/scythe/releases/latest`
   (Falls back to GitHub API if Forgejo is unreachable).
2. Parses SemVer strings and checks if `is_newer(latest, CURRENT_VERSION)`.
3. Downloads the singular platform package:
   - Linux: `scythe-v<version>-linux-x86_64.tar.gz`
   - Windows: `scythe-v<version>-windows-x86_64.zip` (includes standalone portable FFmpeg DLLs).
4. Runs the download with `--version` and stops there if it does not start.
5. Atomically swaps the executable in `~/.local/bin/scythe` or `%USERPROFILE%\.local\bin\scythe.exe`.

---

## 13. Verification, Testing & Cross-Compilation

### Local Linux Commands:
```bash
# Type check all targets
cargo check --all-targets

# Run the unit tests
cargo test

# Strict clippy lint verification
cargo clippy --all-targets -- -D warnings

# Build optimized Linux release binary
cargo build --release

# Install release binary and symlinks to ~/.local/bin
bash install.sh

# End-to-end run of a CI build with the mock capture source, isolated from
# your own config and daemon (CI runs it too, without a GPU)
bash tests/e2e_mock.sh path/to/scythe
```

`tests/e2e_targets.sh` records a region of the mock's colour bars, on the GPU and on the CPU, and compares the pixels with the bars that should be there; then a mock window that changes size. `tests/x11_targets.sh`, run inside a headless Wayland session such as `kwin_wayland --virtual`, starts its own rootful Xwayland and checks screen, region, window (covered, moved, resized, closed) and cursor capture by their pixels.

`tests/e2e_mock.sh` never touches a running daemon. It starts the binary it is given with a private `HOME` and `XDG_RUNTIME_DIR`, so the test daemon has its own socket, lock and config, and checks afterwards that the real config file is unchanged. It records, saves a replay, reloads with a new bitrate and sends SIGTERM during a recording, and checks each file with `ffprobe` (length, keyframe first, no decode errors, and audio within 250 ms of video when a sound server is reachable).

### Windows Cross-Compilation (from Linux Host):
```bash
FFMPEG_DIR="$HOME/.local/share/ffmpeg-win64/ffmpeg-n9.0-latest-win64-gpl-shared-9.0" \
PKG_CONFIG_PATH="$HOME/.local/share/ffmpeg-win64/ffmpeg-n9.0-latest-win64-gpl-shared-9.0/lib/pkgconfig" \
PKG_CONFIG_ALLOW_CROSS=1 \
BINDGEN_EXTRA_CLANG_ARGS="-D__X86INTRIN_H" \
cargo build --release --target x86_64-pc-windows-gnu
```

`-D__X86INTRIN_H` keeps clang's x86 intrinsics out of the generated bindings. Without it the MinGW target fails to compile `ffmpeg-sys-next` 9.1.1 ([zmwangx/rust-ffmpeg-sys#138](https://github.com/zmwangx/rust-ffmpeg-sys/issues/138)); the Windows jobs in both workflows set the same flag.

### GitHub Actions:

| Workflow | Trigger | Purpose |
|---|---|---|
| [`ci.yml`](file:///home/oiupoyt/my%20stuff%20yea/projects/scythe/.github/workflows/ci.yml) | push to `main`, pull request, manual | Compiles and tests both targets on every push. Linux job: `cargo check --all-targets`, `cargo test`, `cargo clippy -D warnings`, `cargo build --release`, then runs `scythe --help` to prove the binary starts. Windows job: MSYS2 MINGW64 `cargo build --release`. Both binaries upload as artifacts. |
| [`release.yml`](file:///home/oiupoyt/my%20stuff%20yea/projects/scythe/.github/workflows/release.yml) | push of a `v*` tag | Packages `.tar.gz`, `.deb`, `.rpm`, `.AppImage` and the NSIS Windows installer, runs the portable Windows launcher to check that it unpacks and replaces a running instance, then publishes a GitHub Release. A manual dispatch on a branch does all of that except publishing. |

The Linux job of `ci.yml` also uploads `overlay-screenshots`: a PNG of every overlay view, rendered by the test `render_overlay_views_to_png` with a software Vulkan driver. Review UI changes there instead of opening the overlay over a live desktop.

### Cutting a Release:

1. Bump the version in `Cargo.toml`, `Cargo.lock`, `packaging/rpm/scythe.spec`, `packaging/aur/PKGBUILD` and the version line of this guide. `Cargo.lock` matters on its own: CI builds with `--locked`, which fails outright when the manifest and the lock file disagree on the version.
2. Commit and push `main` to all three remotes.
3. Tag and push: `git tag -a v<version> -F -` with the release notes, then push the tag to `origin`, `spearzificial` and `forgejo`.
4. The tag push runs `release.yml`, which publishes the GitHub Release.

The version has to be new. `v0.2.18` was already published to Forgejo on 2026-10-11, so the changes made since then went out as `v0.2.19` onward rather than as a retag.

Packaging details worth knowing:

- The Linux binary is built in an Ubuntu 22.04 container, so it runs with glibc 2.35 and newer. [`packaging/linux/deps.sh`](packaging/linux/deps.sh) builds the FFmpeg that goes inside it (`--features bundled`). libva is taken from the system, because it has to fit the GPU driver there.
- [`packaging/linux/package.sh`](packaging/linux/package.sh) makes the tarball, deb, rpm and AppImage from that one binary. The deb and rpm read their dependencies off it.
- [`packaging/linux/test-package.sh`](packaging/linux/test-package.sh) installs them on seven distributions and records there. A release needs all of that to pass.
- The desktop file is `com.scythe.Scythe.desktop`: portals keep the user's choice under that name.
- The Windows bundle copies the FFmpeg DLLs next to the executable, so the portable build is self-contained.

The CI workflow is the only thing that compiles the Windows target on a routine basis, and it exists because the Windows build had already rotted: `src/config.rs` calls `GetSystemPowerStatus` but the `windows` crate feature list never enabled `Win32_System_Power`, so `cargo build --target x86_64-pc-windows-gnu` failed with `E0432`. Tag pushes were the only previous trigger, so nothing caught it before a release was attempted.

The `cargo fmt --check` step is advisory (`continue-on-error: true`). The tree has formatting drift that is intentionally not mass-fixed, because reformatting every file would bury the real changes in a diff.

Tests that need real hardware (a live audio server) are opt-in:

```bash
SCYTHE_HW_TESTS=1 cargo test
```

---

## 14. Behavioral Rules & Coding Standards

1. **ABSOLUTELY ZERO EMOJIS**: Under no circumstances should emojis be added to code, comments, log outputs, commit messages, or communication.
2. **File & Symbol Links**: Every file path or code symbol mentioned in communication must be formatted as a clickable markdown link using the `file://` scheme (e.g., [`src/encoder.rs`](file:///home/oiupoyt/my%20stuff%20yea/projects/scythe/src/encoder.rs)).
3. **KAT Square Minimalist**: Strict `border-radius: 0 !important;` on all visual elements.
4. **Dual-Push Rule**: When pushing commits or tags, always push to every active remote (`origin` and `spearzificial` for GitHub, `forgejo` for self-hosted):
   ```bash
   git push origin <branch>
   git push spearzificial <branch>
   git push forgejo <branch>
   ```
5. **Memory Safety & Process Isolation**: Avoid blocking the audio or video capture loops. Use unbounded or high-capacity crossbeam channels for frame dispatch.
