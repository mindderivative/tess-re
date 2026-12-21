//! What the damage tracker (and so every fingerprint the renderer keeps for a node) knows of a
//! `secret_input`: the bullets, which follow the character count and nothing else. CPU only.

use std::time::Instant;

use engine_core::secret::SecretText;
use engine_core::{NodeId, NodeKind, PaintProperties, TextFieldState, Tree};
use engine_render::{Damage, DamageTracker, TextRenderer};
use peniko::Color;
use taffy::prelude::{AvailableSpace, Size, Style, length};

fn scene() -> (Tree, NodeId, NodeId) {
    let mut tree = Tree::new();
    let field = tree.insert(
        NodeKind::TextField(Box::new(TextFieldState::new_secret("Roboto", 400.0, 16.0))),
        Style {
            size: Size {
                width: length(200.0),
                height: length(40.0),
            },
            ..Default::default()
        },
        PaintProperties::new(Color::from_rgba8(0, 0, 0, 255), 0.0, 1.0),
    );
    let root = tree.insert(
        NodeKind::Container,
        Style {
            size: Size {
                width: length(400.0),
                height: length(300.0),
            },
            ..Default::default()
        },
        PaintProperties::new(Color::from_rgba8(0x40, 0x40, 0x40, 255), 0.0, 1.0),
    );
    tree.add_child(root, field);
    tree.set_focus_to(field);
    (tree, root, field)
}

fn type_str(tree: &mut Tree, text: &str) {
    for c in text.chars() {
        tree.secret_text(SecretText::from_char(c), Instant::now());
    }
}

fn frame(
    tree: &mut Tree,
    root: NodeId,
    tracker: &mut DamageTracker,
    text: &mut TextRenderer,
) -> Damage {
    tree.compute_layout(
        root,
        Size {
            width: AvailableSpace::Definite(400.0),
            height: AvailableSpace::Definite(300.0),
        },
    );
    tracker.damage(tree, root, 400, 300, text)
}

#[test]
fn a_different_password_of_the_same_length_paints_and_fingerprints_the_same() {
    let (mut tree, root, field) = scene();
    let (mut tracker, mut text) = (DamageTracker::new(), TextRenderer::new());
    type_str(&mut tree, "hunter2xyz");
    assert_eq!(
        frame(&mut tree, root, &mut tracker, &mut text),
        Damage::Full
    );
    assert_eq!(
        frame(&mut tree, root, &mut tracker, &mut text),
        Damage::None
    );

    // The same count of other characters: no frame has anything to redraw.
    tree.clear_secret(field);
    type_str(&mut tree, "S3NTINEL-p");
    assert_eq!(
        frame(&mut tree, root, &mut tracker, &mut text),
        Damage::None,
        "the damage fingerprint does not depend on which characters were typed"
    );

    // One more character is a change.
    type_str(&mut tree, "w");
    assert_ne!(
        frame(&mut tree, root, &mut tracker, &mut text),
        Damage::None
    );
}
