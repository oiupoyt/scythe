# Codebase Refactor: Design

Date: 2026-12-15. Based on the audit in [docs/audit/](../../audit/README.md), commit `d41a9f8`.

## 1. Goal

Break the four oversized modules into small parts that each own one concern and can be tested on their behaviour, without changing what the program does for users, so that the UI redesign and later features can be built on solid ground.

Today the code works but is hard to change safely:

- `daemon.rs`: one function of about 1250 lines. Recording and livestream state are 15 loose variables reset by hand in six places. Three macros mutate locals by name.
- `overlay_egui.rs`: 5300 lines, one 68-field struct. Drawing code saves the config, sends commands and runs ffmpeg, ffprobe and systemctl on the UI thread.
- `encoder.rs` and `capture/`: raw FFmpeg pointers with hand-written cleanup, unchecked allocations, `unwrap()` on the PipeWire thread.
- `main.rs`: a long match over argv strings, and five copies of "start myself with these arguments".
- 29 tests read the source text instead of running the code. Most would keep passing, without testing anything, once code moves.

## 2. Scope

In scope:

- Restructuring `src/` into the module layout in section 5.
- Replacing the source-text tests with behaviour tests.
- Fixing the bugs the audit found, each as its own commit with its own test (section 7).

Out of scope:

- The UI redesign (less cramped layout, new look). It gets its own spec once phase 2 has produced the theme and widget layer it builds on.
- New features.
- Performance work, beyond keeping what exists.
- Changing the config file format. JSON keys stay as they are, so existing configs keep loading.

## 3. Ground rules

1. **One concern per commit.** A commit either moves or reshapes code with no change in behaviour, or changes behaviour on purpose. It never does both. Behaviour changes are marked `fix(...)` and come with a test that failed before them.
2. **Tests before moves.** Any code that a source-text test inspects gets a behaviour test first, in an earlier commit, and the source-text test is then deleted. Most replacements need a seam the refactor itself introduces (a fake encoder, a fake capture source, a recorded effects list), so each is done in the step just before its code moves, not all up front.
3. **Small steps, each mergeable.** Every step is a branch that passes CI on its own and is merged to `main` before the next one starts. `main` is never left half-refactored.
4. **No local builds.** Everything is built and tested by CI on `oiupoyt/scythe`, as now. Steps that touch the recorder, capture or encoder are also run on the maintainer's machine from the CI's Arch artifact, in the isolated test setup used so far (private `HOME` and runtime directory, no access to the real config or hotkeys).
5. **Push to both remotes** (`origin` and `forgejo`) after every merge.

## 4. Safety net (phase 0, before any code moves)

| Net | What it catches | How |
|---|---|---|
| Behaviour tests in place of the 29 source-text tests | Regressions in the behaviours those tests were written for: audio drained every pass, Stop writes queued audio, no rebind on the recorder thread, paused-frame fallback, capture pause, no fake menu items, keyboard focus, and so on | Each audit report lists a replacement per test. Most need a small seam first (a fake encoder, a fake capture source, a recorded effects list), and those seams are added in the same commit as the test that uses them. |
| Overlay pixel baseline | Any visible change while code is only being moved | Enable `egui_kittest`'s `snapshot` feature. Commit the 24 current renders as reference images and fail CI when a render differs beyond a small tolerance. A deliberate visual change updates the references in the same commit. |
| Mock end-to-end script | The daemon as a whole: start, record, replay save, reload, shutdown | `tests/e2e_mock.sh <binary>` runs the daemon with `--mock` in a private `HOME` and runtime directory and checks the produced files with `ffprobe`: duration, audio/video sync, a keyframe first, no decode errors. It cannot run in CI: GitHub's runners have no GPU and Scythe has no CPU encoder on Linux. It runs on the maintainer's machine against the CI's Arch artifact, as the hand checks so far did. |
| Characterization tests for the recorder | Accidental changes to which frame gets encoded, cached or skipped, and to A/V alignment, before the two encode paths and the three alignment rules are merged | Written at the start of phase 4, once the recorder's decisions can be called from a test. Feed scripted frames, ticks and audio through the current logic and record the decisions; the refactored code must produce the same record. Where the two copies already differ (D-5), each difference is decided explicitly and written down. |

## 5. Target structure

Details, type sketches and the reasoning are in the audit reports; this is the outline.

```
src/
  main.rs              argv -> cli::Cmd -> run; nothing else
  cli/                 Cmd enum and one command table (also generates --help),
                       client actions (save, record, screenshot, mute, ...)
  config/              ScytheConfig with serde defaults in one place, ConfigStore
                       (path-injectable, patch-based writes), autostart
  platform/            no_window(), self_command(), spawn_detached(), env setup,
                       process identity checks for the pid files
  desktop/             Hyprland (one hyprctl runner, rule sets by version,
                       one bind worker), portal start, toasts
  screenshot.rs        one implementation for CLI and overlay
  updater/             plan (pure) and per-OS apply
  ipc/                 Command (wire), Reply, framing (read_frame/write_frame)
  daemon/
    mod.rs             build the parts, spawn threads, join
    instance.rs        single instance, IPC endpoint with cleanup
    state.rs           DaemonState: recording/streaming activity, mute, levels
    ipc_server.rs      wire Command -> RecorderCommand, replies
    capture.rs         source selection, first frame, capture loop, FrameSlot
    clock.rs           VideoPtsClock, AudioPtsClock, SegmentStartGate (unchanged)
    audio.rs           AudioPipeline: capture guard, encoder, clock, mute
    segment.rs         Segment<Sink>: one A/V start-alignment rule for
                       recording and livestream
    recording.rs       RecordingSession (file sink, naming)
    livestream.rs      Livestream (channel sink, worker)
    replay.rs          ReplayBuffer, prepare_replay (pure), saver thread
    reload.rs          ReloadPlan::between(old, new) (pure)
    recorder.rs        Recorder: one select! loop, exhaustive command match
    lifecycle.rs       shutdown, restart, power watcher
  encoder/             options struct, typed errors, VAAPI, Windows, audio,
                       DMA-BUF import; StreamParams copied once for muxers
  ffi/                 small owning wrappers: Frame, Packet, CodecContext,
                       BufferRef, SwsContext, mmap
  capture/             Frame (with sequence number and owned DMA-BUF fd),
                       Wayland, X11, Windows, mock; audio/ split into levels,
                       convert, mixer, parec, cpal, devices
  muxer.rs
  overlay/
    app.rs             update(): poll events, render (collect Actions), apply
    state.rs           OverlayState; View = Hud | Settings(Tab) | Clips
    action.rs          Action enum
    effects.rs         the only place that saves, sends, spawns or touches
                       files; slow work on a worker thread
    theme.rs           every colour, text size and metric by role
    widgets.rs         shared widgets, each with an accessible label
    hud.rs  top_bar.rs  clips.rs  update_popup.rs  notify.rs  keybind.rs
    settings/          model (SettingsDraft, typed enums) and one file per tab
    platform/          Linux and Windows window/monitor/dialog code
```

## 6. Phases

Lowest risk first. Each numbered item is one or more merge-sized steps; the audit reports break each into its exact commits.

**Phase 0. Safety net.** Section 4.

**Phase 1. Leaf cleanup, all modules.** Remove the `vrec` names (decision 2). Delete dead code (unused methods, fields, textures, view variants, aliases with no callers). Introduce the small shared helpers: `no_window()`, `self_command()`, `ipc::write_frame`, the time and runtime-directory helpers, the label formatters. No structure changes yet.

**Phase 2. Overlay foundations.** This phase comes early because the UI redesign builds on it.
1. `theme.rs`: name every colour, size and metric with its current value. Renders stay pixel-identical.
2. `widgets.rs`: one implementation each for the folder row, numeric field, toggle row, option group, menu, modal frame and test panel, each with an accessible label.
3. One keybind table (action, label, default, config field) replacing three mappings and four copies of the defaults.
4. Actions and effects, introduced one kind at a time, so render code stops doing I/O.
5. Blocking work (trim, probe, screenshot, autostart, clip scan) moved to a worker; AC status cached once a second.
6. Platform code moved behind `overlay/platform`.
7. File split into the `overlay/` tree.
8. `SettingsDraft` with typed fields replacing the 28 config mirrors, with one round-trip test over every field.

**Phase 3. CLI, config, desktop integration.**
1. The command table and `Cmd` enum; `--help` generated from it.
2. `ConfigStore` with an injectable path and patch-based writes.
3. One screenshot module.
4. Autostart taken out of `save()`.
5. The Hyprland runner and bind worker.
6. The updater split into plan and apply.

**Phase 4. Daemon.** In the order of the daemon report:
1. `DaemonState`, then the IPC server.
2. Startup pieces, then `ReplayBuffer` and `ReloadPlan`.
3. `StreamParams`, which removes codec contexts passed between threads as integers.
4. `AudioPipeline`, then `Segment` for recording and livestream.
5. One frame-pacing path, then `Recorder`.

The last two items carry the most A/V-sync and pacing risk and lean on the characterization tests from phase 0.

**Phase 5. Encoder and capture.**
1. Option structs replace the constructor chains.
2. RAII wrappers, applied first to the audio encoder (best covered by tests), then the Windows and VAAPI encoders.
3. Typed errors, then the module split.
4. PipeWire stream lifecycle: no `unwrap()`, startup errors returned, thread joined on drop.
5. X11 and Windows resource types.
6. DMA-BUF ownership, last: owned fds, a cache keyed on the buffer and not the fd number, bounds checks.

## 7. Bug fixes along the way

Each is a separate `fix(...)` commit with a test that fails first, placed in the phase where its code is already being touched.

| Fix | Audit | Phase |
|---|---|---|
| Kick saved as Custom RTMP, Custom RTMP saved as Twitch | O-4 | 2 |
| Overlay saves undo hotkey toggles made while it was open (patch-based config writes) | O-3 | 2, 3 |
| Bitrate edited in three tabs with two ranges; Livestream tab clamps the recording bitrate to 25 Mbps | O-9 | 2 |
| Toast window draws a 380x60 card into a 340x56 window | O-14 | 2 |
| Failed screenshot scaling deletes the screenshot and still says "Saved" | A-5 | 3 |
| Overlay toggle can kill an unrelated process with a reused pid | A-1, A-2 | 3 |
| Hyprland rules with fields 0.57 rejects; hotkey rebinds racing each other | A-3, A-4 | 3 |
| A config with a typo is overwritten from the legacy copy | A-13 | 3 |
| Updater installs from a predictable `/tmp` path | A-26 | 3 |
| "Saved" and "Recording saved" shown when the save failed: commands get replies | D-12 | 4 |
| Recording write and finalize errors ignored | D-12 | 4 |
| Audio device change with a different sample rate encodes wrongly; every reload restarts audio | D-10, D-11 | 4 |
| `unwrap()` on the PipeWire thread kills the daemon | M-20 | 5 |
| NULL swscale context and unchecked allocations in the VAAPI constructor | M-9 | 5 |
| DMA-BUF frames read after PipeWire reuses the buffer; no bounds check | M-1, M-2, M-3 | 5 |

## 8. Decisions

Agreed with the maintainer on 2026-12-15.

1. **One commit model for Settings.** Every control edits a draft; leaving Settings applies it; the header button becomes "Done"; "Reset to defaults" resets the whole draft. (Today about 13 controls save immediately and about 17 apply only when Settings is left. Saving each change immediately was rejected because changing the frame rate or codec restarts the recorder.)
2. **No `vrec` names at all.** Removed in phase 1, with no compatibility period: the `vrec`, `vrec-ui` and `vrec-daemon` symlinks in every package and in `install.sh`, `vrec.desktop`, the `vrec.sock` and `vrec-ipc.port` fallbacks, the `~/.config/vrec` config directory (no longer read, written or migrated), the `vrec-overlay` Hyprland rules, the `VrecConfig` and `VrecOverlayApp` aliases, and `vrec` in package provides and conflicts. The `scythe-daemon` and `scythe-ui` names stay. The release notes say so.
3. **Command replies.** A reply is optional on the client side, so a new CLI talking to an old daemon during an update still works and shows the old optimistic toast.

## 9. Verification per step

- CI on the branch: check, tests, clippy with warnings as errors, release builds for Linux, Arch and Windows, overlay pixel comparison, mock end-to-end run.
- Recorder, capture or encoder steps: the Arch artifact run on the maintainer's machine. It covers real Wayland capture, a recording, a replay save, audio/video sync measured with `ffprobe`, and the PipeWire node states for pause and resume.
- Windows-only code is only compiled, as now. There is no Windows machine to run it on. Windows-specific fixes (the pid identity check, the updater) need a check on Windows before a release.

## 10. Risks

- **Pacing and A/V sync** (phase 4, items 4 and 5): the most likely place for a subtle regression. Mitigated by the characterization tests and by measuring real recordings before merging.
- **DMA-BUF handling** (phase 5, item 6) differs between compositors and drivers. It can only be tested on Hyprland here; GNOME and KDE are untested.
- **Volume:** about 50 merge-sized steps. The order lets work stop after any phase with `main` in a better state than before. Phase 2 alone unblocks the UI redesign.
