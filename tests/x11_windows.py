"""Opens plain coloured X11 windows for tests/x11_targets.sh, and moves,
resizes, covers or closes them on command. Talks to libX11 through ctypes,
so it needs nothing that is not on every X11 system.

    python3 tests/x11_windows.py <fifo>

Prints one line per window it opened: "<name> <id>". Commands on the fifo,
one per line:
    open <name> <x> <y> <width> <height> <rrggbb>
    move <name> <x> <y>
    resize <name> <width> <height>
    raise <name>
    close <name>
    pointer <x> <y>      (moves the pointer; the name is left out)
    quit
"""
import ctypes
import sys

X = ctypes.cdll.LoadLibrary("libX11.so.6")
c_ulong, c_int, c_uint, c_void_p, c_char_p = ctypes.c_ulong, ctypes.c_int, ctypes.c_uint, ctypes.c_void_p, ctypes.c_char_p
X.XOpenDisplay.restype = c_void_p
X.XOpenDisplay.argtypes = [c_char_p]
X.XDefaultRootWindow.restype = c_ulong
X.XDefaultRootWindow.argtypes = [c_void_p]
X.XCreateSimpleWindow.restype = c_ulong
X.XCreateSimpleWindow.argtypes = [c_void_p, c_ulong, c_int, c_int, c_uint, c_uint, c_uint, c_ulong, c_ulong]
for name, args in {
    "XStoreName": [c_void_p, c_ulong, c_char_p],
    "XMapWindow": [c_void_p, c_ulong],
    "XRaiseWindow": [c_void_p, c_ulong],
    "XMoveWindow": [c_void_p, c_ulong, c_int, c_int],
    "XResizeWindow": [c_void_p, c_ulong, c_uint, c_uint],
    "XDestroyWindow": [c_void_p, c_ulong],
    "XSync": [c_void_p, c_int],
    "XCloseDisplay": [c_void_p],
    "XWarpPointer": [c_void_p, c_ulong, c_ulong, c_int, c_int, c_uint, c_uint, c_int, c_int],
}.items():
    getattr(X, name).argtypes = args

display = X.XOpenDisplay(None)
if not display:
    sys.exit("cannot open the display")
root = X.XDefaultRootWindow(display)
windows = {}

with open(sys.argv[1]) as commands:
    for line in commands:
        words = line.split()
        if not words:
            continue
        what, rest = words[0], words[1:]
        if what == "quit":
            break
        if what == "pointer":
            X.XWarpPointer(display, 0, root, 0, 0, 0, 0, int(rest[0]), int(rest[1]))
            X.XSync(display, 0)
            continue
        name = rest[0]
        if what == "open":
            x, y, w, h = map(int, rest[1:5])
            window = X.XCreateSimpleWindow(display, root, x, y, w, h, 0, 0, int(rest[5], 16))
            X.XStoreName(display, window, name.encode())
            X.XMapWindow(display, window)
            windows[name] = window
            X.XSync(display, 0)
            print(name, hex(window), flush=True)
        elif what == "move":
            X.XMoveWindow(display, windows[name], int(rest[1]), int(rest[2]))
        elif what == "resize":
            X.XResizeWindow(display, windows[name], int(rest[1]), int(rest[2]))
        elif what == "raise":
            X.XRaiseWindow(display, windows[name])
        elif what == "close":
            X.XDestroyWindow(display, windows.pop(name))
        X.XSync(display, 0)
X.XCloseDisplay(display)
