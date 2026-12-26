# For the hotkey checks, which source this. Runs `scythe --hotkeys` in a
# private HOME and runtime directory with nothing of the user's session in its
# environment, so it can bind keys only in the server the check started.
#
# Only the mute hotkeys are bound: they change the config file and need no
# recorder.

BIN=$(readlink -f "$BIN")
[ -x "$BIN" ] || { echo "not executable: $BIN"; exit 2; }
T=$(mktemp -d /tmp/scythe-keys.XXXXXX)
RUN=$T/run
mkdir -p "$T/home/.config/scythe" "$RUN"
chmod 700 "$RUN"
FAILS=0
PIDS=()
cleanup() {
    for pid in "${PIDS[@]}"; do kill -9 -- "-$pid" 2>/dev/null || kill -9 "$pid" 2>/dev/null; done
    rm -rf "$T"
}
trap cleanup EXIT

pass() { printf 'PASS  %s\n' "$1"; }
fail() { printf 'FAIL  %s\n' "$1"; FAILS=$((FAILS + 1)); }

write_cfg() {  # write_cfg <mute mic hotkey> <mute system hotkey>
    cat > "$T/cfg.new" <<JSON
{"menu_hotkey": "", "save_hotkey": "", "record_hotkey": "", "pause_hotkey": "", "screenshot_hotkey": "", "cursor_hotkey": "",
 "mute_mic_hotkey": "$1", "mute_sys_hotkey": "$2", "auto_check_updates": false}
JSON
    mv "$T/cfg.new" "$T/home/.config/scythe/config.json"
}

# start_scythe <log> <environment...>
start_scythe() {
    local log=$1; shift
    env -i PATH="$PATH" LANG=C HOME="$T/home" XDG_RUNTIME_DIR="$RUN" "$@" setsid "$BIN" --hotkeys > "$log" 2>&1 &
    PIDS+=($!)
}

HEARD='^Hotkey: Mute'
presses() { grep -c "$HEARD" "$T/log" || true; }

# expect <what> <presses expected> <command...>: runs the command and counts
# the hotkeys Scythe heard.
expect() {
    local what=$1 wanted=$2 before after; shift 2
    before=$(presses)
    "$@"
    sleep 0.4
    after=$(presses)
    if [ $((after - before)) = "$wanted" ]; then pass "$what"; else fail "$what: heard $((after - before)) instead of $wanted"; fi
}

wait_for() {  # wait_for <text> <file>
    for _ in $(seq 1 100); do grep -q "$1" "$2" 2>/dev/null && return 0; sleep 0.1; done
    return 1
}

finish() {
    if [ "$FAILS" = 0 ]; then echo "ALL PASSED"; exit 0; fi
    echo "$FAILS FAILED"; for log in "$T"/*log; do echo "--- $log"; tail -40 "$log"; done
    exit 1
}
