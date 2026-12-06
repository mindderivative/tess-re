#!/usr/bin/env python3
"""Prints the test files of one shard, for the live-sway CI job (it runs one shard per matrix entry).

    tools/shard_tests.py COUNT INDEX      # INDEX is 1-based; prints one tests/test_*.py path per line

The split is deterministic: the files that open a window or a compositor (`*_live.py`, `test_layer_*`, `test_kwin_*`,
the ones that run an `App`) are the slow ones, so they are dealt round-robin first, then the rest, which keeps the
shards about equal without timing data. Every test file belongs to exactly one shard; a new file needs no list.
"""

import sys
from pathlib import Path

SLOW = ("_live", "test_layer_", "test_kwin_", "test_popup", "test_keep_alive", "test_terminal", "test_ime", "test_clipboard")


def shard(files: list[str], count: int, index: int) -> list[str]:
    slow = [f for f in files if any(key in Path(f).name for key in SLOW)]
    rest = [f for f in files if f not in slow]
    picked = slow[index - 1 :: count] + rest[index - 1 :: count]
    return sorted(picked)


def main() -> None:
    count, index = int(sys.argv[1]), int(sys.argv[2])
    if not 1 <= index <= count:
        sys.exit(f"INDEX must be 1..{count}")
    files = sorted(str(p) for p in Path("tests").glob("test_*.py"))
    print("\n".join(shard(files, count, index)))


if __name__ == "__main__":
    main()
