#!/usr/bin/env bash
# The overlay's X11 window, checked the way a user meets it, on an X server
# of its own.
#
#   tests/overlay_x11.sh path/to/scythe
#
# With Xvfb installed it runs on a private Xvfb: no window manager and no
# compositor, as on a bare X server. Without it, in a private headless KWin
# with XWayland, which adds both, plus a nested rootful Xwayland for the bare
# case. Nothing reaches the user's session. With bubblewrap it runs in a
# sandbox with its own /tmp, /run, network, IPC and process namespaces, where
# no live display is even visible. Inside it as well as without it, every
# display is used only once its lock file shows it belongs to a server this
# script started, and the script refuses to run otherwise. XTEST input does not reach clients of
# KWin's own Xwayland, so the input checks run on the other servers.
#
# Needs python3 and libX11, libXext, libXtst and libXi. The layout checks need
# setxkbmap; the checks of what keys type need a debug build, because only
# those log typed text.
set -u

# owned_display <display> <pid...>: whether the display's lock file holds one of the pids.
owned_display() {
    local lock="/tmp/.X${1#:}-lock" pid
    [ -f "$lock" ] || return 1
    pid=$(tr -d ' \n' < "$lock")
    shift
    for wanted in "$@"; do [ -n "$wanted" ] && [ "$pid" = "$wanted" ] && return 0; done
    return 1
}
pass() { printf 'PASS  %s\n' "$1"; }
fail() { printf 'FAIL  %s\n' "$1"; FAILS=$((FAILS + 1)); }
skip() { printf 'SKIP  %s\n' "$1"; }
FAILS=0

if [ "${1:-}" != --inside ]; then
    BIN=$(readlink -f "${1:?usage: tests/overlay_x11.sh path/to/scythe}")
    [ -x "$BIN" ] || { echo "not executable: $BIN"; exit 2; }
    command -v python3 >/dev/null || { echo "missing tool: python3"; exit 2; }
    # /tmp and its X11 socket folder as the system makes them: X servers only
    # put their sockets in a folder that is there.
    SANDBOX=(bwrap --dev-bind / / --perms 1777 --tmpfs /tmp --perms 1777 --dir /tmp/.X11-unix --tmpfs /run --proc /proc
        --unshare-net --unshare-ipc --unshare-pid --die-with-parent)
    if [ -z "${SCYTHE_X11_SANDBOX:-}" ]; then
        if command -v bwrap >/dev/null && "${SANDBOX[@]}" true 2>/dev/null; then
            # The binary and this script may be under the /tmp the sandbox hides.
            exec "${SANDBOX[@]}" --ro-bind "$BIN" /run/scythe-test/scythe --ro-bind "$(readlink -f "$0")" /run/scythe-test/overlay_x11.sh \
                --setenv SCYTHE_X11_SANDBOX 1 bash /run/scythe-test/overlay_x11.sh /run/scythe-test/scythe
        fi
        echo "NOTE  no working bubblewrap: the displays are checked by pid only"
    fi
    T=$(mktemp -d /tmp/scythe-overlay-x11.XXXXXX)
    chmod 700 "$T"
    mkdir -p "$T/home"
    REAL_RUN=${XDG_RUNTIME_DIR:-/run/user/$(id -u)}
    case "$T" in "$REAL_RUN"*) echo "refusing: test runtime dir is inside the real one"; exit 2;; esac
    SERVER=""
    cleanup() {
        [ -n "$SERVER" ] && { kill -CONT -- "-$SERVER"; kill -- "-$SERVER"; sleep 0.4; kill -9 -- "-$SERVER"; } 2>/dev/null
        rm -rf "${T:?}"
    }
    trap cleanup EXIT
    trap 'exit 1' INT TERM
    if command -v Xvfb >/dev/null; then
        N=70
        while [ -e "/tmp/.X11-unix/X$N" ] || [ -e "/tmp/.X$N-lock" ]; do N=$((N + 1)); done
        setsid Xvfb ":$N" -screen 0 1920x1080x24 -nolisten tcp > "$T/server.log" 2>&1 & SERVER=$!
        for _ in $(seq 100); do [ -e "/tmp/.X11-unix/X$N" ] && break; sleep 0.05; done
        sleep 0.3
        owned_display ":$N" "$SERVER" || { echo "refusing: :$N is not the Xvfb this script started"; cat "$T/server.log"; exit 2; }
        env -u WAYLAND_DISPLAY HOME="$T/home" XDG_RUNTIME_DIR="$T" DISPLAY=":$N" LANG=C.UTF-8 "$0" --inside "$BIN" xvfb "$SERVER"
    elif command -v kwin_wayland >/dev/null && command -v dbus-run-session >/dev/null; then
        # The whole session in its own process group: KWin outlives
        # dbus-run-session otherwise.
        env -i PATH="$PATH" HOME="$T/home" XDG_RUNTIME_DIR="$T" LANG=C.UTF-8 KWIN_COMPOSE=O2ES \
            setsid dbus-run-session -- kwin_wayland --virtual --width 1920 --height 1080 --xwayland \
            --no-lockscreen --no-global-shortcuts --socket wl-test > "$T/server.log" 2>&1 & SERVER=$!
        # KWin starts Xwayland on demand, on a display whose lock file holds
        # KWin's own pid: that names this session's display and no other.
        X=""
        for _ in $(seq 150); do
            KWIN=$(pgrep -g "$SERVER" -x kwin_wayland)
            for lock in $(ls /tmp/.X*-lock 2>/dev/null | sort -V); do
                [ -n "$KWIN" ] && [ "$(tr -d ' ' < "$lock")" = "$KWIN" ] && { X=:$(basename "$lock" | tr -dc 0-9); break; }
            done
            [ -S "$T/wl-test" ] && [ -n "$X" ] && break
            sleep 0.1
        done
        sleep 1
        [ -S "$T/wl-test" ] && [ -n "$X" ] || { echo "refusing: no display of this script's own KWin found"; tail -5 "$T/server.log"; exit 2; }
        env -i PATH="$PATH" HOME="$T/home" XDG_RUNTIME_DIR="$T" LANG=C.UTF-8 WAYLAND_DISPLAY=wl-test DISPLAY="$X" \
            "$0" --inside "$BIN" kwin "$KWIN"
    else
        echo "SKIP  neither Xvfb nor kwin_wayland is installed"
        exit 0
    fi
    exit $?
fi

# From here on, inside the private session.
BIN=$2
KIND=$3
OWNER=${4:-}
T=$XDG_RUNTIME_DIR
owned_display "${DISPLAY:-none}" "$OWNER" || { echo "refusing: ${DISPLAY:-no display} is not a server this script started"; exit 2; }
# Nothing started here outlives the script.
trap 'kill $(jobs -p) 2>/dev/null' EXIT
export SCYTHE_OVERLAY=x11 SCYTHE_TIMING=1 SCYTHE_DEBUG_INPUT=1

cat > "$T/say.py" <<'PY'
import json, os, socket, struct, sys
s = socket.socket(socket.AF_UNIX); s.settimeout(2); s.connect(os.environ["XDG_RUNTIME_DIR"] + "/scythe-overlay.sock")
m = json.dumps(json.loads(sys.argv[1])).encode(); s.sendall(struct.pack("<I", len(m)) + m)
PY

cat > "$T/x.py" <<'PY'
"""A small X client: a stand-in game, a raw input listener like a game's, and an XTEST driver."""
import ctypes as C
import sys
import time

x = C.CDLL("libX11.so.6")
ext = C.CDLL("libXext.so.6")
tst = C.CDLL("libXtst.so.6")
ulong, vp = C.c_ulong, C.c_void_p


def sig(lib, name, args, res=C.c_int):
    f = getattr(lib, name)
    f.argtypes, f.restype = args, res
    return f


sig(x, "XOpenDisplay", [C.c_char_p], vp)
sig(x, "XDefaultRootWindow", [vp], ulong)
sig(x, "XInternAtom", [vp, C.c_char_p, C.c_int], ulong)
sig(x, "XGetAtomName", [vp, ulong], C.c_char_p)
sig(x, "XCreateSimpleWindow", [vp, ulong, C.c_int, C.c_int, C.c_uint, C.c_uint, C.c_uint, ulong, ulong], ulong)
sig(x, "XMapWindow", [vp, ulong])
sig(x, "XSync", [vp, C.c_int])
sig(x, "XSelectInput", [vp, ulong, C.c_long])
sig(x, "XNextEvent", [vp, vp])
sig(x, "XFree", [vp])
sig(x, "XUngrabKeyboard", [vp, ulong])
sig(x, "XUngrabPointer", [vp, ulong])
sig(x, "XGrabKeyboard", [vp, ulong, C.c_int, C.c_int, C.c_int, ulong])
sig(x, "XGrabPointer", [vp, ulong, C.c_int, C.c_uint, C.c_int, C.c_int, ulong, ulong, ulong])
sig(x, "XChangeProperty", [vp, ulong, ulong, ulong, C.c_int, C.c_int, vp, C.c_int])
sig(x, "XQueryTree", [vp, ulong, C.POINTER(ulong), C.POINTER(ulong), C.POINTER(C.POINTER(ulong)), C.POINTER(C.c_uint)])
sig(x, "XGetInputFocus", [vp, C.POINTER(ulong), C.POINTER(C.c_int)])
sig(x, "XSetInputFocus", [vp, ulong, C.c_int, ulong])
sig(x, "XGetWindowProperty", [vp, ulong, ulong, C.c_long, C.c_long, C.c_int, ulong, C.POINTER(ulong), C.POINTER(C.c_int),
                              C.POINTER(ulong), C.POINTER(ulong), C.POINTER(vp)])
sig(x, "XGetImage", [vp, ulong, C.c_int, C.c_int, C.c_uint, C.c_uint, ulong, C.c_int], vp)
sig(x, "XKeysymToKeycode", [vp, ulong])
sig(x, "XStringToKeysym", [C.c_char_p], ulong)
sig(x, "XTranslateCoordinates", [vp, ulong, ulong, C.c_int, C.c_int, C.POINTER(C.c_int), C.POINTER(C.c_int), C.POINTER(ulong)])
sig(x, "XQueryPointer", [vp, ulong, C.POINTER(ulong), C.POINTER(ulong), C.POINTER(C.c_int), C.POINTER(C.c_int),
                         C.POINTER(C.c_int), C.POINTER(C.c_int), C.POINTER(C.c_uint)])
sig(x, "XQueryKeymap", [vp, C.c_char * 32])
sig(x, "XQueryExtension", [vp, C.c_char_p, C.POINTER(C.c_int), C.POINTER(C.c_int), C.POINTER(C.c_int)])
sig(tst, "XTestFakeKeyEvent", [vp, C.c_uint, C.c_int, ulong])
sig(tst, "XTestFakeButtonEvent", [vp, C.c_uint, C.c_int, ulong])
sig(tst, "XTestFakeMotionEvent", [vp, C.c_int, C.c_int, C.c_int, ulong])
sig(ext, "XShapeGetRectangles", [vp, ulong, C.c_int, C.POINTER(C.c_int), C.POINTER(C.c_int)], vp)
HANDLER = C.CFUNCTYPE(C.c_int, vp, vp)(lambda d, e: 0)
sig(x, "XSetErrorHandler", [vp], vp)(C.cast(HANDLER, vp))


class Attributes(C.Structure):
    _fields_ = [("x", C.c_int), ("y", C.c_int), ("width", C.c_int), ("height", C.c_int), ("border_width", C.c_int),
                ("depth", C.c_int), ("visual", vp), ("root", ulong), ("class_", C.c_int), ("bit_gravity", C.c_int),
                ("win_gravity", C.c_int), ("backing_store", C.c_int), ("backing_planes", ulong), ("backing_pixel", ulong),
                ("save_under", C.c_int), ("colormap", ulong), ("map_installed", C.c_int), ("map_state", C.c_int),
                ("all_event_masks", C.c_long), ("your_event_mask", C.c_long), ("do_not_propagate_mask", C.c_long),
                ("override_redirect", C.c_int), ("screen", vp)]


class Image(C.Structure):
    _fields_ = [("width", C.c_int), ("height", C.c_int), ("xoffset", C.c_int), ("format", C.c_int), ("data", vp),
                ("byte_order", C.c_int), ("bitmap_unit", C.c_int), ("bitmap_bit_order", C.c_int), ("bitmap_pad", C.c_int),
                ("depth", C.c_int), ("bytes_per_line", C.c_int), ("bits_per_pixel", C.c_int)]


sig(x, "XGetWindowAttributes", [vp, ulong, C.POINTER(Attributes)])
d = x.XOpenDisplay(None)
if not d:
    sys.exit("no X display")
root = x.XDefaultRootWindow(d)
atom = lambda name: x.XInternAtom(d, name.encode(), 0)
window_arg = lambda text: root if text == "root" else int(text, 16)


def prop(window, name, kind):
    actual, fmt, count, after, data = ulong(), C.c_int(), ulong(), ulong(), vp()
    x.XGetWindowProperty(d, window, atom(name), 0, 64, 0, kind, C.byref(actual), C.byref(fmt), C.byref(count), C.byref(after), C.byref(data))
    if not data.value:
        return []
    values = [C.cast(data, C.POINTER(C.c_long))[i] for i in range(count.value)]
    x.XFree(data)
    return values


def attributes(window):
    a = Attributes()
    return a if x.XGetWindowAttributes(d, window, C.byref(a)) else None


def mapped():
    r, p, children, n = ulong(), ulong(), C.POINTER(ulong)(), C.c_uint()
    x.XQueryTree(d, root, C.byref(r), C.byref(p), C.byref(children), C.byref(n))
    return [(children[i], a) for i in range(n.value) for a in [attributes(children[i])] if a and a.map_state == 2]


def sync():
    x.XSync(d, 0)


cmd, args = sys.argv[1], sys.argv[2:]
if cmd == "game":
    # A coloured window, focused, that says when it gets a click or a key.
    w = x.XCreateSimpleWindow(d, root, 0, 0, 1920, 1080, 0, 0, 0x3070C0)
    x.XSelectInput(d, w, 0x4 | 0x1)
    states = (ulong * 1)(atom("_NET_WM_STATE_FULLSCREEN"))
    x.XChangeProperty(d, w, atom("_NET_WM_STATE"), 4, 32, 0, states, 1)
    x.XMapWindow(d, w)
    sync()
    time.sleep(0.5)
    x.XSetInputFocus(d, w, 2, 0)
    sync()
    print(f"{w:#x}", flush=True)
    event = (C.c_long * 24)()
    while True:
        x.XNextEvent(d, event)
        kind = event[0] & 0xFFFFFFFF
        print({4: "game click", 2: "game key"}.get(kind, f"game event {kind}"), flush=True)
elif cmd == "raw":
    # What a game reading XInput2 raw events sees, from the master devices or from all.
    xi = C.CDLL("libXi.so.6")
    sig(xi, "XIQueryVersion", [vp, C.POINTER(C.c_int), C.POINTER(C.c_int)])(d, C.byref(C.c_int(2)), C.byref(C.c_int(2)))
    opcode = C.c_int()
    x.XQueryExtension(d, b"XInputExtension", C.byref(opcode), C.byref(C.c_int()), C.byref(C.c_int()))

    class Mask(C.Structure):
        _fields_ = [("deviceid", C.c_int), ("mask_len", C.c_int), ("mask", C.POINTER(C.c_ubyte))]

    class Cookie(C.Structure):
        _fields_ = [("type", C.c_int), ("serial", ulong), ("send_event", C.c_int), ("display", vp),
                    ("extension", C.c_int), ("evtype", C.c_int), ("cookie", C.c_uint), ("data", vp)]

    class Raw(C.Structure):
        _fields_ = [("type", C.c_int), ("serial", ulong), ("send_event", C.c_int), ("display", vp), ("extension", C.c_int),
                    ("evtype", C.c_int), ("time", ulong), ("deviceid", C.c_int), ("sourceid", C.c_int), ("detail", C.c_int)]

    names = {13: "key down", 14: "key up", 15: "button down", 16: "button up", 17: "motion"}
    bits = (C.c_ubyte * 4)()
    for kind in names:
        bits[kind // 8] |= 1 << (kind % 8)
    mask = Mask(1 if args[0] == "masters" else 0, 4, bits)
    sig(xi, "XISelectEvents", [vp, ulong, C.POINTER(Mask), C.c_int])(d, root, C.byref(mask), 1)
    sync()
    sig(x, "XGetEventData", [vp, C.POINTER(Cookie)])
    sig(x, "XFreeEventData", [vp, C.POINTER(Cookie)], None)
    print("listening", flush=True)
    event = (C.c_long * 24)()
    while True:
        x.XNextEvent(d, event)
        cookie = Cookie.from_buffer(event)
        if cookie.type == 35 and cookie.extension == opcode.value and x.XGetEventData(d, C.byref(cookie)):
            raw = Raw.from_address(cookie.data)
            print(f"raw {names.get(raw.evtype, raw.evtype)} {raw.detail} device {raw.deviceid}", flush=True)
            x.XFreeEventData(d, C.byref(cookie))
elif cmd == "windows":
    for w, a in mapped():
        print(f"{w:#x} {a.width}x{a.height}+{a.x}+{a.y} depth {a.depth} override_redirect {a.override_redirect}")
elif cmd == "centre":
    a, cx, cy, child = attributes(window_arg(args[0])), C.c_int(), C.c_int(), ulong()
    x.XTranslateCoordinates(d, window_arg(args[0]), root, a.width // 2, a.height // 2, C.byref(cx), C.byref(cy), C.byref(child))
    print(cx.value, cy.value)
elif cmd == "pixel":
    w, px, py = window_arg(args[0]), int(args[1]), int(args[2])
    image = x.XGetImage(d, w, px, py, 1, 1, 0xFFFFFFFF, 2)
    if not image:
        sys.exit("no image")
    im = Image.from_address(image)
    b, g, r, a = C.string_at(im.data, 4)
    print(r, g, b, a if im.depth == 32 else 255)
elif cmd == "grab":
    keyboard = x.XGrabKeyboard(d, root, 1, 1, 1, 0)
    pointer = x.XGrabPointer(d, root, 1, 0x4, 1, 1, 0, 0, 0)
    x.XUngrabKeyboard(d, 0)
    x.XUngrabPointer(d, 0)
    sync()
    print(f"keyboard {keyboard} pointer {pointer}")
elif cmd == "state":
    w = window_arg(args[0])
    wm = prop(w, "WM_STATE", atom("WM_STATE"))
    net = [x.XGetAtomName(d, a).decode() for a in prop(w, "_NET_WM_STATE", 4)]
    print(f"wm_state {wm[0] if wm else 0} {' '.join(net)}")
elif cmd == "activate":
    # Asks the window manager to focus a window, as a pager would; without one, focuses it directly.
    w = window_arg(args[0])
    event = (C.c_long * 24)()
    C.memmove(C.addressof(event), (C.c_int * 1)(33), 4)  # ClientMessage
    class Message(C.Structure):
        _fields_ = [("type", C.c_int), ("serial", ulong), ("send_event", C.c_int), ("display", vp), ("window", ulong),
                    ("message_type", ulong), ("format", C.c_int), ("l", C.c_long * 5)]
    m = Message.from_buffer(event)
    m.window, m.message_type, m.format = w, atom("_NET_ACTIVE_WINDOW"), 32
    m.l[0], m.l[1] = 2, 0
    sig(x, "XSendEvent", [vp, ulong, C.c_int, C.c_long, vp])(d, root, 0, 0x100000 | 0x80000, C.addressof(event))
    x.XSetInputFocus(d, w, 2, 0)
    sync()
elif cmd == "focus":
    focus, revert = ulong(), C.c_int()
    x.XGetInputFocus(d, C.byref(focus), C.byref(revert))
    print(f"{focus.value:#x}")
elif cmd == "inputrects":
    count, ordering = C.c_int(), C.c_int()
    ext.XShapeGetRectangles(d, window_arg(args[0]), 2, C.byref(count), C.byref(ordering))
    print(count.value)
elif cmd == "held":
    r, c, i1, i2, i3, i4, mask = ulong(), ulong(), C.c_int(), C.c_int(), C.c_int(), C.c_int(), C.c_uint()
    x.XQueryPointer(d, root, C.byref(r), C.byref(c), C.byref(i1), C.byref(i2), C.byref(i3), C.byref(i4), C.byref(mask))
    keymap = (C.c_char * 32)()
    x.XQueryKeymap(d, keymap)
    keys = [i * 8 + bit for i, byte in enumerate(keymap.raw) for bit in range(8) if byte & (1 << bit) and i >= 1]
    print(f"buttons {(mask.value >> 8) & 0x1f} keys {len(keys)}")
elif cmd == "move":
    tst.XTestFakeMotionEvent(d, -1, int(args[0]), int(args[1]), 0)
    sync()
elif cmd in ("click", "bdown", "bup"):
    number = int(args[0])
    if cmd != "bup":
        tst.XTestFakeButtonEvent(d, number, 1, 0)
    if cmd != "bdown":
        tst.XTestFakeButtonEvent(d, number, 0, 0)
    sync()
elif cmd in ("key", "down", "up"):
    code = int(args[0])
    if cmd != "up":
        tst.XTestFakeKeyEvent(d, code, 1, 0)
    if cmd != "down":
        tst.XTestFakeKeyEvent(d, code, 0, 0)
    sync()
elif cmd == "dpi":
    text = f"Xft.dpi:\t{args[0]}\n".encode()
    x.XChangeProperty(d, root, atom("RESOURCE_MANAGER"), 31, 8, 0, text, len(text))
    sync()
else:
    sys.exit(__doc__)
PY

P() { python3 "$T/x.py" "$@"; }
say() { python3 "$T/say.py" "$1"; }
count() { grep -c -- "$2" "$1" 2>/dev/null || true; }
# wait_for <file> <pattern> <how many> [seconds]: until the file has that many matching lines.
wait_for() {
    local i
    for i in $(seq $((${4:-10} * 20))); do [ "$(count "$1" "$2")" -ge "$3" ] && return 0; sleep 0.05; done
    return 1
}
LOGS=()
start_overlay() {
    LOG="$T/overlay-$1.log"; LOGS+=("$LOG")
    local before; before=$(count "$LOG" '^x11: .* visual')
    "$BIN" overlay >> "$LOG" 2>&1 & O=$!
    # A socket may be left by an overlay that was killed; the log line is
    # written once the new one has its window system.
    wait_for "$LOG" '^x11: .* visual' $((before + 1)) 20 || fail "$1: the overlay did not start"
    sleep 0.3
}
show() {
    local before; before=$(count "$LOG" "first frame")
    say '"Show"'
    wait_for "$LOG" "first frame" $((before + 1)) 20 || return 1
    sleep 0.4
    MAIN=$(grep -oE 'Main window 0x[0-9a-f]+' "$LOG" | tail -1 | awk '{print $3}')
}
hide() { say '"Hide"'; sleep 0.5; }
wakeups() {
    awk '/ctxt_switches/ {s += $2} END {print s}' /proc/"$1"/task/*/status 2>/dev/null
}
debug_build() { [ "$(count "$LOG" 'x11: key\|x11: button')" -gt 0 ]; }
# is_dimmed r g b: the stand-in game's #3070C0, darker by one factor.
is_dimmed() {
    python3 - "$@" <<'PY'
import sys
r, g, b = map(int, sys.argv[1:4])
ratios = [r / 0x30, g / 0x70, b / 0xC0]
sys.exit(0 if 0.1 < min(ratios) and max(ratios) < 0.95 and max(ratios) - min(ratios) < 0.06 else 1)
PY
}

# The checks on one X server. WM: a window manager runs; COMPOSITED: and a
# compositor, so the overlay is really transparent.
session_checks() {
    local WM=$1 COMPOSITED=$2 NAME=$3
    echo "-- $NAME"
    python3 "$T/x.py" game > "$T/game-$NAME.log" & local GAME_PID=$!
    wait_for "$T/game-$NAME.log" '^0x' 1 10 || { fail "$NAME: the stand-in game did not start"; return; }
    local GAME; GAME=$(head -1 "$T/game-$NAME.log")
    read -r GX GY < <(P centre "$GAME")
    python3 "$T/x.py" raw masters > "$T/raw-masters-$NAME.log" & local RM=$!
    python3 "$T/x.py" raw all > "$T/raw-all-$NAME.log" & local RA=$!
    wait_for "$T/raw-masters-$NAME.log" listening 1 && wait_for "$T/raw-all-$NAME.log" listening 1
    start_overlay "$NAME"

    local w0; w0=$(wakeups "$O"); sleep 2
    [ "$(( $(wakeups "$O") - w0 ))" -eq 0 ] && pass "$NAME: no wakeups while hidden" || fail "$NAME: woke up while hidden"

    P move "$GX" "$GY"; P click 1; sleep 0.3
    local INPUT=1
    if [ "$(count "$T/raw-masters-$NAME.log" 'button down')" -lt 1 ] || [ "$(count "$T/game-$NAME.log" 'game click')" -lt 1 ]; then
        INPUT=0
        skip "$NAME: XTEST input does not reach X11 windows here, so the input checks are left to the other servers"
        # KWin routes XTEST through its own input, where the click lands on
        # nothing and takes the focus from the game. Give it back.
        P activate "$GAME"; sleep 0.5
    fi
    [ "$(P focus)" = "$GAME" ] || fail "$NAME: the stand-in game does not have the focus before the overlay opens: $(P focus)"

    show || { fail "$NAME: the overlay did not show"; kill "$O" "$GAME_PID" "$RM" "$RA" 2>/dev/null; return; }
    P windows | grep -q "^$MAIN .*depth 32 override_redirect 1" && pass "$NAME: an override-redirect window with alpha" \
        || fail "$NAME: the main window is not override-redirect with a 32 bit visual: $(P windows | grep "^$MAIN")"
    [ "$(P grab)" = "keyboard 1 pointer 1" ] && pass "$NAME: keyboard and pointer are grabbed" || fail "$NAME: not grabbed: $(P grab)"
    grep 'devices held' "$LOG" | tail -1 | grep -q 'held \[[0-9]' && pass "$NAME: the input devices below the master ones are held" \
        || fail "$NAME: no input devices held: $(grep 'devices held' "$LOG" | tail -1)"
    if [ "$COMPOSITED" = 1 ]; then
        read -r r g b a < <(P pixel "$MAIN" 100 800)
        [ "$r$g$b" = 000 ] && [ "$a" -gt 30 ] && [ "$a" -lt 250 ] && pass "$NAME: the dim is translucent black ($a/255)" \
            || fail "$NAME: the dim is not translucent black: $r $g $b $a"
    else
        grep -q 'desktop taken through shared memory' "$LOG" && pass "$NAME: the desktop below is taken through MIT-SHM" \
            || fail "$NAME: the desktop was not taken through shared memory: $(grep 'desktop taken' "$LOG" | tail -1)"
        read -r r g b a < <(P pixel root 100 800)
        is_dimmed "$r" "$g" "$b" && pass "$NAME: without a compositor the desktop shows dimmed ($r $g $b)" \
            || fail "$NAME: without a compositor the screen shows $r $g $b, not the desktop dimmed"
    fi
    if [ "$WM" = 1 ]; then
        P state "$GAME" | grep -q '^wm_state 1' && pass "$NAME: the game below stays a normal window" \
            || fail "$NAME: the game below changed state: $(P state "$GAME")"
    fi

    local m k mo c a2
    if [ "$INPUT" = 1 ]; then
    m=$(count "$T/raw-masters-$NAME.log" 'button down'); k=$(count "$T/raw-masters-$NAME.log" 'key down')
    mo=$(count "$T/raw-masters-$NAME.log" 'motion'); c=$(count "$T/game-$NAME.log" 'game click'); a2=$(count "$T/raw-all-$NAME.log" 'button down')
    echo "-- clicks, a key and the wheel while shown" >> "$LOG"
    P move 960 900; P click 1; P key 38; P click 4; P click 5; sleep 0.5
    [ "$(count "$T/raw-masters-$NAME.log" 'button down')" = "$m" ] && [ "$(count "$T/raw-masters-$NAME.log" 'key down')" = "$k" ] \
        && [ "$(count "$T/raw-masters-$NAME.log" 'motion')" = "$mo" ] && pass "$NAME: a game reading raw events from the master devices gets nothing" \
        || fail "$NAME: raw events reached the master devices while shown"
    [ "$(count "$T/game-$NAME.log" 'game click')" = "$c" ] && pass "$NAME: the game gets no clicks" || fail "$NAME: the game got clicks while shown"
    [ "$(count "$T/raw-all-$NAME.log" 'button down')" -gt "$a2" ] \
        && echo "NOTE  $NAME: listeners on every device still get raw events, which no client can stop"
    if debug_build; then
        local got; got=$(sed -n '/-- clicks, a key/,$p' "$LOG")
        echo "$got" | grep -q 'button 1 down: Some(Button(Primary))' && echo "$got" | grep -q 'key 38 down: Some(A) Some("a")' \
            && echo "$got" | grep -q 'button 4 down: Some(Wheel' && echo "$got" | grep -q 'button 5 down: Some(Wheel' \
            && pass "$NAME: the overlay gets the click, the key and the wheel" || fail "$NAME: the overlay missed input: $got"
    else
        skip "$NAME: what the overlay gets is only logged by debug builds"
    fi

    P key 9; sleep 0.6
    ! P windows | grep -q "^$MAIN " && pass "$NAME: Escape closes the overlay" || fail "$NAME: Escape did not close the overlay"
    else
        hide
        ! P windows | grep -q "^$MAIN " && pass "$NAME: Hide closes the overlay" || fail "$NAME: Hide did not close the overlay"
    fi
    [ "$(P grab)" = "keyboard 0 pointer 0" ] && [ "$(P held)" = "buttons 0 keys 0" ] && pass "$NAME: closed, nothing is grabbed or held" \
        || fail "$NAME: after closing: $(P grab), $(P held)"
    if [ "$INPUT" = 1 ]; then
    m=$(count "$T/raw-masters-$NAME.log" 'button down'); P move "$GX" "$GY"; P click 1; sleep 0.3
    [ "$(count "$T/raw-masters-$NAME.log" 'button down')" -gt "$m" ] && pass "$NAME: closed, the game's raw events flow again" \
        || fail "$NAME: closed, the game's raw events do not come back"

    # The button and the key that opened the overlay are often still down.
    local taken; taken=$(count "$LOG" 'devices held')
    P move "$GX" "$GY"; P bdown 1; P down 56
    show || fail "$NAME: the overlay did not show with a button held"
    P bup 1; sleep 0.3; P up 56; sleep 0.4
    [ "$(count "$LOG" 'devices held')" -gt "$taken" ] && grep 'devices held' "$LOG" | tail -1 | grep -q 'held \[[0-9][^a-z]*\]$' \
        && pass "$NAME: devices held at open are taken once released" \
        || fail "$NAME: held devices were not taken after release: $(grep 'devices held' "$LOG" | tail -1)"
    m=$(count "$T/raw-masters-$NAME.log" 'button down'); P move 960 900; P click 1; sleep 0.3
    [ "$(count "$T/raw-masters-$NAME.log" 'button down')" = "$m" ] && pass "$NAME: and then hold the clicks back" || fail "$NAME: clicks reached the master after a held open"
    hide
    [ "$(P held)" = "buttons 0 keys 0" ] && pass "$NAME: no button or key is left down" || fail "$NAME: left down: $(P held)"

    if debug_build; then
        show
        echo "-- repeat" >> "$LOG"; P down 38; sleep 1.2; P up 38; sleep 0.2
        local repeats; repeats=$(sed -n '/-- repeat/,$p' "$LOG" | grep -c 'key 38 down, repeat')
        [ "$repeats" -ge 5 ] && pass "$NAME: a held key repeats ($repeats times in 1.2 s)" || fail "$NAME: a held key repeated $repeats times"
        if command -v setxkbmap >/dev/null; then
            setxkbmap -layout us -variant intl 2>/dev/null; sleep 0.3
            echo "-- dead keys" >> "$LOG"; P key 48; P key 26; sleep 0.3
            sed -n '/-- dead keys/,$p' "$LOG" | grep -q 'Some("é")' && pass "$NAME: a dead acute and e type é" \
                || fail "$NAME: dead keys: $(sed -n '/-- dead keys/,$p' "$LOG" | grep 'x11: key' | tr '\n' ' ')"
            setxkbmap -layout ru,us 2>/dev/null; sleep 0.3
            echo "-- russian" >> "$LOG"; P key 38; sleep 0.3
            sed -n '/-- russian/,$p' "$LOG" | grep -q 'key 38 down: Some(A) Some("ф")' && pass "$NAME: a Russian layout types ф and keeps A for shortcuts" \
                || fail "$NAME: Russian layout: $(sed -n '/-- russian/,$p' "$LOG" | grep 'x11: key' | tr '\n' ' ')"
            setxkbmap -layout us 2>/dev/null
        else
            skip "$NAME: no setxkbmap for the layout checks"
        fi
        hide
    fi
    fi

    local before; before=$(count "$LOG" 'Toast window')
    c=$(count "$T/game-$NAME.log" 'game click')
    say '{"Toast":{"title":"INSTANT REPLAY","text":"Saved to Videos","icon":"Save"}}'
    if wait_for "$LOG" 'Toast window' $((before + 1)); then
        sleep 0.4
        local TOAST; TOAST=$(grep -oE 'Toast window 0x[0-9a-f]+' "$LOG" | tail -1 | awk '{print $3}')
        [ "$(P inputrects "$TOAST")" = 0 ] && pass "$NAME: the notification takes no input" || fail "$NAME: the notification has an input shape"
        [ "$(P focus)" = "$GAME" ] && pass "$NAME: the notification takes no focus" || fail "$NAME: the focus moved to $(P focus)"
        if [ "$INPUT" = 1 ]; then
            P move 1700 60; P click 1; sleep 0.3
            [ "$(count "$T/game-$NAME.log" 'game click')" -gt "$c" ] && pass "$NAME: clicks on the notification reach the window below" \
                || fail "$NAME: a click on the notification did not reach the window below"
        fi
    else
        fail "$NAME: no notification window"
    fi
    sleep 3

    P dpi 192
    show && grep 'Main window' "$LOG" | tail -1 | grep -q ' 2 pixels per point' && pass "$NAME: Xft.dpi 192 draws at 2 pixels per point" \
        || fail "$NAME: Xft.dpi 192: $(grep 'Main window' "$LOG" | tail -1)"
    hide; P dpi 96

    if [ "$WM" = 1 ]; then
        # As on GNOME with a Wayland window focused: no X11 window has the focus.
        kill "$GAME_PID"; sleep 0.5
        show
        local state; state=$(P state "$MAIN")
        ! P windows | grep -q "^$MAIN .*override_redirect 1" && echo "$state" | grep -q _NET_WM_STATE_FULLSCREEN && [ "$(P focus)" = "$MAIN" ] \
            && pass "$NAME: with no X11 window focused, a fullscreen window that has the focus" \
            || fail "$NAME: fallback window: $state, focus $(P focus)"
        if [ "$INPUT" = 1 ]; then P key 9; sleep 0.6; else hide; fi
        ! P windows | grep -q "^$MAIN " && pass "$NAME: the fullscreen window closes" || fail "$NAME: the fullscreen window did not close"
        python3 "$T/x.py" game > "$T/game2-$NAME.log" & GAME_PID=$!
        wait_for "$T/game2-$NAME.log" '^0x' 1 10
    fi

    show
    kill -TERM "$O"; wait "$O" 2>/dev/null; sleep 0.3
    [ "$(P grab)" = "keyboard 0 pointer 0" ] && pass "$NAME: SIGTERM while shown leaves nothing grabbed" || fail "$NAME: after SIGTERM: $(P grab)"
    start_overlay "$NAME"; show
    kill -ABRT "$O"; wait "$O" 2>/dev/null; local status=$?
    m=$(count "$T/raw-masters-$NAME.log" 'button down'); sleep 0.3; P move "$GX" "$GY"; P click 1; sleep 0.3
    [ "$status" = 134 ] && [ "$(P grab)" = "keyboard 0 pointer 0" ] && [ "$(P held)" = "buttons 0 keys 0" ] \
        && { [ "$INPUT" = 0 ] || [ "$(count "$T/raw-masters-$NAME.log" 'button down')" -gt "$m" ]; } \
        && pass "$NAME: an abort while shown, where a panic ends, gives all input back" \
        || fail "$NAME: after an abort (status $status): $(P grab), $(P held)"
    kill "$GAME_PID" "$RM" "$RA" 2>/dev/null
}

# A hang while the input is grabbed: the X server stops answering in the
# middle of a request. The watchdog has to end the overlay.
watchdog_check() {
    local SERVER_PID=$1 NAME=$2
    python3 "$T/x.py" game > "$T/game-w.log" & local GAME_PID=$!
    wait_for "$T/game-w.log" '^0x' 1 10
    start_overlay "$NAME-watchdog"
    show
    [ "$(P grab)" = "keyboard 1 pointer 1" ] || fail "$NAME: not grabbed before the watchdog check"
    kill -STOP "$SERVER_PID"
    local t0; t0=$(date +%s%N)
    say '{"Toast":{"title":"RECORDING","text":"Recording started","icon":"Record"}}'
    ( sleep 15; kill -KILL "$O" 2>/dev/null ) & local K=$!
    wait "$O" 2>/dev/null; local status=$?
    local took=$(( ($(date +%s%N) - t0) / 1000000 ))
    kill "$K" 2>/dev/null
    kill -CONT "$SERVER_PID"; sleep 0.5
    [ "$status" = 142 ] && [ "$took" -lt 8000 ] && pass "$NAME: the watchdog ends a hung overlay after ${took} ms" \
        || fail "$NAME: hung overlay ended with status $status after ${took} ms"
    [ "$(P grab)" = "keyboard 0 pointer 0" ] && [ "$(P held)" = "buttons 0 keys 0" ] && pass "$NAME: and the input is free again" \
        || fail "$NAME: after the watchdog: $(P grab), $(P held)"
    kill "$GAME_PID" 2>/dev/null
}

case "$KIND" in
    xvfb)
        session_checks 0 0 xvfb
        # Xvfb is this script's own server, so stopping it is safe.
        watchdog_check "$OWNER" xvfb
        ;;
    kwin)
        session_checks 1 1 xwayland
        N=70
        while [ -e "/tmp/.X11-unix/X$N" ] || [ -e "/tmp/.X$N-lock" ]; do N=$((N + 1)); done
        Xwayland ":$N" -geometry 1920x1080 > "$T/rootful.log" 2>&1 & ROOTFUL=$!
        for _ in $(seq 100); do [ -e "/tmp/.X11-unix/X$N" ] && break; sleep 0.05; done
        sleep 1
        owned_display ":$N" "$ROOTFUL" || { fail "the nested Xwayland :$N is not the one started here"; exit 1; }
        export DISPLAY=":$N"
        session_checks 0 0 rootful-xwayland
        watchdog_check "$ROOTFUL" rootful-xwayland
        kill "$ROOTFUL" 2>/dev/null
        ;;
esac
say '"Quit"' 2>/dev/null; sleep 0.3

if [ "$FAILS" -eq 0 ]; then echo "ALL PASSED"; exit 0; fi
echo "$FAILS FAILED"
for log in "${LOGS[@]}"; do echo "--- $log"; grep -v '^timing' "$log" | tail -20; done
exit 1
