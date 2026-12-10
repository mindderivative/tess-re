//! Perf (F10): a terminal cursor's blink damages only the cursor's cell, and redrawing just that
//! rect over the kept frame gives exactly the pixels of a full redraw, in both phases, for every
//! cursor shape, over colored cells, with a selection, and after the terminal's content or cursor
//! moved. Each case focuses a terminal, draws a first frame in full, then flips `caret_on` several
//! times, each time through the app's own frame sequence (`WindowRenderer::prepare` then `draw`)
//! and compares the window's image byte for byte with a fresh full render of the same tree.
//!
//! A case cannot pass vacuously: the damage of a blink must be `Rects` of a small area (not
//! `Full`, not `None`), and the two phases' images must differ (the cursor really is drawn and
//! erased).
//!
//! GPU test; needs a wgpu adapter (CI runs it on lavapipe). Without one it prints a message and
//! passes. CI also sets `TESS_RE_DAMAGE_VERIFY`, which checks the damage walk against a full one.

use std::time::Instant;

use engine_core::{
    CaretShape, CellColor, NodeId, NodeKind, PaintProperties, TerminalState, Tree, UnfocusedCursor,
};
use engine_render::{Damage, MONOSPACE_FONT_FAMILY, WindowRenderer};
use peniko::Color;
use peniko::kurbo::Rect;
use taffy::prelude::{AvailableSpace, Size, Style, length};

mod support;

const W: u16 = 240;
const H: u16 = 160;
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
/// The terminal's box, from `support::placed(20, 20, 200, 100)`.
const BOX: Rect = Rect::new(20.0, 20.0, 220.0, 120.0);
const COLS: u16 = 16;
const ROWS: u16 = 5;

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
        eprintln!("terminal_blink_partial: no wgpu adapter available, skipping");
        return None;
    }
    Some(pollster::block_on(support::device(
        "terminal blink partial test device",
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

fn terminal(tree: &mut Tree, term: NodeId) -> &mut TerminalState {
    match &mut tree.get_mut(term).unwrap().kind {
        NodeKind::Terminal(state) => state,
        _ => unreachable!("the terminal"),
    }
}

/// A terminal in a window with a cursor of `shape` and `width` at row 2, column 5, over cells
/// that hold text in three colors, a colored background and a bold, an inverse and an underlined
/// run, so that the cursor covers glyphs, a background and the line of an underline.
struct Setup {
    tree: Tree,
    root: NodeId,
    term: NodeId,
}

fn setup(shape: CaretShape, width: f32, selection: bool) -> Setup {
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
    let mut state = TerminalState::new(COLS, ROWS, MONOSPACE_FONT_FAMILY, 12.0);
    let colors = [
        CellColor::Rgb(Color::from_rgba8(0xEE, 0xEE, 0xEE, 0xFF)),
        CellColor::Rgb(Color::from_rgba8(0xFF, 0x60, 0x60, 0xFF)),
        CellColor::Rgb(Color::from_rgba8(0x60, 0xD0, 0xFF, 0xFF)),
    ];
    for (i, cell) in state.cells.iter_mut().enumerate() {
        cell.ch = char::from(b'a' + (i % 26) as u8);
        cell.fg = colors[i / 3 % 3];
        cell.bold = i % 7 == 0;
        cell.underline = i % 11 == 0;
        cell.inverse = i % 13 == 0;
        if i % 5 == 0 {
            cell.bg = CellColor::Rgb(Color::from_rgba8(0x30, 0x40, 0x80, 0xFF));
        }
    }
    state.cursor_row = 2;
    state.cursor_col = 5;
    state.caret_shape = shape;
    state.caret_width = width;
    if selection {
        state.selection_start = Some((1, 3));
        state.selection_end = Some((3, 9));
    }
    let term = tree.insert(
        NodeKind::Terminal(Box::new(state)),
        support::placed(20.0, 20.0, 200.0, 100.0),
        PaintProperties::new(Color::from_rgba8(0x30, 0x30, 0x38, 0xFF), 0.0, 1.0),
    );
    tree.add_child(root, term);
    tree.set_focus_to(term);
    layout(&mut tree, root);
    Setup { tree, root, term }
}

/// Redraws `tree` as a partial redraw and as a full one and compares them. Returns the damage,
/// and the full image.
fn compare(
    what: &str,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    tree: &Tree,
    root: NodeId,
    window: &mut Window,
    reference: &mut Window,
) -> (Damage, Vec<u8>) {
    let damage = window.frame(device, queue, tree, root, true);
    let partial = window.pixels(device, queue);
    reference.frame(device, queue, tree, root, false);
    let full = reference.pixels(device, queue);
    let differing = partial.iter().zip(&full).filter(|(a, b)| a != b).count();
    assert_eq!(
        differing, 0,
        "{what}: {differing} bytes differ between partial and full redraw ({damage:?})"
    );
    (damage, full)
}

/// `blinks` flips of the cursor, each compared; `between` runs before each flip with its index
/// (it may change the terminal, which is then compared in a frame of its own first).
fn case(
    shape: CaretShape,
    width: f32,
    selection: bool,
    between: impl Fn(usize, &mut TerminalState) -> bool,
) {
    let Some((device, queue)) = gpu() else {
        return;
    };
    let Setup {
        mut tree,
        root,
        term,
    } = setup(shape, width, selection);
    let mut window = Window::new(&device, &queue);
    assert_eq!(
        window.frame(&device, &queue, &tree, root, true),
        Damage::Full
    );
    let mut reference = Window::new(&device, &queue);
    let started = Instant::now();
    let mut seen = Vec::new();
    for i in 0..8 {
        if between(i, terminal(&mut tree, term)) {
            layout(&mut tree, root);
            let what = format!("change {i} ({shape:?}, width {width}, selection {selection})");
            let (damage, _) = compare(
                &what,
                &device,
                &queue,
                &tree,
                root,
                &mut window,
                &mut reference,
            );
            assert_ne!(damage, Damage::None, "{what}: a change must be drawn");
        }
        let on = i % 2 == 1;
        terminal(&mut tree, term).caret_on = on;
        layout(&mut tree, root);
        let what = format!("blink {i} ({shape:?}, width {width}, selection {selection})");
        let (damage, full) = compare(
            &what,
            &device,
            &queue,
            &tree,
            root,
            &mut window,
            &mut reference,
        );
        let Damage::Rects(rects) = &damage else {
            panic!("{what}: expected damage rects, got {damage:?}");
        };
        // The cursor's cell, not the terminal: far below its box.
        let area: f64 = rects.iter().map(Rect::area).sum();
        assert!(
            area < BOX.area() / 8.0,
            "{what} damaged {area} px of {}: {rects:?}",
            BOX.area()
        );
        seen.push((on, full));
    }
    // The cursor really is drawn when on and gone when off.
    let on = seen.iter().find(|(on, _)| *on).unwrap();
    let off = seen.iter().find(|(on, _)| !*on).unwrap();
    assert_ne!(on.1, off.1, "the two phases look alike: no cursor drawn");
    eprintln!(
        "terminal_blink_partial {shape:?} selection {selection}: 8 blinks in {:?}",
        started.elapsed()
    );
}

fn nothing(_: usize, _: &mut TerminalState) -> bool {
    false
}

#[test]
fn a_block_cursor_redraws_like_a_full_redraw() {
    case(CaretShape::Block, 1.5, false, nothing);
}

#[test]
fn a_bar_cursor_redraws_like_a_full_redraw() {
    case(CaretShape::Bar, 1.5, false, nothing);
}

#[test]
fn a_wide_bar_cursor_redraws_like_a_full_redraw() {
    case(CaretShape::Bar, 6.0, false, nothing);
}

#[test]
fn an_underline_cursor_redraws_like_a_full_redraw() {
    case(CaretShape::Underline, 3.0, false, nothing);
}

#[test]
fn a_block_cursor_over_a_selection_redraws_like_a_full_redraw() {
    case(CaretShape::Block, 1.5, true, nothing);
}

#[test]
fn an_underline_cursor_over_a_selection_redraws_like_a_full_redraw() {
    case(CaretShape::Underline, 3.0, true, nothing);
}

#[test]
fn a_cursor_blinks_like_a_full_redraw_after_the_terminal_writes_and_the_cursor_moves() {
    // Every other flip, the grid is written to (a cell's character and color) and the cursor
    // moves, so a blink is judged against the cursor's rect of the state it follows.
    case(CaretShape::Block, 1.5, false, |i, state| {
        if i % 2 == 0 {
            state.cells[usize::from(COLS) * 2 + 5].ch = char::from(b'A' + i as u8);
            state.cells[0].fg = CellColor::Rgb(Color::from_rgba8(0xFF, 0xFF, 0x00, 0xFF));
            state.cursor_col = 4 + (i % 4) as u16;
            state.cursor_row = 1 + (i % 3) as u16;
            true
        } else {
            false
        }
    });
}

#[test]
fn a_cursor_blinks_like_a_full_redraw_when_the_view_is_scrolled_into_the_history() {
    // Scrolled back: a blink is not judged to be only the cursor's, and the whole terminal is
    // redrawn (case() would reject that damage as too large), so this checks the pixels alone.
    let Some((device, queue)) = gpu() else {
        return;
    };
    let Setup {
        mut tree,
        root,
        term,
    } = setup(CaretShape::Block, 1.5, false);
    terminal(&mut tree, term).set_history(10, 4);
    layout(&mut tree, root);
    let mut window = Window::new(&device, &queue);
    window.frame(&device, &queue, &tree, root, true);
    let mut reference = Window::new(&device, &queue);
    for i in 0..4 {
        terminal(&mut tree, term).caret_on = i % 2 == 1;
        layout(&mut tree, root);
        compare(
            &format!("history blink {i}"),
            &device,
            &queue,
            &tree,
            root,
            &mut window,
            &mut reference,
        );
    }
}

#[test]
fn an_unfocused_terminals_cursor_does_not_blink_and_draws_like_a_full_redraw() {
    let Some((device, queue)) = gpu() else {
        return;
    };
    for outline in [false, true] {
        let Setup {
            mut tree,
            root,
            term,
        } = setup(CaretShape::Block, 1.5, false);
        tree.clear_focus();
        terminal(&mut tree, term).caret_unfocused = if outline {
            UnfocusedCursor::Outline
        } else {
            UnfocusedCursor::Hidden
        };
        layout(&mut tree, root);
        let mut window = Window::new(&device, &queue);
        window.frame(&device, &queue, &tree, root, true);
        let mut reference = Window::new(&device, &queue);
        for i in 0..4 {
            terminal(&mut tree, term).caret_on = i % 2 == 1;
            layout(&mut tree, root);
            let (damage, _) = compare(
                &format!("unfocused blink {i}, outline {outline}"),
                &device,
                &queue,
                &tree,
                root,
                &mut window,
                &mut reference,
            );
            // The phase is not drawn without focus: nothing changes.
            assert_eq!(
                damage,
                Damage::None,
                "unfocused blink {i}, outline {outline}"
            );
        }
    }
}
