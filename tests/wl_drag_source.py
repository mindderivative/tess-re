"""A Wayland client that is the *source* of a drag, for `tests/test_wayland_drop_live.py`.

It maps a small `xdg_toplevel` (a solid color) so a test can put the compositor's virtual pointer on
it, takes the serial of a button press the pointer makes there, and starts a drag with
`wl_data_device.start_drag`, offering the types and bytes the test chooses. What the compositor and the
target do to it is recorded in `log`: `("target", mime or None)` (the target accepted a type, or none),
`("action", n)` (the action the compositor chose: 1 copy, 2 move, 0 none), `("send", mime)` (the target
asked for the bytes of a type; they were written), `("drop_performed",)`, `("finished",)` and
`("cancelled",)`.

pywayland's bundled protocols are enough: the core and `xdg_shell`. The client is driven by the test
itself, without a thread: `pump` reads and dispatches what the compositor sent, and the test must pump
while the target is receiving (a `send` request is answered inside `pump`).
"""

import ctypes
import mmap
import os
import select
import time


def _leak(obj):
    """Never frees `obj` (nor anything it reaches), not even at interpreter shutdown: one extra
    reference that is never given back."""
    ctypes.pythonapi.Py_IncRef(ctypes.py_object(obj))


#: wl_data_device_manager.dnd_action
ACTIONS = {"copy": 1, "move": 2}


def available():
    try:
        import pywayland.client  # noqa: F401
        import pywayland.protocol.wayland  # noqa: F401
        import pywayland.protocol.xdg_shell  # noqa: F401
    except ImportError:
        return False
    return True


class DragSource:
    """One toplevel and a data device on the compositor named by `WAYLAND_DISPLAY`."""

    def __init__(self, title, size=(240, 240)):
        from pywayland.client import Display
        from pywayland.protocol.wayland import WlCompositor, WlDataDeviceManager, WlSeat, WlShm
        from pywayland.protocol.xdg_shell import XdgWmBase

        self.title = title
        self.size = size
        self.log = []
        self.serial = None  # the last button press's
        self.pointer_inside = False
        self.configured = False
        self.keep = []
        self.display = Display()
        self.display.connect()
        wanted = {
            "wl_compositor": (WlCompositor, 4),
            "wl_shm": (WlShm, 1),
            "wl_seat": (WlSeat, 5),
            "wl_data_device_manager": (WlDataDeviceManager, 3),
            "xdg_wm_base": (XdgWmBase, 1),
        }
        self.globals = {}
        registry = self.display.get_registry()

        def on_global(reg, name, interface, version):
            if interface in wanted and interface not in self.globals:
                cls, most = wanted[interface]
                self.globals[interface] = reg.bind(name, cls, min(version, most))
                if interface == "wl_seat":
                    self.globals[interface].dispatcher["capabilities"] = self._capabilities

        registry.dispatcher["global"] = on_global
        self.display.roundtrip()
        missing = sorted(set(wanted) - set(self.globals))
        if missing:
            raise RuntimeError(f"the compositor offers no {', '.join(missing)}")
        self.keep.append(registry)
        self.shm = self.globals["wl_shm"]
        self.device = self.globals["wl_data_device_manager"].get_data_device(self.globals["wl_seat"])
        self.globals["xdg_wm_base"].dispatcher["ping"] = lambda wm, serial: wm.pong(serial)

        self.surface = self.globals["wl_compositor"].create_surface()
        xdg_surface = self.globals["xdg_wm_base"].get_xdg_surface(self.surface)
        toplevel = xdg_surface.get_toplevel()
        toplevel.set_title(title)
        toplevel.set_app_id(title)
        xdg_surface.dispatcher["configure"] = self._configure
        toplevel.dispatcher["configure"] = self._toplevel_configure
        self.keep += [xdg_surface, toplevel]
        self.surface.commit()
        self.display.roundtrip()
        self.pump_until(lambda: self.configured, 10.0)
        if not self.configured:
            raise RuntimeError("the compositor never configured the source window")

    # -- the window ---------------------------------------------------------------------------

    def _toplevel_configure(self, _toplevel, width, height, _states):
        if width > 0 and height > 0:
            self.size = (width, height)

    def _configure(self, xdg_surface, serial):
        xdg_surface.ack_configure(serial)
        self.configured = True
        self._render()

    def _render(self):
        width, height = self.size
        stride, length = width * 4, width * 4 * height
        fd = os.memfd_create("tre-drag-source")
        try:
            os.ftruncate(fd, length)
            with mmap.mmap(fd, length) as pixels:
                pixels.write(b"\x60\x90\xd0\xff" * (width * height))
            pool = self.shm.create_pool(fd, length)
        finally:
            os.close(fd)
        buffer = pool.create_buffer(0, width, height, stride, 0)  # argb8888
        pool.destroy()
        self.keep.append(buffer)
        self.surface.attach(buffer, 0, 0)
        self.surface.damage(0, 0, width, height)
        self.surface.commit()

    # -- the pointer ----------------------------------------------------------------------------

    def _capabilities(self, seat, capabilities):
        if capabilities & 1 and not getattr(self, "pointer", None):  # wl_seat.capability.pointer
            self.pointer = seat.get_pointer()
            self.pointer.dispatcher["enter"] = lambda _p, _serial, _surface, _x, _y: setattr(self, "pointer_inside", True)
            self.pointer.dispatcher["leave"] = lambda _p, _serial, _surface: setattr(self, "pointer_inside", False)
            self.pointer.dispatcher["button"] = self._button

    def _button(self, _pointer, serial, _time, _button, state):
        if state == 1:
            self.serial = serial

    # -- pumping ----------------------------------------------------------------------------------

    def pump(self, seconds=0.0):
        """Reads and dispatches what the compositor sends, for `seconds`."""
        end = time.monotonic() + seconds
        while True:
            self.display.dispatch(block=False)
            self.display.flush()
            left = end - time.monotonic()
            if left <= 0:
                return
            ready, _, _ = select.select([self.display.get_fd()], [], [], min(left, 0.05))
            if ready:
                self.display.dispatch(block=True)

    def pump_until(self, predicate, timeout):
        """`True` once `predicate()` holds, pumping meanwhile; `False` after `timeout` seconds."""
        end = time.monotonic() + timeout
        while time.monotonic() < end:
            if predicate():
                return True
            self.pump(0.05)
        return predicate()

    # -- the drag ---------------------------------------------------------------------------------

    def start_drag(self, offers, actions=("copy",)):
        """Starts a drag from this window with the serial of the last button press. `offers` maps
        each type to the bytes `send` writes for it; the names are offered in that order."""
        if self.serial is None:
            raise RuntimeError("no button press on the source window to start a drag with")
        source = self.globals["wl_data_device_manager"].create_data_source()
        for mime in offers:
            source.offer(mime)
        source.set_actions(sum(ACTIONS[a] for a in actions))

        def on_send(_source, mime, fd):
            self.log.append(("send", mime))
            try:
                os.write(fd, offers.get(mime, b""))
            finally:
                os.close(fd)

        source.dispatcher["send"] = on_send
        source.dispatcher["target"] = lambda _s, mime: self.log.append(("target", mime))
        source.dispatcher["action"] = lambda _s, action: self.log.append(("action", int(action)))
        source.dispatcher["dnd_drop_performed"] = lambda _s: self.log.append(("drop_performed",))
        source.dispatcher["dnd_finished"] = lambda _s: self.log.append(("finished",))
        source.dispatcher["cancelled"] = lambda _s: self.log.append(("cancelled",))
        self.keep.append(source)
        self.device.start_drag(source, self.surface, None, self.serial)
        self.display.flush()

    def heard(self, kind, mime="*"):
        """Whether `log` has an entry of `kind` (and, unless `mime` is `"*"`, with that type)."""
        return any(e[0] == kind and (mime == "*" or e[1:] == (mime,)) for e in self.log)

    def describe(self):
        return f"source {self.title!r} heard {self.log}"

    def close(self):
        try:
            self.display.disconnect()
        except Exception:
            pass
        # pywayland proxies call into the display when they are freed: once the connection is
        # closed, a garbage collection that frees them later crashes the interpreter (seen in
        # CI as a segfault inside an unrelated `subprocess.Popen` of the next test). Keep this
        # client, and so every proxy it holds, alive for the rest of the process.
        _leak(self)

    def __enter__(self):
        return self

    def __exit__(self, *_):
        self.close()
