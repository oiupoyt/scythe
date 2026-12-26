#!/usr/bin/env bash
# Checks the global hotkeys on a real Sway without a screen.
#
#   tests/hotkeys_sway.sh path/to/scythe
#
# Needs sway and python3. Nothing reaches the session of the user.
set -u
BIN=${1:?usage: tests/hotkeys_sway.sh path/to/scythe}
HERE=$(cd "$(dirname "$0")" && pwd)
. "$HERE/hotkeys_common.sh"

# The user has the second key for something else.
cat > "$T/sway.conf" <<CONF
output * resolution 640x480
bindsym Mod1+n exec touch $T/users-own
CONF
env -i PATH="$PATH" HOME="$T/home" XDG_RUNTIME_DIR="$RUN" WLR_BACKENDS=headless WLR_LIBINPUT_NO_DEVICES=1 WLR_RENDERER=pixman \
    setsid sway -c "$T/sway.conf" > "$T/sway.log" 2>&1 &
PIDS+=($!)
for _ in $(seq 1 100); do ls "$RUN"/sway-ipc.*.sock >/dev/null 2>&1 && ls "$RUN"/wayland-? >/dev/null 2>&1 && break; sleep 0.1; done
SOCKET=$(ls "$RUN"/sway-ipc.*.sock 2>/dev/null | head -1)
SCREEN=$(basename "$(ls "$RUN"/wayland-? 2>/dev/null | head -1)")
[ -n "$SOCKET" ] || { echo "Sway did not start"; cat "$T/sway.log"; exit 2; }
press() { XDG_RUNTIME_DIR="$RUN" WAYLAND_DISPLAY="$SCREEN" python3 "$HERE/press_keys.py" "$@"; }

write_cfg "Ctrl+Shift+M" "Alt+N"
start_scythe "$T/log" SWAYSOCK="$SOCKET" WAYLAND_DISPLAY="$SCREEN" XDG_SESSION_TYPE=wayland
wait_for "using Sway" "$T/log" || { fail "Scythe does not use Sway"; finish; }
sleep 0.5

expect "a hotkey is heard" 1 press ctrl shift m
expect "the key alone is not" 0 press m
expect "held for 1.5 s it is one press" 1 press --hold 1.5 ctrl shift m
expect "a key the user bound is theirs" 0 press alt n
[ -e "$T/users-own" ] && pass "and still does what they want" || fail "their own bind is gone"

SWAYSOCK=$SOCKET swaymsg reload >/dev/null
sleep 1
expect "after a reload it is heard again" 1 press ctrl shift m

write_cfg "Ctrl+Shift+F9" ""
sleep 2
expect "a changed hotkey is heard" 1 press ctrl shift f9
expect "the old one is not" 0 press ctrl shift m

kill -TERM -- "-${PIDS[1]}"
sleep 1
before=$(presses)
press ctrl shift f9
[ "$(presses)" = "$before" ] && pass "nothing is left behind" || fail "still heard after the end"

# No portal here, so nothing can be recorded. The hotkeys work all the same.
cp "$T/log" "$T/first.log"
write_cfg "Ctrl+Shift+M" ""
SESSION=(PATH="$PATH" LANG=C HOME="$T/home" XDG_RUNTIME_DIR="$RUN" DBUS_SESSION_BUS_ADDRESS="unix:path=$RUN/no-bus"
    SWAYSOCK="$SOCKET" WAYLAND_DISPLAY="$SCREEN" XDG_SESSION_TYPE=wayland)
env -i "${SESSION[@]}" setsid "$BIN" daemon > "$T/log" 2>&1 &
PIDS+=($!)
wait_for "Cannot record" "$T/log" || fail "the recorder has no problem without a portal"
wait_for "using Sway" "$T/log" || fail "the recorder does not use Sway"
sleep 0.5
expect "a recorder that cannot record hears hotkeys" 1 press ctrl shift m
write_cfg "Ctrl+Shift+F9" ""
env -i "${SESSION[@]}" "$BIN" --reload
sleep 1
expect "and changed ones" 1 press ctrl shift f9
expect "and no longer the old one" 0 press ctrl shift m
finish
