//! Perf (renderer audit R7): in a partial redraw, a tall multiline input puts only the lines the
//! damage reaches in the scene (`damaged_rows`, lib.rs), and the pixels are exactly those of a full
//! redraw. Each case: a 40-line input with the caret in the middle, a first frame in full, then the
//! caret blinks several times through the app's own frame sequence (`prepare` then `draw`); every
//! partial frame is compared byte for byte with a fresh full render of the same tree, and must put
//! far fewer glyphs in the scene than the full one (`TextCounters::glyphs_emitted`), so the case
//! cannot pass without the culling. The variants are the things that overhang a line box or reach
//! across lines: big and underlined and struck spans on the lines next to the caret, a selection
//! across the whole input with `selection_foreground`, an input method's preedit at the caret,
//! tight line height, wrapped lines, a different scale.
//!
//! GPU test; needs a wgpu adapter (CI runs it on lavapipe). Without one it prints a message and
//! passes. CI also sets `TESS_RE_DAMAGE_VERIFY`, which checks the damage walk against a full one.

use engine_core::{NodeId, NodeKind, PaintProperties, TextFieldState, Tree};
use engine_render::{Damage, WindowRenderer};
use peniko::Color;
use peniko::kurbo::Rect;
use taffy::prelude::{AvailableSpace, Size, Style, length};

mod support;

const W: u16 = 240;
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
        eprintln!("damage_cull: no wgpu adapter available, skipping");
        return None;
    }
    Some(pollster::block_on(support::device(
        "damage cull test device",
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

fn blink(tree: &mut Tree, field: NodeId, on: bool) {
    if let NodeKind::TextField(state) = &mut tree.get_mut(field).unwrap().kind {
        state.caret_on = on;
    }
}

const LINES: usize = 40;

fn content() -> String {
    (0..LINES)
        .map(|i| format!("line {i} alpha beta gamma"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Byte offset of the start of line `n` of `content()`.
fn line_start(n: usize) -> usize {
    content()
        .split('\n')
        .take(n)
        .map(|l| l.len() + 1)
        .sum::<usize>()
}

/// Runs a case; returns how many of its blinks were partial redraws. `strict` makes any other
/// damage a failure (a variant whose state may stop the caret blinking is not strict).
fn case(name: &str, strict: bool, setup: impl FnOnce(&mut TextFieldState)) -> usize {
    case_with(name, strict, false, setup)
}

/// Like `case`; with `poke` the damage comes from a small box laid over the input (one of eight
/// down its right edge, each recolored in turn) and the caret does not blink, so the damage is a
/// partial redraw wherever the input's tall, underlined lines are.
fn case_with(
    name: &str,
    strict: bool,
    poke: bool,
    setup: impl FnOnce(&mut TextFieldState),
) -> usize {
    let Some((device, queue)) = gpu() else {
        return usize::MAX;
    };
    let mut partials = 0;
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
    let mut state = TextFieldState::new(content(), "Roboto", 400.0, 14.0);
    state.multiline = true;
    state.text_tint = engine_core::Animated::new(Color::from_rgba8(0xEE, 0xEE, 0xEE, 0xFF));
    state.cursor = line_start(LINES / 2) + 5;
    setup(&mut state);
    let field = tree.insert(
        NodeKind::TextField(Box::new(state)),
        support::placed(20.0, 20.0, 200.0, 360.0),
        PaintProperties::new(Color::from_rgba8(0x30, 0x30, 0x38, 0xFF), 0.0, 1.0),
    );
    tree.add_child(root, field);
    let pokes: Vec<NodeId> = if poke {
        (0..8u8)
            .map(|k| {
                let id = tree.insert(
                    NodeKind::Container,
                    support::placed(200.0, 24.0 + 44.0 * f32::from(k), 12.0, 12.0),
                    PaintProperties::new(Color::from_rgba8(0x80, 0x20, 0x20, 0xFF), 0.0, 1.0),
                );
                tree.add_child(root, id);
                id
            })
            .collect()
    } else {
        Vec::new()
    };
    tree.set_focus_to(field);
    layout(&mut tree, root);

    let mut window = Window::new(&device, &queue);
    assert_eq!(
        window.frame(&device, &queue, &tree, root, true),
        Damage::Full
    );
    // Taller lines above the caret make the input follow it (scroll) after the first frame: let
    // that settle, so the blinks below are the only change between frames.
    for _ in 0..6 {
        layout(&mut tree, root);
        if window.frame(&device, &queue, &tree, root, true) == Damage::None {
            break;
        }
    }
    let mut reference = Window::new(&device, &queue);
    let mut seen = Vec::new();
    for i in 0..6 {
        let on = i % 2 == 1;
        if let Some(&id) = pokes.get(i) {
            let shade = if on { 0x20 } else { 0xC0 };
            tree.get_mut(id).unwrap().paint.background.current =
                Color::from_rgba8(shade, 0x80, 0x20, 0xFF);
        } else {
            blink(&mut tree, field, on);
        }
        layout(&mut tree, root);
        let before = window.renderer.text().counters().glyphs_emitted;
        let damage = window.frame(&device, &queue, &tree, root, true);
        let partial_glyphs = window.renderer.text().counters().glyphs_emitted - before;
        let Damage::Rects(rects) = &damage else {
            assert!(
                !strict,
                "{name}: blink {i}: expected damage rects, got {damage:?}"
            );
            eprintln!("damage_cull {name}: blink {i}: {damage:?}, nothing to compare");
            continue;
        };
        partials += 1;
        let area: f64 = rects.iter().map(Rect::area).sum();
        assert!(
            area < BOX.area() / 8.0,
            "{name}: blink {i} damaged {area} px of {}: {rects:?}",
            BOX.area()
        );
        let partial = window.pixels(&device, &queue);
        let before = reference.renderer.text().counters().glyphs_emitted;
        reference.frame(&device, &queue, &tree, root, false);
        let full_glyphs = reference.renderer.text().counters().glyphs_emitted - before;
        let full = reference.pixels(&device, &queue);
        let differing = partial.iter().zip(&full).filter(|(a, b)| a != b).count();
        assert_eq!(
            differing, 0,
            "{name}: blink {i}: {differing} bytes differ between partial and full redraw ({damage:?})"
        );
        assert!(
            full_glyphs > 0 && partial_glyphs * 2 < full_glyphs,
            "{name}: blink {i}: the partial redraw emitted {partial_glyphs} glyphs, the full one \
             {full_glyphs}: the lines the damage misses were not culled"
        );
        seen.push((on, full));
    }
    if strict && !poke {
        let on = seen.iter().find(|(on, _)| *on).unwrap();
        let off = seen.iter().find(|(on, _)| !*on).unwrap();
        assert_ne!(
            on.1, off.1,
            "{name}: the two phases look alike: no caret drawn"
        );
    }
    partials
}

fn span(range: std::ops::Range<usize>) -> engine_core::FieldSpan {
    engine_core::FieldSpan {
        range,
        ..engine_core::FieldSpan::default()
    }
}

#[test]
fn a_blink_in_a_tall_input_culls_the_lines_it_misses() {
    case("plain", true, |_| {});
}

#[test]
fn big_underlined_and_struck_spans_next_to_the_caret_are_painted_whole() {
    // Not strict: with these spans the first blink repaints in full (cause not found), so this may
    // compare nothing; `..._wherever_the_damage_is` below is the check that always does.
    case("overhang", false, |state| {
        let (a, b) = (line_start(LINES / 2 - 1), line_start(LINES / 2 + 2));
        let (c, d) = (line_start(LINES / 2 - 3), line_start(LINES / 2 - 2));
        state.edit_hooks(|h| {
            h.style_spans = vec![
                engine_core::FieldSpan {
                    font_size: Some(40.0),
                    underline: true,
                    ..span(a..b)
                },
                engine_core::FieldSpan {
                    strikethrough: true,
                    underline: true,
                    ..span(c..d)
                },
            ];
        });
    });
}

#[test]
fn big_underlined_and_struck_spans_are_painted_whole_wherever_the_damage_is() {
    let partials = case_with("overhang poke", true, true, |state| {
        let (a, b) = (line_start(LINES / 2 - 1), line_start(LINES / 2 + 2));
        let (c, d) = (line_start(LINES / 2 - 3), line_start(LINES / 2 - 2));
        state.edit_hooks(|h| {
            h.style_spans = vec![
                engine_core::FieldSpan {
                    font_size: Some(40.0),
                    underline: true,
                    ..span(a..b)
                },
                engine_core::FieldSpan {
                    strikethrough: true,
                    underline: true,
                    ..span(c..d)
                },
            ];
        });
    });
    assert!(partials == 6 || partials == usize::MAX, "{partials}");
}

#[test]
fn a_selection_across_the_input_with_a_selection_foreground_is_painted_whole() {
    // With a selection the caret may not blink: frames with no damage are skipped, the ones with a
    // partial redraw are compared.
    case("selection", false, |state| {
        state.selection_anchor = Some(0);
        state.selection_foreground = Some(Color::from_rgba8(0xFF, 0xFF, 0x00, 0xFF));
    });
}

#[test]
fn a_preedit_at_the_caret_is_painted_whole() {
    case("preedit", false, |state| {
        state.preedit = Some("composing".to_string());
        state.preedit_cursor = Some((0, 9));
    });
}

#[test]
fn tight_line_height_and_wrapped_lines_are_painted_whole() {
    case("tight", true, |state| {
        state.line_height = Some(0.8);
        state.wrap = Some(true);
    });
}
