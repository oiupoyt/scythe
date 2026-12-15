# Refactor Phases 0 and 1 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Put the safety net in place (overlay pixel baseline, a mock end-to-end script), then do the leaf cleanup: remove every `vrec` name, delete dead code, and introduce the small shared helpers that later phases build on.

**Architecture:** No module moves yet. The overlay screenshot test becomes a pixel comparison against committed reference images, so every later step proves it changed nothing visible. A standalone script exercises the daemon end to end with the mock capture source. The cleanup commits each remove one kind of thing and are checked by CI and the pixel baseline.

**Tech Stack:** Rust 2024, egui 0.31 with `egui_kittest` 0.31.1 (`wgpu`, `eframe`, `snapshot` features), FFmpeg via `ffmpeg-sys-next`, GitHub Actions, bash and Python 3 for the end-to-end script.

**Spec:** [docs/superpowers/specs/2026-12-15-codebase-refactor-design.md](../specs/2026-12-15-codebase-refactor-design.md). Audit: [docs/audit/](../../audit/README.md).

Phases 2 to 5 get their own plans when they start, written against the code this plan leaves behind.

## Global Constraints

- No local builds: `cargo build`, `cargo check`, `cargo test` and `cargo clippy` run only in CI on `oiupoyt/scythe`. `cargo metadata` and `cargo update -p <crate>` (lock file only) are allowed locally.
- Each task is a branch from `main`. CI is dispatched with `gh workflow run ci.yml -R oiupoyt/scythe --ref <branch>`. A task is merged to `main` only when all three CI jobs pass.
- After every merge: `git push origin main` and `git push forgejo main`.
- Commit messages follow the repo: `type(scope): summary`, a blank line, a short plain-English body. Test-first commits end the summary with `(red)`, the implementation with `(green)`.
- No `vrec` anywhere except history (`TODO_CHECKLIST.md`, `docs/audit/`, `docs/superpowers/`, `packaging/release-notes/`) once Task 3 lands.
- No em dashes and no emoji in code comments, UI text or docs.
- Steps that run the daemon on the maintainer's machine use only the CI's `scythe-arch-x86_64` artifact and the isolated environment of `tests/e2e_mock.sh` (private `HOME` and `XDG_RUNTIME_DIR`). They never touch `~/.config/scythe`, the real socket, or the running `scythe-daemon`.
- Behaviour must not change in any task, except the removals the spec's decision 2 calls for (Task 3).

## Review Focus

1. **Flaky pixel comparison.** Two CI runs of the same commit must give identical renders, or every later task drowns in false failures. Task 1 ends by running CI twice on one commit.
2. **A test touching the user's real setup.** `tests/e2e_mock.sh` must fail loudly if it would talk to the real socket or write the real config. Task 2's script checks that `~/.config/scythe/config.json` is unchanged afterwards and refuses to run if its runtime directory is the real one.
3. **Upgrading users who still have only `~/.config/vrec/config.json`.** After Task 3 they start with default settings. This is the agreed behaviour (decision 2); it must be in the release notes, which Task 3 adds.
4. **Hyprland binds or scripts calling `vrec` commands.** After Task 3 those commands no longer exist. Also a release-notes item, added in Task 3.
5. **The Windows code paths changed by Tasks 3 to 5** can only be compiled, not run. Each of those tasks must keep the Windows cross build green, and must not change any Windows behaviour beyond removing `vrec` names.

---

### Task 1: Overlay pixel baseline

**Files:**
- Modify: `src/overlay_egui.rs` (the `ScytheOverlayApp` struct, `from_config`, three version labels, the test module's `sample_clips`, `save_shot` and `render_overlay_views_to_png`)
- Modify: `Cargo.toml` (dev-dependency features)
- Modify: `.github/workflows/ci.yml` (artifact upload)
- Modify: `.gitignore`
- Create: `tests/snapshots/overlay/*.png` (24 reference images, produced by CI)

**Interfaces:**
- Produces: `ScytheOverlayApp.app_version: &'static str` (set to `crate::updater::CURRENT_VERSION` in `from_config`). Produces the reference images under `tests/snapshots/overlay/` that every later task is compared against.

- [ ] **Step 1: Make the renders independent of the version and the date**

The renders show the app version in three places and clip ages computed from today's date, so they would change on every release and every day. Add a field the test can pin:

In `struct ScytheOverlayApp`, after `status: DaemonStatus,`:

```rust
    /// The version shown in Settings and the update popup.
    app_version: &'static str,
```

In `from_config`, in the struct literal after `status: DaemonStatus::default(),`:

```rust
            app_version: crate::updater::CURRENT_VERSION,
```

Replace the three uses of `crate::updater::CURRENT_VERSION` in `overlay_egui.rs` outside the test module (`grep -n CURRENT_VERSION src/overlay_egui.rs`): the sidebar label `format!("Scythe v{}", ...)`, the General tab's `format!("v{} (Latest)", ...)` and the update popup's `format!("A new version of Scythe is available (v{}). Installed: v{}.", info.version, ...)`. In each, use `self.app_version` instead.

In the test module, replace `sample_clips` so clip ages are measured from now:

```rust
    fn sample_clips() -> Vec<VideoClipInfo> {
        // Ages sit in the middle of their display unit, so a render a few
        // seconds later still shows the same label.
        let now = SystemTime::now();
        let minutes = |m: u64| now - Duration::from_secs(m * 60);
        [
            ("Replay-21-14-07_12-12-2026.mp4", 48_300_000u64, true, minutes(12 * 60 + 30)),
            ("Recording-20-58-31_12-12-2026.mp4", 1_920_000_000, false, minutes(12 * 60 + 40)),
            ("Replay-19-02-44_11-12-2026.mp4", 61_700_000, true, minutes(30 * 60)),
            ("Replay-18-40-10_11-12-2026.mp4", 12_100_000, true, minutes(31 * 60)),
            ("Recording-16-22-05_09-12-2026.mp4", 734_000_000, false, minutes((3 * 24 + 2) * 60)),
            ("Replay-23-51-36_05-12-2026.mp4", 97_400_000, true, minutes((7 * 24 + 2) * 60)),
        ]
        .into_iter()
        .map(|(name, size_bytes, is_replay, modified)| VideoClipInfo {
            filename: name.to_string(),
            path: PathBuf::from("/home/user/Videos").join(name),
            size_bytes,
            modified,
            is_replay,
        })
        .collect()
    }
```

In `render_overlay_views_to_png`, right after `let app = ScytheOverlayApp::from_config(config, status_rx, Vec::new());`, change `let app` to `let mut app` and add:

```rust
        app.app_version = "0.0.0";
```

- [ ] **Step 2: Compare each render with a reference image**

In `Cargo.toml`, change the dev-dependency line to:

```toml
egui_kittest = { version = "0.31.1", features = ["wgpu", "eframe", "snapshot"] }
```

Then run `cargo update -p egui_kittest` so `Cargo.lock` gains `dify` (lock file only; nothing is compiled).

In the test module, replace `save_shot` with a version that also compares, and records failures instead of panicking on the first, so one CI run produces every new image:

```rust
    /// Reference images, committed. A render that differs fails the test;
    /// the new render and a diff image are written next to the reference.
    const SNAPSHOT_DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/snapshots/overlay");

    fn save_shot<State>(
        harness: &mut egui_kittest::Harness<'_, State>,
        dir: &std::path::Path,
        name: &str,
        failures: &mut Vec<String>,
    ) {
        harness.run_steps(6);
        let mut image = harness.render().unwrap_or_else(|e| panic!("rendering {}: {}", name, e));
        composite_over_backdrop(&mut image);
        image.save(dir.join(format!("{}.png", name))).unwrap_or_else(|e| panic!("saving {}: {}", name, e));
        let options = egui_kittest::SnapshotOptions::new().output_path(SNAPSHOT_DIR);
        if let Err(e) = egui_kittest::try_image_snapshot_options(&image, name, &options) {
            failures.push(format!("{}: {}", name, e));
        }
    }
```

In `render_overlay_views_to_png`:
- Add `let mut failures = Vec::new();` right after `std::fs::create_dir_all(&dir).expect("screenshot directory");`.
- Pass `&mut failures` as the new last argument to every `save_shot(...)` call, including the one inside the `shoot` closure. The closure must take it as a parameter, since it cannot capture `failures` mutably while it is also passed to `save_shot` elsewhere. Change it to:

```rust
        let shoot = |harness: &mut egui_kittest::Harness<'_, ScytheOverlayApp>, status: &DaemonStatus, name: &str, failures: &mut Vec<String>| {
            status_tx.send(status.clone()).unwrap();
            save_shot(harness, &dir, name, failures);
        };
```

  and add `&mut failures` as the last argument to every `shoot(...)` call.
- As the last statement of the test, after the toast loop:

```rust
        assert!(
            failures.is_empty(),
            "{} overlay render(s) differ from tests/snapshots/overlay (new and diff images are next to the references):\n{}",
            failures.len(),
            failures.join("\n")
        );
```

- [ ] **Step 3: Ignore the comparison's scratch files and upload them from CI**

Append to `.gitignore`:

```
tests/snapshots/**/*.new.png
tests/snapshots/**/*.diff.png
tests/snapshots/**/*.old.png
```

In `.github/workflows/ci.yml`, replace the `Upload overlay screenshots` step with:

```yaml
      - name: Upload overlay screenshots
        if: always()
        uses: actions/upload-artifact@v4
        with:
          name: overlay-screenshots
          path: |
            ui-shots/*.png
            tests/snapshots/overlay/*.new.png
            tests/snapshots/overlay/*.diff.png
          if-no-files-found: warn
```

- [ ] **Step 4: Run CI to produce the first renders**

```bash
git switch -c test/overlay-pixel-baseline main
git add src/overlay_egui.rs Cargo.toml Cargo.lock .gitignore .github/workflows/ci.yml
git commit -m "test(overlay): compare every overlay render with a reference image

The render test saved PNGs but compared them with nothing. It now
checks each against tests/snapshots/overlay and fails on any
difference, writing the new image and a diff next to the reference.
The version shown and the clip ages are pinned so the renders do not
change with each release or each day."
git push -u origin test/overlay-pixel-baseline
gh workflow run ci.yml -R oiupoyt/scythe --ref test/overlay-pixel-baseline
```

Expected: the Linux job fails in `Unit tests` with `24 overlay render(s) differ` and an `OpenSnapshot` error per image, because there are no references yet. The other two jobs pass.

- [ ] **Step 5: Commit the renders as the references**

```bash
RUN=$(gh run list -R oiupoyt/scythe --workflow ci.yml --branch test/overlay-pixel-baseline -L 1 --json databaseId --jq '.[0].databaseId')
rm -rf /tmp/baseline && gh run download "$RUN" -R oiupoyt/scythe -n overlay-screenshots -D /tmp/baseline
mkdir -p tests/snapshots/overlay
for f in /tmp/baseline/tests/snapshots/overlay/*.new.png; do cp "$f" "tests/snapshots/overlay/$(basename "$f" .new.png).png"; done
ls tests/snapshots/overlay | wc -l    # expect 24
```

Open three of them (`01-hud-idle.png`, `06-settings-replay.png`, `14-gallery-clip-selected.png`) and check they show the overlay, with `Scythe v0.0.0` in the Settings sidebar and the clip ages `12 h ago`, `1 day ago`, `3 days ago`, `7 days ago`.

```bash
git add tests/snapshots/overlay/*.png
git commit -m "test(overlay): add the reference renders"
git push
gh workflow run ci.yml -R oiupoyt/scythe --ref test/overlay-pixel-baseline
```

Expected: all three jobs pass.

- [ ] **Step 6: Prove the renders are deterministic**

Dispatch CI a second time on the same commit without changing anything:

```bash
gh workflow run ci.yml -R oiupoyt/scythe --ref test/overlay-pixel-baseline
```

Expected: passes again. If any render differs between two runs of one commit, find the cause (an animation still in flight, a time read) and fix it in this task before merging; do not raise the threshold to hide it.

- [ ] **Step 7: Merge**

```bash
git switch main && git merge --no-ff test/overlay-pixel-baseline -m "Merge branch 'test/overlay-pixel-baseline'"
git push origin main && git push forgejo main
```

**Updating the references later.** When a task changes the overlay on purpose, its CI run fails with the diffs. Download the run's `overlay-screenshots` artifact, look at each `.diff.png`, and copy the `.new.png` files over the references exactly as in Step 5, in the same commit as the change.

---

### Task 2: Mock end-to-end script

**Files:**
- Create: `tests/e2e_mock.sh`
- Delete: `tests/e2e_test.sh` (it builds locally and stops and restarts the user's real daemon)
- Modify: `TODO_CHECKLIST.md` (section 5, Verification Commands), `PROJECT_GUIDE.md` (any `e2e_test.sh` reference)

**Interfaces:**
- Produces: `tests/e2e_mock.sh <path-to-scythe-binary>`, exit status 0 when every check passes. Later tasks that touch the daemon run it against their CI artifact.

- [ ] **Step 1: Write the script**

Create `tests/e2e_mock.sh` with mode 755:

```bash
#!/usr/bin/env bash
# End-to-end check of the daemon with the mock capture source.
#
#   tests/e2e_mock.sh path/to/scythe
#
# Runs the given binary in a private HOME and runtime directory, so it never
# reaches the user's config, socket, hotkeys or running daemon. Audio is
# captured from the user's sound server when one is reachable; otherwise
# the audio checks are skipped. Needs ffmpeg, ffprobe and python3.
set -u

BIN=$(readlink -f "${1:?usage: tests/e2e_mock.sh path/to/scythe}")
[ -x "$BIN" ] || { echo "not executable: $BIN"; exit 2; }
for tool in ffmpeg ffprobe python3; do
    command -v "$tool" >/dev/null || { echo "missing tool: $tool"; exit 2; }
done

T=$(mktemp -d /tmp/scythe-e2e.XXXXXX)
RUN=$T/run
OUT=$T/out
SOCK=$RUN/scythe.sock
mkdir -p "$T/home/.config/scythe" "$RUN" "$OUT"
chmod 700 "$RUN"

REAL_RUN=${XDG_RUNTIME_DIR:-/run/user/$(id -u)}
REAL_CFG=$HOME/.config/scythe/config.json
case "$RUN" in "$REAL_RUN"*) echo "refusing: test runtime dir is inside the real one"; exit 2;; esac
REAL_CFG_SUM=$( [ -f "$REAL_CFG" ] && sha256sum "$REAL_CFG" | cut -d' ' -f1 || echo none )

PULSE=""
AUDIO=0
if [ -S "$REAL_RUN/pulse/native" ]; then
    PULSE="PULSE_SERVER=unix:$REAL_RUN/pulse/native"
    AUDIO=1
fi

DPID=""
FAILS=0
cleanup() {
    [ -n "$DPID" ] && kill -0 "$DPID" 2>/dev/null && kill -9 "$DPID" 2>/dev/null
    rm -rf "$T"
}
trap cleanup EXIT

pass() { printf 'PASS  %s\n' "$1"; }
fail() { printf 'FAIL  %s\n' "$1"; FAILS=$((FAILS + 1)); }

cat > "$T/ipc.py" <<'PY'
import json, socket, struct, sys
sock, cmd = sys.argv[1], sys.argv[2]
s = socket.socket(socket.AF_UNIX); s.settimeout(2); s.connect(sock)
body = json.dumps(cmd).encode(); s.sendall(struct.pack("<I", len(body)) + body)
if cmd == "GetStatus":
    hdr = s.recv(4); n = struct.unpack("<I", hdr)[0]; buf = b""
    while len(buf) < n: buf += s.recv(n - len(buf))
    print(buf.decode())
PY
ipc() { python3 "$T/ipc.py" "$SOCK" "$1"; }

cat > "$T/probe.py" <<'PY'
import json, subprocess, sys
f, want_audio = sys.argv[1], sys.argv[2] == "1"
def run(*a): return subprocess.run(a, capture_output=True, text=True)
p = run("ffprobe", "-v", "error", "-show_entries", "stream=codec_type,start_time,duration", "-of", "json", f)
if p.returncode != 0:
    print("unreadable: " + p.stderr.strip()[:200]); sys.exit(1)
streams = {s["codec_type"]: s for s in json.loads(p.stdout)["streams"]}
problems = []
v = streams.get("video")
if not v:
    print("no video stream"); sys.exit(1)
v_end = float(v.get("start_time", 0)) + float(v.get("duration", 0))
pk = run("ffprobe", "-v", "error", "-select_streams", "v:0", "-show_entries", "packet=flags", "-of", "csv=p=0", f).stdout.split()
if not pk or "K" not in pk[0]:
    problems.append("first video packet is not a keyframe")
dec = [l for l in run("ffmpeg", "-v", "error", "-i", f, "-f", "null", "-").stderr.splitlines() if l.strip()]
if dec:
    problems.append("%d decode errors" % len(dec))
a = streams.get("audio")
if want_audio:
    if not a:
        problems.append("no audio stream")
    else:
        a_end = float(a.get("start_time", 0)) + float(a.get("duration", 0))
        if abs(v_end - a_end) > 0.15:
            problems.append("audio and video end %.0f ms apart" % ((v_end - a_end) * 1000))
print(json.dumps({"video_s": round(v_end, 2), "problems": problems}))
sys.exit(1 if problems else 0)
PY

write_cfg() {  # write_cfg <replay_enabled> <record_bitrate_kbps>
    cat > "$T/home/.config/scythe/config.json" <<EOF
{"output_directory": "$OUT", "screenshot_directory": "$OUT",
 "replay_enabled": $1, "replay_duration_sec": 20, "replay_bitrate_kbps": 18000,
 "record_bitrate_kbps": $2, "fps": 60, "video_codec": "h264",
 "audio_mode": "system", "audio_codec": "opus", "auto_check_updates": false,
 "show_replay_notifications": false}
EOF
}

newest() { ls -t "$OUT"/$1*.mp4 2>/dev/null | head -1; }

check_file() {  # check_file <label> <file> <min seconds> <max seconds>
    local label=$1 file=$2 lo=$3 hi=$4 out
    if [ -z "$file" ]; then fail "$label: no file written"; return; fi
    if out=$(python3 "$T/probe.py" "$file" "$AUDIO"); then
        local secs
        secs=$(python3 -c 'import json,sys; print(json.loads(sys.argv[1])["video_s"])' "$out")
        if python3 -c 'import sys; lo,hi,v=map(float,sys.argv[1:]); sys.exit(0 if lo<=v<=hi else 1)' "$lo" "$hi" "$secs"; then
            pass "$label ($secs s)"
        else
            fail "$label: video is $secs s, expected $lo to $hi"
        fi
    else
        fail "$label: $out"
    fi
}

write_cfg false 20000
env -i PATH="$PATH" LANG=C HOME="$T/home" XDG_RUNTIME_DIR="$RUN" $PULSE \
    "$BIN" daemon --mock > "$T/daemon.log" 2>&1 &
DPID=$!

for _ in $(seq 1 100); do
    [ -S "$SOCK" ] && ipc GetStatus >/dev/null 2>&1 && break
    sleep 0.1
done
if ipc GetStatus >/dev/null 2>&1; then pass "daemon answers on its socket"; else
    fail "daemon did not answer within 10 s"; cat "$T/daemon.log"; exit 1; fi

ipc StartRecording; sleep 6; ipc StopRecording; sleep 2
check_file "6 s recording" "$(newest Recording)" 5.0 6.5

write_cfg true 20000
ipc ReloadConfig; sleep 9
ipc SaveReplay; sleep 3
check_file "replay saved after 9 s" "$(newest Replay)" 6.0 10.0

PID_BEFORE=$DPID
write_cfg true 9000
ipc ReloadConfig; sleep 2
if kill -0 "$PID_BEFORE" 2>/dev/null && ipc GetStatus >/dev/null 2>&1; then
    pass "bitrate reload keeps the same daemon"
else
    fail "bitrate reload restarted or killed the daemon"
fi

ipc StartRecording; sleep 4
kill -TERM "$DPID"
for _ in $(seq 1 50); do kill -0 "$DPID" 2>/dev/null || break; sleep 0.1; done
if kill -0 "$DPID" 2>/dev/null; then fail "daemon still running 5 s after SIGTERM"; else pass "SIGTERM stops the daemon"; fi
DPID=""
check_file "recording finalized by SIGTERM" "$(newest Recording)" 2.5 5.0
if [ -e "$SOCK" ]; then fail "socket left behind after exit"; else pass "socket removed on exit"; fi

NOW_SUM=$( [ -f "$REAL_CFG" ] && sha256sum "$REAL_CFG" | cut -d' ' -f1 || echo none )
if [ "$NOW_SUM" = "$REAL_CFG_SUM" ]; then pass "real config untouched"; else fail "the real config changed during the test"; fi

[ "$AUDIO" = 1 ] || echo "NOTE  no sound server reachable: audio checks skipped"
if [ "$FAILS" -eq 0 ]; then echo "ALL PASSED"; exit 0; fi
echo "$FAILS FAILED"; echo "--- daemon log ---"; cat "$T/daemon.log"
exit 1
```

- [ ] **Step 2: Run it against the current main**

```bash
RUN=$(gh run list -R oiupoyt/scythe --workflow ci.yml --branch main -L 1 --json databaseId --jq '.[0].databaseId')
rm -rf /tmp/e2e-bin && gh run download "$RUN" -R oiupoyt/scythe -n scythe-arch-x86_64 -D /tmp/e2e-bin
chmod +x /tmp/e2e-bin/scythe
bash tests/e2e_mock.sh /tmp/e2e-bin/scythe
```

Expected: every line `PASS`, then `ALL PASSED`, exit status 0. If a check fails on unchanged `main`, the check is wrong or the bug is real: find out which before going on, and record a real bug in `TODO_CHECKLIST.md`.

- [ ] **Step 3: Prove it can fail**

Run it once against a binary that cannot work:

```bash
printf '#!/bin/sh\nexit 1\n' > /tmp/e2e-bin/broken && chmod +x /tmp/e2e-bin/broken
bash tests/e2e_mock.sh /tmp/e2e-bin/broken; echo "exit $?"
```

Expected: `FAIL  daemon did not answer within 10 s` and a non-zero exit status.

- [ ] **Step 4: Replace the old script and its references, then commit**

```bash
git switch -c test/e2e-mock-script main
git rm tests/e2e_test.sh
git add tests/e2e_mock.sh
grep -n 'e2e_test' TODO_CHECKLIST.md PROJECT_GUIDE.md README.md
```

Leave the historical entry in `TODO_CHECKLIST.md` (around line 291) as it is. In the Verification Commands section of `TODO_CHECKLIST.md` and in `PROJECT_GUIDE.md` (around lines 388-391), replace `bash tests/e2e_test.sh` and the sentences describing it with:

```
# End-to-end run of a CI build with the mock capture source, isolated from
# your own config and daemon (needs a GPU, so it runs locally, not in CI)
bash tests/e2e_mock.sh path/to/scythe
```

```bash
git add TODO_CHECKLIST.md PROJECT_GUIDE.md
git commit -m "test: add an isolated end-to-end script for the mock daemon

tests/e2e_test.sh built locally and stopped and restarted the user's
own daemon. tests/e2e_mock.sh takes a binary, runs it in a private HOME
and runtime directory, and checks a recording, a replay save, a
bitrate reload and SIGTERM with ffprobe. It also checks that the real
config was not touched."
git push -u origin test/e2e-mock-script
gh workflow run ci.yml -R oiupoyt/scythe --ref test/e2e-mock-script
```

Expected: CI passes (this task changes no Rust code). Merge as in Task 1 Step 7.

---

### Task 3: Remove every `vrec` name

**Files:**
- Modify: `src/config.rs` (lines around 137, 221-224, 267-279, 310-315), `src/ipc.rs` (94-99, 112-116, 154, 230), `src/main.rs` (82, 144, 415), `src/daemon.rs` (533), `src/hyprland_binds.rs` (12, 135, 168-172), `src/overlay_egui.rs` (1401), `src/updater.rs` (392-405)
- Modify: `.github/workflows/release.yml`, `.github/workflows/ci.yml`, `install.sh`, `packaging/aur/PKGBUILD`, `packaging/rpm/scythe.spec`, `packaging/flatpak/com.scythe.Scythe.yaml`, `packaging/windows/scythe-installer.nsi`, `packaging/windows/scythe-standalone.nsi`, `tests/manual_ipc/*.py`, `PROJECT_GUIDE.md`
- Create: `packaging/release-notes/unreleased.md`

**Interfaces:**
- Removes: `ScytheConfig::legacy_config_path`, `ipc::get_legacy_socket_path`, `config::VrecConfig`, `hyprland_binds::VrecConfig`, `overlay_egui::VrecOverlayApp`. Nothing later uses them.

- [ ] **Step 1: Add a CI check that fails while any `vrec` name remains**

In `.github/workflows/ci.yml`, Linux job, add after `Checkout repository`:

```yaml
      - name: No legacy vrec names
        # History (checklist, audit, specs, release notes) may mention it.
        run: |
          if git grep -n -i 'v[r]ec' -- . ':!TODO_CHECKLIST.md' ':!docs/audit' ':!docs/superpowers' ':!packaging/release-notes'; then
            echo "Found legacy vrec names (listed above)."
            exit 1
          fi
```

(`v[r]ec` matches the word but not this line itself.)

```bash
git switch -c chore/remove-vrec main
git add .github/workflows/ci.yml
git commit -m "ci: fail while any legacy vrec name remains (red)"
git push -u origin chore/remove-vrec
gh workflow run ci.yml -R oiupoyt/scythe --ref chore/remove-vrec
```

Expected: the Linux job fails at `No legacy vrec names`, listing the files from this task.

- [ ] **Step 2: Remove the names from the code**

`src/config.rs`:
- Delete `pub type VrecConfig = ScytheConfig;`.
- Delete the whole `pub fn legacy_config_path() -> PathBuf { ... }`.
- In `load()`, delete the block from `let legacy = Self::legacy_config_path();` through the closing `}` of its `if let Ok(content) = ...` (the code that reads `~/.config/vrec`, rewrites `/Videos/vrec` and saves).
- In `save()`, delete the block that starts with the comment `// Also update legacy config if its directory exists` through the end of its `if let` (it writes a copy to `~/.config/vrec`).

`src/ipc.rs`:
- Delete `get_legacy_socket_path()`.
- In `send_command` and `query_status`, change `UnixStream::connect(&socket_path).or_else(|_| UnixStream::connect(get_legacy_socket_path()))` to `UnixStream::connect(&socket_path)`.
- In `read_active_ipc_port`, delete the `let legacy = ...vrec-ipc.port...` lookup and its `if let`, leaving the `scythe-ipc.port` read and the `42069` fallback.

`src/main.rs`:
- Line 82: `.map(|cmd| cmd.contains("scythe") || cmd.contains("vrec"))` becomes `.map(|cmd| cmd.contains("scythe"))`.
- Line 144: delete `|| UnixStream::connect(scythe::ipc::get_legacy_socket_path()).is_ok()`.
- Line 415: delete `|| exe_name == "vrec-daemon"`.

`src/daemon.rs` line 533: delete `let _ = std::fs::write(std::env::temp_dir().join("vrec-ipc.port"), p.to_string());`.

`src/hyprland_binds.rs`: delete `pub type VrecConfig = ScytheConfig;`, the `hyprctl eval` call for `namespace = "vrec-overlay"`, and the five `class:^(vrec-overlay)$` entries in `legacy_rules`.

`src/overlay_egui.rs`: delete `pub type VrecOverlayApp = ScytheOverlayApp;`.

`src/updater.rs`, in the "Maintain aliases in ~/.local/bin" block: change `for link in ["scythe", "vrec", "vrec-ui"]` to `for link in ["scythe"]`, and delete the `let daemon_link = exe_dir.join("vrec-daemon");` block after the loop.

- [ ] **Step 3: Remove the names from packaging, scripts and docs**

`.github/workflows/release.yml`: delete every line that creates a `vrec`, `vrec-ui` or `vrec-daemon` symlink or a `vrec.desktop` link (tarball, deb, rpm `%install`, AppImage), the four matching lines in the rpm `%files` list, and both `Provides: vrec` / `Provides:       vrec` lines.

`install.sh`: delete the three `vrec*` symlink lines, the whole `if [ -f "$SYSTEMD_USER_DIR/vrec-daemon.service" ] ... fi` migration block, `|| pgrep -x vrec-daemon > /dev/null` from the `elif`, the `pkill -x vrec-daemon` line, and `ln -sf "$APP_DIR/scythe.desktop" "$APP_DIR/vrec.desktop"`.

`packaging/aur/PKGBUILD`: `provides=('scythe')`, `conflicts=('scythe')`, and delete the three `vrec*` symlinks and the `vrec.desktop` link.

`packaging/rpm/scythe.spec`: delete the three `vrec*` symlinks, the `vrec.desktop` link, their four `%files` entries, and in the 0.2.21 changelog entry change `and vrec-* compatibility symlinks` to `compatibility symlinks`.

`packaging/flatpak/com.scythe.Scythe.yaml`: delete the three `vrec*` symlink lines.

Both `.nsi` files: delete the `taskkill ... vrec-ui.exe` and `taskkill ... vrec-daemon.exe` lines, and in the PowerShell `Get-Process -Name` lists remove `, vrec-ui, vrec-daemon`.

`tests/manual_ipc/*.py`: replace `f"{rt}/scythe.sock" if os.path.exists(f"{rt}/scythe.sock") else f"{rt}/vrec.sock"` with `f"{rt}/scythe.sock"`.

`PROJECT_GUIDE.md`: in the two places `grep -n -i vrec PROJECT_GUIDE.md` finds, drop the `vrec` names from the sentence.

Create `packaging/release-notes/unreleased.md`:

```markdown
### Removed
- The old `vrec` names are gone: the `vrec`, `vrec-ui` and `vrec-daemon` commands, the `vrec.desktop` entry, and the fallbacks to `vrec.sock`, `vrec-ipc.port` and `~/.config/vrec`. Use `scythe`, `scythe-ui` and `scythe-daemon`. If your settings still live only in `~/.config/vrec/config.json`, copy that file to `~/.config/scythe/config.json` before updating, or Scythe starts with default settings. Keybinds or scripts that call a `vrec` command need to call `scythe` instead.
```

- [ ] **Step 4: Run CI and commit**

```bash
git grep -n -i 'v[r]ec' -- . ':!TODO_CHECKLIST.md' ':!docs/audit' ':!docs/superpowers' ':!packaging/release-notes'   # expect no output
git add -A src .github install.sh packaging tests/manual_ipc PROJECT_GUIDE.md
git commit -m "chore: remove every vrec name (green)

The vrec commands, desktop entry, socket and port fallbacks, the
~/.config/vrec config copy, the vrec-overlay Hyprland rules and the
Vrec* type aliases are removed from the code, the packages and the
installers. Only the scythe names remain."
git push
gh workflow run ci.yml -R oiupoyt/scythe --ref chore/remove-vrec
```

Expected: all three jobs pass, including `No legacy vrec names` and the overlay pixel comparison.

- [ ] **Step 5: Check the packages and the daemon**

```bash
gh workflow run release.yml -R oiupoyt/scythe --ref chore/remove-vrec
```

When it finishes, download `linux-packages` and list the deb, rpm and tarball contents (as done for the licence change): no `vrec` path in any of them. Then run `bash tests/e2e_mock.sh` against this branch's `scythe-arch-x86_64` artifact: `ALL PASSED`. Merge as in Task 1 Step 7.

---

### Task 4: Delete dead code

**Files:**
- Modify: `src/overlay_egui.rs`, `src/encoder.rs`, `src/capture/audio.rs`, `src/ring.rs`, `src/muxer.rs`, `src/updater.rs`

**Interfaces:**
- Removes only items with no caller. Nothing later depends on them.

Before deleting each item, confirm it has no caller: `git grep -n -w '<name>' -- src`. If an item turns out to be used, leave it and note it in the commit body.

- [ ] **Step 1: Delete the overlay's dead code**

In `src/overlay_egui.rs`:
- Functions marked `#[allow(dead_code)]` and never called: `render_keycap` (not `render_keycap_button`), `pill_button`, `draw_settings_icon`.
- The stale `#[allow(dead_code)]` on `update_dismissed` (the field is used; only the attribute goes).
- Fields written but never read, with their initialisers and every assignment: `settings_view_advanced`, `frame_count`, `last_content_h`, `daemon_connected`, `in_overlay_toast` (also delete the `InOverlayToast` struct, and in `render_overlay_views_to_png` delete the line `harness.state_mut().in_overlay_toast = None;`).
- `anim_time` (field, initialiser, `self.anim_time += 0.033`), and the unused `_anim_time` parameter of `draw_record_icon` with the argument at its call site.
- Methods with no caller: `update_window_size`, `accent_alpha`.
- Textures loaded and never drawn: the `pause` and `settings_large` fields of `OverlayTextures` and their `load_embedded_png` lines in `ensure_textures`. Keep the image files in `assets/images/` (they are listed in `NOTICE.md` as a set).
- `ShadowPlayView::{ReplaySettings, RecordSettings, StreamSettings, GlobalSettings, ScreenshotSettings}` and every match arm or `|` alternative that mentions them.
- The `label` parameter of `render_vu_meter` (all callers pass `""`) and the arguments at its call sites.
- Unused `_accent` parameters of `draw_dropdown_frame` and `render_section_card`, with the argument at every call site.

- [ ] **Step 2: Delete the rest**

- `src/encoder.rs`: `VaapiEncoder::new_with_bitrate`; the `encoder_name` field of `WindowsHwEncoder`, its `#[allow(dead_code)]` and its initialiser.
- `src/capture/audio.rs`: `AudioCapture::new`, `AudioCapture::new_with_device` and `AudioCapture::new_with_device_mode_and_volumes`. Keep `new_with_device_and_mode` (the hardware tests use it) and `new_with_device_mode_volumes_and_levels` (the daemon uses it).
- `src/ring.rs`: `Packet::dts`, `Packet::set_pts`, `Packet::set_dts`.
- `src/muxer.rs`: `Muxer::video_time_base()` and `Muxer::audio_time_base()` getters (the struct fields stay; `write_packet` reads them). Delete `test_rtmp_url_classification`, which asserts on string literals and never calls `Muxer`.
- `src/updater.rs`: `GITHUB_REPO` and `open_browser_url`.

- [ ] **Step 3: Run CI and commit**

```bash
git switch -c chore/dead-code main
git add src
git commit -m "chore: delete code nothing calls

Unused overlay fields, helpers, textures and the five settings views
that are never shown; unused encoder, audio and packet methods; a
muxer test that never called the muxer. Found by the December audit
and checked with git grep."
git push -u origin chore/dead-code
gh workflow run ci.yml -R oiupoyt/scythe --ref chore/dead-code
```

Expected: all three jobs pass. The overlay pixel comparison passes with no reference changes, and clippy reports no new dead code. If clippy now reports something else as unused (a helper only the deleted code called), delete that too in the same commit. Merge as in Task 1 Step 7.

---

### Task 5: One way to start Scythe from Scythe, and to hide Windows consoles

**Files:**
- Create: `src/platform.rs`
- Modify: `src/lib.rs`, `src/main.rs` (`get_daemon_cmd`, `get_ui_cmd`, two `creation_flags` sites), `src/daemon.rs` (`spawn_overlay_once`, the restart block around line 1279, two `creation_flags` sites), `src/overlay.rs` (toast self-spawn), `src/overlay_egui.rs` (`spawn_daemon_process`, six `creation_flags` sites), `src/updater.rs` (`restart_application`, five `creation_flags` sites)

**Interfaces:**
- Produces:
  - `scythe::platform::no_window(cmd: &mut std::process::Command) -> &mut std::process::Command`: on Windows sets `CREATE_NO_WINDOW`; elsewhere returns `cmd` unchanged.
  - `scythe::platform::self_command() -> std::process::Command`: a command for this executable (`std::env::current_exe()`, falling back to `"scythe"`), with `no_window` already applied.
  - `scythe::platform::CREATE_NO_WINDOW: u32 = 0x08000000` (Windows only).

- [ ] **Step 1: Write the failing test**

Create `src/platform.rs`:

```rust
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
```

In `src/lib.rs` add `pub mod platform;`.

```bash
git switch -c refactor/platform-helpers main
git add src/platform.rs src/lib.rs
git commit -m "test(platform): one helper to start this executable (red)"
git push -u origin refactor/platform-helpers
gh workflow run ci.yml -R oiupoyt/scythe --ref refactor/platform-helpers
```

Expected: `test_self_command_runs_this_executable` fails (program is `scythe`, not the test binary).

- [ ] **Step 2: Implement**

Replace the two function bodies in `src/platform.rs`:

```rust
/// Keeps a child process from opening a console window on Windows.
pub fn no_window(cmd: &mut Command) -> &mut Command {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

/// A command that runs this same executable. Falls back to `scythe` on
/// PATH when the running executable cannot be found.
pub fn self_command() -> Command {
    let mut cmd = match std::env::current_exe() {
        Ok(exe) => Command::new(exe),
        Err(_) => Command::new("scythe"),
    };
    no_window(&mut cmd);
    cmd
}
```

- [ ] **Step 3: Use it everywhere**

Replace every `creation_flags(0x08000000)` (`git grep -n 0x08000000 -- src`, 15 sites) with a call to `crate::platform::no_window(&mut cmd)` (or `scythe::platform::no_window` in `main.rs`), keeping each site's `#[cfg(target_os = "windows")]` block only if something else is in it; otherwise remove the block and call `no_window` unconditionally. Where the flag is set in a builder chain (`.creation_flags(0x08000000)` at `overlay_egui.rs` around 455 and 461), split the chain: build the `Command`, call `no_window(&mut cmd)`, then continue.

Replace the self-spawn builders:
- `main.rs` `get_daemon_cmd`: body becomes `let mut cmd = scythe::platform::self_command(); cmd.arg("daemon"); cmd`.
- `main.rs` `get_ui_cmd`: body becomes:

```rust
    let mut cmd = scythe::platform::self_command();
    if let Ok(path) = std::env::current_exe()
        && let Some(parent) = path.parent() {
            cmd.current_dir(parent);
    }
    cmd
```

  Its old fallback (`scythe-ui`, `scythe-ui.exe`) only ran when the executable could not be found; `scythe` is the same program.
- `overlay_egui.rs` `spawn_daemon_process`: start from `let mut cmd = crate::platform::self_command(); cmd.arg("daemon");` and keep its `stdin`/`stdout`/`stderr` and `spawn` lines.
- `daemon.rs` `spawn_overlay_once`: replace the `current_exe` string and `Command::new(exe)` with `let mut cmd = crate::platform::self_command();`, keep `.arg("--menu")` and the null stdio, and remove its `creation_flags` block.
- `daemon.rs` restart block (around line 1279, `if let Ok(exe) = std::env::current_exe() { let mut cmd = std::process::Command::new(exe); ...`): use `let mut cmd = crate::platform::self_command();` and keep the rest of the block.
- `overlay.rs` toast spawn: replace both branches of the `if let Ok(self_exe) = std::env::current_exe() { ... } else { ... }` with one `crate::platform::self_command().args(toast_argv)` chain keeping the null stdio and `.spawn()`.
- `updater.rs` `restart_application`: `let mut cmd = crate::platform::self_command(); let _ = cmd.spawn();` then `std::process::exit(0);` as before.

Check: `git grep -n '0x08000000' -- src` lists only `src/platform.rs`.

- [ ] **Step 4: Run CI and commit**

```bash
git add src
git commit -m "refactor(platform): start Scythe and hide consoles through one helper (green)

self_command() replaces five hand-written ways of building a command
for this executable, and no_window() replaces fifteen copies of the
CREATE_NO_WINDOW flag."
git push
gh workflow run ci.yml -R oiupoyt/scythe --ref refactor/platform-helpers
```

Expected: all three jobs pass (the Windows job compiles every changed `cfg(windows)` site), and the overlay pixel comparison passes unchanged. Run `tests/e2e_mock.sh` against the branch's Arch artifact: `ALL PASSED`. Merge as in Task 1 Step 7.

---

### Task 6: One frame writer and one runtime directory for IPC

**Files:**
- Modify: `src/ipc.rs`, `src/daemon.rs` (status reply around lines 604-605, instance lock around line 447)

**Interfaces:**
- Produces:
  - `scythe::ipc::write_frame(stream: &mut impl std::io::Write, payload: &[u8]) -> std::io::Result<()>`: writes the u32 little-endian length and the payload; refuses a payload over `MAX_FRAME_LEN`.
  - `scythe::ipc::runtime_dir() -> std::path::PathBuf` (Unix): `$XDG_RUNTIME_DIR`, else `/run/user/<uid>`.
  - `scythe::ipc::runtime_dir_from(xdg: Option<String>, uid: u32) -> std::path::PathBuf` (Unix): the pure rule behind it.

- [ ] **Step 1: Write the failing tests**

In `src/ipc.rs`, add stubs above `pub const MAX_FRAME_LEN`:

```rust
/// Writes one length-prefixed (u32 little-endian) IPC frame.
pub fn write_frame(_stream: &mut impl std::io::Write, _payload: &[u8]) -> std::io::Result<()> {
    Ok(())
}

/// Where the socket and pid files live: $XDG_RUNTIME_DIR, else /run/user/<uid>.
#[cfg(unix)]
pub fn runtime_dir_from(_xdg: Option<String>, _uid: u32) -> std::path::PathBuf {
    std::path::PathBuf::new()
}
```

And in its `mod tests`:

```rust
    #[test]
    fn test_written_frame_reads_back() {
        let body = br#""GetStatus""#;
        let mut wire = Vec::new();
        write_frame(&mut wire, body).unwrap();
        assert_eq!(&wire[..4], &(body.len() as u32).to_le_bytes());
        assert_eq!(read_frame(&mut std::io::Cursor::new(wire)).unwrap(), body.to_vec());
    }

    #[test]
    fn test_oversized_frame_is_not_written() {
        let body = vec![b'x'; MAX_FRAME_LEN + 1];
        let mut wire = Vec::new();
        assert!(write_frame(&mut wire, &body).is_err());
        assert!(wire.is_empty(), "wrote part of a frame it refused");
    }

    #[cfg(unix)]
    #[test]
    fn test_runtime_dir_prefers_xdg_and_falls_back_to_run_user() {
        assert_eq!(runtime_dir_from(Some("/tmp/rt".into()), 1000), std::path::PathBuf::from("/tmp/rt"));
        assert_eq!(runtime_dir_from(None, 1000), std::path::PathBuf::from("/run/user/1000"));
    }
```

```bash
git switch -c refactor/ipc-framing main
git add src/ipc.rs
git commit -m "test(ipc): one frame writer and one runtime-dir rule (red)"
git push -u origin refactor/ipc-framing
gh workflow run ci.yml -R oiupoyt/scythe --ref refactor/ipc-framing
```

Expected: the three new tests fail.

- [ ] **Step 2: Implement**

Replace the stubs:

```rust
/// Writes one length-prefixed (u32 little-endian) IPC frame.
pub fn write_frame(stream: &mut impl std::io::Write, payload: &[u8]) -> std::io::Result<()> {
    if payload.len() > MAX_FRAME_LEN {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("IPC frame of {} bytes exceeds the {} byte limit", payload.len(), MAX_FRAME_LEN),
        ));
    }
    stream.write_all(&(payload.len() as u32).to_le_bytes())?;
    stream.write_all(payload)
}

/// Where the socket and pid files live: $XDG_RUNTIME_DIR, else /run/user/<uid>.
#[cfg(unix)]
pub fn runtime_dir_from(xdg: Option<String>, uid: u32) -> std::path::PathBuf {
    match xdg {
        Some(dir) => std::path::PathBuf::from(dir),
        None => std::path::PathBuf::from(format!("/run/user/{}", uid)),
    }
}

#[cfg(unix)]
pub fn runtime_dir() -> std::path::PathBuf {
    runtime_dir_from(std::env::var("XDG_RUNTIME_DIR").ok(), unsafe { libc::getuid() })
}
```

- [ ] **Step 3: Use them**

- `ipc.rs` `send_command` (both platforms), `query_status_port` and `query_status`: drop the precomputed `len_buf`, and replace each `stream.write_all(&len_buf)` + `stream.write_all(&payload)` pair with `write_frame(&mut stream, &payload)`, keeping each site's existing handling of the result (`.is_ok()`, `.is_err()` or `?`).
- `daemon.rs` status reply (`let len_resp = (resp.len() as u32).to_le_bytes(); let _ = stream.write_all(&len_resp); ...`): replace with `let _ = crate::ipc::write_frame(&mut stream, &resp);`, removing the separate payload write that follows.
- `ipc.rs` `get_socket_path`: `runtime_dir().join("scythe.sock").to_string_lossy().to_string()`.
- `ipc.rs` `get_overlay_pid_path` and `get_toast_pid_path`, Unix branch: `runtime_dir().join("scythe-overlay.pid")` and `runtime_dir().join("scythe-toast.pid")`.
- `daemon.rs` around line 447, the instance lock: replace the two lines building `runtime_dir` and `lock_path` with `let lock_path = crate::ipc::runtime_dir().join("scythe.lock");`. `OpenOptions::open` takes the `PathBuf` as it did the `String`.

Check: `git grep -n 'XDG_RUNTIME_DIR' -- src` now lists only `runtime_dir` in `ipc.rs` and any test or non-path use; `git grep -n 'to_le_bytes' -- src` lists only `write_frame` and tests.

- [ ] **Step 4: Run CI and commit**

```bash
git add src
git commit -m "refactor(ipc): write frames and find the runtime directory in one place (green)

write_frame() replaces five hand-written length prefixes, and
runtime_dir() replaces five copies of the XDG_RUNTIME_DIR fallback."
git push
gh workflow run ci.yml -R oiupoyt/scythe --ref refactor/ipc-framing
```

Expected: all three jobs pass. If `test_config_changing_ipc_commands_reload_the_recorder` fails because it reads the IPC server's source text, the edit moved text it searches for: fix the edit, not the test (that test is replaced in phase 4). Run `tests/e2e_mock.sh` against the branch's Arch artifact: `ALL PASSED`. Merge as in Task 1 Step 7.

---

## After this plan

- `TODO_CHECKLIST.md`: add a short section recording what phases 0 and 1 did, with the CI run numbers and the end-to-end results, in the style of the existing sections.
- Write the phase 2 plan (overlay foundations) against the code as it then is.
