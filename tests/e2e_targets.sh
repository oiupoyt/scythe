#!/usr/bin/env bash
# End-to-end check of what is captured, with the mock capture source.
#
#   tests/e2e_targets.sh path/to/scythe
#
# Records a region of the mock's colour bars and compares the pixels of the
# recording with the bars that should be in it, once with the colour
# conversion on the GPU (where VAAPI works) and once on the CPU. Then records
# a mock window that changes size and checks that the recording keeps one
# size, letterboxed, from one daemon. Runs in a private HOME and runtime
# directory, like e2e_mock.sh. Needs ffmpeg, ffprobe and python3.
set -u

BIN=$(readlink -f "${1:?usage: tests/e2e_targets.sh path/to/scythe}")
[ -x "$BIN" ] || { echo "not executable: $BIN"; exit 2; }
for tool in ffmpeg ffprobe python3; do
    command -v "$tool" >/dev/null || { echo "missing tool: $tool"; exit 2; }
done

T=$(mktemp -d /tmp/scythe-targets.XXXXXX)
RUN=$T/run
OUT=$T/out
SOCK=$RUN/scythe.sock
mkdir -p "$T/home/.config/scythe" "$RUN" "$OUT"
chmod 700 "$RUN"
REAL_RUN=${XDG_RUNTIME_DIR:-/run/user/$(id -u)}
case "$RUN" in "$REAL_RUN"*) echo "refusing: test runtime dir is inside the real one"; exit 2;; esac

DPID=""
FAILS=0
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
s = socket.socket(socket.AF_UNIX); s.settimeout(5); s.connect(sock)
body = json.dumps(cmd).encode(); s.sendall(struct.pack("<I", len(body)) + body)
if cmd == "GetStatus":
    hdr = s.recv(4); n = struct.unpack("<I", hdr)[0]; buf = b""
    while len(buf) < n: buf += s.recv(n - len(buf))
    print(json.loads(buf.decode()).get("capturing", ""))
PY
ipc() { python3 "$T/ipc.py" "$SOCK" "$1"; }

# Checks a recording against what should be in it. Prints what differs.
cat > "$T/pixels.py" <<'PY'
import json, subprocess, sys
f, kind = sys.argv[1], sys.argv[2]
def run(*a): return subprocess.run(a, capture_output=True)
streams = json.loads(run("ffprobe", "-v", "error", "-select_streams", "v:0", "-show_entries",
                         "stream=width,height", "-of", "json", f).stdout)["streams"]
w, h = streams[0]["width"], streams[0]["height"]
sizes = set(run("ffprobe", "-v", "error", "-select_streams", "v:0", "-show_entries", "frame=width,height",
                "-of", "csv=p=0", f).stdout.decode().split())
def frame(at):
    raw = run("ffmpeg", "-v", "error", "-ss", str(at), "-i", f, "-frames:v", "1", "-f", "rawvideo", "-pix_fmt", "rgb24", "-").stdout
    if len(raw) != w * h * 3: sys.exit("no frame at %s s" % at)
    return lambda x, y: tuple(raw[(y * w + x) * 3:(y * w + x) * 3 + 3])
def near(got, want, tolerance=24): return all(abs(a - b) <= tolerance for a, b in zip(got, want))
problems = []
if kind == "region":
    # Region (250, 10, 501, 301) of the mock's bars, which are 240 px wide:
    # rounded to 500x300, it shows the end of bar 1, bar 2 and the start of bar 3.
    if (w, h) != (500, 300): problems.append("size %dx%d, not 500x300" % (w, h))
    else:
        px = frame(1.0)
        for x, want, name in [(115, (235, 235, 16), "yellow"), (350, (16, 235, 235), "cyan"), (485, (16, 235, 16), "green")]:
            for y in (5, 150, 295):
                if not near(px(x, y), want): problems.append("%s expected at %d,%d, got %s" % (name, x, y, px(x, y)))
        # The bar edges fall where the region puts them: 230 and 470.
        for x, left, right in [(230, (235, 235, 16), (16, 235, 235)), (470, (16, 235, 235), (16, 235, 16))]:
            if not (near(px(x - 4, 150), left) and near(px(x + 4, 150), right)):
                problems.append("bar edge not at x=%d: %s | %s" % (x, px(x - 4, 150), px(x + 4, 150)))
elif kind == "window":
    if (w, h) != (1280, 720): problems.append("size %dx%d, not 1280x720" % (w, h))
    if len(sizes) != 1: problems.append("frames of several sizes: %s" % sorted(sizes))
    early, late = frame(0.5), frame(3.0)
    # 1280x720 fills the canvas; 901x701 is letterboxed: bars 0..178 and 1102..1280.
    if near(early(40, 100), (0, 0, 0), 20): problems.append("the full-size window has a black bar")
    if not near(late(40, 100), (0, 0, 0), 20): problems.append("no black bar beside the resized window: %s" % (late(40, 100),))
    if not near(late(1240, 100), (0, 0, 0), 20): problems.append("no black bar on the right: %s" % (late(1240, 100),))
    if not near(late(200, 100), (235, 235, 235)): problems.append("the resized window is not where it should be: %s" % (late(200, 100),))
print("; ".join(problems) if problems else "ok %dx%d" % (w, h))
sys.exit(1 if problems else 0)
PY

write_cfg() {  # write_cfg <extra json>
    cat > "$T/home/.config/scythe/config.json" <<EOF
{"output_directory": "$OUT", "screenshot_directory": "$OUT",
 "replay_enabled": false, "record_bitrate_kbps": 20000, "fps": 60, "video_codec": "h264",
 "audio_mode": "muted", "auto_check_updates": false, "show_replay_notifications": false $1}
EOF
}

start_daemon() {  # start_daemon <extra env>
    env -i PATH="$PATH" LANG=C HOME="$T/home" XDG_RUNTIME_DIR="$RUN" $1 \
        setsid "$BIN" daemon --mock >> "$T/daemon.log" 2>&1 &
    DPID=$!
    for _ in $(seq 1 100); do
        [ -S "$SOCK" ] && ipc GetStatus >/dev/null 2>&1 && return 0
        sleep 0.1
    done
    return 1
}

stop_daemon() {
    kill -TERM "$DPID" 2>/dev/null
    for _ in $(seq 1 50); do kill -0 "$DPID" 2>/dev/null || break; sleep 0.1; done
    kill -9 -- "-$DPID" 2>/dev/null
    DPID=""
    rm -f "$SOCK"
}

newest() { ls -t "$OUT"/Recording*.mp4 2>/dev/null | head -1; }

record() {  # record <label> <kind> <seconds> <extra env>
    local label=$1 kind=$2 secs=$3 env=$4 file result
    rm -f "$OUT"/*.mp4
    if ! start_daemon "$env"; then fail "$label: daemon did not answer"; return; fi
    local pid=$DPID shown
    for _ in $(seq 60); do shown=$(ipc GetStatus 2>/dev/null); [ -n "$shown" ] && break; sleep 0.1; done
    ipc StartRecording; sleep "$secs"; ipc StopRecording; sleep 2
    kill -0 "$pid" 2>/dev/null || fail "$label: the daemon was replaced while recording"
    stop_daemon
    file=$(newest)
    if [ -z "$file" ]; then fail "$label: no file written"; return; fi
    if result=$(python3 "$T/pixels.py" "$file" "$kind"); then pass "$label: $result, capturing \"$shown\""; else fail "$label: $result"; fi
}

write_cfg ', "capture_target": "region", "capture_region": [250, 10, 501, 301]'
record "region, GPU conversion" region 3 ""
record "region, CPU conversion" region 3 "SCYTHE_CPU_CONVERSION=1"

write_cfg ', "capture_target": "window"'
record "window resized while recorded" window 5 ""

if [ "$FAILS" -eq 0 ]; then echo "ALL PASSED"; exit 0; fi
echo "$FAILS FAILED"; echo "--- daemon log ---"; tail -60 "$T/daemon.log"
exit 1
