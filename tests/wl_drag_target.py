"""A Wayland client that is the *target* of a drag, for `tests/test_wayland_drag_out_live.py`.

The counterpart of `wl_drag_source.py`: it maps the same kind of small `xdg_toplevel` (and reuses that
class's window, pump and serial code, so it is a `DragSource` that never starts a drag), and answers a
drag the way a drop target does: on `enter` it records the offered types, accepts one (or none) with
`wl_data_offer.accept` and `set_actions`; on `drop` it asks the source for the bytes with
`wl_data_offer.receive`, reads them from the pipe and sends `finish`.

What happened is recorded in `events`, in order: `("enter", mimes, x, y)`, `("motion", x, y)`,
`("source_actions", n)` and `("action", n)` (n: 1 copy, 2 move, 0 none) as the compositor reports them
on the offer, `("leave",)`, `("drop",)`, `("received", mime, bytes)` and `("finished",)`.

As with the source, the test must `pump` the client while the drag runs (a `drop` is answered, and the
data read, inside `pump`).
"""

import os
import select
import time

import wl_drag_source

COPY, MOVE = 1, 2
#: How long a `drop` waits for the source to write and close its end of the pipe.
READ_TIMEOUT = 10.0


class DragTarget(wl_drag_source.DragSource):
    """A toplevel that takes drops. `accept` is the type it accepts when a drag offers it (`None`:
    it refuses every drag and never asks for data); `prefer` is the action it prefers (`"copy"` or
    `"move"`) among the ones it allows (both)."""

    def __init__(self, title, accept=None, prefer="copy", prefetch=False, size=(240, 240)):
        super().__init__(title, size)
        self.accept_mime = accept
        self.prefetch = prefetch
        self.prefer = COPY if prefer == "copy" else MOVE
        self.events = []
        self.offer_mimes = {}
        self.current = None
        self.device.dispatcher["data_offer"] = self._data_offer
        self.device.dispatcher["enter"] = self._enter
        self.device.dispatcher["motion"] = self._motion
        self.device.dispatcher["leave"] = self._leave
        self.device.dispatcher["drop"] = self._drop

    # -- the data device ------------------------------------------------------------------------

    def _data_offer(self, _device, offer):
        mimes = []
        self.offer_mimes[offer] = mimes
        offer.dispatcher["offer"] = lambda _o, mime: mimes.append(mime)
        offer.dispatcher["source_actions"] = lambda _o, actions: self.events.append(("source_actions", int(actions)))
        offer.dispatcher["action"] = lambda _o, action: self.events.append(("action", int(action)))
        self.keep.append(offer)

    def _enter(self, _device, serial, _surface, x, y, offer):
        if offer is None:
            self.events.append(("enter", (), x, y))
            return
        mimes = tuple(self.offer_mimes.get(offer, ()))
        self.events.append(("enter", mimes, x, y))
        self.current = (offer, serial, mimes)
        if self.accept_mime is not None and self.accept_mime in mimes:
            offer.set_actions(COPY | MOVE, self.prefer)
            offer.accept(serial, self.accept_mime)
            self.display.flush()
            if self.prefetch:
                # A target that reads while the pointer still hovers (some toolkits do, for a
                # preview): the source must give it nothing until the drop.
                self.events.append(("prefetched", self.accept_mime, self._fetch(offer, self.accept_mime)))

    def _motion(self, _device, _time, x, y):
        self.events.append(("motion", x, y))

    def _leave(self, _device):
        self.events.append(("leave",))
        self.current = None

    def _fetch(self, offer, mime):
        """`wl_data_offer.receive` and everything the source writes, until it closes its end."""
        read_end, write_end = os.pipe()
        try:
            offer.receive(mime, write_end)
        finally:
            os.close(write_end)
        self.display.flush()
        return self._read_all(read_end)

    def _drop(self, _device):
        self.events.append(("drop",))
        if self.current is None or self.accept_mime is None:
            return
        offer, _serial, mimes = self.current
        if self.accept_mime not in mimes:
            return
        data = self._fetch(offer, self.accept_mime)
        self.events.append(("received", self.accept_mime, data))
        offer.finish()
        self.events.append(("finished",))
        offer.destroy()
        self.display.flush()
        self.current = None

    @staticmethod
    def _read_all(read_end):
        """Everything the source writes into the pipe, until it closes its end (or the timeout)."""
        chunks = []
        end = time.monotonic() + READ_TIMEOUT
        try:
            while time.monotonic() < end:
                ready, _, _ = select.select([read_end], [], [], 0.1)
                if not ready:
                    continue
                chunk = os.read(read_end, 1 << 16)
                if not chunk:
                    break
                chunks.append(chunk)
        finally:
            os.close(read_end)
        return b"".join(chunks)

    # -- what a test asks -------------------------------------------------------------------------

    def kinds(self):
        return [event[0] for event in self.events]

    def entered(self):
        """The `("enter", mimes, x, y)` events heard."""
        return [event for event in self.events if event[0] == "enter"]

    def received(self):
        return [event for event in self.events if event[0] == "received"]

    def describe(self):
        return f"target {self.title!r} heard {self.events}"
