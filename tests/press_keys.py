#!/usr/bin/env python3
"""Presses keys in a headless Wayland compositor, like a keyboard would.

    press_keys.py [--hold SECONDS] KEY...     e.g. press_keys.py alt z

Needs zwp_virtual_keyboard_v1, which Sway and Hyprland have, or KWin started
with KWIN_WAYLAND_NO_PERMISSION_CHECKS=1. It only talks to the socket in
WAYLAND_DISPLAY and refuses one in the user's own session.
"""
import os, socket, struct, sys, time

# Kernel key numbers.
KEYS = {"ctrl": 29, "shift": 42, "alt": 56, "super": 125, "z": 44, "x": 45, "m": 50, "n": 49, "f9": 67, "enter": 28, "tab": 15, "space": 57}
MODIFIERS = {"shift": 1, "ctrl": 4, "alt": 8, "super": 64}
KEYMAP = b"""xkb_keymap {
  xkb_keycodes { include "evdev+aliases(qwerty)" };
  xkb_types { include "complete" };
  xkb_compat { include "complete" };
  xkb_symbols { include "pc+us+inet(evdev)" };
};\0"""

args = sys.argv[1:]
hold = 0.05
if args[0] == "--hold":
    hold, args = float(args[1]), args[2:]

display = os.environ["WAYLAND_DISPLAY"]
path = display if display.startswith("/") else os.path.join(os.environ["XDG_RUNTIME_DIR"], display)
if os.path.realpath(path).startswith("/run/user/"):
    sys.exit("refusing to press keys in a real session")
wire = socket.socket(socket.AF_UNIX)
wire.connect(path)

def text(value):
    raw = value.encode() + b"\0"
    return struct.pack("I", len(raw)) + raw + b"\0" * (-len(raw) % 4)

def send(target, opcode, body=b"", fd=None):
    message = struct.pack("II", target, (len(body) + 8) << 16 | opcode) + body
    rights = [(socket.SOL_SOCKET, socket.SCM_RIGHTS, struct.pack("i", fd))] if fd is not None else []
    wire.sendmsg([message], rights)

received = b""
def events_until(done):
    """Yields (object, opcode, body) until the callback `done` fires."""
    global received
    while True:
        while len(received) >= 8:
            target, head = struct.unpack("II", received[:8])
            size = head >> 16
            if len(received) < size:
                break
            body, received = received[8:size], received[size:]
            if target == 1 and head & 0xffff == 0:
                sys.exit("the compositor refused: %r" % body)
            if target == done:
                return
            yield target, head & 0xffff, body
        more = wire.recv(65536)
        if not more:
            sys.exit("the compositor closed the connection")
        received += more

REGISTRY, FIRST_SYNC = 2, 3
send(1, 1, struct.pack("I", REGISTRY))
send(1, 0, struct.pack("I", FIRST_SYNC))
globals_ = {}
for target, opcode, body in events_until(FIRST_SYNC):
    if target == REGISTRY and opcode == 0:
        name, length = struct.unpack("II", body[:8])
        globals_[body[8:8 + length - 1].decode()] = name

def bind(interface, version, new_id):
    if interface not in globals_:
        sys.exit("the compositor has no " + interface)
    send(REGISTRY, 0, struct.pack("I", globals_[interface]) + text(interface) + struct.pack("II", version, new_id))

kwin = "zwp_virtual_keyboard_manager_v1" not in globals_
# New objects have to be numbered without a gap.
if kwin:
    KEYBOARD, LAST_SYNC = 4, 5
    bind("org_kde_kwin_fake_input", 4, KEYBOARD)
    send(KEYBOARD, 0, text("scythe tests") + text("pressing hotkeys"))
else:
    SEAT, MANAGER, KEYBOARD, LAST_SYNC = range(4, 8)
    bind("wl_seat", 1, SEAT)
    bind("zwp_virtual_keyboard_manager_v1", 1, MANAGER)
    send(MANAGER, 0, struct.pack("II", SEAT, KEYBOARD))
    keymap = os.memfd_create("keymap")
    os.write(keymap, KEYMAP)
    send(KEYBOARD, 0, struct.pack("II", 1, len(KEYMAP)), keymap)
time.sleep(0.2)

clock = lambda: int(time.monotonic() * 1000) & 0xffffffff

def key(name, down):
    if kwin:
        send(KEYBOARD, 10, struct.pack("II", KEYS[name], down))
    else:
        send(KEYBOARD, 1, struct.pack("III", clock(), KEYS[name], down))

def modifiers(held):
    # KWin works them out from the keys.
    if not kwin:
        send(KEYBOARD, 2, struct.pack("IIII", held, 0, 0, 0))

held = 0
for name in args:
    key(name, 1)
    if name in MODIFIERS:
        held |= MODIFIERS[name]
        modifiers(held)
time.sleep(hold)
for name in reversed(args):
    key(name, 0)
modifiers(0)
send(1, 0, struct.pack("I", LAST_SYNC))
for _ in events_until(LAST_SYNC):
    pass
time.sleep(0.1)
