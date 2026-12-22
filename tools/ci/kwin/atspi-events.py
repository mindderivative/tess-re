#!/usr/bin/env python3
"""Logs the AT-SPI events a screen reader would get, one line each, to the file given as argv[1] (flushed per line).

Start it BEFORE the app under test; stop it with SIGTERM. Line: `<monotonic> <event type> detail1=<n> detail2=<n> data=<any_data>
src=<application>/<role>/<name>`. `object:state-changed:focused` with detail1=1 is "this node gained the focus";
`window:activate` / `object:state-changed:active` say a window became the active one.
"""
import signal
import sys
import time

import gi

gi.require_version("Atspi", "2.0")
from gi.repository import Atspi, GLib  # noqa: E402

EVENTS = [
    "object:state-changed:focused",
    "object:state-changed:active",
    "object:state-changed:showing",
    "object:state-changed:selected",
    "object:state-changed:checked",
    "object:state-changed:expanded",
    "object:active-descendant-changed",
    "object:property-change:accessible-name",
    "object:children-changed",
    "object:text-caret-moved",
    "object:text-selection-changed",
    "object:text-changed",
    "focus:",
    "window:create",
    "window:activate",
    "window:deactivate",
    "window:destroy",
]

out = open(sys.argv[1], "a", buffering=1)


def describe(source):
    try:
        app = source.get_application()
        return "%s/%s/%s" % (app.get_name() if app else "?", source.get_role_name(), source.get_name())
    except Exception as error:  # the object may already be gone
        return "(%s)" % error


def on_event(event):
    data = event.any_data
    try:
        data = data.unpack() if hasattr(data, "unpack") else data
    except Exception:
        pass
    out.write("%.3f %s detail1=%s detail2=%s data=%r src=%s\n" % (
        time.monotonic(), event.type, event.detail1, event.detail2, data, describe(event.source)))


Atspi.init()
listener = Atspi.EventListener.new(on_event)
for name in EVENTS:
    listener.register(name)
out.write("%.3f LISTENING %s\n" % (time.monotonic(), ", ".join(EVENTS)))
loop = GLib.MainLoop()
GLib.unix_signal_add(GLib.PRIORITY_DEFAULT, signal.SIGTERM, loop.quit)
loop.run()
