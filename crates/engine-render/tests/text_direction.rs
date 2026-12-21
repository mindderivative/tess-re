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
