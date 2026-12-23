//! TRE-7: a text input's accessibility runs follow its shaped rows, like a text node's: one line per
//! row with each character's place, mapped back from what is shown (a fold, a tab, a bidirectional
//! word) to the text the user edits, and the consumer reads the caret as a text selection. CPU only.

use engine_core::{NodeId, NodeKind, PaintProperties, TextFieldState, Tree, to_access_id};
use engine_render::{FIELD_ACCESS_LINE_CAP, TextPlacement, TextRenderer};
use peniko::Color;
use taffy::prelude::{AvailableSpace, Size, Style, length};

const WIDTH: f32 = 300.0;

fn at(width: f32) -> TextPlacement {
    TextPlacement {
        x: 0.0,
        y: 0.0,
        max_width: width,
        color: Color::TRANSPARENT,
        box_height: None,
    }
}

fn field(content: &str) -> TextFieldState {
    TextFieldState::new(content, "Roboto", 400.0, 20.0)
}

fn lines(state: &TextFieldState, width: f32) -> Vec<engine_core::AccessLine> {
    TextRenderer::new()
        .field_access_lines(NodeId::default(), state, at(width))
        .expect("lines")
}

#[test]
fn a_single_line_input_has_one_line_with_a_place_for_each_character() {
    let content = "héllo wörld";
    let lines = lines(&field(content), WIDTH);
    assert_eq!(lines.len(), 1);
    let line = &lines[0];
    assert_eq!((line.start, line.end), (0, content.len()));
    assert_eq!(line.chars.len(), content.chars().count());
    assert!(
        line.chars.windows(2).all(|c| c[1].0 > c[0].0),
        "left to right"
    );
    assert!(
        line.chars.iter().all(|c| c.1 > 0.0),
        "every character has a width"
    );
}

#[test]
fn a_wrapped_multiline_input_has_a_line_per_row_that_tile_its_text() {
    let content = "The quick brown fox jumps over the lazy dog";
    let mut state = field(content);
    state.multiline = true;
    state.wrap = Some(true);
    let lines = lines(&state, 150.0);
    assert!(lines.len() >= 3, "{} rows", lines.len());
    assert_eq!(lines[0].start, 0);
    for pair in lines.windows(2) {
        assert_eq!(pair[0].end, pair[1].start);
        assert!(pair[1].y0 > pair[0].y0, "rows run down");
    }
    assert_eq!(lines.last().unwrap().end, content.len());
    for line in &lines {
        assert_eq!(
            line.chars.len(),
            content[line.start..line.end].chars().count()
        );
    }
}

#[test]
fn a_line_feed_ends_its_row_and_an_empty_last_row_has_no_line() {
    let mut state = field("ab\ncd\n");
    state.multiline = true;
    let lines = lines(&state, WIDTH);
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert_eq!((lines[0].start, lines[0].end), (0, 3));
    assert_eq!((lines[1].start, lines[1].end), (3, 6));
}

#[test]
fn an_empty_input_has_no_lines_and_a_password_or_a_huge_one_has_none_at_all() {
    let mut renderer = TextRenderer::new();
    let id = NodeId::default();
    assert_eq!(
        renderer.field_access_lines(id, &field(""), at(WIDTH)),
        Some(vec![])
    );
    let mut secret = field("hunter2");
    secret.obscured = true;
    assert_eq!(renderer.field_access_lines(id, &secret, at(WIDTH)), None);
    let mut long = field(&"x\n".repeat(FIELD_ACCESS_LINE_CAP + 1));
    long.multiline = true;
    assert_eq!(renderer.field_access_lines(id, &long, at(WIDTH)), None);
    let mut edge = field(&"x\n".repeat(FIELD_ACCESS_LINE_CAP - 1));
    edge.multiline = true;
    assert!(renderer.field_access_lines(id, &edge, at(WIDTH)).is_some());
}

#[test]
fn a_tab_is_one_character_as_wide_as_it_is_drawn() {
    let mut state = field("a\tb");
    state.multiline = true;
    let lines = lines(&state, WIDTH);
    let line = &lines[0];
    assert_eq!(line.chars.len(), 3, "{line:?}");
    let (a, tab, b) = (line.chars[0], line.chars[1], line.chars[2]);
    assert!(
        tab.1 > a.1 * 1.5,
        "the tab is wider than a letter: {line:?}"
    );
    assert!(b.0 >= tab.0 + tab.1 - 0.5, "b follows the tab: {line:?}");
}

#[test]
fn a_character_a_fold_hides_has_no_width() {
    let mut state = field("ab cdef gh");
    state.multiline = true;
    let fold = 3..7;
    state.folded_ranges.push(fold);
    let lines = lines(&state, WIDTH);
    let line = &lines[0];
    assert_eq!((line.start, line.end), (0, 10));
    assert_eq!(line.chars.len(), 10);
    assert!(
        line.chars[3..7].iter().skip(1).all(|c| c.1 == 0.0),
        "{line:?}"
    );
    assert!(line.chars[0].1 > 0.0 && line.chars[8].1 > 0.0);
}

#[test]
fn a_right_to_left_word_runs_right_to_left_inside_left_to_right_text() {
    // "ab " + four Hebrew letters (8 bytes) + " cd".
    let content = "ab \u{5e9}\u{5dc}\u{5d5}\u{5dd} cd";
    let lines = lines(&field(content), WIDTH);
    let line = &lines[0];
    assert_eq!(line.rtl, vec![3..11], "{line:?}");
    let x: Vec<f32> = line.chars.iter().map(|c| c.0).collect();
    assert!(x[3] > x[4] && x[4] > x[5] && x[5] > x[6], "{x:?}");
    assert!(x[2] < x[6] && x[7] > x[3] && x[8] > x[7], "{x:?}");
}

#[test]
fn the_lines_are_kept_until_the_text_or_its_place_changes() {
    let mut renderer = TextRenderer::new();
    let id = NodeId::default();
    let state = field("kept text");
    let first = renderer.field_access_lines(id, &state, at(WIDTH)).unwrap();
    let builds = renderer.counters().field_builds;
    let moved = renderer.field_access_lines(id, &state, at(WIDTH)).unwrap();
    assert_eq!(first, moved);
    assert_eq!(renderer.counters().field_builds, builds);
    let mut changed = field("kept text!");
    changed.cursor = 3;
    let again = renderer
        .field_access_lines(id, &changed, at(WIDTH))
        .unwrap();
    assert_eq!(again[0].end, "kept text!".len());
    let shifted = renderer
        .field_access_lines(
            id,
            &changed,
            TextPlacement {
                x: 7.0,
                ..at(WIDTH)
            },
        )
        .unwrap();
    assert!((shifted[0].x0 - again[0].x0 - 7.0).abs() < 0.01);
}

fn tree_with(state: TextFieldState) -> (Tree, NodeId) {
    let mut tree = Tree::new();
    let id = tree.insert(
        NodeKind::TextField(Box::new(state)),
        Style {
            size: Size {
                width: length(WIDTH),
                height: length(40.0),
            },
            ..Default::default()
        },
        PaintProperties::new(Color::from_rgba8(255, 255, 255, 255), 0.0, 1.0),
    );
    tree.compute_layout(
        id,
        Size {
            width: AvailableSpace::Definite(WIDTH),
            height: AvailableSpace::Definite(40.0),
        },
    );
    (tree, id)
}

fn give_lines(tree: &mut Tree, id: NodeId) {
    let NodeKind::TextField(state) = &tree.get(id).unwrap().kind else {
        unreachable!()
    };
    let lines = TextRenderer::new().field_access_lines(id, state, at(WIDTH));
    match lines {
        Some(lines) => tree.set_text_access_lines([(id, lines)].into()),
        None => tree.set_text_access_cut([id].into()),
    }
}

fn node_of(update: &accesskit::TreeUpdate, id: NodeId) -> &accesskit::Node {
    let want = to_access_id(id);
    &update.nodes.iter().find(|(n, _)| *n == want).unwrap().1
}

#[test]
fn the_consumer_reads_a_text_input_by_character_and_its_caret_as_the_selection() {
    let mut state = field("one two");
    state.cursor = 4;
    let (mut tree, id) = tree_with(state);
    give_lines(&mut tree, id);
    let update = tree.build_access_update(id);
    let node = node_of(&update, id);
    assert_eq!(node.value(), Some("one two"), "the value stays");
    assert!(node.supports_action(accesskit::Action::SetTextSelection));
    let runs: Vec<_> = update
        .nodes
        .iter()
        .filter(|(_, n)| n.role() == accesskit::Role::TextRun)
        .collect();
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].1.value(), Some("one two"));
    let selection = node.text_selection().expect("the caret is a selection");
    assert_eq!(selection.anchor, selection.focus);
    assert_eq!(selection.focus.character_index, 4);
    assert_eq!(selection.focus.node, runs[0].0);
}

#[test]
fn a_selection_in_a_text_input_is_the_text_selection() {
    let mut state = field("one two");
    state.selection_anchor = Some(1);
    state.cursor = 6;
    let (mut tree, id) = tree_with(state);
    give_lines(&mut tree, id);
    let update = tree.build_access_update(id);
    let selection = node_of(&update, id).text_selection().unwrap();
    assert_eq!(selection.anchor.character_index, 1);
    assert_eq!(selection.focus.character_index, 6);
}

#[test]
fn an_empty_input_has_one_empty_run_for_its_caret() {
    let (mut tree, id) = tree_with(field(""));
    give_lines(&mut tree, id);
    let update = tree.build_access_update(id);
    let runs: Vec<_> = update
        .nodes
        .iter()
        .filter(|(_, n)| n.role() == accesskit::Role::TextRun)
        .collect();
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].1.value(), Some(""));
    let selection = node_of(&update, id).text_selection().unwrap();
    assert_eq!(
        (selection.focus.node, selection.focus.character_index),
        (runs[0].0, 0)
    );
}

#[test]
fn a_password_input_has_no_runs_no_value_and_no_selection() {
    let mut state = field("hunter2");
    state.obscured = true;
    let (mut tree, id) = tree_with(state);
    give_lines(&mut tree, id);
    let update = tree.build_access_update(id);
    assert!(
        update
            .nodes
            .iter()
            .all(|(_, n)| n.role() != accesskit::Role::TextRun)
    );
    let node = node_of(&update, id);
    assert_eq!(node.value(), None);
    assert!(node.text_selection().is_none());
}

#[test]
fn a_too_long_input_keeps_its_value_and_says_it_is_not_readable_by_character() {
    let mut state = field(&"x\n".repeat(FIELD_ACCESS_LINE_CAP + 1));
    state.multiline = true;
    let (mut tree, id) = tree_with(state);
    give_lines(&mut tree, id);
    let update = tree.build_access_update(id);
    assert!(
        update
            .nodes
            .iter()
            .all(|(_, n)| n.role() != accesskit::Role::TextRun)
    );
    let node = node_of(&update, id);
    assert!(node.value().is_some_and(|v| v.len() > 10_000));
    assert_eq!(node.description(), Some(engine_core::LONG_TEXT_NOTE));
}

#[test]
fn a_reader_places_the_caret_and_selects_a_range_in_a_text_input() {
    let (mut tree, id) = tree_with(field("one two"));
    give_lines(&mut tree, id);
    let update = tree.build_access_update(id);
    let run = update
        .nodes
        .iter()
        .find(|(_, n)| n.role() == accesskit::Role::TextRun)
        .unwrap()
        .0;
    let position = |character_index| accesskit::TextPosition {
        node: run,
        character_index,
    };
    let select = |tree: &mut Tree, a, f| {
        tree.set_text_selection_from_access(&accesskit::TextSelection {
            anchor: position(a),
            focus: position(f),
        })
    };
    assert!(select(&mut tree, 4, 4));
    let NodeKind::TextField(state) = &tree.get(id).unwrap().kind else {
        unreachable!()
    };
    assert_eq!((state.selection_anchor, state.cursor), (None, 4));
    assert!(select(&mut tree, 1, 6));
    let NodeKind::TextField(state) = &tree.get(id).unwrap().kind else {
        unreachable!()
    };
    assert_eq!((state.selection_anchor, state.cursor), (Some(1), 6));
}

#[test]
fn an_inline_nodes_character_is_as_wide_as_its_box() {
    let mut state = field("ab\u{FFFC}cd");
    state.edit_hooks(|hooks| {
        hooks.inline_nodes = vec![engine_core::InlineNode {
            offset: 2,
            image: engine_core::ImageState::blank().image,
            width: 30.0,
            height: 12.0,
            alt: String::new(),
        }];
    });
    let lines = lines(&state, WIDTH);
    assert_eq!(lines.len(), 1);
    let chars = &lines[0].chars;
    assert_eq!(chars.len(), 5);
    assert!((chars[2].1 - 30.0).abs() < 0.01, "{chars:?}");
    // It fills the gap between its neighbors.
    assert!(
        (chars[2].0 - (chars[1].0 + chars[1].1)).abs() < 0.5,
        "{chars:?}"
    );
    assert!(
        (chars[3].0 - (chars[2].0 + chars[2].1)).abs() < 0.5,
        "{chars:?}"
    );
}
