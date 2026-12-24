//! The code-editor hooks of a text input that live in `engine-core`: the line counts, the hooks'
//! box (dropped when every hook is at its default), and `text_scroll` watching, which reports a
//! watched input's scroll offsets once per change, whatever moved them.

use engine_core::{NodeId, NodeKind, PaintProperties, TextFieldState, Tree};
use peniko::Color;
use taffy::prelude::{Size, Style, length};

fn field(tree: &mut Tree, content: &str) -> NodeId {
    tree.insert(
        NodeKind::TextField(Box::new(TextFieldState::new(
            content, "Roboto", 400.0, 14.0,
        ))),
        Style {
            size: Size {
                width: length(100.0),
                height: length(50.0),
            },
            ..Default::default()
        },
        PaintProperties::new(Color::from_rgba8(0, 0, 0, 255), 0.0, 1.0),
    )
}

fn state_mut(tree: &mut Tree, id: NodeId) -> &mut TextFieldState {
    match &mut tree.get_mut(id).unwrap().kind {
        NodeKind::TextField(state) => state,
        _ => unreachable!(),
    }
}

#[test]
fn lines_are_counted_like_an_editor_counts_them() {
    let mut s = TextFieldState::new("", "Roboto", 400.0, 14.0);
    assert_eq!(s.line_count(), 1, "an empty text has one line");
    s.content.set("one");
    assert_eq!(s.line_count(), 1);
    s.content.set("one\ntwo\n");
    assert_eq!(
        s.line_count(),
        3,
        "a trailing line feed starts an empty line"
    );
    s.cursor = 0;
    assert_eq!(s.caret_line(), 0);
    s.cursor = 4;
    assert_eq!(
        s.caret_line(),
        1,
        "right after a line feed is the next line"
    );
    s.cursor = 3;
    assert_eq!(s.caret_line(), 0, "before it is the same line");
    s.cursor = s.content.len();
    assert_eq!(s.caret_line(), 2);
    s.cursor = 1000;
    assert_eq!(s.caret_line(), 2, "a cursor past the end is clamped");
}

#[test]
fn the_hooks_exist_only_while_one_is_set() {
    let mut s = TextFieldState::new("x", "Roboto", 400.0, 14.0);
    assert!(s.editor.is_none());
    assert!(s.style_spans().is_empty() && s.line_fills().is_empty());
    assert_eq!(
        (
            s.current_line_fill(),
            s.fold_marker(),
            s.fold_marker_color()
        ),
        (None, None, None)
    );
    s.edit_hooks(|h| h.fold_marker = Some("..".to_string()));
    assert_eq!(s.fold_marker(), Some(".."));
    s.edit_hooks(|h| h.line_fills = vec![(1, Color::WHITE)]);
    s.edit_hooks(|h| h.fold_marker = None);
    assert!(s.editor.is_some(), "one hook still set");
    s.edit_hooks(|h| h.line_fills.clear());
    assert!(
        s.editor.is_none(),
        "every hook at its default drops the box"
    );
}

#[test]
fn a_watched_input_reports_each_change_of_its_scroll_once() {
    let mut tree = Tree::new();
    let (a, b) = (field(&mut tree, "a"), field(&mut tree, "b"));
    assert!(
        tree.take_text_scroll_changes().is_empty(),
        "nothing is watched"
    );
    state_mut(&mut tree, b).scroll_offset.current = 5.0;
    tree.watch_text_scroll(a, true);
    assert!(tree.take_text_scroll_changes().is_empty(), "no change yet");

    state_mut(&mut tree, a).scroll_offset.current = 30.0;
    state_mut(&mut tree, a).horizontal_scroll_offset.current = 4.0;
    state_mut(&mut tree, b).scroll_offset.current = 9.0;
    assert_eq!(
        tree.take_text_scroll_changes(),
        vec![(a, (0.0, 0.0), (4.0, 30.0))],
        "one report, with the offsets before and after (x, y); b is not watched"
    );
    assert!(tree.take_text_scroll_changes().is_empty(), "and only once");

    // Two changes before the next look are one report, from where it was last reported.
    state_mut(&mut tree, a).scroll_offset.current = 40.0;
    state_mut(&mut tree, a).scroll_offset.current = 50.0;
    assert_eq!(
        tree.take_text_scroll_changes(),
        vec![(a, (4.0, 30.0), (4.0, 50.0))]
    );

    // Watching again keeps what was reported; unwatching stops the reports.
    tree.watch_text_scroll(a, true);
    assert!(tree.take_text_scroll_changes().is_empty());
    tree.watch_text_scroll(a, false);
    state_mut(&mut tree, a).scroll_offset.current = 0.0;
    assert!(tree.take_text_scroll_changes().is_empty());
}

#[test]
fn only_a_text_input_can_be_watched_and_a_removed_one_is_dropped() {
    let mut tree = Tree::new();
    let rect = tree.insert(
        NodeKind::Rect,
        Style::default(),
        PaintProperties::new(Color::from_rgba8(0, 0, 0, 255), 0.0, 1.0),
    );
    tree.watch_text_scroll(rect, true);
    let a = field(&mut tree, "a");
    tree.watch_text_scroll(a, true);
    tree.remove(a);
    assert!(tree.take_text_scroll_changes().is_empty());
}

#[test]
fn the_style_stamp_is_new_with_every_change_of_the_style_spans() {
    let mut a = TextFieldState::new("hello world", "Roboto", 400.0, 14.0);
    let mut b = TextFieldState::new("hello world", "Roboto", 400.0, 14.0);
    assert_eq!(a.style_stamp, 0, "nothing has changed yet");
    a.edit_hooks(|h| {
        h.style_spans = vec![engine_core::FieldSpan {
            range: 6..11,
            ..Default::default()
        }]
    });
    let first = a.style_stamp;
    assert_ne!(first, 0);
    // Another input's change is another stamp.
    b.edit_hooks(|h| h.style_spans = a.style_spans().to_vec());
    assert_ne!(b.style_stamp, first);
    // The same call again, and an edit that moves the ranges, are new too.
    a.edit_hooks(|_| {});
    assert_ne!(a.style_stamp, first);
    let second = a.style_stamp;
    a.splice(0..0, "oh, ");
    assert_eq!(a.style_spans()[0].range, 10..15);
    assert_ne!(a.style_stamp, second);
    // An edit with no ranges to move leaves it.
    let mut plain = TextFieldState::new("plain", "Roboto", 400.0, 14.0);
    plain.splice(0..0, "x");
    assert_eq!(plain.style_stamp, 0);
}
