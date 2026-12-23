# Refactor Phase 2 Implementation Plan: overlay foundations

> **For agentic workers:** executed inline with superpowers:executing-plans. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Turn the 5160-line `src/overlay_egui.rs` into a module tree whose drawing code does no I/O and whose settings live in one draft, so the UI redesign can be built on it.

**Architecture:** First a pure move into `src/overlay/`. Then every save, command, process and file access goes behind an `Effects` trait, with slow work on worker threads that report back as `Event`s. Settings edit one draft, a clone of the config, and leaving Settings writes only the changed fields to the file. Theme and widgets come last, with the pixel baseline proving nothing visible moved.

**Tech Stack:** Rust 2024, egui 0.31, `egui_kittest` 0.31.1.

**Spec:** [2026-12-15-codebase-refactor-design.md](../specs/2026-12-15-codebase-refactor-design.md), sections 5 to 8. Audit: [overlay](../../audit/2026-12-15-overlay.md).

## Global Constraints

Those of the phase 0 and 1 plan: no local builds (`rustfmt` as a parser is fine), one branch per task, merged only when all three CI jobs pass, both remotes after every merge, red then green for every fix, no em dashes, no `vrec`.

## Changes from the spec, decided while planning

- The file split comes first, not seventh. Every later step then edits a small file, and the pixel baseline from phase 0 makes the move cheap to prove.
- Drawing code calls `Effects::run(Effect)` directly instead of returning a list of actions to apply later. `run` never blocks, so the goal (no I/O while drawing, and tests that record what would happen) is met with one enum instead of two.
- The settings draft is a clone of `ScytheConfig`, not a second struct with typed fields. That removes all 28 mirrors and the three hand-written copies with no mapping code to keep in step.

## Review Focus

1. A setting that stops reaching the config file or the daemon once it goes through the draft and the patch.
2. A hotkey changed by the user that ends up unbound, or bound twice, now that only the daemon registers binds.
3. Something the overlay did before exiting that is now on a worker thread and gets killed by the exit.
4. Two writers of the config: the daemon saving a hotkey toggle while the overlay holds an older copy.
5. Windows-only code that is moved but only compiled.

## Tasks

### Task 1: Move the overlay into `src/overlay/`
- [ ] Split `overlay_egui.rs` and `overlay.rs` into `app.rs`, `theme.rs`, `widgets.rs`, `icons.rs`, `labels.rs`, `keybind.rs`, `hud.rs`, `clips.rs`, `update_popup.rs`, `notify.rs`, `platform.rs`, `settings/{mod,audio,replay,record,stream,screenshot,general}.rs` and `tests.rs`. Bodies are moved unchanged; only visibility and asset paths change.
- [ ] Move `ensure_wayland_env` to `src/platform.rs`. Point the source-text tests at the new files; Task 2 replaces them.
- [ ] Delete `compute_gsr_toast_geometry`, `gsr_toast_background_color`, `gsr_toast_border_stroke` and the tests that never call production code.
- Done when: CI passes with no reference image changed.

### Task 2: Effects, the settings draft and patch-based config writes
- [ ] `config::ConfigPatch`: `between(old, new)`, `is_empty`, `apply_to(config)`; `ScytheConfig::update(patch)` re-reads the file, applies the patch and saves, and refuses to write over a file it cannot parse. Tests first.
- [ ] `overlay/effects.rs`: `Effect`, `Event`, `trait Effects`, `SystemEffects`. Trim, probe, screenshot, delete, clip scan, autostart and AC status move to worker threads.
- [ ] `draft: ScytheConfig` replaces the 28 mirrors. Every control edits it, leaving Settings commits it, "Reset to defaults" resets all of it, and the header button reads "Done".
- [ ] One keybind table (action, label, config field) replaces three mappings. Only the daemon registers Hyprland binds.
- [ ] Fixes, each with a test that fails first: Kick and Custom RTMP saved as something else (O-4), the Livestream tab clamping the recording bitrate (O-9), overlay saves undoing hotkey toggles (O-3), the clipped toast window (O-14), "(Latest)" and "MP4 / H.264 + OPUS" shown whatever the truth is (O-22), trims and probes freezing the overlay (O-5).
- [ ] Source-text tests become `egui_kittest` tests that click widgets by label and read the recorded effects.

### Task 3: Theme and shared widgets
- [ ] Name every colour, text size and metric in `theme.rs` with its current value.
- [ ] One implementation each for the folder row, labelled number field, toggle row, option group, dropdown menu and window frame, each with an accessible label.
- Done when: no `Color32::from_rgb` outside `theme.rs`, and no reference image changed.

After this phase the UI redesign starts, from layout directions shown to the maintainer.
