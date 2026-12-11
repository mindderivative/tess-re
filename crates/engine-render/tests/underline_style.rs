//! 0.6.18: `underline_style` and `underline_color` on a text node's spans, rendered.

mod support;

use engine_core::{
    NodeKind, PaintProperties, TextAlign, TextOptions, TextSpan, TextState, Tree, UnderlineStyle,
};
use engine_render::{Snapshot, snapshot};
use peniko::Color;
use taffy::prelude::{AvailableSpace, Size, Style, length};

const W: u32 = 300;
const H: u32 = 50;
const BASE: Color = Color::from_rgba8(255, 255, 255, 255);

fn render(content: &str, spans: Vec<TextSpan>) -> Snapshot {
    let (device, queue) = pollster::block_on(support::device("underline style"));
    let mut tree = Tree::new();
    let root = tree.insert(
        NodeKind::Text(TextState {
            content: content.to_string(),
            font_family: "Roboto".to_string(),
            font_weight: 400.0,
            font_size: 28.0,
            align: TextAlign::Start,
            line_height: None,
            options: TextOptions {
                spans,
                ..Default::default()
            },
        }),
        Style {
            size: Size {
                width: length(W as f32),
                height: length(H as f32),
            },
            ..Default::default()
        },
        PaintProperties::new(BASE, 0.0, 1.0),
    );
    tree.compute_layout(
        root,
        Size {
            width: AvailableSpace::Definite(W as f32),
            height: AvailableSpace::Definite(H as f32),
        },
    );
    snapshot(&device, &queue, &tree, root, W, H, 1.0, 0.0).unwrap()
}

fn underlined(style: UnderlineStyle, color: Option<Color>) -> Vec<TextSpan> {
    vec![TextSpan {
        start: 0,
        end: 5,
        underline: true,
        underline_style: style,
        underline_color: color,
        ..Default::default()
    }]
}

fn px(s: &Snapshot, x: u32, y: u32) -> [u8; 4] {
    let i = ((y * s.width + x) * 4) as usize;
    [s.rgba[i], s.rgba[i + 1], s.rgba[i + 2], s.rgba[i + 3]]
}

/// The pixels that differ between two renders: `(x, y)`.
fn diff(a: &Snapshot, b: &Snapshot) -> Vec<(u32, u32)> {
    let mut out = Vec::new();
    for y in 0..a.height {
        for x in 0..a.width {
            if px(a, x, y) != px(b, x, y) {
                out.push((x, y));
            }
        }
    }
    out
}

/// The columns and rows of `s` with ink (alpha above `min`), as `(x, y)`.
fn ink(s: &Snapshot, min: u8) -> Vec<(u32, u32)> {
    let mut out = Vec::new();
    for y in 0..s.height {
        for x in 0..s.width {
            if px(s, x, y)[3] > min {
                out.push((x, y));
            }
        }
    }
    out
}

#[test]
fn a_wavy_underline_is_ink_below_the_baseline_inside_its_span_only() {
    let plain = render("Hello world", vec![]);
    let wavy = render("Hello world", underlined(UnderlineStyle::Wavy, None));
    let solid = render("Hello world", underlined(UnderlineStyle::Solid, None));
    let hello = render("Hello", vec![]);
    // Where "Hello" ends and its glyphs' lowest ink row (no descenders in it): the text is drawn
    // on a transparent target, so ink is alpha, not color.
    let glyphs = ink(&hello, 128);
    let right = glyphs.iter().map(|p| p.0).max().unwrap();
    let bottom = glyphs.iter().map(|p| p.1).max().unwrap();
    assert!(
        right < W - 20 && bottom < H - 1,
        "measured the glyphs: {right} {bottom}"
    );
    assert!(!diff(&plain, &wavy).is_empty(), "the wave paints");
    // The same spans with a solid style differ from the wave only in the underline, so what
    // changes between the two is the wave (and the rule it replaces).
    let changed = diff(&solid, &wavy);
    assert!(!changed.is_empty());
    for (x, y) in &changed {
        assert!(*x <= right + 3, "no wave past the span: x {x} > {right}");
        assert!(
            *y + 2 >= bottom,
            "the wave is below the baseline: y {y} < {bottom}"
        );
    }
    // It reaches most of the span, and is taller than the rule.
    let (min_x, max_x) = changed
        .iter()
        .fold((u32::MAX, 0), |(lo, hi), (x, _)| (lo.min(*x), hi.max(*x)));
    assert!(
        max_x - min_x + 10 >= right,
        "spans the word: {min_x}..{max_x}"
    );
    let rows = |s: &Snapshot| {
        let mut ys: Vec<u32> = ink(s, 16)
            .into_iter()
            .filter(|(x, y)| *x <= right + 3 && *y + 2 >= bottom)
            .map(|p| p.1)
            .collect();
        ys.sort_unstable();
        ys.dedup();
        ys.len()
    };
    assert!(rows(&wavy) > rows(&solid), "a wave is taller than a rule");
}

#[test]
fn solid_with_the_new_keys_unset_is_the_old_underline_and_a_color_recolors_it() {
    let old = render(
        "Hello world",
        vec![TextSpan {
            end: 5,
            underline: true,
            ..Default::default()
        }],
    );
    let explicit = render("Hello world", underlined(UnderlineStyle::Solid, None));
    assert_eq!(old.rgba, explicit.rgba);
    let red = Color::from_rgba8(255, 0, 0, 255);
    let recolored = render("Hello world", underlined(UnderlineStyle::Solid, Some(red)));
    let plain = render("Hello world", vec![]);
    let added = diff(&plain, &recolored);
    assert!(added.iter().any(|(x, y)| {
        let p = px(&recolored, *x, *y);
        p[0] > 200 && p[1] < 60 && p[2] < 60
    }));
    // Dotted, dashed and double paint too, and differ from each other.
    let shots: Vec<_> = [
        UnderlineStyle::Dotted,
        UnderlineStyle::Dashed,
        UnderlineStyle::Double,
    ]
    .into_iter()
    .map(|s| render("Hello world", underlined(s, None)).rgba)
    .collect();
    assert!(shots[0] != shots[1] && shots[1] != shots[2] && shots[0] != shots[2]);
    assert!(shots.iter().all(|s| *s != plain.rgba));
}

#[test]
fn adjacent_wavy_and_solid_spans_draw_different_patterns_in_each_half() {
    let spans = |first, second| {
        vec![
            TextSpan {
                start: 0,
                end: 5,
                underline: true,
                underline_style: first,
                ..Default::default()
            },
            TextSpan {
                start: 5,
                end: 11,
                underline: true,
                underline_style: second,
                ..Default::default()
            },
        ]
    };
    let plain = render("Hello world", vec![]);
    let mixed = render(
        "Hello world",
        spans(UnderlineStyle::Wavy, UnderlineStyle::Solid),
    );
    let wavy = render(
        "Hello world",
        spans(UnderlineStyle::Wavy, UnderlineStyle::Wavy),
    );
    let solid = render(
        "Hello world",
        spans(UnderlineStyle::Solid, UnderlineStyle::Solid),
    );
    // Left of the boundary (the "Hello" advance is well under 80 px at 28 px) it is the wave,
    // right of it the rule.
    let half = |a: &Snapshot, b: &Snapshot, left: bool| {
        diff(a, b)
            .iter()
            .filter(|(x, _)| (*x < 70) == left && (*x < 60 || *x > 85))
            .count()
    };
    assert_eq!(half(&mixed, &wavy, true), 0, "left half is the wave");
    assert_eq!(half(&mixed, &solid, false), 0, "right half is the rule");
    assert!(half(&mixed, &solid, true) > 0, "left half is not a rule");
    assert!(half(&mixed, &wavy, false) > 0, "right half is not a wave");
    assert!(!diff(&plain, &mixed).is_empty());
}
