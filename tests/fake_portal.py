#!/usr/bin/env python3
"""A ScreenCast portal for tests/launch.sh.

    fake_portal.py <log> <answer>

Writes every call to <log>. <answer> is what happens when a share is started:
"cancel" (the user closed the dialog), "wait" (it stays open) or "share" (a
stream that leads nowhere, and a restore token). A screenshot is the file
"<log> picture.png".
"""
import socket
import sys

import dbus
import dbus.lowlevel
import dbus.mainloop.glib
import dbus.service
from gi.repository import GLib

LOG, ANSWER = sys.argv[1], sys.argv[2]
PICTURE = LOG + " picture.png"
CAST = "org.freedesktop.portal.ScreenCast"
starts = 0


def log(text):
    with open(LOG, "a") as file:
        file.write(text + "\n")


class Portal(dbus.service.Object):
    def answer(self, sender, options, code, results):
        token = str(options["handle_token"])
        path = f"/org/freedesktop/portal/desktop/request/{sender[1:].replace('.', '_')}/{token}"

        def send():
            signal = dbus.lowlevel.SignalMessage(path, "org.freedesktop.portal.Request", "Response")
            signal.set_destination(sender)
            signal.append(dbus.UInt32(code), dbus.Dictionary(results, signature="sv"), signature="ua{sv}")
            bus.send_message(signal)

        if code is not None:
            GLib.timeout_add(20, send)
        return dbus.ObjectPath(path)

    @dbus.service.method(CAST, "a{sv}", "o", sender_keyword="sender")
    def CreateSession(self, options, sender=None):
        path = "/org/freedesktop/portal/desktop/session/{}/{}".format(sender[1:].replace(".", "_"), options["session_handle_token"])
        return self.answer(sender, options, 0, {"session_handle": dbus.String(path)})

    @dbus.service.method(CAST, "oa{sv}", "o", sender_keyword="sender")
    def SelectSources(self, session, options, sender=None):
        log("select persist={} token={}".format(int(options.get("persist_mode", 0)), options.get("restore_token", "-")))
        return self.answer(sender, options, 0, {})

    @dbus.service.method(CAST, "osa{sv}", "o", sender_keyword="sender")
    def Start(self, session, parent, options, sender=None):
        global starts
        starts += 1
        log(f"start {starts}")
        if ANSWER == "cancel":
            return self.answer(sender, options, 1, {})
        if ANSWER == "wait":
            return self.answer(sender, options, None, {})
        streams = dbus.Array([(dbus.UInt32(42), dbus.Dictionary({}, signature="sv"))], signature="(ua{sv})")
        return self.answer(sender, options, 0, {"streams": streams, "restore_token": f"token-{starts}"})

    @dbus.service.method(CAST, "oa{sv}", "h")
    def OpenPipeWireRemote(self, session, options):
        ours, theirs = socket.socketpair()
        ours.close()
        return dbus.types.UnixFd(theirs)

    @dbus.service.method("org.freedesktop.portal.Screenshot", "sa{sv}", "o", sender_keyword="sender")
    def Screenshot(self, parent, options, sender=None):
        log("screenshot interactive={}".format(bool(options.get("interactive", False))))
        return self.answer(sender, options, 0, {"uri": dbus.String("file://" + PICTURE.replace(" ", "%20"))})

    @dbus.service.method("org.freedesktop.DBus.Properties", "ss", "v")
    def Get(self, interface, name):
        if interface not in (CAST, "org.freedesktop.portal.Screenshot"):
            raise dbus.exceptions.DBusException("no such interface", name="org.freedesktop.DBus.Error.InvalidArgs")
        return dbus.UInt32({"version": 5}.get(name, 7))


dbus.mainloop.glib.DBusGMainLoop(set_as_default=True)
bus = dbus.SessionBus()
name = dbus.service.BusName("org.freedesktop.portal.Desktop", bus)
portal = Portal(bus, "/org/freedesktop/portal/desktop")
log("up")
GLib.MainLoop().run()
