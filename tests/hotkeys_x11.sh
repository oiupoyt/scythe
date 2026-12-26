#!/usr/bin/env bash
# Checks the global hotkeys on a real X server without a screen.
#
#   tests/hotkeys_x11.sh path/to/scythe
#
# Needs Xvfb and xdotool. Nothing reaches the display of the user.
set -u
BIN=${1:?usage: tests/hotkeys_x11.sh path/to/scythe}
. "$(dirname "$0")/hotkeys_common.sh"

exec {number}<> "$T/display"
Xvfb -displayfd $number -screen 0 640x480x24 -nolisten tcp > "$T/xvfb.log" 2>&1 &
PIDS+=($!)
for _ in $(seq 1 50); do [ -s "$T/display" ] && break; sleep 0.1; done
export DISPLAY=:$(tr -d '\n' < "$T/display")
unset WAYLAND_DISPLAY
[ "$DISPLAY" != ":" ] || { echo "Xvfb did not start"; cat "$T/xvfb.log"; exit 2; }

write_cfg "Ctrl+Shift+M" "Alt+N"
start_scythe "$T/log" DISPLAY="$DISPLAY"
wait_for "using X11" "$T/log" || { fail "Scythe does not use X11"; finish; }
sleep 0.5

expect "a hotkey is heard" 1 xdotool key ctrl+shift+m
expect "another one too" 1 xdotool key alt+n
expect "with one modifier too many it is not" 0 xdotool key ctrl+alt+n
expect "the key alone is not" 0 xdotool key n
xdotool key Caps_Lock
expect "with Caps Lock on" 1 xdotool key ctrl+shift+m
xdotool key Num_Lock
expect "with Caps Lock and Num Lock on" 1 xdotool key alt+n
xdotool key Caps_Lock
expect "with Num Lock on" 1 xdotool key ctrl+shift+m
xdotool key Num_Lock
hold() { xdotool keydown alt keydown n; sleep 1.5; xdotool keyup n keyup alt; }
expect "held for 1.5 s it is one press" 1 hold

cp "$T/home/.config/scythe/config.json" "$T/kept.json"
start_scythe "$T/second.log" DISPLAY="$DISPLAY"
if wait_for "Another program has this key" "$T/second.log"; then pass "a key another program has is reported"; else fail "a key another program has is not reported"; fi

write_cfg "Ctrl+Shift+F9" "Alt+N"
sleep 2
expect "a changed hotkey is heard" 1 xdotool key ctrl+shift+F9
expect "the old one is not" 0 xdotool key ctrl+shift+m
finish
