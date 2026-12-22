"""`tools/bench_trend.py`: parsing BENCH lines, comparing with a baseline, writing it back."""

import json
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent / "tools"))
import bench_trend as bt  # noqa: E402

SAMPLE = """running 1 test
BENCH editor_keystroke frames 50
BENCH editor_keystroke shapes_per_frame 1.000
BENCH editor_blink memo_hits 0
BENCH bad line here too
BENCH editor_blink word notanumber
test result: ok
"""


def test_parse_ignores_noise_and_keeps_numbers():
    got = bt.parse_bench(SAMPLE)
    assert got == {
        "editor_keystroke": {"frames": 50, "shapes_per_frame": 1.0},
        "editor_blink": {"memo_hits": 0},
    }
    assert isinstance(got["editor_keystroke"]["frames"], int)


def test_parse_last_value_wins():
    assert bt.parse_bench("BENCH a m 1\nBENCH a m 2\n") == {"a": {"m": 2}}


def test_compare_statuses():
    base = {"a": {"up_small": 100, "up_big": 100, "down": 100, "same": 5, "zero": 0}}
    now = {
        "a": {"up_small": 104, "up_big": 106, "down": 50, "same": 5, "zero": 1, "fresh": 3},
        "b": {"x": 1},
    }
    status = {(r[0], r[1]): r[6] for r in bt.compare(base, now, 5.0)}
    assert status[("a", "up_small")] == "ok"
    assert status[("a", "up_big")] == "REGRESSION"
    assert status[("a", "down")] == "improved"
    assert status[("a", "same")] == "ok"
    assert status[("a", "zero")] == "REGRESSION"
    assert status[("a", "fresh")] == "new"
    assert status[("b", "x")] == "new"


def test_compare_empty_baseline_is_all_new():
    rows = bt.compare({}, {"a": {"m": 1}})
    assert [r[6] for r in rows] == ["new"]
    assert "new" in bt.format_table(rows)


def test_dumps_is_deterministic_and_sorted():
    a = bt.dumps({"b": {"y": 1, "x": 2}, "a": {"z": 0.5}})
    b = bt.dumps({"a": {"z": 0.5}, "b": {"x": 2, "y": 1}})
    assert a == b and a.endswith("\n")
    assert list(json.loads(a)) == ["a", "b"]


def test_main_update_then_strict_compare(tmp_path):
    bench = tmp_path / "b.txt"
    base = tmp_path / "base.json"
    bench.write_text("BENCH a m 10\n")
    assert bt.main(["update", str(bench), "--baseline", str(base)]) == 0
    assert json.loads(base.read_text()) == {"a": {"m": 10}}
    assert bt.main(["compare", str(bench), "--baseline", str(base), "--strict"]) == 0
    bench.write_text("BENCH a m 20\n")
    assert bt.main(["compare", str(bench), "--baseline", str(base)]) == 0
    assert bt.main(["compare", str(bench), "--baseline", str(base), "--strict"]) == 1


def test_history_line_roundtrip():
    line = bt.history_line({"a": {"m": 1}}, "main", "abc", "2026-01-01T00:00:00Z")
    assert json.loads(line) == {"ref": "main", "sha": "abc", "date": "2026-01-01T00:00:00Z", "results": {"a": {"m": 1}}}
