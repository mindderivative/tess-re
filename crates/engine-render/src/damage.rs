//! 0.4.0 M4: which parts of a window changed since the last frame.
//!
//! **Compare what changed; instrument nothing that can be missed.** Pixels
//! change through `Tree::get_mut`, direct field writes inside `Tree`,
//! animation ticks, layout, and tree-level state such as focus. The tracker
//! records, per node, its *painted rect* in window pixels and a *fingerprint*
//! of everything that decides its pixels, and a node that is new, gone, or
//! changed since the last frame contributes its old and new painted rects.
//!
//! Two ways of finding those nodes:
//!
//! - **The full walk** visits every node with the paint walk's own traversal
//!   (`walk`: the same visibility, culling, composed transforms, and clips,
//!   written once) and compares each against its last record. It trusts
//!   nothing but the tree as it is now.
//! - **The incremental walk** (0.5.4, #125) visits only the nodes written to
//!   since the last call, and the nodes between them and the root, and keeps
//!   every other record. What makes that safe is that a write cannot go
//!   unnoticed: the tree's node map is private to `engine-core`'s `Tree` and
//!   notes every mutable access (`tree/nodes.rs`), so no write path can skip
//!   the note and still compile. Everything else a node's pixels follow from
//!   is rechecked: where it is placed (layout counts its own computations,
//!   and a new count means a full walk), what it is placed under (every node
//!   reached has its parent's transform, visible rect, opacity and index
//!   hashed and compared), focus, fonts, scale, size and the root. A shader
//!   that paints from the clock or from other nodes (animated, or with
//!   inputs), a node that is a shader or a backdrop blur and is itself
//!   reached by a change, and anything else that cannot be judged from the
//!   changed nodes alone, hands the call over to the full walk. A backdrop
//!   blur that no change reaches stays out of the walk: what changes behind
//!   it is added to the damage afterwards (`expand_backdrops`, the same for
//!   both walks). The cost follows the changes, not the tree.
//!
//! **A scroll is a shift, not a change** (0.5.4, #126). Scrolling a view moves
//! every node under it by the same whole number of pixels, which as changes
//! would redraw the whole view. `plan_shift` recognizes the case (one scroller
//! whose own change is only its offset, everything inside moved alike with its
//! content unchanged, nothing outside changed or painting over the view, an
//! opaque plain background, enough nodes moving to be worth it) and reports a
//! `Shift`: copy the view's kept pixels by that distance, then redraw only
//! what the copy does not explain (the uncovered strip, the scrollbar where it
//! was and is, and the old pixels of anything inside that did not move with
//! the rest). Any doubt returns `None` and the changes are ordinary damage.
//!
//! **Subtree extents** (0.5.4, #149). Each record also keeps the extent of its
//! whole subtree: a rect nothing it or its descendants paint falls outside.
//! The paint walk asks for them (`DamageTracker::extents`) and passes over any
//! child, before even placing it, whose extent misses every damage rect, so
//! building a partial redraw's scene costs the damage, not the tree (9,216
//! nodes, one changed: 515 us down to 27 us). An extent may be wider than the
//! exact union (it only grows while a node is passed through), never
//! narrower; verification checks that against the full walk's.
//!
//! `TESS_RE_DAMAGE_VERIFY=1` (or `DamageTracker::with_verification`) runs both on
//! every call and panics if the incremental result misses anything the full
//! walk finds, or leaves a record that differs from it; CI runs the suites
//! that way. `TESS_RE_DAMAGE_FULL=1` turns the incremental walk off.
//!
//! The fingerprint code destructures every state struct without `..`: a
//! field added later won't compile until someone decides whether it
//! affects paint. A large canvas is fingerprinted in full every frame, with a
//! fast hash (`foldhash`) rather than a content counter: a counter bumped
//! where content is written would be instrumentation again, and its fields
//! are written directly. A terminal's grid is the exception: `TerminalCells`
//! cannot be written except through `DerefMut`, which takes a fresh revision,
//! so the revision stands for the cells (`terminal_fingerprint`) and the grid
//! is not read to see whether it changed.
//!
//! The rects then merge into a small set (the user's decision D3): any
//! that overlap merge, then the closest pairs until at most `MAX_RECTS`
//! remain -- or, past 64 of them, their bounding box, which keeps the
//! merge's cost bounded when a whole grid animates; past `FULL_FRACTION` of
//! the window, or on a first frame, a size change, or a `reset`, the answer
//! is a full redraw.

use std::collections::{HashMap, HashSet};
use std::hash::{BuildHasher, Hash, Hasher};

use engine_core::{
    CanvasState, DrawCommand, Edge, ImageState, ItemExtent, Node, NodeId, NodeKind,
    PaintProperties, PathState, ScrollProp, ScrollViewState, Scroller, TerminalState,
    TextFieldState, TextOptions, TextState, Tree, VirtualListState, fit_transform,
};
use peniko::Color;
use peniko::kurbo::{Affine, Rect, Shape};
use slotmap::SecondaryMap;

use crate::{TextRenderer, transformed_bounds, walk};

/// At most this many rects before the closest pairs merge.
pub const MAX_RECTS: usize = 4;
/// Damage covering more than this fraction of the window redraws it all.
pub const FULL_FRACTION: f64 = 0.5;
/// More changed rects than this merge straight into their bounding box,
/// keeping the pair merging's cubic cost bounded.
const MAX_TRACKED: usize = 64;
/// The fingerprint hasher, the same every frame (and every run).
const FINGERPRINT: foldhash::fast::FixedState = foldhash::fast::FixedState::with_seed(0x74_72_65);
/// How many nodes must move with a scroll before it is carried by a copy
/// rather than redrawn. Measured (0.5.4, #126): a block copy of a view costs
/// about as much as redrawing a few dozen plain nodes, and wins only past a
/// couple of hundred; the paint walk's cost per node outside the damage (#149)
/// caps what it can win until that goes.
pub const SCROLL_BLIT_MIN_NODES: usize = 200;

/// Pixels of antialiasing and glyph overhang added around every painted
/// rect, beyond its geometry.
const MARGIN: f64 = 2.0;

/// What changed since the last frame.
#[derive(Debug, Clone, PartialEq)]
pub enum Damage {
    /// Nothing: the frame can be skipped.
    None,
    /// Redraw the whole window.
    Full,
    /// Redraw only these window-pixel rects -- at most `MAX_RECTS`,
    /// non-overlapping, together under `FULL_FRACTION` of the window.
    Rects(Vec<Rect>),
}

/// What marks a node as a scroller: which way it scrolls.
#[derive(Clone, Copy, PartialEq)]
struct ScrollInfo {
    horizontal: bool,
}

/// 0.5.4 (#126): a scroller's content moved as a block. Copy `region` (window
/// pixels) of the kept frame by (`dx`, `dy`) device pixels before redrawing the
/// damage, which then holds only what the move does not explain: the strip it
/// uncovered, the scrollbar, and anything that changed besides.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Shift {
    pub region: Rect,
    pub dx: f64,
    pub dy: f64,
}

/// A node's record, as a change reports it.
#[derive(Clone, Copy)]
struct Snap {
    painted: Rect,
    /// What the node and everything under it paint (see `Record::extent`).
    extent: Rect,
    /// The node's `z_index`: a change moves its whole subtree among its
    /// siblings, not just the node.
    z_index: i32,
    /// How far a scroller was scrolled (0 for anything else): `(main, x)` -- the
    /// offset of a scroll view's main axis (a list's) and a `both` view's other.
    offset: (f64, f64),
    composed: Affine,
    content: u64,
    parent: Option<NodeId>,
    scroll: Option<ScrollInfo>,
    /// R1b: a text input's `Record::still`, `text`, caret `overlay` and scroll offsets.
    still: u64,
    text: u64,
    overlay: u64,
    field_scroll: (f64, f64),
}

/// One node's pixels changed (or it appeared, or it went).
struct Change {
    id: NodeId,
    before: Option<Snap>,
    after: Option<Snap>,
    /// Perf (F4): when the node's only change is its overlay (its caret's blink phase, its
    /// scrollbar's fade) and where that is painted is known, the window rects that change
    /// damages (with margins), in place of the node's whole painted rect. Empty for every other
    /// change.
    overlay: Vec<Rect>,
    /// R1c: when the node is a text input whose caret moved and whose view followed it (its text
    /// painted the same rows, only the caret and the vertical scroll offset changed), the window
    /// rects of the caret's two rows as they are after a copy that carries the old pixels by the
    /// scroll (the old caret's row where the copy put it, and the new one). `None` for every
    /// other change; only `plan_field_shift` reads it.
    follow: Option<Vec<Rect>>,
}

/// What the walk knows about one node as of the last frame.
#[derive(Clone)]
struct Record {
    painted: Rect,
    /// Everything that decides the node's pixels: `base` and the overlay parts together.
    fingerprint: u64,
    /// Perf (F4): `fingerprint` without the overlay. Two records with the same `base` and a
    /// different `fingerprint` differ only in their overlay.
    base: u64,
    /// Perf (F4): the blink phase of a text input's caret (0 for every other node), one of the
    /// parts of the node's pixels that can change without anything else changing.
    overlay: u64,
    /// Perf (F4): how visible and how emphasized the node's scrollbar thumbs are (0 for a node
    /// without a bar): the other part. A change of only this is damaged as the bar's rects
    /// (`bar_rects`).
    bar: u64,
    /// Perf (R1a): a text input's text part, and `base` without it (see `Overlay`); 0 for a node
    /// that is not one.
    text: u64,
    rest: u64,
    /// R1b: `rest` without the scroll offsets, and the offsets (a text input only).
    still: u64,
    field_scroll: (f64, f64),
    /// Perf (F4): whether a change of only `overlay` is the caret appearing or going, and so is
    /// damaged as the caret's rect (`caret_eligible`).
    caret: bool,
    /// Perf (select-extend): the text input's text part without its cursor and selection (0 for a
    /// node that is not one), the selection as byte offsets `(low, high)` (the cursor twice when
    /// there is none), and whether its caret is painted with a selection allowed (`caret_shown`).
    /// Two records with the same `body` and `rest` differ in the same rows of text, and only in
    /// where the caret and the selection are.
    body: u64,
    selection: (usize, usize),
    shown: bool,
    /// 0.5.4 (#149): what the node and everything under it paint, together: a
    /// rect no pixel of the subtree falls outside, so a damage rect that
    /// misses it misses the whole subtree. After a change deep in the tree it
    /// may stay wider than the exact union until the node is walked again.
    extent: Rect,
    z_index: i32,
    /// How far a scroller was scrolled (0 for anything else): `(main, x)`.
    offset: (f64, f64),
    /// The node's box in window pixels, before margins and clipping.
    bounds: Rect,
    /// 0.5.4 (#126): what the node is, apart from where it is and how far its
    /// own contents are scrolled. Equal `content` and a moved `composed` means
    /// the node's pixels only moved.
    content: u64,
    parent: Option<NodeId>,
    scroll: Option<ScrollInfo>,
    // 0.5.4 (#125): the rest is what reaching this node's children takes,
    // without walking down to them from the root.
    composed: Affine,
    /// What the node leaves visible to its children.
    child_visible: Rect,
    /// The node's opacity times its ancestors'.
    opacity: f64,
    /// Hash of what the node was placed under: its parent's transform,
    /// visible rect and opacity, the parent and its index. A different
    /// value means the node must be walked again.
    context: u64,
    /// The children the walk reached, in paint order.
    children: Vec<NodeId>,
    /// The node's index among its parent's children when last walked: where
    /// to look for it first.
    order: usize,
    /// Whether the node's children were painted in an order other than their
    /// own (a nonzero `z_index` among them).
    sorted: bool,
    /// R2: the node is a shader or a backdrop blur (`is_special`): a walk that meets it again,
    /// or its removal, is the full walk's.
    special: bool,
}

impl Record {
    fn snap(&self) -> Snap {
        Snap {
            painted: self.painted,
            extent: self.extent,
            z_index: self.z_index,
            offset: self.offset,
            composed: self.composed,
            content: self.content,
            parent: self.parent,
            scroll: self.scroll,
            still: self.still,
            text: self.text,
            overlay: self.overlay,
            field_scroll: self.field_scroll,
        }
    }

    /// Whether the node paints the same as `other` did.
    fn same_pixels(&self, other: &Record) -> bool {
        self.painted == other.painted && self.fingerprint == other.fingerprint
    }
}

/// Perf (F4): the parts of a node's pixels that are kept out of its `base`, because they change
/// without anything else changing: the blink phase of a text input's caret and the fades of a
/// scrollbar (how visible the bars are and how emphasized each thumb is). 0 is "none".
#[derive(Clone, Copy, Default)]
struct Overlay {
    caret: u64,
    bar: u64,
    /// Perf (R1a): a text input's content-driven part: its text, cursor, anchor, composition and
    /// colored ranges (0 for every other node). It is in `base`, as it always was, and is kept
    /// apart so that `rest` (everything else) can show that only the text changed.
    text: u64,
    /// Perf (select-extend): `text` without the cursor, its side and the anchor.
    body: u64,
    /// Perf (R1a): what `base` is without `text` (0 for a node that has none).
    rest: u64,
    /// R1b: what `rest` is without the scroll offsets (0 for a node that is not a text input).
    still: u64,
    /// R1b: how far a text input is scrolled, `(vertical, horizontal)`: in `base`, `rest` and
    /// `content` (`record_hasher`), and kept here raw for a scroll to be told from other changes.
    scroll: (f64, f64),
}

impl Overlay {
    fn is_none(self) -> bool {
        self.caret == 0 && self.bar == 0 && self.text == 0
    }

    /// `base` with the overlay added (`base` itself for a node without one).
    fn with(self, base: u64) -> u64 {
        if self.is_none() {
            return base;
        }
        let mut whole = FINGERPRINT.build_hasher();
        base.hash(&mut whole);
        self.caret.hash(&mut whole);
        self.bar.hash(&mut whole);
        self.text.hash(&mut whole);
        whole.finish()
    }
}

/// Perf (F4): a record's `base` and `fingerprint`: `hasher` so far (everything but the overlay),
/// and that with `overlay` added (the same as `base` for a node without one).
fn seal(hasher: &impl Hasher, overlay: Overlay) -> (u64, u64) {
    let base = hasher.finish();
    (base, overlay.with(base))
}

/// Perf (F4): whether a change of only the blink phase of `node`'s caret may be damaged as the
/// caret's rect: a text input that is focused and shows its caret (it is drawn by the engine),
/// with no composition in progress and no selection. Anything else (an unfocused input paints
/// no caret; a selection or a composition is drawn around it) is damaged as a whole.
///
/// A terminal's cursor is the same, where it is drawn (`terminal_cursor_blinks`) over the live
/// screen, not a view scrolled back into the history. A selection does not matter to it: the
/// cursor is painted last, over whatever is there, and a redraw of its rect repaints that.
fn caret_eligible(tree: &Tree, id: NodeId, node: &Node) -> bool {
    caret_shown(tree, id, node)
        && match &node.kind {
            NodeKind::TextField(state) => state
                .selection_anchor
                .is_none_or(|anchor| anchor == state.cursor),
            _ => true,
        }
}

/// Perf (select-extend): `caret_eligible` without the test of the selection: the caret is painted
/// (last, over a selection's highlight) whatever is selected, so the rows of a change of only the
/// selection can be judged by the rows of the highlight (`row_rects`).
fn caret_shown(tree: &Tree, id: NodeId, node: &Node) -> bool {
    match &node.kind {
        NodeKind::TextField(state) => {
            tree.focused() == Some(id)
                && state.caret_visible
                && state.preedit.as_deref().is_none_or(str::is_empty)
        }
        NodeKind::Terminal(state) => {
            terminal_cursor_blinks(state, tree.focused() == Some(id)) && state.history_back == 0
        }
        _ => false,
    }
}

/// Perf (select-extend): a text input's selection as byte offsets, low to high (the cursor twice
/// when nothing is selected); `(0, 0)` for any other node.
fn field_selection(node: &Node) -> (usize, usize) {
    match &node.kind {
        NodeKind::TextField(state) => {
            let anchor = state.selection_anchor.unwrap_or(state.cursor);
            (anchor.min(state.cursor), anchor.max(state.cursor))
        }
        _ => (0, 0),
    }
}

/// Whether the blink phase of a terminal's cursor is part of its pixels: it is focused (an
/// unfocused terminal draws its cursor, if at all, as an outline that does not blink), the
/// cursor is shown and it is inside the grid. Mirrors the cursor's own test in
/// `TextRenderer::draw_terminal_with`.
fn terminal_cursor_blinks(state: &TerminalState, focused: bool) -> bool {
    focused
        && state.cursor_visible
        && state.cursor_row < state.rows
        && state.cursor_col < state.cols
}

/// Perf (F4): the change from `before` (if the node had a record) to `now`.
fn change_of(
    tree: &Tree,
    id: NodeId,
    before: Option<&Record>,
    now: &Record,
    text: &mut TextRenderer,
) -> Change {
    let overlay = before.map_or_else(Vec::new, |before| {
        let rects = overlay_rects(tree, id, before, now, text);
        if rects.is_empty() {
            row_rects(tree, id, before, now, text)
        } else {
            rects
        }
    });
    let follow = before.and_then(|before| {
        let probed = text.mark();
        let rects = follow_rects(tree, id, before, now, text);
        text.add_phase(2, probed);
        rects
    });
    Change {
        id,
        before: before.map(Record::snap),
        after: Some(now.snap()),
        overlay,
        follow,
    }
}

/// R1c: the window rects that the caret's move from where it was drawn to where it is damages
/// when the input's view followed it by a whole number of pixels (see `plan_field_shift`, which
/// carries the box by that much): the old caret's row where the copy puts it and the new
/// caret's row, each the box's whole width (a line fill under the caret, an overhanging glyph)
/// and a margin of the tallest row above and below. `None` unless the text is the same rows as
/// the last paint drew, the caret and the vertical scroll are all that changed (`still` is the
/// same, so nothing else is), both carets were drawn and there is no selection or composition
/// (`caret_eligible`), and the rows are plain (`TextRenderer::field_rows_plain`).
fn follow_rects(
    tree: &Tree,
    id: NodeId,
    before: &Record,
    now: &Record,
    text: &mut TextRenderer,
) -> Option<Vec<Rect>> {
    if now.still == 0
        || before.still != now.still
        || before.text == now.text
        || before.bar != now.bar
        || !caret_pair(before, now)
        || before.painted != now.painted
        || before.z_index != now.z_index
        || (before.field_scroll.0 == now.field_scroll.0)
            == (before.field_scroll.1 == now.field_scroll.1)
    {
        return None;
    }
    let NodeKind::TextField(state) = &tree.get(id)?.kind else {
        return None;
    };
    let size = tree.layout(id).size;
    let content = crate::content_box(tree, id, f64::from(size.width), f64::from(size.height));
    let at = crate::TextPlacement {
        x: content.x - state.horizontal_scroll_offset.current,
        y: content.y - state.scroll_offset.current,
        max_width: content.w as f32,
        color: Color::TRANSPARENT,
        box_height: Some(content.h as f32),
    };
    let old_caret = text.caret_paint(id, before.base)?;
    // The rows the last paint drew, placed as they are now: a view that followed the caret moved
    // them all alike, so equal rows are the same text, and only the caret differs.
    let old_rows = text.field_rows_painted(id, state, at)?;
    let (new_rows, new_caret) = text.field_rows_now(state, at)?;
    if old_rows != new_rows {
        return None;
    }
    // Where the copy puts the old caret: the content moves against the offset.
    let moved = before.field_scroll.0 - now.field_scroll.0;
    let old_caret = (old_caret.y0 + moved, old_caret.y1 + moved);
    let mut bands = vec![old_caret, (new_caret.y0, new_caret.y1)];
    let margin = new_rows
        .iter()
        .map(|row| row.bottom - row.top)
        .fold(0.0_f64, f64::max);
    // The rows of the highlight that grew or shrank, where they are after the copy (the rows are
    // the same, so the same place as the new text's).
    bands.extend(selection_bands(
        text,
        state,
        at,
        before.selection,
        now.selection,
        margin,
    )?);
    let width = f64::from(size.width);
    Some(
        bands
            .into_iter()
            .map(|(top, bottom)| {
                round_out(
                    now.composed
                        .transform_rect_bbox(Rect::new(0.0, top - margin, width, bottom + margin))
                        .inflate(MARGIN, MARGIN),
                )
                .intersect(now.painted)
            })
            .filter(|rect| rect.area() > 0.0)
            .collect(),
    )
}

/// Perf (R1a): the window rects that a change of only the text of a text input damages, in place
/// of its whole box: the rows from the first that differs to the last (to the bottom of the box
/// if the number of rows changed), and the rows of the old and the new caret, each with a margin
/// of a row's height. Empty (the whole node is damaged, as before) for anything else: a change in
/// more than the text (`rest`), a caret that was not painted or not painted in the state before,
/// text that is not plain (`TextRenderer::field_rows_plain`: `style_spans` are plain unless one is
/// underlined in a style that is not solid), or rows that cannot be read.
///
/// A row is compared by the glyphs it paints (font, size, glyph, place, color) and its place, so
/// what an edit moves is damaged and what it leaves is not; a scroll, a resize or any other
/// change is in `rest`, and a composition or a selection ends `caret`.
fn row_rects(
    tree: &Tree,
    id: NodeId,
    before: &Record,
    now: &Record,
    text: &mut TextRenderer,
) -> Vec<Rect> {
    if now.rest == 0
        || before.rest != now.rest
        || before.text == now.text
        || before.bar != now.bar
        || !caret_pair(before, now)
        || before.painted != now.painted
        || before.z_index != now.z_index
    {
        return Vec::new();
    }
    let Some(node) = tree.get(id) else {
        return Vec::new();
    };
    let NodeKind::TextField(state) = &node.kind else {
        return Vec::new();
    };
    let size = tree.layout(id).size;
    let content = crate::content_box(tree, id, f64::from(size.width), f64::from(size.height));
    let at = crate::TextPlacement {
        x: content.x - state.horizontal_scroll_offset.current,
        y: content.y - state.scroll_offset.current,
        max_width: content.w as f32,
        color: Color::TRANSPARENT,
        box_height: Some(content.h as f32),
    };
    // The caret the last paint drew (or would have drawn) is the one of the state before, only if
    // that paint was of it.
    let Some(old_caret) = text.caret_paint(id, before.base) else {
        return Vec::new();
    };
    let Some(old_rows) = text.field_rows_painted(id, state, at) else {
        return Vec::new();
    };
    let Some((new_rows, new_caret)) = text.field_rows_now(state, at) else {
        return Vec::new();
    };
    let height = f64::from(size.height);
    let mut bands = row_bands(
        &old_rows,
        &new_rows,
        (old_caret.y0, old_caret.y1),
        (new_caret.y0, new_caret.y1),
        height,
    );
    let margin = old_rows
        .iter()
        .chain(new_rows.iter())
        .map(|row| row.bottom - row.top)
        .fold(0.0_f64, f64::max);
    let Some(selected) = selection_bands(text, state, at, before.selection, now.selection, margin)
    else {
        return Vec::new();
    };
    bands.extend(selected);
    let width = f64::from(size.width);
    let rects: Vec<Rect> = bands
        .into_iter()
        .map(|(top, bottom)| {
            round_out(
                now.composed
                    .transform_rect_bbox(Rect::new(0.0, top, width, bottom))
                    .inflate(MARGIN, MARGIN),
            )
            .intersect(now.painted)
        })
        .filter(|rect| rect.area() > 0.0)
        .collect();
    if rects.is_empty() { Vec::new() } else { rects }
}

/// Perf (select-extend): whether the caret of `before` and of `now` were both painted and the
/// change between them is one `row_rects` and `follow_rects` can judge by rows: no selection or
/// composition on either side (`caret_eligible`), or a selection (the caret is painted over it)
/// with the same text, composition and colored ranges on both (`body`) and a changed cursor or
/// anchor only.
fn caret_pair(before: &Record, now: &Record) -> bool {
    (before.caret && now.caret)
        || (before.shown && now.shown && now.body != 0 && before.body == now.body)
}

/// Perf (select-extend): the node-coordinate bands (top, bottom) of the rows whose highlight
/// differs between the selection `old` and `new` (byte offsets, low to high; the cursor twice
/// when nothing is selected): the rows of the bytes that one selection covers and the other does
/// not, each interval from its first row to its last with a margin of the tallest row, since what
/// the highlight's rounded corners and a glyph reach past a row is under the neighbors. Empty
/// when no highlight is drawn on either side (a moved caret alone is the caret's two rows) and
/// `None` when the rows of an interval cannot be found.
fn selection_bands(
    text: &mut TextRenderer,
    state: &TextFieldState,
    at: crate::TextPlacement,
    old: (usize, usize),
    new: (usize, usize),
    margin: f64,
) -> Option<Vec<(f64, f64)>> {
    if old.0 == old.1 && new.0 == new.1 {
        return Some(Vec::new());
    }
    let mut bands = Vec::new();
    for (a, b) in [(old.0, new.0), (old.1, new.1)] {
        let (start, end) = (a.min(b), a.max(b));
        if start == end {
            continue;
        }
        let rects = text.field_range_rects(state, at, start, end);
        let top = rects.iter().map(|rect| rect.y0).reduce(f64::min)?;
        let bottom = rects.iter().map(|rect| rect.y1).reduce(f64::max)?;
        // An interval may start or end on a row boundary or an empty line; a row of margin on
        // each side covers that.
        bands.push((top - margin, bottom + margin));
    }
    Some(bands)
}

/// Perf (R1a): the node-coordinate bands (top, bottom) that a change from `old` rows to `new`
/// damages: the span of the rows that differ (to `height`, the bottom of the node, when there are
/// more or fewer rows, since everything below moved), and each caret's row, all with a margin of
/// the tallest row on each side, for what a glyph reaches past its row.
fn row_bands(
    old: &crate::text::RowSigs,
    new: &crate::text::RowSigs,
    old_caret: (f64, f64),
    new_caret: (f64, f64),
    height: f64,
) -> Vec<(f64, f64)> {
    let margin = old
        .iter()
        .chain(new.iter())
        .map(|row| row.bottom - row.top)
        .fold(0.0_f64, f64::max);
    let common = old.len().min(new.len());
    let first = (0..common).find(|&i| old.row(i) != new.row(i));
    let mut bands = Vec::new();
    if old.len() != new.len() {
        let from = match first {
            Some(i) => old.row(i).top.min(new.row(i).top),
            None => old
                .get(common)
                .or(new.get(common))
                .map_or(0.0, |row| row.top),
        };
        bands.push((from, height.max(from)));
    } else if let Some(first) = first {
        let last = (0..common)
            .rev()
            .find(|&i| old.row(i) != new.row(i))
            .unwrap_or(first);
        bands.push((
            old.row(first).top.min(new.row(first).top),
            old.row(last).bottom.max(new.row(last).bottom),
        ));
    }
    bands.push(old_caret);
    bands.push(new_caret);
    bands
        .into_iter()
        .map(|(top, bottom)| (top - margin, bottom + margin))
        .collect()
}

/// Perf (F4): the window rects that a change of `id`'s overlay damages, if that is all that
/// changed between `before` and `now` and where each part is painted is known: the caret's rect
/// for a blink, the bar's rects for a fade, both when both changed. Whatever is not certain
/// (another change, a part that was not painted or not painted in this state, one that reaches
/// outside what the node is recorded as painting) returns no rects, and the whole node is
/// damaged, as before.
fn overlay_rects(
    tree: &Tree,
    id: NodeId,
    before: &Record,
    now: &Record,
    text: &TextRenderer,
) -> Vec<Rect> {
    let caret = before.overlay != now.overlay;
    let bar = before.bar != now.bar;
    if !((caret || bar)
        && before.base == now.base
        && before.painted == now.painted
        && before.z_index == now.z_index)
    {
        return Vec::new();
    }
    let mut rects = Vec::new();
    if caret {
        let Some(rect) = caret_rect(id, before, now, text) else {
            return Vec::new();
        };
        rects.push(rect);
    }
    if bar {
        let Some(found) = bar_rects(tree, id, now) else {
            return Vec::new();
        };
        rects.extend(found);
    }
    rects
}

/// Perf (F4): the window rect that a blink of `id`'s caret damages. The caret is where the last
/// paint of this very state (the same `base`) put it, in either phase of the blink, so the
/// frame that shows the caret and the frame that hides it damage the same rect. `None` for a
/// caret that was not painted or not painted in this state, or one that reaches outside what the
/// node is recorded as painting.
fn caret_rect(id: NodeId, before: &Record, now: &Record, text: &TextRenderer) -> Option<Rect> {
    if !(before.caret && now.caret) {
        return None;
    }
    let local = text.caret_paint(id, now.base)?;
    // The antialiasing margin of any painted rect, rounded out to whole pixels.
    let rect = round_out(
        now.composed
            .transform_rect_bbox(local)
            .inflate(MARGIN, MARGIN),
    );
    now.painted.contains_rect(rect).then_some(rect)
}

/// Perf (F4): the window rects that a fade of `id`'s scrollbar damages: for each axis whose bar
/// shows, the box of everything the bar paints (track, thumb, arrows) with a margin. The
/// geometry is the paint's own (`Tree::scroll_thumbs`, as `paint_scrollbars` reads it) of the
/// state `now` records; the fade is not in `base`, and everything the geometry depends on (the
/// scroll offsets, the box, the content's extent, the bar's settings) is, so a state that
/// differs in them is not judged here. `None` (the whole node is damaged) for a node that is not
/// drawn plainly (a blur, a blend mode, a mask or a shader here or above it: the pixels in a
/// rect would then depend on pixels outside it), no bar showing, or a bar reaching outside what
/// the node is recorded as painting.
fn bar_rects(tree: &Tree, id: NodeId, now: &Record) -> Option<Vec<Rect>> {
    let node = tree.get(id)?;
    let plain = |n: &Node| {
        n.shader.is_none()
            && n.paint.blur.current <= 0.0
            && n.paint.backdrop_blur.current <= 0.0
            && n.paint.blend == engine_core::Blend::Normal
            && n.paint.mask.is_none()
    };
    if !plain(node)
        || !tree
            .ancestors(id)
            .skip(1)
            .all(|a| tree.get(a).is_some_and(plain))
    {
        return None;
    }
    let thumbs = tree.scroll_thumbs(id)?;
    let mut rects = Vec::new();
    for thumb in thumbs.iter().flatten() {
        let local = thumb.painted(true).reduce(|a, b| a.union(b))?;
        let bar = now.composed.transform_rect_bbox(local);
        if !now.painted.contains_rect(round_out(bar)) {
            return None;
        }
        rects.push(round_out(bar.inflate(MARGIN, MARGIN)));
    }
    (!rects.is_empty()).then_some(rects)
}

/// What a node is placed under, for `Record::context`.
fn context_hash(
    transform: Affine,
    visible: Rect,
    opacity: f64,
    parent: Option<NodeId>,
    order: usize,
) -> u64 {
    let mut hasher = FINGERPRINT.build_hasher();
    affine(&mut hasher, transform);
    rect(&mut hasher, visible);
    num(&mut hasher, opacity);
    parent.hash(&mut hasher);
    order.hash(&mut hasher);
    hasher.finish()
}

/// Whether painting `node` depends on other nodes or on the clock, so it
/// cannot be judged from its own state: a shader, or a backdrop blur.
fn is_special(node: &Node) -> bool {
    node.shader.is_some() || node.paint.backdrop_blur.current > 0.0
}

/// What a `DamageTracker` has done since it was made: plain counts, deterministic, for the
/// benchmark (`tests/editor_bench.rs`) to subtract two readings of.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DamageStats {
    /// Walks of the whole tree (the first frame, a changed layout epoch, any bail).
    pub full_walks: u64,
    /// Walks that finished by visiting only the changed nodes and what leads to them.
    pub incremental_walks: u64,
    /// Nodes whose pixels were hashed (`record_hasher`), in full walks and in incremental
    /// ones, a bailed incremental walk's work included.
    pub nodes_fingerprinted: u64,
    /// R1e: frames a text input's scroll was carried by a copy of its box (`plan_field_shift`).
    pub field_shifts: u64,
    /// R1e: scrolls of a text input that were not carried by a copy, by why: both offsets moved
    /// (`declined_axis`), the text or the caret changed in a way `follow_rects` does not take
    /// (`declined_rows`), a move that is not a whole number of pixels (`declined_whole`), and a
    /// move that keeps under a quarter of the box (`declined_kept`).
    pub declined_axis: u64,
    /// R1e: see `declined_axis`.
    pub declined_rows: u64,
    /// R1e: see `declined_axis`.
    pub declined_whole: u64,
    /// R1e: see `declined_axis`.
    pub declined_kept: u64,
    /// R1e: shifts whose pieces were more than `MAX_RECTS` rects (joined by `merge`, which unions
    /// pieces that touch).
    pub shift_over_rects: u64,
    /// R1e: shifts whose damage came out as a full frame after all (too many pieces joined, or
    /// over half the window).
    pub field_shift_full: u64,
    /// R1e: the area the pieces of the shifts counted in `field_shift_full` covered (within the
    /// window), in millionths of the window's area, summed over those shifts.
    pub field_shift_full_area: u64,
    /// R1e: how many pieces those shifts had, summed.
    pub field_shift_full_rects: u64,
}

/// Why `plan_field_shift` turned a scroll of a text input down (see `DamageStats`).
#[derive(Clone, Copy)]
enum Decline {
    Axis,
    Rows,
    Whole,
    Kept,
}

impl DamageStats {
    /// One node's pixels are about to be hashed.
    fn count_fingerprint(&mut self) {
        self.nodes_fingerprinted += 1;
    }
}

/// Remembers each node's painted rect and fingerprint from the last frame.
pub struct DamageTracker {
    records: SecondaryMap<NodeId, Record>,
    /// 0.5.4 (#104): the frame being built, kept between calls so its
    /// storage is reused instead of allocated each frame.
    spare: SecondaryMap<NodeId, Record>,
    size: Option<(u16, u16)>,
    /// 0.5.1 (#70): the window's clock, in seconds, which an animated
    /// shader's pixels depend on.
    time: f32,
    /// 0.5.4 (#102): the display scale; layout is logical, the painted rects
    /// and the window physical.
    scale: f64,
    /// 0.5.4 (#125): the state of the tree the records were made against, so
    /// the next call can tell what else besides touched nodes moved.
    layout_epoch: Option<u64>,
    focused: Option<NodeId>,
    fonts: u64,
    root: Option<NodeId>,
    /// The last full walk met a shader or a backdrop blur: such a tree is
    /// walked in full, as those paint from other nodes and the clock.
    special: bool,
    /// R2: the last full walk met a shader that paints from the clock (animated) or from other
    /// nodes (inputs): every frame is its to judge, so every call is a full walk.
    clock_bound: bool,
    /// R2: the backdrop blurs of the last walk (the nodes recorded with a positive sigma). Their
    /// pixels follow what is behind them, which `expand_backdrops` adds to the damage.
    backdrops: Vec<NodeId>,
    /// R2: the shader nodes of the last walk, each with what its shader was then
    /// (`shader_stamp`). A shader's uniforms and module are set through the shared shader, not
    /// through the node, so nothing marks the node as written: the stamps are compared first.
    shaders: Vec<(NodeId, u64)>,
    /// Walk only the nodes that changed (default). Off, every call walks the
    /// whole tree.
    incremental: bool,
    /// The nodes the last call walked.
    visited: usize,
    /// Debug aid: a second, full-walk tracker whose answer the incremental
    /// one must cover. See `with_verification`.
    verify: Option<Box<DamageTracker>>,
    /// 0.5.4 (#126): tell a scroll from a change (default; see `Shift`).
    scroll_blit: bool,
    /// A scroll is carried by a copy only when at least this many nodes move
    /// with it: below that, redrawing them costs less than the copies.
    scroll_blit_min_nodes: usize,
    shift: Option<Shift>,
    stats: DamageStats,
    /// R1e: how often `plan_field_shift` (which only reads the tracker) turned a scroll down, by
    /// `Decline`; read into `DamageStats` by `stats()`.
    declined: [std::sync::atomic::AtomicU64; 4],
    /// 0.6.18: the rects the last frame drew a row drag's ghost and line in (physical pixels).
    shown: Vec<Rect>,
}

/// One frame's walk (`walk::Visitor`): the records it builds and what it
/// needs to build them.
struct Recorder<'a> {
    tree: &'a Tree,
    time: f32,
    text: &'a mut TextRenderer,
    records: &'a mut SecondaryMap<NodeId, Record>,
    /// `Record::context` of the root, which has no parent record to read.
    root_context: u64,
    special: bool,
    clock_bound: bool,
    backdrops: Vec<NodeId>,
    shaders: Vec<(NodeId, u64)>,
    visited: usize,
    stats: &'a mut DamageStats,
}

impl Default for DamageTracker {
    fn default() -> Self {
        let mut tracker = Self::default_plain();
        tracker.incremental = std::env::var_os("TESS_RE_DAMAGE_FULL").is_none();
        tracker.scroll_blit = std::env::var_os("TESS_RE_SCROLL_BLIT_OFF").is_none();
        if let Some(n) = std::env::var("TESS_RE_SCROLL_BLIT_MIN_NODES")
            .ok()
            .and_then(|v| v.parse().ok())
        {
            tracker.scroll_blit_min_nodes = n;
        }
        if std::env::var_os("TESS_RE_DAMAGE_VERIFY").is_some() {
            tracker.verify = Some(Box::new(Self::full_only()));
        }
        tracker
    }
}

/// A call to the incremental walk that must hand over to the full one: it
/// met something it cannot judge from the changed nodes alone.
struct Bail;

impl DamageTracker {
    pub fn new() -> Self {
        Self::default()
    }

    /// A tracker that always walks the whole tree.
    fn full_only() -> Self {
        Self {
            incremental: false,
            verify: None,
            scroll_blit: false,
            ..Self::default_plain()
        }
    }

    fn default_plain() -> Self {
        Self {
            records: SecondaryMap::new(),
            spare: SecondaryMap::new(),
            size: None,
            time: 0.0,
            scale: 1.0,
            layout_epoch: None,
            focused: None,
            fonts: 0,
            root: None,
            special: false,
            clock_bound: false,
            backdrops: Vec::new(),
            shaders: Vec::new(),
            incremental: true,
            visited: 0,
            verify: None,
            scroll_blit: true,
            scroll_blit_min_nodes: SCROLL_BLIT_MIN_NODES,
            shift: None,
            stats: DamageStats::default(),
            declined: Default::default(),
            shown: Vec::new(),
        }
    }

    /// A tracker that also walks the whole tree on every call, and panics
    /// when what the incremental walk reports misses a change the full walk
    /// finds. Set `TESS_RE_DAMAGE_VERIFY` to get one from `new`, to run the test
    /// suites under it.
    pub fn with_verification() -> Self {
        Self {
            verify: Some(Box::new(Self::full_only())),
            ..Self::default_plain()
        }
    }

    /// A tracker that walks the whole tree on every call (no shortcut), for
    /// comparing against.
    pub fn without_shortcuts() -> Self {
        Self::full_only()
    }

    /// A tracker that walks the whole tree and never plans a scroll shift, to
    /// compare against.
    pub fn without_scroll_blit() -> Self {
        Self {
            scroll_blit: false,
            ..Self::default_plain()
        }
    }

    /// Sets how many nodes must move with a scroll for it to be carried by a
    /// copy (default `SCROLL_BLIT_MIN_NODES`); `0` always carries it.
    pub fn set_scroll_blit_min_nodes(&mut self, nodes: usize) {
        self.scroll_blit_min_nodes = nodes;
    }

    /// 0.5.4 (#149): what each node and its subtree paint, as of the last
    /// `damage` call, for a paint walk to skip a subtree that misses the damage.
    /// `None` when that cannot be trusted: nothing walked yet, or the tree has
    /// a shader or backdrop blur, which paint from other nodes.
    pub fn extents(&self) -> Option<Extents<'_>> {
        (!self.special && !self.records.is_empty()).then_some(Extents(&self.records))
    }

    /// The scroll shift the last `damage` call found, if any: apply it to the
    /// kept frame before redrawing that call's damage (which is `Rects`
    /// whenever this is `Some`).
    pub fn take_shift(&mut self) -> Option<Shift> {
        self.shift.take()
    }

    /// What the tracker has done since it was made (`DamageStats`), for benchmarks.
    pub fn stats(&self) -> DamageStats {
        use std::sync::atomic::Ordering::Relaxed;
        let mut stats = self.stats;
        stats.declined_axis = self.declined[0].load(Relaxed);
        stats.declined_rows = self.declined[1].load(Relaxed);
        stats.declined_whole = self.declined[2].load(Relaxed);
        stats.declined_kept = self.declined[3].load(Relaxed);
        stats
    }

    /// R1e: counts that a scroll of a text input was turned down, and says so (`None`).
    fn decline<T>(&self, why: Decline) -> Option<T> {
        self.declined[why as usize].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        None
    }

    /// How many nodes the last `damage` call walked.
    pub fn visited(&self) -> usize {
        self.visited
    }

    /// Sets the time, in seconds, the next `damage` call sees: an animated
    /// shader's node is damaged whenever it changes.
    pub fn set_time(&mut self, seconds: f32) {
        self.time = seconds;
    }

    /// Sets the display scale (default 1). A change forgets the last frame,
    /// so the next `damage` is `Full`.
    pub fn set_scale(&mut self, scale: f64) {
        if self.scale != scale {
            self.scale = scale;
            self.reset();
        }
    }

    /// Forgets the last frame, so the next `damage` is `Full` -- for when
    /// the target's contents were lost (a recreated `PersistentTarget`).
    pub fn reset(&mut self) {
        self.records.clear();
        self.size = None;
        self.shown.clear();
        if let Some(shadow) = &mut self.verify {
            shadow.reset();
        }
    }

    /// What changed in `root`'s tree, painted into a `width` x `height`
    /// window, since the last call.
    pub fn damage(
        &mut self,
        tree: &Tree,
        root: NodeId,
        width: u16,
        height: u16,
        text: &mut TextRenderer,
    ) -> Damage {
        self.shift = None;
        let result = self.damage_unverified(tree, root, width, height, text);
        if let Some(mut shadow) = self.verify.take() {
            shadow.time = self.time;
            shadow.scale = self.scale;
            let full = shadow.damage(tree, root, width, height, text);
            // A scroll shift stands in for the moved nodes' rects: the pixel
            // tests are what check it. The records must agree regardless.
            assert!(
                self.shift.is_some() || covers(&result, &full, f64::from(width), f64::from(height)),
                "the incremental damage walk missed a change.\n  incremental: {result:?}\n  full walk:   {full:?}"
            );
            // The records themselves must agree too: a record the incremental
            // walk left stale would only show up as a miss later.
            if let Some(why) = self.records_differ(&shadow) {
                panic!("the incremental damage walk's records differ from the full walk's: {why}");
            }
            self.verify = Some(shadow);
        }
        result
    }

    /// Why this tracker's records differ from `full`'s, if they do.
    fn records_differ(&self, full: &DamageTracker) -> Option<String> {
        for (id, theirs) in &full.records {
            match self.records.get(id) {
                None => {
                    return Some(format!(
                        "{id:?} has no record; full walk: {:?}",
                        theirs.painted
                    ));
                }
                Some(mine) if !mine.extent.contains_rect(theirs.extent) => {
                    return Some(format!(
                        "{id:?} has the subtree extent {:?} here, which misses the full walk's {:?}",
                        mine.extent, theirs.extent
                    ));
                }
                Some(mine) if !mine.same_pixels(theirs) => {
                    return Some(format!(
                        "{id:?} paints {:?} here and {:?} in the full walk",
                        mine.painted, theirs.painted
                    ));
                }
                Some(_) => {}
            }
        }
        self.records
            .iter()
            .find(|(id, _)| !full.records.contains_key(*id))
            .map(|(id, mine)| {
                format!(
                    "{id:?} has a record ({:?}) the full walk does not",
                    mine.painted
                )
            })
    }

    fn damage_unverified(
        &mut self,
        tree: &Tree,
        root: NodeId,
        width: u16,
        height: u16,
        text: &mut TextRenderer,
    ) -> Damage {
        let window = Rect::new(0.0, 0.0, f64::from(width), f64::from(height));
        let epoch = tree.layout_epoch();
        let fonts = text.font_generation();
        let focused = tree.focused();
        // Always drained, so what a full walk covers is not counted twice.
        let touched = tree.take_touched();
        let first = self.size != Some((width, height));
        let usable = self.incremental
            && !first
            && !self.clock_bound
            && self.shaders_unchanged(tree)
            && !touched.all
            && self.root == Some(root)
            && self.layout_epoch == Some(epoch)
            && self.fonts == fonts
            && !self.records.is_empty();
        let result = if usable {
            self.incremental_walk(tree, root, window, &touched, focused, text)
        } else {
            Err(Bail)
        };
        let mut changes = match result {
            Ok(changes) => Some(changes),
            Err(Bail) => self.full_walk(tree, root, window, width, height, text),
        };
        if let Some(changes) = &mut changes {
            self.expand_backdrops(tree, changes);
        }
        // 0.6.18: what a drag of a `reorderable` row draws over the tree is no node's paint:
        // the frame that draws it, and the one that stops, redraw its rects, and a scroll is
        // never carried by a copy under it (the copy would carry the ghost's pixels too).
        let shown: Vec<Rect> = tree
            .reorder_visuals()
            .map(|visuals| {
                let s = self.scale;
                let scaled = |r: Rect| Rect::new(r.x0 * s, r.y0 * s, r.x1 * s, r.y1 * s);
                let mut out = Vec::with_capacity(2);
                if let Some((line, _)) = visuals.line {
                    out.push(round_out(scaled(line.inflate(1.0, 1.0))));
                }
                if let Some(ghost) = &visuals.ghost {
                    let bounds = scaled(ghost.bounds);
                    // What the row's subtree painted last frame (shadows and overflowing
                    // children included), moved to where the copy is; a row with no record yet
                    // gets a margin instead.
                    let reach = match self.records.get(ghost.row) {
                        Some(record) if !record.extent.is_zero_area() => bounds
                            .union(record.extent + ghost.offset * s)
                            .inflate(2.0, 2.0),
                        Some(_) => bounds.inflate(2.0, 2.0),
                        None => bounds.inflate(
                            engine_core::reorder::GHOST_REACH * s,
                            engine_core::reorder::GHOST_REACH * s,
                        ),
                    };
                    out.push(round_out(reach));
                }
                out
            })
            .unwrap_or_default();
        let drawing = !shown.is_empty() || !self.shown.is_empty();
        let damage = match changes {
            None => Damage::Full,
            Some(changes) => self.resolve(tree, changes, window, !drawing),
        };
        let damage = if !drawing {
            damage
        } else {
            match damage {
                Damage::Full => Damage::Full,
                Damage::None => merge(shown.iter().chain(&self.shown).copied().collect(), window),
                Damage::Rects(mut rects) => {
                    rects.extend(shown.iter().chain(&self.shown).copied());
                    merge(rects, window)
                }
            }
        };
        self.shown = shown;
        self.layout_epoch = Some(epoch);
        self.focused = focused;
        self.fonts = fonts;
        self.root = Some(root);
        damage
    }

    /// R2: every shader node still has the shader (and the uniforms and module versions) it had
    /// at the last walk.
    fn shaders_unchanged(&self, tree: &Tree) -> bool {
        self.shaders.iter().all(|&(id, stamp)| {
            tree.get(id)
                .and_then(|node| node.shader.as_ref())
                .is_some_and(|shader| shader_stamp(tree, self.time, shader) == stamp)
        })
    }

    /// R2: a backdrop blur shows what is behind it, so a node that changed within its reach
    /// (its box and three sigma around it) and is not painted after it changes what it paints:
    /// the blur is added to `changes` as repainted in place. A node under the blur is painted
    /// after it and never shows through it, so its changes do not count. This is the same for
    /// the full and the incremental walk, which is what lets the incremental one pass a tree
    /// with a blur in it (the blur's own record does not hold what lies behind it).
    fn expand_backdrops(&self, tree: &Tree, changes: &mut Vec<Change>) {
        if self.backdrops.is_empty() || changes.is_empty() {
            return;
        }
        let mut moved: Vec<(NodeId, Vec<Rect>)> = Vec::with_capacity(changes.len());
        for change in changes.iter() {
            let mut rects = Vec::new();
            change_rects(change, &mut rects);
            moved.push((change.id, rects));
        }
        let mut extra = Vec::new();
        for &blur in &self.backdrops {
            let Some(record) = self.records.get(blur) else {
                continue;
            };
            if changes.iter().any(|change| change.id == blur) {
                continue;
            }
            let sigma = tree
                .get(blur)
                .map_or(0.0, |n| n.paint.backdrop_blur.current);
            let reach = record.bounds.inflate(sigma * 3.0, sigma * 3.0);
            let behind = moved.iter().any(|(id, rects)| {
                rects.iter().any(|r| r.overlaps(reach))
                    && !tree.ancestors(*id).skip(1).any(|up| up == blur)
            });
            if behind {
                let snap = record.snap();
                extra.push(Change {
                    id: blur,
                    before: Some(snap),
                    after: Some(snap),
                    overlay: Vec::new(),
                    follow: None,
                });
            }
        }
        changes.extend(extra);
    }

    /// The whole tree, compared with the last frame's records.
    fn full_walk(
        &mut self,
        tree: &Tree,
        root: NodeId,
        window: Rect,
        width: u16,
        height: u16,
        text: &mut TextRenderer,
    ) -> Option<Vec<Change>> {
        self.spare.clear();
        let mut recorder = Recorder {
            tree,
            time: self.time,
            text,
            records: &mut self.spare,
            root_context: context_hash(Affine::scale(self.scale), window, 1.0, None, 0),
            special: false,
            clock_bound: false,
            backdrops: Vec::new(),
            shaders: Vec::new(),
            visited: 0,
            stats: &mut self.stats,
        };
        walk::walk(tree, root, Affine::scale(self.scale), window, &mut recorder);
        self.special = recorder.special;
        self.clock_bound = recorder.clock_bound;
        self.backdrops = std::mem::take(&mut recorder.backdrops);
        self.shaders = std::mem::take(&mut recorder.shaders);
        self.visited = recorder.visited;
        self.stats.full_walks += 1;

        let first = self.size != Some((width, height));
        // `spare` is now this frame; `records` (the last) becomes the next
        // frame's scratch.
        std::mem::swap(&mut self.records, &mut self.spare);
        let previous = &self.spare;
        self.size = Some((width, height));
        if first {
            return None;
        }

        let mut changes = Vec::new();
        for (id, now) in &self.records {
            match previous.get(id) {
                Some(before) if before.same_pixels(now) => {}
                before => changes.push(change_of(tree, id, before, now, text)),
            }
        }
        for (id, before) in previous {
            if !self.records.contains_key(id) {
                changes.push(Change {
                    id,
                    before: Some(before.snap()),
                    after: None,
                    overlay: Vec::new(),
                    follow: None,
                });
            }
        }
        Some(changes)
    }

    /// The damage for `changes`: a scroll shift and the little it leaves, if
    /// the changes are one, else every changed node's old and new rect.
    fn resolve(&mut self, tree: &Tree, changes: Vec<Change>, window: Rect, blit: bool) -> Damage {
        let mut pieces = None;
        if self.scroll_blit
            && blit
            && !self.special
            && let Some((shift, rects, disjoint)) = self
                .plan_shift(tree, &changes)
                .map(|(shift, rects)| (shift, rects, false))
                .or_else(|| {
                    self.plan_field_shift(tree, &changes)
                        .map(|(shift, rects)| (shift, rects, true))
                })
        {
            let damage = if disjoint {
                self.stats.shift_over_rects += u64::from(rects.len() > MAX_RECTS);
                let covered: f64 = rects
                    .iter()
                    .map(|r| r.intersect(window))
                    .filter(|r| !r.is_zero_area())
                    .map(|r| r.area())
                    .sum();
                pieces = Some((rects.len() as u64, covered / window.area().max(1.0)));
                keep_apart(rects, window)
            } else {
                merge(rects, window)
            };
            // Nothing to save when most of the window is redrawn anyway.
            if matches!(damage, Damage::Rects(_)) {
                self.stats.field_shifts += u64::from(disjoint);
                self.shift = Some(shift);
                return damage;
            }
            self.stats.field_shift_full += u64::from(disjoint);
            if let Some((count, fraction)) = pieces {
                self.stats.field_shift_full_rects += count;
                self.stats.field_shift_full_area += (fraction * 1e6).round() as u64;
            }
        }
        merge(plain_rects(&changes), window)
    }

    /// R1b: whether `changes` are a text input scrolled up or down by whole device pixels and
    /// nothing else (the text, the caret, the selection and everything the input is are as they
    /// were, only `scroll_offset` moved; R1c: or the caret moved too, with the view following
    /// it, and the rows are the same, `follow_rects`): its box is then carried by a copy, and
    /// what is redrawn is the strip the copy leaves uncovered (with a margin for what glyphs
    /// reach past a row), the scrollbar's pieces and, for a caret that moved, its two rows.
    /// R1d: the same for the horizontal offset alone (a column strip at one side; the bar across
    /// the move is redrawn whole, and the bar along it as its caps, arrows and thumbs). The box must be plainly drawn, as for a scroll view
    /// (`blittable`: an opaque plain background, no border, no rounded corners, no blur, blend,
    /// mask or shader here or above), whole-pixel and not clipped by an ancestor, with no outline
    /// and no children, and nothing else may paint within it (a copy would carry such pixels).
    /// Anything else is `None`: the input is damaged as before.
    fn plan_field_shift(&self, tree: &Tree, changes: &[Change]) -> Option<(Shift, Vec<Rect>)> {
        let [change] = changes else {
            return None;
        };
        let (Some(before), Some(after)) = (&change.before, &change.after) else {
            return None;
        };
        let id = change.id;
        // R1c: a caret that moved with the view (`follow_rects`) is damaged as its two rows, so
        // its text hash and blink phase differ; without that, neither may.
        let follow = change.follow.as_deref();
        let moved_down = before.field_scroll.0 != after.field_scroll.0;
        let moved_across = before.field_scroll.1 != after.field_scroll.1;
        // Not a scroll of a text input: nothing to count. From here on a refusal is counted.
        if after.still == 0 || before.still != after.still || !(moved_down || moved_across) {
            return None;
        }
        if moved_down && moved_across {
            return self.decline(Decline::Axis);
        }
        if follow.is_none() && before.text != after.text {
            return self.decline(Decline::Rows);
        }
        // R1e: the scrollbar's fade (`bar`) may change along with the scroll: the lanes are
        // redrawn whole below.
        if (follow.is_none() && before.overlay != after.overlay)
            || before.painted != after.painted
            || before.composed != after.composed
            || before.z_index != after.z_index
            || before.parent != after.parent
        {
            return None;
        }
        // R1d: the offset that moved is the horizontal one.
        let horizontal = moved_across;
        let record = self.records.get(id)?;
        let node = tree.get(id)?;
        if !matches!(&node.kind, NodeKind::TextField(state) if state.multiline)
            || !node.children.is_empty()
            || tree.outline_of(id).is_some()
            || !blittable(tree, id)
        {
            return None;
        }
        // An input does not clip what is below it, so `child_visible` is what its ancestors leave
        // visible: the box itself must lie within that (not clipped), and paint nothing outside.
        let view = record.bounds;
        let [a, b, c, d, _, _] = record.composed.as_coeffs();
        let whole = |v: f64| (v - v.round()).abs() < 1e-6;
        if b != 0.0
            || c != 0.0
            || a <= 0.0
            || d <= 0.0
            || !(whole(view.x0) && whole(view.y0) && whole(view.x1) && whole(view.y1))
            || view.area() <= 0.0
            || record.child_visible.intersect(view) != view
            || view
                .inflate(MARGIN + 1.0, MARGIN + 1.0)
                .union(record.painted)
                != view.inflate(MARGIN + 1.0, MARGIN + 1.0)
            || (record.opacity - 1.0).abs() > 1e-9
        {
            return None;
        }
        // The content moves against the offset.
        let (dx, dy) = if horizontal {
            ((before.field_scroll.1 - after.field_scroll.1) * a, 0.0)
        } else {
            (0.0, (before.field_scroll.0 - after.field_scroll.0) * d)
        };
        if !dx.is_finite() || !dy.is_finite() || !whole(dx) || !whole(dy) {
            return self.decline(Decline::Whole);
        }
        let (dx, dy) = (dx.round(), dy.round());
        let moved = peniko::kurbo::Vec2::new(dx, dy);
        let kept = view.intersect(view + moved);
        if kept.height() <= 0.0 || kept.area() < view.area() * 0.25 {
            return self.decline(Decline::Kept);
        }
        // Nothing but the input and what it is drawn over may paint within its box.
        let above: HashSet<NodeId> = tree.ancestors(id).skip(1).collect();
        for (other, record) in &self.records {
            if other != id && !above.contains(&other) && record.painted.overlaps(view) {
                return None;
            }
        }
        let mut strip = if horizontal {
            if dx > 0.0 {
                Rect::new(view.x0, view.y0, view.x0 + dx + MARGIN, view.y1)
            } else {
                Rect::new(view.x1 + dx - MARGIN, view.y0, view.x1, view.y1)
            }
        } else if dy > 0.0 {
            Rect::new(view.x0, view.y0, view.x1, view.y0 + dy + MARGIN)
        } else {
            Rect::new(view.x0, view.y1 + dy - MARGIN, view.x1, view.y1)
        }
        .intersect(view);
        // What else the copy leaves wrong in the scrollbars (R1b, R1e). Each bar is a lane: its
        // track, thumb and arrows, one rect (a bar that fades along with the scroll, or whose
        // thumb moved, is wrong anywhere in it). The lane along the move is damaged once, as far
        // as the copy carried it; the lane across it is damaged where it is and where the copy
        // carried it. One rect each keeps a scroll within `MAX_RECTS`: the strip, a lane along,
        // a lane across and the caret's rows (which are cut beside the lanes: a full-width row
        // meeting a full-height lane would be joined with it into the whole box).
        let mut others: Vec<Rect> = Vec::new();
        let mut rows: Vec<Rect> = Vec::new();
        let mut along_lanes: Vec<Rect> = Vec::new();
        let mut across_lanes: Vec<Rect> = Vec::new();
        if let Some(thumbs) = tree.scroll_thumbs(id)
            && thumbs.iter().flatten().next().is_some()
        {
            let before_offsets = (before.field_scroll.1, before.field_scroll.0);
            let was = tree.scroll_thumbs_at(id, before_offsets)?;
            let to_window = |rect: Rect| record.composed.transform_rect_bbox(rect);
            let along = if horizontal {
                engine_core::ScrollAxis::Horizontal
            } else {
                engine_core::ScrollAxis::Vertical
            };
            for (now_thumb, was_thumb) in thumbs.iter().zip(&was) {
                let now_thumb = match (now_thumb, was_thumb) {
                    (Some(now_thumb), Some(_)) => now_thumb,
                    (None, None) => continue,
                    // A bar that came or went is not a scroll alone.
                    _ => return None,
                };
                let mut lane = to_window(now_thumb.track_rect).union(to_window(now_thumb.thumb));
                for arrow in now_thumb.arrows.iter().flatten() {
                    lane = lane.union(to_window(arrow.rect));
                }
                let lane = lane.inflate(MARGIN, MARGIN);
                if now_thumb.axis == along {
                    // The whole length of the box: a lane that stops short (at the corner by
                    // the other bar) would not run the whole way beside the caret's rows, which
                    // are cut to it, and they would be joined with it into the whole box.
                    let lane = if horizontal {
                        Rect::new(view.x0, lane.y0, view.x1, lane.y1)
                    } else {
                        Rect::new(lane.x0, view.y0, lane.x1, view.y1)
                    }
                    .intersect(view);
                    if lane.width() > 0.0 && lane.height() > 0.0 {
                        along_lanes.push(lane);
                    }
                } else {
                    rows.push(lane);
                    rows.push(lane + moved);
                }
            }
        }
        // A lane across the move joins the strip when they meet (the strip is as long as the box
        // is across it, as is the lane).
        for row in rows {
            let row = row.intersect(view);
            if row.width() <= 0.0 || row.height() <= 0.0 {
                continue;
            }
            if row.overlaps(strip) {
                strip = strip.union(row);
            } else {
                across_lanes.push(row);
            }
        }
        // A lane along the move does not run into one across it (they would be joined into the
        // whole box): it is cut where the one across begins.
        let along_lanes: Vec<Rect> = along_lanes
            .into_iter()
            .map(|lane| {
                across_lanes
                    .iter()
                    .fold(lane, |lane, across| trim_beside(lane, *across))
            })
            .collect();
        let lanes: Vec<Rect> = along_lanes.into_iter().chain(across_lanes).collect();
        others.extend(lanes.iter().copied());
        // The caret's rows, beside the lanes.
        for band in follow.unwrap_or_default() {
            // Cut to the box first: a row reaches past it by its margin, and a lane that spans
            // the box would then not span the row.
            let band = lanes
                .iter()
                .fold(band.intersect(view), |band, lane| trim_beside(band, *lane));
            others.push(band);
        }
        // What the strip covers is not damaged twice.
        let mut kept: Vec<Rect> = others
            .into_iter()
            .map(|r| {
                let r = r.intersect(view);
                if horizontal {
                    if dx > 0.0 {
                        Rect::new(r.x0.max(strip.x1), r.y0, r.x1, r.y1)
                    } else {
                        Rect::new(r.x0, r.y0, r.x1.min(strip.x0), r.y1)
                    }
                } else if dy > 0.0 {
                    Rect::new(r.x0, r.y0.max(strip.y1), r.x1, r.y1)
                } else {
                    Rect::new(r.x0, r.y0, r.x1, r.y1.min(strip.y0))
                }
            })
            .filter(|r| r.width() > 0.0 && r.height() > 0.0)
            .collect();
        merge_sharing_area(&mut kept);
        let mut rects = vec![strip];
        rects.extend(kept);
        Some((
            Shift {
                region: view,
                dx,
                dy,
            },
            rects,
        ))
    }

    /// 0.5.4 (#126): whether `changes` are one scroller's content moving
    /// as a block, so that its pixels can be copied instead of redrawn.
    ///
    /// Everything about it is conservative: any doubt returns `None` and the
    /// changes become ordinary damage. A scroller qualifies when its own change
    /// is only its offset; every node under it that moved did so by the same
    /// whole number of device pixels with its own content unchanged (what is
    /// new, gone or different is redrawn where it now is, and where its old
    /// pixels land); and nothing outside it changed or paints over it. Its
    /// background must be opaque and plain, so that what lies behind the
    /// content does not matter, its box square-cornered and whole-pixel, and
    /// nothing from it up the tree blends, blurs, fades or rounds its clip.
    fn plan_shift(&self, tree: &Tree, changes: &[Change]) -> Option<(Shift, Vec<Rect>)> {
        let mut scrolled = changes.iter().filter(|c| match (&c.before, &c.after) {
            (Some(b), Some(a)) => {
                a.scroll.is_some()
                    && b.scroll == a.scroll
                    && b.content == a.content
                    && b.composed == a.composed
                    && b.parent == a.parent
            }
            _ => false,
        });
        let scrolled_change = scrolled.next()?;
        let scroller = scrolled_change.id;
        if scrolled.next().is_some() {
            return None;
        }
        let record = self.records.get(scroller)?;
        record.scroll?;
        let view = record.child_visible;
        let [a, b, c, d, _, _] = record.composed.as_coeffs();
        let whole = |v: f64| (v - v.round()).abs() < 1e-6;
        if b != 0.0
            || c != 0.0
            || a <= 0.0
            || d <= 0.0
            || !(whole(view.x0) && whole(view.y0) && whole(view.x1) && whole(view.y1))
            || view.area() <= 0.0
            // Clipped by an ancestor: the scrollbar and corners are not where
            // the box says.
            || view != record.bounds
            || (record.opacity - 1.0).abs() > 1e-9
            || !blittable(tree, scroller)
        {
            return None;
        }

        let parents: HashMap<NodeId, Option<NodeId>> = changes
            .iter()
            .filter_map(|c| c.after.or(c.before).map(|s| (c.id, s.parent)))
            .collect();
        let parent_of = |id: NodeId| -> Option<NodeId> {
            match parents.get(&id) {
                Some(parent) => *parent,
                None => self.records.get(id).and_then(|r| r.parent),
            }
        };
        let inside = |id: NodeId| -> bool {
            let mut current = parent_of(id);
            for _ in 0..4096 {
                match current {
                    Some(p) if p == scroller => return true,
                    Some(p) => current = parent_of(p),
                    None => return false,
                }
            }
            false
        };
        let mut above = HashSet::new();
        let mut current = parent_of(scroller);
        while let Some(p) = current {
            above.insert(p);
            current = parent_of(p);
        }

        // How far what is inside moved: all of it alike, in whole pixels.
        let mut delta: Option<(f64, f64)> = None;
        let mut moved: HashSet<NodeId> = HashSet::new();
        for change in changes {
            let (Some(before), Some(after)) = (&change.before, &change.after) else {
                continue;
            };
            if change.id == scroller
                || before.content != after.content
                || before.parent != after.parent
                || !inside(change.id)
            {
                continue;
            }
            let (was, now) = (before.composed.as_coeffs(), after.composed.as_coeffs());
            if was[..4] != now[..4] {
                continue;
            }
            let step = (now[4] - was[4], now[5] - was[5]);
            match delta {
                None => delta = Some(step),
                Some(first)
                    if (first.0 - step.0).abs() < 1e-6 && (first.1 - step.1).abs() < 1e-6 => {}
                // Not a block: some moved differently.
                Some(_) => return None,
            }
            moved.insert(change.id);
        }
        let (dx, dy) = delta?;
        if !(whole(dx) && whole(dy)) || (dx == 0.0 && dy == 0.0) {
            return None;
        }
        // Too little moves for the copy to pay.
        if moved.len() < self.scroll_blit_min_nodes {
            return None;
        }
        let (dx, dy) = (dx.round(), dy.round());
        let kept = view.intersect(view + peniko::kurbo::Vec2::new(dx, dy));
        // Worth it only if most of the view is carried over.
        if kept.width() <= 0.0 || kept.height() <= 0.0 || kept.area() < view.area() * 0.25 {
            return None;
        }

        // Nothing outside the scroller may have changed within its view, and
        // nothing but it, its ancestors (behind it) and its contents may paint
        // there: a block copy would carry such pixels along.
        let touches = |s: &Snap| s.painted.overlaps(view);
        for change in changes {
            if change.id == scroller || inside(change.id) {
                continue;
            }
            if change.before.iter().chain(change.after.iter()).any(touches) {
                return None;
            }
        }
        let changed_ids: HashSet<NodeId> = changes.iter().map(|c| c.id).collect();
        let mut rects: Vec<Rect> = Vec::new();
        for (id, other) in &self.records {
            if !other.painted.overlaps(view) || id == scroller || above.contains(&id) {
                continue;
            }
            if !inside(id) {
                return None;
            }
            // Content that stayed put (a sticky header) is not carried by the
            // move: it is drawn again where it is.
            // (A changed node is covered below, with where its old pixels went.)
            if !moved.contains(&id) && !changed_ids.contains(&id) {
                rects.push(other.painted);
                // ...and the copy carried its pixels along with the rest.
                let ghost = (other.painted + peniko::kurbo::Vec2::new(dx, dy)).intersect(view);
                if ghost.width() > 0.0 && ghost.height() > 0.0 {
                    rects.push(ghost);
                }
            }
        }

        // What each change leaves to redraw.
        for change in changes {
            if change.id == scroller {
                continue;
            }
            if !inside(change.id) {
                rects.extend(plain_rects(std::slice::from_ref(change)));
                continue;
            }
            if moved.contains(&change.id) {
                continue;
            }
            // (A node that changed its z_index changed its whole subtree.)
            let reordered = matches!(
                (&change.before, &change.after),
                (Some(b), Some(a)) if b.z_index != a.z_index
            );
            if let Some(after) = &change.after {
                rects.push(if reordered {
                    after.extent
                } else {
                    after.painted
                });
            }
            // The copy puts the old pixels of a node that did not move with
            // the rest where the rest went.
            if let Some(before) = &change.before {
                let was = if reordered {
                    before.extent
                } else {
                    before.painted
                };
                let ghost = (was + peniko::kurbo::Vec2::new(dx, dy)).intersect(view);
                if ghost.width() > 0.0 && ghost.height() > 0.0 {
                    rects.push(ghost);
                }
            }
        }
        // The strip the move uncovered.
        if dy > 0.0 {
            rects.push(Rect::new(view.x0, view.y0, view.x1, kept.y0));
        } else if dy < 0.0 {
            rects.push(Rect::new(view.x0, kept.y1, view.x1, view.y1));
        }
        if dx > 0.0 {
            rects.push(Rect::new(view.x0, view.y0, kept.x0, view.y1));
        } else if dx < 0.0 {
            rects.push(Rect::new(kept.x1, view.y0, view.x1, view.y1));
        }
        // The scrollbar's thumb moved, and the copy carried its old pixels:
        // where it was and where it is.
        let (before, after) = match (&scrolled_change.before, &scrolled_change.after) {
            (Some(b), Some(a)) => (b.offset, a.offset),
            _ => return None,
        };
        let moved_by = peniko::kurbo::Vec2::new(dx, dy);
        // (The old thumbs' pixels are in the copy, `moved_by` along.)
        for thumb in thumb_rects(tree, scroller, before, record.composed) {
            rects.push((thumb + moved_by).inflate(2.0, 2.0).intersect(view));
        }
        for thumb in thumb_rects(tree, scroller, after, record.composed) {
            rects.push(thumb.inflate(2.0, 2.0).intersect(view));
        }
        Some((
            Shift {
                region: view,
                dx,
                dy,
            },
            rects,
        ))
    }

    /// 0.5.4 (#125): only the nodes that were written to since the last
    /// call, and what stands between them and the root.
    ///
    /// Nothing else can have changed pixels, because a node's pixels follow
    /// from its own state (reached only through the tree's node map, which
    /// notes every mutable access), its place (layout, whose epoch counts the
    /// passes that changed any node's computed box), what it is placed under (rechecked for every node
    /// reached), and a few tree-wide things (focus, fonts, scale, size, the
    /// root), all rechecked here. A shader or backdrop blur paints from other
    /// nodes and the clock: meeting one hands over to the full walk. So does
    /// anything else this cannot judge locally (`Bail`).
    fn incremental_walk(
        &mut self,
        tree: &Tree,
        root: NodeId,
        window: Rect,
        touched: &engine_core::Touched,
        focused: Option<NodeId>,
        text: &mut TextRenderer,
    ) -> Result<Vec<Change>, Bail> {
        let mut changed: HashSet<NodeId> = touched
            .ids
            .iter()
            .copied()
            .filter(|&id| tree.get(id).is_some())
            .collect();
        // The caret and cursor are drawn for the focused node only.
        if self.focused != focused {
            changed.extend(self.focused.into_iter().chain(focused));
        }
        let mut pass = Pass {
            tree,
            text,
            time: self.time,
            old: &self.records,
            dirty: HashMap::new(),
            registered: HashSet::new(),
            changed,
            updates: Vec::new(),
            removed: Vec::new(),
            changes: Vec::new(),
            visited: 0,
            stats: &mut self.stats,
            scale: self.scale,
        };
        pass.register();
        let base = Affine::scale(self.scale);
        pass.node(root, base, window, 1.0, None, 0, false)?;
        let Pass {
            updates,
            removed,
            changes,
            visited,
            ..
        } = pass;
        for id in removed {
            self.records.remove(id);
        }
        for (id, record) in updates {
            self.records.insert(id, record);
        }
        self.visited = visited;
        self.stats.incremental_walks += 1;
        Ok(changes)
    }
}

/// Each node's subtree extent (see `DamageTracker::extents`).
#[derive(Clone, Copy)]
pub struct Extents<'a>(&'a SecondaryMap<NodeId, Record>);

impl Extents<'_> {
    /// A rect that everything `id` and its descendants paint lies within.
    pub(crate) fn of(&self, id: NodeId) -> Option<Rect> {
        self.0.get(id).map(|r| r.extent)
    }
}

/// One call's incremental walk: reads the last frame's records, collects the
/// changes, and leaves applying them to the caller (so a `Bail` loses nothing).
struct Pass<'a> {
    tree: &'a Tree,
    text: &'a mut TextRenderer,
    time: f32,
    old: &'a SecondaryMap<NodeId, Record>,
    /// For each node on the way down to a changed one, the children that
    /// lead there.
    dirty: HashMap<NodeId, Vec<NodeId>>,
    /// Every node in `dirty`'s values, and the changed nodes.
    registered: HashSet<NodeId>,
    /// The nodes to walk again.
    changed: HashSet<NodeId>,
    updates: Vec<(NodeId, Record)>,
    removed: Vec<NodeId>,
    changes: Vec<Change>,
    visited: usize,
    stats: &'a mut DamageStats,
    /// The window's scale: what layout offsets snap to.
    scale: f64,
}

impl Pass<'_> {
    /// Marks every changed node and its ancestors, so the walk can find the
    /// changed ones from the root.
    fn register(&mut self) {
        let changed: Vec<NodeId> = self.changed.iter().copied().collect();
        for id in changed {
            let mut current = id;
            if !self.registered.insert(current) {
                continue;
            }
            while let Some(parent) = self.tree.get(current).and_then(|n| n.parent) {
                self.dirty.entry(parent).or_default().push(current);
                if !self.registered.insert(parent) {
                    break;
                }
                current = parent;
            }
        }
    }

    /// What `id` and everything under it paint, if it was reached: it has a
    /// record now.
    #[allow(clippy::too_many_arguments)]
    fn node(
        &mut self,
        id: NodeId,
        parent_transform: Affine,
        visible: Rect,
        parent_opacity: f64,
        parent: Option<NodeId>,
        order: usize,
        force: bool,
    ) -> Result<Option<Rect>, Bail> {
        let context = context_hash(parent_transform, visible, parent_opacity, parent, order);
        let old = self.old.get(id);
        let again = force
            || self.changed.contains(&id)
            || old.is_none_or(|o| o.context != context)
            // A child with a z_index can reorder its siblings, and the order
            // is part of what each one is: all of them are looked at.
            || (self.registered.contains(&id) && !self.plain(id, old))
            // An effect shader paints what is under it: a change below it is a change of its
            // own pixels, so it is the full walk's (R2).
            || (self.registered.contains(&id)
                && self.tree.get(id).is_some_and(|n| {
                    n.shader
                        .as_ref()
                        .is_some_and(|s| s.mode() == engine_core::ShaderMode::Effect)
                }));
        if !again {
            if self.registered.contains(&id) {
                return Ok(Some(self.pass_through(id)?));
            }
            return Ok(old.map(|o| o.extent));
        }
        self.visited += 1;
        let Some(v) = walk::resolve(
            self.tree,
            id,
            parent_transform,
            visible,
            parent_opacity,
            parent,
            order,
            self.scale,
        ) else {
            if old.is_some() {
                self.remove_subtree(id)?;
            }
            return Ok(None);
        };
        if is_special(v.node) || old.is_some_and(|o| o.special) {
            return Err(Bail);
        }
        self.stats.count_fingerprint();
        let (hasher, content, scroll, offset, overlay) = record_hasher(self.tree, self.time, &v);
        let (base, fingerprint) = seal(&hasher, overlay);
        if matches!(v.node.kind, NodeKind::TextField(_) | NodeKind::Terminal(_)) {
            self.text.note_field_stamp(id, base);
        }
        let painted = round_out(painted_rect(
            self.text, v.id, v.node, v.composed, v.w, v.h, v.bounds, v.visible,
        ));
        let mut record = Record {
            painted,
            fingerprint,
            base,
            overlay: overlay.caret,
            bar: overlay.bar,
            text: overlay.text,
            rest: overlay.rest,
            still: overlay.still,
            field_scroll: overlay.scroll,
            caret: caret_eligible(self.tree, v.id, v.node),
            body: overlay.body,
            selection: field_selection(v.node),
            shown: caret_shown(self.tree, v.id, v.node),
            extent: painted,
            z_index: v.node.z_index,
            offset,
            bounds: v.bounds,
            content,
            parent,
            scroll,
            composed: v.composed,
            child_visible: walk::child_visible(&v),
            opacity: v.opacity,
            context,
            children: Vec::new(),
            order,
            sorted: false,
            special: false,
        };
        match old {
            Some(before) if before.same_pixels(&record) => {}
            _ => self
                .changes
                .push(change_of(self.tree, id, old, &record, self.text)),
        }
        // A scroller's children are placed by its offset, which a child
        // cannot see (a scroll is a paint-time shift, not a layout change, since
        // #105): they are all walked again.
        let force_children = force
            || (self.changed.contains(&id)
                && matches!(
                    v.node.kind,
                    NodeKind::ScrollView(_) | NodeKind::VirtualList(_)
                ));
        let children = self.tree.children_in_paint_order(id);
        record.sorted = has_z_order(self.tree, v.node);
        for (index, &child) in children.iter().enumerate() {
            if let Some(extent) = self.node(
                child,
                record.composed,
                record.child_visible,
                record.opacity,
                Some(id),
                index,
                force_children,
            )? {
                record.children.push(child);
                record.extent = record.extent.union(extent);
            }
        }
        if let Some(before) = old
            && before.children != record.children
        {
            let now: HashSet<NodeId> = record.children.iter().copied().collect();
            for &gone in &before.children {
                if now.contains(&gone) {
                    continue;
                }
                match self.tree.get(gone) {
                    // Still here, under this node: its own visit dropped it.
                    Some(node) if node.parent == Some(id) => {}
                    // Moved elsewhere in the tree: not judged here.
                    Some(_) => return Err(Bail),
                    None => self.remove_subtree(gone)?,
                }
            }
        }
        let extent = record.extent;
        self.updates.push((id, record));
        Ok(Some(extent))
    }

    /// Whether the children of `id` paint in their own order, and so none of
    /// the ones to look at has a z_index to reorder the others: only dirty
    /// children can have changed theirs, so the check is theirs alone, and
    /// the list is neither sorted nor scanned.
    fn plain(&self, id: NodeId, old: Option<&Record>) -> bool {
        let Some(own) = old else { return false };
        !own.sorted
            && self.dirty.get(&id).is_none_or(|dirty| {
                dirty
                    .iter()
                    .all(|c| self.tree.get(*c).is_some_and(|n| n.z_index == 0))
            })
    }

    /// A node nothing changed in itself, with changed nodes below it: walks
    /// down to just those, placing them under its own record.
    fn pass_through(&mut self, id: NodeId) -> Result<Rect, Bail> {
        let Some(own) = self.old.get(id) else {
            return Err(Bail);
        };
        let Some(dirty) = self.dirty.get(&id) else {
            return Ok(own.extent);
        };
        // `plain` held when this node was judged to need no more than its
        // dirty children, so paint order is the child order.
        let children: std::borrow::Cow<'_, [NodeId]> = match self.tree.get(id) {
            Some(node) => std::borrow::Cow::Borrowed(&node.children),
            None => return Err(Bail),
        };
        let place = |child: NodeId, old: &SecondaryMap<NodeId, Record>| -> Option<usize> {
            // Where it was last time, nearly always still right.
            let hint = old.get(child).map(|r| r.order);
            match hint {
                Some(i) if children.get(i) == Some(&child) => Some(i),
                _ => children.iter().position(|k| *k == child),
            }
        };
        let mut targets: Vec<(usize, NodeId)> = if dirty.len() <= 16 {
            dirty
                .iter()
                .filter_map(|c| place(*c, self.old).map(|i| (i, *c)))
                .collect()
        } else {
            let wanted: HashSet<NodeId> = dirty.iter().copied().collect();
            children
                .iter()
                .enumerate()
                .filter(|(_, k)| wanted.contains(k))
                .map(|(i, k)| (i, *k))
                .collect()
        };
        targets.sort_by_key(|(i, _)| *i);
        let (composed, child_visible, opacity) = (own.composed, own.child_visible, own.opacity);
        // Which of the dirty children were reached before is whether they
        // have a record; the list is only copied if that changes.
        let mut reached: Option<Vec<NodeId>> = None;
        // Only ever grows here (the unchanged children are not looked at, so
        // the exact union is not known): still a rect nothing falls outside.
        let mut extent = own.extent;
        for (index, child) in targets {
            let had = self.old.contains_key(child);
            let now = self.node(
                child,
                composed,
                child_visible,
                opacity,
                Some(id),
                index,
                false,
            )?;
            if let Some(child_extent) = now {
                extent = extent.union(child_extent);
            }
            if now.is_some() != had {
                let list = reached.get_or_insert_with(|| own.children.clone());
                if now.is_some() {
                    list.push(child);
                } else {
                    list.retain(|c| *c != child);
                }
            }
        }
        if reached.is_some() || extent != own.extent {
            let mut record = own.clone();
            if let Some(children) = reached {
                record.children = children;
            }
            record.extent = extent;
            self.updates.push((id, record));
        }
        Ok(extent)
    }

    /// `id` is no longer painted: its rect, and every node below it that was.
    fn remove_subtree(&mut self, id: NodeId) -> Result<(), Bail> {
        let Some(record) = self.old.get(id) else {
            return Ok(());
        };
        if record.special {
            return Err(Bail);
        }
        self.changes.push(Change {
            id,
            before: Some(record.snap()),
            after: None,
            overlay: Vec::new(),
            follow: None,
        });
        self.removed.push(id);
        for &child in &record.children {
            // A node of this subtree that now hangs somewhere else was
            // reparented, and would be walked there: not judged here.
            if let Some(node) = self.tree.get(child)
                && node.parent != Some(id)
            {
                return Err(Bail);
            }
            self.remove_subtree(child)?;
        }
        Ok(())
    }
}

/// Every change's old and new painted rect (once, when it did not move).
/// A node whose `z_index` changed paints its whole subtree in a new place among
/// its siblings, so its rects are the subtrees' extents: its children can
/// overflow it, and nothing about them changed to say so.
fn plain_rects(changes: &[Change]) -> Vec<Rect> {
    let mut rects = Vec::new();
    for change in changes {
        change_rects(change, &mut rects);
    }
    rects
}

fn change_rects(change: &Change, rects: &mut Vec<Rect>) {
    match (&change.before, &change.after) {
        (Some(before), Some(after)) if before.z_index != after.z_index => {
            rects.push(before.extent);
            rects.push(after.extent);
        }
        (Some(before), Some(after)) => {
            // A change in place (a color, a glyph) needs its rect once, not
            // twice toward the `MAX_TRACKED` cap.
            if !change.overlay.is_empty() {
                // Only the overlay changed (`overlay_rects`).
                rects.extend_from_slice(&change.overlay);
                return;
            }
            if before.painted != after.painted {
                rects.push(before.painted);
            }
            rects.push(after.painted);
        }
        (Some(only), None) | (None, Some(only)) => rects.push(only.painted),
        (None, None) => {}
    }
}

/// Where a scroller's scrollbar is, in window pixels, with its offsets at
/// `offset` (`(main, x)`, see `Snap::offset`): every region it paints (the
/// track, the thumb, the arrows) of each axis whose bar shows -- none when it
/// shows none, one bar for a scroll view of one axis or a list, up to two for
/// a `both` view. The geometry is the paint's own (`Tree::scroll_thumbs_at`).
fn thumb_rects(tree: &Tree, scroller: NodeId, offset: (f64, f64), composed: Affine) -> Vec<Rect> {
    let Some(node) = tree.get(scroller) else {
        return Vec::new();
    };
    let offsets = match &node.kind {
        NodeKind::ScrollView(state) => state.offsets_at(offset.0, offset.1),
        NodeKind::VirtualList(_) => (0.0, offset.0),
        _ => return Vec::new(),
    };
    let Some(thumbs) = tree.scroll_thumbs_at(scroller, offsets) else {
        return Vec::new();
    };
    let track = node
        .kind
        .scroller()
        .is_some_and(|s| s.bar().settings.color(ScrollProp::TrackFill).is_some());
    thumbs
        .iter()
        .flatten()
        .flat_map(|thumb| thumb.painted(track))
        .map(|rect| composed.transform_rect_bbox(rect))
        .collect()
}

/// Whether a scroller's pixels can be carried by a block copy: nothing behind
/// it shows through (an opaque plain background), its box has no rounded
/// corners or border to move, and nothing from it up the tree blends,
/// blurs, rounds a clip, or runs a shader.
fn blittable(tree: &Tree, scroller: NodeId) -> bool {
    let Some(node) = tree.get(scroller) else {
        return false;
    };
    let paint = &node.paint;
    let rounded =
        |n: &Node| n.paint.corner_radius.current > 0.0 || n.paint.corner_radii_override.is_some();
    if !node.visible
        || node.shader.is_some()
        || paint.gradient.is_some()
        || paint.border_gradient.is_some()
        || paint.background.current.components[3] < 1.0 - 1e-6
        || paint.border_width.current > 0.0
        || rounded(node)
        || paint.blur.current > 0.0
        || paint.backdrop_blur.current > 0.0
        || paint.blend != engine_core::Blend::Normal
        || paint.mask.is_some()
    {
        return false;
    }
    tree.ancestors(scroller).skip(1).all(|id| {
        tree.get(id).is_some_and(|n| {
            n.shader.is_none()
                && n.paint.blur.current <= 0.0
                && n.paint.backdrop_blur.current <= 0.0
                && n.paint.blend == engine_core::Blend::Normal
                && n.paint.mask.is_none()
                && !(n.clips_children() && rounded(n))
        })
    })
}

/// Whether any of `node`'s children has a nonzero `z_index`, so that they
/// paint in an order other than their own.
fn has_z_order(tree: &Tree, node: &Node) -> bool {
    node.children
        .iter()
        .any(|c| tree.get(*c).is_some_and(|n| n.z_index != 0))
}

/// Whether `result` covers everything `full` reports (a change reported
/// twice, or reported more broadly, is fine; a change missed is not).
fn covers(result: &Damage, full: &Damage, width: f64, height: f64) -> bool {
    match (result, full) {
        (_, Damage::None) => true,
        (Damage::Full, _) => true,
        (Damage::None, _) => false,
        (Damage::Rects(_), Damage::Full) => {
            let Damage::Rects(rects) = result else {
                return false;
            };
            rects.iter().map(Rect::area).sum::<f64>() >= width * height - 1e-6
        }
        (Damage::Rects(mine), Damage::Rects(theirs)) => theirs.iter().all(|want| {
            // The rects do not overlap, so their overlaps with `want` add up.
            let got: f64 = mine
                .iter()
                .map(|r| r.intersect(*want))
                .filter(|r| r.width() > 0.0 && r.height() > 0.0)
                .map(|r| r.area())
                .sum();
            got >= want.area() - 1e-6
        }),
    }
}

/// The hashes a node's record is made of: its `fingerprint` so far (what a
/// record's whole identity is, still open for more), its `content` (what the
/// node is, apart from where it is and how far its own contents are
/// scrolled), and what tells a scroller. The same for the full walk and the
/// incremental one.
fn record_hasher(
    tree: &Tree,
    time: f32,
    v: &walk::Visit<'_>,
) -> (impl Hasher, u64, Option<ScrollInfo>, (f64, f64), Overlay) {
    // Fast and fixed-seed: a frame's fingerprints compare with the last
    // frame's, and nothing adversarial picks what's hashed.
    let mut content = FINGERPRINT.build_hasher();
    num(&mut content, v.opacity);
    rect(&mut content, v.visible);
    num(&mut content, v.w);
    num(&mut content, v.h);
    // Perf (F4): the overlay (a text input's blink phase, a scrollbar's fades) stays out of
    // `content_base`, and so out of `base`, but is in `content`, which stands for every pixel of
    // the node.
    let mut overlay = Overlay::default();
    node_fingerprint_with(
        &mut content,
        tree,
        time,
        v.id,
        v.node,
        false,
        Some(&mut overlay),
    );
    let content_base = content.finish();
    let mut content = overlay.with(content_base);
    if overlay.text != 0 {
        // The scroll offsets are in what the node is, as they always were.
        let mut mixed = FINGERPRINT.build_hasher();
        content.hash(&mut mixed);
        num(&mut mixed, overlay.scroll.0);
        num(&mut mixed, overlay.scroll.1);
        content = mixed.finish();
    }
    let (offset, scroll) = match &v.node.kind {
        NodeKind::ScrollView(state) => (
            (state.scroll.current, state.scroll_x.current),
            Some(ScrollInfo {
                horizontal: state.horizontal,
            }),
        ),
        NodeKind::VirtualList(state) => (
            (state.scroll_offset.current, 0.0),
            Some(ScrollInfo { horizontal: false }),
        ),
        _ => ((0.0, 0.0), None),
    };
    let mut hasher = FINGERPRINT.build_hasher();
    v.parent.hash(&mut hasher);
    v.order.hash(&mut hasher);
    affine(&mut hasher, v.composed);
    content_base.hash(&mut hasher);
    num(&mut hasher, offset.0);
    num(&mut hasher, offset.1);
    if overlay.text != 0 {
        // Perf (R1a): `rest` is everything the text input is apart from its text; `base` has the
        // text as well, as it did before.
        let mut rest = FINGERPRINT.build_hasher();
        v.parent.hash(&mut rest);
        v.order.hash(&mut rest);
        affine(&mut rest, v.composed);
        content_base.hash(&mut rest);
        num(&mut rest, offset.0);
        num(&mut rest, offset.1);
        // R1b: `still` is `rest` as it is whatever the scroll.
        overlay.still = rest.finish();
        num(&mut rest, overlay.scroll.0);
        num(&mut rest, overlay.scroll.1);
        overlay.rest = rest.finish();
        num(&mut hasher, overlay.scroll.0);
        num(&mut hasher, overlay.scroll.1);
        overlay.text.hash(&mut hasher);
    }
    (hasher, content, scroll, offset, overlay)
}

impl<'t> walk::Visitor<'t> for Recorder<'_> {
    /// The subtree is recorded: its extent is the node's own painted rect and
    /// its children's extents together.
    fn leave(&mut self, v: &walk::Visit<'t>) {
        let Some(own) = self.records.get(v.id) else {
            return;
        };
        let (mut extent, count) = (own.painted, own.children.len());
        for i in 0..count {
            let child = self.records[v.id].children[i];
            if let Some(record) = self.records.get(child) {
                extent = extent.union(record.extent);
            }
        }
        self.records[v.id].extent = extent;
    }

    /// Records every node the paint walk reaches -- the same `walk`, so
    /// the two can't disagree about which nodes are drawn.
    fn enter(&mut self, v: &walk::Visit<'t>) -> bool {
        self.visited += 1;
        let painted = round_out(painted_rect(
            self.text, v.id, v.node, v.composed, v.w, v.h, v.bounds, v.visible,
        ));
        // Fast and fixed-seed: a frame's fingerprints compare with the
        // last frame's, and nothing adversarial picks what's hashed.
        self.stats.count_fingerprint();
        let (hasher, content, scroll, offset, overlay) = record_hasher(self.tree, self.time, v);
        // 0.5.4 (#110): a backdrop blur shows what is behind it. What changes behind it is not
        // in its record (so the incremental walk can leave it unvisited): `expand_backdrops`
        // adds the blur to the damage of such a change, in both walks (R2).
        let sigma = v.node.paint.backdrop_blur.current;
        if sigma > 0.0 {
            self.backdrops.push(v.id);
        }
        // R2: pixels that follow the clock or other nodes can be judged only by a walk of the
        // whole tree.
        if let Some(shader) = &v.node.shader {
            if shader.animated() || !shader.inputs().is_empty() {
                self.clock_bound = true;
            }
            self.shaders
                .push((v.id, shader_stamp(self.tree, self.time, shader)));
        }
        let (base, fingerprint) = seal(&hasher, overlay);
        if matches!(v.node.kind, NodeKind::TextField(_) | NodeKind::Terminal(_)) {
            self.text.note_field_stamp(v.id, base);
        }
        self.special |= is_special(v.node);
        let context = match v.parent.and_then(|p| self.records.get(p)) {
            Some(parent) => context_hash(
                parent.composed,
                parent.child_visible,
                parent.opacity,
                v.parent,
                v.order,
            ),
            None => self.root_context,
        };
        if let Some(parent) = v.parent.and_then(|p| self.records.get_mut(p)) {
            parent.children.push(v.id);
        }
        self.records.insert(
            v.id,
            Record {
                special: is_special(v.node),
                painted,
                fingerprint,
                base,
                overlay: overlay.caret,
                bar: overlay.bar,
                text: overlay.text,
                rest: overlay.rest,
                still: overlay.still,
                field_scroll: overlay.scroll,
                caret: caret_eligible(self.tree, v.id, v.node),
                body: overlay.body,
                selection: field_selection(v.node),
                shown: caret_shown(self.tree, v.id, v.node),
                extent: painted,
                z_index: v.node.z_index,
                offset,
                bounds: v.bounds,
                content,
                parent: v.parent,
                scroll,
                composed: v.composed,
                child_visible: walk::child_visible(v),
                opacity: v.opacity,
                context,
                children: Vec::new(),
                order: v.order,
                sorted: has_z_order(self.tree, v.node),
            },
        );
        true
    }
}

/// What `node` paints, in window pixels: its own extent (`local_painted`)
/// under `composed`, a single-line text input's whole row, and an
/// antialiasing margin, within `visible`. 0.4.0: shared by the damage walk
/// and partial redraw's culling, so a node is repainted wherever it's
/// recorded as painting.
#[allow(clippy::too_many_arguments)]
pub(crate) fn painted_rect(
    text: &mut TextRenderer,
    id: NodeId,
    node: &Node,
    composed: Affine,
    w: f64,
    h: f64,
    bounds: Rect,
    visible: Rect,
) -> Rect {
    let local = local_painted(text, id, node, w, h);
    // Most nodes paint nothing outside their box, and the walk has already
    // bounded that box under `composed` (0.5.4, #104).
    let mut painted = if local == Rect::new(0.0, 0.0, w, h) {
        bounds
    } else {
        transformed_bounds(composed, local)
    };
    if let NodeKind::TextField(state) = &node.kind
        && !state.multiline
    {
        // A single-line input's text scrolls sideways past its box,
        // unclipped: take its whole row across the visible width.
        painted = painted.union(Rect::new(visible.x0, bounds.y0, visible.x1, bounds.y1));
    }
    painted.inflate(MARGIN, MARGIN).intersect(visible)
}

/// A path node's fill and stroke in its own coordinates, bounded without building the geometry:
/// the view-box fit is a uniform scale and a translation, so it maps the data's box exactly, and
/// a trimmed stroke lies within the whole path.
fn path_extent(node: &Node, state: &PathState, w: f64, h: f64) -> Rect {
    let bounds = fit_transform(state.view_box, w, h)
        .transform_rect_bbox(state.data.current.0.bounding_box());
    let half = state.stroke_style.reach(node.paint.border_width.current);
    bounds.inflate(half, half)
}

/// What `node` paints, in its own coordinates: its box, plus whatever
/// reaches past it.
fn local_painted(text: &mut TextRenderer, id: NodeId, node: &Node, w: f64, h: f64) -> Rect {
    let mut local = Rect::new(0.0, 0.0, w, h);
    // 0.5.4 (#110): a blur spreads the node's pixels about three standard
    // deviations past its box.
    let reach = node.paint.blur.current * 3.0;
    if reach > 0.0 {
        local = local.inflate(reach, reach);
    }
    // 0.6.11 (UXREQ-008): the outline ring, in either of its states (the extent may be wider
    // than what is drawn now, and a focus change then needs no wider rect than this).
    if let Some(outlines) = &node.paint.outline {
        let reach = outlines.reach();
        if reach > 0.0 {
            local = local.inflate(reach, reach);
        }
    }
    // A path's shadow is the path's own silhouette (0.6.12), which may lie past the node's box;
    // every other kind shadows its box.
    let shadowed = match &node.kind {
        NodeKind::Path(state) => path_extent(node, state, w, h),
        _ => Rect::new(0.0, 0.0, w, h),
    };
    for shadow in &node.paint.shadows.current.0 {
        if shadow.color.components[3] <= 0.0 {
            continue;
        }
        // A Gaussian blur with standard deviation `blur / 2` fades
        // out by 3 deviations; `blur * 2` is past that.
        let reach = shadow.spread.max(0.0) + shadow.blur * 2.0;
        local = local.union(Rect::new(
            shadowed.x0 + shadow.offset_x - reach,
            shadowed.y0 + shadow.offset_y - reach,
            shadowed.x1 + shadow.offset_x + reach,
            shadowed.y1 + shadow.offset_y + reach,
        ));
    }
    match &node.kind {
        NodeKind::Text(state) => {
            let (tw, th) = text.text_extent(state, w as f32, id);
            // Glyphs overhang their advance a little (italics,
            // ascenders); a quarter of the font size covers it.
            let overhang = f64::from(state.font_size) * 0.25;
            local = local.union(
                Rect::new(0.0, 0.0, f64::from(tw), f64::from(th)).inflate(overhang, overhang),
            );
        }
        NodeKind::Path(state) => {
            local = local.union(path_extent(node, state, w, h));
        }
        NodeKind::Canvas(state) => {
            for command in &state.commands {
                local = local.union(match command {
                    DrawCommand::FillRect {
                        x,
                        y,
                        width,
                        height,
                        ..
                    } => Rect::new(*x, *y, x + width, y + height),
                    DrawCommand::FillCircle { cx, cy, radius, .. } => {
                        Rect::new(cx - radius, cy - radius, cx + radius, cy + radius)
                    }
                    DrawCommand::StrokePath { path, width, .. } => {
                        path.bounding_box().inflate(width / 2.0, width / 2.0)
                    }
                });
            }
        }
        NodeKind::Terminal(state) => {
            // The whole cols x rows grid, unclipped, whatever the box.
            let natural = text.monospace_cell_size(&state.font_family, state.font_size);
            let (cw, ch) = state.cell_size(natural);
            local = local.union(Rect::new(
                0.0,
                0.0,
                f64::from(state.cols) * f64::from(cw),
                f64::from(state.rows) * f64::from(ch),
            ));
        }
        _ => {}
    }
    local
}

/// 0.5.1 (#66, #68): a shader's part in its node's pixels: which shader, in
/// which mode, whether its uniforms or module changed -- and what its inputs
/// hold now: an image node's current frame, or another shader's own
/// fingerprint, so a change anywhere upstream repaints the node.
fn shader_fingerprint(
    h: &mut impl Hasher,
    tree: &Tree,
    time: f32,
    shader: &std::sync::Arc<engine_core::Shader>,
    depth: usize,
) {
    1u8.hash(h);
    (std::sync::Arc::as_ptr(shader) as usize).hash(h);
    shader.mode().hash(h);
    shader.animated().hash(h);
    shader.versions().hash(h);
    // An animated shader paints differently every frame: the time is part
    // of what it painted.
    if shader.animated() {
        time.to_bits().hash(h);
    }
    for (_, input) in shader.inputs() {
        match tree.get(*input) {
            None => 0u8.hash(h),
            Some(node) => match (&node.kind, &node.shader) {
                (NodeKind::Image(state), _) => {
                    1u8.hash(h);
                    state.image.data.id().hash(h);
                }
                (_, Some(inner)) if depth < 16 => {
                    2u8.hash(h);
                    let size = tree.layout(*input).size;
                    size.width.to_bits().hash(h);
                    size.height.to_bits().hash(h);
                    shader_fingerprint(h, tree, time, inner, depth + 1);
                }
                _ => 3u8.hash(h),
            },
        }
    }
}

/// R2: what a shader was, for `DamageTracker::shaders_unchanged`.
fn shader_stamp(tree: &Tree, time: f32, shader: &std::sync::Arc<engine_core::Shader>) -> u64 {
    let mut h = FINGERPRINT.build_hasher();
    shader_fingerprint(&mut h, tree, time, shader, 0);
    h.finish()
}

/// 0.5.1 (#69): what `id`'s descendants paint, for an effect node: each one's
/// place in the tree, its box, and everything `node_fingerprint` hashes.
fn subtree_fingerprint(h: &mut impl Hasher, tree: &Tree, time: f32, id: NodeId) {
    for (index, &child) in tree.children_in_paint_order(id).iter().enumerate() {
        let Some(node) = tree.get(child) else {
            continue;
        };
        index.hash(h);
        let layout = tree.layout(child);
        let (sx, sy) = tree.scroll_shift(child);
        for v in [
            layout.location.x + sx as f32,
            layout.location.y + sy as f32,
            layout.size.width,
            layout.size.height,
        ] {
            v.to_bits().hash(h);
        }
        node_fingerprint(h, tree, time, child, node);
        subtree_fingerprint(h, tree, time, child);
    }
}

/// 0.5.1 (#69): the fingerprint of an effect node's subtree alone -- what its
/// offscreen content render depends on -- as a pass's staleness key.
pub(crate) fn effect_content_fingerprint(tree: &Tree, time: f32, id: NodeId) -> u64 {
    let mut hasher = FINGERPRINT.build_hasher();
    subtree_fingerprint(&mut hasher, tree, time, id);
    // The node's own paint is part of its content too.
    if let Some(node) = tree.get(id) {
        let mut own = FINGERPRINT.build_hasher();
        paint_fingerprint(&mut own, &node.paint);
        std::mem::discriminant(&node.kind).hash(&mut hasher);
        own.finish().hash(&mut hasher);
    }
    hasher.finish()
}

/// Everything about `node` itself that decides its pixels.
fn node_fingerprint(h: &mut impl Hasher, tree: &Tree, time: f32, id: NodeId, node: &Node) {
    node_fingerprint_with(h, tree, time, id, node, true, None);
}

/// `node_fingerprint`, optionally without how far a scroller is scrolled
/// (hashed apart, so a node whose only change is a scroll can be told).
fn node_fingerprint_with(
    h: &mut impl Hasher,
    tree: &Tree,
    time: f32,
    id: NodeId,
    node: &Node,
    with_offset: bool,
    overlay: Option<&mut Overlay>,
) {
    let Node {
        id: _,
        parent: _,
        // Children fingerprint themselves, with their paint order.
        children: _,
        visible,
        z_index,
        kind,
        // Layout reaches paint as the box size and composed transform.
        layout_style: _,
        paint,
        // Accessibility, hit testing, and the pointer shape paint nothing.
        access: _,
        hit_testable: _,
        // 0.5.4 (#139): where a sticky node is reaches paint through its composed
        // transform, which is hashed above.
        sticky: _,
        // 0.5.6 (#166): where a snapped item settles paints nothing itself.
        snap_align: _,
        // 0.5.6 (#161): a layout animation reaches paint through the style it
        // writes, so it changes the box size and position above.
        layout_anims: _,
        cursor: _,
        // 0.5.0 M3: which presses move the window; paints nothing.
        window_region: _,
        shader,
        // 0.5.7 (#176, #177): a fit-content side reaches paint as the box size.
        fit_content: _,
        // 0.5.7 (#178): a calc size reaches paint as the box size, likewise.
        calc_size: _,
        // 0.5.7 (#179): where an anchored node is reaches paint as its position.
        anchored: _,
        // 0.6.13: which children are chosen is the toolkit's to draw (a fill it sets itself).
        item_selectable: _,
        selection: _,
        // 0.6.18: which rows a list lets move is behavior; the dragged row's lifted look is its
        // state layer, hashed with the paint properties above.
        reorder: _,
        reorder_row: _,
        // The layout direction and the logical edges reach paint as the box and the
        // position (layout), and as a bar's edge (hashed with the bar's metrics below).
        direction: _,
        resolved_direction: _,
        text_direction: _,
        resolved_text_direction: _,
        logical_edges: _,
    } = node;
    visible.hash(h);
    z_index.hash(h);
    // 0.5.1 (#66): which shader, in which mode, and whether its uniforms or
    // module changed since it was last painted.
    match shader {
        None => 0u8.hash(h),
        Some(shader) => {
            shader_fingerprint(h, tree, time, shader, 0);
            // An effect's result depends on its whole subtree, so a change
            // anywhere in it repaints the node's box.
            if shader.mode() == engine_core::ShaderMode::Effect {
                subtree_fingerprint(h, tree, time, id);
            }
        }
    }
    paint_fingerprint(h, paint);
    std::mem::discriminant(kind).hash(h);
    // 0.5.1 (#44, #53): a node that draws its own content draws it inside its
    // padding, so padding is part of its pixels even when its box doesn't
    // change size. (A box's padding only moves its children, which
    // fingerprint themselves.)
    if matches!(
        kind,
        NodeKind::Text(_)
            | NodeKind::TextField(_)
            | NodeKind::Terminal(_)
            | NodeKind::Image(_)
            | NodeKind::Path(_)
            | NodeKind::Svg(_)
            | NodeKind::Canvas(_)
    ) {
        let pad = tree.layout(id).padding;
        for edge in [pad.left, pad.top, pad.right, pad.bottom] {
            edge.to_bits().hash(h);
        }
    }
    let focused = tree.focused() == Some(id);
    // 0.6.11 (UXREQ-008): the outline in force (the focus style while focus is shown, its
    // color resolved against the scheme), so a focus or scheme change repaints the node.
    match tree.outline_of(id) {
        None => 0u8.hash(h),
        Some(outline) => {
            1u8.hash(h);
            num(h, outline.width);
            num(h, outline.offset);
            color(h, outline.color);
            match outline.gap_color {
                None => 0u8.hash(h),
                Some(gap) => {
                    1u8.hash(h);
                    color(h, gap);
                }
            }
            match outline.radius {
                None => 0u8.hash(h),
                Some(radius) => {
                    1u8.hash(h);
                    num(h, radius);
                }
            }
        }
    }
    // 0.6.11: these kinds paint colors of the window's scheme where they have none of their
    // own, so a new scheme is a change to them.
    if matches!(
        kind,
        NodeKind::Text(_)
            | NodeKind::TextField(_)
            | NodeKind::ScrollView(_)
            | NodeKind::VirtualList(_)
            | NodeKind::Terminal(_)
    ) {
        tree.scheme_revision().hash(h);
    }
    match kind {
        NodeKind::Rect | NodeKind::Container => {}
        NodeKind::Text(state) => text_fingerprint(h, state),
        NodeKind::TextField(state) => {
            focused.hash(h); // the caret
            let mut overlay = overlay;
            field_fingerprint(h, state, overlay.as_deref_mut());
            // Perf (F4): the blink phase, apart when the caller keeps the overlay apart (the
            // damage records), so that a blink can be told from every other change.
            match overlay.as_deref_mut() {
                Some(overlay) => overlay.caret = 1 + u64::from(state.caret_on),
                None => state.caret_on.hash(h),
            }
            if state.bar_on() {
                bar_fade(h, overlay, &**state);
            }
        }
        NodeKind::Image(state) => image_fingerprint(h, state),
        NodeKind::Path(state) => path_fingerprint(h, state),
        // A document is immutable; a new one is a new revision.
        NodeKind::Svg(state) => state.document.revision.hash(h),
        NodeKind::Canvas(state) => canvas_fingerprint(h, state),
        NodeKind::ScrollView(state) => {
            scroll_fingerprint(h, state, with_offset);
            // The scrollbar thumb's size follows the content's.
            for &child in &node.children {
                let size = tree.layout(child).size;
                size.width.to_bits().hash(h);
                size.height.to_bits().hash(h);
            }
            bar_fade(h, overlay, state);
        }
        NodeKind::VirtualList(state) => {
            list_fingerprint(h, state, with_offset);
            bar_fade(h, overlay, state);
        }
        NodeKind::Terminal(state) => {
            focused.hash(h); // the cursor
            terminal_fingerprint(h, state);
            // The blink phase, apart when the caller keeps the overlay apart (the damage
            // records), as for a text input's caret; and not at all where it is not drawn (an
            // unfocused terminal, a hidden or out-of-grid cursor), where a flip changes nothing.
            let mut overlay = overlay;
            if terminal_cursor_blinks(state, focused) {
                match overlay.as_deref_mut() {
                    Some(overlay) => overlay.caret = 1 + u64::from(state.caret_on),
                    None => state.caret_on.hash(h),
                }
            }
            bar_fade(h, overlay, &**state);
        }
    }
}

fn paint_fingerprint(h: &mut impl Hasher, paint: &PaintProperties) {
    let PaintProperties {
        background,
        corner_radius,
        opacity,
        transform,
        border_color,
        border_width,
        corner_radii_override,
        corner_concave,
        // Where a click lands is not what is drawn.
        hit_outline: _,
        shadows,
        node_transform,
        clip_children,
        gradient,
        border_gradient,
        blur,
        blend,
        backdrop_blur,
        mask,
        scheme_fill,
        state_layer,
        outline,
        // Only the flip in force reaches paint; the setting alone draws nothing.
        mirror_in_rtl: _,
        mirrored,
    } = paint;
    // 0.6.11 (UXREQ-008): how far the ring can reach is part of the painted extent; the style
    // in force is hashed resolved in `node_fingerprint_with`, as which one it is depends on focus.
    num(
        h,
        outline.as_deref().map_or(0.0, engine_core::Outlines::reach),
    );
    scheme_fill.hash(h);
    // Hashed only when on, so a node that never mirrors keeps the fingerprint it had.
    if *mirrored {
        0x6d69_7272_u32.hash(h);
    }
    // 0.6.11 (P13): what the state layer shows now, fading included.
    match state_layer
        .as_deref()
        .and_then(engine_core::StateLayer::visible)
    {
        None => 0u8.hash(h),
        Some(shown) => {
            1u8.hash(h);
            color(h, shown);
        }
    }
    color(h, background.current);
    num(h, corner_radius.current);
    num(h, opacity.current);
    affine(h, transform.current);
    color(h, border_color.current);
    num(h, border_width.current);
    if let Some(radii) = corner_radii_override {
        radii.current.0.iter().for_each(|r| num(h, *r));
    }
    corner_concave.hash(h);
    for shadow in &shadows.current.0 {
        color(h, shadow.color);
        for value in [shadow.offset_x, shadow.offset_y, shadow.blur, shadow.spread] {
            num(h, value);
        }
    }
    let engine_core::NodeTransform {
        translate_x,
        translate_y,
        scale,
        rotation_deg,
        origin,
    } = node_transform;
    for part in [translate_x, translate_y, scale, rotation_deg] {
        num(h, part.current);
    }
    num(h, origin.0);
    num(h, origin.1);
    clip_children.hash(h);
    // 0.5.4 (#110): blur, blend mode and backdrop blur.
    num(h, blur.current);
    (*blend as u8).hash(h);
    num(h, backdrop_blur.current);
    // 0.5.4 (#109): a gradient is part of the fill.
    match gradient {
        None => 0u8.hash(h),
        Some(gradient) => {
            1u8.hash(h);
            gradient_fingerprint(h, &gradient.current);
        }
    }
    // 0.5.4 (#129): and one is part of the border.
    optional_gradient_fingerprint(h, border_gradient.as_deref());
    // 0.5.6 (#164): and a mask is the shape of everything the node paints.
    match mask.as_deref() {
        None => 0u8.hash(h),
        Some(engine_core::Mask::Circle) => 1u8.hash(h),
        Some(engine_core::Mask::Rounded(radii)) => {
            2u8.hash(h);
            radii.0.iter().for_each(|r| num(h, *r));
        }
        Some(engine_core::Mask::Path { data, view_box }) => {
            3u8.hash(h);
            data.to_svg().hash(h);
            for value in [view_box.x0, view_box.y0, view_box.x1, view_box.y1] {
                num(h, value);
            }
        }
    }
}

fn optional_gradient_fingerprint(h: &mut impl Hasher, gradient: Option<&engine_core::Gradient>) {
    match gradient {
        None => 0u8.hash(h),
        Some(gradient) => {
            1u8.hash(h);
            gradient_fingerprint(h, gradient);
        }
    }
}

fn gradient_fingerprint(h: &mut impl Hasher, gradient: &engine_core::Gradient) {
    use engine_core::GradientShape;
    match gradient.shape() {
        GradientShape::Linear { angle_deg } => {
            0u8.hash(h);
            num(h, *angle_deg);
        }
        GradientShape::Radial { center, radius } => {
            1u8.hash(h);
            num(h, center.0);
            num(h, center.1);
            num(h, *radius);
        }
        GradientShape::Sweep { center, start_deg } => {
            2u8.hash(h);
            num(h, center.0);
            num(h, center.1);
            num(h, *start_deg);
        }
    }
    for stop in gradient.stops() {
        stop.offset.to_bits().hash(h);
        color(h, stop.color);
    }
}

fn options_fingerprint(h: &mut impl Hasher, options: &TextOptions) {
    let TextOptions {
        italic,
        letter_spacing,
        font_settings,
        wrap,
        max_lines,
        ellipsis,
        spans,
        selectable,
        selection,
        vertical_align,
        selection_fill,
        selection_foreground,
        selection_radius,
        direction,
        base_direction,
        tab_width,
    } = options;
    // TRE-9: tabs expand to this many columns.
    tab_width.hash(h);
    // Neutral text sits on the side the direction names.
    direction.is_rtl().hash(h);
    // Which way the paragraph runs decides which edge the lines start at.
    base_direction.name().hash(h);
    italic.hash(h);
    font_settings.hash(h);
    letter_spacing.to_bits().hash(h);
    wrap.hash(h);
    max_lines.hash(h);
    ellipsis.hash(h);
    // 0.5.4 (#112): the selection is paint (the highlight); selectable is not.
    let _ = selectable;
    selection.hash(h);
    // 0.6.11 (P3): where the lines sit in the box.
    vertical_align.hash(h);
    // 0.6.12 (P8): how the selection is painted.
    for fill in [selection_fill, selection_foreground] {
        fill.is_some().hash(h);
        if let Some(c) = fill {
            color(h, *c);
        }
    }
    selection_radius.to_bits().hash(h);
    // 0.5.4 (#112): spans.
    for span in spans {
        let engine_core::TextSpan {
            start,
            end,
            color: span_color,
            weight,
            italic,
            underline,
            underline_style,
            underline_color,
            strikethrough,
            font_size,
            font_family,
            font_settings,
            link,
        } = span;
        start.hash(h);
        end.hash(h);
        match span_color {
            Some(c) => {
                1u8.hash(h);
                color(h, *c);
            }
            None => 0u8.hash(h),
        }
        weight.map(f32::to_bits).hash(h);
        italic.hash(h);
        underline.hash(h);
        underline_style.hash(h);
        match underline_color {
            Some(c) => {
                1u8.hash(h);
                color(h, *c);
            }
            None => 0u8.hash(h),
        }
        strikethrough.hash(h);
        font_size.map(f32::to_bits).hash(h);
        font_family.hash(h);
        font_settings.hash(h);
        // A link changes how the text answers a press, not how it looks.
        let _ = link;
    }
}

fn text_fingerprint(h: &mut impl Hasher, state: &TextState) {
    let TextState {
        content,
        font_family,
        font_weight,
        font_size,
        align,
        line_height,
        options,
    } = state;
    content.hash(h);
    font_family.hash(h);
    font_weight.to_bits().hash(h);
    font_size.to_bits().hash(h);
    std::mem::discriminant(align).hash(h);
    line_height.map(f32::to_bits).hash(h);
    options_fingerprint(h, options);
}

fn field_fingerprint(h: &mut impl Hasher, state: &TextFieldState, overlay: Option<&mut Overlay>) {
    let TextFieldState {
        base_direction,
        content,
        font_family,
        font_weight,
        font_size,
        cursor,
        selection_anchor,
        caret_upstream,
        preedit,
        text_tint,
        tint_scheme,
        multiline,
        show_whitespace,
        syntax_spans,
        folded_ranges,
        // 0.6.17: hashed below.
        editor: _,
        // New: the undo stacks paint nothing.
        history: _,
        // Where Up/Down aim; the caret's drawn position is `cursor`.
        goal_column: _,
        scroll_offset,
        horizontal_scroll_offset,
        placeholder,
        placeholder_fill,
        caret_color,
        max_length: _,
        read_only: _,
        input_mode: _,
        caret_visible,
        caret_width,
        caret_shape,
        caret_blink_ms: _,
        // Perf (F4): hashed by `node_fingerprint_with`, apart from the rest.
        caret_on: _,
        // Where the blink started, and where a composition's cursor is, paint
        // nothing of their own.
        caret_epoch: _,
        preedit_cursor: _,
        last_inserted: _,
        selection_fill,
        selection_foreground,
        selection_radius,
        obscured,
        wrap,
        overflow,
        follow_stamp: _,  // bookkeeping, not paint
        scroll_anchor: _, // bookkeeping for a scroll to come, not paint
        overwrite,
        tab_navigates: _,  // what Tab does, not what is drawn
        goal_x: _,         // where a vertical run holds the caret, not what is drawn
        vertical_align: _, // hashed below, resolved against `multiline`
        letter_spacing,
        tab_width,
        line_height,
        font_settings,
        // 0.6.13: the bar's settings and fades are hashed below (while it is on), and how big
        // the text is, which sizes its thumb; the stamp is bookkeeping.
        bar: _,
        content_extent,
        extent_stamp: _,
        // Which `style_spans` a cache was made from; the spans themselves are hashed.
        style_stamp: _,
        // A secret input's password is never hashed: `SecretField` has no `Hash`, and what is
        // painted (the bullets, hashed here as `content`) depends on the character count only.
        secret: _,
    } = state;
    // Perf (R1a): the content-driven part (text, cursor, anchor, composition, colored ranges,
    // `style_spans`) is hashed apart, and joins `h` (or the overlay, for the damage records) at
    // the end.
    let mut t = FINGERPRINT.build_hasher();
    // The part of it that does not move with the cursor or the anchor.
    let mut body = FINGERPRINT.build_hasher();
    // Neutral text sits on the side the direction names (the bar, off, never hashes it).
    state.bar.direction.is_rtl().hash(h);
    base_direction.name().hash(h);
    if state.bar_on() {
        bar_fingerprint(h, state);
        num(h, content_extent.0);
        num(h, content_extent.1);
    }
    caret_visible.hash(h);
    caret_width.to_bits().hash(h);
    selection_radius.to_bits().hash(h);
    (*caret_shape as u8).hash(h);
    // (`caret_on` is not here: see `node_fingerprint_with`.)
    content.hash(&mut body);
    font_family.hash(h);
    font_weight.to_bits().hash(h);
    font_size.to_bits().hash(h);
    preedit.hash(&mut body);
    color(h, text_tint.current);
    tint_scheme.hash(h);
    multiline.hash(h);
    show_whitespace.hash(h);
    for (range, span_color) in syntax_spans {
        range.hash(&mut body);
        color(&mut body, *span_color);
    }
    folded_ranges.hash(&mut body);
    // 0.6.17: the code-editor hooks: ranges, fills, and what a fold shows. Whether the caret's line
    // is filled follows `cursor` and the focus, which are hashed already.
    for span in state.style_spans() {
        span.range.hash(&mut body);
        span.color.is_some().hash(&mut body);
        if let Some(c) = span.color {
            color(&mut body, c);
        }
        span.weight.map(f32::to_bits).hash(&mut body);
        (span.italic, span.underline, span.strikethrough).hash(&mut body);
        span.underline_style.hash(&mut body);
        span.underline_color.is_some().hash(&mut body);
        if let Some(c) = span.underline_color {
            color(&mut body, c);
        }
        span.font_size.map(f32::to_bits).hash(&mut body);
        span.font_family.hash(&mut body);
        span.font_settings.hash(&mut body);
    }
    for inline in state.inline_nodes() {
        inline.offset.hash(&mut body);
        (inline.width.to_bits(), inline.height.to_bits()).hash(&mut body);
        // Which images, in which order, is in the part that is not the text's: a change of them
        // repaints the whole input, so the row damage below only ever compares rows of the same
        // images.
        inline.image.data.id().hash(h);
    }
    for fill in [state.current_line_fill(), state.fold_marker_color()] {
        fill.is_some().hash(h);
        if let Some(c) = fill {
            color(h, c);
        }
    }
    for (line, fill) in state.line_fills() {
        line.hash(h);
        color(h, *fill);
    }
    state.fold_marker().hash(h);
    // R1b: for a damage record, how far the input is scrolled is kept apart (`Overlay::scroll`,
    // mixed in again by `record_hasher`), so that a record can tell a scroll from any other
    // change; hashed here for every other caller.
    let mut overlay = overlay;
    match overlay.as_deref_mut() {
        Some(overlay) => overlay.scroll = (scroll_offset.current, horizontal_scroll_offset.current),
        None => {
            num(h, scroll_offset.current);
            num(h, horizontal_scroll_offset.current);
        }
    }
    placeholder.hash(h);
    for fill in [placeholder_fill, selection_fill, selection_foreground] {
        fill.is_some().hash(h);
        if let Some(c) = fill {
            color(h, *c);
        }
    }
    caret_color.is_some().hash(h);
    if let Some(c) = caret_color {
        color(h, c.current);
    }
    obscured.hash(h);
    // #285: wrap and overflow change how the text is laid out and cut.
    wrap.hash(h);
    // #288: overwrite mode draws a block caret.
    overwrite.hash(h);
    overflow.map(engine_core::FieldOverflow::name).hash(h);
    // 0.6.11 (P3): where the lines sit, and their spacing.
    state.effective_vertical_align().hash(h);
    letter_spacing.to_bits().hash(h);
    // New (TRE-9): a tab's width moves everything after it.
    tab_width.hash(h);
    line_height.map(f32::to_bits).hash(h);
    font_settings.hash(h);
    // Perf (R1a): what a change of only the text must not change, for `rest` to show it.
    content.is_empty().hash(h);
    // (A range underlined in a style that is not solid is drawn from offsets over the whole
    // text, and keeps the full paint: `TextRenderer::field_rows_plain`.)
    (folded_ranges.is_empty()
        && state.style_spans().iter().all(|span| {
            !span.underline || span.underline_style == engine_core::UnderlineStyle::Solid
        }))
    .hash(h);
    let body = body.finish();
    body.hash(&mut t);
    cursor.hash(&mut t);
    // Which side of its offset the caret is drawn on (bidirectional text).
    (*caret_upstream == Some(*cursor)).hash(&mut t);
    selection_anchor.hash(&mut t);
    let text = t.finish();
    match overlay {
        Some(overlay) => {
            overlay.text = text | 1;
            overlay.body = body | 1;
        }
        None => text.hash(h),
    }
}

fn image_fingerprint(h: &mut impl Hasher, state: &ImageState) {
    let ImageState {
        image,
        content_fit,
        sampling,
    } = state;
    // A new frame is a new blob; hashing its bytes every frame would cost
    // megabytes.
    image.data.id().hash(h);
    image.width.hash(h);
    image.height.hash(h);
    std::mem::discriminant(&image.format).hash(h);
    std::mem::discriminant(&image.alpha_type).hash(h);
    std::mem::discriminant(content_fit).hash(h);
    std::mem::discriminant(sampling).hash(h);
}

fn path_fingerprint(h: &mut impl Hasher, state: &PathState) {
    let PathState {
        data,
        hit_shape: _, // how the node is hit, not how it looks
        morph: _,     // how the next animation morphs, not how it looks
        template: _,  // what `data` is made from; `data` is what is drawn
        params: _,
        view_box,
        stroke_style,
        trim_start,
        trim_end,
    } = state;
    bez_path(h, &data.current.0);
    // 0.6.12 (P9): how the stroke is drawn.
    std::mem::discriminant(&stroke_style.cap).hash(h);
    std::mem::discriminant(&stroke_style.join).hash(h);
    num(h, stroke_style.miter_limit);
    num(h, stroke_style.dash_offset);
    stroke_style.dash.len().hash(h);
    for length in &stroke_style.dash {
        num(h, *length);
    }
    view_box.is_some().hash(h);
    if let Some(r) = view_box {
        rect(h, *r);
    }
    num(h, trim_start.current);
    num(h, trim_end.current);
}

fn bez_path(h: &mut impl Hasher, path: &peniko::kurbo::BezPath) {
    use peniko::kurbo::PathEl;
    for element in path.elements() {
        std::mem::discriminant(element).hash(h);
        let points: &[peniko::kurbo::Point] = match element {
            PathEl::MoveTo(p) | PathEl::LineTo(p) => std::slice::from_ref(p),
            PathEl::QuadTo(a, b) => &[*a, *b],
            PathEl::CurveTo(a, b, c) => &[*a, *b, *c],
            PathEl::ClosePath => &[],
        };
        for point in points {
            num(h, point.x);
            num(h, point.y);
        }
    }
}

fn canvas_fingerprint(h: &mut impl Hasher, state: &CanvasState) {
    let CanvasState {
        commands,
        // Where a pointer hits, not what's drawn.
        hit_test: _,
    } = state;
    for command in commands {
        std::mem::discriminant(command).hash(h);
        match command {
            DrawCommand::FillRect {
                x,
                y,
                width,
                height,
                color: c,
                gradient,
            } => {
                [*x, *y, *width, *height].iter().for_each(|v| num(h, *v));
                color(h, *c);
                optional_gradient_fingerprint(h, gradient.as_ref());
            }
            DrawCommand::FillCircle {
                cx,
                cy,
                radius,
                color: c,
                gradient,
            } => {
                [*cx, *cy, *radius].iter().for_each(|v| num(h, *v));
                color(h, *c);
                optional_gradient_fingerprint(h, gradient.as_ref());
            }
            DrawCommand::StrokePath {
                path,
                color: c,
                width,
                gradient,
            } => {
                bez_path(h, path);
                color(h, *c);
                num(h, *width);
                optional_gradient_fingerprint(h, gradient.as_ref());
            }
        }
    }
}

fn scroll_fingerprint(h: &mut impl Hasher, state: &ScrollViewState, with_offset: bool) {
    let ScrollViewState {
        // Where it settles when the user stops; paints nothing itself.
        snap: _,
        scroll,
        scroll_x,
        horizontal,
        both,
        // The scrollbar: hashed with what the defaults make of it, below.
        bar: _,
        // Bookkeeping for the `scroll` event; paints nothing.
        reported: _,
        reported_x: _,
    } = state;
    if with_offset {
        num(h, scroll.current);
        num(h, scroll_x.current);
    }
    horizontal.hash(h);
    both.hash(h);
    bar_fingerprint(h, state);
}

/// What a scroller's scrollbar paints from: the colors, the measures its
/// defaults make of the properties, how emphasized and how visible each bar
/// is, and a drag in progress. (The timings and the scroll feel paint nothing.)
fn bar_fingerprint(h: &mut impl Hasher, scroller: &dyn Scroller) {
    let bar = scroller.bar();
    // A right-to-left scroll view draws its horizontal thumb and content mirrored, with no
    // offset to say so.
    bar.direction.is_rtl().hash(h);
    bar.drag_anchor
        .map(|(a, b)| (a.to_bits(), b.to_bits()))
        .hash(h);
    for prop in [
        ScrollProp::Fill,
        ScrollProp::FillHover,
        ScrollProp::FillDrag,
        ScrollProp::TrackFill,
    ] {
        let set = bar.settings.color(prop);
        set.is_some().hash(h);
        if let Some(c) = set {
            color(h, c);
        }
    }
    let m = scroller.metrics();
    for value in [
        m.thickness,
        m.hit,
        m.margin,
        m.min_length,
        m.gutter,
        m.corner,
        m.radius,
        m.opacity_rest,
        m.opacity_hover,
        m.opacity_drag,
        m.track_opacity,
    ] {
        num(h, value);
    }
    m.edges.map(|edge| edge == Edge::Far).hash(h);
    (m.show.index(), m.arrows.index()).hash(h);
    // (How emphasized each thumb is and how visible the bars are: `bar_fade`.)
}

/// Perf (F4): how emphasized each thumb is (by its opacity) and how visible the bars are: kept
/// in `overlay` when the caller keeps one apart (the damage records), else hashed into `h`.
fn bar_fade(h: &mut impl Hasher, overlay: Option<&mut Overlay>, scroller: &dyn Scroller) {
    fn fades(h: &mut impl Hasher, bar: &engine_core::ScrollbarState) {
        for emphasis in &bar.level {
            num(h, emphasis.current);
        }
        num(h, bar.shown.current);
    }
    let bar = scroller.bar();
    match overlay {
        Some(overlay) => {
            let mut own = FINGERPRINT.build_hasher();
            fades(&mut own, bar);
            // Never 0, which stands for no bar.
            overlay.bar = own.finish() | 1;
        }
        None => fades(h, bar),
    }
}

fn list_fingerprint(h: &mut impl Hasher, state: &VirtualListState, with_offset: bool) {
    let VirtualListState {
        item_count,
        item_extent,
        // Its rows are nodes, which fingerprint themselves.
        materialized: _,
        scroll_offset,
        // Moving rows are nodes that fingerprint themselves; the list's
        // own paint (its thumb) reads only the total extent, hashed below
        // -- not every offset, which a long list would pay for per frame.
        resolved_offsets: _,
        // The scrollbar: hashed below.
        bar: _,
        // Event bookkeeping, not paint.
        reported: _,
        // Which rows are chosen is the toolkit's to draw, in the rows.
        selection: _,
    } = state;
    item_count.hash(h);
    match item_extent {
        ItemExtent::Fixed(extent) => num(h, *extent),
        ItemExtent::Variable => 1u8.hash(h),
    }
    if with_offset {
        num(h, scroll_offset.current);
    }
    num(h, state.total_extent());
    bar_fingerprint(h, state);
}

fn terminal_fingerprint(h: &mut impl Hasher, state: &TerminalState) {
    let TerminalState {
        cols,
        rows,
        cells,
        cursor_col,
        cursor_row,
        cursor_visible,
        font_family,
        font_size,
        selection_start,
        selection_end,
        palette,
        // Not painted.
        escape_chord: _,
        escape_chord_reverse: _,
        // 0.6.12 (P8): how it is drawn. The blink's start is bookkeeping.
        line_height,
        caret_shape,
        caret_width,
        caret_blink_ms: _,
        // Hashed apart, with the cursor: see `terminal_cursor_blinks`.
        caret_on: _,
        caret_epoch: _,
        caret_unfocused,
        bold_weight,
        dim_opacity,
        underline_offset,
        underline_thickness,
        selection_foreground,
        selection_radius,
        // 0.6.12 (UXREQ-006): the history bar: its settings and fades are hashed below, and
        // where the view is in the history.
        bar: _,
        history_len,
        history_back,
        line_px,
        scroll,
    } = state;
    bar_fingerprint(h, state);
    (history_len, history_back, line_px.to_bits()).hash(h);
    num(h, scroll.current);
    line_height.map(f32::to_bits).hash(h);
    (
        *caret_shape as u8,
        caret_width.to_bits(),
        *caret_unfocused as u8,
    )
        .hash(h);
    (bold_weight.to_bits(), dim_opacity.to_bits()).hash(h);
    underline_offset.map(f32::to_bits).hash(h);
    underline_thickness.map(f32::to_bits).hash(h);
    selection_foreground.is_some().hash(h);
    if let Some(c) = selection_foreground {
        color(h, *c);
    }
    selection_radius.to_bits().hash(h);
    cols.hash(h);
    rows.hash(h);
    // The cells are their revision (`TerminalCells`): every write takes a fresh one, so equal
    // revisions are equal cells, and an unchanged grid is not read.
    cells.revision().hash(h);
    (cursor_col, cursor_row, cursor_visible).hash(h);
    font_family.hash(h);
    font_size.to_bits().hash(h);
    (selection_start, selection_end).hash(h);
    let engine_core::TerminalPalette {
        ansi,
        foreground,
        background,
        cursor,
        selection,
    } = palette;
    ansi.iter().for_each(|c| color(h, *c));
    color(h, *background);
    for c in [foreground, cursor, selection] {
        c.is_some().hash(h);
        if let Some(c) = c {
            color(h, *c);
        }
    }
}

fn num(h: &mut impl Hasher, value: f64) {
    value.to_bits().hash(h);
}

fn color(h: &mut impl Hasher, value: Color) {
    value.components.map(f32::to_bits).hash(h);
}

fn rect(h: &mut impl Hasher, value: Rect) {
    [value.x0, value.y0, value.x1, value.y1]
        .iter()
        .for_each(|v| num(h, *v));
}

fn affine(h: &mut impl Hasher, value: Affine) {
    value.as_coeffs().iter().for_each(|v| num(h, *v));
}

/// `rect` grown to whole pixels.
fn round_out(rect: Rect) -> Rect {
    if rect.is_zero_area() {
        return Rect::ZERO;
    }
    Rect::new(
        rect.x0.floor(),
        rect.y0.floor(),
        rect.x1.ceil(),
        rect.y1.ceil(),
    )
}

/// R1e: `rect` without the part a `lane` covers across it, when the lane runs the whole way
/// along `rect` from one of its ends (a full-height scrollbar lane at the side of a full-width
/// row of the caret, or the other way round): the rest is then still one rect, and does not
/// meet the lane, which `merge_overlapping` would join to it into their whole bounding box. A
/// lane that does not cross `rect` that way is left alone.
fn trim_beside(mut rect: Rect, lane: Rect) -> Rect {
    if lane.y0 <= rect.y0 && lane.y1 >= rect.y1 {
        if lane.x0 <= rect.x0 {
            rect.x0 = rect.x0.max(lane.x1);
        } else if lane.x1 >= rect.x1 {
            rect.x1 = rect.x1.min(lane.x0);
        }
    } else if lane.x0 <= rect.x0 && lane.x1 >= rect.x1 {
        if lane.y0 <= rect.y0 {
            rect.y0 = rect.y0.max(lane.y1);
        } else if lane.y1 >= rect.y1 {
            rect.y1 = rect.y1.min(lane.y0);
        }
    }
    rect
}

/// `rects` as the damage when they are known not to overlap in area (R1b: a strip and a bar
/// that meet along an edge): `merge` would take two rects that touch for one and damage their
/// whole bounding box, an L-shape's included.
fn keep_apart(rects: Vec<Rect>, window: Rect) -> Damage {
    let rects: Vec<Rect> = rects
        .into_iter()
        .map(|r| r.intersect(window))
        .filter(|r| !r.is_zero_area())
        .collect();
    let covered: f64 = rects.iter().map(Rect::area).sum();
    if rects.is_empty() {
        Damage::None
    } else if rects.len() > MAX_RECTS {
        // Too many to keep: the ones that grow least are joined.
        merge(rects, window)
    } else if covered > window.area() * FULL_FRACTION {
        Damage::Full
    } else {
        Damage::Rects(rects)
    }
}

/// Merges `rects` (D3): drops empty ones, merges overlapping ones, then
/// merges the pair whose union grows least until at most `MAX_RECTS`
/// remain -- re-merging any overlap a union creates; `Full` past
/// `FULL_FRACTION` of `window`.
fn merge(rects: Vec<Rect>, window: Rect) -> Damage {
    let mut rects: Vec<Rect> = rects
        .into_iter()
        .map(|r| r.intersect(window))
        .filter(|r| !r.is_zero_area())
        .collect();
    if rects.is_empty() {
        return Damage::None;
    }
    // Pair merging is cubic in the count; past `MAX_TRACKED` changes (a
    // whole grid animating), their bounding box stands in for them -- what
    // four rects covering that many changes would come close to anyway.
    if rects.len() > MAX_TRACKED {
        let bounds = rects.iter().fold(rects[0], |acc, r| acc.union(*r));
        rects = vec![bounds];
    }
    loop {
        merge_overlapping(&mut rects);
        if rects.len() <= MAX_RECTS {
            break;
        }
        let (mut best, mut cost) = ((0, 1), f64::INFINITY);
        for i in 0..rects.len() {
            for j in i + 1..rects.len() {
                let grown = rects[i].union(rects[j]).area() - rects[i].area() - rects[j].area();
                if grown < cost {
                    (best, cost) = ((i, j), grown);
                }
            }
        }
        rects[best.0] = rects[best.0].union(rects[best.1]);
        rects.swap_remove(best.1);
    }
    let covered: f64 = rects.iter().map(Rect::area).sum();
    if covered > window.area() * FULL_FRACTION {
        Damage::Full
    } else {
        Damage::Rects(rects)
    }
}

/// R1e: unions rects that share area until none do. Rects that only touch along an edge are left
/// apart (`merge_overlapping` joins them, and a column that meets a row would become their whole
/// bounding box).
fn merge_sharing_area(rects: &mut Vec<Rect>) {
    let sharing = |a: Rect, b: Rect| a.x0 < b.x1 && b.x0 < a.x1 && a.y0 < b.y1 && b.y0 < a.y1;
    let mut i = 0;
    while i < rects.len() {
        match (i + 1..rects.len()).find(|&j| sharing(rects[i], rects[j])) {
            Some(j) => {
                rects[i] = rects[i].union(rects[j]);
                rects.swap_remove(j);
                i = 0;
            }
            None => i += 1,
        }
    }
}

/// Unions overlapping rects until none overlap.
fn merge_overlapping(rects: &mut Vec<Rect>) {
    let mut i = 0;
    while i < rects.len() {
        let overlapping = (i + 1..rects.len()).find(|&j| rects[i].overlaps(rects[j]));
        match overlapping {
            Some(j) => {
                rects[i] = rects[i].union(rects[j]);
                rects.swap_remove(j);
                i = 0;
            }
            None => i += 1,
        }
    }
}

#[cfg(test)]
mod tests {
    //! Perf (F4): a caret's blink damages the caret, not the input. CPU only: the caret's rect a
    //! paint would have recorded is put in the `TextRenderer` by hand
    //! (`set_caret_paint_for_test`); the paint side is covered by `tests/partial_redraw.rs`.

    use super::*;

    /// Perf (R1a): which bands a change of rows damages.
    #[test]
    fn row_bands_cover_the_changed_rows_and_both_carets() {
        use crate::text::{RowSig, RowSigs};
        let rows = |hashes: &[u64]| -> RowSigs {
            RowSigs::from_sigs(
                hashes
                    .iter()
                    .enumerate()
                    .map(|(i, &hash)| RowSig {
                        top: 10.0 * i as f64,
                        bottom: 10.0 * (i + 1) as f64,
                        hash,
                    })
                    .collect(),
            )
        };
        let old = rows(&[1, 2, 3, 4, 5, 6, 7, 8]);
        // One row differs: its band, the carets', each with a row's height of margin.
        let new = rows(&[1, 2, 3, 40, 5, 6, 7, 8]);
        let bands = row_bands(&old, &new, (30.0, 40.0), (30.0, 40.0), 80.0);
        assert_eq!(bands[0], (20.0, 50.0));
        assert_eq!(bands.len(), 3);
        // Two rows apart: the span from the first to the last.
        let new = rows(&[1, 20, 3, 4, 5, 60, 7, 8]);
        let bands = row_bands(&old, &new, (50.0, 60.0), (50.0, 60.0), 80.0);
        assert_eq!(bands[0], (0.0, 70.0));
        // Nothing differs: only the carets (a cursor move).
        let bands = row_bands(&old, &old, (20.0, 30.0), (60.0, 70.0), 80.0);
        assert_eq!(bands, vec![(10.0, 40.0), (50.0, 80.0)]);
        // A row more: everything from the first change to the bottom moved.
        let new = rows(&[1, 2, 3, 4, 5, 6, 7, 8, 9]);
        let bands = row_bands(&old, &new, (70.0, 80.0), (80.0, 90.0), 90.0);
        assert_eq!(bands[0], (70.0, 100.0));
        let new = rows(&[1, 2, 33, 4, 5, 6, 7, 8, 9]);
        let bands = row_bands(&old, &new, (70.0, 80.0), (80.0, 90.0), 90.0);
        assert_eq!(bands[0], (10.0, 100.0));
    }
    use engine_core::{PaintProperties, TextFieldState};
    use peniko::Color;
    use taffy::prelude::{AvailableSpace, Position, Rect as TaffyRect, Size, Style, auto, length};

    const W: u16 = 400;
    const H: u16 = 300;
    /// The input's box in the window.
    const BOX: Rect = Rect::new(20.0, 30.0, 220.0, 150.0);
    /// Where the (stand-in) paint put the caret, in the input's own coordinates, and in the window.
    const CARET: Rect = Rect::new(30.0, 40.0, 31.5, 56.0);
    const CARET_IN_WINDOW: Rect = Rect::new(50.0, 70.0, 51.5, 86.0);

    struct Rig {
        tree: Tree,
        root: NodeId,
        field: NodeId,
        tracker: DamageTracker,
        text: TextRenderer,
    }

    impl Rig {
        /// A focused multiline input in a window, two frames in (the first is full, the second
        /// empty), its caret recorded as painted at `CARET`.
        fn new() -> Self {
            let mut tree = Tree::new();
            let color = Color::from_rgba8(0x40, 0x40, 0x40, 0xFF);
            let root = tree.insert(
                NodeKind::Container,
                Style {
                    size: Size {
                        width: length(f32::from(W)),
                        height: length(f32::from(H)),
                    },
                    ..Default::default()
                },
                PaintProperties::new(color, 0.0, 1.0),
            );
            let mut state = TextFieldState::new(
                (0..20)
                    .map(|i| format!("line {i}"))
                    .collect::<Vec<_>>()
                    .join("\n"),
                "Roboto",
                400.0,
                14.0,
            );
            state.multiline = true;
            state.cursor = 10;
            let field = tree.insert(
                NodeKind::TextField(Box::new(state)),
                Style {
                    position: Position::Absolute,
                    inset: TaffyRect {
                        left: length(20.0),
                        top: length(30.0),
                        right: auto(),
                        bottom: auto(),
                    },
                    size: Size {
                        width: length(200.0),
                        height: length(120.0),
                    },
                    ..Default::default()
                },
                PaintProperties::new(color, 0.0, 1.0),
            );
            tree.add_child(root, field);
            tree.set_focus_to(field);
            let mut rig = Self {
                tree,
                root,
                field,
                tracker: DamageTracker::with_verification(),
                text: TextRenderer::new(),
            };
            assert_eq!(rig.frame(), Damage::Full);
            assert_eq!(rig.frame(), Damage::None);
            rig.paint();
            rig
        }

        fn frame(&mut self) -> Damage {
            self.tree.compute_layout(
                self.root,
                Size {
                    width: AvailableSpace::Definite(f32::from(W)),
                    height: AvailableSpace::Definite(f32::from(H)),
                },
            );
            self.tracker
                .damage(&self.tree, self.root, W, H, &mut self.text)
        }

        /// What painting the frame the tracker just walked leaves behind.
        fn paint(&mut self) {
            let base = self.tracker.records.get(self.field).unwrap().base;
            self.text.set_caret_paint_for_test(self.field, base, CARET);
        }

        fn state(&mut self) -> &mut TextFieldState {
            match &mut self.tree.get_mut(self.field).unwrap().kind {
                NodeKind::TextField(state) => state,
                _ => unreachable!("the input"),
            }
        }
    }

    fn rects(damage: &Damage) -> &[Rect] {
        match damage {
            Damage::Rects(rects) => rects,
            other => panic!("expected damage rects, got {other:?}"),
        }
    }

    /// The damage is the input's whole box (and a margin), nothing less.
    fn whole_input(damage: &Damage) {
        assert!(
            rects(damage).iter().any(|r| r.contains_rect(BOX)),
            "expected the input's box in {damage:?}"
        );
    }

    /// OpenType features and variations are shaping inputs: changing them, on the input or on a
    /// styled range of it, damages the whole input (and an unchanged setting damages nothing).
    #[test]
    fn a_change_of_font_settings_damages_the_whole_input() {
        let mut rig = Rig::new();
        rig.state().font_settings.set_features(vec![(*b"tnum", 1)]);
        whole_input(&rig.frame());
        rig.paint();
        assert_eq!(rig.frame(), Damage::None, "settled");

        rig.state()
            .font_settings
            .set_variations(vec![(*b"wght", 650.0)]);
        whole_input(&rig.frame());
        rig.paint();

        // The same settings again, spelled another way: nothing changed.
        rig.state().font_settings.set_features(vec![(*b"tnum", 1)]);
        assert_eq!(rig.frame(), Damage::None);

        rig.state().edit_hooks(|hooks| {
            hooks.style_spans = vec![engine_core::FieldSpan {
                range: 0..4,
                ..Default::default()
            }];
        });
        whole_input(&rig.frame());
        rig.paint();
        rig.state().edit_hooks(|hooks| {
            let mut span = hooks.style_spans[0].clone();
            span.font_settings.set_features(vec![(*b"smcp", 1)]);
            hooks.style_spans = vec![span];
        });
        whole_input(&rig.frame());
        rig.paint();
        rig.state().edit_hooks(|hooks| {
            let mut span = hooks.style_spans[0].clone();
            span.font_settings.set_variations(vec![(*b"wdth", 90.0)]);
            hooks.style_spans = vec![span];
        });
        whole_input(&rig.frame());
    }

    #[test]
    fn a_blink_damages_the_caret_and_both_phases_damage_the_same_rect() {
        let mut rig = Rig::new();
        rig.state().caret_on = false;
        let off = rig.frame();
        let [off_rect] = rects(&off) else {
            panic!("one rect, got {off:?}");
        };
        assert!(off_rect.contains_rect(CARET_IN_WINDOW), "{off_rect:?}");
        // The caret, its margin, and whole pixels: far below the input's box.
        assert!(
            off_rect.area() <= CARET_IN_WINDOW.inflate(3.0, 3.0).area(),
            "{off_rect:?}"
        );
        assert!(off_rect.area() < BOX.area() / 50.0);
        rig.paint();
        rig.state().caret_on = true;
        let on = rig.frame();
        assert_eq!(on, off, "the same rect both ways");
        rig.paint();
        rig.state().caret_on = false;
        assert_eq!(rig.frame(), off);
    }

    #[test]
    fn a_change_of_content_selection_or_cursor_still_damages_the_whole_input() {
        let mut rig = Rig::new();
        rig.state().content.push_str(" more");
        whole_input(&rig.frame());
        rig.paint();

        rig.state().cursor = 3;
        whole_input(&rig.frame());
        rig.paint();

        // R1b: a scroll alone is a copy of the box and the strip it uncovers (a scroll with
        // anything else, or by a fraction of a pixel, is the whole input).
        rig.state().scroll_offset.current = 5.0;
        let damage = rig.frame();
        assert!(rig.tracker.take_shift().is_some(), "{damage:?}");
        assert!(rects(&damage).iter().all(|r| r.area() < BOX.area() / 2.0));
        rig.paint();

        rig.state().scroll_offset.current = 6.5;
        whole_input(&rig.frame());
    }

    /// Select-extend: a selection that moves leaves the record's `body` alone and changes its
    /// `text`; an edit changes both; a caret is `shown` with a selection, and `caret` (eligible
    /// for a blink's rect) is not.
    #[test]
    fn a_selection_changes_the_text_part_of_the_record_and_not_its_body() {
        let mut rig = Rig::new();
        let before = rig.tracker.records.get(rig.field).unwrap().clone();
        assert!(before.caret && before.shown);
        assert_eq!(before.selection, (10, 10));
        rig.state().selection_anchor = Some(2);
        rig.frame();
        let selected = rig.tracker.records.get(rig.field).unwrap().clone();
        assert_eq!(selected.body, before.body);
        assert_ne!(selected.text, before.text);
        assert_eq!(selected.rest, before.rest);
        assert_eq!(selected.selection, (2, 10));
        assert!(selected.shown && !selected.caret);
        assert!(caret_pair(&before, &selected));
        rig.state().selection_anchor = Some(4);
        rig.state().cursor = 14;
        rig.frame();
        let moved = rig.tracker.records.get(rig.field).unwrap().clone();
        assert_eq!(moved.body, before.body);
        assert_eq!(moved.selection, (4, 14));
        assert!(caret_pair(&selected, &moved));
        rig.state().content.push('x');
        rig.frame();
        let edited = rig.tracker.records.get(rig.field).unwrap().clone();
        assert_ne!(edited.body, before.body);
        assert!(!caret_pair(&moved, &edited));
        // A composition ends it.
        rig.state().preedit = Some("x".to_string());
        rig.frame();
        let composing = rig.tracker.records.get(rig.field).unwrap().clone();
        assert!(!composing.shown);
    }

    /// Select-extend: the bands of a selection that grew are the rows of the bytes it gained,
    /// with a margin; none when nothing is selected before or after; and those of a flip or a
    /// collapse are those of what one covered and the other did not.
    #[test]
    fn the_bands_of_a_selection_are_the_rows_of_the_bytes_that_changed() {
        let mut text = TextRenderer::new();
        let mut state = TextFieldState::new(
            (0..20)
                .map(|i| format!("line {i}"))
                .collect::<Vec<_>>()
                .join("\n"),
            "Roboto",
            400.0,
            14.0,
        );
        state.multiline = true;
        let at = crate::TextPlacement {
            x: 0.0,
            y: 0.0,
            max_width: 200.0,
            color: Color::TRANSPARENT,
            box_height: Some(120.0),
        };
        let start = |line: usize| {
            state
                .content
                .split('\n')
                .take(line)
                .map(|l| l.len() + 1)
                .sum::<usize>()
        };
        let rows = |text: &mut TextRenderer, line: usize| {
            text.field_range_rects(&state, at, start(line), start(line) + 1)[0]
        };
        let (row2, row5, row7, row8) = (
            rows(&mut text, 2),
            rows(&mut text, 5),
            rows(&mut text, 7),
            rows(&mut text, 8),
        );
        let height = row2.y1 - row2.y0;
        // Grown from line 5 to line 8: the rows from 5 to 7 (8's start is where it ends) and a
        // row of margin each side, and no more than the rows around.
        let bands = selection_bands(
            &mut text,
            &state,
            at,
            (start(2), start(5)),
            (start(2), start(8)),
            height,
        )
        .unwrap();
        let [(top, bottom)] = bands[..] else {
            panic!("one band, got {bands:?}");
        };
        assert!(top <= row5.y0 && bottom >= row7.y1, "{bands:?}");
        assert!(
            top >= row5.y0 - 2.0 * height && bottom <= row8.y1 + 2.0 * height,
            "{bands:?}"
        );
        // Nothing selected before and after: the caret's rows only, and none from here.
        assert!(
            selection_bands(&mut text, &state, at, (3, 3), (9, 9), height)
                .unwrap()
                .is_empty()
        );
        // Collapsed: the rows of what was selected.
        let bands = selection_bands(
            &mut text,
            &state,
            at,
            (start(2), start(6)),
            (start(6), start(6)),
            height,
        )
        .unwrap();
        assert_eq!(bands.len(), 1, "{bands:?}");
        assert!(bands[0].0 <= row2.y0 && bands[0].1 >= rows(&mut text, 5).y1);
    }

    #[test]
    fn a_blink_with_a_selection_or_a_composition_damages_the_whole_input() {
        let mut rig = Rig::new();
        rig.state().selection_anchor = Some(0);
        whole_input(&rig.frame());
        rig.paint();
        rig.state().caret_on = false;
        whole_input(&rig.frame());

        let mut rig = Rig::new();
        rig.state().preedit = Some("x".to_string());
        whole_input(&rig.frame());
        rig.paint();
        rig.state().caret_on = false;
        whole_input(&rig.frame());
    }

    #[test]
    fn a_blink_with_another_change_damages_the_whole_input() {
        let mut rig = Rig::new();
        rig.state().caret_on = false;
        let blue = Color::from_rgba8(0, 0, 0xFF, 0xFF);
        rig.tree
            .get_mut(rig.field)
            .unwrap()
            .paint
            .background
            .current = blue;
        whole_input(&rig.frame());
    }

    #[test]
    fn a_blink_without_a_known_caret_damages_the_whole_input() {
        // Never painted.
        let mut rig = Rig::new();
        rig.text = TextRenderer::new();
        rig.state().caret_on = false;
        whole_input(&rig.frame());

        // Painted in another state than the one recorded.
        let mut rig = Rig::new();
        let base = rig.tracker.records.get(rig.field).unwrap().base;
        rig.text
            .set_caret_paint_for_test(rig.field, base ^ 1, CARET);
        rig.state().caret_on = false;
        whole_input(&rig.frame());

        // A caret reaching past what the input paints (scrolled out of its box).
        let mut rig = Rig::new();
        let base = rig.tracker.records.get(rig.field).unwrap().base;
        rig.text
            .set_caret_paint_for_test(rig.field, base, Rect::new(30.0, 400.0, 31.5, 416.0));
        rig.state().caret_on = false;
        whole_input(&rig.frame());
    }

    #[test]
    fn a_blink_of_an_unfocused_input_damages_the_whole_input() {
        let mut rig = Rig::new();
        rig.tree.clear_focus();
        whole_input(&rig.frame());
        rig.paint();
        rig.state().caret_on = false;
        whole_input(&rig.frame());
    }

    // Perf (F4): a scrollbar's fade damages the bar, not the input.

    impl Rig {
        /// The input with its bar always on and, with `extent`, its text taller than its box (so
        /// the bar has a thumb); two frames past that change.
        fn with_bar(extent: bool) -> Self {
            let mut rig = Rig::new();
            // Wrapped: one (vertical) bar. (Two bars meet at the corner, and their rects, merged
            // where they overlap, make up most of the box.)
            rig.state().wrap = Some(true);
            rig.state().bar.settings.set(
                ScrollProp::Show,
                Some(engine_core::PropValue::Choice(
                    engine_core::Show::Always.index(),
                )),
            );
            if extent {
                rig.tree.set_text_field_extent(rig.field, (180.0, 400.0), 1);
            }
            whole_input(&rig.frame());
            rig.paint();
            assert_eq!(rig.frame(), Damage::None);
            rig
        }

        /// How visible the bar is and how emphasized its vertical thumb is (the hover, the drag).
        fn fade(&mut self, shown: f64, level: f64) {
            let state = self.state();
            state.bar.shown.current = shown;
            state.bar.level[0].current = level;
        }

        /// Everything the bar paints, in the window.
        fn bar_box(&self) -> Rect {
            let thumbs = self.tree.scroll_thumbs(self.field).expect("a bar");
            let local = thumbs
                .iter()
                .flatten()
                .flat_map(|thumb| thumb.painted(true))
                .reduce(|a, b| a.union(b))
                .expect("a thumb");
            Affine::translate((BOX.x0, BOX.y0)).transform_rect_bbox(local)
        }
    }

    /// The damage is the input's whole box, or the whole window.
    fn whole_input_or_window(damage: &Damage) {
        assert!(
            matches!(damage, Damage::Full) || rects(damage).iter().any(|r| r.contains_rect(BOX)),
            "expected the input's box in {damage:?}"
        );
    }

    #[test]
    fn a_bar_fade_damages_the_bar_and_every_step_the_same_rect() {
        let mut rig = Rig::with_bar(true);
        let bar = rig.bar_box();
        assert!(bar.area() < BOX.area() / 4.0, "{bar:?}");
        rig.fade(0.5, 0.0);
        let first = rig.frame();
        let [rect] = rects(&first) else {
            panic!("one rect, got {first:?}");
        };
        assert!(rect.contains_rect(bar), "{rect:?} must hold {bar:?}");
        assert!(rect.area() <= bar.inflate(3.0, 3.0).area(), "{rect:?}");
        rig.paint();
        rig.fade(0.0, 0.0);
        assert_eq!(rig.frame(), first);
        rig.paint();
        rig.fade(1.0, 0.0);
        assert_eq!(rig.frame(), first);
    }

    #[test]
    fn a_hover_or_a_drag_of_the_thumb_damages_the_bar() {
        let mut rig = Rig::with_bar(true);
        let bar = rig.bar_box();
        for level in [1.0, 2.0, 0.5, 0.0] {
            rig.fade(1.0, level);
            let damage = rig.frame();
            let [rect] = rects(&damage) else {
                panic!("level {level}: one rect, got {damage:?}");
            };
            assert!(rect.contains_rect(bar), "{rect:?} must hold {bar:?}");
            assert!(rect.area() <= bar.inflate(3.0, 3.0).area(), "{rect:?}");
            rig.paint();
        }
    }

    #[test]
    fn a_bar_fade_of_an_unfocused_input_damages_the_bar() {
        let mut rig = Rig::new();
        rig.tree.clear_focus();
        rig.frame();
        rig.paint();
        rig.state().wrap = Some(true);
        rig.state().bar.settings.set(
            ScrollProp::Show,
            Some(engine_core::PropValue::Choice(
                engine_core::Show::Always.index(),
            )),
        );
        rig.tree.set_text_field_extent(rig.field, (180.0, 400.0), 1);
        rig.frame();
        rig.paint();
        let bar = rig.bar_box();
        rig.fade(0.3, 0.0);
        let damage = rig.frame();
        let [rect] = rects(&damage) else {
            panic!("one rect, got {damage:?}");
        };
        assert!(rect.contains_rect(bar) && rect.area() <= bar.inflate(3.0, 3.0).area());
    }

    #[test]
    fn a_change_of_the_scroll_offset_still_damages_the_whole_input() {
        let mut rig = Rig::with_bar(true);
        // The thumb moves with the offset: that is content, not a fade (R1b: the copy of the
        // box carries the old thumb, so the bar's box is redrawn with the strip, in rects that
        // do not overlap).
        rig.state().scroll_offset.current = 40.0;
        let damage = rig.frame();
        assert!(rig.tracker.take_shift().is_some(), "{damage:?}");
        assert!(rects(&damage).len() >= 2, "{damage:?}");
        rig.paint();
        // R1e: a fade along with it is damaged in the bar's lane, whole, next to the strip.
        rig.state().scroll_offset.current = 80.0;
        rig.fade(0.5, 1.0);
        let damage = rig.frame();
        assert!(rig.tracker.take_shift().is_some(), "{damage:?}");
    }

    #[test]
    fn a_fade_and_a_blink_in_one_frame_damage_both() {
        let mut rig = Rig::with_bar(true);
        let bar = rig.bar_box();
        rig.state().caret_on = false;
        rig.fade(0.5, 1.0);
        let damage = rig.frame();
        let found = rects(&damage);
        assert!(
            found.iter().any(|r| r.contains_rect(CARET_IN_WINDOW)),
            "the caret is in {damage:?}"
        );
        assert!(
            found.iter().any(|r| r.contains_rect(bar)),
            "the bar is in {damage:?}"
        );
        let area: f64 = found.iter().map(Rect::area).sum();
        assert!(area < BOX.area() / 4.0, "{damage:?}");
    }

    #[test]
    fn a_fade_with_a_blink_that_cannot_be_a_rect_damages_the_whole_input() {
        // The caret is drawn around a selection: its blink is the whole input's.
        let mut rig = Rig::with_bar(true);
        rig.state().selection_anchor = Some(0);
        whole_input(&rig.frame());
        rig.paint();
        rig.state().caret_on = false;
        rig.fade(0.5, 1.0);
        whole_input(&rig.frame());

        // A caret not known to be painted where the state puts it.
        let mut rig = Rig::with_bar(true);
        rig.text = TextRenderer::new();
        rig.state().caret_on = false;
        rig.fade(0.5, 1.0);
        whole_input(&rig.frame());
    }

    #[test]
    fn a_fade_with_another_change_damages_the_whole_input() {
        let mut rig = Rig::with_bar(true);
        rig.fade(0.5, 1.0);
        let blue = Color::from_rgba8(0, 0, 0xFF, 0xFF);
        rig.tree
            .get_mut(rig.field)
            .unwrap()
            .paint
            .background
            .current = blue;
        whole_input(&rig.frame());
    }

    #[test]
    fn a_fade_with_no_bar_showing_damages_the_whole_input() {
        // The text fits the box and the bar shows only on overflow: no thumb to damage.
        let mut rig = Rig::with_bar(false);
        rig.state().bar.settings.set(
            ScrollProp::Show,
            Some(engine_core::PropValue::Choice(
                engine_core::Show::Overflow.index(),
            )),
        );
        whole_input(&rig.frame());
        rig.paint();
        rig.fade(0.5, 1.0);
        whole_input(&rig.frame());
    }

    #[test]
    fn a_fade_under_a_blur_damages_the_whole_input() {
        let mut rig = Rig::with_bar(true);
        rig.tree.get_mut(rig.root).unwrap().paint.blur.current = 1.0;
        rig.frame();
        rig.paint();
        rig.fade(0.5, 1.0);
        whole_input_or_window(&rig.frame());
    }

    /// Perf (renderer audit F6): `Tree::layout_epoch` counts the layout passes that changed a
    /// computed layout, so a pass that moves nothing leaves the damage walk incremental. CPU
    /// only. Every frame is cross-checked by a verifying tracker (the incremental walk against
    /// the full one), and the epoch's rule is checked against an independent compare of every
    /// node's layout before and after each pass.
    mod layout_epoch {
        use super::*;
        use engine_core::{
            Align, Anchored, CalcLen, OverlayMeta, Placement, ScrollViewState, TextAlign, TextState,
        };
        use std::collections::HashMap;
        use taffy::prelude::percent;

        const SW: u16 = 400;
        const SH: u16 = 300;

        fn paint() -> PaintProperties {
            PaintProperties::new(Color::from_rgba8(0x40, 0x80, 0xC0, 0xFF), 0.0, 1.0)
        }

        fn fixed(w: f32, h: f32) -> Style {
            Style {
                size: Size {
                    width: length(w),
                    height: length(h),
                },
                ..Default::default()
            }
        }

        fn at(x: f32, y: f32, w: f32, h: f32) -> Style {
            Style {
                position: Position::Absolute,
                inset: TaffyRect {
                    left: length(x),
                    top: length(y),
                    right: auto(),
                    bottom: auto(),
                },
                ..fixed(w, h)
            }
        }

        fn text(content: &str) -> NodeKind {
            NodeKind::Text(TextState {
                content: content.to_string(),
                font_family: "Roboto".to_string(),
                font_weight: 400.0,
                font_size: 14.0,
                align: TextAlign::Start,
                line_height: None,
                options: Default::default(),
            })
        }

        /// xorshift64*: enough for picking edits.
        struct Rng(u64);

        impl Rng {
            fn next(&mut self) -> u64 {
                self.0 ^= self.0 >> 12;
                self.0 ^= self.0 << 25;
                self.0 ^= self.0 >> 27;
                self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
            }
            fn below(&mut self, n: usize) -> usize {
                (self.next() % n as u64) as usize
            }
            fn range(&mut self, low: f32, high: f32) -> f32 {
                low + (high - low) * (self.next() % 1000) as f32 / 1000.0
            }
        }

        struct Scene {
            tree: Tree,
            root: NodeId,
            /// Every node made (some since removed: `alive` filters them).
            all: Vec<NodeId>,
            tracker: DamageTracker,
            text: TextRenderer,
            /// What layout is asked for.
            available: (f32, f32),
            /// Every node's layout after the last `layout`.
            last: HashMap<NodeId, taffy::Layout>,
            /// Passes the epoch counted, and passes it did not.
            bumped: u32,
            quiet: u32,
        }

        impl Scene {
            fn new(root_style: Style) -> Self {
                let mut tree = Tree::new();
                // 7 px a character, 14 px a line: the layout is under test, not a font.
                tree.set_text_measure(Box::new(|state, _| {
                    (state.content.chars().count() as f32 * 7.0, 14.0)
                }));
                let root = tree.insert(NodeKind::Container, root_style, paint());
                Self {
                    tree,
                    root,
                    all: vec![root],
                    tracker: DamageTracker::with_verification(),
                    text: TextRenderer::new(),
                    available: (f32::from(SW), f32::from(SH)),
                    last: HashMap::new(),
                    bumped: 0,
                    quiet: 0,
                }
            }

            fn add(&mut self, parent: NodeId, kind: NodeKind, style: Style) -> NodeId {
                let id = self.tree.insert(kind, style, paint());
                self.tree.add_child(parent, id);
                self.all.push(id);
                id
            }

            fn alive(&self) -> Vec<NodeId> {
                self.all
                    .iter()
                    .copied()
                    .filter(|&id| self.tree.get(id).is_some())
                    .collect()
            }

            /// One layout pass. Checks the epoch's rule: it moved exactly when some node's
            /// computed layout differs from what it was after the last pass (or the node is
            /// new), and by at most one. Says whether it moved.
            fn layout(&mut self) -> bool {
                let epoch = self.tree.layout_epoch();
                self.tree.compute_layout(
                    self.root,
                    Size {
                        width: AvailableSpace::Definite(self.available.0),
                        height: AvailableSpace::Definite(self.available.1),
                    },
                );
                let after: HashMap<NodeId, taffy::Layout> = self
                    .alive()
                    .into_iter()
                    .map(|id| (id, *self.tree.layout(id)))
                    .collect();
                let differs = after
                    .iter()
                    .any(|(id, layout)| self.last.get(id) != Some(layout));
                let moved = self.tree.layout_epoch() != epoch;
                assert_eq!(
                    moved, differs,
                    "the epoch moves exactly when a computed layout changed"
                );
                assert!(self.tree.layout_epoch() - epoch <= 1);
                self.last = after;
                if moved {
                    self.bumped += 1;
                } else {
                    self.quiet += 1;
                }
                moved
            }

            /// A layout pass and a damage walk; says whether the epoch moved.
            fn frame(&mut self) -> (bool, Damage) {
                let moved = self.layout();
                let damage = self
                    .tracker
                    .damage(&self.tree, self.root, SW, SH, &mut self.text);
                (moved, damage)
            }

            fn stats(&self) -> DamageStats {
                self.tracker.stats()
            }

            fn set_text(&mut self, id: NodeId, content: &str) {
                if let NodeKind::Text(state) = &mut self.tree.get_mut(id).unwrap().kind {
                    state.content = content.to_string();
                }
                self.tree.relayout(id);
            }
        }

        #[test]
        fn a_layout_that_moves_nothing_keeps_the_damage_walk_incremental() {
            // The editor_resize bench's shape: the available space changes, the root's own
            // size is fixed, no node moves.
            let mut scene = Scene::new(fixed(f32::from(SW), f32::from(SH)));
            for i in 0..200 {
                let (x, y) = ((i % 20) as f32 * 18.0, (i / 20) as f32 * 18.0);
                scene.add(scene.root, NodeKind::Rect, at(x, y, 16.0, 16.0));
            }
            let (moved, damage) = scene.frame();
            assert!(moved, "the first pass counts: every node is new");
            assert_eq!(damage, Damage::Full);
            let (moved, damage) = scene.frame();
            assert!(!moved, "nothing was asked again");
            assert_eq!(damage, Damage::None);

            let before = scene.stats();
            for step in 1..=5 {
                let step = step as f32;
                scene.available = (f32::from(SW) - 3.0 * step, f32::from(SH) - 2.0 * step);
                let (moved, damage) = scene.frame();
                assert!(!moved, "no node moved");
                assert_eq!(damage, Damage::None);
            }
            let after = scene.stats();
            assert_eq!(after.full_walks, before.full_walks);
            assert_eq!(after.incremental_walks - before.incremental_walks, 5);
            assert_eq!(after.nodes_fingerprinted, before.nodes_fingerprinted);
        }

        #[test]
        fn a_node_written_during_a_layout_that_moves_nothing_is_still_damaged() {
            let mut scene = Scene::new(fixed(f32::from(SW), f32::from(SH)));
            let rects: Vec<NodeId> = (0..50)
                .map(|i| {
                    let (x, y) = ((i % 10) as f32 * 30.0, (i / 10) as f32 * 30.0);
                    scene.add(scene.root, NodeKind::Rect, at(x, y, 20.0, 20.0))
                })
                .collect();
            scene.frame();
            scene.frame();
            let before = scene.stats();
            scene.available = (390.0, 290.0);
            scene
                .tree
                .get_mut(rects[7])
                .unwrap()
                .paint
                .background
                .current = Color::from_rgba8(255, 0, 0, 255);
            // A style write that lays out the same.
            let same = scene.tree.get(rects[9]).unwrap().layout_style.clone();
            scene.tree.set_layout_style(rects[9], same);
            let (moved, damage) = scene.frame();
            assert!(!moved);
            assert!(matches!(damage, Damage::Rects(_)), "{damage:?}");
            let after = scene.stats();
            assert_eq!(after.full_walks, before.full_walks, "still incremental");
            assert_eq!(after.incremental_walks - before.incremental_walks, 1);
            assert!(
                after.nodes_fingerprinted - before.nodes_fingerprinted <= 4,
                "only the written nodes and the path to them"
            );
        }

        #[test]
        fn a_layout_that_moves_a_node_counts_and_walks_the_whole_tree() {
            // A percent-sized root: the available space moves its right-bottom child.
            let mut scene = Scene::new(Style {
                size: Size {
                    width: percent(1.0),
                    height: percent(1.0),
                },
                ..Default::default()
            });
            let badge = scene.add(
                scene.root,
                NodeKind::Rect,
                Style {
                    position: Position::Absolute,
                    inset: TaffyRect {
                        left: auto(),
                        top: auto(),
                        right: length(10.0),
                        bottom: length(10.0),
                    },
                    ..fixed(30.0, 20.0)
                },
            );
            scene.frame();
            scene.frame();
            let old = scene.tree.layout(badge).location;
            let before = scene.stats();
            scene.available = (300.0, 200.0);
            let (moved, damage) = scene.frame();
            assert!(moved);
            assert_ne!(scene.tree.layout(badge).location, old);
            assert_ne!(damage, Damage::None);
            assert_eq!(scene.stats().full_walks - before.full_walks, 1);
        }

        #[test]
        fn a_resize_that_changes_a_flex_childs_size_counts() {
            let mut scene = Scene::new(Style {
                size: Size {
                    width: percent(1.0),
                    height: length(100.0),
                },
                ..Default::default()
            });
            let first = scene.add(scene.root, NodeKind::Rect, fixed(100.0, 40.0));
            let grows = scene.add(
                scene.root,
                NodeKind::Rect,
                Style {
                    flex_grow: 1.0,
                    ..fixed(10.0, 40.0)
                },
            );
            let last = scene.add(scene.root, NodeKind::Rect, fixed(50.0, 40.0));
            scene.frame();
            scene.frame();
            let (width, last_x) = (
                scene.tree.layout(grows).size.width,
                scene.tree.layout(last).location.x,
            );
            scene.available = (300.0, f32::from(SH));
            let (moved, damage) = scene.frame();
            assert!(moved);
            assert_ne!(damage, Damage::None);
            assert_ne!(scene.tree.layout(grows).size.width, width);
            assert_ne!(scene.tree.layout(last).location.x, last_x);
            assert_eq!(scene.tree.layout(first).location.x, 0.0);
            // And back to the same again: nothing more.
            let (moved, damage) = scene.frame();
            assert!(!moved);
            assert_eq!(damage, Damage::None);
        }

        #[test]
        fn a_scroll_views_content_growing_counts_and_the_same_style_does_not() {
            let mut scene = Scene::new(fixed(f32::from(SW), f32::from(SH)));
            let view = scene.add(
                scene.root,
                NodeKind::ScrollView(ScrollViewState::new(false)),
                at(20.0, 20.0, 100.0, 100.0),
            );
            let content = scene.add(view, NodeKind::Container, fixed(100.0, 400.0));
            for i in 0..8 {
                scene.add(
                    content,
                    NodeKind::Rect,
                    at(5.0, i as f32 * 50.0, 80.0, 40.0),
                );
            }
            scene.frame();
            scene.frame();
            let height = |scene: &Scene| scene.tree.layout(content).size.height;
            assert_eq!(height(&scene), 400.0);

            scene.tree.set_layout_style(content, fixed(100.0, 600.0));
            let (moved, damage) = scene.frame();
            assert!(moved);
            assert_eq!(height(&scene), 600.0);
            assert_ne!(damage, Damage::None);

            let same = scene.tree.get(content).unwrap().layout_style.clone();
            scene.tree.set_layout_style(content, same);
            let before = scene.stats();
            let (moved, _) = scene.frame();
            assert!(!moved, "the same style lays out the same");
            assert_eq!(scene.stats().full_walks, before.full_walks);

            // Scrolling moves what the view shows.
            if let NodeKind::ScrollView(state) = &mut scene.tree.get_mut(view).unwrap().kind {
                state.scroll.current = 120.0;
            }
            let (_, damage) = scene.frame();
            assert_ne!(damage, Damage::None);
        }

        #[test]
        fn a_change_of_font_settings_on_a_text_damages_it() {
            let mut scene = Scene::new(fixed(f32::from(SW), f32::from(SH)));
            let a = scene.add(scene.root, text("1111"), Style::default());
            scene.frame();
            scene.frame();
            let set = |scene: &mut Scene, f: &dyn Fn(&mut engine_core::TextOptions)| {
                if let NodeKind::Text(state) = &mut scene.tree.get_mut(a).unwrap().kind {
                    f(&mut state.options);
                }
                scene.tree.relayout(a);
            };

            // A setting that changes nothing the font has: redrawn (the fingerprint moved), the
            // box where it was.
            set(&mut scene, &|o| {
                o.font_settings.set_features(vec![(*b"zzzz", 1)]);
            });
            let (moved, damage) = scene.frame();
            assert!(!moved, "same measure");
            assert!(matches!(damage, Damage::Rects(_)), "{damage:?}");

            // A second setting on the node: redrawn again. (This scene measures text by a fixed
            // 7 px a character, so the box never moves; the shaped measure follows the settings
            // in `text.rs`'s measure tests.)
            set(&mut scene, &|o| {
                o.font_settings.set_features(vec![(*b"pnum", 1)]);
            });
            let (moved, damage) = scene.frame();
            assert!(!moved);
            assert!(matches!(damage, Damage::Rects(_)), "{damage:?}");

            // A range's own settings count too.
            let (_, damage) = scene.frame();
            assert_eq!(damage, Damage::None, "settled");
            set(&mut scene, &|o| {
                o.spans.push(engine_core::TextSpan {
                    start: 0,
                    end: 2,
                    font_settings: {
                        let mut s = engine_core::FontSettings::default();
                        s.set_variations(vec![(*b"wght", 700.0)]);
                        s
                    },
                    ..Default::default()
                });
            });
            let (_, damage) = scene.frame();
            assert_ne!(damage, Damage::None);
        }

        #[test]
        fn a_text_whose_measured_size_changes_counts_and_one_that_does_not_does_not() {
            let mut scene = Scene::new(fixed(f32::from(SW), f32::from(SH)));
            let a = scene.add(scene.root, text("abcd"), Style::default());
            let b = scene.add(scene.root, text("efgh"), Style::default());
            scene.frame();
            scene.frame();
            let b_x = scene.tree.layout(b).location.x;

            // Same length, same measure: the box stays, the text is still redrawn.
            let before = scene.stats();
            scene.set_text(a, "wxyz");
            let (moved, damage) = scene.frame();
            assert!(!moved);
            assert!(matches!(damage, Damage::Rects(_)), "{damage:?}");
            assert_eq!(scene.stats().full_walks, before.full_walks);

            // Longer: its box grows and its neighbor moves.
            scene.set_text(a, "wxyz and more");
            let (moved, damage) = scene.frame();
            assert!(moved);
            assert_ne!(damage, Damage::None);
            assert!(scene.tree.layout(b).location.x > b_x);
        }

        #[test]
        fn an_anchored_nodes_placement_counts_when_it_moves() {
            let mut scene = Scene::new(fixed(f32::from(SW), f32::from(SH)));
            let target = scene.add(scene.root, NodeKind::Rect, at(50.0, 50.0, 60.0, 20.0));
            let badge = scene.add(scene.root, NodeKind::Rect, at(0.0, 0.0, 40.0, 10.0));
            assert!(scene.tree.set_anchor(
                badge,
                Some(Anchored {
                    anchor: target,
                    placement: Placement::Below,
                    offset: (0.0, 0.0),
                    align: Align::Start,
                }),
            ));
            scene.frame();
            scene.frame();
            let gap = |scene: &Scene| {
                let (bx, by) = scene.tree.absolute_position(badge);
                let (tx, ty) = scene.tree.absolute_position(target);
                (bx - tx, by - ty)
            };
            let gap_below = gap(&scene);
            assert_eq!(gap_below.1, 20.0, "just below the target");

            // The anchor moves by its layout.
            scene
                .tree
                .set_layout_style(target, at(150.0, 100.0, 60.0, 20.0));
            let (moved, _) = scene.frame();
            assert!(moved);
            assert_eq!(gap(&scene), gap_below, "the badge went along");

            // Nothing changed: the passes after it count nothing.
            scene.available = (390.0, 290.0);
            let before = scene.stats();
            let (moved, damage) = scene.frame();
            assert!(!moved);
            assert_eq!(damage, Damage::None);
            assert_eq!(scene.stats().full_walks, before.full_walks);

            // The anchor moves by a transform, with no layout: the badge is placed again.
            scene
                .tree
                .get_mut(target)
                .unwrap()
                .paint
                .node_transform
                .translate_x
                .current = 25.0;
            let (moved, damage) = scene.frame();
            assert!(moved);
            assert_ne!(damage, Damage::None);
            assert_eq!(gap(&scene), gap_below, "the badge followed the transform");
        }

        /// The parts of a random world the edits treat specially.
        struct Parts {
            /// The flex containers under the root: their own style and transform are edited,
            /// so an ancestor moves while its children's layouts (relative to it) stay quiet.
            groups: Vec<NodeId>,
            /// The scroll view.
            view: NodeId,
            /// Nodes whose style the layout or the test owns: the scroll view and its
            /// content, the anchored badge, the layer, the calc-sized box.
            locked: Vec<NodeId>,
        }

        /// A tree of boxes, flex rows and columns, text, a scroll view, an anchored badge, a
        /// layer placed against a group and a calc-sized box, under a root sized to the
        /// available space, edited at random: styles (changed and rewritten the same), the
        /// available space (which moves the root's size, and with it the calc box and the
        /// layer), text, nodes added and removed, scroll offsets, transforms and styles of
        /// the groups. Every frame the epoch is checked against the layouts, and the damage
        /// against the full walk.
        fn random_world(seed: u64) -> (Scene, Rng, Parts) {
            let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
            let mut scene = Scene::new(Style {
                size: Size {
                    width: percent(1.0),
                    height: percent(1.0),
                },
                ..Default::default()
            });
            let mut groups = Vec::new();
            for _ in 0..4 {
                let mut style = fixed(rng.range(60.0, 140.0), rng.range(50.0, 120.0));
                style.flex_grow = rng.below(2) as f32;
                style.flex_direction = if rng.below(2) == 0 {
                    taffy::FlexDirection::Row
                } else {
                    taffy::FlexDirection::Column
                };
                let group = scene.add(scene.root, NodeKind::Container, style);
                for _ in 0..(2 + rng.below(4)) {
                    leaf(&mut scene, &mut rng, group);
                }
                groups.push(group);
            }
            let view = scene.add(
                scene.root,
                NodeKind::ScrollView(ScrollViewState::new(false)),
                at(250.0, 20.0, 100.0, 100.0),
            );
            let content = scene.add(view, NodeKind::Container, fixed(100.0, 300.0));
            for i in 0..5 {
                scene.add(
                    content,
                    NodeKind::Rect,
                    at(5.0, i as f32 * 50.0, 60.0, 40.0),
                );
            }
            let (a, b) = (scene.all[2], scene.all[3]);
            let anchored = scene.tree.set_anchor(
                b,
                Some(Anchored {
                    anchor: a,
                    placement: Placement::Below,
                    offset: (2.0, 2.0),
                    align: Align::Start,
                }),
            );
            // A layer, placed against a group at every layout.
            let layer = scene
                .tree
                .insert(NodeKind::Rect, at(0.0, 0.0, 60.0, 30.0), paint());
            scene.all.push(layer);
            scene.tree.open_overlay(
                scene.root,
                groups[1],
                layer,
                OverlayMeta {
                    anchor: Some(groups[1]),
                    placement: Some(Placement::Below),
                    ..Default::default()
                },
            );
            // A box whose width is half the root's less 10 px.
            let calc = scene.add(
                scene.root,
                NodeKind::Rect,
                Style {
                    position: Position::Absolute,
                    inset: TaffyRect {
                        left: length(10.0),
                        top: length(250.0),
                        right: auto(),
                        bottom: auto(),
                    },
                    size: Size {
                        width: auto(),
                        height: length(20.0),
                    },
                    ..Default::default()
                },
            );
            scene.tree.set_calc_size(
                calc,
                false,
                Some(CalcLen {
                    percent: 0.5,
                    px: -10.0,
                }),
            );
            let mut locked = vec![view, content, layer, calc];
            if anchored {
                locked.push(b);
            }
            (
                scene,
                rng,
                Parts {
                    groups,
                    view,
                    locked,
                },
            )
        }

        fn leaf(scene: &mut Scene, rng: &mut Rng, parent: NodeId) -> NodeId {
            let mut style = fixed(rng.range(10.0, 60.0), rng.range(10.0, 40.0));
            style.flex_grow = rng.below(2) as f32;
            if rng.below(4) == 0 {
                style.margin = TaffyRect {
                    left: length(rng.range(0.0, 8.0)),
                    right: length(0.0),
                    top: length(rng.range(0.0, 8.0)),
                    bottom: length(0.0),
                };
            }
            let kind = if rng.below(4) == 0 {
                text("some text")
            } else {
                NodeKind::Rect
            };
            scene.add(parent, kind, style)
        }

        fn edit(scene: &mut Scene, rng: &mut Rng, parts: &Parts) {
            let alive = scene.alive();
            // Leaves whose style and place are the edits' to change.
            let free: Vec<NodeId> = alive
                .iter()
                .copied()
                .filter(|id| {
                    *id != scene.root && !parts.locked.contains(id) && !parts.groups.contains(id)
                })
                .collect();
            // Anything but the root: transforms and colors.
            let any: Vec<NodeId> = alive
                .iter()
                .copied()
                .filter(|id| *id != scene.root)
                .collect();
            if free.is_empty() {
                return;
            }
            let id = free[rng.below(free.len())];
            match rng.below(14) {
                0 | 1 => {
                    let mut style = fixed(rng.range(10.0, 80.0), rng.range(10.0, 60.0));
                    style.flex_grow = rng.below(2) as f32;
                    scene.tree.set_layout_style(id, style);
                }
                2 => {
                    // The same style again, on a leaf or a group.
                    let id = if rng.below(2) == 0 {
                        id
                    } else {
                        parts.groups[rng.below(parts.groups.len())]
                    };
                    let same = scene.tree.get(id).unwrap().layout_style.clone();
                    scene.tree.set_layout_style(id, same);
                }
                3 | 4 => {
                    // Often the same as before, so some passes run taffy and change nothing.
                    scene.available = [
                        (400.0, 300.0),
                        (400.0, 300.0),
                        (397.0, 297.0),
                        (390.0, 300.0),
                        (400.0, 288.0),
                    ][rng.below(5)];
                }
                5 => {
                    if matches!(scene.tree.get(id).unwrap().kind, NodeKind::Text(_)) {
                        let content = "t".repeat(1 + rng.below(14));
                        scene.set_text(id, &content);
                    }
                }
                6 => {
                    let group = parts.groups[rng.below(parts.groups.len())];
                    leaf(scene, rng, group);
                }
                7 => {
                    scene.tree.remove(id);
                }
                8 => {
                    let target = any[rng.below(any.len())];
                    let color = Color::from_rgba8(rng.below(256) as u8, 40, 90, 255);
                    scene.tree.get_mut(target).unwrap().paint.background.current = color;
                }
                9 => {
                    if let NodeKind::ScrollView(state) =
                        &mut scene.tree.get_mut(parts.view).unwrap().kind
                    {
                        state.scroll.current = f64::from(rng.range(0.0, 200.0));
                    }
                }
                10 => {
                    // Any node, groups, the scroll view and the anchor's target included.
                    let target = any[rng.below(any.len())];
                    let transform = &mut scene.tree.get_mut(target).unwrap().paint.node_transform;
                    transform.translate_x.current = f64::from(rng.range(-15.0, 15.0));
                    transform.translate_y.current = f64::from(rng.range(-15.0, 15.0));
                }
                11 | 12 => {
                    // A group moves or resizes: its leaves' own layouts are relative to it.
                    let group = parts.groups[rng.below(parts.groups.len())];
                    let mut style = scene.tree.get(group).unwrap().layout_style.clone();
                    style.margin.left = length(rng.range(0.0, 30.0));
                    if rng.below(2) == 0 {
                        style.size.width = length(rng.range(60.0, 140.0));
                    }
                    scene.tree.set_layout_style(group, style);
                }
                _ => {
                    // The anchor's own place: its style, whatever it is.
                    let anchor = scene.all[2];
                    if scene.tree.get(anchor).is_some() && !parts.locked.contains(&anchor) {
                        let style = fixed(rng.range(10.0, 80.0), rng.range(10.0, 60.0));
                        scene.tree.set_layout_style(anchor, style);
                    }
                }
            }
        }

        #[test]
        fn random_edits_and_layouts_agree_with_the_full_walk_and_the_layouts() {
            let (mut bumped, mut quiet, mut incremental) = (0, 0, 0);
            for seed in 0..150 {
                let (mut scene, mut rng, parts) = random_world(seed);
                scene.frame();
                for frame in 0..50 {
                    for _ in 0..rng.below(4) {
                        edit(&mut scene, &mut rng, &parts);
                    }
                    // A panic here is reported with its seed and frame below.
                    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        scene.frame();
                    }));
                    if let Err(panic) = outcome {
                        eprintln!("seed {seed}, frame {frame}");
                        std::panic::resume_unwind(panic);
                    }
                }
                bumped += scene.bumped;
                quiet += scene.quiet;
                incremental += scene.stats().incremental_walks;
            }
            // Both kinds of pass happened, so both paths were checked, and the quiet ones
            // left the walk incremental at least some of the time.
            assert!(bumped > 100 && quiet > 100, "{bumped} counted, {quiet} not");
            assert!(incremental > 50, "{incremental} incremental walks");
        }
    }
}

#[cfg(test)]
mod terminal_tests {
    //! Perf (F10): a terminal's fingerprint reads its cells' revision, not the cells, so it
    //! must change with every write to them and with nothing else that is not painted; and a
    //! blink of its cursor damages the cursor's cell, not the terminal. CPU only: the cursor's
    //! rect a paint would have recorded is put in the `TextRenderer` by hand
    //! (`set_caret_paint_for_test`); the paint side is covered by the `terminal_caret_*` tests
    //! of `text.rs` and by `tests/terminal_blink_partial.rs`.

    use super::*;
    use engine_core::{CaretShape, PaintProperties, TerminalCell, UnfocusedCursor};
    use peniko::Color;
    use taffy::prelude::{AvailableSpace, Position, Rect as TaffyRect, Size, Style, auto, length};

    const W: u16 = 400;
    const H: u16 = 300;
    /// The terminal's box in the window.
    const BOX: Rect = Rect::new(20.0, 30.0, 220.0, 150.0);
    const COLS: u16 = 10;
    const ROWS: u16 = 4;
    /// Where the cursor is.
    const CURSOR: (u16, u16) = (1, 3);

    struct Rig {
        tree: Tree,
        root: NodeId,
        term: NodeId,
        tracker: DamageTracker,
        text: TextRenderer,
    }

    impl Rig {
        /// A focused terminal in a window, two frames in (the first is full, the second empty),
        /// its cursor recorded as painted in its cell.
        fn new() -> Self {
            let mut tree = Tree::new();
            let color = Color::from_rgba8(0x40, 0x40, 0x40, 0xFF);
            let root = tree.insert(
                NodeKind::Container,
                Style {
                    size: Size {
                        width: length(f32::from(W)),
                        height: length(f32::from(H)),
                    },
                    ..Default::default()
                },
                PaintProperties::new(color, 0.0, 1.0),
            );
            let mut state = TerminalState::new(COLS, ROWS, crate::MONOSPACE_FONT_FAMILY, 16.0);
            state.cursor_row = CURSOR.0;
            state.cursor_col = CURSOR.1;
            for (i, cell) in state.cells.iter_mut().enumerate() {
                cell.ch = char::from(b'a' + (i % 26) as u8);
            }
            let term = tree.insert(
                NodeKind::Terminal(Box::new(state)),
                Style {
                    position: Position::Absolute,
                    inset: TaffyRect {
                        left: length(20.0),
                        top: length(30.0),
                        right: auto(),
                        bottom: auto(),
                    },
                    size: Size {
                        width: length(200.0),
                        height: length(120.0),
                    },
                    ..Default::default()
                },
                PaintProperties::new(color, 0.0, 1.0),
            );
            tree.add_child(root, term);
            tree.set_focus_to(term);
            let mut rig = Self {
                tree,
                root,
                term,
                tracker: DamageTracker::with_verification(),
                text: TextRenderer::new(),
            };
            assert_eq!(rig.frame(), Damage::Full);
            assert_eq!(rig.frame(), Damage::None);
            rig.paint();
            rig
        }

        fn frame(&mut self) -> Damage {
            self.tree.compute_layout(
                self.root,
                Size {
                    width: AvailableSpace::Definite(f32::from(W)),
                    height: AvailableSpace::Definite(f32::from(H)),
                },
            );
            self.tracker
                .damage(&self.tree, self.root, W, H, &mut self.text)
        }

        /// The cursor's cell in the terminal's own coordinates.
        fn cell(&mut self) -> Rect {
            let (font_family, font_size) = {
                let state = self.state();
                (state.font_family.clone(), state.font_size)
            };
            let natural = self.text.monospace_cell_size(&font_family, font_size);
            let (cw, ch) = self.state().cell_size(natural);
            let (cw, ch) = (f64::from(cw), f64::from(ch));
            let (row, col) = (f64::from(CURSOR.0), f64::from(CURSOR.1));
            Rect::new(col * cw, row * ch, (col + 1.0) * cw, (row + 1.0) * ch)
        }

        /// The cursor's cell in the window.
        fn cell_in_window(&mut self) -> Rect {
            let cell = self.cell();
            Affine::translate((BOX.x0, BOX.y0)).transform_rect_bbox(cell)
        }

        /// What painting the frame the tracker just walked leaves behind: the cursor in its cell.
        fn paint(&mut self) {
            let base = self.tracker.records.get(self.term).unwrap().base;
            let cell = self.cell();
            self.text.set_caret_paint_for_test(self.term, base, cell);
        }

        fn state(&mut self) -> &mut TerminalState {
            match &mut self.tree.get_mut(self.term).unwrap().kind {
                NodeKind::Terminal(state) => state,
                _ => unreachable!("the terminal"),
            }
        }
    }

    fn rects(damage: &Damage) -> &[Rect] {
        match damage {
            Damage::Rects(rects) => rects,
            other => panic!("expected damage rects, got {other:?}"),
        }
    }

    /// The damage is the terminal's whole box (and a margin), or the whole window.
    fn whole_terminal(damage: &Damage) {
        assert!(
            matches!(damage, Damage::Full) || rects(damage).iter().any(|r| r.contains_rect(BOX)),
            "expected the terminal's box in {damage:?}"
        );
    }

    #[test]
    fn a_terminal_blink_damages_the_cursor_cell_and_both_phases_the_same_rect() {
        let mut rig = Rig::new();
        let cell = rig.cell_in_window();
        rig.state().caret_on = false;
        let off = rig.frame();
        let [off_rect] = rects(&off) else {
            panic!("one rect, got {off:?}");
        };
        assert!(
            off_rect.contains_rect(cell),
            "{off_rect:?} must hold {cell:?}"
        );
        // The cell, its margin, and whole pixels: far below the terminal's box.
        assert!(
            off_rect.area() <= cell.inflate(3.0, 3.0).area(),
            "{off_rect:?}"
        );
        assert!(off_rect.area() < BOX.area() / 20.0);
        rig.paint();
        rig.state().caret_on = true;
        assert_eq!(rig.frame(), off, "the same rect both ways");
        rig.paint();
        rig.state().caret_on = false;
        assert_eq!(rig.frame(), off);
    }

    #[test]
    fn a_terminal_blink_with_a_selection_damages_only_the_cursor_cell() {
        // The cursor is painted last, over the selection; a redraw of its cell repaints both.
        let mut rig = Rig::new();
        rig.state().selection_start = Some((0, 1));
        rig.state().selection_end = Some((2, 4));
        whole_terminal(&rig.frame());
        rig.paint();
        let cell = rig.cell_in_window();
        rig.state().caret_on = false;
        let damage = rig.frame();
        let [rect] = rects(&damage) else {
            panic!("one rect, got {damage:?}");
        };
        assert!(rect.contains_rect(cell) && rect.area() < BOX.area() / 20.0);
    }

    #[test]
    fn a_terminal_blink_of_each_cursor_shape_damages_the_same_cell() {
        for shape in [CaretShape::Block, CaretShape::Bar, CaretShape::Underline] {
            let mut rig = Rig::new();
            rig.state().caret_shape = shape;
            // Block is what it was (nothing changes); the others are a change to the terminal.
            let first = rig.frame();
            if shape == CaretShape::Block {
                assert_eq!(first, Damage::None);
            } else {
                whole_terminal(&first);
            }
            rig.paint();
            let cell = rig.cell_in_window();
            rig.state().caret_on = false;
            let damage = rig.frame();
            let [rect] = rects(&damage) else {
                panic!("{shape:?}: one rect, got {damage:?}");
            };
            assert!(rect.contains_rect(cell), "{shape:?}: {rect:?}");
            assert!(rect.area() < BOX.area() / 20.0, "{shape:?}: {rect:?}");
        }
    }

    #[test]
    fn a_terminal_change_of_cells_cursor_or_selection_damages_the_whole_terminal() {
        let mut rig = Rig::new();
        rig.state().cells[0].ch = 'Z';
        whole_terminal(&rig.frame());
        rig.paint();

        rig.state().cursor_col = 5;
        whole_terminal(&rig.frame());
        rig.paint();

        rig.state().selection_start = Some((0, 0));
        rig.state().selection_end = Some((0, 4));
        whole_terminal(&rig.frame());
    }

    #[test]
    fn a_terminal_blink_with_another_change_damages_the_whole_terminal() {
        let mut rig = Rig::new();
        rig.state().caret_on = false;
        rig.state().cells[7].ch = 'Z';
        whole_terminal(&rig.frame());

        let mut rig = Rig::new();
        rig.state().caret_on = false;
        let blue = Color::from_rgba8(0, 0, 0xFF, 0xFF);
        rig.tree.get_mut(rig.term).unwrap().paint.background.current = blue;
        whole_terminal(&rig.frame());
    }

    #[test]
    fn a_terminal_blink_without_a_known_cursor_paint_damages_the_whole_terminal() {
        // Never painted.
        let mut rig = Rig::new();
        rig.text = TextRenderer::new();
        rig.state().caret_on = false;
        whole_terminal(&rig.frame());

        // Painted in another state than the one recorded.
        let mut rig = Rig::new();
        let base = rig.tracker.records.get(rig.term).unwrap().base;
        let cell = rig.cell();
        rig.text.set_caret_paint_for_test(rig.term, base ^ 1, cell);
        rig.state().caret_on = false;
        whole_terminal(&rig.frame());

        // A cursor reaching past what the terminal paints.
        let mut rig = Rig::new();
        let base = rig.tracker.records.get(rig.term).unwrap().base;
        rig.text
            .set_caret_paint_for_test(rig.term, base, Rect::new(30.0, 400.0, 40.0, 416.0));
        rig.state().caret_on = false;
        whole_terminal(&rig.frame());
    }

    #[test]
    fn a_terminal_blink_with_the_view_scrolled_into_the_history_damages_the_whole_terminal() {
        let mut rig = Rig::new();
        rig.state().set_history(10, 3);
        whole_terminal(&rig.frame());
        rig.paint();
        rig.state().caret_on = false;
        whole_terminal(&rig.frame());
    }

    #[test]
    fn a_terminal_blink_where_the_cursor_is_not_drawn_changes_nothing() {
        // Unfocused (hidden, or an outline that does not blink).
        for outline in [false, true] {
            let mut rig = Rig::new();
            rig.state().caret_unfocused = if outline {
                UnfocusedCursor::Outline
            } else {
                UnfocusedCursor::Hidden
            };
            rig.tree.clear_focus();
            whole_terminal(&rig.frame());
            rig.state().caret_on = false;
            assert_eq!(rig.frame(), Damage::None, "unfocused, outline {outline}");
            rig.state().caret_on = true;
            assert_eq!(rig.frame(), Damage::None, "unfocused, outline {outline}");
        }

        // A hidden cursor, and one outside the grid.
        let mut rig = Rig::new();
        rig.state().cursor_visible = false;
        whole_terminal(&rig.frame());
        rig.state().caret_on = false;
        assert_eq!(rig.frame(), Damage::None, "hidden cursor");

        let mut rig = Rig::new();
        rig.state().cursor_col = COLS;
        whole_terminal(&rig.frame());
        rig.state().caret_on = false;
        assert_eq!(rig.frame(), Damage::None, "cursor outside the grid");
    }

    #[test]
    fn a_terminal_fingerprint_changes_with_every_painted_field_and_with_every_write_to_the_cells() {
        type Change = Box<dyn Fn(&mut TerminalState)>;
        let blue = Color::from_rgba8(0, 0, 0xFF, 0xFF);
        let changes: Vec<(&str, Change)> = vec![
            ("an index write", Box::new(|s| s.cells[3].ch = 'Z')),
            (
                "a write of one attribute",
                Box::new(|s| s.cells[3].bold = true),
            ),
            (
                "a color",
                Box::new(move |s| s.cells[3].fg = engine_core::CellColor::Rgb(blue)),
            ),
            ("fill", Box::new(|s| s.cells.fill(TerminalCell::blank()))),
            (
                "iter_mut",
                Box::new(|s| s.cells.iter_mut().for_each(|c| c.inverse = true)),
            ),
            (
                "a loop over &mut",
                Box::new(|s| {
                    for cell in &mut s.cells {
                        cell.italic = true;
                    }
                }),
            ),
            (
                "copy_within",
                Box::new(|s| s.cells.copy_within(COLS as usize.., 0)),
            ),
            (
                "set",
                Box::new(|s| {
                    let mut cells = s.cells.to_vec();
                    cells[0].ch = 'Q';
                    s.cells.set(cells);
                }),
            ),
            ("resize_grid", Box::new(|s| s.resize_grid(COLS + 2, ROWS))),
            (
                "resize_grid rows",
                Box::new(|s| s.resize_grid(COLS, ROWS - 1)),
            ),
            ("cursor_col", Box::new(|s| s.cursor_col = 4)),
            ("cursor_row", Box::new(|s| s.cursor_row = 2)),
            ("cursor_visible", Box::new(|s| s.cursor_visible = false)),
            ("font_family", Box::new(|s| s.font_family = "Roboto".into())),
            ("font_size", Box::new(|s| s.font_size = 14.0)),
            ("selection", Box::new(|s| s.selection_start = Some((0, 0)))),
            (
                "palette background",
                Box::new(move |s| s.palette.background = blue),
            ),
            (
                "palette foreground",
                Box::new(move |s| s.palette.foreground = Some(blue)),
            ),
            ("palette ansi", Box::new(move |s| s.palette.ansi[1] = blue)),
            ("line_height", Box::new(|s| s.line_height = Some(1.5))),
            ("caret_shape", Box::new(|s| s.caret_shape = CaretShape::Bar)),
            ("caret_width", Box::new(|s| s.caret_width = 4.0)),
            (
                "caret_unfocused",
                Box::new(|s| s.caret_unfocused = UnfocusedCursor::Outline),
            ),
            ("bold_weight", Box::new(|s| s.bold_weight = 600.0)),
            ("dim_opacity", Box::new(|s| s.dim_opacity = 0.3)),
            (
                "underline_offset",
                Box::new(|s| s.underline_offset = Some(2.0)),
            ),
            (
                "underline_thickness",
                Box::new(|s| s.underline_thickness = Some(2.0)),
            ),
            (
                "selection_foreground",
                Box::new(move |s| s.selection_foreground = Some(blue)),
            ),
            ("selection_radius", Box::new(|s| s.selection_radius = 3.0)),
            ("history", Box::new(|s| s.set_history(10, 2))),
            ("line_px", Box::new(|s| s.line_px = 19.0)),
            ("scroll", Box::new(|s| s.scroll.current = 7.0)),
        ];
        for (what, change) in &changes {
            let mut rig = Rig::new();
            change(rig.state());
            assert_ne!(rig.frame(), Damage::None, "{what} must damage the terminal");
        }
    }

    #[test]
    fn a_terminal_fingerprint_ignores_what_is_not_painted() {
        let mut rig = Rig::new();
        rig.state().caret_blink_ms = 500;
        rig.state().caret_epoch = Some(std::time::Instant::now());
        rig.state().escape_chord = None;
        assert_eq!(rig.frame(), Damage::None);
        // Reading the cells, or the state around them, is no change.
        let _ = rig.state().cells.iter().count();
        let _ = rig.state().cell(0, 0);
        assert_eq!(rig.frame(), Damage::None);
    }

    #[test]
    fn a_terminal_copy_of_the_state_paints_as_the_original_does() {
        // A clone has the same cells and so the same revision: the node swapped for a copy of
        // itself is not a change.
        let mut rig = Rig::new();
        let copy = rig.state().clone();
        if let NodeKind::Terminal(state) = &mut rig.tree.get_mut(rig.term).unwrap().kind {
            **state = copy;
        }
        assert_eq!(rig.frame(), Damage::None);
    }

    fn hashed(f: impl FnOnce(&mut std::collections::hash_map::DefaultHasher)) -> u64 {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        f(&mut h);
        h.finish()
    }

    #[test]
    fn an_underline_style_and_color_change_the_text_and_field_fingerprints() {
        use engine_core::{FieldSpan, TextSpan, UnderlineStyle};
        let text = |span: TextSpan| {
            hashed(|h| {
                options_fingerprint(
                    h,
                    &TextOptions {
                        spans: vec![span],
                        ..TextOptions::default()
                    },
                )
            })
        };
        let base = TextSpan {
            end: 3,
            underline: true,
            ..TextSpan::default()
        };
        let wavy = TextSpan {
            underline_style: UnderlineStyle::Wavy,
            ..base.clone()
        };
        let red = TextSpan {
            underline_color: Some(Color::from_rgba8(255, 0, 0, 255)),
            ..base.clone()
        };
        let all = [text(base), text(wavy), text(red)];
        assert!(all[0] != all[1] && all[0] != all[2] && all[1] != all[2]);

        let field = |span: FieldSpan| {
            hashed(|h| {
                let mut state = TextFieldState::new("abc", "Roboto", 400.0, 14.0);
                state.edit_hooks(|hooks| hooks.style_spans = vec![span]);
                field_fingerprint(h, &state, None)
            })
        };
        let base = FieldSpan {
            range: 0..3,
            underline: true,
            ..FieldSpan::default()
        };
        let dotted = FieldSpan {
            underline_style: UnderlineStyle::Dotted,
            ..base.clone()
        };
        let blue = FieldSpan {
            underline_color: Some(Color::from_rgba8(0, 0, 255, 255)),
            ..base.clone()
        };
        let all = [field(base), field(dotted), field(blue)];
        assert!(all[0] != all[1] && all[0] != all[2] && all[1] != all[2]);
    }
}
