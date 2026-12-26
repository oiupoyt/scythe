# Hotkeys on Linux

The daemon listens for the hotkeys, so they work whenever Scythe runs. It asks
the session for the keys in this order and uses the first way that works:

| Session | Way | The user is asked | A press starts a program |
|---|---|---|---|
| Hyprland | a bind that sends an event to the daemon | no | no |
| Sway | a bind that does nothing, which Sway reports | no | no |
| X11 | key grabs, with and without Caps Lock and Num Lock | no | no |
| KDE, GNOME 48 and later, and others with the portal | `org.freedesktop.portal.GlobalShortcuts` | once | no |
| any other Wayland compositor | key grabs over X11 programs, as most games are | no | no |

Hyprland versions that cannot send an event for a bind run `scythe --save` and
so on instead. `scythe --hotkeys` listens without the recorder.

`scythe-daemon` says in its log which way it uses. A hotkey that does not work
is in `hotkey_problems` of the status, with the reason, and with the command
to bind by hand where the desktop has no way at all.

## What to know about each

**Hyprland.** A key that the user's config uses for something else stays
theirs and is reported. A bind there that already runs Scythe is replaced, so
the key does not act twice; it is back after `hyprctl reload` without Scythe
running. Scythe's own binds come back after a reload by themselves.

**Sway.** A bind of the user's on the same key goes first. Scythe cannot see
that and does not report it. Letters are those of the layout in use, as in
Sway's own `bindsym`: with a Russian layout on, `Alt+Z` is not found.

**KDE and GNOME.** The desktop shows a dialog the first time, and again for a
changed hotkey. Keys can also be changed in the desktop's keyboard settings;
Scythe goes on showing the one from its own. After a no, Scythe does not ask
again before the next login or a changed hotkey. The portal needs a desktop
file called `com.scythe.Scythe.desktop`. If none is installed, a hidden one is
written to `~/.local/share/applications`.

**X11.** One program can have a key. If another has it, that is reported.

**Other Wayland compositors**, such as river, niri or labwc, have no portal
for hotkeys. The keys work while an X11 program has the focus. For the rest,
bind the commands in the compositor's config: `scythe --menu`, `scythe --save`,
`scythe --record`. `scythe --help` lists them all.

## What GPU Screen Recorder can do and this cannot

GPU Screen Recorder reads the keyboards themselves (`/dev/input`), takes them
away from the desktop, and hands on every key that is not a hotkey through a
keyboard of its own. That takes root rights, which it gets from a setuid
helper. Scythe ships nothing with root rights: such a helper sees every key
typed, passwords included, and a mistake in it leaves the user without a
keyboard. The price:

- On Wayland compositors without the portal, no hotkeys over Wayland windows.
- On KDE and GNOME a dialog, and the desktop has the last word on the keys.
- Keys the desktop keeps for itself cannot be taken.
- On X11, no hotkeys while a program holds the whole keyboard, as some full
  screen games and open menus do.

## Controllers

Off unless `controller_enabled` is set. Everything starts with the Home button
(Xbox, PS), which games do not use:

| Buttons | |
|---|---|
| hold Home for 0.6 s | open or close the overlay |
| Home + D-pad down | save the replay |
| Home + D-pad up | take a screenshot |
| Home + D-pad left | start or stop a recording |

They count only if no other button is down, so nothing happens in play. The
pad is read, not taken: the game sees the buttons too, also while the overlay
is open. Steam has its own use for Home; turn that off in Steam under
Controller if both react.

systemd-logind lets the user at the screen read controllers, so no permission
has to be set up. If a pad may not be read, `controller_problem` in the status
names it.
