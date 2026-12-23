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
# The daemon runs in its own process group (setsid), which also holds any
# daemon it restarts itself into. Cleanup kills the whole group, so a run
# that fails never leaves a recorder behind on the real sound server.
cleanup() {
    [ -n "$DPID" ] && kill -9 -- "-$DPID" 2>/dev/null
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
        # Up to 0.15 s is normal: a replay is saved while the encoder still
        # holds a few frames. Broken sync showed as seconds.
        if abs(v_end - a_end) > 0.25:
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
    setsid "$BIN" daemon --mock > "$T/daemon.log" 2>&1 &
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
# Its audio helper may take a moment longer to exit.
for _ in $(seq 1 20); do pgrep -g "$DPID" >/dev/null 2>&1 || break; sleep 0.1; done
LEFT=$(pgrep -g "$DPID" -a 2>/dev/null | cut -c1-80)
if [ -n "$LEFT" ]; then fail "still running after SIGTERM: $LEFT"; fi
check_file "recording finalized by SIGTERM" "$(newest Recording)" 2.5 5.0
if [ -e "$SOCK" ]; then fail "socket left behind after exit"; else pass "socket removed on exit"; fi

NOW_SUM=$( [ -f "$REAL_CFG" ] && sha256sum "$REAL_CFG" | cut -d' ' -f1 || echo none )
if [ "$NOW_SUM" = "$REAL_CFG_SUM" ]; then pass "real config untouched"; else fail "the real config changed during the test"; fi

# With every core busy, parec falls behind and recordings lose sound at the
# end on any build.
LOAD=$(cut -d. -f1 /proc/loadavg)
[ "$LOAD" -lt "$(nproc)" ] || echo "NOTE  the machine is busy (load $LOAD on $(nproc) threads): length and sync checks may fail"
[ "$AUDIO" = 1 ] || echo "NOTE  no sound server reachable: audio checks skipped"
if [ "$FAILS" -eq 0 ]; then echo "ALL PASSED"; exit 0; fi
echo "$FAILS FAILED"; echo "--- daemon log ---"; cat "$T/daemon.log"
exit 1
