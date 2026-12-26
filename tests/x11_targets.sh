#!/usr/bin/env bash
# X11 capture of a screen, a region and a window, in an X server of its own.
#
#   flock /tmp/scythe-hw.lock kwin.sh tests/x11_targets.sh path/to/scythe
#
# Starts a rootful Xwayland of 1920x1080 inside the Wayland session it is
# given (a headless KWin, say), opens coloured windows in it, and records
# them with the daemon in a private HOME and runtime directory. Checks the
# pixels of each recording. Needs Xwayland, ffmpeg, ffprobe and python3.
set -u

BIN=$(readlink -f "${1:?usage: tests/x11_targets.sh path/to/scythe}")
HERE=$(dirname "$(readlink -f "$0")")
[ -n "${WAYLAND_DISPLAY:-}" ] || { echo "needs a Wayland session to put Xwayland in"; exit 2; }
# That session has to be a private one, never the desktop the user sits at.
case "${XDG_RUNTIME_DIR:-/run/user}" in /run/user*) echo "refusing: XDG_RUNTIME_DIR is the user's own"; exit 2;; esac

T=$(mktemp -d /tmp/scythe-x11.XXXXXX)
RUN=$T/run; OUT=$T/out; SOCK=$RUN/scythe.sock
mkdir -p "$T/home/.config/scythe" "$RUN" "$OUT"; chmod 700 "$RUN"
REAL_RUN=/run/user/$(id -u)
case "$RUN" in "$REAL_RUN"*) echo "refusing: test runtime dir is inside the real one"; exit 2;; esac

XPID=""; WPID=""; DPID=""; FAILS=0
cleanup() {
    [ -s "$T/windows.log" ] && { echo "--- windows.log ---"; cat "$T/windows.log"; }
    [ -n "$DPID" ] && kill -9 -- "-$DPID" 2>/dev/null
    [ -n "$WPID" ] && kill "$WPID" 2>/dev/null
    [ -n "$XPID" ] && kill "$XPID" 2>/dev/null
    exec 3>&- 2>/dev/null
    rm -rf "$T"
}
trap cleanup EXIT
pass() { printf 'PASS  %s\n' "$1"; }
fail() { printf 'FAIL  %s\n' "$1"; FAILS=$((FAILS + 1)); }

# The X server is ours by its pid: its lock file has to hold the pid we
# started. Nothing inherited is used. Not -displayfd: Xwayland 24.1 answered
# with :1, the user's own display, while that server was running.
unset DISPLAY
for N in $(seq 70 99); do [ -e /tmp/.X11-unix/X$N ] || [ -e /tmp/.X$N-lock ] || break; done
Xwayland :$N -geometry 1920x1080 -noreset > "$T/xwayland.log" 2>&1 & XPID=$!
for _ in $(seq 50); do [ -s "/tmp/.X$N-lock" ] && break; sleep 0.1; done
LOCKPID=$(tr -dc 0-9 < "/tmp/.X$N-lock" 2>/dev/null)
if ! kill -0 "$XPID" 2>/dev/null || [ "$((10#${LOCKPID:-0}))" != "$XPID" ]; then
    echo "refusing: display :$N is not the Xwayland started here (pid $XPID, lock says ${LOCKPID:-nothing})"
    exit 2
fi
export DISPLAY=:$N
sleep 0.5

mkfifo "$T/windows"
python3 "$HERE/x11_windows.py" "$T/windows" > "$T/ids" 2>"$T/windows.log" & WPID=$!
exec 3> "$T/windows"
win() { echo "$*" >&3; }
id_of() { for _ in $(seq 30); do grep -q "^$1 " "$T/ids" && break; sleep 0.1; done; awk -v n="$1" '$1 == n {print $2}' "$T/ids"; }

cat > "$T/ipc.py" <<'PY'
import json, socket, struct, sys
s = socket.socket(socket.AF_UNIX); s.settimeout(5); s.connect(sys.argv[1])
body = json.dumps(sys.argv[2]).encode(); s.sendall(struct.pack("<I", len(body)) + body)
if sys.argv[2] == "GetStatus":
    n = struct.unpack("<I", s.recv(4))[0]; buf = b""
    while len(buf) < n: buf += s.recv(n - len(buf))
    print(json.loads(buf).get("capturing", ""))
PY
ipc() { python3 "$T/ipc.py" "$SOCK" "$1"; }
# What is captured, once the daemon has opened its capture.
capturing() {
    local shown=""
    for _ in $(seq 60); do shown=$(ipc GetStatus 2>/dev/null); [ -n "$shown" ] && break; sleep 0.1; done
    echo "$shown"
}

cat > "$T/pixels.py" <<'PY'
import json, subprocess, sys
f, size, checks = sys.argv[1], sys.argv[2], sys.argv[3:]
def run(*a): return subprocess.run(a, capture_output=True)
s = json.loads(run("ffprobe", "-v", "error", "-select_streams", "v:0", "-show_entries", "stream=width,height", "-of", "json", f).stdout)["streams"][0]
w, h = s["width"], s["height"]
problems = [] if "%dx%d" % (w, h) == size else ["size %dx%d, not %s" % (w, h, size)]
sizes = set(run("ffprobe", "-v", "error", "-select_streams", "v:0", "-show_entries", "frame=width,height", "-of", "csv=p=0", f).stdout.decode().split())
if len(sizes) > 1: problems.append("frames of several sizes: %s" % sorted(sizes))
frames = {}
def px(at, x, y):
    if at not in frames:
        frames[at] = run("ffmpeg", "-v", "error", "-ss", at, "-i", f, "-frames:v", "1", "-f", "rawvideo", "-pix_fmt", "rgb24", "-").stdout
    raw = frames[at]
    if len(raw) != w * h * 3: return None
    return tuple(raw[(y * w + x) * 3:(y * w + x) * 3 + 3])
for check in checks:  # at:x:y:rrggbb
    at, x, y, colour = check.split(":")
    want = tuple(int(colour[i:i + 2], 16) for i in (0, 2, 4))
    got = px(at, int(x), int(y))
    if got is None or any(abs(a - b) > 28 for a, b in zip(got, want)):
        problems.append("at %s s %s,%s: %s, not %s" % (at, x, y, got, want))
print("; ".join(problems) if problems else "ok %dx%d, %d checks" % (w, h, len(checks)))
sys.exit(1 if problems else 0)
PY

write_cfg() {
    cat > "$T/home/.config/scythe/config.json" <<EOF
{"output_directory": "$OUT", "replay_enabled": false, "record_bitrate_kbps": 20000, "fps": 60,
 "video_codec": "h264", "audio_mode": "muted", "auto_check_updates": false, "show_replay_notifications": false,
 "show_cursor": false $1}
EOF
}

start_daemon() {
    env -i PATH="$PATH" LANG=C HOME="$T/home" XDG_RUNTIME_DIR="$RUN" DISPLAY="$DISPLAY" XDG_SESSION_TYPE=x11 \
        setsid "$BIN" daemon >> "$T/daemon.log" 2>&1 &
    DPID=$!
    for _ in $(seq 100); do [ -S "$SOCK" ] && ipc GetStatus >/dev/null 2>&1 && return 0; sleep 0.1; done
    return 1
}
stop_daemon() {
    kill -TERM "$DPID" 2>/dev/null
    for _ in $(seq 50); do kill -0 "$DPID" 2>/dev/null || break; sleep 0.1; done
    kill -9 -- "-$DPID" 2>/dev/null; DPID=""; rm -f "$SOCK"
}

# record <label> <size> <seconds> <during> <checks...>: <during> runs in the
# background while recording.
record() {
    local label=$1 size=$2 secs=$3 during=$4; shift 4
    rm -f "$OUT"/*.mp4
    if ! start_daemon; then fail "$label: the daemon did not answer"; return; fi
    local pid=$DPID
    CAPTURING=$(capturing)
    ipc StartRecording
    sleep 1
    eval "$during" &
    sleep "$secs"; ipc StopRecording; sleep 2
    AFTER=$(ipc GetStatus)
    kill -0 "$pid" 2>/dev/null || fail "$label: the daemon was replaced while recording"
    stop_daemon
    local file; file=$(ls -t "$OUT"/Recording*.mp4 2>/dev/null | head -1)
    if [ -z "$file" ]; then fail "$label: no file written"; return; fi
    local result
    if result=$(python3 "$T/pixels.py" "$file" "$size" "$@"); then pass "$label: $result, capturing \"$CAPTURING\""; else fail "$label: $result"; fi
}

win open red 100 100 400 300 ff0000
win open green 600 300 1280 720 00ff00
RED=$(id_of red); GREEN=$(id_of green)
[ -n "$RED" ] && [ -n "$GREEN" ] || { echo "could not open the test windows"; cat "$T/windows.log"; exit 1; }

write_cfg ', "capture_target": "screen"'
record "screen" 1920x1080 2 ":" 1:300:250:ff0000 1:1200:700:00ff00
case "$CAPTURING" in "") fail "screen: nothing in DaemonStatus.capturing";; esac

write_cfg ', "capture_target": "region", "capture_region": [150, 150, 301, 201]'
record "region inside the red window" 300x200 2 ":" 1:2:2:ff0000 1:150:100:ff0000 1:297:197:ff0000
[ "$CAPTURING" = "Region 300x200" ] || fail "region: capturing says \"$CAPTURING\""

write_cfg ', "capture_target": "region", "capture_region": [1800, 900, 400, 400]'
record "region across the screen edge, scaled up to what the encoder takes" 160x240 2 ":" 1:80:120:00ff00
case "$CAPTURING" in *"cut to 120x180"*) ;; *) fail "edge region: capturing says \"$CAPTURING\"";; esac

# The green window is covered, moved and then narrowed while it is recorded.
write_cfg ", \"capture_target\": \"window\", \"capture_window\": \"$GREEN\""
win open blue 700 400 300 200 0000ff
record "window, covered, moved and resized" 1280x720 4 \
    "win raise blue; sleep 1; win move green 200 100; sleep 1; win resize green 640 720" \
    1.5:640:360:00ff00 2.5:640:360:00ff00 4.5:20:360:000000 4.5:640:360:00ff00
[ "$CAPTURING" = "green" ] || fail "window: capturing says \"$CAPTURING\", not its title"

write_cfg ", \"capture_target\": \"window\", \"capture_window\": \"$RED\""
record "window closed while recorded" 1920x1080 2 "win close red" 0.5:960:540:ff0000
case "$AFTER" in *closed*) pass "a closed window is reported: \"$AFTER\"";; *) fail "after closing, capturing says \"$AFTER\"";; esac

write_cfg ", \"capture_target\": \"window\", \"capture_window\": \"$RED\""
if start_daemon; then
    GONE=$(capturing)
    case "$GONE" in *closed*) pass "a window from another session is reported gone: \"$GONE\"";; *) fail "a gone window shows as \"$GONE\"";; esac
    stop_daemon
else fail "the daemon did not start for a gone window"; fi

# The cursor is drawn when show_cursor is on: over the green window, the
# region around the pointer is not all green.
win close blue
win pointer 520 460
cat > "$T/cursor.py" <<'PY'
import subprocess, sys
raw = subprocess.run(["ffmpeg", "-v", "error", "-ss", "1", "-i", sys.argv[1], "-frames:v", "1", "-f", "rawvideo", "-pix_fmt", "rgb24", "-"], capture_output=True).stdout
pixels = [tuple(raw[i:i + 3]) for i in range(0, len(raw), 3)]
odd = sum(1 for p in pixels if abs(p[0] - 0) > 40 or abs(p[1] - 255) > 40 or abs(p[2] - 0) > 40)
print(odd)
PY
for cursor in false true; do
    write_cfg ', "capture_target": "region", "capture_region": [480, 420, 80, 80]'
    sed -i "s/\"show_cursor\": false/\"show_cursor\": $cursor/" "$T/home/.config/scythe/config.json"
    rm -f "$OUT"/*.mp4
    if start_daemon; then
        capturing >/dev/null; ipc StartRecording; sleep 2; ipc StopRecording; sleep 2; stop_daemon
        ODD=$(python3 "$T/cursor.py" "$(ls -t "$OUT"/Recording*.mp4 | head -1)")
        echo "NOTE  show_cursor $cursor: $ODD pixels of the region are not the window's green"
        eval "ODD_$cursor=$ODD"
    else
        fail "cursor: the daemon did not answer"; tail -5 "$T/daemon.log"
    fi
done
if [ "${ODD_true:-0}" -gt 20 ] && [ "${ODD_false:-1}" -lt 5 ]; then pass "the cursor is drawn only when shown"; else fail "cursor: ${ODD_false:-?} pixels without it, ${ODD_true:-?} with it"; fi

win quit
if [ "$FAILS" -eq 0 ]; then echo "ALL PASSED"; exit 0; fi
echo "$FAILS FAILED"; echo "--- daemon log ---"; tail -80 "$T/daemon.log"
exit 1
