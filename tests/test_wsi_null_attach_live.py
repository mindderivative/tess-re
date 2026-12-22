"""Spike S1 for the session-lock design: does Mesa's Vulkan WSI ever attach a NULL buffer?

A session-lock surface must never be committed without a buffer, so the lock design depends on what the
wgpu present path (Mesa WSI) puts on the wire. This test runs a plain `LayerWindow` and a normal `Window`
on the private sway with `WAYLAND_DEBUG=1`, draws, resizes the surface twice, closes it, and parses the
child's protocol trace (its stderr) for `wl_surface@N.attach(nil, ...)` requests, split in segments:

  * steady:   after the first buffer attach, before the first resize;
  * resize:   from the first resize to the end of the resizes;
  * teardown: after the close request (the `destroy` requests, or the end of the trace).

Segments are cut by the app's own marker requests: the child resizes at known moments and sleeps between;
the trace is split by the `ack_configure` requests (layer) or by the count of `attach(wl_buffer` requests
(window has no per-resize request we can name), so the cuts are approximate: the totals are exact.
Only what is certain is asserted (trace captured, child exited 0, at least one attach+commit pair). The
null-attach counts are recorded, not asserted, as a line `SPIKE_RESULT null_attach_steady=N resize=M
teardown=K` (printed, visible with `-s`, and logged at WARNING so it is in the captured log of a failure
and in `-rA` output). A null attach at teardown cannot matter for a lock surface (the lock is gone then),
so it is not asserted either. Per-buffer sizes are NOT derivable (the trace of a dmabuf/shm buffer shows no
extent for Vulkan WSI's `zwp_linux_dmabuf` params without the size in `create_immed(..., w, h, ...)`
being matched to a configure; not attempted), so the ack-versus-buffer-size check (b) is skipped.
"""

import logging
import warnings
import os
import re
import subprocess
import sys
import tempfile
import time

import live_compositor
import pytest

import tess_re

log = logging.getLogger(__name__)

pytestmark = pytest.mark.skipif(
    not sys.platform.startswith("linux") or not tess_re.supports("layer_shell"),
    reason="needs a Wayland compositor with the layer-shell protocol",
)

APP = """
import os, sys, threading, time
from tess_re import App, LayerWindow, Window

kind = os.environ["SPIKE_KIND"]
if kind == "layer":
    win = LayerWindow("tre-spike-wsi", anchor=("top", "left"), size=(200, 100), exclusive_zone=0)
else:
    win = Window(width=200, height=100, title="tre-spike-wsi")
win.root.set(fill=(0x67, 0x50, 0xA4, 0xFF))
app = App()
app.add_window(win)
handle = app.thread_handle()

def resize(w, h):
    if kind == "layer":
        win.set(size=(w, h))
    else:
        win.resize(w, h)

def control():
    time.sleep(1.5)  # steady frames
    sys.stderr.write("SPIKE_MARK resize1\\n"); sys.stderr.flush()
    handle.call_soon(lambda: resize(300, 140))
    time.sleep(1.0)
    sys.stderr.write("SPIKE_MARK resize2\\n"); sys.stderr.flush()
    handle.call_soon(lambda: resize(240, 120))
    time.sleep(1.0)
    sys.stderr.write("SPIKE_MARK close\\n"); sys.stderr.flush()
    handle.call_soon(win.close)

threading.Thread(target=control, daemon=True).start()
app.run()
sys.stderr.write("SPIKE_MARK done\\n")
"""

ATTACH_NULL = re.compile(r"wl_surface[#@]\d+\.attach\(nil")
ATTACH_BUF = re.compile(r"wl_surface[#@]\d+\.attach\(wl_buffer[#@]")
COMMIT = re.compile(r"wl_surface[#@]\d+\.commit\(")
# The app writes SPIKE_MARK lines to the same stderr, interleaved with the protocol trace.
MARK = re.compile(r"SPIKE_MARK (\w+)")


def parse_trace(text: str) -> dict:
    """Counts per segment. Segments are cut by the SPIKE_MARK lines the app writes into the same stream:
    `steady` is up to the first mark, `resize` from `resize1` up to `close`, `teardown` from `close` on.
    Only requests (` -> `) of the client count."""
    segment = "steady"
    out = {
        "null": {"steady": 0, "resize": 0, "teardown": 0},
        "buffer": {"steady": 0, "resize": 0, "teardown": 0},
        "commit": 0,
        "pairs": 0,
    }
    pending_attach = False
    for line in text.splitlines():
        mark = MARK.search(line)
        if mark:
            segment = {"resize1": "resize", "close": "teardown"}.get(mark.group(1), segment)
            continue
        if " -> " not in line:
            continue
        if ATTACH_NULL.search(line):
            out["null"][segment] += 1
            pending_attach = False
        elif ATTACH_BUF.search(line):
            out["buffer"][segment] += 1
            pending_attach = True
        elif COMMIT.search(line):
            out["commit"] += 1
            if pending_attach:
                out["pairs"] += 1
                pending_attach = False
    return out


def test_parse_trace_segments():
    trace = "\n".join(
        [
            "[1.000]  -> wl_surface@12.attach(wl_buffer@20, 0, 0)",
            "[1.001]  -> wl_surface@12.commit()",
            "[1.002] wl_surface@12.attach(nil, 0, 0)",  # an event line, not a request: ignored
            "SPIKE_MARK resize1",
            "[2.000]  -> wl_surface@12.attach(nil, 0, 0)",
            "[2.001]  -> wl_surface@12.attach(wl_buffer@21, 0, 0)",
            "[2.002]  -> wl_surface@12.commit()",
            "SPIKE_MARK resize2",
            "SPIKE_MARK close",
            "[3.000]  -> wl_surface@12.attach(nil, 0, 0)",
            "[3.001]  -> wl_surface@12.commit()",
            "[3.002]  -> wl_surface@12.attach(nil, 0, 0)",
        ]
    )
    got = parse_trace(trace)
    assert got["null"] == {"steady": 0, "resize": 1, "teardown": 2}
    assert got["buffer"] == {"steady": 1, "resize": 1, "teardown": 0}
    assert got["commit"] == 3
    assert got["pairs"] == 2


def test_parse_trace_reads_libwayland_1_24_lines():
    """libwayland 1.24 writes `{queue}  -> wl_surface#12.attach(wl_buffer#20, ...)`: `#` for `@`, a queue name."""
    trace = "\n".join(
        [
            "[1.000] {Default Queue}  -> wl_surface#12.attach(wl_buffer#20, 0, 0)",
            "[1.001] {Default Queue}  -> wl_surface#12.commit()",
            "[1.002] {Default Queue} wl_surface#12.attach(nil, 0, 0)",  # an event line: ignored
            "SPIKE_MARK resize1",
            "[2.000] {Default Queue}  -> wl_surface#12.attach(nil, 0, 0)",
            "[2.001] {Default Queue}  -> wl_surface#12.attach(wl_buffer#21, 0, 0)",
            "[2.002] {Default Queue}  -> wl_surface#12.commit()",
            "SPIKE_MARK close",
            "[3.000] {Default Queue}  -> wl_surface#12.attach(nil, 0, 0)",
        ]
    )
    got = parse_trace(trace)
    assert got["null"] == {"steady": 0, "resize": 1, "teardown": 1}
    assert got["buffer"] == {"steady": 1, "resize": 1, "teardown": 0}
    assert (got["commit"], got["pairs"]) == (2, 2)


@pytest.mark.skipif(live_compositor.skip_reason("sway") is not None, reason="needs the private sway")
@pytest.mark.parametrize("kind", ["layer", "window"])
def test_wsi_null_attach(kind, tmp_path):
    trace_file = tmp_path / f"trace-{kind}.txt"
    with open(trace_file, "wb") as err:
        process = subprocess.Popen(
            [sys.executable, "-I", "-c", APP],
            stdout=subprocess.DEVNULL,
            stderr=err,
            env=dict(os.environ, WAYLAND_DEBUG="1", SPIKE_KIND=kind),
        )
        try:
            code = process.wait(timeout=30)
        except subprocess.TimeoutExpired:
            process.kill()
            process.wait()
            pytest.fail("the child did not end in 30 s")
    text = trace_file.read_text(errors="replace")
    got = parse_trace(text)
    result = (
        f"SPIKE_RESULT kind={kind} null_attach_steady={got['null']['steady']} "
        f"resize={got['null']['resize']} teardown={got['null']['teardown']} "
        f"buffer_attach={sum(got['buffer'].values())} commits={got['commit']} pairs={got['pairs']}"
    )
    print(result)
    log.warning(result)
    # A passing test's output is not shown: a warning is, in pytest's warnings summary (the CI log).
    warnings.warn(result, stacklevel=1)
    # On a failure keep the evidence in the log: every null attach with its neighbors.
    lines = text.splitlines()
    for i, line in enumerate(lines):
        if ATTACH_NULL.search(line) and " -> " in line:
            note = "SPIKE_NULL_ATTACH " + " | ".join(s.strip()[:120] for s in lines[max(0, i - 1) : i + 2])
            log.warning(note)
            warnings.warn(note, stacklevel=1)
    assert text.strip(), "no WAYLAND_DEBUG trace was captured"
    assert code == 0, f"the child exited {code}"
    assert got["pairs"] >= 1, "no attach(buffer)+commit pair in the trace"
