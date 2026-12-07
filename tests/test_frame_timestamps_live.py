"""Every frame dict carries `start`, `end` and `input` seconds on `time.monotonic()`'s clock.

Runs in its own process (it needs a display, and skips without one). Frames here come from an
animation, so no input led to them: `input` is `None`.
"""

import os
import subprocess
import sys
import textwrap

import pytest

pytestmark = pytest.mark.skipif(not os.environ.get("DISPLAY") and not os.environ.get("WAYLAND_DISPLAY"),
                                reason="needs a display")


def test_frames_report_start_end_and_input_on_the_monotonic_clock():
    script = textwrap.dedent(
        """
        import time
        from tess_re import App, Window

        w = Window(width=200, height=120)
        box = w.create("box", width=60, height=40, fill=(255, 0, 0, 255))
        w.root.add_child(box)
        box.animate("opacity", 0.3, 600000)
        seen = []

        def on_frame(event):
            seen.append((event.stats, time.monotonic()))
            if len(seen) >= 5:
                w.close()

        w.on("frame", on_frame)
        t0 = time.monotonic()
        app = App()
        app.add_window(w)
        app.run()
        t1 = time.monotonic()
        ok = len(seen) >= 5
        for stats, now in seen:
            ok = ok and t0 <= stats["start"] <= stats["end"] <= now + 0.001 <= t1 + 0.001
            ok = ok and stats["input"] is None
            ok = ok and abs((stats["end"] - stats["start"]) * 1000 - stats["total_ms"]) < 1.0
        last = w.frame_stats()["last"]
        ok = ok and {"start", "end", "input"} <= set(last)
        print(ok)
        """
    )
    result = subprocess.run([sys.executable, "-c", script], capture_output=True, text=True, timeout=60)
    assert result.returncode == 0, result.stderr
    assert result.stdout.strip().splitlines()[-1] == "True"
