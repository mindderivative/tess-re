//! 0.5.4 (#108): `snapshot` renders a laid-out tree offscreen and returns its
//! pixels.

mod support;

use engine_core::{NodeKind, PaintProperties, Tree};
use engine_render::snapshot;
use peniko::Color;
use taffy::prelude::{AvailableSpace, Position, Rect as TaffyRect, Size, Style, auto, length};

const BG: [u8; 4] = [0x11, 0x22, 0x33, 0xFF];
const RED: [u8; 4] = [0xFF, 0x00, 0x00, 0xFF];

fn scene(w: f32, h: f32) -> (Tree, engine_core::NodeId) {
    let mut tree = Tree::new();
    let root = tree.insert(
        NodeKind::Container,
        Style {
            size: Size {
                width: length(w),
                height: length(h),
            },
            ..Default::default()
        },
        PaintProperties::new(Color::from_rgba8(BG[0], BG[1], BG[2], 255), 0.0, 1.0),
    );
    let boxed = tree.insert(
        NodeKind::Rect,
        Style {
            position: Position::Absolute,
            inset: TaffyRect {
                left: length(10.0),
                top: length(5.0),
                right: auto(),
                bottom: auto(),
            },
            size: Size {
                width: length(20.0),
                height: length(10.0),
            },
            ..Default::default()
        },
        PaintProperties::new(Color::from_rgba8(255, 0, 0, 255), 0.0, 1.0),
    );
    tree.add_child(root, boxed);
    tree.compute_layout(
        root,
        Size {
            width: AvailableSpace::Definite(w),
            height: AvailableSpace::Definite(h),
        },
    );
    (tree, root)
}

fn px(s: &engine_render::Snapshot, x: u32, y: u32) -> [u8; 4] {
    let i = ((y * s.width + x) * 4) as usize;
    [s.rgba[i], s.rgba[i + 1], s.rgba[i + 2], s.rgba[i + 3]]
}

#[test]
fn a_snapshot_has_the_trees_pixels_with_no_row_padding() {
    let (device, queue) = pollster::block_on(support::device("snapshot"));
    // 50 wide: 200 bytes a row, which needs padding to 256 on the GPU.
    let (tree, root) = scene(50.0, 30.0);
    let s = snapshot(&device, &queue, &tree, root, 50, 30, 1.0, 0.0).unwrap();
    assert_eq!((s.width, s.height), (50, 30));
    assert_eq!(s.rgba.len(), 50 * 30 * 4);
    assert_eq!(px(&s, 0, 0), BG);
    assert_eq!(px(&s, 49, 29), BG);
    assert_eq!(px(&s, 15, 8), RED);
    assert_eq!(px(&s, 9, 8), BG);
    assert_eq!(px(&s, 30, 8), BG);
}

#[test]
fn a_snapshot_at_scale_2_is_twice_the_pixels() {
    let (device, queue) = pollster::block_on(support::device("snapshot"));
    let (tree, root) = scene(50.0, 30.0);
    let s = snapshot(&device, &queue, &tree, root, 100, 60, 2.0, 0.0).unwrap();
    assert_eq!(px(&s, 30, 16), RED);
    assert_eq!(px(&s, 19, 16), BG);
    assert_eq!(px(&s, 60, 16), BG);
}

#[test]
fn sizes_the_gpu_cannot_render_are_errors() {
    let (device, queue) = pollster::block_on(support::device("snapshot"));
    let (tree, root) = scene(50.0, 30.0);
    assert!(snapshot(&device, &queue, &tree, root, 0, 30, 1.0, 0.0).is_err());
    assert!(snapshot(&device, &queue, &tree, root, 50, 70_000, 1.0, 0.0).is_err());
}

// A node taller than the window it sits in: `snapshot_node` draws it as the whole scene.

use engine_core::{NodeId, TextAlign, TextOptions, TextState};
use engine_render::{node_pixel_size, snapshot_node};

const GREEN: [u8; 4] = [0x00, 0xFF, 0x00, 0xFF];
const BLUE: [u8; 4] = [0x00, 0x00, 0xFF, 0xFF];
const PAPER: [u8; 4] = [0xEE, 0xEE, 0xEE, 0xFF];

fn stripe(tree: &mut Tree, parent: NodeId, top: f32, color: [u8; 4]) {
    let id = tree.insert(
        NodeKind::Rect,
        Style {
            position: Position::Absolute,
            inset: TaffyRect {
                left: length(0.0),
                top: length(top),
                right: auto(),
                bottom: auto(),
            },
            size: Size {
                width: length(40.0),
                height: length(10.0),
            },
            ..Default::default()
        },
        PaintProperties::new(
            Color::from_rgba8(color[0], color[1], color[2], 255),
            0.0,
            1.0,
        ),
    );
    tree.add_child(parent, id);
}

/// A 50 x 30 window whose one child is a 40 x 300 "page" at (5, 5), far taller than the window:
/// stripes at 0, 100 and 290, and a line of text across the 128 row (a tile seam at 64 rows).
fn tall() -> (Tree, NodeId, NodeId) {
    let (mut tree, root) = scene(50.0, 30.0);
    let page = tree.insert(
        NodeKind::Container,
        Style {
            position: Position::Absolute,
            inset: TaffyRect {
                left: length(5.0),
                top: length(5.0),
                right: auto(),
                bottom: auto(),
            },
            size: Size {
                width: length(40.0),
                height: length(300.0),
            },
            ..Default::default()
        },
        PaintProperties::new(
            Color::from_rgba8(PAPER[0], PAPER[1], PAPER[2], 255),
            0.0,
            1.0,
        ),
    );
    tree.add_child(root, page);
    stripe(&mut tree, page, 0.0, RED);
    stripe(&mut tree, page, 100.0, GREEN);
    stripe(&mut tree, page, 290.0, BLUE);
    let text = tree.insert(
        NodeKind::Text(TextState {
            content: "Seam".to_string(),
            font_family: "Roboto".to_string(),
            font_weight: 400.0,
            font_size: 20.0,
            align: TextAlign::Start,
            line_height: None,
            options: TextOptions::default(),
        }),
        Style {
            position: Position::Absolute,
            inset: TaffyRect {
                left: length(2.0),
                top: length(118.0),
                right: auto(),
                bottom: auto(),
            },
            size: Size {
                width: length(36.0),
                height: length(24.0),
            },
            ..Default::default()
        },
        PaintProperties::new(Color::from_rgba8(0, 0, 0, 255), 0.0, 1.0),
    );
    tree.add_child(page, text);
    tree.compute_layout(
        root,
        Size {
            width: AvailableSpace::Definite(50.0),
            height: AvailableSpace::Definite(30.0),
        },
    );
    (tree, root, page)
}

#[test]
fn a_node_taller_than_the_window_is_drawn_whole_at_its_own_size() {
    let (device, queue) = pollster::block_on(support::device("snapshot"));
    let (tree, _, page) = tall();
    assert_eq!(node_pixel_size(&tree, page, 1.0), Some((40, 300)));
    let s = snapshot_node(&device, &queue, &tree, page, 1.0, 0.0, false, 0..300, None).unwrap();
    assert_eq!((s.width, s.height), (40, 300));
    assert_eq!(s.rgba.len(), 40 * 300 * 4);
    // The node is the whole scene: its own corner is the image's, not the window's (5, 5).
    assert_eq!(px(&s, 0, 0), RED);
    assert_eq!(px(&s, 39, 9), RED);
    assert_eq!(px(&s, 20, 50), PAPER);
    assert_eq!(px(&s, 20, 105), GREEN);
    // Far below the window's 30 rows.
    assert_eq!(px(&s, 20, 295), BLUE);
}

#[test]
fn tiles_stitch_to_exactly_the_one_piece_render() {
    let (device, queue) = pollster::block_on(support::device("snapshot"));
    let (tree, _, page) = tall();
    for scale in [1.0, 1.5] {
        let (_, h) = node_pixel_size(&tree, page, scale).unwrap();
        let whole =
            snapshot_node(&device, &queue, &tree, page, scale, 0.0, false, 0..h, None).unwrap();
        // Tiles that don't divide the height, with a seam through the text.
        for tile in [64, 97] {
            let tiled = snapshot_node(
                &device,
                &queue,
                &tree,
                page,
                scale,
                0.0,
                false,
                0..h,
                Some(tile),
            )
            .unwrap();
            assert_eq!(
                (tiled.width, tiled.height),
                (whole.width, whole.height),
                "scale {scale}, tile {tile}"
            );
            assert!(
                tiled.rgba == whole.rgba,
                "scale {scale}, tile {tile}: the stitched image differs from the one-piece render"
            );
        }
    }
    // The text really is there to be compared.
    let s = snapshot_node(&device, &queue, &tree, page, 1.0, 0.0, false, 0..300, None).unwrap();
    let ink = (118..142).any(|y| (0..40).any(|x| px(&s, x, y) != PAPER));
    assert!(ink, "the text line draws something");
}

#[test]
fn a_row_range_is_that_part_of_the_whole_node() {
    let (device, queue) = pollster::block_on(support::device("snapshot"));
    let (tree, _, page) = tall();
    let whole = snapshot_node(&device, &queue, &tree, page, 1.0, 0.0, false, 0..300, None).unwrap();
    let part = snapshot_node(
        &device,
        &queue,
        &tree,
        page,
        1.0,
        0.0,
        false,
        100..130,
        None,
    )
    .unwrap();
    assert_eq!((part.width, part.height), (40, 30));
    assert!(part.rgba[..] == whole.rgba[100 * 160..130 * 160]);
}

#[test]
fn bad_rows_and_missing_nodes_are_errors() {
    let (device, queue) = pollster::block_on(support::device("snapshot"));
    let (tree, _, page) = tall();
    let try_rows = |rows: std::ops::Range<u32>| {
        snapshot_node(&device, &queue, &tree, page, 1.0, 0.0, false, rows, None)
    };
    assert!(try_rows(0..0).is_err());
    assert!(try_rows(0..301).is_err());
    assert!(try_rows(299..300).is_ok());
}
