#!/usr/bin/env python3
"""Holds the whole X11 keyboard, as the open overlay does, and lets go of it
at the first Alt+N: at once ("now"), or once the key is up ("released").
Prints how often the key was pressed meanwhile, repeats included."""
import sys
from Xlib import X, XK, display

screen = display.Display()
root = screen.screen().root
key = screen.keysym_to_keycode(XK.string_to_keysym("n"))
assert root.grab_keyboard(False, X.GrabModeAsync, X.GrabModeAsync, X.CurrentTime) == X.GrabSuccess
print("holding", flush=True)
wanted = X.KeyPress if sys.argv[1] == "now" else X.KeyRelease
presses = 0
while True:
    event = screen.next_event()
    presses += event.type == X.KeyPress and event.detail == key
    if event.type != wanted or event.detail != key:
        continue
    if wanted == X.KeyRelease:
        # A repeat is a release and a press at once.
        screen.sync()
        if screen.query_keymap()[key // 8] & (1 << key % 8):
            continue
    break
screen.ungrab_keyboard(X.CurrentTime)
screen.sync()
print("presses", presses, flush=True)
