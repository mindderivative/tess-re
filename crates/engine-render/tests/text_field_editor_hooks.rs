//! The code-editor hooks of a text input: `style_spans`, `current_line_fill`, `line_fills`,
//! `fold_marker` and `fold_marker_color`, and the line metrics (`field_line_rect`,
//! `field_visible_lines`) a gutter is built from. Pixel tests render a 100x100 box and diff it
//! against the same input without the hook; metric tests ask the renderer's own queries (no GPU),
//! which paint and input share.

#![allow(clippy::single_range_in_vec_init)] // a fold is one `Range`, as the field stores it

use engine_core::{FieldSpan, NodeId, NodeKind, PaintProperties, TextFieldState, Tree};
use engine_render::{TextPlacement, TextRenderer};
use peniko::Color;
use taffy::prelude::Style;

mod support;
use support::{Frame, layout, placed, rgba, scene};

const FILL: Color = Color::from_rgba8(0xEE, 0xEE, 0xEE, 0xFF);
const INK: Color = Color::from_rgba8(0x1C, 0x1B, 0x1F, 0xFF);
const RED: Color = Color::from_rgba8(0xFF, 0x00, 0x00, 0xFF);
const GREEN: Color = Color::from_rgba8(0x00, 0xFF, 0x00, 0xFF);
const BLUE: Color = Color::from_rgba8(0x00, 0x00, 0xFF, 0xFF);

fn input(content: &str) -> TextFieldState {
    let mut state = TextFieldState::new(content, "Roboto", 400.0, 16.0);
    state.multiline = true;
    state.cursor = 0;
    state
}

/// The tree of one 100x100 input filling the scene, focused or not.
fn build(state: TextFieldState, focused: bool) -> (Tree, NodeId, NodeId) {
    let (mut tree, root) = scene();
    let field = tree.insert(
        NodeKind::TextField(Box::new(state)),
        placed(0.0, 0.0, 100.0, 100.0),
        PaintProperties::new(FILL, 0.0, 1.0),
    );
    tree.add_child(root, field);
    if focused {
        tree.set_focus_to(field);
    }
    layout(&mut tree, root);
    (tree, root, field)
}

async fn frame(state: TextFieldState, focused: bool) -> Frame {
    let (tree, root, _) = build(state, focused);
    Frame::of(&tree, root).await
}

fn placement() -> TextPlacement {
    TextPlacement {
        x: 0.0,
        y: 0.0,
        max_width: 100.0,
        color: INK,
        box_height: Some(100.0),
    }
}

fn differs(a: &Frame, b: &Frame, x0: u32, y0: u32, x1: u32, y1: u32) -> bool {
    (y0..y1).any(|y| (x0..x1).any(|x| a.at(x, y) != b.at(x, y)))
}

/// The x where the text of `state` between bytes `0..end` stops.
fn x_after(state: &TextFieldState, end: usize) -> f64 {
    TextRenderer::new()
        .field_range_rects(state, placement(), 0, end)
        .last()
        .expect("a rectangle for a non-empty range")
        .x1
}

fn span(range: std::ops::Range<usize>) -> FieldSpan {
    FieldSpan {
        range,
        ..FieldSpan::default()
    }
}

#[test]
fn a_bold_range_changes_pixels_where_it_is_and_nowhere_before_it() {
    pollster::block_on(async {
        let plain = input("hello world");
        let mut bold = input("hello world");
        bold.edit_hooks(|h| {
            h.style_spans = vec![FieldSpan {
                weight: Some(900.0),
                ..span(6..11)
            }]
        });
        let x = x_after(&plain, 6) as u32;
        let (a, b) = (frame(plain, false).await, frame(bold, false).await);
        assert!(
            !differs(&a, &b, 0, 0, x - 1, 100),
            "nothing before the styled range may change"
        );
        assert!(differs(&a, &b, x, 0, 100, 100), "the styled range must");
        assert!(
            !differs(&a, &b, 0, 40, 100, 100),
            "nor anything below the line the range is on"
        );
    });
}

#[test]
fn an_italic_range_is_slanted_and_only_where_it_is() {
    pollster::block_on(async {
        let plain = input("hello world");
        let mut italic = input("hello world");
        italic.edit_hooks(|h| {
            h.style_spans = vec![FieldSpan {
                italic: Some(true),
                ..span(6..11)
            }]
        });
        let x = x_after(&plain, 6) as u32;
        let (a, b) = (frame(plain, false).await, frame(italic, false).await);
        assert!(!differs(&a, &b, 0, 0, x - 1, 100));
        assert!(differs(&a, &b, x, 0, 100, 100));
    });
}

#[test]
fn a_colored_range_is_painted_in_its_color_and_wins_over_a_syntax_span() {
    pollster::block_on(async {
        let plain = input("hello world");
        let mut styled = input("hello world");
        // The syntax span colors all of it blue; the style span colors "world" red over it.
        styled.syntax_spans = vec![(0..11, BLUE)];
        styled.edit_hooks(|h| {
            h.style_spans = vec![FieldSpan {
                color: Some(RED),
                ..span(6..11)
            }]
        });
        let x = x_after(&plain, 6) as u32;
        let f = frame(styled, false).await;
        let strong = |p: [u8; 4], r: bool| {
            if r {
                p[0] > 150 && p[1] < 90 && p[2] < 90
            } else {
                p[2] > 150 && p[0] < 90 && p[1] < 90
            }
        };
        assert!(f.any_in(x, 0, 100, 40, |p| strong(p, true)), "red after x");
        assert!(
            !f.any_in(x, 0, 100, 40, |p| strong(p, false)),
            "no blue there"
        );
        assert!(
            f.any_in(0, 0, x - 1, 40, |p| strong(p, false)),
            "blue before x"
        );
        assert!(
            !f.any_in(0, 0, x - 1, 40, |p| strong(p, true)),
            "no red before x"
        );
    });
}

#[test]
fn an_underlined_range_draws_a_rule_under_only_itself() {
    pollster::block_on(async {
        let plain = input("hello world");
        let mut underlined = input("hello world");
        underlined.edit_hooks(|h| {
            h.style_spans = vec![FieldSpan {
                underline: true,
                ..span(6..11)
            }]
        });
        let x = x_after(&plain, 6) as u32;
        let (a, b) = (frame(plain, false).await, frame(underlined, false).await);
        assert!(!differs(&a, &b, 0, 0, x - 1, 100));
        assert!(differs(&a, &b, x, 0, 100, 100));
    });
}

#[test]
fn a_bold_range_widens_the_text_so_the_caret_and_hit_test_follow_it() {
    let mut renderer = TextRenderer::new();
    let plain = input("iiii WWWW");
    let mut bold = input("iiii WWWW");
    bold.edit_hooks(|h| {
        h.style_spans = vec![FieldSpan {
            weight: Some(900.0),
            ..span(5..9)
        }]
    });
    let (mut a, mut b) = (plain, bold);
    a.cursor = 9;
    b.cursor = 9;
    let caret_plain = renderer.field_caret_rect(&a, placement());
    let caret_bold = renderer.field_caret_rect(&b, placement());
    assert!(
        (caret_bold.x0 - caret_plain.x0).abs() > 0.1,
        "the caret after bold text is not where it is after plain text: {} vs {}",
        caret_bold.x0,
        caret_plain.x0
    );
    // A click at the end of the bold text lands at the end of the content, and one in the middle
    // of the bold range lands in it: the hit-test is shaped like the paint.
    let end = renderer.hit_test_position(&b, placement(), peniko::kurbo::Point::new(99.0, 8.0));
    assert_eq!(end, 9);
    let middle_x = x_after(&b, 7) - 1.0;
    let middle =
        renderer.hit_test_position(&b, placement(), peniko::kurbo::Point::new(middle_x, 8.0));
    assert!((6..=7).contains(&middle), "{middle}");
}

#[test]
fn a_range_outside_the_text_or_inside_a_character_is_skipped() {
    pollster::block_on(async {
        let plain = input("h\u{e9}llo");
        let mut bad = input("h\u{e9}llo");
        bad.edit_hooks(|h| {
            h.style_spans = vec![
                FieldSpan {
                    weight: Some(900.0),
                    ..span(2..3) // inside the two bytes of "\u{e9}"
                },
                FieldSpan {
                    weight: Some(900.0),
                    ..span(3..40) // past the end
                },
                FieldSpan {
                    weight: Some(900.0),
                    ..span(4..4) // empty
                },
            ]
        });
        let (a, b) = (frame(plain, false).await, frame(bad, false).await);
        assert!(!differs(&a, &b, 0, 0, 100, 100));
    });
}

#[test]
fn style_spans_follow_the_text_through_a_fold_and_visible_whitespace() {
    pollster::block_on(async {
        let mut plain = input("a bcd efgh");
        plain.show_whitespace = true;
        plain.folded_ranges = vec![2..5]; // "bcd"
        let mut styled = input("a bcd efgh");
        styled.show_whitespace = true;
        styled.folded_ranges = vec![2..5];
        styled.edit_hooks(|h| {
            h.style_spans = vec![FieldSpan {
                color: Some(RED),
                ..span(6..10)
            }]
        });
        // Where "efgh" is in the shaped text: after "a", the middle dot, the marker, the dot.
        let x = TextRenderer::new()
            .field_range_rects(&plain, placement(), 5, 6)
            .last()
            .unwrap()
            .x1 as u32;
        let (a, b) = (frame(plain, false).await, frame(styled, false).await);
        assert!(!differs(&a, &b, 0, 0, x - 1, 100));
        assert!(b.any_in(x, 0, 100, 40, |p| p[0] > 150 && p[1] < 90 && p[2] < 90));
    });
}

#[test]
fn defaults_paint_as_before_and_the_caret_line_fill_needs_the_focus() {
    pollster::block_on(async {
        let plain = frame(input("a\nbb\nccc"), false).await;
        let mut cleared = input("a\nbb\nccc");
        cleared.edit_hooks(|h| {
            h.current_line_fill = Some(GREEN);
            h.line_fills = vec![(1, RED)];
        });
        cleared.edit_hooks(|h| *h = Default::default());
        assert!(cleared.editor.is_none(), "all defaults is no hooks at all");
        assert!(!differs(
            &plain,
            &frame(cleared, false).await,
            0,
            0,
            100,
            100
        ));

        let mut fill = input("a\nbb\nccc");
        fill.edit_hooks(|h| h.current_line_fill = Some(GREEN));
        assert!(
            !differs(&plain, &frame(fill, false).await, 0, 0, 100, 100),
            "an unfocused input paints no current-line fill"
        );
    });
}

#[test]
fn the_current_line_fill_covers_exactly_the_caret_line_full_width() {
    pollster::block_on(async {
        let mut state = input("a\nbb\nccc");
        state.cursor = 3; // in "bb"
        state.edit_hooks(|h| h.current_line_fill = Some(GREEN));
        let (tree, root, field) = build(state, true);
        let NodeKind::TextField(state) = &tree.get(field).unwrap().kind else {
            unreachable!()
        };
        let mut renderer = TextRenderer::new();
        let (y, h) = renderer
            .field_line_rect(field, state, placement(), 1)
            .expect("line 1 is shown");
        let f = Frame::of(&tree, root).await;
        let (top, bottom) = (y.round() as u32, (y + h).round() as u32);
        for x in [0, 50, 99] {
            assert_eq!(
                f.at(x, top + 1)[..3],
                rgba(GREEN)[..3],
                "x={x} inside the block"
            );
            assert_eq!(
                f.at(x, bottom - 1)[..3],
                rgba(GREEN)[..3],
                "x={x} at its bottom"
            );
        }
        // The lines above and below are not filled, and the rest of the box is as it was.
        assert_eq!(f.at(95, top - 2), rgba(FILL));
        assert_eq!(f.at(95, bottom + 2), rgba(FILL));
        assert_eq!(f.at(95, 90), rgba(FILL));
    });
}

#[test]
fn the_current_line_fill_covers_every_row_of_a_wrapped_line() {
    pollster::block_on(async {
        let mut state = input("aaaa aaaa aaaa aaaa aaaa\nz");
        state.wrap = Some(true);
        state.cursor = 2; // in the first logical line
        state.edit_hooks(|h| h.current_line_fill = Some(GREEN));
        let (tree, root, field) = build(state, true);
        let NodeKind::TextField(state) = &tree.get(field).unwrap().kind else {
            unreachable!()
        };
        let mut renderer = TextRenderer::new();
        let (y0, h0) = renderer
            .field_line_rect(field, state, placement(), 0)
            .unwrap();
        let (y1, h1) = renderer
            .field_line_rect(field, state, placement(), 1)
            .unwrap();
        assert!(
            h0 > h1 * 1.8,
            "a wrapped line's block is several rows: {h0} vs {h1}"
        );
        assert!((y0 + h0 - y1).abs() < 0.01, "the blocks tile");
        let f = Frame::of(&tree, root).await;
        for y in [y0 + 1.0, y0 + h0 / 2.0, y0 + h0 - 1.0] {
            assert_eq!(f.at(96, y as u32)[..3], rgba(GREEN)[..3], "y={y}");
        }
        assert_eq!(
            f.at(96, (y1 + h1 / 2.0) as u32),
            rgba(FILL),
            "the next line is not filled"
        );
    });
}

#[test]
fn line_fills_paint_each_named_line_focused_or_not_and_skip_the_rest() {
    pollster::block_on(async {
        let mut state = input("a\nbb\nccc\ndddd");
        state.edit_hooks(|h| h.line_fills = vec![(0, RED), (2, BLUE), (99, GREEN)]);
        let (tree, root, field) = build(state, false);
        let NodeKind::TextField(state) = &tree.get(field).unwrap().kind else {
            unreachable!()
        };
        let mut renderer = TextRenderer::new();
        let mid = |renderer: &mut TextRenderer, line| {
            let (y, h) = renderer
                .field_line_rect(field, state, placement(), line)
                .unwrap();
            (y + h / 2.0) as u32
        };
        let f = Frame::of(&tree, root).await;
        assert_eq!(f.at(95, mid(&mut renderer, 0))[..3], rgba(RED)[..3]);
        assert_eq!(f.at(95, mid(&mut renderer, 1)), rgba(FILL));
        assert_eq!(f.at(95, mid(&mut renderer, 2))[..3], rgba(BLUE)[..3]);
        assert_eq!(f.at(95, mid(&mut renderer, 3)), rgba(FILL));
        assert!(
            !f.any_in(0, 0, 100, 100, |p| p[1] > 200 && p[0] < 60 && p[2] < 60),
            "no green"
        );
    });
}

#[test]
fn a_fill_is_clipped_to_the_box_and_follows_the_scroll() {
    pollster::block_on(async {
        let text = (0..30)
            .map(|i| format!("l{i}"))
            .collect::<Vec<_>>()
            .join("\n");
        let mut state = input(&text);
        state.scroll_offset.current = 40.0;
        state.edit_hooks(|h| h.line_fills = vec![(0, RED), (29, BLUE)]);
        let f = frame(state, false).await;
        assert!(
            !f.any_in(0, 0, 100, 100, |p| p[0] > 200 && p[1] < 60 && p[2] < 60),
            "line 0 scrolled out"
        );
        assert!(
            !f.any_in(0, 0, 100, 100, |p| p[2] > 200 && p[0] < 60 && p[1] < 60),
            "line 29 below the box"
        );
    });
}

#[test]
fn a_custom_fold_marker_replaces_the_default_in_paint_caret_and_hit_test() {
    pollster::block_on(async {
        let mut plain = input("hello world");
        plain.folded_ranges = vec![2..9];
        let mut wide = input("hello world");
        wide.folded_ranges = vec![2..9];
        wide.edit_hooks(|h| h.fold_marker = Some("[...]".to_string()));
        let mut renderer = TextRenderer::new();
        let (mut a, mut b) = (plain, wide);
        a.cursor = 9;
        b.cursor = 9;
        let (ca, cb) = (
            renderer.field_caret_rect(&a, placement()),
            renderer.field_caret_rect(&b, placement()),
        );
        assert!(
            cb.x0 > ca.x0 + 10.0,
            "a longer marker pushes the rest right: {} vs {}",
            cb.x0,
            ca.x0
        );
        // A click far right is the end of the content, a click on the marker is the fold's start.
        let far = renderer.hit_test_position(&b, placement(), peniko::kurbo::Point::new(99.0, 8.0));
        assert_eq!(far, 11);
        let on_marker = renderer.hit_test_position(
            &b,
            placement(),
            peniko::kurbo::Point::new(ca.x0 + 1.0, 8.0),
        );
        assert_eq!(on_marker, 2, "inside the marker is the start of the fold");
        let (fa, fb) = (frame(a, false).await, frame(b, false).await);
        assert!(differs(&fa, &fb, 0, 0, 100, 40));
    });
}

#[test]
fn the_fold_marker_color_paints_the_marker_and_nothing_else() {
    pollster::block_on(async {
        let make = |colored: bool| {
            let mut s = input("hello world");
            s.folded_ranges = vec![2..9];
            s.edit_hooks(|h| {
                h.fold_marker = Some("MMM".to_string());
                if colored {
                    h.fold_marker_color = Some(RED);
                }
            });
            s
        };
        let plain = make(false);
        let (x0, x1) = {
            let mut r = TextRenderer::new();
            let mut s = make(false);
            s.cursor = 9;
            let after = r.field_caret_rect(&s, placement()).x0;
            let mut s = make(false);
            s.cursor = 2;
            (r.field_caret_rect(&s, placement()).x0 as u32, after as u32)
        };
        let (a, b) = (frame(plain, false).await, frame(make(true), false).await);
        let red = |p: [u8; 4]| p[0] > 150 && p[1] < 90 && p[2] < 90;
        assert!(b.any_in(x0 + 1, 0, x1, 40, red), "the marker is red");
        assert!(
            !a.any_in(0, 0, 100, 40, red),
            "and is not without the color"
        );
        assert!(
            !differs(&a, &b, 0, 0, x0 - 1, 100),
            "text before the marker is unchanged"
        );
        assert!(!differs(&a, &b, x1 + 2, 0, 100, 100), "and after it");
    });
}

#[test]
fn line_metrics_count_lines_and_place_wrapped_and_trailing_empty_lines() {
    let mut renderer = TextRenderer::new();
    let mut tree = Tree::new();
    let id = tree.insert(
        NodeKind::Rect,
        Style::default(),
        PaintProperties::new(FILL, 0.0, 1.0),
    );

    let state = input("one\ntwo\n");
    assert_eq!(
        state.line_count(),
        3,
        "a text ending in a line feed has a last, empty line"
    );
    let rows: Vec<_> = (0..3)
        .map(|l| {
            renderer
                .field_line_rect(id, &state, placement(), l)
                .expect("shown")
        })
        .collect();
    assert!(rows[1].0 > rows[0].0 && rows[2].0 > rows[1].0, "{rows:?}");
    assert!(
        (rows[2].1 - rows[0].1).abs() <= 2.0,
        "the empty last line is a row tall: {rows:?}"
    );
    assert_eq!(
        renderer.field_line_rect(id, &state, placement(), 3),
        None,
        "no such line"
    );

    let empty = input("");
    assert_eq!(empty.line_count(), 1);
    let (y, h) = renderer
        .field_line_rect(id, &empty, placement(), 0)
        .unwrap();
    assert!(h > 1.0, "an empty input has one line, a row tall: {y} {h}");

    // A wrapped line is the whole block of its rows.
    let mut wrapped = input("aaaa aaaa aaaa aaaa aaaa\nz");
    wrapped.wrap = Some(true);
    let (_, h0) = renderer
        .field_line_rect(id, &wrapped, placement(), 0)
        .unwrap();
    let (_, h1) = renderer
        .field_line_rect(id, &wrapped, placement(), 1)
        .unwrap();
    assert!(h0 > h1 * 1.8, "{h0} vs {h1}");
}

#[test]
fn a_fold_hides_the_lines_it_swallows_and_moves_the_ones_after_it_up() {
    let mut renderer = TextRenderer::new();
    let mut tree = Tree::new();
    let id = tree.insert(
        NodeKind::Rect,
        Style::default(),
        PaintProperties::new(FILL, 0.0, 1.0),
    );
    let text = "l0\nl1\nl2\nl3\nl4";
    let open = input(text);
    let mut folded = input(text);
    // From the line feed after "l1" to the one after "l3": lines 2 and 3 are swallowed.
    folded.folded_ranges = vec![5..11];
    let at = |r: &mut TextRenderer, s: &TextFieldState, line| {
        r.field_line_rect(id, s, placement(), line)
    };
    for line in [0, 1] {
        assert_eq!(
            at(&mut renderer, &open, line),
            at(&mut renderer, &folded, line),
            "line {line}"
        );
    }
    assert_eq!(at(&mut renderer, &folded, 2), None);
    assert_eq!(at(&mut renderer, &folded, 3), None);
    // Line 4 takes the place line 2 had: the same top, and a row as tall (the last block ends
    // at its row's own extent, which is rounded out a pixel past where the next would begin).
    let (moved, was) = (
        at(&mut renderer, &folded, 4).unwrap(),
        at(&mut renderer, &open, 2).unwrap(),
    );
    assert_eq!(moved.0, was.0);
    assert!((moved.1 - was.1).abs() <= 2.0, "{moved:?} vs {was:?}");
    assert_eq!(folded.line_count(), 5, "folds never change the count");
}

#[test]
fn the_visible_lines_follow_the_scroll_and_the_box() {
    let mut renderer = TextRenderer::new();
    let mut tree = Tree::new();
    let id = tree.insert(
        NodeKind::Rect,
        Style::default(),
        PaintProperties::new(FILL, 0.0, 1.0),
    );
    let text = (0..30)
        .map(|i| format!("l{i}"))
        .collect::<Vec<_>>()
        .join("\n");
    let state = input(&text);
    let scrolled = |y: f64| TextPlacement {
        y: -y,
        ..placement()
    };
    // The same answer from the blocks one by one: the first and last line whose block intersects
    // the box.
    let oracle = |renderer: &mut TextRenderer, at: TextPlacement, view: (f64, f64)| {
        let shown: Vec<usize> = (0..state.line_count())
            .filter(|&line| {
                let (y, h) = renderer.field_line_rect(id, &state, at, line).unwrap();
                y + h > view.0 && y < view.1
            })
            .collect();
        (shown[0], *shown.last().unwrap())
    };
    let row = renderer
        .field_line_rect(id, &state, placement(), 5)
        .unwrap()
        .1;
    for scroll in [0.0, row * 10.5, row * 3.0, row * 100.0] {
        let at = scrolled(scroll.min(row * 30.0 - 100.0));
        assert_eq!(
            renderer.field_visible_lines(id, &state, at, (0.0, 100.0)),
            oracle(&mut renderer, at, (0.0, 100.0)),
            "scrolled by {scroll}"
        );
    }
    assert_eq!(
        renderer
            .field_visible_lines(id, &state, placement(), (0.0, 100.0))
            .0,
        0
    );
    let (first, last) =
        renderer.field_visible_lines(id, &state, scrolled(row * 10.5), (0.0, 100.0));
    assert_eq!(first, 10, "half-scrolled line 10 is still visible");
    assert!(last >= 15, "{last}");

    // A box showing a hairline is one line; an empty text is line 0 to 0.
    let (first, last) = renderer.field_visible_lines(id, &state, scrolled(row * 3.0), (0.0, 1.0));
    assert_eq!((first, last), (3, 3));
    let empty = input("");
    assert_eq!(
        renderer.field_visible_lines(id, &empty, placement(), (0.0, 100.0)),
        (0, 0)
    );

    // Lines a fold hides are not visible ones.
    let mut folded = input("l0\nl1\nl2\nl3\nl4");
    folded.folded_ranges = vec![2..11]; // swallows lines 1, 2 and 3
    assert_eq!(
        renderer.field_visible_lines(id, &folded, placement(), (0.0, 100.0)),
        (0, 4)
    );
}

/// Measuring every line of a long text is one shaping and a lookup each (not a search over all the
/// rows per line), and the blocks of a long text are those of a short one.
#[test]
fn the_blocks_of_a_five_thousand_line_text_are_built_in_one_pass() {
    let mut renderer = TextRenderer::new();
    let mut tree = Tree::new();
    let id = tree.insert(
        NodeKind::Rect,
        Style::default(),
        PaintProperties::new(FILL, 0.0, 1.0),
    );
    let text = (0..5000)
        .map(|i| format!("line {i}"))
        .collect::<Vec<_>>()
        .join("\n");
    let mut state = input(&text);
    state.edit_hooks(|h| h.line_fills = (0..5000).map(|l| (l, RED)).collect());
    let start = std::time::Instant::now();
    let rects: Vec<(f64, f64)> = (0..5000)
        .map(|line| {
            renderer
                .field_line_rect(id, &state, placement(), line)
                .expect("every line is shown")
        })
        .collect();
    let fills = renderer.field_line_fills(id, &state, placement(), true);
    let visible = renderer.field_visible_lines(id, &state, placement(), (0.0, 100.0));
    assert!(
        start.elapsed() < std::time::Duration::from_secs(4),
        "took {:?}",
        start.elapsed()
    );
    assert_eq!(fills.len(), 5000);
    assert_eq!(visible.0, 0);
    // The same blocks as a short text of the same lines gives for its first ones.
    let short = input("line 0\nline 1\nline 2");
    for (line, long) in rects.iter().enumerate().take(3) {
        let (y, h) = renderer
            .field_line_rect(id, &short, placement(), line)
            .unwrap();
        assert!((y - long.0).abs() < 0.01, "line {line}");
        assert!((h - long.1).abs() <= 2.0, "line {line}");
    }
    assert!(rects.windows(2).all(|w| w[1].0 > w[0].0), "in order");
}

/// A composition spliced in at the caret is not styled by a range that starts there (the range
/// starts after it), but is by one that spans the caret.
#[test]
fn a_style_range_starting_at_the_caret_does_not_style_the_composition() {
    let mut renderer = TextRenderer::new();
    let make = |range: Option<std::ops::Range<usize>>| {
        let mut s = input("iiii iiii");
        s.cursor = 5;
        s.preedit = Some("WWWW".to_string());
        if let Some(range) = range {
            s.edit_hooks(|h| {
                h.style_spans = vec![FieldSpan {
                    weight: Some(900.0),
                    ..span(range)
                }]
            });
        }
        s
    };
    // The caret is at the end of the composition.
    let plain = renderer.field_caret_rect(&make(None), placement()).x0;
    let from_caret = renderer.field_caret_rect(&make(Some(5..9)), placement()).x0;
    let spanning = renderer.field_caret_rect(&make(Some(0..9)), placement()).x0;
    assert!(
        (from_caret - plain).abs() < 0.01,
        "a range starting at the caret leaves the composition alone: {from_caret} vs {plain}"
    );
    assert!(
        (spanning - plain).abs() > 0.1,
        "a range around the caret styles it: {spanning} vs {plain}"
    );
}

/// An obscured input shows every character, line feeds too, as a bullet: it has no lines to
/// measure or fill.
#[test]
fn an_obscured_input_has_no_line_blocks_and_no_line_fills() {
    let mut renderer = TextRenderer::new();
    let mut tree = Tree::new();
    let id = tree.insert(
        NodeKind::Rect,
        Style::default(),
        PaintProperties::new(FILL, 0.0, 1.0),
    );
    let mut state = input("ab\ncd");
    state.obscured = true;
    state.edit_hooks(|h| {
        h.current_line_fill = Some(GREEN);
        h.line_fills = vec![(1, RED)];
    });
    assert_eq!(state.line_count(), 2);
    for line in 0..2 {
        assert_eq!(
            renderer.field_line_rect(id, &state, placement(), line),
            None
        );
    }
    assert!(
        renderer
            .field_line_fills(id, &state, placement(), true)
            .is_empty()
    );
    assert_eq!(
        renderer.field_visible_lines(id, &state, placement(), (0.0, 100.0)),
        (0, 0)
    );
}

/// The crash of a fold click in the Editor: `syntax_spans` the engine maps through a fold or the
/// whitespace marks, or that the app sent empty, reached `parley` as an empty style run, which
/// asserts and takes the process down. Every case below must shape and paint (a panic fails the
/// test), and a span that survives a fold must still paint.
#[test]
fn syntax_spans_that_collapse_or_are_empty_never_reach_parley_as_empty_runs() {
    type Spans = Vec<(std::ops::Range<usize>, Color)>;
    let text = "Monitor {\n  Name: \"a\"\n  Size: 4\n}\nnext é line";
    let body = text.find('{').unwrap() + 1..text.rfind('}').unwrap();
    let e = text.find('é').unwrap(); // a two-byte character
    let cases: Vec<(Spans, bool, bool)> = vec![
        (vec![(3..3, RED)], false, false), // an empty span
        (vec![(text.len()..text.len() + 9, RED)], false, false), // past the end
        (vec![(text.len() + 2..text.len() + 5, RED)], false, false), // start past the end
        (vec![(e + 1..e + 1, RED), (e + 1..e + 2, RED)], false, false), // inside a character
        (vec![(body.start + 3..body.start + 9, RED)], true, false), // inside a folded body
        (vec![(body.clone(), RED)], true, false), // the whole folded body
        (vec![(0..body.start, RED)], true, false), // ending exactly at the fold start
        (vec![(body.end..text.len(), RED)], true, false), // starting exactly at the fold end
        (vec![(0..text.len(), RED)], true, false), // across the whole fold
        (vec![(body.start + 1..body.start + 4, RED)], true, true), // inside the fold, whitespace marks
        (vec![(5..5, RED), (6..7, RED)], false, true),             // empty, whitespace marks
    ];
    let state_for = |spans: &Spans, fold: bool, whitespace: bool| {
        let mut state = input(text);
        state.syntax_spans = spans.clone();
        state.folded_ranges = if fold { vec![body.clone()] } else { vec![] };
        state.show_whitespace = whitespace;
        state
    };
    pollster::block_on(async {
        for (spans, fold, whitespace) in &cases {
            // Painted focused and not; the geometry query shapes the same text again.
            let _ = frame(state_for(spans, *fold, *whitespace), true).await;
            let _ = frame(state_for(spans, *fold, *whitespace), false).await;
            let state = state_for(spans, *fold, *whitespace);
            let _ = TextRenderer::new().field_range_rects(&state, placement(), 0, text.len());
        }
        // A span outside the fold still paints with the fold on.
        let plain = state_for(&vec![], true, false);
        let colored = state_for(&vec![(0..body.start, RED)], true, false);
        let (a, b) = (frame(plain, false).await, frame(colored, false).await);
        assert!(
            differs(&a, &b, 0, 0, 100, 20),
            "the first line's span still paints"
        );
    });
}
