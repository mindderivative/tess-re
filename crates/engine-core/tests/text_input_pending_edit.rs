//! `Tree::pending_edit`, `pending_cut` and `pending_replay`: the edit an input event is about to
//! make to a text input, worked out beforehand. Each case checks the preview against what the
//! edit then does: applying the preview to the old text gives the new text.

use std::time::Instant;

use engine_core::{
    Edit, InputEvent, Key, Modifiers, NodeId, NodeKind, PaintProperties, TextFieldState, Tree,
};
use peniko::Color;
use taffy::prelude::{AvailableSpace, Size, Style, length};

fn input(content: &str, setup: impl FnOnce(&mut TextFieldState)) -> (Tree, NodeId, NodeId) {
    let mut tree = Tree::new();
    let mut state = TextFieldState::new(content, "Roboto", 400.0, 14.0);
    setup(&mut state);
    let field = tree.insert(
        NodeKind::TextField(Box::new(state)),
        Style {
            size: Size {
                width: length(200.0),
                height: length(100.0),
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
        PaintProperties::new(Color::from_rgba8(0, 0, 0, 255), 0.0, 1.0),
    );
    tree.add_child(root, field);
    tree.compute_layout(
        root,
        Size {
            width: AvailableSpace::Definite(400.0),
            height: AvailableSpace::Definite(300.0),
        },
    );
    tree.set_focus_to(field);
    (tree, root, field)
}

fn state(tree: &Tree, id: NodeId) -> &TextFieldState {
    match &tree.get(id).unwrap().kind {
        NodeKind::TextField(state) => state,
        _ => unreachable!(),
    }
}

fn apply(text: &str, edit: &Edit) -> String {
    let mut out = text.to_string();
    out.replace_range(edit.start..edit.start + edit.removed.len(), &edit.inserted);
    out
}

/// The preview of `event`, then the event itself: the text after is the preview applied to the
/// text before. Returns the preview.
fn previewed(tree: &mut Tree, root: NodeId, field: NodeId, event: InputEvent) -> Option<Edit> {
    let before = state(tree, field).content.clone();
    let preview = tree.pending_edit(field, &event);
    tree.dispatch(root, event, Instant::now());
    let after = state(tree, field).content.clone();
    match &preview {
        Some(edit) => {
            assert_eq!(
                before[edit.start..edit.start + edit.removed.len()],
                edit.removed,
                "`removed` is the text it replaces"
            );
            assert_eq!(apply(&before, edit), after, "the preview is the edit");
        }
        None => assert_eq!(before, after, "no preview, no change"),
    }
    preview
}

fn key(key: Key) -> InputEvent {
    InputEvent::KeyPressed { key, shift: false }
}

fn typed(text: &str) -> InputEvent {
    InputEvent::TextInput(text.to_string())
}

fn edit(start: usize, removed: &str, inserted: &str) -> Edit {
    Edit {
        start,
        removed: removed.to_string(),
        inserted: inserted.to_string(),
    }
}

#[test]
fn typing_inserts_at_the_caret_and_replaces_a_selection() {
    let (mut tree, root, field) = input("hello", |_| {});
    assert_eq!(
        previewed(&mut tree, root, field, typed("!")),
        Some(edit(5, "", "!"))
    );
    let (mut tree, root, field) = input("hello world", |s| {
        s.selection_anchor = Some(6);
        s.cursor = 11;
    });
    assert_eq!(
        previewed(&mut tree, root, field, typed("X")),
        Some(edit(6, "world", "X"))
    );
    // A selection made backwards is the same range.
    let (mut tree, root, field) = input("hello world", |s| {
        s.selection_anchor = Some(5);
        s.cursor = 0;
    });
    assert_eq!(
        previewed(&mut tree, root, field, typed("J")),
        Some(edit(0, "hello", "J"))
    );
}

#[test]
fn keys_that_insert_and_keys_that_do_not() {
    let (mut tree, root, field) = input("ab", |s| {
        s.multiline = true;
        s.cursor = 1;
    });
    for (k, text) in [(Key::Space, " "), (Key::Enter, "\n"), (Key::Tab, "\t")] {
        assert_eq!(
            previewed(&mut tree, root, field, key(k)).map(|e| e.inserted),
            Some(text.to_string())
        );
    }
    // A caret key edits nothing.
    assert_eq!(previewed(&mut tree, root, field, key(Key::ArrowLeft)), None);
    // A single-line input submits on Enter and leaves on Tab: no edit. Space still types.
    let (mut tree, root, field) = input("ab", |_| {});
    assert_eq!(previewed(&mut tree, root, field, key(Key::Enter)), None);
    assert_eq!(
        previewed(&mut tree, root, field, key(Key::Space)),
        Some(edit(2, "", " "))
    );
    assert_eq!(previewed(&mut tree, root, field, key(Key::Tab)), None);
    // `tab_navigates` frees Tab in a multiline input.
    let (mut tree, root, field) = input("ab", |s| {
        s.multiline = true;
        s.tab_navigates = true;
    });
    assert_eq!(previewed(&mut tree, root, field, key(Key::Tab)), None);
}

#[test]
fn deleting_a_character_a_selection_or_a_word() {
    let (mut tree, root, field) = input("héllo wörld", |s| s.cursor = 3);
    // The caret is after `é` (bytes 1..3).
    assert_eq!(
        previewed(&mut tree, root, field, key(Key::Backspace)),
        Some(edit(1, "é", ""))
    );
    assert_eq!(
        previewed(&mut tree, root, field, key(Key::Delete)),
        Some(edit(1, "l", ""))
    );
    let (mut tree, root, field) = input("hello world", |s| {
        s.selection_anchor = Some(2);
        s.cursor = 7;
    });
    assert_eq!(
        previewed(&mut tree, root, field, key(Key::Backspace)),
        Some(edit(2, "llo w", ""))
    );
    // Nothing to delete at the ends.
    let (mut tree, root, field) = input("ab", |s| s.cursor = 0);
    assert_eq!(previewed(&mut tree, root, field, key(Key::Backspace)), None);
    let (mut tree, root, field) = input("ab", |_| {});
    assert_eq!(previewed(&mut tree, root, field, key(Key::Delete)), None);
    // Ctrl+Backspace and Ctrl+Delete: a word.
    let (mut tree, root, field) = input("one two three", |s| s.cursor = 7);
    tree.set_held_modifiers(Modifiers {
        ctrl: true,
        ..Modifiers::default()
    });
    assert_eq!(
        previewed(&mut tree, root, field, key(Key::Backspace)),
        Some(edit(4, "two", ""))
    );
    let (mut tree, root, field) = input("one two three", |s| s.cursor = 3);
    tree.set_held_modifiers(Modifiers {
        ctrl: true,
        ..Modifiers::default()
    });
    assert_eq!(
        previewed(&mut tree, root, field, key(Key::Delete)),
        Some(edit(3, " two", ""))
    );
}

#[test]
fn overwrite_mode_replaces_what_follows_the_caret_but_not_a_line_break() {
    let (mut tree, root, field) = input("abcd", |s| {
        s.overwrite = true;
        s.cursor = 1;
    });
    assert_eq!(
        previewed(&mut tree, root, field, typed("XY")),
        Some(edit(1, "bc", "XY"))
    );
    let (mut tree, root, field) = input("ab\ncd", |s| {
        s.overwrite = true;
        s.multiline = true;
        s.cursor = 2;
    });
    assert_eq!(
        previewed(&mut tree, root, field, typed("X")),
        Some(edit(2, "", "X")),
        "a typed character does not eat the break"
    );
    let (mut tree, root, field) = input("abcd", |s| {
        s.overwrite = true;
        s.cursor = 1;
    });
    assert_eq!(
        previewed(&mut tree, root, field, key(Key::Space)),
        Some(edit(1, "b", " "))
    );
}

#[test]
fn a_limit_cuts_the_text_and_a_full_input_takes_none() {
    let (mut tree, root, field) = input("abc", |s| s.max_length = Some(5));
    assert_eq!(
        previewed(&mut tree, root, field, typed("1234")),
        Some(edit(3, "", "12"))
    );
    assert_eq!(previewed(&mut tree, root, field, typed("9")), None);
    // A selection is room: it is replaced.
    let (mut tree, root, field) = input("abcde", |s| {
        s.max_length = Some(5);
        s.selection_anchor = Some(1);
        s.cursor = 4;
    });
    assert_eq!(
        previewed(&mut tree, root, field, typed("XYZW")),
        Some(edit(1, "bcd", "XYZ"))
    );
    // Overwrite mode makes room by taking characters out.
    let (mut tree, root, field) = input("abcde", |s| {
        s.max_length = Some(5);
        s.overwrite = true;
        s.cursor = 1;
    });
    assert_eq!(
        previewed(&mut tree, root, field, typed("XY")),
        Some(edit(1, "bc", "XY"))
    );
}

#[test]
fn a_read_only_input_makes_no_edit() {
    let (mut tree, root, field) = input("abc", |s| s.read_only = true);
    assert_eq!(previewed(&mut tree, root, field, typed("x")), None);
    assert_eq!(previewed(&mut tree, root, field, key(Key::Backspace)), None);
    assert_eq!(previewed(&mut tree, root, field, key(Key::Space)), None);
}

#[test]
fn a_cut_removes_the_selection_and_only_when_there_is_one() {
    let (mut tree, _root, field) = input("hello world", |s| {
        s.selection_anchor = Some(11);
        s.cursor = 6;
    });
    assert_eq!(tree.pending_cut(field), Some(edit(6, "world", "")));
    assert_eq!(
        tree.cut_text_field_selection(field).as_deref(),
        Some("world")
    );
    assert_eq!(state(&tree, field).content, "hello ");
    assert_eq!(tree.pending_cut(field), None, "no selection");
    let (tree, _root, field) = input("hello", |s| {
        s.selection_anchor = Some(0);
        s.read_only = true;
    });
    assert_eq!(
        tree.pending_cut(field),
        None,
        "a read-only input only copies"
    );
    let (tree, _root, field) = input("secret", |s| {
        s.selection_anchor = Some(0);
        s.obscured = true;
    });
    assert_eq!(
        tree.pending_cut(field),
        None,
        "an obscured input cuts nothing"
    );
}

#[test]
fn undo_and_redo_are_the_net_change_of_the_transaction() {
    let (mut tree, root, field) = input("", |s| s.set_history(true));
    for c in ["h", "i", "!"] {
        tree.dispatch(root, typed(c), Instant::now());
    }
    assert_eq!(state(&tree, field).content, "hi!");
    assert_eq!(tree.pending_replay(field, true), None, "nothing to redo");
    // Three typed characters are one transaction: undo takes them all.
    let undo = tree
        .pending_replay(field, false)
        .expect("something to undo");
    assert_eq!(undo, edit(0, "hi!", ""));
    assert!(tree.undo_text_field(field));
    assert_eq!(state(&tree, field).content, "");
    assert_eq!(tree.pending_replay(field, false), None, "nothing to undo");
    let redo = tree.pending_replay(field, true).expect("something to redo");
    assert_eq!(redo, edit(0, "", "hi!"));
    assert!(tree.redo_text_field(field));
    assert_eq!(state(&tree, field).content, "hi!");
}

#[test]
fn an_undo_that_replaces_text_reports_the_smallest_span() {
    let (mut tree, root, field) = input("hello world", |s| {
        s.set_history(true);
        s.selection_anchor = Some(6);
        s.cursor = 11;
    });
    // Typing over a selection is two edits (delete, insert) in one transaction.
    tree.dispatch(root, typed("there"), Instant::now());
    assert_eq!(state(&tree, field).content, "hello there");
    // `there` and `world` share no first or last letter, so the whole word is the change.
    assert_eq!(
        tree.pending_replay(field, false),
        Some(edit(6, "there", "world"))
    );
    // Shared edges are left out: `cat` -> `cut` differs in one letter.
    let (mut tree, root, field) = input("cat", |s| {
        s.set_history(true);
        s.selection_anchor = Some(0);
        s.cursor = 3;
    });
    tree.dispatch(root, typed("cut"), Instant::now());
    assert_eq!(
        tree.pending_replay(field, false),
        Some(edit(1, "u", "a")),
        "the first and last letters are not part of the change"
    );
    // No history, no replay.
    let (tree, _root, field) = input("x", |_| {});
    assert_eq!(tree.pending_replay(field, false), None);
}
