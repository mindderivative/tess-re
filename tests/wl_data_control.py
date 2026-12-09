"""A second Wayland clipboard client for the live clipboard tests (`tests/test_clipboard_live.py`).

It is the other program on the clipboard: it sets the selection with the formats a test chooses,
reads the app's selection, and reports every selection it hears, so the tests can check what the
app offers and what it hears from outside. It speaks the compositor's data-control protocol:
`ext_data_control_v1` when the compositor has it (KWin), else `zwlr_data_control_v1` (sway), the
same preference the app has. Needs `pywayland`; the bindings are generated with its scanner from
the two protocol files in `data/` (wlroots and wayland-protocols, MIT) into a temporary package.

As a module (`python wl_data_control.py ROOT`) it is the helper process; `Peer` starts and drives
one. Commands on stdin, one per line (data is hex; `-` is empty data):

    set PRIMARY TAG MIME=HEX ...      offer these formats, serve them; `cancelled TAG` is printed
                                      when another client replaces the selection
    setsilent PRIMARY TAG MIME ...    offer these formats and never answer a request (holds the pipe)
    sethostile PRIMARY                offer over 100 names, one too long, one with a control character
    clear PRIMARY                     unset the selection
    read PRIMARY MIME [SECONDS]       read the offer; prints the data or `null` after the time
    mimes PRIMARY                     print the formats of the selection heard last
    stall PRIMARY MIME                ask for the data and never read the pipe

Every answer is one JSON line (`ev`: `ready`, `selection`, `cancelled`, `read`, `mimes`, `ok`).
"""

import json
import os
import select
import subprocess
import sys
import tempfile
import time
from collections import deque

HERE = os.path.dirname(os.path.abspath(__file__))
CORE_XML = "/usr/share/wayland/wayland.xml"
EXT_XML = os.path.join(HERE, "data", "ext-data-control-v1.xml")
WLR_XML = os.path.join(HERE, "data", "wlr-data-control-unstable-v1.xml")


def available():
    try:
        import pywayland  # noqa: F401
    except ImportError:
        return False
    return all(os.path.exists(p) for p in (CORE_XML, EXT_XML, WLR_XML))


def _bindings():
    """A directory holding the generated `dcb` package."""
    root = tempfile.mkdtemp(prefix="tre-dcb-")
    package = os.path.join(root, "dcb")
    os.mkdir(package)
    subprocess.run(
        [sys.executable, "-m", "pywayland.scanner", "-i", CORE_XML, EXT_XML, WLR_XML, "-o", package],
        check=True, capture_output=True,
    )
    open(os.path.join(package, "__init__.py"), "w").close()
    return root


class Lines:
    """JSON lines from a child process's stdout, read with a deadline (below `select`: lines Python
    has already buffered are kept in `_buffer`)."""

    def __init__(self, process):
        self.process = process
        self._buffer = b""
        self.pending = deque()

    def _line(self, deadline):
        while b"\n" not in self._buffer:
            left = deadline - time.time()
            if left <= 0:
                return None
            ready, _, _ = select.select([self.process.stdout], [], [], min(left, 0.2))
            if ready:
                chunk = os.read(self.process.stdout.fileno(), 1 << 20)
                if not chunk:
                    return None
                self._buffer += chunk
        line, _, self._buffer = self._buffer.partition(b"\n")
        return line.decode()

    def wait(self, predicate, timeout=10.0):
        """The first event, in order, for which `predicate(event)` is true (removed from the queue;
        the ones before it stay for later waits), or `None` after `timeout` seconds."""
        deadline = time.time() + timeout
        scanned = 0
        while True:
            for index in range(scanned, len(self.pending)):
                if predicate(self.pending[index]):
                    event = self.pending[index]
                    del self.pending[index]
                    return event
            scanned = len(self.pending)
            line = self._line(deadline)
            if line is None:
                return None
            if line.startswith("{"):
                self.pending.append(json.loads(line))

    def quiet(self, predicate, seconds):
        """`True` when no event for which `predicate` is true arrives within `seconds`."""
        return self.wait(predicate, seconds) is None

    def events(self, predicate=lambda e: True):
        """The queued events for which `predicate` is true, without waiting."""
        self.wait(lambda e: False, 0.05)
        return [e for e in self.pending if predicate(e)]

    def describe(self):
        """What this process said so far and whether it is still alive, for a failure message."""
        self.wait(lambda e: False, 0.2)
        seen = [
            {k: (v if k != "data" else "...") for k, v in event.items() if k != "public"}
            for event in self.pending
        ]
        return f"{type(self).__name__} exit status {self.process.poll()}, events heard: {seen}"


class Peer(Lines):
    """The helper client, started with `env` (a private compositor's environment)."""

    def __init__(self, env):
        self.root = _bindings()
        process = subprocess.Popen(
            [sys.executable, os.path.abspath(__file__), self.root],
            stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
            env=env, text=True, bufsize=1,
        )
        super().__init__(process)
        ready = self.wait(lambda e: e["ev"] == "ready", 30)
        assert ready is not None, "the data-control helper did not start"
        self.family = ready["family"]
        self.version = ready["version"]

    def command(self, line):
        self.process.stdin.write(line + "\n")
        self.process.stdin.flush()

    @staticmethod
    def _hex(data):
        return data.hex() or "-"

    def set(self, items, primary=False, tag="t"):
        """Offers `items` (MIME to bytes) as the selection."""
        parts = " ".join(f"{mime}={self._hex(data)}" for mime, data in items.items())
        self.command(f"set {int(primary)} {tag} {parts}")

    def set_silent(self, mimes, primary=False, tag="t"):
        """Offers `mimes` as the selection and never answers a request for the data."""
        self.command(f"setsilent {int(primary)} {tag} {' '.join(mimes)}")

    def set_hostile(self, primary=False):
        """Offers over a hundred format names, among them one of 300 bytes and one with a control
        character."""
        self.command(f"sethostile {int(primary)}")

    def clear(self, primary=False):
        self.command(f"clear {int(primary)}")

    def read(self, mime, primary=False, seconds=3.0):
        """The bytes of the app's selection as `mime`, or `None`."""
        self.command(f"read {int(primary)} {mime} {seconds}")
        event = self.wait(lambda e: e["ev"] == "read", seconds + 10)
        assert event is not None, "the helper did not answer a read"
        return None if event["data"] is None else bytes.fromhex(event["data"])

    def selection(self, predicate=lambda e: True, timeout=10.0, primary=False):
        """The next selection event the helper heard for the clipboard (or the primary selection),
        after it had started, for which `predicate(event)` is true."""
        return self.wait(
            lambda e: e["ev"] == "selection" and not e["initial"] and e["primary"] == primary
            and predicate(e),
            timeout,
        )

    def mimes(self, primary=False):
        """The formats of the selection the helper heard last, after it has handled everything
        sent before."""
        self.command(f"mimes {int(primary)}")
        event = self.wait(lambda e: e["ev"] == "mimes", 10)
        assert event is not None, "the helper did not answer"
        return event["mimes"]

    def stall(self, mime, primary=False):
        """Asks the app's selection for `mime` and never reads the answer."""
        self.command(f"stall {int(primary)} {mime}")
        assert self.wait(lambda e: e["ev"] == "ok" and e["cmd"] == "stall", 10) is not None

    def close(self):
        try:
            self.process.stdin.close()
            self.process.wait(timeout=5)
        except Exception:
            self.process.kill()


def _helper(root):  # pragma: no cover - runs in the child process
    sys.path.insert(0, root)
    from pywayland.client import Display
    from pywayland.protocol.wayland import WlSeat

    st = {"offer": {False: None, True: None}, "mimes": {False: [], True: []}, "keep": [], "held": [], "ready": False}
    display = Display()
    display.connect()
    registry = display.get_registry()
    found = {}

    def on_global(reg, name, interface, version):
        if interface == "wl_seat" and "seat" not in found:
            found["seat"] = reg.bind(name, WlSeat, 1)
        elif interface in ("ext_data_control_manager_v1", "zwlr_data_control_manager_v1"):
            found[interface] = (name, version)

    registry.dispatcher["global"] = on_global
    display.roundtrip()
    if "ext_data_control_manager_v1" in found:
        from dcb.ext_data_control_v1 import ExtDataControlManagerV1 as Manager

        name, version = found["ext_data_control_manager_v1"]
        manager = registry.bind(name, Manager, 1)
        family, version = "ext", 1
    else:
        from dcb.wlr_data_control_unstable_v1 import ZwlrDataControlManagerV1 as Manager

        name, version = found["zwlr_data_control_manager_v1"]
        version = min(version, 2)
        manager = registry.bind(name, Manager, version)
        family = "wlr"
    device = manager.get_data_device(found["seat"])

    def emit(obj):
        print(json.dumps(obj), flush=True)

    offered = {}

    def on_data_offer(_, offer):
        mimes = []
        offered[id(offer)] = mimes
        st["keep"].append(offer)
        offer.dispatcher["offer"] = lambda _o, mime: mimes.append(mime)

    def on_selection(offer, primary):
        st["offer"][primary] = offer
        mimes = list(offered.get(id(offer), [])) if offer is not None else []
        st["mimes"][primary] = mimes
        emit({"ev": "selection", "primary": primary, "mimes": mimes, "initial": not st["ready"]})

    device.dispatcher["data_offer"] = on_data_offer
    device.dispatcher["selection"] = lambda _d, offer: on_selection(offer, False)
    device.dispatcher["primary_selection"] = lambda _d, offer: on_selection(offer, True)
    display.roundtrip()
    display.roundtrip()
    st["ready"] = True
    emit({"ev": "ready", "family": family, "version": version})

    def make_source(primary, tag, mimes, serve):
        source = manager.create_data_source()
        for mime in mimes:
            source.offer(mime)

        def on_send(_s, mime, fd):
            serve(mime, fd)

        source.dispatcher["send"] = on_send
        source.dispatcher["cancelled"] = lambda _s: emit({"ev": "cancelled", "tag": tag})
        (device.set_primary_selection if primary else device.set_selection)(source)
        st["keep"].append(source)

    fd = display.get_fd()
    stdin = sys.stdin
    while True:
        display.flush()
        readable, _, _ = select.select([fd, stdin], [], [], 0.2)
        if fd in readable:
            display.dispatch(block=True)
        if stdin in readable:
            line = stdin.readline()
            if not line:
                break
            words = line.split()
            command = words[0]
            if command == "set":
                primary, tag = bool(int(words[1])), words[2]
                items = {}
                for word in words[3:]:
                    # The last "=": a format name can hold one itself (`text/plain;charset=utf-8`).
                    mime, _, data = word.rpartition("=")
                    items[mime] = b"" if data == "-" else bytes.fromhex(data)

                def serve(mime, out_fd, items=items):
                    with os.fdopen(out_fd, "wb") as out:
                        out.write(items.get(mime, b""))

                make_source(primary, tag, list(items), serve)
                emit({"ev": "ok", "cmd": "set"})
            elif command == "setsilent":
                primary, tag = bool(int(words[1])), words[2]
                make_source(primary, tag, words[3:], lambda _m, out_fd: st["held"].append(out_fd))
                emit({"ev": "ok", "cmd": "setsilent"})
            elif command == "sethostile":
                # Many names, one too long, one with a control character: what an app must cut down.
                names = ["text/plain", "x/ctl\x01", "x/" + "a" * 300] + [f"x/{i}" for i in range(100)]
                make_source(bool(int(words[1])), "h", names, lambda _m, out_fd: os.close(out_fd))
                emit({"ev": "ok", "cmd": "sethostile"})
            elif command == "clear":
                (device.set_primary_selection if int(words[1]) else device.set_selection)(None)
                emit({"ev": "ok", "cmd": "clear"})
            elif command == "mimes":
                emit({"ev": "mimes", "mimes": st["mimes"][bool(int(words[1]))]})
            elif command == "stall":
                # Asks for the data and never reads it: a receiver that stalled.
                primary, mime = bool(int(words[1])), words[2]
                offer = st["offer"][primary]
                if offer is not None:
                    read_end, write_end = os.pipe()
                    offer.receive(mime, write_end)
                    display.flush()
                    os.close(write_end)
                    st["held"].append(read_end)
                emit({"ev": "ok", "cmd": "stall"})
            elif command == "read":
                primary, mime = bool(int(words[1])), words[2]
                seconds = float(words[3]) if len(words) > 3 else 3.0
                offer = st["offer"][primary]
                data = None
                if offer is not None:
                    read_end, write_end = os.pipe()
                    offer.receive(mime, write_end)
                    display.flush()
                    os.close(write_end)
                    chunks = []
                    end = time.time() + seconds
                    complete = False
                    while time.time() < end:
                        ready, _, _ = select.select([read_end], [], [], 0.1)
                        if ready:
                            chunk = os.read(read_end, 1 << 20)
                            if not chunk:
                                complete = True
                                break
                            chunks.append(chunk)
                    os.close(read_end)
                    data = b"".join(chunks).hex() if complete else None
                emit({"ev": "read", "data": data})
    os._exit(0)


if __name__ == "__main__":
    try:
        _helper(sys.argv[1])
    except BaseException as error:  # a crash must show in the test's failure, not vanish
        print(json.dumps({"ev": "crashed", "error": f"{type(error).__name__}: {error}"[:300]}), flush=True)
        os._exit(1)
