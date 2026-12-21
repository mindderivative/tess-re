#!/usr/bin/env python3
"""Runs the marked Python examples in docs/guide/*.md, so a guide page cannot drift from the API.

    python tools/doc_examples.py                      # every page in docs/guide
    python tools/doc_examples.py docs/guide/text.md   # one or more pages

Needs the built `tess_re` extension (the examples import it); the CI job "Python extension" runs it
after `Run every example`. It opens no window: `DISPLAY` and `WAYLAND_DISPLAY` are removed from the
environment first, so `Window`, `LayerWindow`, `simulate`, `advance` and `snapshot` run headless and
`App.run()` returns `None` at once. A block that does not finish in `--timeout` seconds (60 by
default) ends the whole run with a stack trace.

How a page marks its examples (plain Markdown comments, so the site renders them as ordinary
`python` fences and nothing shows):

    <!-- doctest -->            on the line directly above a ```python fence: run this block
    <!-- doctest skip -->       the same, but do not run it (it needs a compositor, a GPU or the network)
    <!-- doctest-setup          a hidden block, anywhere on the page, run before every other block:
    from tess_re import Window
    window = Window(width=640, height=400)
    -->

Rules:

- Unmarked `python` fences are prose: never run, never counted.
- One namespace per page: a later block sees the names an earlier one (and the setup) made.
- A block's expected result is an `assert` inside it. A block that raises, or exits, fails; the run
  prints `page:line` (the real line in the page) and the error, goes on, and exits 1 at the end.
- A marker not followed directly by a ```python fence, an unclosed fence and an unclosed setup comment
  are errors, so a mistake never silently drops a block.
- A fence is only seen at the start of a line (not inside a list or an admonition).
"""

from __future__ import annotations

import argparse
import faulthandler
import os
import re
import sys
import traceback
from dataclasses import dataclass, field
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
GUIDE = ROOT / "docs" / "guide"

MARKER = re.compile(r"^<!--\s*doctest(?:\s+(skip))?\s*-->\s*$")
SETUP_OPEN = re.compile(r"^<!--\s*doctest-setup\s*$")
SETUP_CLOSE = re.compile(r"^-->\s*$")
FENCE = re.compile(r"^(?P<run>`{3,}|~{3,})(?P<info>.*)$")
HEADLESS = ("DISPLAY", "WAYLAND_DISPLAY")


class DocError(Exception):
    """A page that cannot be read as marked: carries the 1-based line."""

    def __init__(self, line: int, message: str) -> None:
        super().__init__(message)
        self.line = line
        self.message = message


@dataclass
class Block:
    line: int  # the 1-based line of the block's first line of code
    source: str
    skip: bool = False


@dataclass
class Page:
    name: str
    setup: list[Block] = field(default_factory=list)
    blocks: list[Block] = field(default_factory=list)


@dataclass
class Result:
    name: str
    run: int = 0
    skipped: int = 0
    failed: int = 0
    not_run: int = 0  # blocks left alone because the page's setup failed
    messages: list[str] = field(default_factory=list)


def parse(text: str, name: str = "page.md") -> Page:
    """The marked blocks and the setup of one page. Raises `DocError` for a mark that leads nowhere."""
    page = Page(name)
    lines = text.splitlines()
    pending: tuple[int, bool] | None = None  # (line of the marker, skip) waiting for its fence
    i = 0
    while i < len(lines):
        line, number = lines[i], i + 1
        fence = FENCE.match(line)
        if pending is not None:
            if not (fence and fence["info"].strip() == "python"):
                raise DocError(pending[0], "a doctest marker must be on the line directly above a ```python fence")
        if fence:
            run, info = fence["run"], fence["info"].strip()
            end = next((j for j in range(i + 1, len(lines)) if closes(lines[j], run)), None)
            if end is None:
                raise DocError(number, f"the {run}{info} fence is never closed")
            if pending is not None:
                page.blocks.append(Block(number + 1, "\n".join(lines[i + 1 : end]), pending[1]))
                pending = None
            i = end + 1
            continue
        if SETUP_OPEN.match(line):
            end = next((j for j in range(i + 1, len(lines)) if SETUP_CLOSE.match(lines[j])), None)
            if end is None:
                raise DocError(number, "the doctest-setup comment is never closed with -->")
            page.setup.append(Block(number + 1, "\n".join(lines[i + 1 : end])))
            i = end + 1
            continue
        marker = MARKER.match(line)
        if marker:
            pending = (number, bool(marker[1]))
        i += 1
    if pending is not None:
        raise DocError(pending[0], "a doctest marker must be on the line directly above a ```python fence")
    return page


def closes(line: str, run: str) -> bool:
    """Whether `line` closes a fence opened with `run` (the same character, at least as many)."""
    stripped = line.rstrip()
    return bool(stripped) and set(stripped) == {run[0]} and len(stripped) >= len(run)


def failure_line(block: Block, filename: str, exc: BaseException) -> int:
    """The page line the error came from: the innermost frame inside the block, else the block's start."""
    line = None
    if isinstance(exc, SyntaxError) and exc.filename == filename and exc.lineno:
        line = exc.lineno
    for frame in traceback.extract_tb(exc.__traceback__):
        if frame.filename == filename and frame.lineno:
            line = frame.lineno
    return block.line + (line or 1) - 1


def execute(page: Page, block: Block, namespace: dict, result: Result, kind: str, timeout: float | None) -> bool:
    """Runs one block in the page's namespace; records a failure and returns False if it raised."""
    filename = f"{page.name}:{block.line}"
    if timeout:
        faulthandler.dump_traceback_later(timeout, exit=True, file=sys.__stderr__)  # a real descriptor, also under pytest's capture
    try:
        exec(compile(block.source, filename, "exec"), namespace)
        return True
    except BaseException as exc:  # noqa: BLE001 -- a block that calls sys.exit must fail, not end the run
        if isinstance(exc, KeyboardInterrupt):
            raise
        line = failure_line(block, filename, exc)
        code = block.source.splitlines()[line - block.line] if 0 <= line - block.line < len(block.source.splitlines()) else ""
        detail = "".join(traceback.format_exception_only(type(exc), exc)).rstrip()
        result.messages.append(f"FAIL {page.name}:{line}: {kind}\n    {code.strip()}\n    {detail}")
        return False
    finally:
        if timeout:
            faulthandler.cancel_dump_traceback_later()


def run_page(page: Page, timeout: float | None = None) -> Result:
    """Runs a page: its setup first, then each marked block in order, all in one namespace."""
    result = Result(page.name)
    namespace: dict = {"__name__": "__doctest__"}
    for block in page.setup:
        if not execute(page, block, namespace, result, "the page's doctest-setup", timeout):
            result.failed += 1
            result.not_run = sum(1 for b in page.blocks if not b.skip)
            result.skipped = sum(1 for b in page.blocks if b.skip)
            return result
    for block in page.blocks:
        if block.skip:
            result.skipped += 1
        elif execute(page, block, namespace, result, "a doctest block", timeout):
            result.run += 1
        else:
            result.failed += 1
    return result


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("pages", nargs="*", type=Path, help="Markdown pages (default: docs/guide/*.md)")
    parser.add_argument("--timeout", type=float, default=60.0, help="seconds one block may take (default 60)")
    args = parser.parse_args(argv)
    # The display variables go only for the run: a caller (a test) gets its environment back.
    saved = {var: os.environ.pop(var) for var in HEADLESS if var in os.environ}
    try:
        return run_pages(args)
    finally:
        os.environ.update(saved)


def run_pages(args: argparse.Namespace) -> int:
    paths = args.pages or sorted(GUIDE.glob("*.md"))
    totals = Result("total")
    bad = False
    for path in paths:
        try:
            name = str(path.resolve().relative_to(ROOT))
        except ValueError:
            name = str(path)
        try:
            page = parse(path.read_text(encoding="utf-8"), name)
        except DocError as err:
            print(f"FAIL {name}:{err.line}: {err.message}")
            bad = True
            continue
        if not page.blocks and not page.setup:
            continue
        result = run_page(page, args.timeout)
        for message in result.messages:
            print(message)
        extra = f", {result.not_run} not run (setup failed)" if result.not_run else ""
        print(f"{name}: {result.run} run, {result.skipped} skipped, {result.failed} failed{extra}")
        totals.run += result.run
        totals.skipped += result.skipped
        totals.failed += result.failed
    print(f"total: {totals.run} run, {totals.skipped} skipped, {totals.failed} failed")
    return 1 if bad or totals.failed else 0


if __name__ == "__main__":
    sys.exit(main())
