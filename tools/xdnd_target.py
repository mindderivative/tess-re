#!/usr/bin/env python3
"""A scripted X11 drop target: the counterpart of `xdnd_source.py` (DnD PR 5, X11 drag source).

It makes one small override-redirect window, `XdndAware` at version 5, and acts as a drop target
the way a file manager or a text field does: it answers every `XdndPosition` with `XdndStatus`
(accept, or refuse with `--reject`), and after `XdndDrop` converts `XdndSelection` to the first of
the wanted types the source offered (`--want`, repeatable; default: the first offered type), reads
the bytes, and says `XdndFinished`. It prints one JSON object per line on stdout:

    {"ev": "ready", "window": 123, "x": 300, "y": 40, "width": 150, "height": 150}
    {"ev": "enter", "version": 5, "types": ["text/plain;charset=utf-8", ...]}
    {"ev": "position", "action": "copy"}
    {"ev": "early", "granted": false}          # with --early: a conversion asked for before the drop
    {"ev": "leave"}
    {"ev": "drop"}
    {"ev": "targets", "types": [...]}          # with --targets: what TARGETS answered after the drop
    {"ev": "data", "type": "text/uri-list", "hex": "66696c65..."}   # or "refused": true
    {"ev": "finished"}
    {"ev": "x_error", "code": 3, "request": 25, "resource": 123}   # an X error, reported and survived

    python tools/xdnd_target.py --x 300 --y 40 --want text/uri-list
    python tools/xdnd_target.py --reject --timeout 20

It exits after `XdndFinished` is sent (or at the first `XdndLeave` with `--exit-on-leave`, or after
`--timeout` seconds). An X error does not end it (Xlib's default handler would exit the process, with
no word, e.g. when a status goes to a source window that is already gone): it is printed as an
`x_error` line. Needs `DISPLAY` and libX11; no toolkit. It is how tess_re's X11 drag source
is exercised without anyone holding the mouse (`tests/test_x11_drag_out_live.py`).
"""

import argparse
import ctypes
import ctypes.util
import json
import os
import sys
import time
from ctypes import POINTER, Structure, byref, c_char_p, c_int, c_long, c_ubyte, c_uint, c_ulong, c_void_p

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import xdnd_source  # noqa: E402  (the ctypes structures and libX11 handle it already set up)

x11 = xdnd_source.x11
ClientMessage, XEvent, SelectionNotify = xdnd_source.ClientMessage, xdnd_source.XEvent, xdnd_source.SelectionNotify
CLIENT_MESSAGE, SELECTION_NOTIFY = xdnd_source.CLIENT_MESSAGE, xdnd_source.SELECTION_NOTIFY
XA_ATOM = 4
CW_OVERRIDE_REDIRECT = 1 << 9


class SetWindowAttributes(Structure):
    _fields_ = [("background_pixmap", c_ulong), ("background_pixel", c_ulong), ("border_pixmap", c_ulong),
                ("border_pixel", c_ulong), ("bit_gravity", c_int), ("win_gravity", c_int),
                ("backing_store", c_int), ("backing_planes", c_ulong), ("backing_pixel", c_ulong),
                ("save_under", c_int), ("event_mask", c_long), ("do_not_propagate_mask", c_long),
                ("override_redirect", c_int), ("colormap", c_ulong), ("cursor", c_ulong)]


x11.XMapRaised.argtypes = [c_void_p, c_ulong]
x11.XChangeWindowAttributes.argtypes = [c_void_p, c_ulong, c_ulong, c_void_p]
x11.XConvertSelection.argtypes = [c_void_p, c_ulong, c_ulong, c_ulong, c_ulong, c_ulong]
x11.XGetWindowProperty.argtypes = [c_void_p, c_ulong, c_ulong, c_long, c_long, c_int, c_ulong, POINTER(c_ulong),
                                   POINTER(c_int), POINTER(c_ulong), POINTER(c_ulong), POINTER(POINTER(c_ubyte))]
x11.XGetAtomName.restype = c_void_p
x11.XGetAtomName.argtypes = [c_void_p, c_ulong]
x11.XStoreName.argtypes = [c_void_p, c_ulong, c_char_p]
x11.XSync.argtypes = [c_void_p, c_int]


class XErrorEvent(Structure):
    _fields_ = [("type", c_int), ("display", c_void_p), ("resourceid", c_ulong), ("serial", c_ulong),
                ("error_code", c_ubyte), ("request_code", c_ubyte), ("minor_code", c_ubyte)]


XErrorHandler = ctypes.CFUNCTYPE(c_int, c_void_p, POINTER(XErrorEvent))
x11.XSetErrorHandler.argtypes = [XErrorHandler]
x11.XSetErrorHandler.restype = c_void_p


def say(**fields):
    print(json.dumps(fields), flush=True)


def run(x=300, y=40, width=150, height=150, want=(), accept=True, early=False, targets=False, timeout=15.0,
        title="xdnd-target", exit_on_leave=False):
    dpy = x11.XOpenDisplay(None)
    if not dpy:
        raise SystemExit("no X display (DISPLAY is %r)" % os.environ.get("DISPLAY"))
    root = x11.XDefaultRootWindow(dpy)

    def on_error(_display, error):
        found = error.contents
        say(ev="x_error", code=found.error_code, request=found.request_code, resource=found.resourceid)
        return 0

    error_handler = XErrorHandler(on_error)  # kept alive until `run` returns
    x11.XSetErrorHandler(error_handler)
    atom = lambda name: x11.XInternAtom(dpy, name.encode(), 0)  # noqa: E731
    name_of = lambda a: _name(dpy, a)  # noqa: E731
    aware, enter, position, status = atom("XdndAware"), atom("XdndEnter"), atom("XdndPosition"), atom("XdndStatus")
    leave, drop, finished = atom("XdndLeave"), atom("XdndDrop"), atom("XdndFinished")
    selection, type_list = atom("XdndSelection"), atom("XdndTypeList")
    copy, move, targets_atom, prop = atom("XdndActionCopy"), atom("XdndActionMove"), atom("TARGETS"), atom("TRE_XDND_DATA")

    window = x11.XCreateSimpleWindow(dpy, root, x, y, width, height, 0, 0, 0xC0C0C0)
    attrs = SetWindowAttributes()
    attrs.override_redirect = 1
    x11.XChangeWindowAttributes(dpy, window, CW_OVERRIDE_REDIRECT, byref(attrs))
    x11.XStoreName(dpy, window, title.encode())
    version = (c_long * 1)(5)
    x11.XChangeProperty(dpy, window, aware, XA_ATOM, 32, 0, ctypes.cast(version, c_char_p), 1)
    x11.XMapRaised(dpy, window)
    x11.XSync(dpy, 0)
    say(ev="ready", window=window, x=x, y=y, width=width, height=height)

    def send(target, message_type, *data):
        event = XEvent()
        event.client = ClientMessage(CLIENT_MESSAGE, 0, 1, dpy, target, message_type, 32,
                                     (c_long * 5)(*(list(data) + [0] * (5 - len(data)))))
        x11.XSendEvent(dpy, target, 0, 0, byref(event))
        x11.XFlush(dpy)

    backlog = []  # client messages that arrived while a conversion waited, handled afterwards

    def next_event(seconds):
        if backlog:
            return backlog.pop(0)
        end = time.time() + seconds
        while time.time() < end:
            if x11.XPending(dpy):
                event = XEvent()
                x11.XNextEvent(dpy, byref(event))
                return event
            time.sleep(0.003)
        return None

    def fetch(seconds):
        end = time.time() + seconds
        while time.time() < end:
            if x11.XPending(dpy):
                event = XEvent()
                x11.XNextEvent(dpy, byref(event))
                return event
            time.sleep(0.003)
        return None

    def convert(source_time, target):
        """The selection as `target`, or None when the source refused (property None)."""
        x11.XConvertSelection(dpy, selection, target, prop, window, source_time)
        x11.XFlush(dpy)
        end = time.time() + 5
        while time.time() < end:
            event = fetch(0.2)
            if event is None:
                continue
            if event.type != SELECTION_NOTIFY:
                backlog.append(event)
                continue
            if event.notify.property == 0:
                return None
            kind, fmt, count, rest = c_ulong(), c_int(), c_ulong(), c_ulong()
            data = POINTER(c_ubyte)()
            x11.XGetWindowProperty(dpy, window, prop, 0, 1 << 22, 1, 0, byref(kind), byref(fmt), byref(count),
                                   byref(rest), byref(data))
            if fmt.value == 32:
                raw = [(ctypes.cast(data, POINTER(c_ulong))[i]) for i in range(count.value)]
            else:
                raw = bytes(data[: count.value * (fmt.value // 8)]) if data else b""
            if data:
                x11.XFree(data)
            return raw
        return None

    offered, source, ver, action = [], None, 5, copy
    end = time.time() + timeout
    while time.time() < end:
        event = next_event(0.1)
        if event is None or event.type != CLIENT_MESSAGE:
            continue
        message, d = event.client.message_type, event.client.data
        if message == enter:
            source, ver = d[0], (d[1] >> 24) & 0xFF
            if d[1] & 1:
                kind, fmt, count, rest = c_ulong(), c_int(), c_ulong(), c_ulong()
                data = POINTER(c_ubyte)()
                x11.XGetWindowProperty(dpy, source, type_list, 0, 1 << 10, 0, XA_ATOM, byref(kind), byref(fmt),
                                       byref(count), byref(rest), byref(data))
                atoms = [ctypes.cast(data, POINTER(c_ulong))[i] for i in range(count.value)] if data else []
                if data:
                    x11.XFree(data)
            else:
                atoms = [a for a in (d[2], d[3], d[4]) if a]
            offered = [(a, name_of(a)) for a in atoms]
            say(ev="enter", version=ver, types=[n for _, n in offered])
            if early and offered:
                got = convert(0, offered[0][0])
                say(ev="early", granted=got is not None)
        elif message == position:
            proposed = d[4]
            action = move if proposed == move else copy
            say(ev="position", action="move" if action == move else "copy")
            send(source, status, window, 1 if accept else 0, 0, 0, action if accept else 0)
        elif message == leave:
            say(ev="leave")
            if exit_on_leave:
                return
        elif message == drop:
            say(ev="drop")
            stamp = d[2]
            if targets:
                listed = convert(stamp, targets_atom)
                say(ev="targets", types=[name_of(a) for a in listed or []])
            names = {n: a for a, n in offered}
            wanted = [w for w in want if w in names] or [offered[0][1]] if offered else []
            for mime in wanted[:1]:
                got = convert(stamp, names[mime])
                if got is None:
                    say(ev="data", type=mime, refused=True)
                else:
                    say(ev="data", type=mime, hex=bytes(got).hex())
            if ver >= 5:
                send(source, finished, window, 1 if wanted else 0, action)
            say(ev="finished")
            return


def _name(dpy, atom_id):
    raw = x11.XGetAtomName(dpy, atom_id)
    if not raw:
        return ""
    text = ctypes.cast(raw, c_char_p).value.decode(errors="replace")
    x11.XFree(raw)
    return text


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("--x", type=int, default=300)
    parser.add_argument("--y", type=int, default=40)
    parser.add_argument("--width", type=int, default=150)
    parser.add_argument("--height", type=int, default=150)
    parser.add_argument("--want", action="append", default=[], help="a MIME type to ask for (repeat for a preference)")
    parser.add_argument("--reject", action="store_true", help="answer every position with 'not accepted'")
    parser.add_argument("--early", action="store_true", help="ask for the data before the drop (it must be refused)")
    parser.add_argument("--targets", action="store_true", help="also ask for TARGETS after the drop")
    parser.add_argument("--exit-on-leave", action="store_true", help="exit at the first XdndLeave")
    parser.add_argument("--timeout", type=float, default=15.0)
    args = parser.parse_args()
    run(args.x, args.y, args.width, args.height, args.want, not args.reject, args.early, args.targets, args.timeout,
        exit_on_leave=args.exit_on_leave)


if __name__ == "__main__":
    sys.exit(main())
