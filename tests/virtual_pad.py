#!/usr/bin/env python3
"""A gamepad made with /dev/uinput. Reads one command per line, answers "ok":

    hold home 0.8     press a button for that many seconds
    chord home down   press the second while the first is down
    stir 2000         move the sticks that many times

Every program on the machine sees this pad. Only for tests/controller.sh.
"""
import fcntl, os, struct, sys, time

KEYS = {"home": 0x13c, "a": 0x130, "b": 0x131, "x": 0x133, "y": 0x134, "lb": 0x136, "rb": 0x137, "start": 0x13b}
# The D-pad is two axes, as on most pads.
HATS = {"up": (0x11, -1), "down": (0x11, 1), "left": (0x10, -1), "right": (0x10, 1)}
SYN, KEY, ABS = 0, 1, 3

pad = os.open("/dev/uinput", os.O_WRONLY)
for kind in (KEY, ABS):
    fcntl.ioctl(pad, 0x40045564, kind)
for code in KEYS.values():
    fcntl.ioctl(pad, 0x40045565, code)
low, high = [0] * 64, [0] * 64
for axis, reach in ((0, 32767), (1, 32767), (3, 32767), (4, 32767), (0x10, 1), (0x11, 1)):
    fcntl.ioctl(pad, 0x40045567, axis)
    low[axis], high[axis] = -reach, reach
os.write(pad, struct.pack("80s4HI", b"Scythe test pad", 3, 0x045e, 0x028e, 1, 0) + struct.pack("64i64i64i64i", *high, *low, *[0] * 128))
fcntl.ioctl(pad, 0x5501)

def emit(kind, code, value):
    os.write(pad, struct.pack("llHHi", 0, 0, kind, code, value) + struct.pack("llHHi", 0, 0, SYN, 0, 0))

def button(name, down):
    if name in HATS:
        axis, side = HATS[name]
        emit(ABS, axis, side if down else 0)
    else:
        emit(KEY, KEYS[name], int(down))

print("ready", flush=True)
for line in sys.stdin:
    command, *args = line.split()
    if command == "hold":
        button(args[0], True); time.sleep(float(args[1])); button(args[0], False)
    elif command == "chord":
        button(args[0], True); time.sleep(0.1); button(args[1], True); time.sleep(0.1)
        button(args[1], False); button(args[0], False)
    elif command == "stir":
        for n in range(int(args[0])):
            emit(ABS, n % 2 * 3, (n * 997) % 60000 - 30000); time.sleep(0.0005)
    print("ok", flush=True)
