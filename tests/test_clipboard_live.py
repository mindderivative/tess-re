"""`app.clipboard` and `App.on("clipboard_changed")` against a real compositor, in both lanes
(`compositor` fixture: sway in `tools/sway_live.sh`, KWin in `tools/kwin_live.sh`).

Two processes meet on the compositor's clipboard:

* the **app**: a tess_re `App` with no window (`run(keep_alive=True)`: no GPU needed), which prints
  every `clipboard_changed` event it gets and answers `Clipboard` calls sent to it on stdin; and
* the **peer** (`tests/wl_data_control.py`): a second Wayland client on the compositor's data-control
  protocol (pywayland, bindings generated from the XML in `tests/data/`) that sets the selection with
  formats the test chooses and reads what the app offers.

Neither uses the real session's clipboard (the compositor is private) and no test injects key input.
`DISPLAY` is removed for the app, so only Wayland data-control can be what works. Contents are test
tokens; nothing is printed on failure but formats, lengths and booleans.
"""

import json
import os
import subprocess
import sys
import time

import pytest

import wl_data_control

pytestmark = [
    pytest.mark.skipif(not sys.platform.startswith("linux"), reason="Wayland data-control is Linux only"),
    pytest.mark.skipif(not wl_data_control.available(), reason="needs pywayland and the data-control XML"),
    pytest.mark.usefixtures("compositor"),
]

APP = r"""
import json, sys, threading, time
from tess_re import App

app = App()
handle = app.thread_handle()
clip = app.clipboard


def out(obj):
    print(json.dumps(obj), flush=True)


events = {}


def changed(event):
    events[event.serial] = event
    out({"ev": "changed", "mimes": event.mimes, "primary": event.primary, "own": event.own,
         "serial": event.serial,
         "public": sorted(n for n in dir(event) if not n.startswith("_")),
         "has_data": any(hasattr(event, n) for n in ("data", "text", "bytes", "content"))})


app.on("clipboard_changed", changed)


def run(cmd):
    op, primary = cmd["op"], cmd.get("primary", False)
    started = time.monotonic()
    if op == "supported":
        value = clip.supported()
    elif op == "mimes":
        value = clip.mimes(primary)
    elif op == "serial":
        value = clip.serial(primary)
    elif op == "read":
        data = clip.read(cmd["mime"], primary, cmd.get("timeout", 0.5), cmd.get("serial"))
        value = None if data is None else data.hex()
    elif op == "read_event":
        data = clip.read_event(events[cmd["serial"]], cmd["mime"], cmd.get("timeout", 0.5))
        value = None if data is None else data.hex()
    elif op == "write":
        value = clip.write({m: bytes.fromhex(h) for m, h in cmd["items"].items()}, primary)
    elif op == "write_size":
        value = clip.write({"image/png": b"\0" * cmd["size"]}, primary)
    elif op == "clear":
        clip.clear(primary)
        value = None
    out({"ev": "result", "id": cmd["id"], "value": value, "elapsed": time.monotonic() - started})


def reader():
    for line in sys.stdin:
        cmd = json.loads(line)
        if cmd["op"] == "stop":
            break
        handle.call_soon(lambda c=cmd: run(c))
    handle.stop()


threading.Thread(target=reader, daemon=True).start()
out({"ev": "started"})
app.run(keep_alive=True)
"""


class AppProcess(wl_data_control.Lines):
    """A windowless tess_re app, driven over stdin."""

    def __init__(self):
        env = {k: v for k, v in os.environ.items() if k != "DISPLAY"}
        process = subprocess.Popen(
            [sys.executable, "-I", "-c", APP],
            stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True, env=env,
        )
        super().__init__(process)
        self.next_id = 0
        self.peer = None
        assert self.wait(lambda e: e["ev"] == "started", 30) is not None, "the app did not start"

    def call(self, op, wait=15.0, **fields):
        """The `(value, seconds)` the app's `Clipboard` call gave. `wait` is how long the test waits
        for the answer; `fields` (a `timeout` among them) go to the app."""
        self.next_id += 1
        ident = self.next_id
        self.process.stdin.write(json.dumps({"op": op, "id": ident, **fields}) + "\n")
        self.process.stdin.flush()
        result = self.wait(lambda e: e["ev"] == "result" and e["id"] == ident, wait)
        assert result is not None, f"the app did not answer {op}; {self.describe()}"
        return result["value"], result["elapsed"]

    def read(self, mime, primary=False, timeout=0.5, serial=None):
        value, _ = self.call("read", mime=mime, primary=primary, timeout=timeout, serial=serial, wait=timeout + 15.0)
        return None if value is None else bytes.fromhex(value)

    def read_event(self, serial, mime, timeout=0.5):
        """`Clipboard.read_event` for the event the app printed with this `serial`."""
        value, _ = self.call("read_event", mime=mime, serial=serial, timeout=timeout, wait=timeout + 15.0)
        return None if value is None else bytes.fromhex(value)

    def write(self, items, primary=False):
        value, _ = self.call("write", items={m: d.hex() for m, d in items.items()}, primary=primary)
        return value

    def changed(self, predicate=lambda e: True, timeout=10.0):
        """The next `clipboard_changed` the app printed for which `predicate` is true; fails, saying
        what the app and the peer did report, when none comes."""
        event = self.wait(lambda e: e["ev"] == "changed" and predicate(e), timeout)
        if event is None:
            peer = getattr(self, "peer", None)
            raise AssertionError(
                "no clipboard_changed matched in "
                f"{timeout} s; {self.describe()}; {peer.describe() if peer else 'no peer'}"
            )
        return event

    def close(self):
        try:
            self.process.stdin.write(json.dumps({"op": "stop"}) + "\n")
            self.process.stdin.close()
            self.process.wait(timeout=10)
        except Exception:
            self.process.kill()


TEXT = "text/plain;charset=utf-8"
PNG_BYTES = b"\x89PNG\r\n\x1a\n" + bytes(range(256)) * 4096  # 1 MiB: several pipe chunks


@pytest.fixture
def app():
    process = AppProcess()
    try:
        protocol, _ = process.call("supported")
        if protocol is None:
            pytest.skip("this compositor has no data-control protocol the app can use")
        yield process
    finally:
        process.close()


@pytest.fixture
def peer(app):
    # After the app: the app's connection is up first, so the peer's first events are not the app's.
    process = wl_data_control.Peer(dict(os.environ))
    app.peer = process
    try:
        yield process
    finally:
        process.close()


def test_supported_names_the_protocol_in_use(app, peer):
    protocol, _ = app.call("supported")
    assert protocol in ("ext-data-control-v1", "zwlr-data-control-v1")
    # The app prefers the ext protocol, like the peer: the two agree on the family.
    assert (protocol == "ext-data-control-v1") == (peer.family == "ext")


def test_a_selection_set_by_another_client_is_announced_with_its_formats_and_no_data(app, peer):
    peer.set({TEXT: b"hello", "image/png": PNG_BYTES})
    event = app.changed(lambda e: TEXT in e["mimes"])
    assert event is not None, "no clipboard_changed for another client's selection"
    assert sorted(event["mimes"]) == sorted([TEXT, "image/png"])
    assert event["primary"] is False and event["own"] is False
    assert event["public"] == ["mimes", "own", "primary", "serial"]
    assert event["has_data"] is False


def test_mimes_lists_what_is_on_offer_without_reading(app, peer):
    peer.set({TEXT: b"hello", "text/uri-list": b"file:///tmp/x\r\n"})
    assert app.changed(lambda e: "text/uri-list" in e["mimes"]) is not None
    value, elapsed = app.call("mimes")
    assert sorted(value) == sorted([TEXT, "text/uri-list"])
    assert elapsed < 0.2


def test_read_returns_the_bytes_the_other_client_offered(app, peer):
    peer.set({TEXT: "héllo ☃".encode(), "image/png": PNG_BYTES})
    assert app.changed(lambda e: "image/png" in e["mimes"]) is not None
    assert app.read(TEXT) == "héllo ☃".encode()
    big = app.read("image/png", timeout=10.0)
    assert big is not None and len(big) == len(PNG_BYTES) and big == PNG_BYTES


def test_read_of_a_format_that_is_not_offered_returns_none_at_once(app, peer):
    peer.set({TEXT: b"hello"})
    assert app.changed(lambda e: TEXT in e["mimes"]) is not None
    value, elapsed = app.call("read", mime="image/png", timeout=5.0)
    assert value is None
    assert elapsed < 1.0, "an unoffered format must not wait for the timeout"


def test_read_with_nothing_selected_returns_none(app, peer):
    peer.clear()
    value, _ = app.call("read", mime=TEXT)
    assert value is None


def test_read_gives_up_at_its_timeout_on_a_source_that_never_answers(app, peer):
    peer.set_silent([TEXT])
    assert app.changed(lambda e: TEXT in e["mimes"]) is not None
    value, elapsed = app.call("read", mime=TEXT, timeout=0.4)
    assert value is None
    assert 0.3 <= elapsed < 3.0, f"the read took {elapsed:.2f} s"
    # And the app is still fine: the next read of a source that answers works.
    peer.set({TEXT: b"second"})
    assert app.changed(lambda e: TEXT in e["mimes"] and not e["own"]) is not None
    assert app.read(TEXT) == b"second"


def test_a_write_is_offered_to_other_clients_in_every_format_with_the_bytes(app, peer):
    ok = app.write({"image/png": PNG_BYTES, TEXT: b"a screenshot"})
    assert ok is True
    heard = peer.selection(lambda e: "image/png" in e["mimes"])
    assert heard is not None, "the other client never heard the app's selection"
    assert sorted(heard["mimes"]) == sorted(["image/png", TEXT])
    assert peer.read(TEXT) == b"a screenshot"
    assert peer.read("image/png", seconds=10.0) == PNG_BYTES


def test_the_apps_own_write_is_announced_as_own_once(app, peer):
    assert app.write({TEXT: b"mine"}) is True
    own = app.changed(lambda e: e["own"] and TEXT in e["mimes"])
    assert own is not None and own["primary"] is False
    assert peer.selection(lambda e: TEXT in e["mimes"]) is not None
    # The compositor's echo of the app's own selection is not told a second time, as anyone's.
    assert app.wait(lambda e: e["ev"] == "changed", 1.0) is None
    # And the app reads its own selection like anyone's.
    assert app.read(TEXT) == b"mine"


def test_a_write_with_a_format_outside_the_allowlist_is_refused_and_offers_nothing(app, peer):
    peer.set({TEXT: b"before"})
    assert app.changed(lambda e: TEXT in e["mimes"]) is not None
    assert app.write({"text/html": b"<b>x</b>"}) is False
    assert app.write({TEXT: b"ok", "application/x-anything": b"no"}) is False
    assert app.write({}) is False
    # The other client's selection stands: nothing was offered.
    assert app.call("mimes")[0] == [TEXT]
    assert app.read(TEXT) == b"before"


def test_a_write_over_the_size_cap_is_refused(app):
    # 64 MiB + 1 in all, made on the app's side so no test pipe carries it: refused before
    # anything is sent.
    ok, _ = app.call("write_size", size=64 * 1024 * 1024 + 1, wait=60.0)
    assert ok is False
    # At exactly the cap the write is accepted.
    ok, _ = app.call("write_size", size=64 * 1024 * 1024, wait=60.0)
    assert ok is True


def test_the_password_hint_is_offered_with_a_write(app, peer):
    assert app.write({TEXT: b"s3cret", "x-kde-passwordManagerHint": b"secret"}) is True
    heard = peer.selection(lambda e: "x-kde-passwordManagerHint" in e["mimes"])
    assert heard is not None
    assert peer.read("x-kde-passwordManagerHint") == b"secret"


def test_another_client_replacing_the_selection_ends_the_apps_offer(app, peer):
    assert app.write({"image/png": PNG_BYTES, TEXT: b"mine"}) is True
    assert app.changed(lambda e: e["own"]) is not None
    peer.set({"text/plain": b"theirs"}, tag="theirs")
    event = app.changed(lambda e: "text/plain" in e["mimes"] and not e["own"])
    assert event is not None and event["mimes"] == ["text/plain"]
    assert app.read("text/plain") == b"theirs"
    # The old formats are gone, and once the other client unsets its selection nothing is left of the
    # app's write: its source was cancelled and its bytes dropped, so there is nothing to read.
    peer.clear()
    assert app.changed(lambda e: e["mimes"] == []) is not None
    assert app.read("image/png") is None
    assert app.read(TEXT) is None


def test_clear_empties_the_clipboard_and_is_announced_as_own(app, peer):
    assert app.write({TEXT: b"mine"}) is True
    assert peer.selection(lambda e: TEXT in e["mimes"]) is not None
    app.call("clear")
    assert peer.selection(lambda e: e["mimes"] == []) is not None
    event = app.changed(lambda e: e["mimes"] == [] and e["own"])
    assert event is not None
    value, _ = app.call("mimes")
    assert value == []


def test_the_primary_selection_is_separate_from_the_clipboard(app, peer):
    if peer.version < 2:
        pytest.skip("this compositor's data-control protocol has no primary selection")
    peer.set({TEXT: b"clip"}, primary=False)
    assert app.changed(lambda e: not e["primary"] and TEXT in e["mimes"]) is not None
    peer.set({TEXT: b"primary"}, primary=True, tag="p")
    if peer.selection(lambda e: TEXT in e["mimes"], timeout=3.0, primary=True) is None:
        pytest.skip("this compositor does not offer a primary selection")
    event = app.changed(lambda e: e["primary"] and TEXT in e["mimes"])
    assert event is not None and event["own"] is False
    assert app.read(TEXT, primary=True) == b"primary"
    assert app.read(TEXT, primary=False) == b"clip"
    assert app.write({TEXT: b"app primary"}, primary=True) is True
    assert peer.selection(lambda e: TEXT in e["mimes"], primary=True) is not None
    assert peer.read(TEXT, primary=True) == b"app primary"
    assert app.read(TEXT) == b"clip"


def test_the_app_stays_responsive_while_a_receiver_stalls_on_its_offer(app, peer):
    assert app.write({"image/png": PNG_BYTES}) is True
    assert peer.selection(lambda e: "image/png" in e["mimes"]) is not None
    # A receiver that asks for the data and never reads it: the app's writer for it stalls (and
    # gives up after a couple of seconds), but nothing else waits for it.
    peer.stall("image/png")
    time.sleep(0.3)
    value, elapsed = app.call("mimes")
    assert "image/png" in value and elapsed < 1.0
    assert app.write({TEXT: b"next"}) is True
    assert peer.selection(lambda e: e["mimes"] == [TEXT]) is not None
    assert peer.read(TEXT) == b"next"


def test_a_read_bound_to_a_serial_is_refused_once_the_selection_has_changed(app, peer):
    peer.set({TEXT: b"first"}, tag="a")
    first = app.changed(lambda e: TEXT in e["mimes"] and not e["own"])
    assert first is not None
    peer.set({TEXT: b"second"}, tag="b")
    second = app.changed(lambda e: e["serial"] > first["serial"])
    assert second is not None and second["mimes"] == [TEXT]
    # The event that described the first selection no longer names the current one.
    assert app.read(TEXT, serial=first["serial"]) is None
    assert app.read(TEXT, serial=second["serial"]) == b"second"
    assert app.read(TEXT) == b"second"
    value, _ = app.call("serial")
    assert value == second["serial"]


def test_read_event_reads_right_after_the_event_and_is_refused_after_the_selection_changed(app, peer):
    peer.set({TEXT: b"first"}, tag="a")
    first = app.changed(lambda e: TEXT in e["mimes"] and not e["own"])
    assert first is not None
    assert app.read_event(first["serial"], TEXT) == b"first"
    peer.set({TEXT: b"second"}, tag="b")
    second = app.changed(lambda e: e["serial"] > first["serial"])
    assert second is not None
    assert app.read_event(first["serial"], TEXT) is None
    assert app.read_event(second["serial"], TEXT) == b"second"


def test_a_foreign_selection_with_the_formats_just_written_is_not_taken_for_the_echo(app, peer):
    # The compositor's first announcement after the write is judged; whatever it is, once our
    # source is cancelled the app has been told of the other client's selection and a read
    # returns that client's bytes, never ours.
    assert app.write({TEXT: b"mine"}) is True
    assert app.changed(lambda e: e["own"]) is not None
    peer.set({TEXT: b"theirs"}, tag="same-formats")
    assert app.changed(lambda e: not e["own"] and TEXT in e["mimes"]) is not None
    assert app.read(TEXT) == b"theirs"


def test_the_serial_of_the_apps_own_write_names_it_until_something_else_is_selected(app, peer):
    assert app.write({TEXT: b"mine"}) is True
    own = app.changed(lambda e: e["own"])
    assert own is not None
    assert app.read(TEXT, serial=own["serial"]) == b"mine"
    # The compositor's echo of the write did not change the serial.
    assert peer.selection(lambda e: TEXT in e["mimes"]) is not None
    time.sleep(0.3)
    assert app.read(TEXT, serial=own["serial"]) == b"mine"
    peer.set({TEXT: b"theirs"}, tag="t")
    later = app.changed(lambda e: not e["own"] and e["serial"] > own["serial"])
    assert later is not None
    assert app.read(TEXT, serial=own["serial"]) is None


def test_a_read_straight_after_a_write_or_clear_never_reaches_the_previous_owner(app, peer):
    peer.set({TEXT: b"the previous owner's secret"}, tag="old")
    assert app.changed(lambda e: TEXT in e["mimes"] and not e["own"]) is not None
    # Right after the write the compositor's echo may not have been handled yet: the read must
    # still be answered from the app's own selection, not the offer of the previous owner.
    assert app.write({TEXT: b"new"}) is True
    assert app.read(TEXT) == b"new"
    app.call("clear")
    assert app.read(TEXT) is None
    assert app.call("mimes")[0] == []


def test_a_request_for_a_format_the_app_did_not_offer_gets_no_data(app, peer):
    assert app.write({TEXT: b"mine"}) is True
    assert peer.selection(lambda e: TEXT in e["mimes"]) is not None
    # The peer asks the compositor for a type that is not on offer: the app's source must write
    # nothing for it (the pipe is closed empty).
    assert peer.read("image/png") in (None, b"")
    assert peer.read(TEXT) == b"mine"


def test_a_hostile_offer_is_cut_down_before_the_app_hears_it(app, peer):
    peer.set_hostile()
    event = app.changed(lambda e: "text/plain" in e["mimes"] and not e["own"])
    assert event is not None
    mimes = event["mimes"]
    assert len(mimes) <= 64
    assert all(len(m.encode()) <= 255 for m in mimes)
    assert all(all(ord(c) >= 0x20 and ord(c) != 0x7F for c in m) for m in mimes)
    assert app.call("mimes")[0] == mimes
    # A name that was dropped cannot be asked for.
    assert app.read("x/" + "a" * 300) is None
    assert app.read("x/ctl\x01") is None
