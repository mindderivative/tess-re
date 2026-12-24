//! Perf (renderer audit R1a): a keystroke in a tall multiline input damages the rows that changed
//! (and the old and new caret's), not the whole input, and the pixels are exactly those of a full
//! redraw. A 40-line input with syntax colors and the caret in the middle: a first frame in full,
//! then edits (a typed character, a deleted one, a cursor move, a recolor, a typed newline), each
//! followed by a partial frame, compared byte for byte with a fresh full render of the same tree.
//! The edits that keep the number of rows must give damage rects well under the box and put far
//! fewer glyphs in the scene than the full frame (`TextCounters::glyphs_emitted`), so the test
//! cannot pass without the row damage and the culling it relies on.
//!
//! Each runs again with the colors as `style_spans` (a color, a weight, a size, an italic, a solid
//! underline or a strikethrough on a word in turn) in place of `syntax_spans`, with steps that
//! change only a range's style, and one with a wavy underline, which is judged by the whole input.
//!
//! R1b: scrolling the input (its own `scroll_offset`, by whole pixels) moves what the last frame
//! drew and redraws only the strip it uncovers and the scrollbar: the same comparison
//! with a fresh full render, but each channel may differ by one level (a glyph copied from where
//! it was drawn is the glyph drawn a few pixels along, as in `scroll_blit.rs`), and the damage
//! must be well under the box.
//!
//! GPU test; needs a wgpu adapter (CI runs it on lavapipe). Without one it prints a message and
//! passes. CI also sets `TESS_RE_DAMAGE_VERIFY`, which checks the damage walk against a full one.

use engine_core::{
    NodeId, NodeKind, PaintProperties, PropValue, ScrollProp, Show, TextFieldState, Tree,
};
use engine_render::{Damage, WindowRenderer};
use peniko::Color;
use peniko::kurbo::Rect;
use taffy::prelude::{AvailableSpace, Size, Style, length};

mod support;

const W: u16 = 240;
/// Little taller than the box (360), as the bench's input is of its window: a scroll with a caret
/// move must stay under half of the window (`FULL_FRACTION`) with the strip, the scrollbar's
/// lanes and the caret's two rows.
const H: u16 = 400;
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
/// The input's box, from `support::placed(20, 20, 200, 360)`.
const BOX: Rect = Rect::new(20.0, 20.0, 220.0, 380.0);

fn gpu() -> Option<(wgpu::Device, wgpu::Queue)> {
    let found = pollster::block_on(wgpu::Instance::default().request_adapter(
        &wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::default(),
            force_fallback_adapter: std::env::var_os("TESS_RE_TEST_FORCE_FALLBACK").is_some(),
            apply_limit_buckets: false,
            compatible_surface: None,
        },
    ));
    if found.is_err() {
        eprintln!("damage_rows: no wgpu adapter available, skipping");
        return None;
    }
    Some(pollster::block_on(support::device(
        "damage rows test device",
    )))
}

/// A window as the app drives one: a `WindowRenderer` and a stand-in swapchain image.
struct Window {
    renderer: WindowRenderer,
    surface: wgpu::Texture,
    view: wgpu::TextureView,
}

impl Window {
    fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Self {
        let surface = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("stand-in swapchain image"),
            size: wgpu::Extent3d {
                width: u32::from(W),
                height: u32::from(H),
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: FORMAT,
            usage: wgpu::TextureUsages::COPY_DST
                | wgpu::TextureUsages::COPY_SRC
                | wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        let view = surface.create_view(&wgpu::TextureViewDescriptor::default());
        Self {
            renderer: WindowRenderer::new(device, queue, FORMAT, u32::from(W), u32::from(H), true),
            surface,
            view,
        }
    }

    /// One frame: full, partial, or nothing, as the damage says. Returns the damage.
    fn frame(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        tree: &Tree,
        root: NodeId,
        partial: bool,
    ) -> Damage {
        let damage = self
            .renderer
            .prepare(tree, root, W, H, partial, device, queue);
        let mut encoder =
            device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
        self.renderer.draw(
            tree,
            root,
            W,
            H,
            &damage,
            device,
            queue,
            &mut encoder,
            &self.surface,
            &self.view,
        );
        queue.submit([encoder.finish()]);
        damage
    }

    fn pixels(&self, device: &wgpu::Device, queue: &wgpu::Queue) -> Vec<u8> {
        support::read_texture(device, queue, &self.surface)
    }
}

fn layout(tree: &mut Tree, root: NodeId) {
    tree.compute_layout(
        root,
        Size {
            width: AvailableSpace::Definite(f32::from(W)),
            height: AvailableSpace::Definite(f32::from(H)),
        },
    );
}

const LINES: usize = 40;
/// The scroll tests' text: long enough for the scrollbar's thumb to be a small part of its track,
/// as in an editor, so that the scrollbar's pieces do not run into one another.
const LONG_LINES: usize = 400;

/// The text: short lines, or (for the wrapped input) lines of about 60 characters, which the
/// 200 px box breaks into two or three rows.
fn content(wrapped: bool) -> String {
    let lines = if LONG.get() { LONG_LINES } else { LINES };
    (0..lines)
        .map(|i| {
            if wrapped {
                format!("line {i} alpha beta gamma delta epsilon zeta eta theta iota kappa")
            } else if WIDE.get() {
                // About 1400 px of text, wider than the 200 px box seven times over.
                format!(
                    "line {i} alpha beta gamma delta epsilon zeta eta theta iota kappa lambda mu \
                     nu xi omicron pi rho sigma tau upsilon phi chi psi omega alpha beta gamma \
                     delta epsilon zeta eta theta iota kappa lambda mu nu xi omicron pi rho sigma"
                )
            } else {
                format!("line {i} alpha beta gamma")
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Colors every word of every line, by its place in the line: after an edit the ranges move, as an
/// app's highlighter gives them anew.
fn syntax(text: &str, alpha: u8) -> Vec<(std::ops::Range<usize>, Color)> {
    let palette = [
        Color::from_rgba8(0xE0, 0x6C, 0x75, alpha),
        Color::from_rgba8(0x61, 0xAF, 0xEF, alpha),
        Color::from_rgba8(0x98, 0xC3, 0x79, alpha),
    ];
    let mut spans = Vec::new();
    let mut start = 0;
    for line in text.split('\n') {
        let mut at = start;
        for (n, word) in line.split(' ').enumerate() {
            spans.push((at..at + word.len(), palette[n % palette.len()]));
            at += word.len() + 1;
        }
        start += line.len() + 1;
    }
    spans
}

fn line_start(wrapped: bool, line: usize) -> usize {
    content(wrapped)
        .split('\n')
        .take(line)
        .map(|l| l.len() + 1)
        .sum()
}

fn edit(tree: &mut Tree, field: NodeId, change: impl FnOnce(&mut TextFieldState)) {
    if let NodeKind::TextField(state) = &mut tree.get_mut(field).unwrap().kind {
        change(state);
    }
}

thread_local! {
    /// Whether this test's text is `LONG_LINES` long (the scroll tests).
    static LONG: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Whether this test's lines are wider than its box (the sideways scroll tests).
    static WIDE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Whether this test's input is wider than its box without its text being (the vertical
    /// scroll tests with a scrollbar across the move too: the bench's unwrapped input).
    static ACROSS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Whether this test's input is colored by `style_spans` (the app's own, moved by the app
    /// after an edit) rather than `syntax_spans`.
    static STYLED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// The words' ranges as styled ranges: each word's color, and in turn a weight, a size, an
/// italic, a solid underline and a strikethrough (a larger size makes its row taller).
fn styled(text: &str) -> Vec<engine_core::FieldSpan> {
    syntax(text, 0xFF)
        .into_iter()
        .enumerate()
        .map(|(i, (range, color))| engine_core::FieldSpan {
            range,
            color: Some(color),
            weight: (i % 4 == 1).then_some(700.0),
            font_size: (i % 11 == 2).then_some(18.0),
            italic: (i % 9 == 3).then_some(true),
            underline: i % 6 == 5,
            strikethrough: i % 7 == 6,
            ..engine_core::FieldSpan::default()
        })
        .collect()
}

fn retype(state: &mut TextFieldState) {
    if STYLED.get() {
        let spans = styled(&state.content);
        state.syntax_spans = Vec::new();
        state.edit_hooks(|hooks| hooks.style_spans = spans);
    } else {
        state.syntax_spans = syntax(&state.content, 0xFF);
    }
}

/// Changes the styled ranges that lie in `line`.
fn restyle(
    state: &mut TextFieldState,
    wrapped: bool,
    line: usize,
    change: impl Fn(&mut engine_core::FieldSpan),
) {
    let (from, to) = (line_start(wrapped, line), line_start(wrapped, line + 1));
    state.edit_hooks(|hooks| {
        for span in &mut hooks.style_spans {
            if span.range.start >= from && span.range.end <= to {
                change(span);
            }
        }
    });
}

#[test]
fn an_edit_damages_the_rows_it_changes() {
    run(false, false);
}

#[test]
fn an_edit_in_a_wrapped_input_damages_the_rows_it_changes() {
    run(true, false);
}

#[test]
fn an_edit_in_a_styled_input_damages_the_rows_it_changes() {
    run(false, true);
}

#[test]
fn an_edit_in_a_wrapped_styled_input_damages_the_rows_it_changes() {
    run(true, true);
}

fn run(wrapped: bool, styled_ranges: bool) {
    STYLED.set(styled_ranges);
    let Some((device, queue)) = gpu() else {
        return;
    };
    let mut tree = Tree::new();
    let root = tree.insert(
        NodeKind::Container,
        Style {
            size: Size {
                width: length(f32::from(W)),
                height: length(f32::from(H)),
            },
            ..Default::default()
        },
        PaintProperties::new(Color::from_rgba8(0x22, 0x22, 0x28, 0xFF), 0.0, 1.0),
    );
    // The caret is on a line the box shows from the start (the frames do not follow it).
    let (caret_line, recolor_line) = if wrapped { (3, 2) } else { (LINES / 2, 10) };
    let back = if wrapped { 100 } else { 72 };
    let mut state = TextFieldState::new(content(wrapped), "Roboto", 400.0, 14.0);
    state.multiline = true;
    state.wrap = Some(wrapped);
    state.text_tint = engine_core::Animated::new(Color::from_rgba8(0xEE, 0xEE, 0xEE, 0xFF));
    state.cursor = line_start(wrapped, caret_line) + 5;
    retype(&mut state);
    let field = tree.insert(
        NodeKind::TextField(Box::new(state)),
        support::placed(20.0, 20.0, 200.0, 360.0),
        PaintProperties::new(Color::from_rgba8(0x30, 0x30, 0x38, 0xFF), 0.0, 1.0),
    );
    tree.add_child(root, field);
    tree.set_focus_to(field);
    layout(&mut tree, root);

    let mut window = Window::new(&device, &queue);
    assert_eq!(
        window.frame(&device, &queue, &tree, root, true),
        Damage::Full
    );
    let mut reference = Window::new(&device, &queue);

    // (name, whether the rows keep their number: then the damage must be narrow, edit)
    type Edit = Box<dyn Fn(&mut TextFieldState)>;
    let mut steps: Vec<(&str, bool, Edit)> = vec![
        (
            "type a character",
            true,
            Box::new(|s| {
                s.content.insert(s.cursor, 'x');
                s.cursor += 1;
                retype(s);
            }),
        ),
        (
            "type another",
            true,
            Box::new(|s| {
                s.content.insert(s.cursor, 'y');
                s.cursor += 1;
                retype(s);
            }),
        ),
        (
            "delete one",
            true,
            Box::new(|s| {
                s.cursor -= 1;
                s.content.remove(s.cursor);
                retype(s);
            }),
        ),
        ("move the cursor", true, Box::new(|s| s.cursor += 4)),
        (
            "move the cursor to another row",
            true,
            Box::new(move |s| s.cursor -= back),
        ),
        (
            "recolor one line",
            true,
            Box::new(move |s| {
                let (from, to) = (
                    line_start(wrapped, recolor_line),
                    line_start(wrapped, recolor_line + 1),
                );
                for (range, color) in &mut s.syntax_spans {
                    if range.start >= from && range.end <= to {
                        *color = Color::from_rgba8(0xFF, 0xFF, 0x40, 0xFF);
                    }
                }
                restyle(s, wrapped, recolor_line, |span| {
                    span.color = Some(Color::from_rgba8(0xFF, 0xFF, 0x40, 0xFF));
                });
            }),
        ),
        (
            "type a line break",
            false,
            Box::new(|s| {
                s.content.insert(s.cursor, '\n');
                s.cursor += 1;
                retype(s);
            }),
        ),
        (
            "type after the break",
            false,
            Box::new(|s| {
                s.content.insert(s.cursor, 'z');
                s.cursor += 1;
                retype(s);
            }),
        ),
    ];
    if styled_ranges {
        // Lines before the caret's, which the earlier edits did not move.
        let (strike_line, big_line, wavy_line) = if wrapped { (0, 1, 1) } else { (13, 11, 12) };
        // A change of a range's style alone: the text and the number of rows stay.
        steps.push((
            "type in the styled lines",
            true,
            Box::new(|s| {
                s.content.insert(s.cursor, 'v');
                s.cursor += 1;
                retype(s);
            }),
        ));
        steps.push((
            "underline a line's words",
            true,
            Box::new(move |s| restyle(s, wrapped, recolor_line, |span| span.underline = true)),
        ));
        steps.push((
            "strike another line's words through",
            true,
            Box::new(move |s| {
                restyle(s, wrapped, strike_line, |span| span.strikethrough = true);
            }),
        ));
        // Larger text makes its rows taller, so everything below moves.
        steps.push((
            "enlarge a line's words",
            false,
            Box::new(move |s| {
                restyle(s, wrapped, big_line, |span| span.font_size = Some(22.0));
            }),
        ));
        steps.push((
            "type after the larger words",
            false,
            Box::new(|s| {
                s.content.insert(s.cursor, 'w');
                s.cursor += 1;
                retype(s);
            }),
        ));
        // A wavy underline is drawn from offsets over the whole text: the whole input is
        // damaged, and the pixels are the same.
        steps.push((
            "wavy underline on a line's words",
            false,
            Box::new(move |s| {
                restyle(s, wrapped, wavy_line, |span| {
                    span.underline = true;
                    span.underline_style = engine_core::UnderlineStyle::Wavy;
                });
            }),
        ));
        steps.push((
            "type with a wavy underline in the text",
            false,
            Box::new(move |s| {
                s.content.insert(s.cursor, 'u');
                s.cursor += 1;
                retype(s);
                restyle(s, wrapped, wavy_line, |span| {
                    span.underline = true;
                    span.underline_style = engine_core::UnderlineStyle::Wavy;
                });
            }),
        ));
    }
    if wrapped {
        // Text that reflows the rest of its paragraph, a word that moves a wrap point, and back:
        // the rows below the edit change, so the damage is larger, and the pixels are the same.
        steps.push((
            "type a long word",
            false,
            Box::new(|s| {
                s.content.insert_str(s.cursor, "mmmmmmmmmmmmmmmm ");
                s.cursor += 17;
                retype(s);
            }),
        ));
        steps.push((
            "delete it again",
            false,
            Box::new(|s| {
                s.content.replace_range(s.cursor - 17..s.cursor, "");
                s.cursor -= 17;
                retype(s);
            }),
        ));
        steps.push((
            "type a character after the reflow",
            false,
            Box::new(|s| {
                s.content.insert(s.cursor, 'q');
                s.cursor += 1;
                retype(s);
            }),
        ));
    }
    let mut narrow = 0;
    for (name, keeps_rows, change) in &steps {
        edit(&mut tree, field, |s| change(s));
        layout(&mut tree, root);
        let before = window.renderer.text().counters().glyphs_emitted;
        let damage = window.frame(&device, &queue, &tree, root, true);
        let partial_glyphs = window.renderer.text().counters().glyphs_emitted - before;
        let partial = window.pixels(&device, &queue);
        let before = reference.renderer.text().counters().glyphs_emitted;
        reference.frame(&device, &queue, &tree, root, false);
        let full_glyphs = reference.renderer.text().counters().glyphs_emitted - before;
        let full = reference.pixels(&device, &queue);
        // A glyph copied from where it was drawn is the same glyph drawn a few pixels along, which
        // differs by one level in a pixel or two (as in `scroll_blit.rs`); anything more is wrong.
        let differing = partial
            .iter()
            .zip(&full)
            .filter(|(a, b)| a.abs_diff(**b) > 1)
            .count();
        assert_eq!(
            differing, 0,
            "{name}: {differing} bytes differ between partial and full redraw ({damage:?})"
        );
        if !keeps_rows {
            continue;
        }
        let Damage::Rects(rects) = &damage else {
            panic!("{name}: expected damage rects, got {damage:?}");
        };
        let area: f64 = rects.iter().map(Rect::area).sum();
        assert!(
            area < BOX.area() / 2.0,
            "{name}: damaged {area} px of {}: {rects:?}",
            BOX.area()
        );
        assert!(
            full_glyphs > 0 && partial_glyphs * 4 < full_glyphs * 3,
            "{name}: the partial redraw emitted {partial_glyphs} glyphs, the full one \
             {full_glyphs}: the rows the damage misses were not culled"
        );
        narrow += 1;
    }
    assert_eq!(narrow, if styled_ranges { 9 } else { 6 });
}

#[test]
fn a_scroll_redraws_the_strip_it_uncovers() {
    run_scroll(false, false, false);
}

#[test]
fn a_scroll_of_a_wrapped_input_redraws_the_strip_it_uncovers() {
    run_scroll(true, false, false);
}

#[test]
fn a_scroll_of_an_input_with_styled_ranges_redraws_the_strip_it_uncovers() {
    run_scroll(false, true, false);
}

#[test]
fn a_caret_that_the_view_follows_redraws_the_strip_and_its_two_rows() {
    run_follow(false, false);
}

#[test]
fn a_caret_that_the_view_follows_with_a_scrollbar_across_redraws_the_strip_and_its_two_rows() {
    // The vertical bar then stops short of the corner by the horizontal one: the caret's rows,
    // cut to the lane beside them, must not be joined with it into the whole box (the bench's
    // `editor_plain_arrow_down` was a full frame at 0.9086 of its window, two pieces).
    ACROSS.set(true);
    run_follow(false, false);
}

#[test]
fn a_caret_that_the_view_follows_in_a_wrapped_input_redraws_the_strip_and_its_two_rows() {
    run_follow(true, false);
}

#[test]
fn a_caret_that_the_view_follows_in_an_input_with_styled_ranges_redraws_the_strip_and_its_two_rows()
{
    run_follow(false, true);
}

#[test]
fn a_sideways_scroll_redraws_the_column_it_uncovers() {
    run_sideways(false, false);
}

#[test]
fn a_sideways_scroll_of_an_input_with_styled_ranges_redraws_the_column_it_uncovers() {
    run_sideways(true, false);
}

#[test]
fn a_caret_that_the_view_follows_sideways_redraws_the_column_and_its_two_rows() {
    run_sideways(false, true);
}

#[test]
fn a_scroll_with_the_bar_fading_redraws_the_strip_and_the_bar() {
    run_fading(false);
}

#[test]
fn a_sideways_scroll_with_the_bar_fading_redraws_the_column_and_the_bar() {
    run_fading(true);
}

#[test]
fn a_scroll_of_an_input_with_a_selection_redraws_the_strip_it_uncovers() {
    run_scroll(true, true, true);
}

/// R1c: the caret moves a few lines with each scroll, as when the view follows it (ArrowDown at
/// the bottom of the box): the copy carries the old caret and the damage holds its row where the
/// copy put it and the new caret's row.
fn run_follow(wrapped: bool, styled_ranges: bool) {
    run_scroll_with(wrapped, styled_ranges, false, true, false, false);
}

/// R1e: the scrollbar's fade changes with each scroll step too: the bar is redrawn whole.
fn run_fading(sideways: bool) {
    run_scroll_with(false, false, false, false, sideways, true);
}

/// R1d: the input is scrolled sideways, its lines wider than the box (not wrapped): a column strip
/// is redrawn at one side, and the bars as for a vertical scroll, across and along.
fn run_sideways(styled_ranges: bool, caret_follows: bool) {
    run_scroll_with(false, styled_ranges, false, caret_follows, true, false);
}

fn run_scroll(wrapped: bool, styled_ranges: bool, selection: bool) {
    run_scroll_with(wrapped, styled_ranges, selection, false, false, false);
}

fn run_scroll_with(
    wrapped: bool,
    styled_ranges: bool,
    selection: bool,
    caret_follows: bool,
    sideways: bool,
    fading: bool,
) {
    WIDE.set(sideways);
    STYLED.set(styled_ranges);
    LONG.set(true);
    let across = ACROSS.replace(false);
    let Some((device, queue)) = gpu() else {
        return;
    };
    let mut tree = Tree::new();
    let root = tree.insert(
        NodeKind::Container,
        Style {
            size: Size {
                width: length(f32::from(W)),
                height: length(f32::from(H)),
            },
            ..Default::default()
        },
        PaintProperties::new(Color::from_rgba8(0x22, 0x22, 0x28, 0xFF), 0.0, 1.0),
    );
    let mut state = TextFieldState::new(content(wrapped), "Roboto", 400.0, 14.0);
    state.multiline = true;
    state.wrap = Some(wrapped);
    state.text_tint = engine_core::Animated::new(Color::from_rgba8(0xEE, 0xEE, 0xEE, 0xFF));
    state.cursor = line_start(wrapped, 5) + 5;
    if selection {
        state.selection_anchor = Some(line_start(wrapped, 2) + 3);
    }
    state.bar.settings.set(
        ScrollProp::Show,
        Some(PropValue::Choice(Show::Always.index())),
    );
    retype(&mut state);
    let field = tree.insert(
        NodeKind::TextField(Box::new(state)),
        support::placed(20.0, 20.0, 200.0, 360.0),
        PaintProperties::new(Color::from_rgba8(0x30, 0x30, 0x38, 0xFF), 0.0, 1.0),
    );
    tree.add_child(root, field);
    tree.set_focus_to(field);
    layout(&mut tree, root);
    // How tall the text is, which the scrollbar's thumb is sized from (a window measures it).
    tree.set_text_field_extent(
        field,
        (if sideways || across { 3000.0 } else { 180.0 }, 7000.0),
        1,
    );

    let mut window = Window::new(&device, &queue);
    assert_eq!(
        window.frame(&device, &queue, &tree, root, true),
        Damage::Full
    );
    let mut reference = Window::new(&device, &queue);

    // (the offset the input is scrolled to, whether the move is small enough to be a copy)
    let moves: [(f64, bool); 9] = if sideways && caret_follows {
        // To the right only: the strip is then at the right edge, over the vertical bar, so that
        // the strip, the horizontal bar's pieces and the caret's two rows stay within the four
        // rects the damage keeps apart (a move to the left adds the vertical bar's column).
        [
            (34.0, true),
            (54.0, true),
            (74.0, true),
            (94.0, true),
            (114.0, true),
            (134.0, true),
            (700.0, false),
            (720.0, true),
            (0.0, false),
        ]
    } else if sideways {
        // A column strip is as tall as the box, so the moves are small ones against its 200 px.
        [
            (34.0, true),
            (100.0, true),
            (60.0, true),
            (90.0, true),
            (130.0, true),
            (110.0, true),
            (700.0, false),
            (720.0, true),
            (0.0, false),
        ]
    } else if caret_follows {
        // The view follows a caret by a row or two at a time; with the caret's two rows to
        // redraw next to the strip, a bigger move would be most of this small window.
        [
            (34.0, true),
            (68.0, true),
            (51.0, true),
            (85.0, true),
            (119.0, true),
            (102.0, true),
            (700.0, false),
            (720.0, true),
            (0.0, false),
        ]
    } else {
        [
            (34.0, true),
            (134.0, true),
            (74.0, true),
            (91.0, true),
            (291.0, true),
            (290.0, true),
            (700.0, false),
            (500.0, true),
            (0.0, false),
        ]
    };
    let mut copied = 0;
    for (step, (to, small)) in moves.into_iter().enumerate() {
        edit(&mut tree, field, |s| {
            if sideways {
                s.horizontal_scroll_offset.set_now(to);
            } else {
                s.scroll_offset.set_now(to);
            }
            if fading {
                // How shown the bar is, from step to step (it is ticked by the app, not here).
                s.bar.shown.set_now(if step % 2 == 0 { 0.4 } else { 1.0 });
            }
            if caret_follows {
                // A few rows below the top of the view, a different line each step.
                let row = if wrapped { 50.0 } else { 18.0 };
                let line = if sideways {
                    // The view does not move down: a different line in it each step.
                    4 + step
                } else {
                    (to / row) as usize + 4 + step % 3
                };
                s.cursor = line_start(wrapped, line) + 5;
            }
        });
        layout(&mut tree, root);
        let before = window.renderer.text().counters();
        let stats_before = window.renderer.damage_stats();
        let damage = window.frame(&device, &queue, &tree, root, true);
        let after = window.renderer.text().counters();
        let partial_rows = after.rows_emitted - before.rows_emitted;
        let partial_runs = after.runs_emitted - before.runs_emitted;
        let partial_glyphs = after.glyphs_emitted - before.glyphs_emitted;
        let partial = window.pixels(&device, &queue);
        let before = reference.renderer.text().counters();
        reference.frame(&device, &queue, &tree, root, false);
        let after = reference.renderer.text().counters();
        let full_rows = after.rows_emitted - before.rows_emitted;
        let full_runs = after.runs_emitted - before.runs_emitted;
        let full_glyphs = after.glyphs_emitted - before.glyphs_emitted;
        let full = reference.pixels(&device, &queue);
        // A glyph copied from where it was drawn is the same glyph drawn a few pixels along, which
        // differs by one level in a pixel or two (as in `scroll_blit.rs`); anything more is wrong.
        let differing = partial
            .iter()
            .zip(&full)
            .filter(|(a, b)| a.abs_diff(**b) > 1)
            .count();
        let spots: Vec<(usize, usize, [u8; 4], [u8; 4])> = (0..partial.len() / 4)
            .filter(|&i| (0..4).any(|c| partial[i * 4 + c].abs_diff(full[i * 4 + c]) > 1))
            .take(6)
            .map(|i| {
                let at = |v: &[u8]| [v[i * 4], v[i * 4 + 1], v[i * 4 + 2], v[i * 4 + 3]];
                (
                    i % usize::from(W),
                    i / usize::from(W),
                    at(&partial),
                    at(&full),
                )
            })
            .collect();
        assert_eq!(
            differing, 0,
            "scroll to {to}: {differing} bytes differ between partial and full redraw \
             ({damage:?}); first (x, y, partial, full): {spots:?}"
        );
        if !small {
            continue;
        }
        let Damage::Rects(rects) = &damage else {
            panic!(
                "scroll to {to}: expected damage rects, got {damage:?} ({:?})",
                window.renderer.damage_stats()
            );
        };
        let area: f64 = rects.iter().map(Rect::area).sum();
        assert!(
            area < BOX.area() * 0.75,
            "scroll to {to}: damaged {area} px of {}: {rects:?}",
            BOX.area()
        );
        // The rows between the strip and the scrollbar's pieces are not put in the scene.
        // (A scrollbar's lane is as tall as the box, so every row is still in the scene for a
        // vertical scroll; it is the runs and glyphs below that are fewer.)
        assert!(
            full_rows > 0 && partial_rows <= full_rows,
            "scroll to {to}: the partial redraw put {partial_rows} rows in the scene, the full one \
             {full_rows} ({damage:?})"
        );
        // Of the rows that are left, only the runs and glyphs by the strip's width or the
        // scrollbar's column are: fewer of them than the full frame's, not just fewer rows.
        assert!(
            partial_runs < full_runs && partial_glyphs < full_glyphs,
            "scroll to {to}: the partial redraw put {partial_runs} runs and {partial_glyphs} glyphs \
             in the scene, the full one {full_runs} and {full_glyphs} ({damage:?})"
        );
        // The pieces of a scroll with a fading bar, or with a caret that moved sideways, are
        // within the four rects the damage keeps apart (more would be joined, by their touching).
        if fading || ((sideways || across) && caret_follows) {
            let stats = window.renderer.damage_stats();
            assert_eq!(
                stats.shift_over_rects - stats_before.shift_over_rects,
                0,
                "scroll to {to}: more than four rects ({damage:?})"
            );
            assert_eq!(
                stats.field_shifts - stats_before.field_shifts,
                1,
                "scroll to {to}: not carried by a copy ({stats:?})"
            );
        }
        copied += 1;
    }
    assert_eq!(copied, 7);
}

#[test]
fn extending_a_selection_redraws_the_rows_whose_highlight_changed() {
    run_select(false, false);
}

#[test]
fn extending_a_selection_in_a_wrapped_input_redraws_the_rows_whose_highlight_changed() {
    run_select(true, false);
}

#[test]
fn extending_a_selection_in_an_input_with_styled_ranges_redraws_the_rows_whose_highlight_changed() {
    run_select(false, true);
}

/// Select-extend: the selection grows, shrinks, flips over its anchor and ends, with the text
/// as it was, then grows by a line with each scroll of the view that follows its end. A partial
/// frame is compared with a fresh full render; for the steps with no scroll, every pixel that
/// differs between the last full render and this one is inside the damage rects, and the rects
/// are well under the box.
fn run_select(wrapped: bool, styled_ranges: bool) {
    STYLED.set(styled_ranges);
    let Some((device, queue)) = gpu() else {
        return;
    };
    let mut tree = Tree::new();
    let root = tree.insert(
        NodeKind::Container,
        Style {
            size: Size {
                width: length(f32::from(W)),
                height: length(f32::from(H)),
            },
            ..Default::default()
        },
        PaintProperties::new(Color::from_rgba8(0x22, 0x22, 0x28, 0xFF), 0.0, 1.0),
    );
    let base = if wrapped { 1 } else { 10 };
    let row = if wrapped { 50.0 } else { 18.0 };
    let mut state = TextFieldState::new(content(wrapped), "Roboto", 400.0, 14.0);
    state.multiline = true;
    state.wrap = Some(wrapped);
    state.text_tint = engine_core::Animated::new(Color::from_rgba8(0xEE, 0xEE, 0xEE, 0xFF));
    state.cursor = line_start(wrapped, base) + 5;
    retype(&mut state);
    let field = tree.insert(
        NodeKind::TextField(Box::new(state)),
        support::placed(20.0, 20.0, 200.0, 360.0),
        PaintProperties::new(Color::from_rgba8(0x30, 0x30, 0x38, 0xFF), 0.0, 1.0),
    );
    tree.add_child(root, field);
    tree.set_focus_to(field);
    layout(&mut tree, root);

    let mut window = Window::new(&device, &queue);
    assert_eq!(
        window.frame(&device, &queue, &tree, root, true),
        Damage::Full
    );
    // What is on the screen: a pixel that differs from it in the right picture must be damaged.
    let mut last = window.pixels(&device, &queue);
    let mut reference = Window::new(&device, &queue);

    let anchor = line_start(wrapped, base) + 5;
    // (name, anchor, cursor line and column, scroll, whether the damage is held to be narrow)
    type Step = (&'static str, Option<usize>, usize, usize, f64, bool);
    let steps: Vec<Step> = vec![
        ("one line", Some(anchor), base + 1, 5, 0.0, true),
        ("two lines", Some(anchor), base + 2, 5, 0.0, true),
        ("four lines", Some(anchor), base + 4, 9, 0.0, true),
        ("shrunk to three", Some(anchor), base + 3, 5, 0.0, true),
        (
            "flipped over the anchor",
            Some(anchor),
            base - 1,
            2,
            0.0,
            true,
        ),
        ("a few columns", Some(anchor), base - 1, 7, 0.0, true),
        ("ended", None, base - 1, 7, 0.0, true),
        ("started again", Some(anchor), base + 1, 5, 0.0, true),
        ("followed once", Some(anchor), base + 2, 5, row, true),
        ("followed twice", Some(anchor), base + 3, 5, 2.0 * row, true),
        ("followed back", Some(anchor), base + 2, 5, row, true),
    ];
    for (name, from, line, column, scroll, narrow) in steps {
        edit(&mut tree, field, |s| {
            s.selection_anchor = from;
            s.cursor = line_start(wrapped, line) + column;
            s.scroll_offset.set_now(scroll);
        });
        layout(&mut tree, root);
        let damage = window.frame(&device, &queue, &tree, root, true);
        let partial = window.pixels(&device, &queue);
        reference.frame(&device, &queue, &tree, root, false);
        let full = reference.pixels(&device, &queue);
        // A scroll's copy differs from a redraw by one level in a pixel or two (as in
        // `scroll_blit.rs`); anything more is wrong.
        let differing: Vec<usize> = (0..partial.len())
            .filter(|&i| partial[i].abs_diff(full[i]) > 1)
            .collect();
        assert!(
            differing.is_empty(),
            "{name}: {} bytes differ between partial and full redraw ({damage:?}); first at \
             pixel {:?}",
            differing.len(),
            differing
                .first()
                .map(|i| ((i / 4) % usize::from(W), (i / 4) / usize::from(W)))
        );
        if narrow {
            let Damage::Rects(rects) = &damage else {
                panic!("{name}: expected damage rects, got {damage:?}");
            };
            let area: f64 = rects.iter().map(Rect::area).sum();
            assert!(
                area < BOX.area() * 0.75,
                "{name}: damaged {area} px of {}: {rects:?}",
                BOX.area()
            );
            if scroll == 0.0 {
                // The pixels that differ from the screen's by more than the one level a redraw may are in
                // the damage.
                for i in (0..full.len()).step_by(4) {
                    if (0..4).all(|c| full[i + c].abs_diff(last[i + c]) <= 1) {
                        continue;
                    }
                    let (x, y) = (
                        ((i / 4) % usize::from(W)) as f64 + 0.5,
                        ((i / 4) / usize::from(W)) as f64 + 0.5,
                    );
                    // (Outside the box is the focus ring's, which is not what this checks.)
                    if !((BOX.x0..BOX.x1).contains(&x) && (BOX.y0..BOX.y1).contains(&y)) {
                        continue;
                    }
                    assert!(
                        rects
                            .iter()
                            .any(|r| r.x0 <= x && x < r.x1 && r.y0 <= y && y < r.y1),
                        "{name}: pixel ({x}, {y}) changed and is outside {rects:?}"
                    );
                }
            }
        }
        last = partial;
    }

    // Selecting everything is a change of every row: a full repaint is right, and the same.
    edit(&mut tree, field, |s| {
        s.selection_anchor = Some(0);
        s.cursor = s.content.len();
        s.scroll_offset.set_now(0.0);
    });
    layout(&mut tree, root);
    window.frame(&device, &queue, &tree, root, true);
    let partial = window.pixels(&device, &queue);
    reference.frame(&device, &queue, &tree, root, false);
    let full = reference.pixels(&device, &queue);
    assert!(
        partial.iter().zip(&full).all(|(a, b)| a.abs_diff(*b) <= 1),
        "select all: the partial frame differs from the full one"
    );
}
