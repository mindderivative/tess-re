//! The `secret_input` through `Tree`: what a typed character, a key, a clock and a submit do,
//! and what no path shows of the password.

use std::io::Read;
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;
use std::time::{Duration, Instant};

use engine_core::secret::{FOCUS_LOST_WIPE, IDLE_WIPE, SecretText, SubmitSink};
use engine_core::{
    AccessNodeData, DispatchOutcome, InputEvent, Key, NodeId, NodeKind, PaintProperties, Role,
    TextFieldState, Tree,
};
use peniko::Color;
use taffy::prelude::{AvailableSpace, Size, Style, length};

const SENTINEL: &str = "S3NTINEL-pw";

fn node(tree: &mut Tree, kind: NodeKind) -> NodeId {
    tree.insert(
        kind,
        Style {
            size: Size {
                width: length(200.0),
                height: length(40.0),
            },
            ..Default::default()
        },
        PaintProperties::new(Color::from_rgba8(0, 0, 0, 255), 0.0, 1.0),
    )
}

/// A root with a secret input (focused) and a plain text input.
fn scene() -> (Tree, NodeId, NodeId, NodeId) {
    let mut tree = Tree::new();
    let secret = node(
        &mut tree,
        NodeKind::TextField(Box::new(TextFieldState::new_secret("Roboto", 400.0, 14.0))),
    );
    let plain = node(
        &mut tree,
        NodeKind::TextField(Box::new(TextFieldState::new("", "Roboto", 400.0, 14.0))),
    );
    let root = node(&mut tree, NodeKind::Container);
    tree.add_child(root, secret);
    tree.add_child(root, plain);
    tree.set_access(secret, AccessNodeData::new(Role::TextInput));
    tree.compute_layout(
        root,
        Size {
            width: AvailableSpace::Definite(400.0),
            height: AvailableSpace::Definite(300.0),
        },
    );
    tree.set_focus_to(secret);
    (tree, root, secret, plain)
}

fn state(tree: &Tree, id: NodeId) -> &TextFieldState {
    match &tree.get(id).unwrap().kind {
        NodeKind::TextField(state) => state,
        _ => unreachable!(),
    }
}

fn type_str(tree: &mut Tree, text: &str, now: Instant) {
    for c in text.chars() {
        tree.secret_text(SecretText::from_char(c), now);
    }
}

fn key(tree: &mut Tree, root: NodeId, key: Key) -> DispatchOutcome {
    tree.dispatch(
        root,
        InputEvent::KeyPressed { key, shift: false },
        Instant::now(),
    )
}

#[test]
fn a_typed_character_shows_as_a_bullet_and_reports_only_a_length() {
    let (mut tree, _root, secret, _) = scene();
    let outcome = tree.secret_text(SecretText::from_char('a'), Instant::now());
    assert_eq!(
        outcome,
        DispatchOutcome::SecretEdited {
            node: secret,
            length: 1
        }
    );
    type_str(&mut tree, "bc", Instant::now());
    assert_eq!(&*state(&tree, secret).content, "\u{2022}\u{2022}\u{2022}");
    assert_eq!(state(&tree, secret).cursor, 9);
    assert_eq!(tree.secret_length(secret), Some(3));
    assert_eq!(tree.get(secret).unwrap().kind.name(), "secret_input");
}

#[test]
fn text_from_anywhere_else_is_refused() {
    let (mut tree, root, secret, plain) = scene();
    type_str(&mut tree, "ab", Instant::now());
    let before = state(&tree, secret).content.to_string();
    for event in [
        InputEvent::TextInput("x".into()),
        InputEvent::ImePreedit("x".into(), None),
        InputEvent::Copy,
        InputEvent::Cut,
        InputEvent::PasteRequested,
        InputEvent::ControlChar('a'),
    ] {
        assert!(tree.focused_secret_swallows(&event));
        tree.dispatch(root, event, Instant::now());
        assert_eq!(
            *state(&tree, secret).content,
            before,
            "nothing edits the bullets"
        );
    }
    assert!(tree.focused_secret_swallows(&InputEvent::Key {
        name: "q".into(),
        pressed: true,
        repeat: false,
    }));
    // A named key is not text.
    assert!(!tree.focused_secret_swallows(&InputEvent::Key {
        name: "backspace".into(),
        pressed: true,
        repeat: false,
    }));
    // Space is a key press, and does nothing here.
    key(&mut tree, root, Key::Space);
    assert_eq!(*state(&tree, secret).content, before);
    // Nothing is selectable to copy, and the engine's own edit path refuses.
    assert_eq!(tree.text_field_selected_text(secret), None);
    tree.get_mut(secret).and_then(|n| match &mut n.kind {
        NodeKind::TextField(state) => {
            state.insert(0, "oops");
            state.splice(0..3, "");
            Some(())
        }
        _ => None,
    });
    assert_eq!(*state(&tree, secret).content, before);
    // The plain input next to it still takes text.
    tree.set_focus_to(plain);
    tree.dispatch(root, InputEvent::TextInput("x".into()), Instant::now());
    assert_eq!(&*state(&tree, plain).content, "x");
}

#[test]
fn a_carrier_with_no_secret_input_in_focus_is_dropped() {
    let (mut tree, _root, secret, plain) = scene();
    tree.set_focus_to(plain);
    let outcome = tree.secret_text(SecretText::from_char('a'), Instant::now());
    assert_eq!(outcome, DispatchOutcome::None);
    assert_eq!(&*state(&tree, plain).content, "");
    assert_eq!(tree.secret_length(secret), Some(0));
}

#[test]
fn the_keys_edit_at_the_caret() {
    let (mut tree, root, secret, _) = scene();
    type_str(&mut tree, "abcd", Instant::now());
    assert_eq!(
        key(&mut tree, root, Key::Backspace),
        DispatchOutcome::SecretEdited {
            node: secret,
            length: 3
        }
    );
    key(&mut tree, root, Key::Home);
    assert_eq!(state(&tree, secret).cursor, 0);
    assert_eq!(
        key(&mut tree, root, Key::Delete),
        DispatchOutcome::SecretEdited {
            node: secret,
            length: 2
        }
    );
    assert_eq!(key(&mut tree, root, Key::Backspace), DispatchOutcome::None);
    key(&mut tree, root, Key::ArrowRight);
    assert_eq!(state(&tree, secret).cursor, 3);
    // Typing goes in at the caret.
    tree.secret_text(SecretText::from_char('z'), Instant::now());
    assert_eq!(tree.secret_length(secret), Some(3));
    key(&mut tree, root, Key::End);
    assert_eq!(state(&tree, secret).cursor, 9);
    // Escape wipes a held password, and does the ordinary thing on an empty field.
    assert_eq!(
        key(&mut tree, root, Key::Escape),
        DispatchOutcome::SecretEdited {
            node: secret,
            length: 0
        }
    );
    assert_eq!(key(&mut tree, root, Key::Escape), DispatchOutcome::None);
    // Ctrl+Backspace wipes too.
    type_str(&mut tree, "ab", Instant::now());
    tree.set_held_modifiers(engine_core::Modifiers {
        ctrl: true,
        ..Default::default()
    });
    assert_eq!(
        key(&mut tree, root, Key::Backspace),
        DispatchOutcome::SecretEdited {
            node: secret,
            length: 0
        }
    );
}

#[test]
fn enter_sends_the_frame_to_the_sink_and_wipes() {
    let (mut tree, root, secret, _) = scene();
    let (mine, mut reader) = UnixStream::pair().unwrap();
    let sink = SubmitSink::from_fd_number(mine.as_raw_fd()).unwrap();
    if let Some(NodeKind::TextField(state)) = tree.get_mut(secret).map(|n| &mut n.kind) {
        state.secret.as_deref_mut().unwrap().set_sink(Some(sink));
    }
    type_str(&mut tree, SENTINEL, Instant::now());
    assert_eq!(
        key(&mut tree, root, Key::Enter),
        DispatchOutcome::SecretSubmitted {
            node: secret,
            length: SENTINEL.len()
        }
    );
    let mut frame = vec![0u8; 4 + SENTINEL.len()];
    reader.read_exact(&mut frame).unwrap();
    assert_eq!(
        u32::from_le_bytes(frame[..4].try_into().unwrap()) as usize,
        SENTINEL.len()
    );
    assert_eq!(&frame[4..], SENTINEL.as_bytes());
    assert_eq!(tree.secret_length(secret), Some(0));
    assert_eq!(&*state(&tree, secret).content, "");
    // Nothing typed: nothing is sent, and no event.
    assert_eq!(key(&mut tree, root, Key::Enter), DispatchOutcome::None);
    reader.set_nonblocking(true).unwrap();
    assert!(reader.read(&mut [0u8; 1]).is_err());
}

#[test]
fn enter_with_no_sink_wipes_and_says_nothing() {
    let (mut tree, root, secret, _) = scene();
    type_str(&mut tree, "abc", Instant::now());
    assert_eq!(key(&mut tree, root, Key::Enter), DispatchOutcome::None);
    assert_eq!(tree.secret_length(secret), Some(0));
}

#[test]
fn a_disabled_field_ignores_input_and_is_wiped() {
    let (mut tree, root, secret, _) = scene();
    type_str(&mut tree, "abc", Instant::now());
    tree.get_mut(secret).unwrap().access.states.disabled = true;
    let outcome = tree.secret_text(SecretText::from_char('d'), Instant::now());
    assert_eq!(
        outcome,
        DispatchOutcome::SecretEdited {
            node: secret,
            length: 0
        }
    );
    assert_eq!(tree.secret_length(secret), Some(0));
    assert_eq!(key(&mut tree, root, Key::Enter), DispatchOutcome::None);
    tree.secret_text(SecretText::from_char('e'), Instant::now());
    assert_eq!(tree.secret_length(secret), Some(0));
}

#[test]
fn the_clocks_wipe_a_forgotten_password() {
    let (mut tree, _root, secret, plain) = scene();
    let start = Instant::now();
    type_str(&mut tree, "abc", start);
    let tick = tree.tick_secrets(start + Duration::from_secs(1));
    assert!(tick.wiped.is_empty());
    assert_eq!(tick.next, Some(start + IDLE_WIPE));
    let tick = tree.tick_secrets(start + IDLE_WIPE);
    assert_eq!(tick.wiped, vec![secret]);
    assert_eq!(&*state(&tree, secret).content, "");

    // Focus lost: the clock starts at the first tick without focus.
    type_str(&mut tree, "abc", start);
    tree.set_focus_to(plain);
    assert!(tree.tick_secrets(start).wiped.is_empty());
    assert!(
        tree.tick_secrets(start + FOCUS_LOST_WIPE - Duration::from_secs(1))
            .wiped
            .is_empty()
    );
    assert_eq!(
        tree.tick_secrets(start + FOCUS_LOST_WIPE).wiped,
        vec![secret]
    );
    assert_eq!(tree.secret_length(secret), Some(0));
}

#[test]
fn the_focus_clock_starts_at_the_loss_with_no_frame_in_between() {
    let (mut tree, _root, secret, plain) = scene();
    let start = Instant::now();
    type_str(&mut tree, "abc", start);
    let lost = start + Duration::from_secs(5);
    tree.set_clock(lost);
    tree.set_focus_to(plain);
    // The first tick after the loss is already past 15 s: wiped, not "started now".
    let tick = tree.tick_secrets(lost + FOCUS_LOST_WIPE);
    assert_eq!(tick.wiped, vec![secret]);
    // Focus coming back stops the clock.
    tree.set_focus_to(secret);
    type_str(&mut tree, "abc", lost);
    tree.set_clock(lost + Duration::from_secs(1));
    tree.set_focus_to(plain);
    tree.set_focus_to(secret);
    assert!(
        tree.tick_secrets(lost + FOCUS_LOST_WIPE + Duration::from_secs(5))
            .wiped
            .is_empty()
    );
}

#[test]
fn a_tree_without_a_secret_input_has_nothing_to_tick() {
    let mut tree = Tree::new();
    let plain = node(
        &mut tree,
        NodeKind::TextField(Box::new(TextFieldState::new("x", "Roboto", 400.0, 14.0))),
    );
    let tick = tree.tick_secrets(Instant::now());
    assert!(tick.wiped.is_empty() && tick.next.is_none());
    assert!(tree.wipe_secrets().is_empty());
    let _ = plain;
}

#[test]
fn wipe_secrets_empties_every_field_and_clear_does_one() {
    let (mut tree, _root, secret, _) = scene();
    type_str(&mut tree, "abc", Instant::now());
    assert_eq!(tree.wipe_secrets(), vec![secret]);
    assert_eq!(tree.secret_length(secret), Some(0));
    assert!(tree.wipe_secrets().is_empty());
    type_str(&mut tree, "abc", Instant::now());
    assert_eq!(
        tree.clear_secret(secret),
        DispatchOutcome::SecretEdited {
            node: secret,
            length: 0
        }
    );
    assert_eq!(state(&tree, secret).cursor, 0);
}

#[test]
fn what_the_renderer_hashes_depends_on_the_length_only() {
    let (mut one, _, a, _) = scene();
    let (mut two, _, b, _) = scene();
    type_str(&mut one, "hunter2xyz", Instant::now());
    type_str(&mut two, "S3NTINEL-p", Instant::now());
    let (a, b) = (state(&one, a), state(&two, b));
    assert_eq!(a.content.hash64(), b.content.hash64());
    assert_eq!(*a.content, *b.content);
    assert_eq!(
        (a.cursor, a.selection_anchor),
        (b.cursor, b.selection_anchor)
    );
    // Nothing the state prints names a character.
    let shown = format!("{:?}", a.secret);
    assert!(!shown.contains("hunter"));
}

#[test]
fn it_is_a_password_input_to_assistive_technology_with_no_value() {
    let (mut tree, root, secret, _) = scene();
    type_str(&mut tree, SENTINEL, Instant::now());
    let summaries = tree.access_summaries(root);
    let summary = &summaries[&secret];
    assert!(summary.password);
    assert_eq!(summary.value, None);
    assert!(!format!("{summary:?}").contains("S3N"));
}

#[test]
fn no_outcome_prints_the_password() {
    let (mut tree, root, secret, _) = scene();
    let mut shown = String::new();
    for c in SENTINEL.chars() {
        let outcome = tree.secret_text(SecretText::from_char(c), Instant::now());
        shown += &format!("{outcome:?}");
    }
    shown += &format!("{:?}", key(&mut tree, root, Key::Enter));
    shown += &format!("{:?}", tree.secret_length(secret));
    assert!(!shown.contains("S3NTINEL") && !shown.contains("3N") && !shown.contains("-pw"));
}
