//! Visible-line culling of a text input (`TextRenderer::draw_field_clipped`): a field painted
//! with the clip the renderer passes (`Some((top, bottom))` of its box) must look exactly like
//! the same field painted with no culling (`None`), pixel for pixel, whatever sits at the clip's
//! edge: a caret, a selection (with its own text color), an IME composition's underline, style
//! spans' underline and strikethrough, a fold marker. Each case puts one line cut by 5 px at the
//! top edge and one at the bottom edge, and a test cannot pass vacuously: it reads the lines'
//! geometry back from the renderer and asserts they really are partly visible, and that the
//! culled paint emitted fewer glyphs than the unculled one (so culling did run).
//!
//! GPU tests; they need a wgpu adapter (CI runs them on lavapipe).

#![allow(clippy::single_range_in_vec_init)]

use engine_core::{FieldSpan, NodeId, NodeKind, PaintProperties, TextFieldState, Tree};
use engine_render::{FieldColors, FrameRenderer, TextPlacement, TextRenderer};
use peniko::Color;
use peniko::kurbo::{Rect, Shape};
use taffy::prelude::Style;
use vello_gpu::{RenderTargetConfig, Scene};

mod support;

const INK: Color = Color::from_rgba8(0x10, 0x10, 0x10, 0xFF);
const RED: Color = Color::from_rgba8(0xFF, 0x00, 0x00, 0xFF);
const GREEN: Color = Color::from_rgba8(0x00, 0xA0, 0x00, 0xFF);
const FIELD_X: f64 = 6.0;
/// The field's box starts this far down the image, so what a wrong cull leaks above it shows.
const BOX_TOP: f64 = 12.0;
const WIDTH: u16 = 220;
const LINES: usize = 16;
/// "row 00 quick brown fox": every line has this many bytes (and glyphs).
const LINE_BYTES: usize = 22;
/// The line cut at the top and the one cut at the bottom.
const TOP_LINE: usize = 4;
const BOTTOM_LINE: usize = TOP_LINE + 5;

fn line_start(line: usize) -> usize {
    line * (LINE_BYTES + 1)
}

fn content() -> String {
    (0..LINES)
        .map(|i| format!("row {i:02} quick brown fox"))
        .collect::<Vec<_>>()
        .join("\n")
}

fn input() -> TextFieldState {
    let mut state = TextFieldState::new(content(), "Roboto", 400.0, 16.0);
    state.multiline = true;
    state.line_height = Some(1.5);
    state.cursor = 0;
    state
}

fn node_id() -> NodeId {
    Tree::new().insert(
        NodeKind::Rect,
        Style::default(),
        PaintProperties::new(INK, 0.0, 1.0),
    )
}

/// How the field is placed: the layout's line height, the box height that leaves 5 px of
/// `TOP_LINE` above the box's top and 5 px of `BOTTOM_LINE` inside its bottom, and the scroll
/// that does it.
struct Geometry {
    line_height: f64,
    box_height: f64,
    /// `at.y` of the text (the scroll offset applied), in the box's own coordinates.
    text_y: f64,
}

fn geometry(state: &TextFieldState, id: NodeId) -> Geometry {
    let at = TextPlacement {
        x: 0.0,
        y: 0.0,
        max_width: 200.0,
        color: INK,
        box_height: None,
    };
    let (_, line_height) = TextRenderer::new()
        .field_line_rect(id, state, at, 0)
        .expect("line 0");
    // The top line's bottom is 5 px inside the box; four whole lines; 5 px of the bottom line.
    Geometry {
        line_height,
        box_height: 5.0 + 4.0 * line_height + 5.0,
        text_y: 5.0 - (TOP_LINE as f64 + 1.0) * line_height,
    }
}

fn placement(text_y: f64, box_height: f64) -> TextPlacement {
    TextPlacement {
        x: FIELD_X,
        y: BOX_TOP + text_y,
        max_width: 200.0,
        color: INK,
        box_height: Some(box_height as f32),
    }
}

/// One paint of `state`: the box clipped as the renderer clips a multiline input, culling with
/// `clip` (in the image's coordinates). Returns the image and the glyphs the paint emitted.
fn paint(
    state: &TextFieldState,
    show_caret: bool,
    text_y: f64,
    box_height: f64,
    cull: bool,
) -> (Vec<u8>, u64) {
    pollster::block_on(async {
        let (device, queue) = support::device("engine-render text-field-cull test device").await;
        let height = (BOX_TOP + box_height + 12.0) as u16;
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("text-field-cull test target"),
            size: wgpu::Extent3d {
                width: u32::from(WIDTH),
                height: u32::from(height),
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let mut frame_renderer = FrameRenderer::new(
            &device,
            &queue,
            &RenderTargetConfig {
                format: texture.format(),
                width: WIDTH,
                height,
            },
        );
        frame_renderer.set_backdrop(Color::from_rgba8(0xF0, 0xF0, 0xF0, 0xFF));
        let mut scene = Scene::new(WIDTH, height);
        let mut text = TextRenderer::new();
        let clip = Rect::new(0.0, BOX_TOP, f64::from(WIDTH), BOX_TOP + box_height).to_path(0.1);
        scene.push_layer(Some(&clip), None, None, None, None);
        let at = placement(text_y, box_height);
        let spans = [(
            BOX_TOP,
            BOX_TOP + box_height,
            f64::NEG_INFINITY,
            f64::INFINITY,
        )];
        text.draw_field_clipped(
            &mut scene,
            &mut frame_renderer.resources_mut(),
            state,
            at,
            show_caret,
            node_id(),
            FieldColors::from_tint(state, INK),
            cull.then_some(&spans[..]),
        );
        scene.pop_layer();
        let mut encoder =
            device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
        frame_renderer.render(&scene, &mut encoder, &view);
        queue.submit([encoder.finish()]);
        (
            support::read_texture(&device, &queue, &texture),
            text.counters().glyphs_emitted,
        )
    })
}

/// Asserts that line `line` of `state`, placed by `text_y`, is cut by the box's top edge
/// (`top`) or by its bottom edge, so the case cannot pass without the edge being exercised.
fn assert_cut(state: &TextFieldState, g: &Geometry, line: usize, top: bool) {
    let at = placement(g.text_y, g.box_height);
    let (y, height) = TextRenderer::new()
        .field_line_rect(node_id(), state, at, line)
        .expect("a line rectangle");
    let y = y - BOX_TOP; // in the box's coordinates
    if top {
        assert!(
            y < 0.0 && y + height > 1.0,
            "line {line} must be cut by the top edge: y {y}, height {height}"
        );
    } else {
        assert!(
            y < g.box_height - 1.0 && y + height > g.box_height,
            "line {line} must be cut by the bottom edge: y {y}, height {height}, box {}",
            g.box_height
        );
    }
}

/// Paints `state` culled and unculled, checks both lines are cut, the images are equal and the
/// culled paint emitted fewer glyphs.
fn check(name: &str, state: &TextFieldState, show_caret: bool) {
    let g = geometry(state, node_id());
    assert!(g.line_height > 4.0, "{name}: a line height was measured");
    assert_cut(state, &g, TOP_LINE, true);
    assert_cut(state, &g, BOTTOM_LINE, false);
    let (culled, culled_glyphs) = paint(state, show_caret, g.text_y, g.box_height, true);
    let (full, full_glyphs) = paint(state, show_caret, g.text_y, g.box_height, false);
    assert!(
        culled_glyphs < full_glyphs,
        "{name}: culling must have dropped glyphs ({culled_glyphs} vs {full_glyphs})"
    );
    assert!(
        culled_glyphs > 0,
        "{name}: the visible lines' glyphs are painted"
    );
    assert_same(name, &culled, &full);
}

fn assert_same(name: &str, culled: &[u8], full: &[u8]) {
    assert_eq!(culled.len(), full.len(), "{name}: image sizes");
    if let Some(at) = culled.iter().zip(full).position(|(a, b)| a != b) {
        let row_bytes = ((u32::from(WIDTH) * 4).next_multiple_of(256)) as usize;
        panic!(
            "{name}: culled and unculled images differ, first at x {} y {} ({} bytes differ)",
            (at % row_bytes) / 4,
            at / row_bytes,
            culled.iter().zip(full).filter(|(a, b)| a != b).count()
        );
    }
}

#[test]
fn caret_on_the_line_cut_at_the_top_edge() {
    let mut state = input();
    state.cursor = line_start(TOP_LINE) + 9;
    check("caret top", &state, true);
}

#[test]
fn caret_on_the_line_cut_at_the_bottom_edge() {
    let mut state = input();
    state.cursor = line_start(BOTTOM_LINE) + 9;
    check("caret bottom", &state, true);
}

#[test]
fn selection_across_both_cut_lines_with_its_own_text_color() {
    let mut state = input();
    state.selection_anchor = Some(line_start(TOP_LINE) + 4);
    state.cursor = line_start(BOTTOM_LINE) + 15;
    state.selection_foreground = Some(RED);
    check("selection", &state, true);
}

#[test]
fn selection_inside_a_single_cut_line() {
    let mut state = input();
    state.selection_anchor = Some(line_start(BOTTOM_LINE) + 2);
    state.cursor = line_start(BOTTOM_LINE) + 12;
    state.selection_foreground = Some(RED);
    check("selection in one line", &state, false);
}

#[test]
fn ime_composition_underline_on_the_line_cut_at_the_bottom_edge() {
    let mut state = input();
    state.cursor = line_start(BOTTOM_LINE) + 6;
    state.preedit = Some("ab\u{3042}".to_string());
    check("preedit bottom", &state, true);
}

#[test]
fn ime_composition_underline_on_the_line_cut_at_the_top_edge() {
    let mut state = input();
    state.cursor = line_start(TOP_LINE) + 6;
    state.preedit = Some("ab\u{3042}".to_string());
    check("preedit top", &state, true);
}

#[test]
fn underline_and_strikethrough_spans_on_the_cut_lines() {
    let mut state = input();
    state.edit_hooks(|h| {
        h.style_spans = vec![
            FieldSpan {
                range: line_start(TOP_LINE)..line_start(TOP_LINE) + LINE_BYTES,
                underline: true,
                color: Some(RED),
                ..FieldSpan::default()
            },
            FieldSpan {
                range: line_start(TOP_LINE + 1)..line_start(TOP_LINE + 1) + LINE_BYTES,
                strikethrough: true,
                ..FieldSpan::default()
            },
            FieldSpan {
                range: line_start(BOTTOM_LINE)..line_start(BOTTOM_LINE) + LINE_BYTES,
                underline: true,
                strikethrough: true,
                ..FieldSpan::default()
            },
        ];
    });
    check("decorations", &state, false);
}

#[test]
fn fold_marker_on_the_cut_lines() {
    let mut state = input();
    state.folded_ranges = vec![
        line_start(TOP_LINE) + 7..line_start(TOP_LINE) + 12,
        line_start(BOTTOM_LINE) + 7..line_start(BOTTOM_LINE) + 12,
    ];
    state.edit_hooks(|h| h.fold_marker_color = Some(GREEN));
    check("fold markers", &state, false);
}

/// A line wholly above the box, its bottom `offset` above the box's top. With the margin of one
/// line height, `offset == line_height` is the last that is kept and one more pixel is culled;
/// either way the image is the unculled one.
fn line_above_by(offset: f64) -> (u64, u64) {
    let state = input();
    let g = geometry(&state, node_id());
    let top_line = 3.0;
    // The line `top_line`'s bottom is `offset` above the box's top.
    let text_y = -offset - (top_line + 1.0) * g.line_height;
    let (culled, culled_glyphs) = paint(&state, true, text_y, g.box_height, true);
    let (full, full_glyphs) = paint(&state, true, text_y, g.box_height, false);
    assert_same(&format!("line above by {offset}"), &culled, &full);
    (culled_glyphs, full_glyphs)
}

#[test]
fn a_line_a_margin_outside_is_kept_and_one_pixel_more_is_culled() {
    let line_height = geometry(&input(), node_id()).line_height;
    // Exactly on the margin: the images are equal whichever side float rounding puts it.
    line_above_by(line_height);
    let (kept, kept_full) = line_above_by(line_height - 0.25);
    let (culled, culled_full) = line_above_by(line_height + 1.0);
    // The unculled paint emits every glyph either way; the culled one drops the line only when
    // it is more than a margin outside.
    assert_eq!(kept_full, culled_full);
    assert!(
        kept > culled,
        "the line inside the margin is kept ({kept}), one past it is not ({culled})"
    );
    assert!(culled < culled_full, "lines were culled");
}
