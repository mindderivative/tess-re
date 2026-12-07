"""`folded_ranges`, `syntax_spans` and `style_spans` follow the engine's own edits through the REAL key
path: a click focuses the `text_input`, then `Window.simulate("key_down", key=..., ctrl=..., shift=...)`
and `simulate("input", text=...)` edit it exactly as the platform layer's events do (engine-core
`TextFieldState::splice` moves the ranges; its Rust tests call the tree directly). After every step
the three properties read back the exact shifted values, and none of them is empty or past the end.

The rules (`shifted` in engine-core `node.rs`): an edit that ends at or before a range's start
(including an insertion exactly at it) moves it; an edit at or after its end (including an insertion
exactly at it) leaves it; an edit strictly inside changes its end; an edit that overlaps one end
keeps what is outside it; an edit that covers it drops it.

`simulate` holds `ctrl`/`shift` for the event (`with_modifiers` in `window_events.rs` sets the
listeners' modifiers, `dispatch.rs` copies them to the tree before dispatch), so Ctrl+Backspace and
Ctrl+Delete reach the engine's word delete the way a held key does."""

import pytest

from tess_re import Window

BLACK = (0, 0, 0, 255)
WHITE = (255, 255, 255, 255)
RED = (255, 0, 0, 255)

#: Lines "ab", "cdef", "gh"; the fold hides "cdef" (3..7, right after the first line feed), a syntax
#: span covers it and a style span covers "de".
BASE = "ab\ncdef\ngh"
#: Words on three lines: "foo bar", "baz qux", "end"; the fold is the whole second line.
WORDS = "foo bar\nbaz qux\nend"


def scene(text, fold, syntax, style, at, anchor=None, **props):
    """A focused multiline `text_input` with one range of each kind, the caret at `at` (and the
    selection's other end at `anchor`). A click gives it the focus, as a user would."""
    window = Window(width=300, height=300)
    window.root.set(fill=BLACK, padding=0)
    field = window.create(
        "text_input",
        text=text,
        width=120,
        height=100,
        multiline=True,
        fill=WHITE,
        caret_visible=False,
        position="absolute",
        x=0,
        y=0,
        folded_ranges=[fold] if fold else [],
        syntax_spans=[(*syntax, RED)] if syntax else [],
        style_spans=[(*style, {"underline": True})] if style else [],
        **props,
    )
    window.root.add_child(field)
    window.advance(16)
    window.simulate("click", node=field)
    field.set(selection=tuple(sorted((at if anchor is None else anchor, at))))
    return window, field


def key(window, name, **modifiers):
    window.simulate("key_down", key=name, **modifiers)


def check(field, text, fold, syntax, style):
    """The text and the three range properties read back exactly; none is empty or past the end."""
    assert field.get("text") == text
    folds = field.get("folded_ranges")
    syntaxes = field.get("syntax_spans")
    styles = field.get("style_spans")
    assert folds == ([fold] if fold else [])
    assert [(s, e) for s, e, _ in syntaxes] == ([syntax] if syntax else [])
    assert [(s, e) for s, e, _ in styles] == ([style] if style else [])
    # What the span says about the text is not touched, only where it is.
    assert all(color == RED for _, _, color in syntaxes)
    assert all(look == {"underline": True} for _, _, look in styles)
    size = len(text.encode())
    for start, end in [*folds, *[(s, e) for s, e, _ in syntaxes], *[(s, e) for s, e, _ in styles]]:
        assert start < end <= size, f"empty or past the end: {start}..{end} of {size} bytes"


def enter(window):
    key(window, "enter")


def space(window):
    key(window, "space")


def tab(window):
    key(window, "tab")


def backspace(window):
    key(window, "backspace")


def delete(window):
    key(window, "delete")


def ctrl_backspace(window):
    key(window, "backspace", ctrl=True)


def ctrl_delete(window):
    key(window, "delete", ctrl=True)


def typed(text):
    return lambda window: window.simulate("input", text=text)


# (id, text, fold, syntax, style, caret, selection anchor, action, expected text, then fold/syntax/style)
CASES = [
    # An insertion at the end of the line right before the fold is at 2, before the fold's start (3):
    # all three move. One exactly at the fold's start (3) moves them too.
    ("enter-before-the-fold", BASE, (3, 7), (3, 7), (4, 6), 2, None, enter, "ab\n\ncdef\ngh", (4, 8), (4, 8), (5, 7)),
    ("enter-at-the-fold-start", BASE, (3, 7), (3, 7), (4, 6), 3, None, enter, "ab\n\ncdef\ngh", (4, 8), (4, 8), (5, 7)),
    ("space-before-the-fold", BASE, (3, 7), (3, 7), (4, 6), 0, None, space, " ab\ncdef\ngh", (4, 8), (4, 8), (5, 7)),
    ("tab-before-the-fold", BASE, (3, 7), (3, 7), (4, 6), 0, None, tab, "\tab\ncdef\ngh", (4, 8), (4, 8), (5, 7)),
    # Typing before the fold: ASCII, and a two-byte character counts its bytes.
    ("type-before-the-fold", BASE, (3, 7), (3, 7), (4, 6), 1, None, typed("XYZ"), "aXYZb\ncdef\ngh", (6, 10), (6, 10), (7, 9)),
    ("type-two-bytes-before-the-fold", BASE, (3, 7), (3, 7), (4, 6), 1, None, typed("\u00e9"), "a\u00e9b\ncdef\ngh", (5, 9), (5, 9), (6, 8)),
    # An insertion exactly at the end of a range leaves it alone.
    ("type-at-the-fold-end", BASE, (3, 7), (3, 7), (4, 6), 7, None, typed("Q"), "ab\ncdefQ\ngh", (3, 7), (3, 7), (4, 6)),
    # Typing inside a range grows it.
    ("type-inside-the-spans", "abcdef", None, (1, 5), (2, 5), 3, None, typed("\u00e9"), "abc\u00e9def", None, (1, 7), (2, 7)),
    ("type-at-a-span-end", "abcdef", None, (1, 5), (2, 5), 5, None, typed("Q"), "abcdeQf", None, (1, 5), (2, 5)),
    ("type-at-a-span-start", "abcdef", None, (1, 5), (2, 5), 1, None, typed("Q"), "aQbcdef", None, (2, 6), (3, 6)),
    # Backspace next to the fold: removing the line feed before it moves it; removing its last
    # character shortens it (and the style span that ended there is left alone).
    ("backspace-at-the-fold-start", BASE, (3, 7), (3, 7), (4, 6), 3, None, backspace, "abcdef\ngh", (2, 6), (2, 6), (3, 5)),
    ("backspace-at-the-fold-end", BASE, (3, 7), (3, 7), (4, 6), 7, None, backspace, "ab\ncde\ngh", (3, 6), (3, 6), (4, 6)),
    # Delete next to the fold.
    ("delete-before-the-fold", BASE, (3, 7), (3, 7), (4, 6), 2, None, delete, "abcdef\ngh", (2, 6), (2, 6), (3, 5)),
    ("delete-at-the-fold-start", BASE, (3, 7), (3, 7), (4, 6), 3, None, delete, "ab\ndef\ngh", (3, 6), (3, 6), (3, 5)),
    ("delete-at-the-fold-end", BASE, (3, 7), (3, 7), (4, 6), 7, None, delete, "ab\ncdefgh", (3, 7), (3, 7), (4, 6)),
    # A selection delete: covering the whole fold drops all three; overlapping its start keeps the
    # part outside the selection; typing over that selection puts none of the new text in them.
    ("selection-over-the-fold", BASE, (3, 7), (3, 7), (4, 6), 8, 2, backspace, "abgh", None, None, None),
    ("selection-over-the-fold-start", BASE, (3, 7), (3, 7), (4, 6), 5, 1, backspace, "aef\ngh", (1, 3), (1, 3), (1, 2)),
    ("selection-over-the-fold-end-with-delete", BASE, (3, 7), (3, 7), (4, 6), 1, 5, delete, "aef\ngh", (1, 3), (1, 3), (1, 2)),
    ("type-over-a-selection", BASE, (3, 7), (3, 7), (4, 6), 5, 1, typed("XY"), "aXYef\ngh", (3, 5), (3, 5), (3, 4)),
    # Ctrl+Backspace and Ctrl+Delete delete a word, and the ranges move with that edit.
    ("ctrl-backspace-after-a-span", WORDS, (8, 15), (4, 7), (12, 15), 7, None, ctrl_backspace, "foo \nbaz qux\nend", (5, 12), None, (9, 12)),
    # At a line start only the line feed goes (the line joins the one above); the word before it stays.
    ("ctrl-backspace-at-the-fold-start-joins-the-line", WORDS, (8, 15), (4, 7), (12, 15), 8, None, ctrl_backspace, "foo barbaz qux\nend", (7, 14), (4, 7), (11, 14)),
    ("ctrl-backspace-at-the-fold-end", WORDS, (8, 15), (4, 7), (12, 15), 15, None, ctrl_backspace, "foo bar\nbaz \nend", (8, 12), (4, 7), None),
    ("ctrl-delete-at-the-start", WORDS, (8, 15), (4, 7), (12, 15), 0, None, ctrl_delete, " bar\nbaz qux\nend", (5, 12), (1, 4), (9, 12)),
    ("ctrl-delete-across-a-span-end", WORDS, (8, 15), (4, 7), (12, 15), 5, None, ctrl_delete, "foo b\nbaz qux\nend", (6, 13), (4, 5), (10, 13)),
    # At a line end: the line feed and the next line's first token; the ranges before the edit stay.
    ("ctrl-delete-at-the-fold-end-takes-the-next-line-start", WORDS, (8, 15), (4, 7), (12, 15), 15, None, ctrl_delete, "foo bar\nbaz qux", (8, 15), (4, 7), (12, 15)),
    ("ctrl-delete-at-a-line-end-before-the-fold", WORDS, (8, 15), (4, 7), (12, 15), 7, None, ctrl_delete, "foo bar qux\nend", (7, 11), (4, 7), (8, 11)),
    # A selection goes first for Ctrl+Backspace as for Backspace.
    ("ctrl-backspace-with-a-selection", WORDS, (8, 15), (4, 7), (12, 15), 6, 2, ctrl_backspace, "for\nbaz qux\nend", (4, 11), (2, 3), (8, 11)),
]


@pytest.mark.parametrize(
    "text, fold, syntax, style, at, anchor, action, want_text, want_fold, want_syntax, want_style",
    [case[1:] for case in CASES],
    ids=[case[0] for case in CASES],
)
def test_a_real_key_moves_the_ranges_with_the_edit(
    text, fold, syntax, style, at, anchor, action, want_text, want_fold, want_syntax, want_style
):
    window, field = scene(text, fold, syntax, style, at, anchor)
    check(field, text, fold, syntax, style)
    action(window)
    check(field, want_text, want_fold, want_syntax, want_style)


def test_typing_and_taking_it_back_returns_every_range_to_where_it_was():
    window, field = scene(BASE, (3, 7), (3, 7), (4, 6), 0)
    window.simulate("input", text="XY")
    check(field, "XYab\ncdef\ngh", (5, 9), (5, 9), (6, 8))
    enter(window)
    check(field, "XY\nab\ncdef\ngh", (6, 10), (6, 10), (7, 9))
    backspace(window)
    check(field, "XYab\ncdef\ngh", (5, 9), (5, 9), (6, 8))
    backspace(window)
    backspace(window)
    check(field, BASE, (3, 7), (3, 7), (4, 6))
    assert field.get("selection") == (0, 0)


def test_a_run_of_keys_keeps_every_range_on_its_text_and_none_empty():
    window, field = scene(WORDS, (8, 15), (4, 7), (12, 15), 3)
    # Space at 3 -> the span 4..7 is after it; everything from there moves by 1.
    space(window)
    check(field, "foo  bar\nbaz qux\nend", (9, 16), (5, 8), (13, 16))
    # Ctrl+Backspace at 4 removes the space before the caret and the word before it.
    ctrl_backspace(window)
    check(field, " bar\nbaz qux\nend", (5, 12), (1, 4), (9, 12))
    # End of the first line, then Enter: an insertion at 4 (the span's end is at 4: unchanged span,
    # the fold and style span after it move).
    key(window, "end")
    enter(window)
    check(field, " bar\n\nbaz qux\nend", (6, 13), (1, 4), (10, 13))
    # Delete the new line feed again.
    backspace(window)
    check(field, " bar\nbaz qux\nend", (5, 12), (1, 4), (9, 12))


def test_an_ime_commit_moves_the_ranges_and_its_preview_does_not():
    window, field = scene(BASE, (3, 7), (3, 7), (4, 6), 1)
    window.simulate("ime_preedit", text="ni", cursor=(0, 2))
    check(field, BASE, (3, 7), (3, 7), (4, 6))
    window.simulate("ime_preedit", text="")
    window.simulate("input", text="\u4f60")  # three bytes
    check(field, "a\u4f60b\ncdef\ngh", (6, 10), (6, 10), (7, 9))


def test_a_field_with_no_ranges_stays_without_ranges_after_editing_keys():
    window, field = scene("abc", None, None, None, 1)
    window.simulate("input", text="x")
    enter(window)
    backspace(window)
    delete(window)
    ctrl_backspace(window)
    check(field, field.get("text"), None, None, None)
    assert field.get("style_spans") == []


# -- Ctrl+Backspace and Ctrl+Delete delete a word in a plain input, through simulate ------------


def plain(text, at, **props):
    window = Window(width=300, height=300)
    window.root.set(fill=BLACK, padding=0)
    field = window.create("text_input", text=text, width=200, height=80, fill=WHITE, caret_visible=False, **props)
    window.root.add_child(field)
    window.advance(16)
    window.simulate("click", node=field)
    field.set(selection=(at, at))
    return window, field


@pytest.mark.parametrize("props", [{"multiline": True}, {}], ids=["multiline", "single-line"])
def test_ctrl_backspace_deletes_the_word_before_the_caret_and_plain_backspace_one_character(props):
    window, field = plain("hello world", 11, **props)
    key(window, "backspace")
    assert (field.get("text"), field.get("selection")) == ("hello worl", (10, 10))
    key(window, "backspace", ctrl=True)
    assert (field.get("text"), field.get("selection")) == ("hello ", (6, 6))
    key(window, "backspace", ctrl=True)
    assert (field.get("text"), field.get("selection")) == ("", (0, 0))


@pytest.mark.parametrize("props", [{"multiline": True}, {}], ids=["multiline", "single-line"])
def test_ctrl_delete_deletes_the_word_after_the_caret_and_plain_delete_one_character(props):
    window, field = plain("hello world", 0, **props)
    key(window, "delete")
    assert (field.get("text"), field.get("selection")) == ("ello world", (0, 0))
    key(window, "delete", ctrl=True)  # the word only: the space after it stays
    assert (field.get("text"), field.get("selection")) == (" world", (0, 0))
    key(window, "delete", ctrl=True)
    assert (field.get("text"), field.get("selection")) == ("", (0, 0))


def test_ctrl_backspace_and_ctrl_delete_at_a_line_break_in_a_multiline_input():
    window, field = plain("first line\nsecond line", 11, multiline=True)  # the start of line 2
    key(window, "backspace", ctrl=True)  # only the line feed: the word before it stays
    assert field.get("text") == "first linesecond line"
    window, field = plain("first line\nsecond line", 10, multiline=True)  # the end of line 1
    key(window, "delete", ctrl=True)  # the line feed and the first token of the next line
    assert field.get("text") == "first line line"


def test_the_ctrl_word_delete_is_the_ctrl_key_held_by_simulate_and_nothing_else():
    window, field = plain("one two", 7, multiline=True)
    key(window, "backspace", shift=True)  # Shift alone is a plain Backspace
    assert field.get("text") == "one tw"
    key(window, "backspace", ctrl=True)
    assert field.get("text") == "one "
    # The modifier does not stay held for the next simulated key.
    key(window, "backspace")
    assert field.get("text") == "one"
