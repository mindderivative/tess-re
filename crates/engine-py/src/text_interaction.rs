//! 0.5.4 (review): pointer and keyboard interaction with text that needs the
//! text renderer: click-to-position in a text input, drag selection in text and
//! terminals, links, multi-click, Shift+Up/Down, the pointer shape over text, and
//! the shaped lines the accessibility tree wants. Moved out of `app.rs`, where it
//! had grown to a third of the file.

use std::cell::RefCell;
use std::rc::Rc;

use engine_core::{Cursor, InputEvent, NodeId, NodeKind, PointerButton, Tree};
use engine_render::{TextPlacement, TextRenderer};
use peniko::kurbo::Point;

/// M18 Phase 1/2 (§8, §10, §11.9, §11.10): the real per-glyph hit-test
/// `engine-core` structurally can't do itself (§4) -- shared by
/// `PointerPressed`'s click-to-position and `PointerMoved`'s drag-
/// extend, both of which need the exact same "is `hit` a `TextField`,
/// and if so what real byte offset does `local_point` land on"
/// answer. Mirrors `draw_own`'s own real `TextPlacement { x: 0.0,
/// y: 0.0, max_width: <the node's own real computed layout width> }`
/// exactly -- a hit-test using different placement values than what
/// was actually painted would resolve to the wrong character.
fn text_field_hit_offset(
    tree: &Rc<RefCell<Tree>>,
    text_renderer: &mut TextRenderer,
    hit: NodeId,
    local_point: Point,
) -> Option<usize> {
    // M38 Phase 7 (§5, §8): no longer clones `state` out of the borrow
    // -- `TextFieldState` stopped deriving `Clone` once it gained a
    // real `Animated<f64>` field (`scroll_offset`), the identical real
    // reason `ScrollViewState` never derived it either. Holds `tree.borrow()` for this whole function's body
    // instead, released when it returns, before either real caller's
    // own subsequent `borrow_mut()`.
    let tree = tree.borrow();
    let node = tree.get(hit)?;
    let NodeKind::TextField(state) = &node.kind else {
        return None;
    };
    // The placement the field is painted at (`engine-render`'s `draw_own`):
    // inside its padding, and shifted by how far a multiline field has
    // scrolled. A click is resolved against what is painted, so it must use
    // the same one; before, it used the node's corner and ignored the scroll.
    let layout = tree.layout(hit);
    let pad = layout.padding;
    let at = TextPlacement {
        x: f64::from(pad.left) - state.horizontal_scroll_offset.current,
        y: f64::from(pad.top) - state.scroll_offset.current,
        max_width: (layout.size.width - pad.left - pad.right).max(0.0),
        color: peniko::Color::TRANSPARENT,
        box_height: Some((layout.size.height - pad.top - pad.bottom).max(0.0)),
    };
    Some(text_renderer.hit_test_position(state, at, local_point))
}

/// #288: for a double or triple click in a text input: the character under the pointer and the
/// visual row it is in, as `text_field_unit_at` of the renderer answers, resolved against the
/// same placement `text_field_hit_offset` uses (so against what is painted).
fn text_field_unit(
    tree: &Rc<RefCell<Tree>>,
    text_renderer: &mut TextRenderer,
    hit: NodeId,
    local_point: Point,
) -> Option<(usize, usize, usize)> {
    let tree = tree.borrow();
    let node = tree.get(hit)?;
    let NodeKind::TextField(state) = &node.kind else {
        return None;
    };
    let layout = tree.layout(hit);
    let pad = layout.padding;
    let at = TextPlacement {
        x: f64::from(pad.left) - state.horizontal_scroll_offset.current,
        y: f64::from(pad.top) - state.scroll_offset.current,
        max_width: (layout.size.width - pad.left - pad.right).max(0.0),
        color: peniko::Color::TRANSPARENT,
        box_height: Some((layout.size.height - pad.top - pad.bottom).max(0.0)),
    };
    text_renderer.field_unit_at(state, at, local_point)
}

/// 0.5.4 (#112): `text_field_hit_offset`'s sibling for selectable static text:
/// the byte offset `local_point` lands on in a text node whose `selectable` is
/// on, resolved against the placement `draw_own` paints it at (inside its
/// padding). `None` for anything else.
fn static_text_hit_offset(
    tree: &Rc<RefCell<Tree>>,
    text_renderer: &mut TextRenderer,
    hit: NodeId,
    local_point: Point,
) -> Option<usize> {
    let tree = tree.borrow();
    let node = tree.get(hit)?;
    let NodeKind::Text(state) = &node.kind else {
        return None;
    };
    if !state.options.selectable {
        return None;
    }
    let layout = tree.layout(hit);
    let pad = layout.padding;
    let at = TextPlacement {
        x: f64::from(pad.left),
        y: f64::from(pad.top),
        max_width: (layout.size.width - pad.left - pad.right).max(0.0),
        color: peniko::Color::TRANSPARENT,
        box_height: Some((layout.size.height - pad.top - pad.bottom).max(0.0)),
    };
    Some(text_renderer.hit_test_text(hit, state, at, local_point))
}

/// M32 Phase 6 (§4, §5, §8): `text_field_hit_offset`'s own real
/// `Terminal` sibling -- turns a real local click/drag point into the
/// exact real `(row, col)` cell it lands on, via `engine-render`'s own
/// `terminal_hit_cell` (real font metrics only that crate has, §4).
/// `None` for anything that isn't a real, present `Terminal`, the
/// identical "not the kind this needs" contract `text_field_hit_offset`
/// already has.
fn terminal_hit_cell(
    tree: &Rc<RefCell<Tree>>,
    text_renderer: &mut TextRenderer,
    hit: NodeId,
    local_point: Point,
) -> Option<(u16, u16)> {
    let tree_ref = tree.borrow();
    match tree_ref.get(hit).map(|n| &n.kind) {
        Some(NodeKind::Terminal(state)) => {
            // The cell grid starts inside the node's padding.
            let pad = tree_ref.layout(hit).padding;
            let inside = Point::new(
                local_point.x - f64::from(pad.left),
                local_point.y - f64::from(pad.top),
            );
            Some(text_renderer.terminal_hit_cell(state, inside))
        }
        _ => None,
    }
}

/// The placement `draw_own` paints a text node's glyphs at (inside its padding).
fn text_placement(tree: &Tree, id: NodeId) -> TextPlacement {
    let layout = tree.layout(id);
    let pad = layout.padding;
    TextPlacement {
        x: f64::from(pad.left),
        y: f64::from(pad.top),
        max_width: (layout.size.width - pad.left - pad.right).max(0.0),
        color: peniko::Color::TRANSPARENT,
        box_height: Some((layout.size.height - pad.top - pad.bottom).max(0.0)),
    }
}

/// #285: brings the scroll of every text input that follows its caret by the shaped layout
/// (a wrapped multiline input, a single-line one with `overflow="scroll"`, or `"ellipsis"` while
/// focused) to where the caret is in view, and puts an `"ellipsis"` input that lost the focus
/// back at its start. 0.6.13: and measures the shaped text of every multiline input whose
/// scrollbar is on, which sizes its thumb. It needs the shaped text, which `engine-core` has not,
/// so it runs here: after an input event, and before a frame is drawn or a snapshot taken, once
/// layout has given each input its box. A settled input costs one hash and no frame.
pub(crate) fn follow_fields(tree: &Rc<RefCell<Tree>>, text: &mut TextRenderer) {
    let ids = tree.borrow().shaped_fields();
    for id in ids {
        keep_view(tree, text, id);
        let next = {
            let tree = tree.borrow();
            let Some(NodeKind::TextField(state)) = tree.get(id).map(|n| &n.kind) else {
                continue;
            };
            if state.follows_caret(tree.focused() == Some(id)) {
                // A press that just focused the input has not placed its caret yet: the scroll
                // stays what the pointer is over, and follows the caret the press gives it
                // (a `focus` listener that reads `text_scroll` or `line_rect` comes through
                // here, before the press is resolved).
                if tree.text_press_pending(id) {
                    None
                } else {
                    text.follow_caret(state, content_box(&tree, id))
                }
            } else if state.resets_when_unfocused()
                && (state.horizontal_scroll_offset.current != 0.0
                    || state.scroll_offset.current != 0.0)
            {
                // A single-line input that is not being edited shows its start.
                Some((0.0, 0.0, 0))
            } else {
                None
            }
        };
        if let Some((horizontal, vertical, stamp)) = next {
            tree.borrow_mut()
                .set_text_field_scroll(id, horizontal, vertical, stamp);
        }
        // The extent last: a text that got shorter pulls the scroll back to what is left.
        measure_field(tree, text, id);
    }
}

/// Input `id` had its `wrap` or `overflow` changed (`TextFieldState::scroll_anchor`): scrolls its
/// new layout so the row that was at the top of the view stays there, instead of starting from the
/// top and showing the caret. The caret is followed only if the change moved it out of a view it
/// was in; a caret the user had scrolled away from stays away. Nothing for an input with no
/// change waiting.
fn keep_view(tree: &Rc<RefCell<Tree>>, text: &mut TextRenderer, id: NodeId) {
    let mut tree_mut = tree.borrow_mut();
    let focused = tree_mut.focused() == Some(id);
    let pressing = tree_mut.text_press_pending(id);
    let viewport = content_box(&tree_mut, id);
    let Some(NodeKind::TextField(state)) = tree_mut.get(id).map(|n| &n.kind) else {
        return;
    };
    let Some(anchor) = state.scroll_anchor else {
        return;
    };
    if (
        state.horizontal_scroll_offset.current,
        state.scroll_offset.current,
    ) != (anchor.horizontal, anchor.vertical)
    {
        // Something scrolled the input since the change (a wheel, the bar, `set`, an edit): the
        // view it left is the one to keep, and the anchor is for a view that is gone.
        if let Some(NodeKind::TextField(state)) = tree_mut.get_mut(id).map(|n| &mut n.kind) {
            state.scroll_anchor = None;
        }
        return;
    }
    let next = if state.shaped_scroll() {
        let top = {
            let Some(NodeKind::TextField(state)) = tree_mut.get_mut(id).map(|n| &mut n.kind) else {
                return;
            };
            // The old layout: shaped as it was before the change.
            let now = (state.wrap, state.overflow);
            (state.wrap, state.overflow) = (anchor.wrap, anchor.overflow);
            let top = text.field_top_row(state, viewport, (anchor.horizontal, anchor.vertical));
            (state.wrap, state.overflow) = now;
            top
        };
        let Some(NodeKind::TextField(state)) = tree_mut.get(id).map(|n| &n.kind) else {
            return;
        };
        let (horizontal, vertical, stamp) = text.field_scroll_to_row(state, viewport, top.0, top.1);
        // An input that is not following its caret (no focus, or a press to be resolved) works
        // the caret out when it is: the stamp is not claimed for it.
        let stamp = if state.follows_caret(focused) && !pressing {
            stamp
        } else {
            0
        };
        (horizontal, vertical, stamp)
    } else {
        // The scroll heuristic without a shaped layout starts from the top left, as it did.
        (0.0, 0.0, 0)
    };
    tree_mut.set_text_field_scroll(id, next.0, next.1, next.2);
}

/// 0.6.13: measures the shaped text of every multiline input whose scrollbar is on, for a caller
/// that has laid the tree out but is not about to follow carets (`follow_fields` does both): a
/// headless window taking an event, which has had no frame before it.
pub(crate) fn measure_bars(tree: &Rc<RefCell<Tree>>, text: &mut TextRenderer) {
    let ids = tree.borrow().bar_fields();
    for id in ids {
        measure_field(tree, text, id);
    }
}

/// The content box of input `id` -- its box inside the padding -- as `(width, height)`.
fn content_box(tree: &Tree, id: NodeId) -> (f32, f32) {
    let layout = tree.layout(id);
    let pad = layout.padding;
    (
        (layout.size.width - pad.left - pad.right).max(0.0),
        (layout.size.height - pad.top - pad.bottom).max(0.0),
    )
}

/// 0.6.13: sizes input `id`'s scrollbar from its shaped text, if its bar is on and the text or the
/// box changed since it was last measured.
fn measure_field(tree: &Rc<RefCell<Tree>>, text: &mut TextRenderer, id: NodeId) {
    let measured = {
        let tree = tree.borrow();
        match tree.get(id).map(|n| &n.kind) {
            Some(NodeKind::TextField(state)) if state.bar_on() => {
                text.field_content_extent(state, content_box(&tree, id))
            }
            _ => None,
        }
    };
    if let Some((extent, stamp)) = measured {
        tree.borrow_mut().set_text_field_extent(id, extent, stamp);
    }
}

/// 0.5.6 (#165): where a text input's text sits in its node: inside the
/// padding, shifted by its scroll offsets -- the placement `draw_field` gets.
fn field_placement(tree: &Tree, id: NodeId) -> Option<TextPlacement> {
    let NodeKind::TextField(state) = &tree.get(id)?.kind else {
        return None;
    };
    let mut at = text_placement(tree, id);
    at.x -= state.horizontal_scroll_offset.current;
    at.y -= state.scroll_offset.current;
    Some(at)
}

/// 0.5.6 (#165): the caret of text input `id`, in the node's coordinates.
pub(crate) fn field_caret_rect(
    tree: &Rc<RefCell<Tree>>,
    id: NodeId,
) -> Option<peniko::kurbo::Rect> {
    let tree = tree.borrow();
    let at = field_placement(&tree, id)?;
    let NodeKind::TextField(state) = &tree.get(id)?.kind else {
        return None;
    };
    Some(crate::shaper::with(|shaper| {
        shaper.field_caret_rect(state, at)
    }))
}

/// 0.6.17: the block of logical line `line` of text input `id` as `(y, height)` in the node's
/// coordinates: `None` if the input is gone, `Some(None)` for a line a fold hides.
pub(crate) fn field_line_rect(
    tree: &Rc<RefCell<Tree>>,
    id: NodeId,
    line: usize,
) -> Option<Option<(f64, f64)>> {
    let tree = tree.borrow();
    let at = field_placement(&tree, id)?;
    let NodeKind::TextField(state) = &tree.get(id)?.kind else {
        return None;
    };
    Some(crate::shaper::with(|shaper| {
        shaper.field_line_rect(id, state, at, line)
    }))
}

/// 0.6.17: the first and last logical lines of text input `id` that show in its content box.
pub(crate) fn field_visible_lines(tree: &Rc<RefCell<Tree>>, id: NodeId) -> Option<(usize, usize)> {
    let tree = tree.borrow();
    let at = field_placement(&tree, id)?;
    let NodeKind::TextField(state) = &tree.get(id)?.kind else {
        return None;
    };
    let top = f64::from(tree.layout(id).padding.top);
    let (_, height) = content_box(&tree, id);
    Some(crate::shaper::with(|shaper| {
        shaper.field_visible_lines(id, state, at, (top, top + f64::from(height)))
    }))
}

/// 0.5.6 (#165): the rectangles of `start..end` of text input `id`'s text.
pub(crate) fn field_range_rects(
    tree: &Rc<RefCell<Tree>>,
    id: NodeId,
    start: usize,
    end: usize,
) -> Option<Vec<peniko::kurbo::Rect>> {
    let tree = tree.borrow();
    let at = field_placement(&tree, id)?;
    let NodeKind::TextField(state) = &tree.get(id)?.kind else {
        return None;
    };
    Some(crate::shaper::with(|shaper| {
        shaper.field_range_rects(state, at, start, end)
    }))
}

/// The byte offset in text input `id`'s text of the caret position nearest `point` (in the
/// node's coordinates): what a click there would place the caret at.
pub(crate) fn field_offset_at(tree: &Rc<RefCell<Tree>>, id: NodeId, point: Point) -> Option<usize> {
    let tree = tree.borrow();
    let at = field_placement(&tree, id)?;
    let NodeKind::TextField(state) = &tree.get(id)?.kind else {
        return None;
    };
    Some(crate::shaper::with(|shaper| {
        shaper.hit_test_position(state, at, point)
    }))
}

/// 0.5.4 (review): a press that was taken from the pointer (a cancelled touch,
/// or one that became a pan) starts no drag and clicks no link, whatever its
/// release does afterwards.
pub(crate) fn text_press_cancelled(
    text_drag: &mut Option<NodeId>,
    terminal_drag: &mut Option<NodeId>,
    clicks: &mut TextClicks,
) {
    *text_drag = None;
    *terminal_drag = None;
    clicks.link_press = None;
}

/// Whether text input `id` has a selection that is not empty: a drag that selected text across a
/// link is not a click on it.
fn field_selection_made(tree: &Rc<RefCell<Tree>>, id: NodeId) -> bool {
    matches!(
        tree.borrow().get(id).map(|n| &n.kind),
        Some(NodeKind::TextField(s)) if s.selection_anchor.is_some_and(|a| a != s.cursor)
    )
}

/// 0.5.4 (#131): the link under `local_point` in text node `hit`, if it has
/// link spans and the point is on a character of one.
fn link_under(
    tree: &Rc<RefCell<Tree>>,
    text_renderer: &mut TextRenderer,
    hit: NodeId,
    local_point: Point,
) -> Option<String> {
    // A text input's `style_spans` link: a Ctrl+click in an editable one (a plain click would
    // only place the caret), a plain click in a `read_only` one. The character is the one under
    // the pointer, the nearest on its row.
    let field = match &tree.borrow().get(hit)?.kind {
        NodeKind::TextField(state) => Some(
            state.style_spans().iter().any(|s| s.link.is_some())
                && (state.read_only || crate::listeners::modifiers().ctrl),
        ),
        _ => None,
    };
    if let Some(wanted) = field {
        if !wanted {
            return None;
        }
        let (offset, _, _) = text_field_unit(tree, text_renderer, hit, local_point)?;
        let tree = tree.borrow();
        let NodeKind::TextField(state) = &tree.get(hit)?.kind else {
            return None;
        };
        return state
            .style_spans()
            .iter()
            .rev()
            .find(|s| s.link.is_some() && s.range.start <= offset && offset < s.range.end)
            .and_then(|s| s.link.clone());
    }
    let tree = tree.borrow();
    let node = tree.get(hit)?;
    let NodeKind::Text(state) = &node.kind else {
        return None;
    };
    if !state.options.spans.iter().any(|s| s.link.is_some()) {
        return None;
    }
    let at = text_placement(&tree, hit);
    let offset = text_renderer.text_offset_under(hit, state, at, local_point)?;
    tree.text_link_at(hit, offset).map(str::to_owned)
}

/// 0.5.4 (#154): Shift+Up and Shift+Down in static text move the selection's
/// moving end a line, which needs the shaped layout (so it runs here, with the
/// text renderer, not in the tree). At the first or last line the end goes to
/// that line's start or end, and from there on into the neighboring selectable
/// text. Returns whether it moved the selection.
pub(crate) fn text_key_input(
    event: &InputEvent,
    tree: &Rc<RefCell<Tree>>,
    text_renderer: &mut TextRenderer,
) -> bool {
    let InputEvent::KeyPressed {
        key: key @ (engine_core::Key::ArrowUp | engine_core::Key::ArrowDown),
        shift: true,
    } = event
    else {
        return false;
    };
    let forward = *key == engine_core::Key::ArrowDown;
    let (anchor, target) = {
        let tree = tree.borrow();
        if tree
            .focused()
            .is_some_and(|f| matches!(tree.get(f).map(|n| &n.kind), Some(NodeKind::TextField(_))))
        {
            return false;
        }
        let Some((anchor, (owner, focus))) = tree.static_selection_ends() else {
            return false;
        };
        let Some(NodeKind::Text(state)) = tree.get(owner).map(|n| &n.kind) else {
            return false;
        };
        let at = text_placement(&tree, owner);
        let moved = text_renderer.move_focus_lines(
            owner,
            state,
            at,
            if anchor.0 == owner { anchor.1 } else { focus },
            focus,
            if forward { 1 } else { -1 },
        );
        // No line to go to: the text's edge, then the next text.
        let target = if moved == focus {
            tree.static_selection_vertical_edge(forward)
                .unwrap_or((owner, focus))
        } else {
            (owner, moved)
        };
        (anchor, target)
    };
    tree.borrow_mut().select_across(anchor, target)
}

/// Where each text input paints its inline nodes: `(byte offset, rectangle in the input)`.
pub(crate) type InlineRects = std::collections::HashMap<NodeId, Vec<(usize, peniko::kurbo::Rect)>>;

/// 0.5.4 (#153): the shaped lines of every text node the accessibility tree
/// will expose as text, keyed by node. TRE-7: and of every text input that is not a password
/// field, placed as it paints (scroll offsets in); the inputs too long to expose by character come
/// back in the second set instead. The third is where each such input paints its inline nodes.
pub(crate) fn text_access_lines(
    tree: &Rc<RefCell<Tree>>,
    text_renderer: &mut TextRenderer,
) -> (
    std::collections::HashMap<NodeId, Vec<engine_core::AccessLine>>,
    std::collections::HashSet<NodeId>,
    InlineRects,
) {
    let tree = tree.borrow();
    let mut images = std::collections::HashMap::new();
    let mut lines = std::collections::HashMap::new();
    let mut cut = std::collections::HashSet::new();
    for id in tree.text_nodes_needing_access_lines() {
        match &tree.get(id).map(|n| &n.kind) {
            Some(NodeKind::Text(state)) => {
                lines.insert(
                    id,
                    text_renderer.access_lines(id, state, text_placement(&tree, id)),
                );
            }
            Some(NodeKind::TextField(state)) => {
                let Some(at) = field_placement(&tree, id) else {
                    continue;
                };
                if !state.inline_nodes().is_empty() {
                    images.insert(id, text_renderer.field_inline_rects(state, at));
                }
                match text_renderer.field_access_lines(id, state, at) {
                    Some(field_lines) => {
                        lines.insert(id, field_lines);
                    }
                    None => {
                        cut.insert(id);
                    }
                }
            }
            _ => {}
        }
    }
    (lines, cut, images)
}

/// 0.5.4 (#131): the pointer shape text asks for under `position`: a pointer
/// over a link, an I-beam over selectable text, else `None` (the node's own
/// `cursor`, if it set one, is checked first by the caller).
pub(crate) fn text_cursor_at(
    tree: &Rc<RefCell<Tree>>,
    text_renderer: &mut TextRenderer,
    root: NodeId,
    position: Point,
) -> Option<Cursor> {
    let (hit, local) = tree.borrow().hit_test_local(root, position)?;
    if matches!(
        tree.borrow().get(hit).map(|n| &n.kind),
        Some(NodeKind::TextField(_))
    ) {
        // A link of a text input's `style_spans` shows the pointer; the rest is the input's own.
        let own = tree.borrow().get(hit)?.cursor;
        if own.is_none() && link_under(tree, text_renderer, hit, local).is_some() {
            return Some(Cursor::Pointer);
        }
        return None;
    }
    let (own, selectable) = {
        let tree = tree.borrow();
        let node = tree.get(hit)?;
        let NodeKind::Text(state) = &node.kind else {
            return None;
        };
        (node.cursor, state.options.selectable)
    };
    if own.is_some() {
        return None;
    }
    if link_under(tree, text_renderer, hit, local).is_some() {
        return Some(Cursor::Pointer);
    }
    selectable.then_some(Cursor::Text)
}

/// Everything text interaction remembers between events (0.5.4, review): the
/// text node or input a drag started in, the terminal one started in, and the
/// link press and click count.
#[derive(Default)]
pub(crate) struct TextInteraction {
    pub(crate) text_drag: Option<NodeId>,
    pub(crate) terminal_drag: Option<NodeId>,
    pub(crate) clicks: TextClicks,
}

/// Runs `event` through text interaction (pointer, touch stand-ins, Shift+Up
/// and Down) and delivers the `link` events it produced. Called after
/// `process_input` by the live loop, with the window's own text renderer, and
/// by `Window.simulate`, with a headless one, so both do the same.
pub(crate) fn process(
    handles: &crate::window::WindowHandles,
    text: &mut TextRenderer,
    event: &InputEvent,
    py: pyo3::Python<'_>,
) {
    let now = crate::clock::now(&handles.tree);
    let mut link_clicks = Vec::new();
    {
        let mut state = handles.text_interaction.borrow_mut();
        let TextInteraction {
            text_drag,
            terminal_drag,
            clicks,
        } = &mut *state;
        clicks.configure(
            handles.pointer.multi_click(),
            handles.pointer.multi_click_px(),
        );
        link_clicks.extend(text_pointer_input(
            event,
            &handles.tree,
            handles.root,
            text,
            text_drag,
            terminal_drag,
            clicks,
            now,
        ));
        // 0.5.4 (#113): the pointer events a finger stood in for reach text
        // the way a mouse's do, and a press that was taken ends here too.
        let emulated = std::mem::take(&mut handles.touch.borrow_mut().emulated);
        for item in &emulated {
            match item {
                crate::touch::Emulated::Pointer(pointer) => {
                    link_clicks.extend(text_pointer_input(
                        pointer,
                        &handles.tree,
                        handles.root,
                        text,
                        text_drag,
                        terminal_drag,
                        clicks,
                        now,
                    ));
                }
                crate::touch::Emulated::Cancel => {
                    text_press_cancelled(text_drag, terminal_drag, clicks);
                }
            }
        }
    }
    // The press is resolved: from here on the input follows its caret.
    handles.tree.borrow_mut().end_text_press();
    // 0.5.4 (#154): Shift+Up and Shift+Down in static text.
    text_key_input(event, &handles.tree, text);
    // #285: an edit, a key or a click moved a caret: scroll to keep it in view.
    follow_fields(&handles.tree, text);
    // 0.5.4 (#131): the `link` events, after the click itself, with no state
    // borrowed, so a listener may do anything.
    for click in link_clicks {
        crate::listeners::deliver(
            &crate::event::NodeContext {
                tree: &handles.tree,
                handlers: &handles.handlers,
                completions: &handles.completions,
            },
            py,
            crate::listeners::EventType::Link,
            click.node,
            Some(click.position),
            |e| e.href = Some(click.href),
        );
    }
    // 0.6.17: and the scroll that following gave an input.
    crate::listeners::fire_text_scroll_changes(
        &crate::event::NodeContext {
            tree: &handles.tree,
            handlers: &handles.handlers,
            completions: &handles.completions,
        },
        py,
    );
    // 0.5.6 (#165): a click or drag in a text input moved its caret.
    crate::listeners::fire_caret_changes(
        &crate::event::NodeContext {
            tree: &handles.tree,
            handlers: &handles.handlers,
            completions: &handles.completions,
        },
        py,
    );
}

/// `process` for `Window.simulate`: the same, with the window's headless text
/// renderer (made on first use).
pub(crate) fn process_simulated(
    handles: &crate::window::WindowHandles,
    event: &InputEvent,
    py: pyo3::Python<'_>,
) {
    let mut renderer = handles.sim_text.borrow_mut().take().unwrap_or_default();
    process(handles, &mut renderer, event, py);
    *handles.sim_text.borrow_mut() = Some(renderer);
}

/// A click that landed on a link span (0.5.4, #131).
pub(crate) struct LinkClick {
    pub(crate) node: NodeId,
    pub(crate) href: String,
    pub(crate) position: Point,
}

/// What `text_pointer_input` remembers between events about links and
/// multi-clicks (0.5.4, #131).
pub(crate) struct TextClicks {
    /// The link a primary press landed on, until its release.
    link_press: Option<(NodeId, String)>,
    /// The last primary press: when and where, and how many in a row.
    last: Option<(std::time::Instant, Point, u8)>,
    /// 0.6.12 (P6): how soon and how near a press must follow the last to count on (the window's
    /// `multi_click_ms` and `multi_click_px`).
    window: std::time::Duration,
    slop: f64,
}

impl Default for TextClicks {
    fn default() -> Self {
        Self {
            link_press: None,
            last: None,
            window: std::time::Duration::from_secs_f64(
                crate::pointer_settings::MULTI_CLICK_MS / 1000.0,
            ),
            slop: crate::pointer_settings::MULTI_CLICK_PX,
        }
    }
}

impl TextClicks {
    /// 0.6.12 (P6): takes the window's current multi-click time and distance.
    pub(crate) fn configure(&mut self, window: std::time::Duration, slop: f64) {
        self.window = window;
        self.slop = slop;
    }

    /// Counts a primary press at `position`: 1, or 2 and 3 for presses in
    /// quick succession on the same spot, then back to 1.
    fn register(&mut self, now: std::time::Instant, position: Point) -> u8 {
        let count = match self.last {
            Some((at, was, n))
                if now.saturating_duration_since(at) <= self.window
                    && (position - was).hypot() <= self.slop =>
            {
                n % 3 + 1
            }
            _ => 1,
        };
        self.last = Some((now, position, count));
        count
    }
}

/// A real pointer press, move, or release over a text field or a terminal:
/// click-to-position, drag-to-select, and the end of a drag. Needs the text
/// renderer's font metrics, which `process_input` doesn't have, so it runs
/// here, after it. Takes the tree, the root, and the two drag trackers
/// rather than the whole window runtime, so a test can drive it without a
/// window.
#[allow(clippy::too_many_arguments)]
pub(crate) fn text_pointer_input(
    event: &InputEvent,
    tree: &Rc<RefCell<Tree>>,
    root: NodeId,
    text: &mut TextRenderer,
    text_drag: &mut Option<NodeId>,
    terminal_drag: &mut Option<NodeId>,
    clicks: &mut TextClicks,
    now: std::time::Instant,
) -> Option<LinkClick> {
    let mut link_click = None;
    match *event {
        InputEvent::PointerPressed {
            position,
            button: PointerButton::Primary,
        } => {
            // M18 Phase 1 (§8, §10, §11.9, §11.10): widened
            // from `hit_test` to `hit_test_local` -- the
            // extra local-space point is exactly what a
            // real click-to-position hit-test needs below.
            // The hit is taken in its own statement: held in the `if let`'s
            // scrutinee, the tree's `Ref` would still be alive in its body,
            // and the `borrow_mut` there panicked (0.4.4, 0.5.0).
            let hit = tree.borrow().hit_test_local(root, position);
            // 0.5.4 (#112): a press anywhere but the selected static text
            // clears its selection.
            let on_selectable = hit
                .is_some_and(|(id, point)| static_text_hit_offset(tree, text, id, point).is_some());
            if !on_selectable {
                tree.borrow_mut().clear_text_selection();
            }
            // Shift+click extends the selection from its anchor to the click, so it is
            // never a unit of a multi-click run and does not count toward one.
            let shift = crate::listeners::modifiers().shift;
            let count = if shift {
                clicks.last = None;
                1
            } else {
                clicks.register(now, position)
            };
            clicks.link_press = hit
                .and_then(|(id, point)| link_under(tree, text, id, point).map(|href| (id, href)));
            if let Some((hit, local_point)) = hit {
                if let Some(offset) = static_text_hit_offset(tree, text, hit, local_point) {
                    // 0.5.4 (#131): a double click selects the word, a triple
                    // click the line; a single press starts a drag.
                    if shift {
                        // Keeps the anchor (or starts at the click if there is none), and a
                        // drag that follows goes on from it.
                        tree.borrow_mut().extend_text_selection(hit, offset);
                        *text_drag = Some(hit);
                    } else if count >= 2 {
                        let (start, end) =
                            static_text_range(tree, text, hit, local_point, count >= 3)
                                .unwrap_or((offset, offset));
                        tree.borrow_mut().set_text_selection(hit, start, end);
                    } else {
                        tree.borrow_mut().set_text_selection(hit, offset, offset);
                        *text_drag = Some(hit);
                    }
                } else if tree.borrow().scrollbar_pressed() {
                    // 0.6.12 (UXREQ-006), 0.6.13: a press a scrollbar took (a thumb, a lane or
                    // an arrow: a terminal's history bar, a text input's own) places no caret
                    // and selects no cells under it.
                } else if let Some(offset) = text_field_hit_offset(tree, text, hit, local_point) {
                    if shift {
                        // Shift+click: the head goes to the click, the anchor stays (the caret
                        // where the selection began if there is no selection yet).
                        tree.borrow_mut().extend_text_field_selection(hit, offset);
                        *text_drag = Some(hit);
                        return link_click;
                    }
                    tree.borrow_mut().set_text_field_cursor(hit, offset);
                    // #288: a double click selects the word under the pointer, a triple click
                    // the string up to the spaces, inside the visual row. Neither starts a
                    // drag: a press that follows is a new gesture, as it was.
                    if count >= 2
                        && let Some((character, row_start, row_end)) =
                            text_field_unit(tree, text, hit, local_point)
                    {
                        tree.borrow_mut().select_text_field_unit(
                            hit,
                            character,
                            row_start,
                            row_end,
                            count >= 3,
                        );
                        return link_click;
                    }
                    // M18 Phase 2 (§8, §10): a real press
                    // on a TextField always ARMS drag
                    // tracking -- whether it turns into a
                    // real selection depends entirely on
                    // whether a genuine PointerMoved to a
                    // different position follows before
                    // release (below); a plain click never
                    // does, so `selection_anchor` stays
                    // `None` exactly as `set_text_field_
                    // cursor` already left it.
                    *text_drag = Some(hit);
                } else if let Some((row, col)) = terminal_hit_cell(tree, text, hit, local_point) {
                    // M32 Phase 6 (§4, §5, §8): a real press
                    // on a `Terminal` -- the identical real
                    // "collapsed selection, arm drag
                    // tracking" shape `TextField`'s own
                    // press handling just above already
                    // has.
                    tree.borrow_mut()
                        .set_terminal_selection_start(hit, row, col);
                    *terminal_drag = Some(hit);
                }
            }
        }
        InputEvent::PointerMoved { position } => {
            // M18 Phase 2 (§8, §10): the real drag-select
            // half of click-to-position. Lives here, not
            // inside `Tree::dispatch`'s own existing
            // `self.dragging`/`update_drag` mechanism
            // (scrollbar thumbs) -- that mechanism is pure
            // geometry with zero rendering knowledge, but
            // this needs the identical real per-glyph
            // hit-test `PointerPressed` above already uses,
            // which only `engine-render` can do (§4).
            //
            // **Real, stated scope boundary:** a real drag
            // that leaves the field's own bounds mid-drag
            // simply stops updating the selection until it
            // re-enters (`hit_test_local` returning a
            // different node, or `None`, is a genuine
            // no-op below) -- it does not clamp to the
            // field's own nearest edge the way some real
            // desktop editors do. A further, real,
            // un-scoped refinement beyond this phase.
            if let Some(field) = *text_drag {
                let hit = tree.borrow().hit_test_local(root, position);
                if let Some((hit, local_point)) = hit {
                    let static_drag = matches!(
                        tree.borrow().get(field).map(|n| &n.kind),
                        Some(NodeKind::Text(_))
                    );
                    if static_drag {
                        // 0.5.4 (#152): a drag that started in static text goes on
                        // into any other selectable text, selecting what lies
                        // between; over anything else it keeps what it had.
                        if let Some(offset) = static_text_hit_offset(tree, text, hit, local_point) {
                            tree.borrow_mut().extend_text_selection(hit, offset);
                        }
                    } else if hit == field
                        && let Some(offset) = text_field_hit_offset(tree, text, hit, local_point)
                    {
                        tree.borrow_mut().extend_text_field_selection(hit, offset);
                    }
                }
            }
            // M32 Phase 6 (§4, §5, §8): `text_drag`'s own
            // real `Terminal` sibling -- the identical real
            // "still over the same node, extend" shape.
            if let Some(terminal) = *terminal_drag {
                let hit = tree.borrow().hit_test_local(root, position);
                if let Some((hit, local_point)) = hit
                    && hit == terminal
                    && let Some((row, col)) = terminal_hit_cell(tree, text, hit, local_point)
                {
                    tree.borrow_mut().extend_terminal_selection(hit, row, col);
                }
            }
        }
        InputEvent::PointerReleased {
            button: PointerButton::Primary,
            ..
        } => {
            // M18 Phase 2 (§8, §10): a real mouse-up always
            // ends any in-progress text drag, wherever it
            // happens -- the same "not conditioned on still
            // hitting the original node" real mouse-up
            // semantics `Tree::dispatch`'s own `self.
            // dragging = None` already established for
            // its own drags (M4 Phase 3).
            *text_drag = None;
            // M32 Phase 6 (§4, §5, §8): `text_drag`'s own
            // real `Terminal` sibling -- the real selection
            // itself stays visible (`TerminalState.
            // selection_start`/`end` are untouched here),
            // only the drag-tracking itself ends.
            *terminal_drag = None;
            // 0.5.4 (#131): a release on the link the press landed on is a
            // click on it (a drag that selected text across it is not).
            if let InputEvent::PointerReleased { position, .. } = *event
                && let Some((node, href)) = clicks.link_press.take()
            {
                let still = tree.borrow().hit_test_local(root, position);
                if let Some((hit, point)) = still
                    && hit == node
                    && link_under(tree, text, hit, point).as_deref() == Some(href.as_str())
                    && tree.borrow().static_selected_text().is_none()
                    && !field_selection_made(tree, hit)
                {
                    link_click = Some(LinkClick {
                        node,
                        href,
                        position,
                    });
                }
            }
        }
        _ => {}
    }
    link_click
}

/// 0.5.4 (#131): the word (or, `line`, the line) at `local_point` in selectable
/// static text, as a byte range.
fn static_text_range(
    tree: &Rc<RefCell<Tree>>,
    text_renderer: &mut TextRenderer,
    hit: NodeId,
    local_point: Point,
    line: bool,
) -> Option<(usize, usize)> {
    let tree = tree.borrow();
    let NodeKind::Text(state) = &tree.get(hit)?.kind else {
        return None;
    };
    let at = text_placement(&tree, hit);
    Some(text_renderer.text_range_at(hit, state, at, local_point, line))
}

#[cfg(test)]
mod tests {
    use super::*;
    use engine_core::PaintProperties;
    use peniko::Color;
    use taffy::prelude::{AvailableSpace, Size, Style, length};

    /// A window with one 200x30 text field at its top-left corner and one
    /// 200x60 terminal under it; a real pointer press on either runs
    /// `text_pointer_input`, which needs the tree *not* borrowed while it
    /// writes. `simulate` never reaches it, so only a real window did.
    type Scene = (
        std::rc::Rc<std::cell::RefCell<Tree>>,
        engine_core::NodeId,
        engine_core::NodeId,
        engine_core::NodeId,
    );

    fn field_and_terminal() -> Scene {
        field_and_terminal_padded(0.0, 0.0)
    }

    /// The same, with `padding` left and top on the field and the terminal.
    fn field_and_terminal_padded(pad_left: f32, pad_top: f32) -> Scene {
        let mut tree = Tree::new();
        let sized = |w: f32, h: f32| Style {
            size: Size {
                width: length(w),
                height: length(h),
            },
            padding: taffy::geometry::Rect {
                left: length(pad_left),
                top: length(pad_top),
                right: length(0.0),
                bottom: length(0.0),
            },
            ..Default::default()
        };
        let paint = || PaintProperties::new(Color::from_rgba8(0, 0, 0, 255), 0.0, 1.0);
        let root = tree.insert(
            NodeKind::Container,
            Style {
                flex_direction: taffy::FlexDirection::Column,
                size: Size {
                    width: length(300.0),
                    height: length(200.0),
                },
                ..Default::default()
            },
            paint(),
        );
        let field = tree.insert(
            NodeKind::TextField(Box::new(engine_core::TextFieldState::new(
                "hello world",
                "Roboto",
                400.0,
                16.0,
            ))),
            sized(200.0, 30.0),
            paint(),
        );
        let terminal = tree.insert(
            NodeKind::Terminal(Box::new(engine_core::TerminalState::new(
                20,
                4,
                engine_render::MONOSPACE_FONT_FAMILY,
                14.0,
            ))),
            sized(200.0, 60.0),
            paint(),
        );
        tree.add_child(root, field);
        tree.add_child(root, terminal);
        tree.compute_layout(
            root,
            Size {
                width: AvailableSpace::Definite(300.0),
                height: AvailableSpace::Definite(200.0),
            },
        );
        (
            std::rc::Rc::new(std::cell::RefCell::new(tree)),
            root,
            field,
            terminal,
        )
    }

    fn pointer(
        event: engine_core::InputEvent,
        tree: &std::rc::Rc<std::cell::RefCell<Tree>>,
        root: engine_core::NodeId,
        drags: &mut (Option<engine_core::NodeId>, Option<engine_core::NodeId>),
    ) {
        let mut text = engine_render::TextRenderer::new();
        super::text_pointer_input(
            &event,
            tree,
            root,
            &mut text,
            &mut drags.0,
            &mut drags.1,
            &mut super::TextClicks::default(),
            std::time::Instant::now(),
        );
    }

    fn press(position: Point) -> engine_core::InputEvent {
        engine_core::InputEvent::PointerPressed {
            position,
            button: engine_core::PointerButton::Primary,
        }
    }

    /// A real click in a text field puts the caret there and arms a drag.
    /// It panicked with `RefCell already borrowed` (0.4.4 and 0.5.0).
    #[test]
    fn a_press_in_a_text_field_positions_the_caret_and_arms_a_drag() {
        let (tree, root, field, _) = field_and_terminal();
        let mut drags = (None, None);
        pointer(press(Point::new(60.0, 10.0)), &tree, root, &mut drags);
        assert_eq!(drags.0, Some(field), "the drag is armed");
        let tree = tree.borrow();
        let Some(NodeKind::TextField(state)) = tree.get(field).map(|n| &n.kind) else {
            unreachable!()
        };
        assert!(state.cursor > 0, "the caret moved to the click");
        assert_eq!(
            state.selection_anchor, None,
            "a plain click selects nothing"
        );
    }

    /// Dragging from a press across the field selects what it passes over.
    #[test]
    fn a_drag_in_a_text_field_extends_the_selection() {
        let (tree, root, field, _) = field_and_terminal();
        let mut drags = (None, None);
        pointer(press(Point::new(20.0, 10.0)), &tree, root, &mut drags);
        pointer(
            engine_core::InputEvent::PointerMoved {
                position: Point::new(120.0, 10.0),
            },
            &tree,
            root,
            &mut drags,
        );
        {
            let tree = tree.borrow();
            let Some(NodeKind::TextField(state)) = tree.get(field).map(|n| &n.kind) else {
                unreachable!()
            };
            assert!(state.selection_anchor.is_some(), "a selection began");
            assert_ne!(Some(state.cursor), state.selection_anchor);
        }
        pointer(
            engine_core::InputEvent::PointerReleased {
                position: Point::new(120.0, 10.0),
                button: engine_core::PointerButton::Primary,
            },
            &tree,
            root,
            &mut drags,
        );
        assert_eq!(drags, (None, None), "a release ends the drag");
    }

    /// Runs `body` with Shift held, then lets go.
    fn with_shift(body: impl FnOnce()) {
        let held = |shift| engine_core::Modifiers {
            shift,
            ..Default::default()
        };
        crate::listeners::set_modifiers(held(true));
        body();
        crate::listeners::set_modifiers(held(false));
    }

    fn field_state(
        tree: &std::rc::Rc<std::cell::RefCell<Tree>>,
        field: engine_core::NodeId,
    ) -> (Option<usize>, usize) {
        match tree.borrow().get(field).map(|n| &n.kind) {
            Some(NodeKind::TextField(state)) => (state.selection_anchor, state.cursor),
            _ => unreachable!(),
        }
    }

    /// Shift+click in a text input moves the head to the click and keeps the anchor: the caret
    /// where the selection began when there is none, the old anchor when there is one.
    #[test]
    fn a_shift_press_in_a_text_field_keeps_the_anchor_and_moves_the_head() {
        let (tree, root, field, _) = field_and_terminal();
        let mut drags = (None, None);
        pointer(press(Point::new(40.0, 10.0)), &tree, root, &mut drags);
        pointer(release(Point::new(40.0, 10.0)), &tree, root, &mut drags);
        let (anchor, caret) = field_state(&tree, field);
        assert_eq!(anchor, None);
        assert!(caret > 0 && caret < 11, "the click landed inside the text");
        with_shift(|| {
            pointer(press(Point::new(190.0, 10.0)), &tree, root, &mut drags);
            pointer(release(Point::new(190.0, 10.0)), &tree, root, &mut drags);
        });
        assert_eq!(field_state(&tree, field), (Some(caret), 11), "to the end");
        // A second one on the other side of the anchor keeps the same anchor.
        with_shift(|| {
            pointer(press(Point::new(1.0, 10.0)), &tree, root, &mut drags);
            pointer(release(Point::new(1.0, 10.0)), &tree, root, &mut drags);
        });
        assert_eq!(field_state(&tree, field), (Some(caret), 0), "back past it");
        // Without Shift a press collapses it again, as before.
        pointer(press(Point::new(40.0, 10.0)), &tree, root, &mut drags);
        assert_eq!(field_state(&tree, field), (None, caret));
    }

    /// Two Shift presses on one spot are not a double click: no word is selected, the anchor
    /// stays; and a drag with the button still down goes on from the same anchor.
    #[test]
    fn a_shift_press_is_not_a_multi_click_and_a_drag_after_it_keeps_the_anchor() {
        let (tree, root, field, _) = field_and_terminal();
        tree.borrow_mut().set_text_field_cursor(field, 2);
        let mut drags = (None, None);
        let mut text = engine_render::TextRenderer::new();
        let mut clicks = super::TextClicks::default();
        let now = std::time::Instant::now();
        let mut feed = |event, i: u64| {
            super::text_pointer_input(
                &event,
                &tree,
                root,
                &mut text,
                &mut drags.0,
                &mut drags.1,
                &mut clicks,
                now + std::time::Duration::from_millis(10 * i),
            );
        };
        let at = Point::new(60.0, 10.0);
        with_shift(|| {
            feed(press(at), 0);
            feed(release(at), 1);
            feed(press(at), 2);
        });
        let (anchor, head) = field_state(&tree, field);
        assert_eq!(anchor, Some(2), "the second press did not pick a word");
        assert!(head > 2 && head < 11);
        with_shift(|| {
            feed(
                engine_core::InputEvent::PointerMoved {
                    position: Point::new(190.0, 10.0),
                },
                3,
            );
        });
        assert_eq!(field_state(&tree, field), (Some(2), 11));
    }

    /// A Shift press in selectable static text extends from the selection's anchor the same way.
    #[test]
    fn a_shift_press_in_selectable_static_text_extends_from_the_selections_anchor() {
        let (tree, root, selectable, _) = static_text_scene();
        let mut drags = (None, None);
        pointer(press(Point::new(60.0, 10.0)), &tree, root, &mut drags);
        pointer(release(Point::new(60.0, 10.0)), &tree, root, &mut drags);
        let (anchor, _) = selection_of(&tree, selectable).expect("a caret");
        with_shift(|| {
            pointer(press(Point::new(290.0, 10.0)), &tree, root, &mut drags);
            pointer(release(Point::new(290.0, 10.0)), &tree, root, &mut drags);
        });
        assert_eq!(
            selection_of(&tree, selectable),
            Some((anchor, "Select this sentence".len()))
        );
        with_shift(|| {
            pointer(press(Point::new(1.0, 10.0)), &tree, root, &mut drags);
            pointer(release(Point::new(1.0, 10.0)), &tree, root, &mut drags);
        });
        assert_eq!(selection_of(&tree, selectable), Some((anchor, 0)));
    }

    /// The same for a terminal: a press starts a selection, a drag grows it.
    #[test]
    fn a_press_and_drag_in_a_terminal_select_cells() {
        let (tree, root, _, terminal) = field_and_terminal();
        let mut drags = (None, None);
        pointer(press(Point::new(10.0, 40.0)), &tree, root, &mut drags);
        assert_eq!(drags.1, Some(terminal), "the drag is armed");
        pointer(
            engine_core::InputEvent::PointerMoved {
                position: Point::new(90.0, 60.0),
            },
            &tree,
            root,
            &mut drags,
        );
        let tree = tree.borrow();
        let Some(NodeKind::Terminal(state)) = tree.get(terminal).map(|n| &n.kind) else {
            unreachable!()
        };
        assert!(state.selection_start.is_some());
        assert_ne!(
            state.selection_start, state.selection_end,
            "the selection grew"
        );
    }

    /// 0.5.4 (#112): a 300x40 selectable text node and, under it, a plain one.
    fn static_text_scene() -> (
        std::rc::Rc<std::cell::RefCell<Tree>>,
        engine_core::NodeId,
        engine_core::NodeId,
        engine_core::NodeId,
    ) {
        let mut tree = Tree::new();
        let paint = || PaintProperties::new(Color::from_rgba8(0, 0, 0, 255), 0.0, 1.0);
        let text_node = |selectable: bool| {
            NodeKind::Text(engine_core::TextState {
                content: "Select this sentence".to_string(),
                font_family: "Roboto".to_string(),
                font_weight: 400.0,
                font_size: 16.0,
                align: engine_core::TextAlign::Start,
                line_height: None,
                options: engine_core::TextOptions {
                    selectable,
                    ..Default::default()
                },
            })
        };
        let sized = |h: f32| Style {
            size: Size {
                width: length(300.0),
                height: length(h),
            },
            ..Default::default()
        };
        let root = tree.insert(
            NodeKind::Container,
            Style {
                flex_direction: taffy::FlexDirection::Column,
                size: Size {
                    width: length(300.0),
                    height: length(200.0),
                },
                ..Default::default()
            },
            paint(),
        );
        let selectable = tree.insert(text_node(true), sized(40.0), paint());
        let plain = tree.insert(text_node(false), sized(40.0), paint());
        tree.add_child(root, selectable);
        tree.add_child(root, plain);
        tree.compute_layout(
            root,
            Size {
                width: AvailableSpace::Definite(300.0),
                height: AvailableSpace::Definite(200.0),
            },
        );
        (
            std::rc::Rc::new(std::cell::RefCell::new(tree)),
            root,
            selectable,
            plain,
        )
    }

    /// 0.5.4 (#131): a 300x40 selectable text "Visit the docs now" whose
    /// "docs" (bytes 10..14) is a link, and a plain one under it.
    fn link_scene() -> (
        std::rc::Rc<std::cell::RefCell<Tree>>,
        engine_core::NodeId,
        engine_core::NodeId,
        engine_core::NodeId,
    ) {
        let (tree, root, linked, plain) = static_text_scene();
        if let Some(NodeKind::Text(state)) = tree.borrow_mut().get_mut(linked).map(|n| &mut n.kind)
        {
            state.content = "Visit the docs now".to_string();
            state.options.spans = vec![engine_core::TextSpan {
                start: 10,
                end: 14,
                link: Some("https://example.com/docs".to_string()),
                ..Default::default()
            }];
        }
        (tree, root, linked, plain)
    }

    /// Runs `events` through `text_pointer_input` with one renderer and one
    /// click tracker, returning the link clicks.
    fn run(
        events: &[engine_core::InputEvent],
        tree: &std::rc::Rc<std::cell::RefCell<Tree>>,
        root: engine_core::NodeId,
        clicks: &mut super::TextClicks,
        drags: &mut (Option<engine_core::NodeId>, Option<engine_core::NodeId>),
        start: std::time::Instant,
    ) -> Vec<(engine_core::NodeId, String)> {
        let mut text = engine_render::TextRenderer::new();
        let mut out = Vec::new();
        for (i, event) in events.iter().enumerate() {
            let now = start + std::time::Duration::from_millis(10 * i as u64);
            if let Some(click) = super::text_pointer_input(
                event,
                tree,
                root,
                &mut text,
                &mut drags.0,
                &mut drags.1,
                clicks,
                now,
            ) {
                out.push((click.node, click.href));
            }
        }
        out
    }

    fn release(position: Point) -> engine_core::InputEvent {
        engine_core::InputEvent::PointerReleased {
            position,
            button: engine_core::PointerButton::Primary,
        }
    }

    /// Where "docs" is: a point inside it, found by the renderer itself.
    fn on_docs(tree: &std::rc::Rc<std::cell::RefCell<Tree>>, id: engine_core::NodeId) -> Point {
        let mut text = engine_render::TextRenderer::new();
        (0..300)
            .map(|x| Point::new(f64::from(x), 10.0))
            .find(|p| super::link_under(tree, &mut text, id, *p).is_some())
            .map(|p| Point::new(p.x + 3.0, p.y))
            .expect("the link is somewhere on the line")
    }

    #[test]
    fn a_press_and_release_on_a_link_clicks_it() {
        let (tree, root, linked, _) = link_scene();
        let at = on_docs(&tree, linked);
        let clicks = run(
            &[press(at), release(at)],
            &tree,
            root,
            &mut super::TextClicks::default(),
            &mut (None, None),
            std::time::Instant::now(),
        );
        assert_eq!(
            clicks,
            vec![(linked, "https://example.com/docs".to_string())]
        );
    }

    #[test]
    fn a_drag_from_one_selectable_text_into_another_selects_across_them() {
        let (tree, root, first, second) = static_text_scene();
        if let Some(NodeKind::Text(state)) = tree.borrow_mut().get_mut(second).map(|n| &mut n.kind)
        {
            state.options.selectable = true;
        }
        let mut state = (super::TextClicks::default(), (None, None));
        run(
            &[
                press(Point::new(60.0, 10.0)),
                engine_core::InputEvent::PointerMoved {
                    position: Point::new(60.0, 50.0),
                },
                release(Point::new(60.0, 50.0)),
            ],
            &tree,
            root,
            &mut state.0,
            &mut state.1,
            std::time::Instant::now(),
        );
        let (a, b) = selection_of(&tree, first).expect("the first holds the start");
        let (c, d) = selection_of(&tree, second).expect("the second holds the end");
        assert_eq!(
            a.max(b),
            "Select this sentence".len(),
            "to the end of the first"
        );
        assert_eq!(c.min(d), 0, "from the start of the second");
        assert!(a.min(b) > 0 && c.max(d) > 0);
        let copied = tree.borrow().static_selected_text().expect("copyable");
        assert!(
            copied.contains('\n'),
            "the two texts are joined by a newline: {copied:?}"
        );
        // Dragging on over something that is not selectable keeps the selection.
        run(
            &[
                press(Point::new(60.0, 10.0)),
                engine_core::InputEvent::PointerMoved {
                    position: Point::new(60.0, 50.0),
                },
                engine_core::InputEvent::PointerMoved {
                    position: Point::new(60.0, 150.0),
                },
                release(Point::new(60.0, 150.0)),
            ],
            &tree,
            root,
            &mut state.0,
            &mut state.1,
            std::time::Instant::now() + std::time::Duration::from_secs(5),
        );
        assert_eq!(
            tree.borrow().static_selected_text().as_deref(),
            Some(copied.as_str())
        );
    }

    fn shift(key: engine_core::Key) -> engine_core::InputEvent {
        engine_core::InputEvent::KeyPressed { key, shift: true }
    }

    #[test]
    fn shift_up_and_down_move_the_selections_end_a_line_then_to_the_edge_then_on() {
        let (tree, _root, first, second) = static_text_scene();
        {
            let mut tree = tree.borrow_mut();
            for (id, content) in [
                (first, "word ".repeat(40)),
                (second, "next paragraph".to_string()),
            ] {
                if let Some(NodeKind::Text(state)) = tree.get_mut(id).map(|n| &mut n.kind) {
                    state.content = content;
                    state.options.selectable = true;
                }
            }
            tree.set_text_selection(first, 8, 8);
        }
        let mut text = engine_render::TextRenderer::new();
        let focus = |tree: &std::rc::Rc<std::cell::RefCell<Tree>>| {
            tree.borrow().static_selection_ends().unwrap().1
        };
        // Down: a line further on (well past the first 8 bytes).
        assert!(super::text_key_input(
            &shift(engine_core::Key::ArrowDown),
            &tree,
            &mut text
        ));
        let (node, one_line) = focus(&tree);
        assert_eq!(node, first);
        assert!(one_line > 20, "moved a line, not a character: {one_line}");
        // Up undoes it, to about where it was.
        assert!(super::text_key_input(
            &shift(engine_core::Key::ArrowUp),
            &tree,
            &mut text
        ));
        let (_, back) = focus(&tree);
        assert!(back.abs_diff(8) <= 3, "back near the start column: {back}");
        // Up on the first line goes to the text's start; again, nowhere (first text).
        super::text_key_input(&shift(engine_core::Key::ArrowUp), &tree, &mut text);
        assert_eq!(focus(&tree), (first, 0));
        // Down to the last line, to its end, then into the next text's end.
        for _ in 0..10 {
            super::text_key_input(&shift(engine_core::Key::ArrowDown), &tree, &mut text);
        }
        assert_eq!(focus(&tree), (second, "next paragraph".len()));
        assert!(tree.borrow().static_selected_text().unwrap().contains('\n'));
        // Other keys and an unshifted arrow are not ours.
        assert!(!super::text_key_input(
            &engine_core::InputEvent::KeyPressed {
                key: engine_core::Key::ArrowDown,
                shift: false
            },
            &tree,
            &mut text
        ));
        assert!(!super::text_key_input(
            &shift(engine_core::Key::ArrowLeft),
            &tree,
            &mut text
        ));
    }

    #[test]
    fn a_press_taken_from_the_pointer_neither_drags_nor_clicks_a_link() {
        let (tree, root, linked, _) = link_scene();
        let at = on_docs(&tree, linked);
        let mut text = engine_render::TextRenderer::new();
        let (mut clicks, mut drags) = (super::TextClicks::default(), (None, None));
        let now = std::time::Instant::now();
        let mut feed =
            |event: engine_core::InputEvent,
             clicks: &mut super::TextClicks,
             drags: &mut (Option<engine_core::NodeId>, Option<engine_core::NodeId>)| {
                super::text_pointer_input(
                    &event,
                    &tree,
                    root,
                    &mut text,
                    &mut drags.0,
                    &mut drags.1,
                    clicks,
                    now,
                )
                .map(|c| c.href)
            };
        // Pressed on the link, then the press is cancelled (a pan began): the
        // release over the same link is not a click.
        feed(press(at), &mut clicks, &mut drags);
        assert!(drags.0.is_some(), "the press armed a drag");
        super::text_press_cancelled(&mut drags.0, &mut drags.1, &mut clicks);
        assert_eq!(drags, (None, None));
        assert_eq!(feed(release(at), &mut clicks, &mut drags), None);
        // And an uncancelled press and release still clicks it (a fresh click
        // count, so it is not the second half of a double click).
        clicks = super::TextClicks::default();
        feed(press(at), &mut clicks, &mut drags);
        assert!(feed(release(at), &mut clicks, &mut drags).is_some());
    }

    #[test]
    fn a_press_off_the_link_or_released_away_from_it_is_not_a_click() {
        let (tree, root, linked, _) = link_scene();
        let at = on_docs(&tree, linked);
        let off = Point::new(2.0, 10.0);
        let mut state = (super::TextClicks::default(), (None, None));
        let now = std::time::Instant::now();
        let a = run(
            &[press(off), release(off)],
            &tree,
            root,
            &mut state.0,
            &mut state.1,
            now,
        );
        let b = run(
            &[press(at), release(off)],
            &tree,
            root,
            &mut state.0,
            &mut state.1,
            now,
        );
        let c = run(
            &[press(off), release(at)],
            &tree,
            root,
            &mut state.0,
            &mut state.1,
            now,
        );
        assert!(
            a.is_empty() && b.is_empty() && c.is_empty(),
            "{a:?} {b:?} {c:?}"
        );
    }

    #[test]
    fn dragging_a_selection_across_a_link_does_not_click_it() {
        let (tree, root, linked, _) = link_scene();
        let at = on_docs(&tree, linked);
        let from = Point::new(2.0, 10.0);
        let mut state = (super::TextClicks::default(), (None, None));
        // Press on the link, drag left over text, release on the link.
        let clicks = run(
            &[
                press(at),
                engine_core::InputEvent::PointerMoved { position: from },
                engine_core::InputEvent::PointerMoved { position: at },
                release(at),
            ],
            &tree,
            root,
            &mut state.0,
            &mut state.1,
            std::time::Instant::now(),
        );
        // The drag returned to where it started, so nothing is selected and
        // it is a click; moving it somewhere else selects, which is not.
        assert_eq!(clicks.len(), 1);
        let clicks = run(
            &[
                press(at),
                engine_core::InputEvent::PointerMoved { position: from },
                release(at),
            ],
            &tree,
            root,
            &mut state.0,
            &mut state.1,
            std::time::Instant::now() + std::time::Duration::from_secs(5),
        );
        assert!(clicks.is_empty(), "a selection was made: {clicks:?}");
        assert!(selection_of(&tree, linked).is_some());
    }

    #[test]
    fn a_double_click_selects_a_word_and_a_triple_click_the_line() {
        let (tree, root, linked, _) = link_scene();
        let at = on_docs(&tree, linked);
        let mut state = (super::TextClicks::default(), (None, None));
        let now = std::time::Instant::now();
        run(
            &[press(at), release(at), press(at)],
            &tree,
            root,
            &mut state.0,
            &mut state.1,
            now,
        );
        let (a, b) = selection_of(&tree, linked).expect("a word is selected");
        let content = "Visit the docs now";
        assert_eq!(&content[a.min(b)..a.max(b)], "docs");
        run(
            &[release(at), press(at)],
            &tree,
            root,
            &mut state.0,
            &mut state.1,
            now + std::time::Duration::from_millis(30),
        );
        let (a, b) = selection_of(&tree, linked).expect("the line is selected");
        assert_eq!((a.min(b), a.max(b)), (0, content.len()));
    }

    #[test]
    fn clicks_far_apart_or_slow_count_from_one_again() {
        let mut clicks = super::TextClicks::default();
        let now = std::time::Instant::now();
        let ms = std::time::Duration::from_millis;
        let p = Point::new(10.0, 10.0);
        assert_eq!(clicks.register(now, p), 1);
        assert_eq!(clicks.register(now + ms(100), p), 2);
        assert_eq!(clicks.register(now + ms(200), p), 3);
        assert_eq!(clicks.register(now + ms(300), p), 1, "a fourth starts over");
        assert_eq!(
            clicks.register(now + ms(400), Point::new(60.0, 10.0)),
            1,
            "moved"
        );
        assert_eq!(
            clicks.register(now + ms(2000), Point::new(60.0, 10.0)),
            1,
            "slow"
        );
    }

    #[test]
    fn the_multi_click_time_and_distance_change_what_counts_as_a_run() {
        let ms = std::time::Duration::from_millis;
        let now = std::time::Instant::now();
        let p = Point::new(10.0, 10.0);
        let near = Point::new(18.0, 10.0);
        // 700 ms apart: two single clicks by default, a double click with a 800 ms window,
        // and 200 ms apart stops being one with a 100 ms window.
        let mut clicks = super::TextClicks::default();
        clicks.register(now, p);
        assert_eq!(clicks.register(now + ms(700), p), 1);
        let mut clicks = super::TextClicks::default();
        clicks.configure(ms(800), 4.0);
        clicks.register(now, p);
        assert_eq!(clicks.register(now + ms(700), p), 2);
        let mut clicks = super::TextClicks::default();
        clicks.configure(ms(100), 4.0);
        clicks.register(now, p);
        assert_eq!(clicks.register(now + ms(200), p), 1);
        // 8 px apart: two single clicks by default, a double click within 10 px, and 3 px apart
        // stops being one within 2 px.
        let mut clicks = super::TextClicks::default();
        clicks.register(now, p);
        assert_eq!(clicks.register(now + ms(100), near), 1);
        let mut clicks = super::TextClicks::default();
        clicks.configure(ms(500), 10.0);
        clicks.register(now, p);
        assert_eq!(clicks.register(now + ms(100), near), 2);
        let mut clicks = super::TextClicks::default();
        clicks.configure(ms(500), 2.0);
        clicks.register(now, p);
        assert_eq!(clicks.register(now + ms(100), Point::new(13.0, 10.0)), 1);
    }

    #[test]
    fn text_asks_for_a_pointer_over_a_link_and_an_i_beam_over_selectable_text() {
        let (tree, root, linked, plain) = link_scene();
        let mut text = engine_render::TextRenderer::new();
        let on_link = on_docs(&tree, linked);
        let cursor = |p: Point, text: &mut engine_render::TextRenderer| {
            super::text_cursor_at(&tree, text, root, p)
        };
        assert_eq!(
            cursor(on_link, &mut text),
            Some(engine_core::Cursor::Pointer)
        );
        assert_eq!(
            cursor(Point::new(2.0, 10.0), &mut text),
            Some(engine_core::Cursor::Text)
        );
        // The plain, unselectable text asks for nothing.
        let _ = plain;
        assert_eq!(cursor(Point::new(2.0, 50.0), &mut text), None);
        // A node's own cursor wins.
        tree.borrow_mut().get_mut(linked).unwrap().cursor = Some(engine_core::Cursor::Help);
        assert_eq!(cursor(on_link, &mut text), None);
    }

    fn selection_of(
        tree: &std::rc::Rc<std::cell::RefCell<Tree>>,
        id: engine_core::NodeId,
    ) -> Option<(usize, usize)> {
        match tree.borrow().get(id).map(|n| &n.kind) {
            Some(NodeKind::Text(state)) => state.options.selection,
            _ => None,
        }
    }

    #[test]
    fn a_press_and_drag_in_selectable_text_select_and_copy_what_it_passes() {
        let (tree, root, selectable, _) = static_text_scene();
        let mut drags = (None, None);
        pointer(press(Point::new(2.0, 10.0)), &tree, root, &mut drags);
        assert_eq!(drags.0, Some(selectable), "the drag is armed");
        assert_eq!(
            selection_of(&tree, selectable),
            Some((0, 0)),
            "a click selects nothing"
        );
        pointer(
            engine_core::InputEvent::PointerMoved {
                position: Point::new(45.0, 10.0),
            },
            &tree,
            root,
            &mut drags,
        );
        let (anchor, focus) = selection_of(&tree, selectable).expect("a selection");
        assert_eq!(anchor, 0);
        assert!(focus > 2, "the drag reached into the text: {focus}");
        let copied = tree.borrow().static_selected_text().expect("selected text");
        assert_eq!(copied, "Select this sentence"[..focus]);
        pointer(
            engine_core::InputEvent::PointerReleased {
                position: Point::new(45.0, 10.0),
                button: engine_core::PointerButton::Primary,
            },
            &tree,
            root,
            &mut drags,
        );
        assert_eq!(drags, (None, None));
        assert_eq!(
            selection_of(&tree, selectable),
            Some((anchor, focus)),
            "it stays"
        );
    }

    #[test]
    fn a_press_elsewhere_clears_the_selection() {
        let (tree, root, selectable, plain) = static_text_scene();
        let mut drags = (None, None);
        pointer(press(Point::new(2.0, 10.0)), &tree, root, &mut drags);
        pointer(
            engine_core::InputEvent::PointerMoved {
                position: Point::new(60.0, 10.0),
            },
            &tree,
            root,
            &mut drags,
        );
        assert!(tree.borrow().static_selected_text().is_some());
        pointer(
            engine_core::InputEvent::PointerReleased {
                position: Point::new(60.0, 10.0),
                button: engine_core::PointerButton::Primary,
            },
            &tree,
            root,
            &mut drags,
        );
        // A press on the plain (not selectable) text below.
        pointer(press(Point::new(20.0, 60.0)), &tree, root, &mut drags);
        assert_eq!(selection_of(&tree, selectable), None);
        assert_eq!(tree.borrow().static_selected_text(), None);
        assert_eq!(selection_of(&tree, plain), None, "plain text never selects");
        assert_eq!(drags.0, None, "and starts no drag");
    }

    #[test]
    fn text_that_is_not_selectable_ignores_a_press_and_drag() {
        let (tree, root, _, plain) = static_text_scene();
        let mut drags = (None, None);
        pointer(press(Point::new(2.0, 60.0)), &tree, root, &mut drags);
        pointer(
            engine_core::InputEvent::PointerMoved {
                position: Point::new(80.0, 60.0),
            },
            &tree,
            root,
            &mut drags,
        );
        assert_eq!(selection_of(&tree, plain), None);
    }

    fn state_of_field(
        tree: &std::rc::Rc<std::cell::RefCell<Tree>>,
        field: engine_core::NodeId,
    ) -> usize {
        let tree = tree.borrow();
        let Some(NodeKind::TextField(state)) = tree.get(field).map(|n| &n.kind) else {
            unreachable!()
        };
        state.cursor
    }

    /// 0.5.1 (#53): with `padding`, a click lands on the character under it:
    /// the same glyph, clicked where it now is, gives the same offset.
    #[test]
    fn a_click_in_a_padded_text_input_lands_on_the_character_under_it() {
        let (plain, root, field, _) = field_and_terminal();
        let mut drags = (None, None);
        pointer(press(Point::new(60.0, 10.0)), &plain, root, &mut drags);
        let expected = state_of_field(&plain, field);
        assert!(expected > 0, "the click is inside the text");

        let (padded, root, field, _) = field_and_terminal_padded(40.0, 10.0);
        let mut drags = (None, None);
        pointer(
            press(Point::new(60.0 + 40.0, 10.0 + 10.0)),
            &padded,
            root,
            &mut drags,
        );
        assert_eq!(state_of_field(&padded, field), expected);
    }

    /// The same for a terminal: the cell under the pointer, inside the padding.
    #[test]
    fn a_click_in_a_padded_terminal_lands_on_the_cell_under_it() {
        fn cell(
            tree: &std::rc::Rc<std::cell::RefCell<Tree>>,
            terminal: engine_core::NodeId,
        ) -> Option<(u16, u16)> {
            let tree = tree.borrow();
            let Some(NodeKind::Terminal(state)) = tree.get(terminal).map(|n| &n.kind) else {
                unreachable!()
            };
            state.selection_start
        }
        let (plain, root, _, terminal) = field_and_terminal();
        let mut drags = (None, None);
        pointer(press(Point::new(60.0, 50.0)), &plain, root, &mut drags);
        let expected = cell(&plain, terminal);
        assert!(expected.is_some());

        let (padded, root, _, terminal) = field_and_terminal_padded(20.0, 10.0);
        let mut drags = (None, None);
        pointer(
            press(Point::new(60.0 + 20.0, 50.0 + 10.0)),
            &padded,
            root,
            &mut drags,
        );
        assert_eq!(cell(&padded, terminal), expected);
    }

    /// Found while doing #53: the hit test ignored a multiline field's scroll,
    /// so a click in a scrolled field landed on the line it would have under
    /// an unscrolled one. It must resolve against what is painted.
    #[test]
    fn a_click_in_a_scrolled_multiline_field_lands_on_the_line_under_it() {
        fn click_at_the_top(scroll: f64) -> usize {
            let mut tree = Tree::new();
            let content = (0..40)
                .map(|i| format!("line{i}"))
                .collect::<Vec<_>>()
                .join("\n");
            let mut state = engine_core::TextFieldState::new(content, "Roboto", 400.0, 14.0);
            state.multiline = true;
            state.scroll_offset.current = scroll;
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
            tree.compute_layout(
                field,
                Size {
                    width: AvailableSpace::Definite(200.0),
                    height: AvailableSpace::Definite(100.0),
                },
            );
            let tree = std::rc::Rc::new(std::cell::RefCell::new(tree));
            let mut drags = (None, None);
            pointer(press(Point::new(5.0, 5.0)), &tree, field, &mut drags);
            state_of_field(&tree, field)
        }
        let unscrolled = click_at_the_top(0.0);
        let scrolled = click_at_the_top(100.0);
        assert!(
            scrolled > unscrolled,
            "scrolled content: line {scrolled} vs {unscrolled}"
        );
    }

    /// A wrapped multiline input of 60 lines, 100 px tall, scrolled to `scroll`, with its caret
    /// at the end of the text (where `set(text=...)` leaves it) and no focus.
    fn long_unfocused_field(
        scroll: f64,
    ) -> (std::rc::Rc<std::cell::RefCell<Tree>>, engine_core::NodeId) {
        let mut tree = Tree::new();
        let content = (0..60)
            .map(|i| format!("line{i}"))
            .collect::<Vec<_>>()
            .join("\n");
        let mut state = engine_core::TextFieldState::new(content, "Roboto", 400.0, 14.0);
        state.multiline = true;
        state.wrap = Some(true);
        state.scroll_offset.current = scroll;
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
        tree.compute_layout(
            field,
            Size {
                width: AvailableSpace::Definite(200.0),
                height: AvailableSpace::Definite(100.0),
            },
        );
        (std::rc::Rc::new(std::cell::RefCell::new(tree)), field)
    }

    fn scroll_of(tree: &std::rc::Rc<std::cell::RefCell<Tree>>, field: engine_core::NodeId) -> f64 {
        let tree = tree.borrow();
        let Some(NodeKind::TextField(state)) = tree.get(field).map(|n| &n.kind) else {
            unreachable!()
        };
        state.scroll_offset.current
    }

    /// The first click in an input that has not had the focus: the press focuses it, a `focus`
    /// listener may ask for its scroll (`text_scroll`, `line_rect`: `follow_fields`) before the
    /// press has put the caret under the pointer, and that used to scroll the text to the old
    /// caret (the end of a text just set), so the click landed on another line than the one
    /// pressed, and the text jumped. The press is resolved against what was painted, and the
    /// input follows its caret again once it is.
    #[test]
    fn the_first_click_in_an_unfocused_input_lands_where_it_was_pressed_whatever_the_focus_reads() {
        let pressed = Point::new(5.0, 50.0);
        // What a click on an input that is already focused does: the line under the pointer.
        let (reference, field) = long_unfocused_field(300.0);
        let mut text = engine_render::TextRenderer::new();
        let mut drags = (None, None);
        text_pointer_input(
            &press(pressed),
            &reference,
            field,
            &mut text,
            &mut drags.0,
            &mut drags.1,
            &mut TextClicks::default(),
            std::time::Instant::now(),
        );
        let expected = state_of_field(&reference, field);
        assert!(expected > 100, "the click is far down the text: {expected}");

        // The first click: dispatch focuses the input, the listener asks for its scroll, then
        // the text interaction places the caret.
        let (tree, field) = long_unfocused_field(300.0);
        let outcome = tree
            .borrow_mut()
            .dispatch(field, press(pressed), std::time::Instant::now());
        assert_eq!(
            outcome,
            engine_core::DispatchOutcome::FocusChanged {
                old: None,
                new: Some(field)
            }
        );
        assert!(tree.borrow().text_press_pending(field));
        follow_fields(&tree, &mut text);
        assert_eq!(
            scroll_of(&tree, field),
            300.0,
            "the text did not move under the pointer"
        );
        let mut drags = (None, None);
        text_pointer_input(
            &press(pressed),
            &tree,
            field,
            &mut text,
            &mut drags.0,
            &mut drags.1,
            &mut TextClicks::default(),
            std::time::Instant::now(),
        );
        assert_eq!(
            state_of_field(&tree, field),
            expected,
            "the caret is under the pointer"
        );
        tree.borrow_mut().end_text_press();
        follow_fields(&tree, &mut text);
        assert_eq!(
            scroll_of(&tree, field),
            300.0,
            "the caret is in view: the text stays"
        );

        // And the input follows its caret again from here on.
        tree.borrow_mut().set_text_field_cursor(field, 0);
        follow_fields(&tree, &mut text);
        assert!(scroll_of(&tree, field) < 1.0, "a moved caret is followed");
    }
}
