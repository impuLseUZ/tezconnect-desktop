#!/usr/bin/env python3
"""Works a headless GNOME desktop for the session test: keys, clicks and pictures.

gnome.py key <keysym…> | click <x> <y> | shot <file.png> | tree | press <button name> [<window title>]
"""
import sys
import time

import gi

gi.require_version("Gio", "2.0")
from gi.repository import Gio, GLib

KEYS = {"Tab": 0xFF09, "Return": 0xFF0D, "Escape": 0xFF1B, "space": 0x20, "Super": 0xFFEB}
bus = Gio.bus_get_sync(Gio.BusType.SESSION)


def call(name, path, interface, method, args=None):
    return bus.call_sync(name, path, interface, method, args, None, Gio.DBusCallFlags.NONE, 10000, None)


def remote():
    """A session of the compositor's own remote control, which asks nobody."""
    name, base = "org.gnome.Mutter.RemoteDesktop", "/org/gnome/Mutter/RemoteDesktop"
    path = call(name, base, name, "CreateSession").unpack()[0]

    def do(method, args=None):
        return call(name, path, name + ".Session", method, args)

    do("Start")
    time.sleep(0.3)
    return do


def keys(names):
    do = remote()
    for name in names:
        for down in (True, False):
            do("NotifyKeyboardKeysym", GLib.Variant("(ub)", (KEYS.get(name) or ord(name), down)))
            time.sleep(0.05)
        time.sleep(0.2)
    do("Stop")


def click(x, y):
    do = remote()
    do("NotifyPointerMotionRelative", GLib.Variant("(dd)", (-9000.0, -9000.0)))
    time.sleep(0.1)
    do("NotifyPointerMotionRelative", GLib.Variant("(dd)", (float(x), float(y))))
    time.sleep(0.2)
    for down in (True, False):
        do("NotifyPointerButton", GLib.Variant("(ib)", (0x110, down)))
        time.sleep(0.1)
    do("Stop")


def shot(file):
    name = "org.gnome.Shell.Screenshot"
    call(name, "/org/gnome/Shell/Screenshot", name, "Screenshot", GLib.Variant("(bbs)", (True, False, file)))


def widgets():
    """Every accessible object on the desktop with its depth."""
    gi.require_version("Atspi", "2.0")
    from gi.repository import Atspi

    Atspi.init()

    def walk(node, depth):
        yield node, depth
        if depth < 30:
            for n in range(min(node.get_child_count(), 80)):
                child = node.get_child_at_index(n)
                if child:
                    yield from walk(child, depth + 1)

    desktop = Atspi.get_desktop(0)
    for n in range(desktop.get_child_count()):
        app = desktop.get_child_at_index(n)
        if app and app.get_name() != "gnome-shell":
            try:
                yield from walk(app, 0)
            except GLib.Error as e:
                print("lost:", e, file=sys.stderr)


def actions(node):
    interface = node.get_action_iface()
    return [interface.get_action_name(n) for n in range(interface.get_n_actions())] if interface else []


def tree():
    for node, depth in widgets():
        if node.get_name() or actions(node):
            print("  " * depth + node.get_role_name(), repr(node.get_name()), actions(node))


def press(name, title=""):
    window = ""
    for node, _ in widgets():
        if node.get_role_name() == "frame":
            window = node.get_name() or ""
        if node.get_name() == name and actions(node) and title in window:
            node.get_action_iface().do_action(0)
            print("pressed", name, "in", window)
            return
    sys.exit(f"no button called {name}")


command, arguments = sys.argv[1], sys.argv[2:]
if command == "key":
    keys(arguments)
elif command == "click":
    click(*arguments)
elif command == "shot":
    shot(arguments[0])
elif command == "tree":
    tree()
elif command == "press":
    press(*arguments)
else:
    sys.exit(__doc__)
