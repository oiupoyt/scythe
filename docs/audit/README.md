# Codebase audit, 2026-12-15

Four read-only audits of the code at commit `d41a9f8`, one per area. Nothing was built or run while writing them; line numbers refer to that commit and will drift.

| Report | Covers | Findings |
|---|---|---|
| [daemon](2026-12-15-daemon.md) | `daemon.rs`, `ipc.rs`, `ring.rs`, `muxer.rs` | 32 (D-1 to D-32) |
| [overlay](2026-12-15-overlay.md) | `overlay_egui.rs`, `overlay.rs`, `hotkey.rs` | 37 (O-1 to O-25 plus details) |
| [media](2026-12-15-media.md) | `encoder.rs`, `capture/` | 33 (M-1 to M-33) |
| [app](2026-12-15-app.md) | `main.rs`, `config.rs`, `updater.rs`, `hyprland_binds.rs` | 38 (A-1 to A-38) |

Each report ends with a refactor sequence and the tests that read source text (`include_str!`) and must be replaced with behaviour tests before code moves.

Known disagreement: app A-3 says Hyprland 0.57 drops the whole `hl.window_rule` for the overlay because of the `border` and `shadow` fields. In a live run on 0.57.2 the overlay window was still floating, pinned and full-screen, so at least some of the rule applied. Unresolved.
