#!/usr/bin/env python3
"""Prints the test files of one shard, for the live-sway CI job (it runs one shard per matrix entry).

    tools/shard_tests.py COUNT INDEX      # INDEX is 1-based; prints one tests/test_*.py path per line

Deterministic and balanced: each file has a weight (seconds it took in a CI run, `tools/shard_weights.json`; a file not
listed counts 1 s) and the files go, heaviest first, to the shard with the least weight so far. Every test file belongs
to exactly one shard and a new file needs no entry. Refresh the weights from a run's logs when the shards drift apart
(one file, `test_layer_window_live.py`, alone is about 400 s: a shard cannot be shorter than it).
"""

import json
import sys
from pathlib import Path

DEFAULT_WEIGHT = 1


def shards(files: list[str], weights: dict[str, int], count: int) -> list[list[str]]:
    bins: list[list[str]] = [[] for _ in range(count)]
    load = [0] * count
    for f in sorted(files, key=lambda f: (-weights.get(f, DEFAULT_WEIGHT), f)):
        lightest = min(range(count), key=lambda i: (load[i], i))
        bins[lightest].append(f)
        load[lightest] += weights.get(f, DEFAULT_WEIGHT)
    return [sorted(b) for b in bins]


def main() -> None:
    count, index = int(sys.argv[1]), int(sys.argv[2])
    if not 1 <= index <= count:
        sys.exit(f"INDEX must be 1..{count}")
    weights = json.loads((Path(__file__).parent / "shard_weights.json").read_text())
    files = sorted(str(p) for p in Path("tests").glob("test_*.py"))
    print("\n".join(shards(files, weights, count)[index - 1]))


if __name__ == "__main__":
    main()
