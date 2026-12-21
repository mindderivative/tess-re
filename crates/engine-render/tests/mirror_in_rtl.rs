//! `mirror_in_rtl`: a node under a right-to-left direction paints flipped left to right about
//! its own center, through the same transform path as `scale` and `rotation_deg`. A
//! right-pointing triangle, mirrored in rtl, is the left-pointing one drawn by hand; with the
//! property off, or in ltr, a frame is what it was. Skips without a GPU adapter (CI has one).

mod support;
use support::*;

use engine_core::{Direction, NodeId, NodeKind, PaintProperties, PathData, PathState, Tree};

/// The triangle's box: 40x40 at (10, 30), so it is centered on x = 30.
fn triangle(tree: &mut Tree, root: NodeId, svg: &str) -> NodeId {
    let id = tree.insert(
        NodeKind::Path(PathState::new(PathData::from_svg(svg).unwrap())),
        placed(10.0, 30.0, 40.0, 40.0),
        PaintProperties::new(RED, 0.0, 1.0),
    );
    tree.add_child(root, id);
    if let NodeKind::Path(state) = &mut tree.get_mut(id).unwrap().kind {
        state.view_box = Some(peniko::kurbo::Rect::new(0.0, 0.0, 10.0, 10.0));
    }
    id
}

const POINTS_RIGHT: &str = "M0,0 L10,5 L0,10 Z";
const POINTS_LEFT: &str = "M10,0 L0,5 L10,10 Z";

async fn frame_of(svg: &str, direction: Direction, mirror: bool) -> Frame {
    let (mut tree, root) = scene();
    let id = triangle(&mut tree, root, svg);
    tree.set_direction(id, Some(direction.into()));
    tree.set_mirror_in_rtl(id, mirror);
    layout(&mut tree, root);
    Frame::of(&tree, root).await
}

fn same(a: &Frame, b: &Frame) -> bool {
    (0..u32::from(SIZE)).all(|y| (0..u32::from(SIZE)).all(|x| close(a.at(x, y), b.at(x, y), 3)))
}

#[test]
fn a_mirrored_node_in_rtl_paints_as_the_hand_flipped_shape() {
    pollster::block_on(async {
        let mirrored = frame_of(POINTS_RIGHT, Direction::RightToLeft, true).await;
        let by_hand = frame_of(POINTS_LEFT, Direction::LeftToRight, false).await;
        assert!(
            same(&mirrored, &by_hand),
            "mirrored equals the shape flipped by hand"
        );

        // The base of a left-pointing triangle is on the right: wide at x = 45, none at 15.
        assert_eq!(mirrored.at(45, 35), rgba(RED));
        assert_eq!(mirrored.at(15, 35), rgba(BACKGROUND));
    });
}

#[test]
fn without_the_property_or_in_ltr_a_frame_is_what_it_was() {
    pollster::block_on(async {
        let plain = frame_of(POINTS_RIGHT, Direction::LeftToRight, false).await;
        // The base is on the left.
        assert_eq!(plain.at(15, 35), rgba(RED));
        assert_eq!(plain.at(45, 35), rgba(BACKGROUND));

        let rtl_unmirrored = frame_of(POINTS_RIGHT, Direction::RightToLeft, false).await;
        assert!(
            same(&plain, &rtl_unmirrored),
            "rtl alone does not flip paint"
        );
        let ltr_mirrored = frame_of(POINTS_RIGHT, Direction::LeftToRight, true).await;
        assert!(same(&plain, &ltr_mirrored), "the property is inert in ltr");
    });
}
