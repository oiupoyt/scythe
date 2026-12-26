#!/usr/bin/env bash
# Starts the daemon in every way a desktop, or the lack of one, can start it.
#
#   tests/launch.sh path/to/scythe
#
# Everything runs in private folders and on a private D-Bus, with nothing from
# the user's session. Needs dbus-daemon, python3 with dbus and gi, and ffprobe.
# The X11 checks need Xvfb and are skipped without it.
set -u
BIN=$(readlink -f "${1:?usage: tests/launch.sh path/to/scythe}")
HERE=$(dirname "$(readlink -f "$0")")
T=$(mktemp -d /tmp/scythe-launch.XXXXXX)
FAILS=0
PIDS=()

pass() { printf 'PASS  %s\n' "$1"; }
fail() { printf 'FAIL  %s\n' "$1"; FAILS=$((FAILS + 1)); [ -f "$R/log" ] && sed 's/^/      | /' "$R/log" | tail -15; }
stop_all() { for p in "${PIDS[@]}"; do kill -9 -- "-$p"; wait "$p"; done 2>/dev/null; PIDS=(); }
trap 'stop_all; rm -rf "${T:?}"' EXIT

cat > "$T/bus.conf" <<'C'
<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN" "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig><type>session</type><listen>unix:tmpdir=/tmp</listen><auth>EXTERNAL</auth>
<policy context="default"><allow send_destination="*" eavesdrop="true"/><allow eavesdrop="true"/><allow own="*"/></policy></busconfig>
C
cat > "$T/ipc.py" <<'P'
import json, socket, struct, sys
s = socket.socket(socket.AF_UNIX); s.settimeout(20); s.connect(sys.argv[1])
b = json.dumps(sys.argv[2]).encode(); s.sendall(struct.pack("<I", len(b)) + b)
n = struct.unpack("<I", s.recv(4))[0]; d = b""
while len(d) < n: d += s.recv(n - len(d))
d = json.loads(d)
print(d if len(sys.argv) < 4 else d.get(sys.argv[3]))
P

# scene <name>: fresh folders and a fresh bus for the next daemon.
scene() {
    stop_all
    R=$T/$1; mkdir -p "$R/home" "$R/run"; chmod 700 "$R/run"
    setsid dbus-daemon --config-file="$T/bus.conf" --nofork --print-address=1 > "$R/bus" & PIDS+=($!)
    for _ in $(seq 50); do [ -s "$R/bus" ] && break; sleep 0.05; done
    BUS=$(head -1 "$R/bus")
}
portal() { DBUS_SESSION_BUS_ADDRESS=$BUS setsid python3 "$HERE/fake_portal.py" "$R/portal" "$1" & PORTAL=$!; PIDS+=($PORTAL); wait_for "grep -q up $R/portal"; }
# daemon [VAR=value ...] [-- arguments]
daemon() {
    local vars=()
    while [ $# -gt 0 ] && [ "$1" != -- ]; do vars+=("$1"); shift; done
    [ $# -gt 0 ] && shift
    env -i PATH="$PATH" LANG=C HOME="$R/home" XDG_RUNTIME_DIR="$R/run" DBUS_SESSION_BUS_ADDRESS="$BUS" SCYTHE_ENCODER=software "${vars[@]}" \
        setsid "$BIN" daemon "$@" >> "$R/log" 2>&1 & D=$!; PIDS+=($D)
    wait_for "[ -S $R/run/scythe.sock ]"
}
wait_for() { for _ in $(seq 100); do eval "$1" 2>/dev/null && return 0; sleep 0.1; done; return 1; }
ask() { python3 "$T/ipc.py" "$R/run/scythe.sock" "$@" 2>&1 | tail -1; }
problem() { ask GetStatus problem; }
says() { problem | grep -qi "$1"; }
starts() { grep -c '^start' "$R/portal"; }

# expect <what> <command>
expect() { if eval "$2"; then pass "$1"; else fail "$1 (problem: $(problem))"; fi; }

scene empty
daemon
expect "started before the desktop, it stays and says so" "wait_for 'says desktop'"
expect "a recording is refused with that reason" "ask StartRecording | grep -qi desktop"

scene no-portal
daemon XDG_SESSION_TYPE=wayland
expect "without a portal it stays and says so" "wait_for 'says xdg-desktop-portal'"
sleep 4
portal cancel
expect "a portal that starts late is found" "wait_for '[ \$(starts) -ge 1 ]'"
expect "a cancelled dialog is a reason" "wait_for 'says cancel'"
sleep 4
expect "a cancelled dialog does not come back by itself" "[ \$(starts) = 1 ]"
expect "saving a replay does not bring it back" "ask SaveReplay | grep -qi cancel && [ \$(starts) = 1 ]"
expect "starting a recording asks once more" "ask StartRecording | grep -qi cancel && [ \$(starts) = 2 ]"

scene open-dialog
portal wait
daemon XDG_SESSION_TYPE=wayland
wait_for "[ \$(starts) = 1 ]"
kill -TERM "$D"
expect "it quits while the dialog is open" "for _ in \$(seq 30); do kill -0 $D 2>/dev/null || break; sleep 0.1; done; ! kill -0 $D 2>/dev/null"

scene token
portal share
daemon XDG_SESSION_TYPE=wayland
wait_for "[ \$(starts) -ge 1 ]"; sleep 1
kill -9 "$D"; rm -f "$R/run/scythe.sock"
daemon XDG_SESSION_TYPE=wayland
wait_for "[ \$(grep -c select $R/portal) -ge 2 ]"
expect "the choice is remembered" "grep -q 'select persist=2 token=token-' $R/portal"

scene tty
portal wait
python3 -c 'import socket, sys, time; s = socket.socket(socket.AF_UNIX); s.bind(sys.argv[1]); s.listen(); time.sleep(60)' "$R/run/wayland-1" & PIDS+=($!)
wait_for "[ -S $R/run/wayland-1 ]"
daemon XDG_SESSION_TYPE=tty WAYLAND_DISPLAY="$R/run/wayland-1" DISPLAY=:987
expect "a compositor started from a tty is Wayland" "wait_for '[ \$(starts) -ge 1 ]'"

scene encoder
daemon SCYTHE_ENCODER=none -- --mock
expect "without an encoder it stays and says so" "wait_for 'says encoder'"
expect "a recording is refused with that reason" "ask StartRecording | grep -qi encoder"

scene readonly
mkdir -p "$R/home/.config/scythe"; mkdir "$R/locked"; chmod 500 "$R/locked"
echo "{\"output_directory\": \"$R/locked\"}" > "$R/home/.config/scythe/config.json"
daemon -- --mock
if [ "$(id -u)" != 0 ]; then
    expect "a folder without permission is a reason in words" "ask StartRecording | grep -q 'Permission denied'"
fi

# client [VAR=value ...] -- arguments: the command line, next to that daemon.
client() {
    local vars=()
    while [ "$1" != -- ]; do vars+=("$1"); shift; done; shift
    env -i PATH="$PATH" LANG=C HOME="$R/home" XDG_RUNTIME_DIR="$R/run" DBUS_SESSION_BUS_ADDRESS="$BUS" "${vars[@]}" timeout 20 "$BIN" "$@" >> "$R/log" 2>&1
}
size_of() { ffprobe -v error -show_entries stream=codec_name,width,height -of csv=p=0 "$R/home/Pictures/Screenshots/"* 2>&1; }

scene picture
daemon -- --mock
wait_for '[ "$(problem)" = None ]'
client XDG_SESSION_TYPE=wayland -- --screenshot
expect "a screenshot comes from the recorder's own capture" "size_of | grep -qx png,1920,1080"
rm -rf "$R/home/Pictures"
echo '{"screenshot_format": "jpg", "replay_enabled": false}' > "$R/home/.config/scythe/config.json"
client -- --reload; sleep 1
client XDG_SESSION_TYPE=wayland -- --screenshot
expect "a JPEG while nothing is recorded, too" "size_of | grep -qx mjpeg,1920,1080"

scene picture-portal
portal cancel
ffmpeg -v error -f lavfi -i color=red:s=320x200 -frames:v 1 "$R/portal picture.png"
client XDG_SESSION_TYPE=wayland -- --screenshot
expect "without a recorder the screenshot comes from the portal" "size_of | grep -qx png,320,200"
expect "without a dialog" "grep -q 'screenshot interactive=False' $R/portal"

if command -v Xvfb >/dev/null; then
    scene x11
    setsid Xvfb :987 -screen 0 1280x720x24 >/dev/null 2>&1 & PIDS+=($!)
    wait_for "[ -S /tmp/.X11-unix/X987 ]"
    daemon DISPLAY=:987
    ask StartRecording >/dev/null; sleep 3; ask StopRecording >/dev/null
    F=$(find "$R/home" -name 'Recording*.mp4' | head -1)
    client DISPLAY=:987 -- --screenshot
    expect "an X11 screenshot needs no other program" "size_of | grep -qx png,1280,720"
    expect "X11 without a session type records" "[ -n '$F' ] && ffprobe -v error -show_entries stream=width,height -of csv=p=0 '$F' | grep -q 1280,720"
else
    echo "NOTE  no Xvfb: X11 not checked"
fi

if [ "$FAILS" = 0 ]; then echo "ALL PASSED"; else echo "$FAILS FAILED"; exit 1; fi
