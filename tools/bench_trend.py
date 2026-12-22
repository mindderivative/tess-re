#!/usr/bin/env python3
"""Counter-benchmark trend: parse `BENCH <scenario> <metric> <value>` lines, compare to a baseline.

    bench_trend.py parse bench.txt [--out bench.json] [--history FILE --ref R --sha S]
    bench_trend.py compare bench.txt [--baseline docs/bench-baseline.json] [--threshold 5] [--strict]
    bench_trend.py update bench.txt [--baseline docs/bench-baseline.json]

Informational: exits 0 unless `--strict` and a counter regressed. Stdlib only.
"""

from __future__ import annotations

import argparse
import datetime
import json
import sys

DEFAULT_BASELINE = "docs/bench-baseline.json"


def parse_bench(text: str) -> dict[str, dict[str, float]]:
    """{scenario: {metric: number}} from the BENCH lines of `text` (other lines ignored).

    A repeated scenario/metric keeps the last value; a non-numeric value is skipped.
    """
    out: dict[str, dict[str, float]] = {}
    for line in text.splitlines():
        parts = line.split()
        if len(parts) != 4 or parts[0] != "BENCH":
            continue
        try:
            value = float(parts[3])
        except ValueError:
            continue
        if value == int(value) and "." not in parts[3] and "e" not in parts[3].lower():
            value = int(value)
        out.setdefault(parts[1], {})[parts[2]] = value
    return out


def compare(baseline, now, threshold: float = 5.0):
    """Rows (name, key, baseline|None, now, delta|None, percent|None, status).

    status: new (no baseline), ok, improved, REGRESSION (rose more than `threshold` percent,
    or rose from a baseline of 0).
    """
    rows = []
    for name in sorted(now):
        for key in sorted(now[name]):
            cur = now[name][key]
            base = baseline.get(name, {}).get(key)
            if base is None:
                rows.append((name, key, None, cur, None, None, "new"))
                continue
            delta = cur - base
            pct = None if base == 0 else delta / abs(base) * 100.0
            if delta > 0 and (base == 0 or pct > threshold):
                status = "REGRESSION"
            elif delta < 0:
                status = "improved"
            else:
                status = "ok"
            rows.append((name, key, base, cur, delta, pct, status))
    return rows


def _num(v) -> str:
    return "-" if v is None else f"{v:.6g}"


def format_table(rows) -> str:
    head = ("scenario", "metric", "baseline", "now", "delta", "percent", "status")
    body = [
        (n, k, _num(b), _num(c), _num(d), "-" if p is None else f"{p:+.1f}%", s)
        for n, k, b, c, d, p, s in rows
    ]
    widths = [max(len(r[i]) for r in [head, *body]) for i in range(len(head))]
    lines = ["  ".join(c.ljust(w) for c, w in zip(r, widths)).rstrip() for r in [head, *body]]
    return "\n".join(lines)


def dumps(results) -> str:
    """Deterministic JSON: sorted keys, two-space indent, trailing newline."""
    return json.dumps(results, indent=2, sort_keys=True) + "\n"


def history_line(results, ref: str, sha: str, date: str | None = None) -> str:
    date = date or datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")
    return json.dumps({"ref": ref, "sha": sha, "date": date, "results": results}, sort_keys=True)


def _load_baseline(path: str):
    try:
        with open(path) as f:
            return json.load(f)
    except FileNotFoundError:
        return {}


def main(argv=None) -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("mode", choices=["parse", "compare", "update"])
    ap.add_argument("file", help="file holding the benchmark output")
    ap.add_argument("--baseline", default=DEFAULT_BASELINE)
    ap.add_argument("--threshold", type=float, default=5.0, help="percent increase that counts as a regression")
    ap.add_argument("--strict", action="store_true", help="compare: exit 1 on a regression")
    ap.add_argument("--out", help="write the parsed results as JSON here")
    ap.add_argument("--history", help="append one JSON line {ref, sha, date, results} to this JSONL")
    ap.add_argument("--ref", default="")
    ap.add_argument("--sha", default="")
    args = ap.parse_args(argv)

    with open(args.file, errors="replace") as f:
        now = parse_bench(f.read())
    if not now:
        print("no BENCH lines found", file=sys.stderr)
    if args.out:
        with open(args.out, "w") as f:
            f.write(dumps(now))
    if args.history:
        with open(args.history, "a") as f:
            f.write(history_line(now, args.ref, args.sha) + "\n")

    if args.mode == "parse":
        sys.stdout.write(dumps(now))
    elif args.mode == "update":
        with open(args.baseline, "w") as f:
            f.write(dumps(now))
        print(f"wrote {args.baseline}: {sum(len(v) for v in now.values())} counters")
    else:
        rows = compare(_load_baseline(args.baseline), now, args.threshold)
        print(format_table(rows))
        bad = [r for r in rows if r[6] == "REGRESSION"]
        new = [r for r in rows if r[6] == "new"]
        print(f"\n{len(rows)} counters: {len(bad)} regressed, {len(new)} new (no baseline)")
        if bad and args.strict:
            return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
