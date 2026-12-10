//! Perf (F4): a scrollbar's fade (its visibility, the emphasis of its thumb) damages only the
//! bar's rects, and redrawing just those over the kept frame gives exactly the pixels of a full
//! redraw. Each case draws a first frame in full, then steps the fade (`bar.shown`, `bar.level`)
//! several times, each time through the app's own frame sequence (`WindowRenderer::prepare` then
//! `draw`), and compares the window's image byte for byte with a fresh full render of the same
//! tree. Cases: a scroll view (with and without a track fill) and a multiline text input.
//!
//! A case cannot pass vacuously: the damage must be `Rects` of an area far below the node's (not
//! `Full`, not `None`), and the first and the last image must differ (the bar really fades).
//!
//! GPU test; needs a wgpu adapter (CI runs it on lavapipe). Without one it prints a message and
//! passes. CI also sets `TESS_RE_DAMAGE_VERIFY`, which checks the damage walk against a full one.

use engine_core::{
    NodeId, NodeKind, PaintProperties, PropValue, ScrollProp, ScrollViewState, Show,
    TextFieldState, Tree,
};
use engine_render::{Damage, WindowRenderer};
use peniko::Color;
use peniko::kurbo::Rect;
use taffy::prelude::{AvailableSpace, FlexDirection, Size, Style, length};

mod support;

const W: u16 = 240;
const H: u16 = 160;
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
/// The node's box, from `support::placed(20, 20, 200, 100)`.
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
        eprintln!("scroll_bar_fade_partial: no wgpu adapter available, skipping");
        return None;
    }
    Some(pollster::block_on(support::device(
        "scroll bar fade partial test device",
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

#[derive(Clone, Copy, Debug)]
enum Kind {
    ScrollView { track: bool },
    TextInput,
}

/// The window's root and the node with the bar, its bar always on and its content taller than
/// its box.
fn scene(kind: Kind) -> (Tree, NodeId, NodeId) {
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
    let always = Some(PropValue::Choice(Show::Always.index()));
    let node = match kind {
        Kind::ScrollView { track } => {
            let mut state = ScrollViewState::new(false);
            state.bar.settings.set(ScrollProp::Show, always);
            if track {
                state.bar.settings.set(
                    ScrollProp::TrackFill,
                    Some(PropValue::Color(Color::from_rgba8(0x50, 0x50, 0x60, 0xFF))),
                );
            }
            let view = tree.insert(
                NodeKind::ScrollView(state),
                support::placed(20.0, 20.0, 200.0, 100.0),
                PaintProperties::new(Color::from_rgba8(0x30, 0x30, 0x38, 0xFF), 0.0, 1.0),
            );
            tree.add_child(root, view);
            let content = tree.insert(
                NodeKind::Container,
                Style {
                    flex_direction: FlexDirection::Column,
                    ..Default::default()
                },
                PaintProperties::new(Color::TRANSPARENT, 0.0, 1.0),
            );
            tree.add_child(view, content);
            for i in 0..12u8 {
                let row = tree.insert(
                    NodeKind::Rect,
                    Style {
                        size: Size {
                            width: length(180.0),
                            height: length(30.0),
                        },
                        ..Default::default()
                    },
                    PaintProperties::new(
                        Color::from_rgba8(0x60 + 8 * i, 0x70, 0x90 - 4 * i, 0xFF),
                        0.0,
                        1.0,
                    ),
                );
                tree.add_child(content, row);
            }
            view
        }
        Kind::TextInput => {
            let mut state = TextFieldState::new(
                "alpha beta\ngamma delta\nepsilon zeta\neta theta\niota kappa",
                "Roboto",
                400.0,
                16.0,
            );
            state.multiline = true;
            // Wrapped: one (vertical) bar.
            state.wrap = Some(true);
            state.text_tint = engine_core::Animated::new(Color::from_rgba8(0xEE, 0xEE, 0xEE, 0xFF));
            state.bar.settings.set(ScrollProp::Show, always);
            let field = tree.insert(
                NodeKind::TextField(Box::new(state)),
                support::placed(20.0, 20.0, 200.0, 100.0),
                PaintProperties::new(Color::from_rgba8(0x30, 0x30, 0x38, 0xFF), 0.0, 1.0),
            );
            tree.add_child(root, field);
            field
        }
    };
    layout(&mut tree, root);
    if matches!(kind, Kind::TextInput) {
        // What the window's text renderer measures in its follow step: the text is taller than
        // the box, so the bar has a thumb.
        tree.set_text_field_extent(node, (180.0, 400.0), 1);
    }
    (tree, root, node)
}

/// Sets how visible the bar is and how emphasized its vertical thumb is.
fn fade(tree: &mut Tree, node: NodeId, shown: f64, level: f64) {
    let scroller = tree
        .get_mut(node)
        .unwrap()
        .kind
        .scroller_mut()
        .expect("a node with a bar");
    let bar = scroller.bar_mut();
    bar.shown.current = shown;
    bar.level[0].current = level;
}

fn case(kind: Kind) {
    let Some((device, queue)) = gpu() else {
        return;
    };
    let (mut tree, root, node) = scene(kind);
    let mut window = Window::new(&device, &queue);
    assert_eq!(
        window.frame(&device, &queue, &tree, root, true),
        Damage::Full
    );
    let mut reference = Window::new(&device, &queue);
    // Hovered, dragged, fading out, gone, and back: every step changes the bar's pixels.
    let steps = [
        (1.0, 1.0),
        (1.0, 2.0),
        (0.8, 1.0),
        (0.5, 0.0),
        (0.2, 0.0),
        (0.0, 0.0),
        (0.6, 0.5),
    ];
    let mut images = Vec::new();
    for (i, (shown, level)) in steps.into_iter().enumerate() {
        fade(&mut tree, node, shown, level);
        layout(&mut tree, root);
        let damage = window.frame(&device, &queue, &tree, root, true);
        let Damage::Rects(rects) = &damage else {
            panic!("step {i} ({kind:?}): expected damage rects, got {damage:?}");
        };
        // The bar, not the node: far below its box.
        let area: f64 = rects.iter().map(Rect::area).sum();
        assert!(
            area < BOX.area() / 4.0,
            "step {i} ({kind:?}) damaged {area} px of {}: {rects:?}",
            BOX.area()
        );
        let partial = window.pixels(&device, &queue);
        reference.frame(&device, &queue, &tree, root, false);
        let full = reference.pixels(&device, &queue);
        let differing = partial.iter().zip(&full).filter(|(a, b)| a != b).count();
        assert_eq!(
            differing, 0,
            "step {i} ({kind:?}): {differing} bytes differ between partial and full redraw \
             ({damage:?})"
        );
        images.push(full);
    }
    // The bar really is drawn when shown and gone when faded out.
    assert_ne!(
        images[0], images[5],
        "{kind:?}: the shown and the faded-out bar look alike: no bar drawn"
    );
}

#[test]
fn a_fading_scroll_view_bar_redraws_like_a_full_redraw() {
    case(Kind::ScrollView { track: false });
}

#[test]
fn a_fading_scroll_view_bar_with_a_track_redraws_like_a_full_redraw() {
    case(Kind::ScrollView { track: true });
}

#[test]
fn a_fading_text_input_bar_redraws_like_a_full_redraw() {
    case(Kind::TextInput);
}
