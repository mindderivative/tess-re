//! The images of a text input's inline nodes are painted in their boxes: at the rectangle
//! `field_inline_rects` gives (single line, wrapped, chunked and scrolled), cut to the input's
//! box, and a partial redraw after an edit or a change of image is pixel for pixel a full one,
//! with `style_spans` on the text too.
//!
//! GPU test; needs a wgpu adapter (CI runs it on lavapipe).

use engine_core::{
    FieldSpan, INLINE_NODE_CHAR, InlineNode, NodeId, NodeKind, PaintProperties, TextFieldState,
    Tree,
};
use engine_render::{Damage, TextPlacement, TextRenderer, WindowRenderer};
use peniko::Color;
use peniko::kurbo::Rect;
use taffy::prelude::{AvailableSpace, Size, Style, length};

mod support;

use support::{Frame, SIZE, close, layout, placed, scene};

const GREEN: [u8; 4] = [0x00, 0xFF, 0x00, 0xFF];
const BLUE: [u8; 4] = [0x00, 0x00, 0xFF, 0xFF];

fn image(color: [u8; 4]) -> peniko::ImageData {
    peniko::ImageData {
        data: peniko::Blob::from(color.repeat(4)),
        format: peniko::ImageFormat::Rgba8,
        alpha_type: peniko::ImageAlphaType::Alpha,
        width: 2,
        height: 2,
    }
}

/// An input holding `content`, each U+FFFC of which is a `width` x `height` green node.
fn input(content: &str, multiline: bool, width: f32, height: f32) -> TextFieldState {
    let mut state = TextFieldState::new(content.to_string(), "Roboto", 400.0, 12.0);
    state.multiline = multiline;
    state.wrap = multiline.then_some(true);
    state.text_tint = engine_core::Animated::new(Color::from_rgba8(0xEE, 0xEE, 0xEE, 0xFF));
    let green = image(GREEN);
    state.edit_hooks(|hooks| {
        hooks.inline_nodes = content
            .match_indices(INLINE_NODE_CHAR)
            .map(|(offset, _)| InlineNode {
                offset,
                image: green.clone(),
                width,
                height,
                alt: String::new(),
            })
            .collect();
    });
    state
}

fn add(tree: &mut Tree, root: NodeId, state: TextFieldState, at: Rect) -> NodeId {
    let field = tree.insert(
        NodeKind::TextField(Box::new(state)),
        placed(
            at.x0 as f32,
            at.y0 as f32,
            at.width() as f32,
            at.height() as f32,
        ),
        PaintProperties::new(Color::from_rgba8(0, 0, 0, 0), 0.0, 1.0),
    );
    tree.add_child(root, field);
    field
}

/// The rectangles of the nodes' images on the screen, as `field_inline_rects` gives them for an
/// input at `at`.
fn screen_rects(state: &TextFieldState, at: Rect) -> Vec<Rect> {
    let placement = TextPlacement {
        x: -state.horizontal_scroll_offset.current,
        y: -state.scroll_offset.current,
        max_width: at.width() as f32,
        color: Color::TRANSPARENT,
        box_height: Some(at.height() as f32),
    };
    TextRenderer::new()
        .field_inline_rects(state, placement)
        .into_iter()
        .map(|(_, rect)| rect + peniko::kurbo::Vec2::new(at.x0, at.y0))
        .collect()
}

/// Every pixel well inside `shown` (the part of an image's rectangle the input shows) is green,
/// and no pixel of the frame outside all of them is.
fn assert_green_exactly_in(frame: &Frame, shown: &[Rect], what: &str) {
    for y in 0..u32::from(SIZE) {
        for x in 0..u32::from(SIZE) {
            let pixel = Rect::new(x.into(), y.into(), f64::from(x) + 1.0, f64::from(y) + 1.0);
            let green = close(frame.at(x, y), GREEN, 8);
            let inside = shown.iter().any(|r| {
                pixel.x0 >= r.x0 + 1.0
                    && pixel.x1 <= r.x1 - 1.0
                    && pixel.y0 >= r.y0 + 1.0
                    && pixel.y1 <= r.y1 - 1.0
            });
            let near = shown.iter().any(|r| r.inflate(1.0, 1.0).overlaps(pixel));
            assert!(
                !inside || green,
                "{what}: ({x}, {y}) is not the image: {shown:?}"
            );
            assert!(
                near || !green,
                "{what}: ({x}, {y}) is outside the image: {shown:?}"
            );
        }
    }
}

fn paints(state: TextFieldState, at: Rect, what: &str) {
    let rects = screen_rects(&state, at);
    let shown: Vec<Rect> = rects
        .iter()
        .map(|r| r.intersect(at))
        .filter(|r| r.width() > 2.0 && r.height() > 2.0)
        .collect();
    assert!(!shown.is_empty(), "{what}: nothing to see: {rects:?}");
    let (mut tree, root) = scene();
    add(&mut tree, root, state, at);
    layout(&mut tree, root);
    let frame = pollster::block_on(Frame::of(&tree, root));
    assert_green_exactly_in(&frame, &shown, what);
}

#[test]
fn an_image_is_painted_in_its_box() {
    let at = Rect::new(10.0, 10.0, 90.0, 90.0);
    paints(input("ab\u{FFFC}cd", false, 16.0, 16.0), at, "single line");
    paints(
        input("aaaa bbbb \u{FFFC} cc", true, 40.0, 20.0),
        at,
        "wrapped",
    );
    paints(
        input("one\n\u{FFFC} two\nthree \u{FFFC}\n", true, 16.0, 14.0),
        at,
        "several lines",
    );
}

/// An image partly scrolled out, or larger than the input's box, shows only inside it.
#[test]
fn an_image_is_cut_to_the_input() {
    let at = Rect::new(20.0, 30.0, 80.0, 70.0);
    let mut scrolled = input("\u{FFFC}\nb\nc\nd\ne", true, 20.0, 30.0);
    scrolled.scroll_offset.current = 15.0;
    paints(scrolled, at, "scrolled");
    // A single line that neither scrolls nor clips its text still cuts its images.
    paints(
        input("\u{FFFC}", false, 30.0, 40.0),
        Rect::new(20.0, 40.0, 80.0, 56.0),
        "taller than the input",
    );
}

/// The height of the window the partial redraws are judged in. Damage over half of a window
/// redraws all of it, so the window is well over twice what the rows of an edit cover.
const TALL: u16 = 300;

struct Window {
    renderer: WindowRenderer,
    surface: wgpu::Texture,
    view: wgpu::TextureView,
}

impl Window {
    fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Self {
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let surface = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("stand-in swapchain image"),
            size: wgpu::Extent3d {
                width: u32::from(SIZE),
                height: u32::from(TALL),
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::COPY_DST
                | wgpu::TextureUsages::COPY_SRC
                | wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        let view = surface.create_view(&wgpu::TextureViewDescriptor::default());
        Self {
            renderer: WindowRenderer::new(
                device,
                queue,
                format,
                u32::from(SIZE),
                u32::from(TALL),
                true,
            ),
            surface,
            view,
        }
    }

    fn frame(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        tree: &Tree,
        root: NodeId,
        partial: bool,
    ) -> (Damage, Vec<u8>) {
        let damage = self
            .renderer
            .prepare(tree, root, SIZE, TALL, partial, device, queue);
        let mut encoder =
            device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
        self.renderer.draw(
            tree,
            root,
            SIZE,
            TALL,
            &damage,
            device,
            queue,
            &mut encoder,
            &self.surface,
            &self.view,
        );
        queue.submit([encoder.finish()]);
        (damage, support::read_texture(device, queue, &self.surface))
    }
}

/// A color, and in turn a weight, an underline and a strikethrough, on each word, the box's
/// character among them.
fn styled(text: &str) -> Vec<FieldSpan> {
    let mut spans = Vec::new();
    let mut at = 0;
    for (i, word) in text.split([' ', '\n']).enumerate() {
        if !word.is_empty() {
            spans.push(FieldSpan {
                range: at..at + word.len(),
                color: Some(Color::from_rgba8(0xE0, 0x6C, 0x75, 0xFF)),
                weight: (i % 3 == 0).then_some(700.0),
                underline: i % 3 == 1,
                strikethrough: i % 3 == 2,
                ..FieldSpan::default()
            });
        }
        at += word.len() + 1;
    }
    spans
}

fn restyle(state: &mut TextFieldState) {
    let spans = styled(&state.content);
    state.edit_hooks(|hooks| hooks.style_spans = spans);
}

/// Edits next to a box, and changes of the box itself, redraw as a full redraw does; an edit
/// that keeps the rows damages only some of them.
#[test]
fn a_partial_redraw_of_an_input_with_images_is_a_full_one() {
    partial_redraws(false);
}

#[test]
fn a_partial_redraw_of_a_styled_input_with_images_is_a_full_one() {
    partial_redraws(true);
}

fn partial_redraws(with_spans: bool) {
    let (device, queue) = pollster::block_on(support::device("inline image damage test"));
    let mut tree = Tree::new();
    let window_size = Size {
        width: length(f32::from(SIZE)),
        height: length(f32::from(TALL)),
    };
    let root = tree.insert(
        NodeKind::Container,
        Style {
            size: window_size,
            ..Default::default()
        },
        PaintProperties::new(support::BACKGROUND, 0.0, 1.0),
    );
    let mut state = input("aa\nbb \u{FFFC} \ncc\ndd\nee\nff", true, 14.0, 12.0);
    state.cursor = 3;
    if with_spans {
        restyle(&mut state);
    }
    let at = Rect::new(2.0, 2.0, 98.0, 202.0);
    let field = add(&mut tree, root, state, at);
    tree.set_focus_to(field);
    let lay_out = |tree: &mut Tree| {
        tree.compute_layout(
            root,
            Size {
                width: AvailableSpace::Definite(f32::from(SIZE)),
                height: AvailableSpace::Definite(f32::from(TALL)),
            },
        );
    };
    lay_out(&mut tree);
    let mut window = Window::new(&device, &queue);
    let mut reference = Window::new(&device, &queue);
    window.frame(&device, &queue, &tree, root, true);

    // (name, whether it is an edit of the text that keeps the rows, then only some of them are
    // to be damaged; the edit)
    type Edit = Box<dyn Fn(&mut TextFieldState)>;
    let mut steps: Vec<(&str, bool, Edit)> = vec![
        (
            "type before the box",
            true,
            Box::new(|s| {
                s.splice(3..3, "x");
                s.cursor = 4;
            }),
        ),
        (
            "type after the box",
            true,
            Box::new(|s| {
                let after = s.content.find(INLINE_NODE_CHAR).unwrap() + INLINE_NODE_CHAR.len_utf8();
                s.splice(after..after, "y");
                s.cursor = after + 1;
            }),
        ),
    ];
    if with_spans {
        steps.push((
            "recolor the ranges",
            false,
            Box::new(|s| {
                s.edit_hooks(|hooks| {
                    for span in &mut hooks.style_spans {
                        span.color = Some(Color::from_rgba8(0x61, 0xAF, 0xEF, 0xFF));
                    }
                });
            }),
        ));
    }
    let changes_of_the_box: Vec<(&str, bool, Edit)> = vec![
        (
            "another image",
            false,
            Box::new(|s| s.edit_hooks(|h| h.inline_nodes[0].image = image(BLUE))),
        ),
        (
            "a larger box",
            false,
            Box::new(|s| s.edit_hooks(|h| h.inline_nodes[0].height = 24.0)),
        ),
        (
            "delete the node",
            false,
            Box::new(|s| {
                let at = s.content.find(INLINE_NODE_CHAR).unwrap();
                s.splice(at..at + INLINE_NODE_CHAR.len_utf8(), "");
                s.cursor = at;
            }),
        ),
    ];
    steps.extend(changes_of_the_box);
    for (name, keeps_rows, change) in &steps {
        if let NodeKind::TextField(state) = &mut tree.get_mut(field).unwrap().kind {
            change(state);
            // The app gives its ranges anew after an edit of the text.
            if with_spans && *keeps_rows {
                restyle(state);
            }
        }
        lay_out(&mut tree);
        let (damage, partial) = window.frame(&device, &queue, &tree, root, true);
        let (_, full) = reference.frame(&device, &queue, &tree, root, false);
        let differing = partial.iter().zip(&full).filter(|(a, b)| a != b).count();
        assert_eq!(
            differing, 0,
            "{name}: {differing} bytes differ between partial and full redraw ({damage:?})"
        );
        if *keeps_rows {
            let Damage::Rects(rects) = &damage else {
                panic!("{name}: expected damage rects, got {damage:?}");
            };
            let damaged: f64 = rects.iter().map(Rect::area).sum();
            assert!(
                damaged < at.area() * 0.6,
                "{name}: damaged {damaged} px of {}: {rects:?}",
                at.area()
            );
        }
    }
}
