"""The code-editor hooks of a multiline `text_input`: `style_spans`, `current_line_fill`,
`line_fills`, `fold_marker`, `fold_marker_color`, the line metrics (`line_rect`, `line_count`,
`text_scroll`, `first_visible_line`, `last_visible_line`) and the `text_scroll` event. All
headless: pixels come from `Window.snapshot()`, geometry from the node's own queries, input from
`Window.simulate`."""

import pytest

from tess_re import Window

WHITE = (255, 255, 255, 255)
BLACK = (0, 0, 0, 255)
RED = (255, 0, 0, 255)
GREEN = (0, 255, 0, 255)
BLUE = (0, 0, 255, 255)
LINES = "\n".join(f"line {i}" for i in range(40))


def scene(text="a\nbb\nccc", **props):
    window = Window(width=300, height=300)
    window.root.set(fill=BLACK, padding=0)
    props = {
        "width": 120,
        "height": 100,
        "multiline": True,
        "fill": BLACK,
        "caret_visible": False,
        "position": "absolute",
        "x": 0,
        "y": 0,
        **props,
    }
    field = window.create("text_input", text=text, **props)
    window.root.add_child(field)
    window.advance(16)
    return window, field


def pixel(window, x, y):
    rgba, width, _ = window.snapshot()
    return tuple(rgba[(int(y) * width + int(x)) * 4 :][:4])


def mid(field, line):
    y, height = field.line_rect(line)
    return y + height / 2


# --- the properties: defaults, round trips, validation ---------------------------------------


def test_every_hook_reads_back_its_default_until_set():
    _, field = scene()
    assert field.get("style_spans") == []
    assert field.get("line_fills") == []
    assert field.get("current_line_fill") is None
    assert field.get("fold_marker") is None
    assert field.get("fold_marker_color") is None


def test_the_hooks_round_trip_and_clear():
    _, field = scene()
    spans = [
        (0, 1, {"color": RED, "weight": 700.0, "italic": True}),
        (2, 3, {"underline": True, "strikethrough": True}),
        (3, 4, {}),
    ]
    field.set(
        style_spans=spans,
        current_line_fill=(1, 2, 3, 4),
        line_fills=[(0, RED), (2, BLUE)],
        fold_marker="[..]",
        fold_marker_color=GREEN,
    )
    assert field.get("style_spans") == spans
    assert field.get("current_line_fill") == (1, 2, 3, 4)
    assert field.get("line_fills") == [(0, RED), (2, BLUE)]
    assert field.get("fold_marker") == "[..]"
    assert field.get("fold_marker_color") == GREEN
    field.set(style_spans=[], current_line_fill=None, line_fills=[], fold_marker=None, fold_marker_color=None)
    assert field.get("style_spans") == []
    assert field.get("current_line_fill") is None
    assert field.get("line_fills") == []
    assert field.get("fold_marker") is None
    assert field.get("fold_marker_color") is None


@pytest.mark.parametrize(
    "props",
    [
        {"style_spans": "x"},
        {"style_spans": [(0, 1)]},
        {"style_spans": [(2, 1, {})]},
        {"style_spans": [(-1, 1, {})]},
        {"style_spans": [(0, 1, {"bold": True})]},
        {"style_spans": [(0, 1, {"color": (1, 2, 3)})]},
        {"style_spans": [(0, 1, {"weight": 99})]},
        {"style_spans": [(0, 1, {"weight": 901})]},
        {"style_spans": [(0, 1, {"weight": True})]},
        {"style_spans": [(0, 1, {"weight": "bold"})]},
        {"style_spans": [(0, 1, {"italic": 1})]},
        {"style_spans": [(0, 1, {"underline": "yes"})]},
        {"current_line_fill": "red"},
        {"current_line_fill": (1, 2, 3)},
        {"line_fills": [(0,)]},
        {"line_fills": [(-1, RED)]},
        {"line_fills": [(True, RED)]},
        {"line_fills": [(0, "red")]},
        {"fold_marker": ""},
        {"fold_marker": "a\nb"},
        {"fold_marker": 3},
        {"fold_marker_color": 3},
    ],
)
def test_a_malformed_value_raises_and_changes_nothing(props):
    _, field = scene()
    field.set(fold_marker="keep", style_spans=[(0, 1, {"weight": 700})])
    with pytest.raises(ValueError, match="node property `"):
        field.set(show_whitespace=True, **props)
    assert field.get("fold_marker") == "keep"
    assert field.get("style_spans") == [(0, 1, {"weight": 700.0})]
    assert field.get("show_whitespace") is False


def test_a_range_outside_the_text_is_accepted_and_skipped_at_paint():
    window, field = scene(text="h\u00e9llo", fill=WHITE, font_family="Roboto")
    before = window.snapshot()[0]
    # Inside the two bytes of the accent, past the end, and empty: all valid to set, none painted.
    field.set(style_spans=[(2, 3, {"weight": 900}), (3, 99, {"color": RED}), (4, 4, {"italic": True})])
    window.advance(16)
    assert window.snapshot()[0] == before


@pytest.mark.parametrize(
    "name",
    ["style_spans", "current_line_fill", "line_fills", "fold_marker", "fold_marker_color"],
)
def test_the_properties_apply_only_to_a_text_input(name):
    window = Window(width=100, height=100)
    rect = window.create("box")
    with pytest.raises(ValueError, match=f"`{name}` applies only to a text_input node"):
        rect.set(**{name: None})
    with pytest.raises(ValueError, match=f"`{name}` applies only to a text_input node"):
        rect.get(name)


@pytest.mark.parametrize("name", ["line_count", "text_scroll", "first_visible_line", "last_visible_line"])
def test_the_metrics_apply_only_to_a_text_input_and_cannot_be_set(name):
    window = Window(width=100, height=100)
    rect = window.create("box")
    with pytest.raises(ValueError, match=f"`{name}` applies only to a text_input node"):
        rect.get(name)
    _, field = scene()
    with pytest.raises(ValueError, match="unknown node property"):
        field.set(**{name: 1})


def test_line_rect_applies_only_to_a_text_input_and_checks_its_line():
    window = Window(width=100, height=100)
    with pytest.raises(ValueError, match="line_rect\\(\\) applies only to a text_input node"):
        window.create("box").line_rect(0)
    _, field = scene(text="a\nb")
    assert field.line_rect(1) is not None
    for bad in (-1, 2, 99):
        with pytest.raises(ValueError, match=f"line_rect\\({bad}\\): the text has 2 lines \\(0 to 1\\)"):
            field.line_rect(bad)


# --- line metrics --------------------------------------------------------------------------------


def test_line_count_counts_line_feeds_like_an_editor():
    _, field = scene(text="")
    assert field.get("line_count") == 1
    field.set(text="one")
    assert field.get("line_count") == 1
    field.set(text="one\ntwo\n")
    assert field.get("line_count") == 3, "a trailing line feed starts an empty last line"


def test_line_rect_is_right_straight_after_set_text_with_no_frame():
    _, field = scene(text="a")
    field.set(text=LINES)  # no advance, no snapshot
    rects = [field.line_rect(i) for i in range(40)]
    assert all(r is not None for r in rects)
    ys = [r[0] for r in rects]
    assert ys == sorted(ys) and len(set(ys)) == 40
    pitch = ys[1] - ys[0]
    assert 10 < pitch < 40
    assert all(abs((ys[i + 1] - ys[i]) - pitch) <= 1.0 for i in range(39)), "evenly spaced"
    assert all(abs(h - pitch) <= 2.0 for _, h in rects), "each a row tall"


def test_line_rect_includes_padding_and_the_empty_last_line():
    _, field = scene(text="a\n")
    top = field.line_rect(0)[0]
    field.set(padding=10)
    assert field.line_rect(0)[0] == pytest.approx(top + 10, abs=0.01)
    y0, h0 = field.line_rect(0)
    y1, _ = field.line_rect(1)
    assert y1 == pytest.approx(y0 + h0, abs=0.01), "the empty last line is below the first"


def test_a_wrapped_line_is_one_block_of_all_its_rows():
    _, field = scene(text=("aaaa " * 20).strip() + "\nz", wrap="word")
    (y0, h0), (y1, h1) = field.line_rect(0), field.line_rect(1)
    assert h0 > h1 * 2.5, "several rows against one"
    assert y1 == pytest.approx(y0 + h0, abs=0.01)


def test_a_fold_hides_lines_and_moves_the_following_ones_up():
    text = "l0\nl1\nl2\nl3\nl4"
    _, field = scene(text=text)
    open_rects = [field.line_rect(i) for i in range(5)]
    field.set(folded_ranges=[(5, 11)])  # from the line feed after "l1" to the one after "l3"
    assert field.get("line_count") == 5, "a fold never changes the count"
    assert field.line_rect(0) == open_rects[0]
    assert field.line_rect(1) == open_rects[1]
    assert field.line_rect(2) is None and field.line_rect(3) is None
    assert field.line_rect(4)[0] == open_rects[2][0]
    # The marker's length is the caret's: a longer one pushes the caret after the fold right.
    field.set(selection=(11, 11))
    short = field.caret_rect()[0]
    field.set(fold_marker="[ folded ]")
    assert field.caret_rect()[0] > short + 20
    assert field.get("first_visible_line") == 0 and field.get("last_visible_line") == 4


def test_text_scroll_and_the_visible_lines_follow_a_scroll():
    window, field = scene(text=LINES, scrollbar_show="always")
    assert field.get("text_scroll") == (0.0, 0.0)
    assert field.get("first_visible_line") == 0
    last = field.get("last_visible_line")
    assert 4 <= last < 12, "about a box of rows"
    assert field.line_rect(last)[0] < 100, "the last visible line starts inside the box"
    assert field.line_rect(last + 1)[0] >= 100, "and the next one below it"

    window.simulate("wheel", node=field, delta_y=120)
    window.advance(16)
    x, y = field.get("text_scroll")
    assert x == 0.0 and y > 50
    first = field.get("first_visible_line")
    assert first > 0
    # A line the box cuts at the top still counts; the one above it does not.
    y_first, h_first = field.line_rect(first)
    assert y_first + h_first > 0
    assert field.line_rect(first - 1)[0] + field.line_rect(first - 1)[1] <= 0
    assert field.get("last_visible_line") > last


def test_an_empty_text_shows_line_zero():
    _, field = scene(text="")
    assert (field.get("first_visible_line"), field.get("last_visible_line")) == (0, 0)


# --- the text_scroll event -------------------------------------------------------------------


def test_text_scroll_fires_once_after_a_wheel_and_not_when_nothing_moved():
    window, field = scene(text=LINES, scrollbar_show="always")
    events = []
    field.on("text_scroll", lambda e: events.append((e.x, e.y, e.old_value, e.new_value, e.type)))

    window.advance(16)
    assert events == [], "nothing moved yet"

    window.simulate("wheel", node=field, delta_y=60)
    window.advance(16)
    assert len(events) == 1
    x, y, old, new, kind = events[0]
    assert kind == "text_scroll"
    assert (x, y) == new == field.get("text_scroll")
    assert old == (0.0, 0.0) and y > 20

    window.advance(16)
    window.advance(16)
    assert len(events) == 1, "idle frames fire nothing"

    # Scrolling to the end and past it: one event for the move, none for a wheel that moves nothing.
    window.simulate("wheel", node=field, delta_y=100000)
    window.advance(16)
    assert len(events) == 2
    end = field.get("text_scroll")
    window.simulate("wheel", node=field, delta_y=100000)
    window.advance(16)
    assert len(events) == 2 and field.get("text_scroll") == end


def test_text_scroll_fires_for_the_caret_following_a_move_and_for_set():
    window, field = scene(text=LINES, wrap="word")
    events = []
    field.on("text_scroll", lambda e: events.append(e.y))
    field.focus()
    window.advance(16)
    field.set(selection=(len(LINES), len(LINES)))  # the caret is at the last line: the text follows it
    window.snapshot()  # a headless frame: the follow runs, and reports
    assert len(events) == 1 and events[0] > 0 and events[0] == field.get("text_scroll")[1]
    field.set(selection=(0, 0))
    window.snapshot()
    assert len(events) == 2 and events[1] == 0.0
    window.snapshot()
    assert len(events) == 2, "once for each move"
    # A key moves the caret; the text follows it, and the event comes with the key, no frame needed.
    for _ in range(4):
        window.simulate("key_down", key="page_down")
    assert len(events) > 2 and events[-1] == field.get("text_scroll")[1] > 0



def test_only_an_input_with_a_listener_is_watched_and_off_stops_it():
    window, field = scene(text=LINES, scrollbar_show="always")
    other = window.create(
        "text_input", text=LINES, multiline=True, width=120, height=100, scrollbar_show="always",
        position="absolute", x=0, y=150,
    )
    window.root.add_child(other)
    seen = []
    field.on("text_scroll", lambda e: seen.append(e.target == field))
    window.simulate("wheel", node=other, delta_y=60)
    window.advance(16)
    assert seen == [], "the other input has no listener"
    window.simulate("wheel", node=field, delta_y=60)
    window.advance(16)
    assert seen == [True]
    field.off("text_scroll")
    window.simulate("wheel", node=field, delta_y=60)
    window.advance(16)
    assert seen == [True]


# --- paint ---------------------------------------------------------------------------------------


def test_the_current_line_fill_needs_the_focus_and_covers_the_caret_line():
    window, field = scene(text="a\nbb\nccc", current_line_fill=GREEN)
    edge = 110
    assert pixel(window, edge, mid(field, 1)) == BLACK, "unfocused: nothing is drawn"
    field.focus()
    field.set(selection=(3, 3))  # in "bb"
    window.advance(16)
    assert pixel(window, edge, mid(field, 1)) == GREEN
    assert pixel(window, 60, mid(field, 1)) == GREEN, "full width"
    assert pixel(window, edge, mid(field, 0)) == BLACK
    assert pixel(window, edge, mid(field, 2)) == BLACK
    # It follows the caret.
    field.set(selection=(7, 7))
    window.advance(16)
    assert pixel(window, edge, mid(field, 2)) == GREEN
    assert pixel(window, edge, mid(field, 1)) == BLACK
    field.set(current_line_fill=None)
    window.advance(16)
    assert pixel(window, edge, mid(field, 2)) == BLACK


def test_line_fills_paint_named_lines_and_skip_the_rest():
    window, field = scene(text="a\nbb\nccc", line_fills=[(0, RED), (2, BLUE), (50, GREEN)])
    assert pixel(window, 110, mid(field, 0)) == RED
    assert pixel(window, 110, mid(field, 1)) == BLACK
    assert pixel(window, 110, mid(field, 2)) == BLUE
    field.set(line_fills=[])
    window.advance(16)
    assert pixel(window, 110, mid(field, 0)) == BLACK


def test_a_style_span_changes_only_the_pixels_of_its_range():
    window, field = scene(text="hello world", fill=WHITE, font_family="Roboto", font_size=16)
    base = window.snapshot()[0]
    x6 = int(field.text_rects(0, 6)[-1][0] + field.text_rects(0, 6)[-1][2])

    def changed_columns(rgba):
        return {
            x
            for x in range(120)
            for y in range(40)
            if rgba[(y * 300 + x) * 4 :][:4] != base[(y * 300 + x) * 4 :][:4]
        }

    field.set(style_spans=[(6, 11, {"color": RED})])
    window.advance(16)
    cols = changed_columns(window.snapshot()[0])
    assert cols and min(cols) >= x6 - 1, "only after the range starts"

    field.set(style_spans=[(6, 11, {"weight": 900})])
    window.advance(16)
    cols = changed_columns(window.snapshot()[0])
    assert cols and min(cols) >= x6 - 1
    # The wider letters moved the end of the text with them.
    wide = field.text_rects(0, 11)[-1]
    field.set(style_spans=[])
    assert field.text_rects(0, 11)[-1] != wide


def test_the_fold_marker_color_paints_the_marker():
    window, field = scene(
        text="hello world",
        fill=WHITE,
        font_family="Roboto",
        font_size=16,
        folded_ranges=[(2, 9)],
        fold_marker="MMM",
    )
    rgba = window.snapshot()[0]
    assert not any(rgba[(y * 300 + x) * 4] > 200 and rgba[(y * 300 + x) * 4 + 1] < 80 for x in range(120) for y in range(40))
    field.set(fold_marker_color=RED)
    window.advance(16)
    rgba = window.snapshot()[0]
    reds = [(x, y) for x in range(120) for y in range(40) if rgba[(y * 300 + x) * 4] > 200 and rgba[(y * 300 + x) * 4 + 1] < 80]
    assert reds, "the marker is red"
    assert min(x for x, _ in reds) >= 8, "and the text before it is not"


def test_an_obscured_input_has_no_line_blocks_and_no_fills():
    window, field = scene(text="ab\ncd", obscured=True, current_line_fill=GREEN, line_fills=[(1, RED)])
    field.focus()
    window.advance(16)
    assert field.get("line_count") == 2
    assert field.line_rect(0) is None and field.line_rect(1) is None
    assert (field.get("first_visible_line"), field.get("last_visible_line")) == (0, 0)
    rgba = window.snapshot()[0]
    assert not any(rgba[(y * 300 + x) * 4 + 1] > 200 and rgba[(y * 300 + x) * 4] < 60 for x in range(120) for y in range(100))
    assert not any(rgba[(y * 300 + x) * 4] > 200 and rgba[(y * 300 + x) * 4 + 1] < 60 for x in range(120) for y in range(100))
