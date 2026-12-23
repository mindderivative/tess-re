//! A right-to-left node puts text with no strong character (digits, punctuation, an empty
//! input) on the right: `parley` takes a paragraph's direction from its first strong
//! character and has no setter, so such text was always left to right. Text with a strong
//! character keeps `parley`'s own result. CPU only: lines come from the accessibility runs
//! and the caret from the input's geometry, no GPU.

use engine_core::{
    Direction, NodeKind, PaintProperties, TextAlign, TextFieldState, TextOptions, TextState, Tree,
};
use engine_render::{TextPlacement, TextRenderer};
use peniko::Color;
use taffy::prelude::Style;

const WIDTH: f32 = 300.0;

fn state(content: &str, align: TextAlign, direction: Direction) -> TextState {
    TextState {
        content: content.to_string(),
        font_family: "Roboto".to_string(),
        font_weight: 400.0,
        font_size: 20.0,
        align,
        line_height: None,
        options: TextOptions {
            direction,
            ..Default::default()
        },
    }
}

fn at() -> TextPlacement {
    TextPlacement {
        x: 0.0,
        y: 0.0,
        max_width: WIDTH,
        color: Color::TRANSPARENT,
        box_height: None,
    }
}

fn node_id() -> engine_core::NodeId {
    Tree::new().insert(
        NodeKind::Container,
        Style::default(),
        PaintProperties::new(Color::WHITE, 0.0, 1.0),
    )
}

/// The left and right edge of the characters of the first line of `content`.
fn line(content: &str, align: TextAlign, direction: Direction) -> (f64, f64) {
    ink(&TextRenderer::new().access_lines(node_id(), &state(content, align, direction), at())[0])
}

fn ink(line: &engine_core::AccessLine) -> (f64, f64) {
    let left = |c: &(f32, f32)| line.x0 + f64::from(c.0);
    let right = |c: &(f32, f32)| line.x0 + f64::from(c.0 + c.1);
    (
        line.chars.iter().map(left).fold(f64::MAX, f64::min),
        line.chars.iter().map(right).fold(f64::MIN, f64::max),
    )
}

const RTL: Direction = Direction::RightToLeft;
const LTR: Direction = Direction::LeftToRight;

#[test]
fn digits_in_an_rtl_node_start_on_the_right_and_end_on_the_left() {
    let (x0, x1) = line("123", TextAlign::Start, RTL);
    assert!((x1 - f64::from(WIDTH)).abs() < 1.0, "start: {x0}..{x1}");
    assert!(x0 > 10.0, "digits keep their width: {x0}..{x1}");
    let (x0, _) = line("123", TextAlign::End, RTL);
    assert!(x0.abs() < 1.0, "end: {x0}");
    // Punctuation alone is neutral too.
    let (_, x1) = line("... 12", TextAlign::Start, RTL);
    assert!((x1 - f64::from(WIDTH)).abs() < 1.0);
}

#[test]
fn digits_in_an_ltr_node_and_centered_digits_do_not_move() {
    let (x0, _) = line("123", TextAlign::Start, LTR);
    assert!(x0.abs() < 1.0, "ltr start: {x0}");
    let (_, x1) = line("123", TextAlign::End, LTR);
    assert!((x1 - f64::from(WIDTH)).abs() < 1.0, "ltr end: {x1}");
    assert_eq!(
        line("123", TextAlign::Center, RTL),
        line("123", TextAlign::Center, LTR)
    );
}

#[test]
fn text_with_a_strong_character_ignores_the_node_direction() {
    for text in [
        "abc",
        "123 abc",
        "\u{645}\u{631}\u{62d}\u{628}\u{627}",
        "12 \u{5e9}\u{5dc}\u{5d5}\u{5dd}",
    ] {
        for align in [TextAlign::Start, TextAlign::Center, TextAlign::End] {
            assert_eq!(
                line(text, align, RTL),
                line(text, align, LTR),
                "{text:?} {align:?}"
            );
        }
    }
    // Latin first in an rtl node is left to right, at the left, as before.
    assert!(line("abc", TextAlign::Start, RTL).0.abs() < 1.0);
    // Arabic first is right to left: `start` is the right.
    assert!(
        (line("\u{645}\u{631}\u{62d}\u{628}\u{627}", TextAlign::Start, RTL).1 - f64::from(WIDTH))
            .abs()
            < 1.0
    );
}

#[test]
fn toggling_direction_on_one_node_reshapes_it() {
    let mut renderer = TextRenderer::new();
    let id = node_id();
    let first = ink(&renderer.access_lines(id, &state("123", TextAlign::Start, LTR), at())[0]).0;
    let rtl = ink(&renderer.access_lines(id, &state("123", TextAlign::Start, RTL), at())[0]).0;
    let back = ink(&renderer.access_lines(id, &state("123", TextAlign::Start, LTR), at())[0]).0;
    assert!(first.abs() < 1.0 && back.abs() < 1.0, "{first} {back}");
    assert!(rtl > 100.0, "{rtl}");
}

fn field(content: &str, direction: Direction) -> TextFieldState {
    let mut state = TextFieldState::new(content, "Roboto", 400.0, 16.0);
    state.bar.direction = direction;
    state
}

#[test]
fn an_empty_input_in_an_rtl_node_has_its_caret_at_the_right_edge() {
    let mut renderer = TextRenderer::new();
    let rtl = renderer.field_caret_rect(&field("", RTL), at());
    assert!(
        rtl.x1 <= f64::from(WIDTH) + 0.01 && rtl.x1 > f64::from(WIDTH) - 1.0,
        "{rtl:?}"
    );
    let ltr = renderer.field_caret_rect(&field("", LTR), at());
    assert!(ltr.x0.abs() < 0.01, "{ltr:?}");
}

#[test]
fn typing_a_latin_letter_in_an_rtl_input_goes_back_to_the_left() {
    let mut renderer = TextRenderer::new();
    let typed = renderer.field_caret_rect(&field("a", RTL), at());
    let plain = renderer.field_caret_rect(&field("a", LTR), at());
    assert_eq!(typed, plain);
    // Digits stay neutral: the whole line, and its caret, sit on the right.
    let digits = renderer.field_caret_rect(&field("123", RTL), at());
    assert!(digits.x0 > f64::from(WIDTH) - 10.0, "{digits:?}");
    // Hit testing follows the shift: a click at the right edge lands after the digits.
    let state = field("123", RTL);
    let hit = renderer.hit_test_position(
        &state,
        at(),
        peniko::kurbo::Point::new(WIDTH as f64 - 1.0, 8.0),
    );
    assert_eq!(hit, 3);
}

// A right-to-left text input starts its text at its start edge, strong characters or not.

/// An input that does not wrap (a single line with `overflow`): its line is laid out whole, so
/// `parley` aligns it to its own width, which used to leave it at the left edge of the box.
fn scroll_field(content: &str, direction: Direction) -> TextFieldState {
    let mut state = field(content, direction);
    state.overflow = Some(engine_core::FieldOverflow::Scroll);
    state
}

const ARABIC: &str = "\u{645}\u{631}\u{62d}\u{628}\u{627}";
const HEBREW: &str = "\u{5e9}\u{5dc}\u{5d5}\u{5dd}";

#[test]
fn rtl_text_in_an_input_that_does_not_wrap_starts_at_the_right_edge() {
    let mut renderer = TextRenderer::new();
    let edge = f64::from(WIDTH);
    for text in [ARABIC, HEBREW] {
        let mut state = scroll_field(text, RTL);
        // The logical start of the text is its right end.
        state.cursor = 0;
        let start = renderer.field_caret_rect(&state, at());
        assert!(
            start.x1 > edge - 3.0 && start.x0 < edge + 2.0,
            "{text}: the caret at the start sits at the right edge: {start:?}"
        );
        state.cursor = text.len();
        let end = renderer.field_caret_rect(&state, at());
        assert!(
            end.x0 > edge - 120.0 && end.x0 < edge - 20.0,
            "{text}: the end is the left end of the text, not the box: {end:?}"
        );
        // Hit testing follows: a click at the right edge lands at the start.
        let hit =
            renderer.hit_test_position(&state, at(), peniko::kurbo::Point::new(edge - 1.0, 8.0));
        assert_eq!(hit, 0, "{text}");
    }
}

#[test]
fn the_same_text_in_a_left_to_right_node_starts_at_the_right_edge_too() {
    // The first strong character decides the paragraph, not the node.
    let mut renderer = TextRenderer::new();
    let mut state = scroll_field(ARABIC, LTR);
    state.cursor = 0;
    let start = renderer.field_caret_rect(&state, at());
    assert!(start.x1 > f64::from(WIDTH) - 3.0, "{start:?}");
}

#[test]
fn an_input_that_wraps_is_not_moved_twice() {
    // It breaks at the box width and `parley` aligns an RTL line to it, so it was right already.
    let mut renderer = TextRenderer::new();
    let mut state = field(ARABIC, RTL);
    state.cursor = 0;
    let start = renderer.field_caret_rect(&state, at());
    assert!(
        start.x1 > f64::from(WIDTH) - 3.0 && start.x0 < f64::from(WIDTH) + 2.0,
        "{start:?}"
    );
}

#[test]
fn latin_text_and_left_to_right_inputs_stay_at_the_left() {
    let mut renderer = TextRenderer::new();
    for direction in [RTL, LTR] {
        let mut state = scroll_field("abc", direction);
        state.cursor = 0;
        let start = renderer.field_caret_rect(&state, at());
        assert!(start.x0.abs() < 0.5, "{direction:?}: {start:?}");
    }
}

#[test]
fn an_input_whose_text_fills_the_box_is_not_moved() {
    let mut renderer = TextRenderer::new();
    let long = ARABIC.repeat(40);
    let mut state = scroll_field(&long, RTL);
    state.cursor = 0;
    let lines = renderer
        .field_access_lines(node_id(), &state, at())
        .expect("lines");
    let (left, _) = ink(&lines[0]);
    assert!(
        left <= 0.5,
        "wider than the box: starts at its left edge, {left}"
    );
}

/// D (measurement): the offset of the ink's right edge from the edge it should start at, for
/// right-to-left text with a number between words, in a text node and in an input that does not
/// wrap. tess-ui sees such text start about 4 dp left of the edge. Every variant must be flush;
/// when one is not, the failure message is the table of offsets, which names the cause.
#[test]
fn a_number_between_right_to_left_words_starts_at_the_edge() {
    let mut renderer = TextRenderer::new();
    let samples: Vec<(&str, String)> = vec![
        ("arabic words", format!("{ARABIC} {ARABIC}")),
        ("arabic number between", format!("{ARABIC} 12 {ARABIC}")),
        ("arabic number at end", format!("{ARABIC} {ARABIC} 12")),
        ("arabic number first", format!("12 {ARABIC} {ARABIC}")),
        ("arabic trailing space", format!("{ARABIC} {ARABIC} ")),
        ("hebrew words", format!("{HEBREW} {HEBREW}")),
        ("hebrew number between", format!("{HEBREW} 12 {HEBREW}")),
        ("hebrew number at end", format!("{HEBREW} {HEBREW} 12")),
    ];
    let mut table = String::new();
    let mut worst = 0.0_f64;
    for (name, text) in &samples {
        // A text node: ink right edge against the box edge.
        let node = {
            let lines = renderer.access_lines(node_id(), &state(text, TextAlign::Start, RTL), at());
            f64::from(WIDTH) - ink(&lines[0]).1
        };
        // An input that does not wrap: against the edge less the room kept for the caret bar.
        let input = {
            let state = scroll_field(text, RTL);
            let room = f64::from(state.caret_width.max(0.0));
            let lines = renderer
                .field_access_lines(node_id(), &state, at())
                .expect("lines");
            f64::from(WIDTH) - room - ink(&lines[0]).1
        };
        table.push_str(&format!(
            "\n  {name:<24} text node {node:>7.3}  input {input:>7.3}"
        ));
        worst = worst.max(node.abs()).max(input.abs());
    }
    assert!(
        worst < 0.05,
        "the ink's right edge is not at the edge it should start at (dp short of it):{table}"
    );
}

// `text_direction`: the paragraph direction of a text node or input is chosen, not only read from
// its first strong character.

use engine_core::TextDirection;

fn with_base(
    content: &str,
    direction: Direction,
    base: TextDirection,
    align: TextAlign,
) -> (f64, f64) {
    let mut state = state(content, align, direction);
    state.options.base_direction = base;
    ink(&TextRenderer::new().access_lines(node_id(), &state, at())[0])
}

const NODE: TextDirection = TextDirection::Node;
const AUTO: TextDirection = TextDirection::Auto;

#[test]
fn a_number_with_a_unit_follows_the_node_direction_with_node() {
    let edge = f64::from(WIDTH);
    // Auto: the Latin letters decide, so it starts at the left even in a right-to-left node.
    let (left, _) = with_base("12 ms", RTL, AUTO, TextAlign::Start);
    assert!(left.abs() < 1.0, "{left}");
    // Node: it starts at the right edge, and `End` is the left one.
    let (_, right) = with_base("12 ms", RTL, NODE, TextAlign::Start);
    assert!((right - edge).abs() < 1.0, "{right}");
    let (left, _) = with_base("12 ms", RTL, NODE, TextAlign::End);
    assert!(left.abs() < 1.0, "{left}");
    // A left-to-right node is unchanged.
    let (left, _) = with_base("12 ms", LTR, NODE, TextAlign::Start);
    assert!(left.abs() < 1.0, "{left}");
}

#[test]
fn right_to_left_text_in_a_left_to_right_node_follows_it_with_node() {
    let edge = f64::from(WIDTH);
    let (_, right) = with_base(ARABIC, LTR, AUTO, TextAlign::Start);
    assert!(
        (right - edge).abs() < 1.0,
        "auto: the text decides: {right}"
    );
    let (left, _) = with_base(ARABIC, LTR, NODE, TextAlign::Start);
    assert!(left.abs() < 1.0, "node: the node decides: {left}");
    let (_, right) = with_base(ARABIC, LTR, NODE, TextAlign::End);
    assert!((right - edge).abs() < 1.0, "{right}");
}

#[test]
fn a_fixed_direction_ignores_both_the_node_and_the_text() {
    let edge = f64::from(WIDTH);
    let rtl = TextDirection::Fixed(RTL);
    let ltr = TextDirection::Fixed(LTR);
    let (_, right) = with_base("abc", LTR, rtl, TextAlign::Start);
    assert!((right - edge).abs() < 1.0, "{right}");
    let (left, _) = with_base(ARABIC, RTL, ltr, TextAlign::Start);
    assert!(left.abs() < 1.0, "{left}");
    // Center never moves.
    let (a, b) = with_base("abc", LTR, rtl, TextAlign::Center);
    let (c, d) = with_base("abc", LTR, ltr, TextAlign::Center);
    assert!((a - c).abs() < 0.01 && (b - d).abs() < 0.01);
}

#[test]
fn auto_is_what_text_always_did() {
    // Neutral text takes the node's direction; strong text its own.
    let edge = f64::from(WIDTH);
    let (_, right) = with_base("123", RTL, AUTO, TextAlign::Start);
    assert!((right - edge).abs() < 1.0);
    let (left, _) = with_base("123", LTR, AUTO, TextAlign::Start);
    assert!(left.abs() < 1.0);
}

#[test]
fn an_input_starts_where_its_paragraph_direction_says() {
    let mut renderer = TextRenderer::new();
    let edge = f64::from(WIDTH);
    // Latin in a right-to-left node: left with auto, at the right edge with node.
    let mut auto = scroll_field("abc", RTL);
    auto.cursor = 3;
    let mut node = scroll_field("abc", RTL);
    node.base_direction = NODE;
    node.cursor = 3;
    let end_auto = renderer.field_caret_rect(&auto, at());
    let end_node = renderer.field_caret_rect(&node, at());
    assert!(end_auto.x1 < 60.0, "{end_auto:?}");
    assert!(end_node.x1 > edge - 3.0, "{end_node:?}");
    // Arabic in a left-to-right node with a fixed left-to-right paragraph: not moved.
    let mut fixed = scroll_field(ARABIC, LTR);
    fixed.base_direction = TextDirection::Fixed(LTR);
    fixed.cursor = 0;
    assert!(renderer.field_caret_rect(&fixed, at()).x0 < 80.0);
}
