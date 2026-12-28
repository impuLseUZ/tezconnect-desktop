#!/usr/bin/env python3
"""Answers GNOME's "share your screen" window: ticks everything in it, then shares."""
import runpy
import sys
import time

sys.argv = ["gnome.py", "tree"]
gnome = runpy.run_path(__file__.replace("portal-dialog.py", "gnome.py"))


def act(wanted):
    done = 0
    for node, _ in gnome["widgets"]():
        if wanted(node) and gnome["actions"](node):
            print("acting on", node.get_role_name(), repr(node.get_name()), gnome["actions"](node))
            node.get_action_iface().do_action(0)
            done += 1
            time.sleep(0.5)
    return done


from gi.repository import Atspi


def in_dialog(node):
    app = node.get_application()
    return app and "portal" in (app.get_name() or "")


def off(node):
    states = node.get_state_set()
    checkable = node.get_role_name() in ("check box", "radio button", "toggle button", "switch", "list item", "table cell")
    # A lone screen is chosen from the start; pressing it would take the choice back.
    on = states.contains(Atspi.StateType.CHECKED) or states.contains(Atspi.StateType.PRESSED)
    return checkable and not on


act(lambda n: in_dialog(n) and off(n))
if not act(lambda n: in_dialog(n) and n.get_name() == "Share"):
    sys.exit("no Share button")
