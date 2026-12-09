//! Perf (F4): a caret's blink damages only the caret's rect, and redrawing just that rect over the
//! kept frame gives exactly the pixels of a full redraw, in both phases, for every caret shape
//! and for a multiline and a single-line input. Each case focuses an input, draws a first frame
//! in full, then flips `caret_on` several times, each time through the app's own frame sequence
//! (`WindowRenderer::prepare` then `draw`) and compares the window's image byte for byte with a
//! fresh full render of the same tree.
//!
//! A case cannot pass vacuously: the damage must be `Rects` of a small area (not `Full`, not
//! `None`), and the two phases' images must differ (the caret really is drawn and erased).
//!
//! GPU test; needs a wgpu adapter (CI runs it on lavapipe). Without one it prints a message and
//! passes. CI also sets `TESS_RE_DAMAGE_VERIFY`, which checks the damage walk against a full one.

use std::time::Instant;

use engine_core::{CaretShape, NodeId, NodeKind, PaintProperties, TextFieldState, Tree};
use engine_render::{Damage, WindowRenderer};
use peniko::Color;
use peniko::kurbo::Rect;
use taffy::prelude::{AvailableSpace, Size, Style, length};

mod support;

const W: u16 = 240;
const H: u16 = 160;
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
/// The input's box, from `support::placed(20, 20, 200, 100)`.
const BOX: Rect = Rect::new(20.0, 20.0, 220.0, 120.0);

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
        eprintln!("caret_blink_partial: no wgpu adapter available, skipping");
        return None;
    }
    Some(pollster::block_on(support::device(
        "caret blink partial test device",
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

/// One input in a window, focused, with a caret of `shape` and `width`.
fn case(multiline: bool, shape: CaretShape, width: f32, overwrite: bool) {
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
    let content = if multiline {
        "alpha beta\ngamma delta\nepsilon zeta\neta theta\niota kappa"
    } else {
        "alpha beta gamma"
    };
    let mut state = TextFieldState::new(content, "Roboto", 400.0, 16.0);
    state.multiline = multiline;
    state.text_tint = engine_core::Animated::new(Color::from_rgba8(0xEE, 0xEE, 0xEE, 0xFF));
    state.caret_shape = shape;
    state.caret_width = width;
    state.overwrite = overwrite;
    // In the middle of the second word of the second line (or of the one line).
    state.cursor = content
        .find("delta")
        .or_else(|| content.find("beta"))
        .unwrap()
        + 2;
    let field = tree.insert(
        NodeKind::TextField(Box::new(state)),
        support::placed(20.0, 20.0, 200.0, 100.0),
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
    let started = Instant::now();
    let mut seen = Vec::new();
    for i in 0..6 {
        let on = i % 2 == 1;
        blink(&mut tree, field, on);
        layout(&mut tree, root);
        let damage = window.frame(&device, &queue, &tree, root, true);
        let Damage::Rects(rects) = &damage else {
            panic!("blink {i} ({shape:?}, width {width}): expected damage rects, got {damage:?}");
        };
        // The caret, not the input: far below its box.
        let area: f64 = rects.iter().map(Rect::area).sum();
        assert!(
            area < BOX.area() / 8.0,
            "blink {i} ({shape:?}, width {width}) damaged {area} px of {}: {rects:?}",
            BOX.area()
        );
        let partial = window.pixels(&device, &queue);
        reference.frame(&device, &queue, &tree, root, false);
        let full = reference.pixels(&device, &queue);
        let differing = partial.iter().zip(&full).filter(|(a, b)| a != b).count();
        assert_eq!(
            differing, 0,
            "blink {i} ({shape:?}, width {width}, multiline {multiline}): {differing} bytes differ \
             between partial and full redraw ({damage:?})"
        );
        seen.push((on, full));
    }
    // The caret really is drawn when on and gone when off.
    let on = seen.iter().find(|(on, _)| *on).unwrap();
    let off = seen.iter().find(|(on, _)| !*on).unwrap();
    assert_ne!(on.1, off.1, "the two phases look alike: no caret drawn");
    eprintln!(
        "caret_blink_partial {shape:?} multiline {multiline}: 6 blinks in {:?}",
        started.elapsed()
    );
}

#[test]
fn a_blinking_bar_caret_redraws_like_a_full_redraw_multiline() {
    case(true, CaretShape::Bar, 1.5, false);
}

#[test]
fn a_wide_bar_caret_redraws_like_a_full_redraw() {
    case(true, CaretShape::Bar, 6.0, false);
}

#[test]
fn a_block_caret_redraws_like_a_full_redraw() {
    case(true, CaretShape::Block, 1.5, false);
}

#[test]
fn an_underline_caret_redraws_like_a_full_redraw() {
    case(true, CaretShape::Underline, 3.0, false);
}

#[test]
fn an_overwrite_caret_redraws_like_a_full_redraw() {
    case(true, CaretShape::Bar, 1.5, true);
}

#[test]
fn a_single_line_caret_redraws_like_a_full_redraw() {
    case(false, CaretShape::Bar, 1.5, false);
}
