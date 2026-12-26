#!/usr/bin/env bash
# Checks pausing, saving the last seconds, sound tracks and what a crash
# leaves behind.
#
#   tests/e2e_recording.sh path/to/scythe [mock|screen]
#
# Runs the given binary in a private HOME and runtime directory, with a
# PipeWire of its own that has no real devices: known tones go in, and are
# looked for in the files. "screen" captures the real Wayland screen instead
# of the mock picture. Needs pipewire, wireplumber, pipewire-pulse, ffmpeg and
# python3. Encodes on the GPU.
set -u

BIN=$(readlink -f "${1:?usage: tests/e2e_recording.sh path/to/scythe [mock|screen]}")
SOURCE=${2:-mock}
T=$(mktemp -d /tmp/scythe-rec.XXXXXX)
SND=$T/sound RUN=$T/run OUT=$T/out CONFIG=$T/home/.config/scythe/config.json
mkdir -p "$T/home/.config/scythe" "$RUN" "$OUT" "$SND/run" "$SND/home" \
    "$SND/config/pipewire/pipewire.conf.d" "$SND/config/wireplumber/wireplumber.conf.d"
chmod 700 "$RUN" "$SND/run"

GROUPS_TO_END=""
DPID=""
FAILS=0
cleanup() {
    for group in $DPID $GROUPS_TO_END; do kill -9 -- "-$group" 2>/dev/null; done
    rm -rf "${T:?}"
}
trap cleanup EXIT
pass() { printf 'PASS  %s\n' "$1"; }
fail() { printf 'FAIL  %s\n' "$1"; FAILS=$((FAILS + 1)); }

# ---- a sound server without devices

cat > "$SND/config/pipewire/pipewire.conf.d/devices.conf" <<'C'
context.objects = [
  { factory = adapter args = { factory.name = support.null-audio-sink node.name = "test-out" media.class = "Audio/Sink" audio.position = "FL,FR" object.linger = true } }
  { factory = adapter args = { factory.name = support.null-audio-sink node.name = "test-mic" media.class = "Audio/Source/Virtual" audio.position = "FL,FR" object.linger = true } }
]
C
cat > "$SND/config/wireplumber/wireplumber.conf.d/off.conf" <<'C'
wireplumber.profiles = { main = { monitor.alsa = disabled monitor.alsa-midi = disabled monitor.bluez = disabled monitor.bluez-midi = disabled monitor.v4l2 = disabled monitor.libcamera = disabled } }
C
sound() { exec env -i PATH="$PATH" LANG=C HOME="$SND/home" XDG_RUNTIME_DIR="$SND/run" XDG_CONFIG_HOME="$SND/config" XDG_STATE_HOME="$SND/state" "$@"; }
for program in pipewire wireplumber pipewire-pulse; do
    (sound setsid "$program") > "$SND/$program.log" 2>&1 &
    GROUPS_TO_END="$GROUPS_TO_END $!"
    sleep 1.2
done
(sound pactl info) > /dev/null || { echo "the private sound server did not start"; exit 2; }
for tone in 440 1000; do ffmpeg -v error -f lavfi -i "sine=f=$tone:d=120" -af volume=4 -ac 2 "$SND/$tone.wav"; done
# play <application name> <tone>: sets PLAYER
# The subshell becomes the player, so that ending PLAYER ends it.
play() { (sound pw-play -P "{application.name=\"$1\"}" "$SND/$2.wav") & PLAYER=$!; }

# ---- the recorder

config() { # config <replay on> <more settings>
    cat > "$CONFIG" <<C
{"output_directory": "$OUT", "screenshot_directory": "$OUT", "replay_enabled": $1, "replay_duration_sec": 60,
 "replay_bitrate_kbps": 12000, "record_bitrate_kbps": 12000, "fps": 60, "video_codec": "h264", "audio_mode": "system",
 "audio_codec": "opus", "auto_check_updates": false, "show_replay_notifications": false${2:+, $2}}
C
}
cat > "$T/ipc.py" <<'P'
import json, socket, struct, sys
command = json.loads(sys.argv[2]) if sys.argv[2][0] in '{"' else sys.argv[2]
s = socket.socket(socket.AF_UNIX); s.settimeout(30); s.connect(sys.argv[1])
body = json.dumps(command).encode(); s.sendall(struct.pack("<I", len(body)) + body)
def read(n):
    data = b""
    while len(data) < n:
        part = s.recv(n - len(data))
        if not part: sys.exit("no answer")
        data += part
    return data
answer = json.loads(read(struct.unpack("<I", read(4))[0]))
if len(sys.argv) > 3: print(answer[sys.argv[3]])
elif "Err" in answer: sys.exit(answer["Err"])
P
ipc() { python3 "$T/ipc.py" "$RUN/scythe.sock" "$@"; }
# Stands in for the overlay: writes down the notifications it is sent. Without
# it a real one would be started; SCYTHE_OVERLAY keeps that one off the screen
# of whoever runs this, as there is no compositor in the private directory.
cat > "$T/overlay.py" <<'P'
import json, socket, struct, sys
listener = socket.socket(socket.AF_UNIX); listener.bind(sys.argv[1]); listener.listen(8)
while True:
    connection, _ = listener.accept()
    data = b"".join(iter(lambda: connection.recv(4096), b""))
    if len(data) < 5: continue
    message = json.loads(data[4:])
    toast = message.get("Toast") if isinstance(message, dict) else None
    print("%s: %s" % (toast["title"], toast["text"]) if toast else message, flush=True)
P
setsid python3 "$T/overlay.py" "$RUN/scythe-overlay.sock" > "$T/told" & GROUPS_TO_END="$GROUPS_TO_END $!"
told() { # told <start of a notification>
    for _ in $(seq 30); do grep -q "^$1" "$T/told" && break; sleep 0.1; done
    grep -q "^$1" "$T/told" && pass "the user is told: $(grep "^$1" "$T/told" | tail -1)" || { fail "the user is not told: $1"; cat "$T/told"; }
}
start_daemon() {
    local arguments="daemon --mock" session=()
    if [ "$SOURCE" = screen ]; then
        arguments="daemon"
        session=(XDG_SESSION_TYPE=wayland XDG_CURRENT_DESKTOP="${XDG_CURRENT_DESKTOP:-}" DBUS_SESSION_BUS_ADDRESS="${DBUS_SESSION_BUS_ADDRESS:-unix:path=/run/user/$(id -u)/bus}")
    fi
    # shellcheck disable=SC2086
    env -i PATH="$PATH" LANG=C HOME="$T/home" XDG_RUNTIME_DIR="$RUN" PIPEWIRE_RUNTIME_DIR="$SND/run" PULSE_SERVER="unix:$SND/run/pulse/native" SCYTHE_OVERLAY=wayland \
        "${session[@]}" setsid "$BIN" $arguments >> "$T/daemon.log" 2>&1 &
    DPID=$!
    for _ in $(seq 150); do
        ipc '"PauseRecording"' 2>&1 | grep -q "nothing is being recorded" && return
        sleep 0.2
    done
    fail "the daemon did not start"; tail -20 "$T/daemon.log"; exit 1
}
# Another number of tracks takes a new daemon.
reload_with_other_tracks() {
    ipc '"ReloadConfig"' 2>/dev/null; sleep 2
    for _ in $(seq 50); do ipc '"PauseRecording"' 2>&1 | grep -q "nothing is being" && break; sleep 0.2; done
    DPID=$(pgrep -f "^$BIN daemon" | head -1)
}
newest() { ls -t "$OUT"/"$1"*.mp4 2>/dev/null | head -1; }

# check <label> <file> <seconds from> <to> [track titles, with commas]
cat > "$T/check.py" <<'P'
import json, subprocess, sys
label, path, low, high = sys.argv[1], sys.argv[2], float(sys.argv[3]), float(sys.argv[4])
titles = sys.argv[5].split(",") if len(sys.argv) > 5 and sys.argv[5] else None
apart = float(sys.argv[6]) if len(sys.argv) > 6 else 0.15
def run(*a): return subprocess.run(a, capture_output=True, text=True)
if not path: sys.exit("FAIL  %s: no file" % label)
found = run("ffprobe", "-v", "error", "-show_entries", "stream=index,codec_type,start_time,duration:stream_tags", "-of", "json", path)
if found.returncode: sys.exit("FAIL  %s: unreadable: %s" % (label, found.stderr.strip()[:200]))
streams = json.loads(found.stdout)["streams"]
end = lambda s: float(s.get("start_time", 0)) + float(s.get("duration", 0))
video, sound = [[s for s in streams if s["codec_type"] == kind] for kind in ("video", "audio")]
wrong = []
def packets(index, field):
    text = run("ffprobe", "-v", "error", "-select_streams", str(index), "-show_entries", "packet=" + field, "-of", "csv=p=0", path).stdout.split()
    return [line.split(",")[0] for line in text]
def gap(index):
    times = sorted(float(t) for t in packets(index, "pts_time"))
    return max([(round((b - a) * 1000), round(a, 1)) for a, b in zip(times, times[1:])] or [(0, 0)])
if not low <= end(video[0]) <= high: wrong.append("expected %g to %g s" % (low, high))
apart_ms = [round((end(s) - end(video[0])) * 1000) for s in sound]
if not sound or any(abs(ms) > apart * 1000 for ms in apart_ms): wrong.append("sound and picture end apart")
if "K" not in packets(video[0]["index"], "flags")[0]: wrong.append("no keyframe first")
errors = [l for l in run("ffmpeg", "-v", "error", "-i", path, "-map", "0", "-f", "null", "-").stderr.splitlines() if l.strip()]
if errors: wrong.append("%d decode errors: %s" % (len(errors), errors[0][:100]))
gaps = [gap(s["index"]) for s in video + sound]
# On a busy machine a few frames can be missing anywhere. A pause would leave
# a second or more.
if gaps[0][0] > 250 or any(length > 25 for length, _ in gaps[1:]): wrong.append("a gap")
gaps = ", ".join("%d at %g s" % found if found[0] > 25 else "%d" % found[0] for found in gaps)
names = [s.get("tags", {}).get("name") or s.get("tags", {}).get("title") for s in sound]
if titles and names != titles: wrong.append("titles are %s" % names)
text = "%s: video %.2f s, sound ends %s ms from it, longest steps %s ms, %d decode errors%s" % (label, end(video[0]), apart_ms, gaps, len(errors), ", tracks %s" % names if titles else "")
print(("FAIL  %s: %s" % (text, "; ".join(wrong))) if wrong else "PASS  " + text)
sys.exit(bool(wrong))
P
check() { python3 "$T/check.py" "$@" || FAILS=$((FAILS + 1)); }

cat > "$T/stream.py" <<'P'
import json, subprocess, sys
def run(*a): return subprocess.run(a, capture_output=True, text=True)
def packets(kind, field):
    return [x.split(",")[0] for x in run("ffprobe", "-v", "error", "-select_streams", kind, "-show_entries", "packet=" + field, "-of", "csv=p=0", sys.argv[1]).stdout.split()]
kinds = [s["codec_type"] + " " + s["codec_name"] for s in json.loads(run("ffprobe", "-v", "error", "-show_entries", "stream=codec_type,codec_name", "-of", "json", sys.argv[1]).stdout or "{}").get("streams", [])]
if len(kinds) < 2: sys.exit("FAIL  what the server got: %s" % kinds)
video, sound = [sorted(float(t) for t in packets(kind, "pts_time")) for kind in ("v:0", "a:0")]
step = lambda t: round(max(b - a for a, b in zip(t, t[1:])) * 1000)
errors = [l for l in run("ffmpeg", "-v", "error", "-i", sys.argv[1], "-f", "null", "-").stderr.splitlines() if l.strip()]
length = video[-1] - video[0]
text = "the server got %s: %.2f s, sound ends %d ms from the picture, longest steps %d and %d ms, %d decode errors" % (kinds, length, (sound[-1] - video[-1]) * 1000, step(video), step(sound), len(errors))
# 11 s or more: 2 before, 8 with the recording and its pause, and the check of its file.
good = len(kinds) == 2 and length > 10.5 and abs(sound[-1] - video[-1]) < 0.2 and step(video) < 250 and step(sound) < 60 and "K" in packets("v:0", "flags")[0] and not errors
print(("PASS  " if good else "FAIL  ") + text)
sys.exit(not good)
P

# loudness of a tone in a part of a track: level <file> <track> <tone> <from> <seconds>
level() {
    ffmpeg -hide_banner -ss "$4" -t "$5" -i "$1" -map "0:a:$2" -af "bandpass=f=$3:width_type=h:w=60,bandpass=f=$3:width_type=h:w=60,bandpass=f=$3:width_type=h:w=60,volumedetect" -f null - 2>&1 |
        sed -n 's/.*mean_volume: \(-\?[0-9.]*\).*/\1/p' | cut -d. -f1
}
hears() { # hears <label> <file> <track> <tone> <from> <seconds> <yes|no>
    local db; db=$(level "$2" "$3" "$4" "$5" "$6"); db=${db:--99}
    if { [ "$7" = yes ] && [ "$db" -gt -35 ]; } || { [ "$7" = no ] && [ "$db" -lt -55 ]; }; then pass "$1 ($db dB)"; else fail "$1: $4 Hz at $db dB"; fi
}

config false
play Music 440; MUSIC=$PLAYER
start_daemon

echo "--- a recording with two pauses"
ipc '"StartRecording"'; sleep 4
ipc '"PauseRecording"'; sleep 1; BEFORE=$(ipc '"GetStatus"' recording_duration_sec); sleep 2
[ "$(ipc '"GetStatus"' is_paused)" = True ] && [ "$(ipc '"GetStatus"' recording_duration_sec)" = "$BEFORE" ] && pass "the duration stands still at $BEFORE s" || fail "the duration of a paused recording runs"
ipc '"ResumeRecording"'; sleep 4.3
ipc '"TogglePause"'; sleep 2.7
ipc '"TogglePause"'; sleep 4
ipc '"StopRecording"'
check "two pauses, 12.3 s recorded" "$(newest Recording)" 11.7 12.7

echo "--- stopped while paused"
ipc '"StartRecording"'; sleep 3; ipc '"PauseRecording"'; sleep 3; ipc '"StopRecording"'
check "stopped while paused after 3 s" "$(newest Recording)" 2.6 3.3

echo "--- the last 10 seconds"
ipc '{"SetReplay": true}' && grep -q '"replay_enabled": true' "$CONFIG" && pass "replay is on, in the settings too" || fail "SetReplay"
sleep 16
HELD=$(ipc '"GetStatus"' replay_buffered_sec)
[ "$HELD" -ge 13 ] && [ "$HELD" -le 17 ] && pass "$HELD s are buffered" || fail "$HELD s are buffered after 16 s"
ipc '{"SaveReplayLast": 10}'
check "last 10 s" "$(newest Replay)" 9.8 11.1
sleep 1.1; ipc '"SaveReplay"'
# It grew while the last file was checked.
check "whole replay" "$(newest Replay)" 14 26
ipc '{"SetReplay": false}'

echo "--- two tracks, one of them an application that comes and goes"
config false '"audio_tracks": [{"name": "Game", "sources": [{"App": "test game"}]}, {"name": "Everything", "sources": ["System"]}]'
reload_with_other_tracks
ipc '"StartRecording"'; sleep 3
play "Test Game" 1000; GAME=$PLAYER; sleep 3; kill "$GAME"; sleep 3
play "Test Game" 1000; GAME=$PLAYER; sleep 3
ipc '"PauseRecording"'; sleep 2; ipc '"ResumeRecording"'; sleep 2
LIST=$(sound "$BIN" --list-audio)
for name in '"App": "Test Game"' '"App": "Music"' '"Device": "test-out.monitor"' '"Device": "test-mic"'; do
    grep -q "$name" <<< "$LIST" && pass "listed: $name" || fail "not listed: $name"
done
ipc '"StopRecording"'; F=$(newest Recording)
check "two tracks" "$F" 13.3 14.7 "Game,Everything"
hears "the game is silent before it starts" "$F" 0 1000 0.5 2 no
hears "the game is heard" "$F" 0 1000 4 1.5 yes
hears "it is silent when it is gone" "$F" 0 1000 7 1.5 no
hears "it is heard again after a restart" "$F" 0 1000 10 1.5 yes
hears "nothing else is in its track" "$F" 0 440 4 8 no
hears "the other track has the music" "$F" 1 440 1 10 yes
hears "and the game" "$F" 1 1000 4 1.5 yes
kill -0 "$GAME" 2>/dev/null && pass "the game plays on after the recording" || fail "the game was stopped by the recording"

echo "--- killed in the middle of a recording"
config false
reload_with_other_tracks
ipc '"StartRecording"'; sleep 8.5
kill -9 "$DPID"; sleep 0.5; F=$(newest Recording)
ffprobe -v error "$F" 2>/dev/null && pass "the file can be opened as the crash left it" || fail "the file cannot be opened"
start_daemon
for _ in $(seq 50); do grep -q "which was cut off\|stays as it is" "$T/daemon.log" && break; sleep 0.2; done
grep "which was cut off\|stays as it is" "$T/daemon.log"
# The end of picture and sound were not written at the same moment.
check "8.5 s recovered" "$F" 6.5 8.8 "" 1.1
told "RECORDING: Recovered"
[ -z "$(ls "$T/home/.local/state/scythe/unfinished")" ] && pass "it is not repaired again next time" || fail "the note is still there"
ls "$OUT" | grep -v "mp4$" && fail "left something in the folder"

echo "--- a livestream, with a recording that is paused meanwhile"
# serve <file>: takes one stream and writes it to a file. Sets SERVER.
serve() {
    setsid ffmpeg -v error -y -listen 1 -f flv -i "rtmp://127.0.0.1:$PORT/live/test" -map 0 -c copy "$1" > "$T/server.log" 2>&1 & SERVER=$!
    GROUPS_TO_END="$GROUPS_TO_END $SERVER"
    sleep 1
}
PORT=$(python3 -c 'import socket; s = socket.socket(); s.bind(("127.0.0.1", 0)); print(s.getsockname()[1])')
config false '"audio_tracks": [{"name": "Music", "sources": ["System"]}, {"name": "Voice", "sources": ["Microphone"]}], "stream_url": "rtmp://127.0.0.1:'"$PORT"'/live/", "stream_key": "test"'
reload_with_other_tracks
ANSWER=$(ipc '"StartStreaming"' 2>&1) && fail "a stream without a server is said to run" || pass "without a server: $ANSWER"
[ "$(ipc '"GetStatus"' is_streaming)" = False ] || sleep 1
[ "$(ipc '"GetStatus"' is_streaming)" = False ] && pass "and it is not shown as running" || fail "it is shown as running"
serve "$T/stream.mkv"
ANSWER=$(ipc '"StartStreaming"' 2>&1) && pass "connected" || fail "did not connect: $ANSWER"
sleep 2; ipc '"StartRecording"'; sleep 3; ipc '"PauseRecording"'; sleep 3; ipc '"ResumeRecording"'; sleep 2; ipc '"StopRecording"'
check "the recording leaves out the pause" "$(newest Recording)" 4.6 5.7 "Music,Voice"
sleep 1; ipc '"StopStreaming"'
for _ in $(seq 50); do kill -0 "$SERVER" 2>/dev/null || break; sleep 0.1; done
kill -0 "$SERVER" 2>/dev/null && fail "the server was not told that the stream is over" || pass "the server saw the stream end"
python3 "$T/stream.py" "$T/stream.mkv" || FAILS=$((FAILS + 1))

echo "--- the server goes away"
serve "$T/lost.mkv"
ipc '"StartStreaming"' || fail "did not connect again"
sleep 3; kill -9 "$SERVER"
for i in $(seq 100); do [ "$(ipc '"GetStatus"' is_streaming)" = False ] && break; sleep 0.1; done
[ "$(ipc '"GetStatus"' is_streaming)" = False ] && pass "noticed after $((i / 10)) s" || fail "the stream is still shown as running after 10 s"
told "LIVESTREAM: The connection to the server was lost"

ipc '"StopDaemon"'; sleep 1
kill "$GAME" "$MUSIC" 2>/dev/null
grep -iE "panick|error" "$T/daemon.log" | grep -vi "decode errors" | head -5
if [ "$FAILS" -eq 0 ]; then echo "ALL PASSED"; exit 0; fi
echo "$FAILS FAILED"; echo "--- daemon log ---"; tail -60 "$T/daemon.log"
exit 1
