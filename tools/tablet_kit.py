#!/usr/bin/env python3
"""Attended kit: real tablet hardware on a window and on a layer surface (TRE-8).

    TESS_RE_ALLOW_REAL_SESSION=1 TESS_RE_TABLET_KIT=1 python3 tools/tablet_kit.py [--seconds N] [--log FILE]

NOT run by CI or by a bot: no private compositor has a tablet, and the simulated events are
tested elsewhere (`tests/test_tablet.py`). This is for the owner, with a real graphics tablet or
a pen display, to see that what the hardware sends reaches `tablet` listeners the way
`Window.simulate("tablet", ...)` does, on both surface kinds the engine reads (a window and a
layer surface; the layer path is the one `winit` does not cover).

What it opens (the HDMI-A-1 screen only; it exits when that screen is not there, and never
touches DP-1):

* a layer surface (an overlay, top left, 640 x 360) with a drawing area; and
* only with `--window`, an ordinary window with the same area. A Wayland client cannot choose a
  screen for a window, so the compositor places it: put the cursor on HDMI-A-1 first and move the
  window there at once if it opens elsewhere.

Draw on each with the pen and the eraser end, press the barrel buttons, tilt and twist, hover
and leave. Each area shows the last report. There is **no quit key**: the kit ends by itself
after `--seconds` (default 90, at most 300), so a pen or a keyboard cannot leave it stuck on the
screen. It sends no input of its own (no `/dev/uinput`).

The results go to a JSON-lines log (`--log`, default `tablet_kit_results.jsonl` in the current
directory): one line per event and a last `summary` line. Read the summary against the checklist
in `docs/contributing.md` ("Tablet kit"), write the results into the pull request or `LOG.md`,
and only then delete the log and this script (the attended-kit rule: document the results
before the kit goes).
"""

from __future__ import annotations

import argparse
import json
import os
import sys
import time
from collections import Counter

OUTPUT = "HDMI-A-1"  # the only screen the kit uses; deliberately not an option
MAX_SECONDS = 300


def parse(argv: list[str] | None = None) -> argparse.Namespace:
    ap = argparse.ArgumentParser(description="Attended tablet kit (see the module docstring).")
    ap.add_argument("--seconds", type=int, default=90, help=f"run time, 1 to {MAX_SECONDS}")
    ap.add_argument("--log", default="tablet_kit_results.jsonl")
    ap.add_argument("--window", action="store_true", help="also open an ordinary window (see the docstring)")
    args = ap.parse_args(argv)
    if not 1 <= args.seconds <= MAX_SECONDS:
        ap.error(f"--seconds must be 1 to {MAX_SECONDS}")
    return args


def summarize(rows: list[dict], pointer_counts: dict[str, int]) -> dict:
    """The facts the checklist asks about, from the events a run logged."""
    out: dict = {"kind": "summary", "surfaces": {}}
    for surface in sorted({r["surface"] for r in rows} | set(pointer_counts)):
        mine = [r for r in rows if r["surface"] == surface]
        touching = [r["pressure"] for r in mine if "tip" in r["buttons"]]
        phases = Counter(r["phase"] for r in mine)
        out["surfaces"][surface] = {
            "events": len(mine),
            "phases": dict(phases),
            "tools": sorted({r["tool"] for r in mine}),
            "buttons": sorted({b for r in mine for b in r["buttons"]}),
            "pressure_max": max(touching, default=0.0),
            "tilt_x": [min((r["tilt_x"] for r in mine), default=0.0), max((r["tilt_x"] for r in mine), default=0.0)],
            "tilt_y": [min((r["tilt_y"] for r in mine), default=0.0), max((r["tilt_y"] for r in mine), default=0.0)],
            "twist_max": max((r["twist"] for r in mine), default=0.0),
            # Every stroke starts with a down and ends with an up; hovers pair up the same way.
            "strokes_balanced": phases["down"] == phases["up"],
            "hovers_balanced": phases["proximity_in"] == phases["proximity_out"],
            # With the engine listening, sway sends no emulated pointer events for the pen. These
            # count any that came anyway (the open question for KWin).
            "pointer_events": pointer_counts.get(surface, 0),
        }
    return out


def main(argv: list[str] | None = None) -> int:
    args = parse(argv)
    if os.environ.get("TESS_RE_ALLOW_REAL_SESSION") != "1" or os.environ.get("TESS_RE_TABLET_KIT") != "1":
        print(
            "This kit opens windows on the real session and needs a tablet in hand.\n"
            "Set TESS_RE_ALLOW_REAL_SESSION=1 and TESS_RE_TABLET_KIT=1 to run it (see the docstring).",
            file=sys.stderr,
        )
        return 2
    from tess_re import App, LayerWindow, Window

    app = App()
    if OUTPUT not in [o.name for o in app.outputs()]:
        print(f"No output named {OUTPUT}; the kit uses that screen only. Nothing opened.", file=sys.stderr)
        return 2

    rows: list[dict] = []
    pointer_counts: dict[str, int] = {}
    started = time.monotonic()
    log = open(args.log, "w", encoding="utf-8")

    def build(surface: str, win) -> None:
        win.root.set(padding=8, fill=(30, 30, 36, 255))
        label = win.create("text", text=f"{surface}: waiting for the pen", color=(240, 240, 240, 255))
        area = win.create("box", width=560, height=240, fill=(60, 60, 72, 255))
        win.root.add_child(label)
        win.root.add_child(area)

        def on_tablet(e) -> None:
            row = {
                "kind": "tablet", "surface": surface, "t": round(time.monotonic() - started, 3),
                "phase": e.phase, "tool": e.tool, "pressure": e.pressure, "tilt_x": e.tilt_x,
                "tilt_y": e.tilt_y, "distance": e.distance, "twist": e.twist,
                "buttons": list(e.buttons), "x": e.window_x, "y": e.window_y,
            }
            rows.append(row)
            log.write(json.dumps(row) + "\n")
            label.set(text=(
                f"{surface}: {e.tool} {e.phase} p={e.pressure:.2f} tilt=({e.tilt_x:.0f},{e.tilt_y:.0f}) "
                f"twist={e.twist:.0f} {'+'.join(e.buttons) or '-'} [{len(rows)} events]"
            ))

        def on_pointer(e) -> None:
            pointer_counts[surface] = pointer_counts.get(surface, 0) + 1

        area.on("tablet", on_tablet)
        for name in ("pointer_down", "pointer_move"):
            area.on(name, on_pointer)

    layer = LayerWindow(
        "tre-tablet-kit", layer="overlay", anchor=("top", "left"), size=(640, 360),
        margin=(40, 0, 0, 40), keyboard="none", output=OUTPUT,
    )
    wins = [layer]
    build("layer", layer)
    app.add_window(layer)
    if args.window:
        window = Window(width=640, height=360, title="tre tablet kit")
        build("window", window)
        app.add_window(window)
        wins.append(window)
    # The only way out is the clock: no key, no click.
    for win in wins:
        win.after(args.seconds * 1000, win.close)
    try:
        app.run()
    finally:
        summary = summarize(rows, pointer_counts)
        log.write(json.dumps(summary) + "\n")
        log.close()
        print(json.dumps(summary, indent=2))
        print(f"\nPer-event log: {args.log}. Write the results down before deleting the kit.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
