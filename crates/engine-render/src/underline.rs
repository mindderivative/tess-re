//! 0.6.18: the shapes of a non-solid underline (`underline_style`), as pure geometry so the
//! periodicity and bounds are unit-testable without a GPU. The painter fills `Rect`s and `Dot`s
//! and strokes `Wave` polylines in the underline's brush.

use std::ops::Range;

use engine_core::{TextSpan, UnderlineStyle};
use peniko::Color;
use peniko::kurbo::{BezPath, Circle, Point, Rect, Shape};

/// A wave's amplitude, in underline thicknesses.
pub(crate) const WAVE_AMPLITUDE: f64 = 1.5;
/// A wave's period, in underline thicknesses.
pub(crate) const WAVE_PERIOD: f64 = 6.0;
/// Points per period of a wave; the polyline through them is the curve.
const WAVE_STEPS: usize = 8;
/// A dot's pitch (center to center), in thicknesses; its diameter is one.
pub(crate) const DOT_PITCH: f64 = 3.0;
/// A dash and the pitch of dashes, in thicknesses.
pub(crate) const DASH_LEN: f64 = 3.0;
pub(crate) const DASH_PITCH: f64 = 5.0;

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Shape2 {
    Rect(Rect),
    Dot {
        cx: f64,
        cy: f64,
        r: f64,
    },
    /// An open polyline to stroke `thickness` wide.
    Wave(Vec<Point>),
}

/// The shapes of a `style` underline whose rule would be the rect `left..right` by `top..top +
/// thickness` if solid. Every pattern's phase starts at `left`, so it is stable while the text
/// scrolls, and nothing goes past `right`. `Solid` is one rect: the painter keeps its own path
/// for it.
pub(crate) fn shapes(
    style: UnderlineStyle,
    left: f64,
    right: f64,
    top: f64,
    thickness: f64,
) -> Vec<Shape2> {
    let t = thickness;
    // Written with `is_finite` and plain comparisons so NaN and infinity fall into the empty case
    // (clippy rejects the negated partial-order form).
    if !(left.is_finite() && right.is_finite() && t.is_finite()) || right <= left || t <= 0.0 {
        return Vec::new();
    }
    match style {
        UnderlineStyle::Solid => vec![Shape2::Rect(Rect::new(left, top, right, top + t))],
        UnderlineStyle::Double => vec![
            Shape2::Rect(Rect::new(left, top, right, top + t)),
            Shape2::Rect(Rect::new(left, top + 2.0 * t, right, top + 3.0 * t)),
        ],
        UnderlineStyle::Dashed => {
            let mut out = Vec::new();
            let mut x = left;
            while x < right {
                out.push(Shape2::Rect(Rect::new(
                    x,
                    top,
                    (x + DASH_LEN * t).min(right),
                    top + t,
                )));
                x += DASH_PITCH * t;
            }
            out
        }
        UnderlineStyle::Dotted => {
            let mut out = Vec::new();
            let mut cx = left + t / 2.0;
            while cx + t / 2.0 <= right {
                out.push(Shape2::Dot {
                    cx,
                    cy: top + t / 2.0,
                    r: t / 2.0,
                });
                cx += DOT_PITCH * t;
            }
            out
        }
        UnderlineStyle::Wavy => {
            let (amp, period) = (WAVE_AMPLITUDE * t, WAVE_PERIOD * t);
            let step = period / WAVE_STEPS as f64;
            let mid = top + t / 2.0;
            let at = |x: f64| {
                Point::new(
                    x,
                    mid + amp * (std::f64::consts::TAU * (x - left) / period).sin(),
                )
            };
            let mut points = vec![at(left)];
            let mut k = 1usize;
            loop {
                let x = left + step * k as f64;
                if x >= right {
                    points.push(at(right));
                    break;
                }
                points.push(at(x));
                k += 1;
            }
            vec![Shape2::Wave(points)]
        }
    }
}

/// A stretch of one glyph run's underline drawn in one style and color.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Segment {
    pub x0: f64,
    pub x1: f64,
    pub style: UnderlineStyle,
    /// `None`: the decoration's own brush.
    pub color: Option<Color>,
}

/// The segments of a glyph run whose clusters are `clusters` (byte range and advance, in order):
/// each cluster takes the style and color of the last of `spans` that underlines its first byte
/// (the builder's later-wins rule), and neighbors with the same style and color merge. `x` is
/// relative to the run's left edge.
pub(crate) fn segments(clusters: &[(Range<usize>, f64)], spans: &[TextSpan]) -> Vec<Segment> {
    let mut out: Vec<Segment> = Vec::new();
    let mut x = 0.0;
    for (range, advance) in clusters {
        let (style, color) = spans
            .iter()
            .rev()
            .find(|s| s.underline && s.start <= range.start && range.start < s.end)
            .map_or((UnderlineStyle::Solid, None), |s| {
                (s.underline_style, s.underline_color)
            });
        match out.last_mut() {
            Some(last) if last.style == style && last.color == color => last.x1 = x + advance,
            _ => out.push(Segment {
                x0: x,
                x1: x + advance,
                style,
                color,
            }),
        }
        x += advance;
    }
    out
}

/// A dot as a fillable path.
pub(crate) fn dot_path(cx: f64, cy: f64, r: f64) -> BezPath {
    Circle::new((cx, cy), r).to_path(0.1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wave(left: f64, right: f64) -> Vec<Point> {
        match shapes(UnderlineStyle::Wavy, left, right, 10.0, 1.0).remove(0) {
            Shape2::Wave(p) => p,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn wave_stays_within_amplitude_and_run() {
        let p = wave(5.0, 71.3);
        for pt in &p {
            assert!(pt.x >= 5.0 && pt.x <= 71.3);
            // stroked 1 wide around the polyline: [y - amp - t, y + amp + t] around the rule top
            assert!(
                pt.y >= 10.0 - 1.5 - 1.0 && pt.y <= 10.0 + 1.5 + 1.0,
                "{pt:?}"
            );
        }
        assert_eq!(p.first().unwrap().x, 5.0);
        assert_eq!(p.last().unwrap().x, 71.3);
    }

    #[test]
    fn wave_is_periodic_and_anchored_to_the_left_edge() {
        let p = wave(5.0, 71.0);
        // starts on the center line, going the same way every period
        assert!((p[0].y - 10.5).abs() < 1e-9);
        let steps = WAVE_STEPS;
        for i in 0..steps {
            assert!((p[i].y - p[i + steps].y).abs() < 1e-9);
        }
        // the same shape shifted: scrolling changes nothing but the offset
        let q = wave(105.0, 171.0);
        for (a, b) in p.iter().zip(&q) {
            assert!((a.y - b.y).abs() < 1e-9 && (b.x - a.x - 100.0).abs() < 1e-9);
        }
        assert_eq!(wave(5.0, 71.0), wave(5.0, 71.0));
    }

    #[test]
    fn dots_and_dashes_stay_inside() {
        for style in [UnderlineStyle::Dotted, UnderlineStyle::Dashed] {
            let out = shapes(style, 2.0, 40.0, 7.0, 2.0);
            assert!(!out.is_empty());
            for s in out {
                match s {
                    Shape2::Dot { cx, cy, r } => {
                        assert!(cx - r >= 2.0 && cx + r <= 40.0);
                        assert_eq!((r, cy), (1.0, 8.0));
                    }
                    Shape2::Rect(r) => {
                        assert!(r.x0 >= 2.0 && r.x1 <= 40.0);
                        assert_eq!((r.y0, r.y1), (7.0, 9.0));
                    }
                    Shape2::Wave(_) => panic!(),
                }
            }
        }
        // the first dash is a whole one: 3 thicknesses
        let Shape2::Rect(r) = &shapes(UnderlineStyle::Dashed, 2.0, 40.0, 7.0, 2.0)[0] else {
            panic!()
        };
        assert_eq!(r.x1 - r.x0, 6.0);
    }

    fn span(start: usize, end: usize, style: UnderlineStyle, color: Option<Color>) -> TextSpan {
        TextSpan {
            start,
            end,
            underline: true,
            underline_style: style,
            underline_color: color,
            ..TextSpan::default()
        }
    }

    #[test]
    fn adjacent_spans_differing_only_in_style_or_color_are_two_segments() {
        // Four clusters of 10 px, one byte each.
        let clusters: Vec<(Range<usize>, f64)> = (0..4).map(|i| (i..i + 1, 10.0)).collect();
        let red = Some(Color::from_rgba8(255, 0, 0, 255));
        let blue = Some(Color::from_rgba8(0, 0, 255, 255));
        let spans = [
            span(0, 2, UnderlineStyle::Wavy, None),
            span(2, 4, UnderlineStyle::Solid, None),
        ];
        let seg = segments(&clusters, &spans);
        assert_eq!(seg.len(), 2);
        assert_eq!(
            (seg[0].x0, seg[0].x1, seg[0].style),
            (0.0, 20.0, UnderlineStyle::Wavy)
        );
        assert_eq!(
            (seg[1].x0, seg[1].x1, seg[1].style),
            (20.0, 40.0, UnderlineStyle::Solid)
        );
        let spans = [
            span(0, 2, UnderlineStyle::Wavy, red),
            span(2, 4, UnderlineStyle::Wavy, blue),
        ];
        let seg = segments(&clusters, &spans);
        assert_eq!(seg.len(), 2);
        assert_eq!((seg[0].color, seg[1].color), (red, blue));
        // The same style and color on neighbors is one segment; a later span wins.
        let spans = [
            span(0, 4, UnderlineStyle::Dotted, None),
            span(1, 2, UnderlineStyle::Dashed, None),
        ];
        let seg = segments(&clusters, &spans);
        let styles: Vec<_> = seg.iter().map(|s| (s.x0, s.style)).collect();
        assert_eq!(
            styles,
            [
                (0.0, UnderlineStyle::Dotted),
                (10.0, UnderlineStyle::Dashed),
                (20.0, UnderlineStyle::Dotted)
            ]
        );
    }

    #[test]
    fn double_is_two_rules_and_empty_run_is_nothing() {
        assert_eq!(shapes(UnderlineStyle::Double, 0.0, 9.0, 0.0, 1.0).len(), 2);
        assert!(shapes(UnderlineStyle::Wavy, 3.0, 3.0, 0.0, 1.0).is_empty());
        assert_eq!(
            shapes(UnderlineStyle::Solid, 0.0, 9.0, 4.0, 1.0),
            vec![Shape2::Rect(Rect::new(0.0, 4.0, 9.0, 5.0))]
        );
    }
}
