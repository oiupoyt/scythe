#!/usr/bin/env bash
# Logs in and out of real desktops with the recorder running as a service.
#
#   tests/desktop.sh path/to/scythe
#
# For a throwaway machine with systemd: it installs Scythe for the user it
# runs as. Needs Xvfb, sway, swaybg, xdg-desktop-portal-wlr, pipewire,
# wireplumber and ffmpeg. Nothing has to be shown anywhere.
set -u
[ -n "${CI:-}" ] || { echo "Only for CI: this changes the user's own setup."; exit 2; }
BIN=$(readlink -f "$1")
HERE=$(dirname "$(readlink -f "$0")")
export XDG_RUNTIME_DIR=/run/user/$(id -u)
export DBUS_SESSION_BUS_ADDRESS=unix:path=$XDG_RUNTIME_DIR/bus
unset DISPLAY WAYLAND_DISPLAY
T=$(mktemp -d)
FAILS=0
pass() { printf 'PASS  %s\n' "$1"; }
fail() { printf 'FAIL  %s\n' "$1"; FAILS=$((FAILS + 1)); journalctl --user -u scythe-daemon -n 25 --no-pager -o cat | sed 's/^/      | /'; }
wait_for() { for _ in $(seq 150); do eval "$1" >/dev/null 2>&1 && return 0; sleep 0.1; done; return 1; }
expect() { if eval "$2"; then pass "$1"; else fail "$1"; fi; }
status() { "$HOME/.local/bin/scythe" --status 2>&1; }
ready() { status | grep -q State && ! status | grep -q Problem; }
pid() { systemctl --user show -P MainPID scythe-daemon; }

# record <what>: a recording through the command line. Prints its size and
# the colour in the lower left of its last frame, away from notifications.
record() {
    rm -f "$HOME"/Videos/*.mp4
    "$HOME/.local/bin/scythe" --start && sleep 3 && "$HOME/.local/bin/scythe" --stop || return 1
    local file; file=$(ls "$HOME"/Videos/Recording*.mp4)
    ffprobe -v error -show_entries stream=width,height -of csv=p=0 "$file" | head -1
    ffmpeg -v error -sseof -1 -i "$file" -vf "crop=2:2:iw/8:ih*3/4,scale=1:1,format=rgb24" -frames:v 1 -f rawvideo - 2>/dev/null | od -An -tu1
}
# is_orange <r> <g> <b>: near ff8020, whatever the encoder made of it.
is_orange() { [ $# = 3 ] && [ "$1" -gt 225 ] && [ "$2" -gt 105 ] && [ "$2" -lt 150 ] && [ "$3" -lt 65 ]; }

mkdir -p "$T/release"
cp "$BIN" "$HERE"/../install.sh "$HERE"/../packaging/scythe.desktop "$HERE"/../packaging/linux/scythe-daemon.service "$HERE"/../assets/logo/scythe.svg "$HERE"/../assets/logo/scythe-256.png "$T/release/"
bash "$T/release/install.sh" || exit 1
systemctl --user enable --now scythe-daemon.service
expect "the service waits for a desktop" "wait_for 'status | grep -q \"no desktop\"'"
STARTED=$(pid)

echo "== X11"
setsid Xvfb :99 -screen 0 1280x720x24 >/dev/null 2>&1 & X=$!
wait_for "[ -S /tmp/.X11-unix/X99 ]"
DISPLAY=:99 systemctl --user import-environment DISPLAY
expect "the service finds the X11 session" "wait_for ready"
FOUND=$(record)
expect "it records X11" "[ '$(echo "$FOUND" | head -1)' = 1280,720 ]"
kill $X; systemctl --user unset-environment DISPLAY
expect "it notices the logout" "wait_for 'status | grep -q \"no desktop\"'"

echo "== X11 with nothing to record"
mkdir -p ~/.config/scythe
echo '{"replay_enabled": false}' > ~/.config/scythe/config.json
"$HOME/.local/bin/scythe" --reload
setsid Xvfb :98 -screen 0 1280x720x24 >/dev/null 2>&1 & X=$!
wait_for "[ -S /tmp/.X11-unix/X98 ]"
DISPLAY=:98 systemctl --user import-environment DISPLAY
expect "the service finds the next session" "wait_for ready"
kill $X; systemctl --user unset-environment DISPLAY
expect "it notices the logout while it only waits" "wait_for 'status | grep -q \"no desktop\"'"
rm ~/.config/scythe/config.json

echo "== Sway"
mkdir -p ~/.config/sway ~/.config/xdg-desktop-portal ~/.config/xdg-desktop-portal-wlr
# The daemon must not wake the portal in the moment before Sway has told
# systemd about itself.
cat > ~/.config/sway/config <<C
output HEADLESS-1 resolution 1920x1080
output * bg #ff8020 solid_color
exec sleep 3 && systemctl --user import-environment WAYLAND_DISPLAY SWAYSOCK XDG_CURRENT_DESKTOP && dbus-update-activation-environment --systemd WAYLAND_DISPLAY XDG_CURRENT_DESKTOP=sway
C
printf '[preferred]\ndefault=wlr\n' > ~/.config/xdg-desktop-portal/portals.conf
printf '[screencast]\nmax_fps=60\nchooser_type=none\noutput_name=HEADLESS-1\n' > ~/.config/xdg-desktop-portal-wlr/config
systemctl --user start pipewire.socket pipewire wireplumber
# As from a console: the session type stays "tty".
XDG_SESSION_TYPE=tty XDG_CURRENT_DESKTOP=sway WLR_BACKENDS=headless WLR_LIBINPUT_NO_DEVICES=1 WLR_RENDERER=pixman setsid sway > "$T/sway.log" 2>&1 & S=$!
expect "the service finds the Sway session" "wait_for ready"
wait_for "pgrep swaybg"; sleep 1
FOUND=$(record)
echo "$FOUND"
shot() { WAYLAND_DISPLAY=$(basename "$XDG_RUNTIME_DIR"/wayland-?) grim "$T/$1.png"; cp "$T/$1.png" "${SHOTS:-$T}/" 2>/dev/null; }
# What Sway shows in the same place.
shown() { shot now; ffmpeg -v error -i "$T/now.png" -vf "crop=2:2:iw/8:ih*3/4,scale=1:1,format=rgb24" -f rawvideo - | od -An -tu1; }
shot truth
echo "What Sway shows: $(shown)"
cp "$HOME"/Videos/Recording*.mp4 "${SHOTS:-$T}/"
expect "it records Sway" "[ '$(echo "$FOUND" | head -1)' = 1920,1080 ]"
expect "in the right colours" "is_orange $(echo "$FOUND" | tail -1)"
expect "it saves a replay" "'$HOME/.local/bin/scythe' --save && ls '$HOME'/Videos/Replay*.mp4"
overlay() { pgrep -f 'scythe overlay$'; }
menu() { "$HOME/.local/bin/scythe" --menu; }
expect "the recorder has loaded the overlay, hidden" "wait_for overlay && is_orange \$(shown)"
menu
expect "the menu command shows it" "wait_for '! is_orange \$(shown)'"
shot overlay
menu
expect "and hides it again" "wait_for 'is_orange \$(shown)'"
OLD=$(overlay); kill -9 $OLD
expect "an overlay that crashed comes back" "wait_for 'overlay && [ \"\$(overlay)\" != \"$OLD\" ]'"
sleep 1; menu
expect "and can be opened" "wait_for '! is_orange \$(shown)'"
menu; wait_for 'is_orange $(shown)'

systemctl --user kill -s KILL xdg-desktop-portal-wlr
expect "it notices that the portal crashed, and recovers" "wait_for 'journalctl --user -u scythe-daemon | grep -q \"screencast is open again\"' && record | grep -q 1920,1080"
kill $S
expect "it notices the logout" "wait_for 'status | grep -q \"no desktop\"'"
expect "all that in one process, without a crash" "[ '$STARTED' = \"\$(pid)\" ]"

systemctl --user stop scythe-daemon
expect "stopping the service stops it" "! status | grep -q State"
[ "$FAILS" = 0 ] && { echo "ALL PASSED"; exit 0; }
echo "$FAILS FAILED"; echo "--- sway"; grep -iE "error|renderer|allocator|dmabuf|drm|egl" "$T/sway.log" | head -40; journalctl --user -u 'xdg-desktop-portal*' -u pipewire -u wireplumber --no-pager | tail -60
exit 1
