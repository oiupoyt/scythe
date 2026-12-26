#!/usr/bin/env bash
# Checks the controller hotkeys with a pad made in the kernel.
#
#   CI=true tests/controller.sh path/to/scythe
#
# Every program sees that pad: Steam opens its own window on the Home button.
# So this is for CI machines only. Needs sudo and python3.
set -u
BIN=${1:?usage: tests/controller.sh path/to/scythe}
[ "${CI:-}" = true ] || { echo "refusing: this would press buttons in the session of whoever is logged in"; exit 2; }
HERE=$(cd "$(dirname "$0")" && pwd)
. "$HERE/hotkeys_common.sh"
HEARD='^Hotkey:'

plug_in() {
    coproc PAD { sudo python3 "$HERE/virtual_pad.py"; }
    read -r -t 10 -u "${PAD[0]}" _ || { echo "no virtual pad"; exit 2; }
    sleep 0.5
    DEVICE=$(grep -l '^Scythe test pad$' /sys/class/input/event*/device/name | tail -1 | cut -d/ -f5)
}
pad() { echo "$@" >&"${PAD[1]}"; read -r -t 30 -u "${PAD[0]}" _; }
unplug() { eval "exec ${PAD[1]}>&-"; wait "$PAD_PID" 2>/dev/null; }
wakeups() { cat /proc/"${PIDS[0]}"/task/*/status | awk '/^voluntary_ctxt/ {n += $2} END {print n}'; }

write_cfg "" ""
sed -i 's/{/{"controller_enabled": true, /' "$T/home/.config/scythe/config.json"
start_scythe "$T/log"
sleep 1
plug_in
sudo chmod 600 "/dev/input/$DEVICE"; sudo setfacl -b "/dev/input/$DEVICE" 2>/dev/null
unplug; plug_in
if [ -r "/dev/input/$DEVICE" ]; then
    echo "NOTE  this user may read every device; the permission check says nothing here"
elif wait_for 'may not read "Scythe test pad"' "$T/log"; then
    pass "a pad that may not be read is named"
else
    fail "a pad that may not be read is not named"
fi
sudo chmod 666 "/dev/input/$DEVICE"
sleep 0.5

expect "holding Home opens the overlay" 1 pad hold home 1.2
expect "a tap on it does not" 0 pad hold home 0.1
expect "Home and down" 1 pad chord home down
expect "Home and up" 1 pad chord home up
expect "Home and left" 1 pad chord home left
for button in a b x y lb rb start up down left right; do
    expect "$button alone, as in play" 0 pad hold "$button" 0.7
done
expect "Home while another button is down" 0 pad chord a home
for said in "Open or close the overlay" "Save the replay" "Take a screenshot" "Start or stop recording"; do
    [ "$(grep -c "^Hotkey: $said" "$T/log")" = 1 ] && pass "heard once: $said" || fail "not heard once: $said"
done

before=$(wakeups)
pad stir 2000
woken=$(($(wakeups) - before))
[ "$woken" -lt 100 ] && pass "2000 stick movements wake it $woken times" || fail "2000 stick movements wake it $woken times"

unplug
sleep 0.5
plug_in
sudo chmod 666 "/dev/input/$DEVICE"
sleep 0.5
expect "plugged in again" 1 pad chord home down
unplug
finish
