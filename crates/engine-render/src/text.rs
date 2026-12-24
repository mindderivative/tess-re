//! `parley`-based text shaping, feeding `vello_gpu`'s low-level glyph
//! API (§14 step 4, the typography spike).
//!
//! `parley` shapes text (line-breaking, BiDi, font-fallback) into a
//! `Layout` of positioned glyph runs; `vello_gpu` only knows how to
//! draw an already-positioned run of glyph ids (`Scene::glyph_run`,
//! backed by `glifo::Glyph { id, x, y }`) -- this module is the glue
//! between the two, which is exactly what §14 step 4 exists to spike:
//! "get real signal on parley's current line-breaking/BiDi/font-fallback
//! behavior before component work depends on it."

use std::borrow::Cow;
use std::collections::HashMap;
use std::ops::Range;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

use engine_core::{
    FontSettings, NodeId, NodeKind, ResolvedPalette, TabStops, TerminalCell, TerminalState,
    TextAlign, TextFieldState, TextOptions, TextSpan, TextState, Tree, UnderlineStyle,
};
use parley::fontique::{Collection, CollectionOptions};
use parley::{
    Affinity, Alignment, AlignmentOptions, Cursor, FontContext, FontFamily, FontStyle, FontWeight,
    InlineBox, InlineBoxKind, LayoutContext, PositionedLayoutItem, Selection, StyleProperty,
};
use peniko::kurbo::{Affine, Point, Rect, Shape};
use peniko::{Blob, Color};
use vello_gpu::{Resources, Scene};

use crate::fonts;
use crate::measure_cache::{MeasureCache, MeasureKey};
use crate::script_fallback::ScriptFallbacks;
use crate::underline;

const ROBOTO_REGULAR: &[u8] = include_bytes!("../assets/fonts/Roboto-Regular.ttf");
const ROBOTO_MEDIUM: &[u8] = include_bytes!("../assets/fonts/Roboto-Medium.ttf");
const NOTO_SANS_ARABIC: &[u8] = include_bytes!("../assets/fonts/NotoSansArabic-Regular.ttf");
/// M32 Phase 1 (§5, §8, §10): the real bundled monospace face --
/// `assets/fonts/README.md` has the full real attribution. Real family
/// name confirmed by direct read of the font's own `name` table (Python
/// `fontTools.ttLib.TTFont(...)['name']`, nameID 1), not assumed from
/// the filename: `"Hack Nerd Font Mono"` (below).
/// The faces every renderer registers, as raw files.
pub(crate) fn bundled_fonts() -> [&'static [u8]; 4] {
    [
        ROBOTO_REGULAR,
        ROBOTO_MEDIUM,
        NOTO_SANS_ARABIC,
        HACK_NERD_FONT_MONO,
    ]
}

const HACK_NERD_FONT_MONO: &[u8] = include_bytes!("../assets/fonts/HackNerdFontMono-Regular.ttf");
/// The real family name `Hack Nerd Font Mono`'s own `name` table
/// reports -- what every `FontFamily::named(...)` call below must pass
/// to actually resolve to this bundled face.
pub const MONOSPACE_FONT_FAMILY: &str = "Hack Nerd Font Mono";

/// The exact inputs a shaped `Layout` depends on -- equality here
/// functionally determines the output, which is what makes caching by
/// `NodeId` (below) safe without any separate invalidation logic.
#[derive(PartialEq)]
struct LayoutCacheKey {
    content: String,
    font_family: String,
    font_weight: f32,
    font_size: f32,
    max_width: f32,
    align: TextAlign,
    /// M62 Phase 1 (§7.1, §16.3): part of the real cache-invalidation
    /// key for the identical reason every other shaping input already
    /// is -- a changed `StyleProperty::LineHeight` push changes the
    /// real glyph-run vertical advance `Layout::lines()` reports.
    line_height: Option<f32>,
    /// M31 Phase 4 (§5, §8): real per-byte-range syntax coloring, part
    /// of the real cache-invalidation key for the identical reason
    /// every other shaping input already is -- a different real
    /// `StyleProperty::Brush` push changes what `Glyph::style_index`
    /// (and, through it, `Layout::styles()[..].brush`) each real glyph
    /// resolves to, which `draw_field`'s own paint loop reads directly
    /// (`shaped_layout`'s own real build below).
    spans: Vec<(Range<usize>, Color)>,
    /// M96: italics, letter spacing, wrapping, and the line limit.
    options: TextOptions,
}

/// How many layouts `TextRenderer::field_layout` keeps: the text inputs of a screen (the paint of
/// each asks for its layout every frame, so a screen with more inputs than this would shape them
/// all again each frame), one of them being dragged in, do not push each other out. The bytes
/// (`FIELD_LAYOUT_MEMO_BYTES`) bound the memory.
const FIELD_LAYOUT_MEMO: usize = 64;

/// The most memory `TextRenderer::field_layout` keeps, by `field_layout_bytes`' estimate. A layout
/// whose estimate alone is over it is not kept.
const FIELD_LAYOUT_MEMO_BYTES: usize = 8 << 20;

/// An estimate, deliberately generous, of what a memoized layout of `content_len` bytes of text
/// and `spans` styled ranges holds: the key's copy of the text and spans, and what `parley` keeps
/// per character (clusters, glyphs, line and run data, about 40 to 60 bytes a character).
fn field_layout_bytes(content_len: usize, spans: usize) -> usize {
    4096 + content_len * 65 + spans * std::mem::size_of::<TextSpan>()
}

/// The room left under an inline box for the row's descenders, as a part of the font size:
/// `parley` makes a row only as tall as the taller of its text and its boxes, and puts a box's
/// bottom on the baseline, so without it a tall box would stick out into the row above.
const BOX_DESCENT: f32 = 0.25;

/// One inline node as the shaping takes it: at byte `at` of the shaped text, the box's size in
/// pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
struct FieldBox {
    at: usize,
    width: f32,
    height: f32,
}

impl FieldBox {
    /// The box as `parley` is given it. Its id carries the offset and the box's own height, which
    /// is not the height `parley` sees (see `BOX_DESCENT`): `placed_box` reads both back.
    fn inline_box(self, font_size: f32) -> InlineBox {
        InlineBox {
            id: (u64::from(self.height.to_bits()) << 32) | self.at as u64,
            kind: InlineBoxKind::InFlow,
            index: self.at,
            width: self.width,
            height: self.height + BOX_DESCENT * font_size,
        }
    }
}

/// An inline box where the layout put it: the shaped byte offset of its character, the row it is
/// on, and the image's rectangle in the layout's coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
struct PlacedBox {
    at: usize,
    row: usize,
    rect: Rect,
}

fn placed_box(row: &Row<'_>, placed: &parley::PositionedInlineBox) -> PlacedBox {
    let height = f32::from_bits((placed.id >> 32) as u32);
    let bottom = f64::from(placed.y + placed.height + row.offset);
    PlacedBox {
        at: row.chunk.start + (placed.id & u64::from(u32::MAX)) as usize,
        row: row.index,
        rect: Rect::new(
            f64::from(placed.x),
            bottom - f64::from(height),
            f64::from(placed.x + placed.width),
            bottom,
        ),
    }
}

/// The boxes of the inline nodes of `state`, at their offsets in the shaped text: `map` takes an
/// offset in `content` there (not used while `preedit` is composed in at the cursor). A box wider
/// than `max_width` is scaled to it, keeping its shape. A node a fold hides, or whose character
/// is gone, has none, and an obscured input shows only bullets.
fn field_boxes(
    state: &TextFieldState,
    preedit: Option<&str>,
    max_width: f32,
    map: impl Fn(usize) -> usize,
) -> Vec<FieldBox> {
    field_box_nodes(state, preedit, max_width, map)
        .into_iter()
        .map(|(b, _)| b)
        .collect()
}

/// `field_boxes`, each beside the node it is the box of, in the order of the text.
fn field_box_nodes<'a>(
    state: &'a TextFieldState,
    preedit: Option<&str>,
    max_width: f32,
    map: impl Fn(usize) -> usize,
) -> Vec<(FieldBox, &'a engine_core::InlineNode)> {
    if state.obscured {
        return Vec::new();
    }
    state
        .inline_nodes()
        .iter()
        .filter(|node| {
            state
                .content
                .get(node.offset..)
                .is_some_and(|rest| rest.starts_with(engine_core::INLINE_NODE_CHAR))
                && !state
                    .folded_ranges
                    .iter()
                    .any(|fold| fold.start <= node.offset && node.offset < fold.end)
        })
        .map(|node| {
            let at = match preedit {
                Some(preedit) if node.offset >= state.cursor => node.offset + preedit.len(),
                Some(_) => node.offset,
                None => map(node.offset),
            };
            let scale = (max_width.max(1.0) / node.width).min(1.0);
            let b = FieldBox {
                at,
                width: node.width * scale,
                height: node.height * scale,
            };
            (b, node)
        })
        .collect()
}

/// R5b: the shaped layout of a text input's text, as the field code holds it. Every user of the
/// field code asks this type, not `parley`, for geometry.
///
/// It is a stack of chunks, each the `parley` layout of a run of whole lines of the text (a chunk
/// ends with its line feed, or is the end of the text), set one below the other. Most inputs are
/// one chunk, the layout of the whole text. A long left-to-right text of plain lines is shaped as
/// one chunk per line (`TextRenderer::chunk_layouts`), so that an edit shapes only the lines it
/// touches and the rest come from the chunk memo. Every offset this type takes or gives is an
/// absolute byte offset in the shaped text, and every y is in the layout's own coordinates: a
/// chunk only adds its own start and top. (Boxes in the text, keyed by byte offset, can be
/// placed the same way.)
///
/// The data is shared (`Arc`) between the memo and the nodes that paint from it.
#[derive(Clone)]
struct FieldLayout(Arc<FieldLayoutData>);

struct FieldLayoutData {
    chunks: Vec<Chunk>,
    width: f32,
    full_width: f32,
    height: f32,
    rows: usize,
    /// What the chunks were cut from, kept so that the next build of a text a little changed can
    /// reuse the chunks whose inputs are the same (`chunk_layouts`). `None` for one whole layout.
    inputs: Option<Arc<ChunkInputs>>,
    /// The rows of this layout as `row_sigs` gives them, before the text input's place is added
    /// (`RowSigs`): taken once, whatever the place the input is asked at.
    rows_kept: OnceLock<Arc<Vec<RelRow>>>,
}

/// The colors and styled ranges as `chunk_layouts` cut them by chunk, kept with the layout.
struct ChunkInputs {
    /// Each color piece with the chunk it is in, in chunk order.
    relative: Vec<ChunkBrush>,
    /// Each styled range's ends, clamped (`ChunkSpans::clamped`), and the `(chunk, index)` pairs.
    clamped: Vec<(usize, usize)>,
    span_refs: Vec<(usize, usize)>,
    /// Where each chunk's colors start in `relative`, and its styled ranges in `span_refs` (one
    /// more than the chunks: the end): what lets a later build read a chunk's inputs without a
    /// search.
    brush_at: Vec<u32>,
    span_at: Vec<u32>,
    /// With `ordered`, how many of `relative`'s pieces the colors given up to and including each
    /// (in the order they were given) made: the cut of a run of colors is a run of pieces.
    /// `ordered` is false when the pieces had to be sorted by chunk, which loses that order.
    brush_ends: Vec<u32>,
    ordered: bool,
}

/// What `row_sigs` keeps of a chunk's layout, shared by every text the layout is a chunk of.
#[derive(Default)]
struct ChunkSigs {
    /// What `row_sigs` hashed of each row of the layout: see `local_sigs`.
    local: OnceLock<Vec<u64>>,
    /// The rows as `row_sigs` gives them (everything but the text input's own place), for the
    /// chunk at one place: the first one it was asked at. A chunk an edit did not move, in a text
    /// an edit did not make taller or shorter above it, is there again and needs no work.
    placed: OnceLock<PlacedRows>,
}

/// A chunk's rows for the `RowSig`s of a text input, taken for a chunk `y` (as bits) below the
/// top of its text, of which `rows` rows are shown.
struct PlacedRows {
    y: u64,
    rows: usize,
    sigs: Vec<RelRow>,
}

/// A `RowSig` before the text input's place is added to its top and bottom.
#[derive(Clone, Copy)]
struct RelRow {
    top: f32,
    bottom: f32,
    hash: u64,
}

/// One chunk of a `FieldLayout`: the layout of `start..` of the text up to the next chunk's start,
/// of which the first `rows` rows are shown (a chunk ended by a line feed has an empty row after
/// it, which is the next chunk's first), `y` below the top of the whole.
struct Chunk {
    layout: Arc<parley::Layout<[u8; 4]>>,
    start: usize,
    y: f64,
    row0: usize,
    rows: usize,
    /// How far down the next chunk starts (`chunk_layouts` sums it from the rows shown).
    height: f64,
    /// What `row_sigs` kept of the layout (shared by every text this layout is a chunk of).
    sigs: Arc<ChunkSigs>,
}

impl Chunk {
    fn view(&self) -> ChunkRef<'_> {
        ChunkRef {
            layout: &self.layout,
            start: self.start,
            y: self.y,
            row0: self.row0,
            rows: self.rows,
            sigs: Some(&self.sigs),
        }
    }
}

/// A chunk, borrowed.
#[derive(Clone, Copy)]
struct ChunkRef<'a> {
    layout: &'a parley::Layout<[u8; 4]>,
    start: usize,
    y: f64,
    row0: usize,
    rows: usize,
    sigs: Option<&'a ChunkSigs>,
}

impl<'a> ChunkRef<'a> {
    /// The rows of the chunk, each with the whole pixels it is moved down by to be where it is in
    /// one layout of the whole text: `parley` puts a row at the whole pixel its running height
    /// rounds to, so a row `s` below its chunk's top, in a chunk `y` below the top, is at
    /// `round(y + s)`, where the chunk's own layout put it at `round(s)`.
    fn rows(self) -> impl Iterator<Item = Row<'a>> {
        let mut below = 0.0_f64;
        self.layout
            .lines()
            .take(self.rows)
            .enumerate()
            .map(move |(at, line)| {
                let offset = ((self.y + below).round() - below.round()) as f32;
                below += f64::from(line.metrics().line_height);
                Row {
                    line,
                    chunk: self,
                    offset,
                    index: self.row0 + at,
                }
            })
    }
}

/// `parley`'s `caret` at shaped byte `offset`, moved to the side of an inline box it is next to.
/// A box sits before its own character, which has no width, so `parley` puts a caret before a
/// box that starts a row after the box.
fn beside_box(chunk: ChunkRef<'_>, offset: usize, affinity: Affinity, caret: Rect) -> Rect {
    for row in chunk.rows() {
        let same_row = (f64::from(row.top()) - caret.y0).abs() < 0.5;
        for placed in Laid::row_boxes(&row) {
            let x = if placed.at == offset && (same_row || affinity == Affinity::Downstream) {
                placed.rect.x0
            } else if placed.at + engine_core::INLINE_NODE_CHAR.len_utf8() == offset && same_row {
                placed.rect.x1
            } else {
                continue;
            };
            return Rect::new(
                x,
                f64::from(row.top()),
                x + caret.width(),
                f64::from(row.bottom()),
            );
        }
    }
    caret
}

/// A layout as the code that paints and measures reads it: one `parley` layout (a static
/// ellipsized line, or what `FieldLayout::whole` gives) or a `FieldLayout`'s chunks.
#[derive(Clone, Copy)]
enum Laid<'a> {
    One(&'a parley::Layout<[u8; 4]>),
    Stack(&'a FieldLayoutData),
}

/// One row of a `Laid`: the line, the chunk it is in and its index in the whole.
struct Row<'a> {
    line: parley::layout::Line<'a, [u8; 4]>,
    chunk: ChunkRef<'a>,
    /// The whole pixels the row is below where its chunk's own layout has it.
    offset: f32,
    index: usize,
}

impl Row<'_> {
    /// The top and bottom of the row's block, in the layout's coordinates.
    fn top(&self) -> f32 {
        self.line.metrics().block_min_coord + self.offset
    }

    fn bottom(&self) -> f32 {
        self.line.metrics().block_max_coord + self.offset
    }

    /// The bytes of the shaped text the row shows.
    fn text_range(&self) -> Range<usize> {
        let range = self.line.text_range();
        range.start + self.chunk.start..range.end + self.chunk.start
    }
}

impl<'a> Laid<'a> {
    fn chunks(self) -> impl Iterator<Item = ChunkRef<'a>> {
        let (one, many): (Option<ChunkRef<'a>>, &'a [Chunk]) = match self {
            Laid::One(layout) => (
                Some(ChunkRef {
                    layout,
                    start: 0,
                    y: 0.0,
                    row0: 0,
                    rows: layout.len(),
                    sigs: None,
                }),
                NO_CHUNKS,
            ),
            Laid::Stack(data) => (None, &data.chunks),
        };
        one.into_iter().chain(many.iter().map(Chunk::view))
    }

    fn width(self) -> f32 {
        match self {
            Laid::One(layout) => layout.width(),
            Laid::Stack(data) => data.width,
        }
    }

    fn full_width(self) -> f32 {
        match self {
            Laid::One(layout) => layout.full_width(),
            Laid::Stack(data) => data.full_width,
        }
    }

    fn height(self) -> f32 {
        match self {
            Laid::One(layout) => layout.height(),
            Laid::Stack(data) => data.height,
        }
    }

    /// The single `parley` layout, when this is one.
    fn whole(self) -> Option<&'a parley::Layout<[u8; 4]>> {
        match self {
            Laid::One(layout) => Some(layout),
            Laid::Stack(data) => match data.chunks.as_slice() {
                [only] => Some(&*only.layout),
                _ => None,
            },
        }
    }

    /// The rows, top to bottom.
    fn rows(self) -> impl Iterator<Item = Row<'a>> {
        self.chunks().flat_map(ChunkRef::rows)
    }

    /// The inline boxes of one row, left to right.
    fn row_boxes(row: &Row<'a>) -> Vec<PlacedBox> {
        row.line
            .items()
            .filter_map(|item| match item {
                PositionedLayoutItem::InlineBox(placed) => Some(placed_box(row, &placed)),
                PositionedLayoutItem::GlyphRun(_) => None,
            })
            .collect()
    }

    /// Whether there is any inline box.
    fn has_boxes(self) -> bool {
        self.chunks()
            .any(|chunk| !chunk.layout.inline_boxes().is_empty())
    }

    /// Every inline box, in text order.
    fn boxes(self) -> Vec<PlacedBox> {
        let mut out = Vec::new();
        if self.has_boxes() {
            for row in self.rows() {
                out.extend(Self::row_boxes(&row));
            }
        }
        out
    }

    /// The number of rows.
    fn len(self) -> usize {
        match self {
            Laid::One(layout) => layout.len(),
            Laid::Stack(data) => data.rows,
        }
    }

    /// Whether there is no text (and so no row).
    fn is_empty(self) -> bool {
        match self {
            Laid::One(layout) => layout.is_empty(),
            Laid::Stack(data) => data.chunks.len() == 1 && data.chunks[0].layout.is_empty(),
        }
    }

    /// Row `index`, if there is one.
    fn row(self, index: usize) -> Option<Row<'a>> {
        let chunk = match self {
            Laid::One(_) => self.chunks().next()?,
            Laid::Stack(data) => {
                let at = data
                    .chunks
                    .partition_point(|chunk| chunk.row0 <= index)
                    .checked_sub(1)?;
                data.chunks[at].view()
            }
        };
        let within = index
            .checked_sub(chunk.row0)
            .filter(|&at| at < chunk.rows)?;
        chunk.rows().nth(within)
    }

    /// The byte offset of `text` (the text this was shaped from) nearest the point `(x, y)` in the
    /// layout's coordinates, on a grapheme boundary (`click_offset`). The point is resolved in
    /// the chunk it is in, or the nearest.
    fn click(self, text: &str, x: f32, y: f32) -> usize {
        // On an inline box the caret goes to its nearer side.
        if self.has_boxes() {
            for row in self.rows() {
                if y < row.top() || y >= row.bottom() {
                    continue;
                }
                let x = f64::from(x);
                if let Some(hit) = Self::row_boxes(&row)
                    .into_iter()
                    .find(|b| b.rect.x0 <= x && x < b.rect.x1)
                {
                    return if x < hit.rect.center().x {
                        hit.at
                    } else {
                        hit.at + engine_core::INLINE_NODE_CHAR.len_utf8()
                    };
                }
            }
        }
        match self {
            Laid::One(layout) => click_offset(layout, text, x, y),
            Laid::Stack(data) => {
                let at = data
                    .chunks
                    .partition_point(|chunk| chunk.y <= f64::from(y))
                    .saturating_sub(1);
                let chunk = &data.chunks[at];
                let end = data
                    .chunks
                    .get(at + 1)
                    .map_or(text.len(), |next| next.start);
                chunk.start
                    + click_offset(
                        &chunk.layout,
                        &text[chunk.start..end],
                        x,
                        y - chunk.y.round() as f32,
                    )
            }
        }
    }

    /// The chunk `offset` of the shaped text is in: where a chunk starts is in that chunk, the end
    /// of the text is in the last.
    fn chunk_at(self, offset: usize) -> ChunkRef<'a> {
        match self {
            Laid::One(_) => self.chunks().next().expect("a layout is a chunk"),
            Laid::Stack(data) => {
                let at = data
                    .chunks
                    .partition_point(|chunk| chunk.start <= offset)
                    .saturating_sub(1);
                data.chunks[at].view()
            }
        }
    }

    /// The caret at byte `offset` of the shaped text, `width` wide, in the layout's coordinates.
    /// An offset where a chunk starts is in that chunk (the start of its first row); the end of
    /// the text is in the last.
    fn caret(self, offset: usize, affinity: Affinity, width: f32) -> Rect {
        let chunk = match self {
            Laid::One(layout) => ChunkRef {
                layout,
                start: 0,
                y: 0.0,
                row0: 0,
                rows: layout.len(),
                sigs: None,
            },
            Laid::Stack(data) => {
                let at = data
                    .chunks
                    .partition_point(|chunk| chunk.start <= offset)
                    .saturating_sub(1);
                data.chunks[at].view()
            }
        };
        let local = offset.saturating_sub(chunk.start);
        let bounds = caret_geometry(
            chunk.layout,
            Cursor::from_byte_index(chunk.layout, local, affinity),
            width,
        );
        // The row the caret is on: the one whose top is the caret's.
        let offset = chunk
            .rows()
            .map(|row| {
                let top = f64::from(row.line.metrics().block_min_coord);
                ((top - bounds.y0).abs(), row.offset)
            })
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map_or(chunk.y.round() as f32, |(_, offset)| offset);
        let caret = Rect::new(
            bounds.x0,
            bounds.y0 + f64::from(offset),
            bounds.x1,
            bounds.y1 + f64::from(offset),
        );
        if chunk.layout.inline_boxes().is_empty() {
            caret
        } else {
            beside_box(chunk, chunk.start + local, affinity, caret)
        }
    }
}

impl Laid<'_> {
    /// R5d: the rectangles that highlight the bytes between `anchor` and `focus` of the shaped
    /// text, each with the index of its row, in the layout's coordinates: what `parley` gives one
    /// layout of the whole text, made from each chunk the range crosses (its own geometry of the
    /// part of the range in it, its rows moved to where they are in the whole), so that a
    /// selection in a long text shapes and walks nothing it does not show. `wanted(top, bottom)`
    /// says whether a chunk with those rows is wanted at all: the rectangles of the others are
    /// left out (a paint knows which are in its clip).
    fn selection_rects(
        self,
        anchor: usize,
        focus: usize,
        wanted: impl Fn(f64, f64) -> bool,
    ) -> Vec<(usize, Rect)> {
        let (lo, hi) = (anchor.min(focus), anchor.max(focus));
        let mut out = Vec::new();
        if lo == hi {
            return out;
        }
        let chunks: Vec<ChunkRef<'_>> = self.chunks().collect();
        let first = chunks
            .partition_point(|chunk| chunk.start <= lo)
            .saturating_sub(1);
        for (at, chunk) in chunks.iter().enumerate().skip(first) {
            if chunk.start >= hi {
                break;
            }
            let end = chunks.get(at + 1).map_or(usize::MAX, |next| next.start);
            let top = chunk.y;
            if !wanted(top, top + f64::from(chunk.layout.height())) {
                continue;
            }
            let (from, to) = (lo.max(chunk.start) - chunk.start, hi.min(end) - chunk.start);
            if from >= to {
                continue;
            }
            let selection = Selection::new(
                Cursor::from_byte_index(chunk.layout, from, Affinity::Downstream),
                Cursor::from_byte_index(chunk.layout, to, Affinity::Downstream),
            );
            let offsets: Vec<f32> = chunk.rows().map(|row| row.offset).collect();
            for (line, rect) in selection_rects(chunk.layout, &selection) {
                // (The empty row a chunk ends with is the next chunk's first.)
                let Some(&offset) = offsets.get(line) else {
                    continue;
                };
                out.push((
                    chunk.row0 + line,
                    rect + peniko::kurbo::Vec2::new(0.0, f64::from(offset)),
                ));
            }
        }
        out
    }
}

impl FieldLayout {
    /// One layout as the whole text.
    fn new(layout: parley::Layout<[u8; 4]>) -> Self {
        let (width, full_width, height, rows) = (
            layout.width(),
            layout.full_width(),
            layout.height(),
            layout.len(),
        );
        Self(Arc::new(FieldLayoutData {
            chunks: vec![Chunk {
                layout: Arc::new(layout),
                start: 0,
                y: 0.0,
                row0: 0,
                rows,
                height: 0.0,
                sigs: Arc::default(),
            }],
            width,
            full_width,
            height,
            rows,
            inputs: None,
            rows_kept: OnceLock::new(),
        }))
    }

    /// Which layout this is: the same for clones, different for every shaping. Keys a cache of
    /// what was derived from it (the accessibility lines).
    fn id(&self) -> usize {
        Arc::as_ptr(&self.0) as usize
    }

    fn shown(&self) -> Laid<'_> {
        Laid::Stack(&self.0)
    }

    /// The rows of this layout for the damage tracker (`RowSigs`), placed by `at`. The rows
    /// themselves are taken once per layout (a text input whose layout did not change, or the
    /// last frame's layout read again as the painted rows, has them already), and the place is
    /// added when a row is read, so a layout asked at another place (a scroll) builds nothing.
    /// With inline nodes, whose images are part of the hash, they are taken each time.
    #[cfg(test)]
    fn row_sigs_kept(&self, state: &TextFieldState, at: TextPlacement) -> RowSigs {
        RowSigs {
            rows: self.rows_kept(state),
            dy: self.row_top(state, at),
        }
    }

    /// How far down the text input the layout's rows are: the top of `at` as `aligned_field`
    /// places it.
    fn row_top(&self, state: &TextFieldState, at: TextPlacement) -> f64 {
        aligned_field(at, state, self.width(), self.height()).y
    }

    /// The layout's rows before the place is added (`RowSigs`), taken once.
    fn rows_kept(&self, state: &TextFieldState) -> Arc<Vec<RelRow>> {
        if state.inline_nodes().is_empty() {
            Arc::clone(
                self.0
                    .rows_kept
                    .get_or_init(|| Arc::new(row_rels(self.shown(), state))),
            )
        } else {
            Arc::new(row_rels(self.shown(), state))
        }
    }

    /// What the chunks' inputs take, for the memo's budget.
    fn inputs_bytes(&self) -> usize {
        self.0.inputs.as_ref().map_or(0, |inputs| {
            std::mem::size_of_val(&inputs.relative[..])
                + std::mem::size_of_val(&inputs.clamped[..])
                + std::mem::size_of_val(&inputs.span_refs[..])
                + std::mem::size_of_val(&inputs.brush_at[..])
                + std::mem::size_of_val(&inputs.span_at[..])
                + std::mem::size_of_val(&inputs.brush_ends[..])
        })
    }

    /// Whether this is one layout of the whole text.
    fn is_whole(&self) -> bool {
        self.0.chunks.len() == 1
    }

    /// The one layout of the whole text, for the callers that need `parley`'s own geometry
    /// (a selection, a click, a step by rows): they ask for a whole layout (`Want::Whole`), so
    /// this is never a stack of several.
    fn whole(&self) -> &parley::Layout<[u8; 4]> {
        debug_assert!(
            self.is_whole(),
            "a chunked layout where a whole one was asked for"
        );
        &self.0.chunks[0].layout
    }

    fn width(&self) -> f32 {
        self.0.width
    }

    fn full_width(&self) -> f32 {
        self.0.full_width
    }

    fn height(&self) -> f32 {
        self.0.height
    }

    fn len(&self) -> usize {
        self.0.rows
    }
}

const NO_CHUNKS: &[Chunk] = &[];

/// What shape of `FieldLayout` a caller can use.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Want {
    /// One layout of the whole text: the caller asks `parley` itself (`FieldLayout::whole`).
    Whole,
    /// Whole, or, for a long plain text, a stack of chunks (`FieldLayout::shown`).
    Chunks,
}

/// The shape of layout a caller of `Laid` can ask for `state`: chunks, unless a composition or a
/// fold needs `parley`'s own geometry over the whole text.
fn chunks_want(state: &TextFieldState) -> Want {
    if state.preedit.as_deref().is_none_or(str::is_empty) && state.folded_ranges.is_empty() {
        Want::Chunks
    } else {
        Want::Whole
    }
}

/// The least number of lines a text has to have to be shaped by chunks: a shorter text is one
/// quick shaping, and one layout.
const FIELD_CHUNK_MIN_LINES: usize = 16;

/// One layout `TextRenderer::field_layout` shaped, with every input `build_field_layout` was given
/// (the whole key: equal inputs give an equal layout, for the fonts the renderer has) and the
/// font set it was shaped under: the registry generation the renderer had synced to (the families
/// text falls back to are read from the registry) and a tag of the renderer's own collection
/// (its bundled faces and whether it reads the system's fonts). Registering a font also drops the
/// memo's older entries, in `sync_registered_fonts`, like every other shaping cache here.
/// Entries are shared (`Arc`) between the memo and the nodes that paint from them
/// (`TextRenderer::field_pins`), and only read.
struct FieldLayoutEntry {
    generation: u64,
    fonts: u64,
    bytes: usize,
    content: String,
    font_family: String,
    font_weight: f32,
    font_size: f32,
    letter_spacing: f32,
    font_settings: FontSettings,
    line_height: Option<f32>,
    max_width: f32,
    spans: Vec<TextSpan>,
    boxes: Vec<FieldBox>,
    /// The colors the layout's glyph runs carry (the syntax coloring `draw_field` paints with).
    /// They change no geometry (a brush is not a shaping input), so the interactive paths take
    /// any layout of the same shaping (`Brushes::Any`), and painting only one with its own colors
    /// (`Brushes::Exactly`).
    brushes: Vec<(Range<usize>, Color)>,
    layout: FieldLayout,
}

/// The shaping inputs of a field layout, borrowed: what a `FieldLayoutEntry` is compared with.
struct FieldKey<'a> {
    generation: u64,
    fonts: u64,
    content: &'a str,
    font_family: &'a str,
    font_weight: f32,
    font_size: f32,
    letter_spacing: f32,
    font_settings: &'a FontSettings,
    line_height: Option<f32>,
    max_width: f32,
    spans: &'a [TextSpan],
    boxes: &'a [FieldBox],
}

impl FieldLayoutEntry {
    /// Whether this entry is the layout `key` asks for: every shaping input equal, and, with
    /// `brushes`, exactly those colors (`None`: any, the geometry's choice). The cheap fields are
    /// compared first and the text last.
    fn matches(&self, key: &FieldKey<'_>, brushes: Option<&[(Range<usize>, Color)]>) -> bool {
        self.generation == key.generation
            && self.fonts == key.fonts
            && self.max_width == key.max_width
            && self.font_size == key.font_size
            && self.font_weight == key.font_weight
            && self.letter_spacing == key.letter_spacing
            && self.font_settings == *key.font_settings
            && self.line_height == key.line_height
            && self.content.len() == key.content.len()
            && self.font_family == key.font_family
            && self.spans == key.spans
            && self.boxes == key.boxes
            && self.content == key.content
            && brushes.is_none_or(|colors| self.brushes == colors)
    }
}

impl FieldLayoutEntry {
    /// Whether this entry's layout is one `want` can use: a caller that asks `parley` itself
    /// needs one layout of the whole text.
    fn serves(&self, want: Want) -> bool {
        want == Want::Chunks || self.layout.is_whole()
    }
}

/// One chunk (see `FieldLayout`) of a long text: the layout of some whole lines, with every input
/// it was shaped from, which is its key. The text is the lines alone, so the same line in another
/// place, or in the same place after an edit elsewhere, is the same chunk; the colors are
/// relative to the chunk for the same reason.
struct ChunkEntry {
    generation: u64,
    fonts: u64,
    text: String,
    font_family: String,
    font_weight: f32,
    font_size: f32,
    letter_spacing: f32,
    font_settings: FontSettings,
    line_height: Option<f32>,
    max_width: f32,
    brushes: Vec<(Range<usize>, Color)>,
    /// The styled ranges that touch the chunk, cut at its ends and relative to its start.
    spans: Vec<TextSpan>,
    /// The boxes of the chunk, at offsets relative to its start.
    boxes: Vec<FieldBox>,
    layout: Arc<parley::Layout<[u8; 4]>>,
    sigs: Arc<ChunkSigs>,
    /// The `chunk_epoch` of the last build of chunks that used it.
    used: u64,
}

/// A chunk's colors, as `chunk_layouts` distributes them: the chunk's index, the range in it.
type ChunkBrush = (usize, Range<usize>, Color);

impl ChunkEntry {
    fn matches(&self, key: &FieldKey<'_>, brushes: &[ChunkBrush], spans: &ChunkSpans<'_>) -> bool {
        self.generation == key.generation
            && self.fonts == key.fonts
            && self.max_width == key.max_width
            && self.font_size == key.font_size
            && self.font_weight == key.font_weight
            && self.letter_spacing == key.letter_spacing
            && self.line_height == key.line_height
            && self.text.len() == key.content.len()
            && self.font_settings == *key.font_settings
            && self.font_family == key.font_family
            && self.brushes.len() == brushes.len()
            && self
                .brushes
                .iter()
                .zip(brushes)
                .all(|((range, color), (_, other, other_color))| {
                    range == other && brush_of(*color) == brush_of(*other_color)
                })
            && self.spans.len() == spans.refs.len()
            && self
                .spans
                .iter()
                .zip(spans.relative())
                .all(|(mine, (other, start, end))| {
                    mine.start == start && mine.end == end && same_style(mine, other)
                })
            && self.boxes == key.boxes
            && self.text == key.content
    }
}

/// The last build of a text this one is an edit of: what `chunk_layouts` takes chunks from, once
/// it has checked that a chunk's every input is the same.
struct Previous {
    entry: Arc<FieldLayoutEntry>,
    inputs: Arc<ChunkInputs>,
    /// This text's length less that one's: how far the lines after the edit moved.
    delta: isize,
    /// How many bytes the two texts start with in common, and (not overlapping that, in either)
    /// end with in common.
    prefix: usize,
    suffix: usize,
}

/// A chunk of the last build, taken whole: its layout and row hashes, how far down the next
/// chunk starts, whether it was the last chunk, and its index there.
struct Reused {
    layout: Arc<parley::Layout<[u8; 4]>>,
    sigs: Arc<ChunkSigs>,
    height: f64,
    last: bool,
    at: usize,
}

/// The colors a build takes from the last one, as runs: `lead` colors at the start of the list
/// and `trail` at its end, whose pieces are the last build's, the chunks after the edit
/// renumbered by `moved`. Neither run is more than a color the edit did not touch.
#[derive(Default)]
struct BrushRuns {
    lead: usize,
    trail: usize,
    moved: isize,
}

/// Where a chunk starting at `start` was before the edit moved it by `delta`.
fn shifted_start(start: usize, delta: isize) -> usize {
    start.wrapping_add_signed(delta.wrapping_neg())
}

impl Previous {
    /// The chunk of that build that is `text` with these colors and styled ranges, starting at
    /// one of `candidates` (`hint` first: the chunk after the one taken last): its layout and
    /// row hashes. Everything a chunk's layout is made of is compared here (text, colors, styled
    /// ranges; the fonts and boxes were checked for the whole in `previous_build`), so what
    /// comes back is what shaping would, bit for bit.
    fn reuse(
        &self,
        hint: Option<usize>,
        candidates: &[usize],
        text: &str,
        brushes: &[ChunkBrush],
        spans: &ChunkSpans<'_>,
    ) -> Option<Reused> {
        let chunks = &self.entry.layout.0.chunks;
        let hinted = hint.filter(|&at| {
            chunks
                .get(at)
                .is_some_and(|chunk| candidates.contains(&chunk.start))
        });
        let found = |candidate: usize| {
            chunks
                .binary_search_by_key(&candidate, |chunk| chunk.start)
                .ok()
        };
        for at in hinted
            .into_iter()
            .chain(candidates.iter().filter_map(|&c| found(c)))
        {
            let candidate = chunks[at].start;
            let end = chunks
                .get(at + 1)
                .map_or(self.entry.content.len(), |next| next.start);
            if self.entry.content.get(candidate..end) != Some(text) {
                continue;
            }
            let inputs = &*self.inputs;
            let old =
                &inputs.relative[inputs.brush_at[at] as usize..inputs.brush_at[at + 1] as usize];
            if old.len() != brushes.len()
                || !old
                    .iter()
                    .zip(brushes)
                    .all(|((_, range, color), (_, other, other_color))| {
                        range == other && brush_of(*color) == brush_of(*other_color)
                    })
            {
                continue;
            }
            let old_spans = ChunkSpans {
                all: &self.entry.spans,
                clamped: &inputs.clamped,
                refs: &inputs.span_refs
                    [inputs.span_at[at] as usize..inputs.span_at[at + 1] as usize],
                start: candidate,
                end,
            };
            if old_spans.refs.len() != spans.refs.len()
                || !old_spans.relative().zip(spans.relative()).all(
                    |((old, old_start, old_end), (new, start, end))| {
                        old_start == start && old_end == end && same_style(old, new)
                    },
                )
            {
                continue;
            }
            let chunk = &chunks[at];
            return Some(Reused {
                layout: Arc::clone(&chunk.layout),
                sigs: Arc::clone(&chunk.sigs),
                height: chunk.height,
                last: at + 1 == chunks.len(),
                at,
            });
        }
        None
    }

    /// How many pieces the first `n` colors of the last build made.
    fn pieces_before(&self, n: usize) -> usize {
        if n == 0 {
            0
        } else {
            self.inputs.brush_ends[n - 1] as usize
        }
    }

    /// Which colors of this build are the last build's, untouched by the edit, so that their
    /// pieces need no cutting: `starts` are this text's chunk starts and `brushes` its colors.
    ///
    /// A color at the front is one the last build had at the same place with the same brush, ending
    /// before the shared start of the texts: its text, and every line start it crosses, are the
    /// same in both, so its pieces are the same. A color at the back is the same after the edit moved it,
    /// starting at or after the first chunk start inside the shared end, so every chunk it
    /// crosses starts there: its pieces are the same, in chunks renumbered by `moved`. That the
    /// line starts from there on are the old ones, moved, is compared here, not assumed.
    fn brush_runs(&self, brushes: &[(Range<usize>, Color)], starts: &[usize]) -> BrushRuns {
        let old = &self.entry.brushes;
        if !self.inputs.ordered || old.len() != self.inputs.brush_ends.len() {
            return BrushRuns::default();
        }
        let same = |(old_range, old_color): &(Range<usize>, Color),
                    (range, color): &(Range<usize>, Color)| {
            old_range == range && brush_of(*old_color) == brush_of(*color)
        };
        let lead = old
            .iter()
            .zip(brushes)
            .take_while(|(old, new)| same(old, new) && new.0.end < self.prefix)
            .count();
        let mut runs = BrushRuns {
            lead,
            ..BrushRuns::default()
        };
        let new_len = self.entry.content.len().wrapping_add_signed(self.delta);
        let shared_from = new_len - self.suffix;
        let first = starts.partition_point(|&start| start <= shared_from);
        let Some(&aligned) = starts.get(first) else {
            return runs;
        };
        let chunks = &self.entry.layout.0.chunks;
        let Ok(old_first) =
            chunks.binary_search_by_key(&shifted_start(aligned, self.delta), |c| c.start)
        else {
            return runs;
        };
        if starts.len() - first != chunks.len() - old_first
            || !starts[first..]
                .iter()
                .zip(&chunks[old_first..])
                .all(|(&new, old)| shifted_start(new, self.delta) == old.start)
        {
            return runs;
        }
        let old_len = self.entry.content.len();
        let limit = old.len().min(brushes.len()) - lead;
        runs.trail = old
            .iter()
            .rev()
            .zip(brushes.iter().rev())
            .take(limit)
            .take_while(|((old_range, old_color), (range, color))| {
                range.start >= aligned
                    && old_range.end <= old_len
                    && old_range.start.wrapping_add_signed(self.delta) == range.start
                    && old_range.end.wrapping_add_signed(self.delta) == range.end
                    && brush_of(*old_color) == brush_of(*color)
            })
            .count();
        runs.moved = first as isize - old_first as isize;
        runs
    }
}

/// How many bytes `a` and `b` start with in common.
fn common_prefix(a: &[u8], b: &[u8]) -> usize {
    let limit = a.len().min(b.len());
    let mut at = 0;
    while at + 4096 <= limit && a[at..at + 4096] == b[at..at + 4096] {
        at += 4096;
    }
    while at < limit && a[at] == b[at] {
        at += 1;
    }
    at
}

/// How many bytes `a` and `b` end with in common, at most `limit`.
fn common_suffix(a: &[u8], b: &[u8], limit: usize) -> usize {
    let limit = limit.min(a.len()).min(b.len());
    let (a, b) = (&a[a.len() - limit..], &b[b.len() - limit..]);
    let mut at = 0;
    while at + 4096 <= limit && a[limit - at - 4096..limit - at] == b[limit - at - 4096..limit - at]
    {
        at += 4096;
    }
    while at < limit && a[limit - at - 1] == b[limit - at - 1] {
        at += 1;
    }
    at
}

/// The styled ranges (`TextSpan`s of a text) that touch one chunk: which of them, by index, and
/// the clamped ends each has in the whole text.
struct ChunkSpans<'a> {
    all: &'a [TextSpan],
    /// Each span's ends, clamped to the text and down to character boundaries as `push_span_styles`
    /// does.
    clamped: &'a [(usize, usize)],
    /// `(chunk, index into all)` of the spans of this chunk, in the order they were given.
    refs: &'a [(usize, usize)],
    start: usize,
    end: usize,
}

impl<'a> ChunkSpans<'a> {
    /// Each with its ends cut to the chunk and relative to its start.
    fn relative(&self) -> impl Iterator<Item = (&'a TextSpan, usize, usize)> + '_ {
        self.refs.iter().map(|&(_, at)| {
            let (from, to) = self.clamped[at];
            (
                &self.all[at],
                from.max(self.start) - self.start,
                to.min(self.end) - self.start,
            )
        })
    }
}

/// Whether two spans style text alike: everything but where they are. Every field is named, so a
/// new one has to be put on a side here.
fn same_style(a: &TextSpan, b: &TextSpan) -> bool {
    let TextSpan {
        start: _,
        end: _,
        color,
        weight,
        italic,
        underline,
        underline_style,
        underline_color,
        strikethrough,
        font_size,
        font_family,
        link,
        font_settings,
    } = a;
    *color == b.color
        && *weight == b.weight
        && *italic == b.italic
        && *underline == b.underline
        && *underline_style == b.underline_style
        && *underline_color == b.underline_color
        && *strikethrough == b.strikethrough
        && *font_size == b.font_size
        && *font_family == b.font_family
        && *link == b.link
        && *font_settings == b.font_settings
}

/// A hash of what `ChunkEntry::matches` compares.
fn chunk_hash(key: &FieldKey<'_>, brushes: &[ChunkBrush], spans: &ChunkSpans<'_>) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    key.generation.hash(&mut h);
    key.fonts.hash(&mut h);
    key.content.hash(&mut h);
    key.font_family.hash(&mut h);
    key.font_weight.to_bits().hash(&mut h);
    key.font_size.to_bits().hash(&mut h);
    key.letter_spacing.to_bits().hash(&mut h);
    key.line_height.map(f32::to_bits).hash(&mut h);
    key.font_settings.hash(&mut h);
    key.max_width.to_bits().hash(&mut h);
    for b in key.boxes {
        (b.at, b.width.to_bits(), b.height.to_bits()).hash(&mut h);
    }
    for (_, range, color) in brushes {
        (range.start, range.end, brush_of(*color)).hash(&mut h);
    }
    for (span, start, end) in spans.relative() {
        (
            start,
            end,
            span.color.map(brush_of),
            span.weight.map(f32::to_bits),
            span.italic,
            span.underline,
            span.font_size.map(f32::to_bits),
            &span.font_family,
        )
            .hash(&mut h);
    }
    h.finish()
}

/// How many chunks the chunk memo holds before it lets go of the ones the last few builds did not
/// use.
const FIELD_CHUNK_MEMO: usize = 32768;

/// Whether styled ranges can be cut at line ends and shaped per line: all but a range underlined
/// in a style that is not solid, whose segments `UnderlineWalk` works out from the offsets in the
/// whole text.
fn chunkable_spans(spans: &[TextSpan]) -> bool {
    spans
        .iter()
        .all(|span| !span.underline || span.underline_style == UnderlineStyle::Solid)
}

/// The number of lines of `content` if it can be shaped as chunks of whole lines, and give what
/// shaping it whole gives: it has `FIELD_CHUNK_MIN_LINES` or more, and is left-to-right text
/// (nothing at or after the Hebrew block, whose characters may run right to left) whose only line
/// breaks are line feeds (`parley` also breaks at a carriage return and the other separators, and
/// would then break a chunk).
fn chunkable_lines(content: &str) -> Option<usize> {
    let mut lines = 0;
    for c in content.chars() {
        match c {
            '\n' => lines += 1,
            '\r' | '\x0b' | '\x0c' | '\u{85}' | '\u{2028}' | '\u{2029}' => return None,
            // An inline node's character, and what it is shaped as: neutral, not right to left.
            '\u{FFFC}' | '\u{2060}' => {}
            c if u32::from(c) >= 0x590 => return None,
            _ => {}
        }
    }
    (lines >= FIELD_CHUNK_MIN_LINES).then_some(lines)
}

/// What a `TextRenderer::field_layout` caller needs of the colors the layout carries.
enum Brushes<'a> {
    /// The layout's geometry only (a caret, a click, a range, the rows): any layout shaped from
    /// the same inputs will do. Given the colors to build with when there is none: the ones the
    /// painting will ask for, so it finds the layout this made.
    Any(&'a dyn Fn() -> Vec<(Range<usize>, Color)>),
    /// A layout to paint: its glyph runs carry exactly these colors (display offsets).
    Exactly(&'a [(Range<usize>, Color)]),
}

/// The layouts text inputs were shaped to, kept so that the interactive paths (a click, the caret,
/// the rows) and the paint of the same unchanged text share one layout instead of each shaping it.
/// Cloning it shares it: a process whose windows paint with one `TextRenderer` and measure with
/// another (the Python extension's per-thread shaper) gives both the same memo
/// (`TextRenderer::share_field_memo`). Every entry carries all of its key (see
/// `FieldLayoutEntry`), including the font set of the renderer that shaped it, so a renderer only
/// takes an entry its own fonts would have made.
///
/// It is a bounded cache of recent layouts (`FIELD_LAYOUT_MEMO` of them, `FIELD_LAYOUT_MEMO_BYTES`
/// by estimate), not the owner of what is painted: a node keeps the entry it paints from.
/// **It keeps the text:** the text of an input that was closed stays in it, in the process, until
/// newer layouts push it out (an obscured input keeps only its bullets); it is never written
/// anywhere.
#[derive(Clone, Default)]
pub struct SharedFieldMemo(Arc<Mutex<Vec<Arc<FieldLayoutEntry>>>>);

impl SharedFieldMemo {
    pub fn new() -> Self {
        Self::default()
    }

    /// The entries, most recently used first. A panic while it was held leaves a list that is
    /// still a list of whole entries, so a poisoned lock is taken as it is.
    fn lock(&self) -> MutexGuard<'_, Vec<Arc<FieldLayoutEntry>>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// What a memoized layout of `content_len` bytes, `spans` styled ranges and `brushes` colored
/// ranges is counted as (`field_layout_bytes`, and the colors' own copy).
fn field_memo_bytes(content_len: usize, spans: usize, brushes: usize) -> usize {
    field_layout_bytes(content_len, spans) + brushes * std::mem::size_of::<(Range<usize>, Color)>()
}

/// A tag of the font collection a renderer builds layouts with: which faces it was built with
/// (their static data: the same file, by address and length, is the same face in every renderer)
/// and whether it reads the system's fonts (the registered fonts are the registry's generation).
fn font_set_tag(bundled: &[Blob<u8>], system_fonts: bool) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    for blob in bundled {
        let data = blob.data();
        (data.as_ptr() as usize, data.len()).hash(&mut hasher);
    }
    system_fonts.hash(&mut hasher);
    hasher.finish()
}

/// A node's accessibility lines, with what they were made from: the layout's
/// `built` number and the placement's `x` and `y` bits.
type CachedAccessLines = ((u64, u64, u64), Vec<engine_core::AccessLine>);

/// Where a text input's caret was last painted (or would have been, in the off phase of its
/// blink), in the node's own coordinates, and which damage stamp (see
/// `TextRenderer::note_field_stamp`) the painted state carried.
struct CaretPaint {
    stamp: Option<u64>,
    rect: Rect,
}

struct CachedLayout {
    /// Which layout this is, by the renderer's running count (`shapes`).
    built: u64,
    key: LayoutCacheKey,
    layout: parley::Layout<[u8; 4]>,
}

/// M64 (§8, §11.3): `draw_terminal`'s own per-run shaping cache key --
/// the real shaping inputs only (`content`/`font_family`/`font_weight`/
/// `font_size`), the identical subset `build_field_layout` itself takes
/// (no `align`/`spans`/`default_color`: `build_field_layout` always
/// aligns `Start` and never pushes per-span brushes, and a run's own
/// foreground color/italic-shear/underline are applied at paint time,
/// not baked into shaping -- see `draw_terminal`'s own real call site).
#[derive(PartialEq)]
struct TerminalRunKey {
    content: String,
    font_family: String,
    font_weight: f32,
    font_size: f32,
}

struct CachedTerminalRun {
    key: TerminalRunKey,
    layout: parley::Layout<[u8; 4]>,
}

/// M96: everything but the content and width that shapes a text node's
/// lines -- shared by painting (`shaped_layout`) and `TextRenderer::measure`,
/// so a measurement always matches what's painted.
pub struct FontSpec<'a> {
    pub family: &'a str,
    pub weight: f32,
    pub size: f32,
    /// A multiple of `size`; `None` is the font's own line height.
    pub line_height: Option<f32>,
    pub options: &'a TextOptions,
}

/// 0.5.4 (#111): a node's family followed by every registered family, so a glyph
/// the node's family lacks (CJK in Roboto text, say) is taken from a registered
/// font that has it -- hermetic, unlike the system's fallback. With nothing
/// registered it is the one family, as before.
fn family_stack<'a>(primary: &'a str, registered: &'a [String]) -> FontFamily<'a> {
    if registered.is_empty() {
        return FontFamily::named(primary);
    }
    let names: Vec<parley::FontFamilyName<'a>> = std::iter::once(primary)
        .chain(
            registered
                .iter()
                .map(String::as_str)
                .filter(|n| *n != primary),
        )
        .map(parley::FontFamilyName::named)
        .collect();
    FontFamily::List(std::borrow::Cow::Owned(names))
}

/// 0.5.4 (#112): the underline and strikethrough a run's style asks for, as
/// rules the width of the run, in the decoration's brush (the run's own when
/// it has none), at the run font's own offset and thickness unless the style
/// gives them.
fn paint_decorations(
    scene: &mut Scene,
    glyph_run: &parley::GlyphRun<'_, [u8; 4]>,
    x: f64,
    y: f64,
    default: Color,
    mut walk: Option<&mut UnderlineWalk<'_>>,
) {
    let style = glyph_run.style();
    // 0.6.18: the underline segments by style, only when a span asks for a non-solid one.
    let segments = walk.as_mut().map(|w| w.segments(glyph_run));
    let metrics = glyph_run.run().metrics();
    let (left, width) = (
        x + f64::from(glyph_run.offset()),
        f64::from(glyph_run.advance()),
    );
    for (decoration, offset, size) in [
        (
            &style.underline,
            metrics.underline_offset,
            metrics.underline_size,
        ),
        (
            &style.strikethrough,
            metrics.strikethrough_offset,
            metrics.strikethrough_size,
        ),
    ] {
        let is_underline = std::ptr::eq(decoration, &style.underline);
        let Some(decoration) = decoration else {
            continue;
        };
        let offset = decoration.offset.unwrap_or(offset);
        let size = decoration.size.unwrap_or(size).max(1.0);
        scene.set_paint(resolve_brush(decoration.brush, default));
        let top = y + f64::from(glyph_run.baseline() - offset);
        if let Some(segments) = segments.as_ref().filter(|_| is_underline) {
            // A change of style or color restarts the pattern's phase at the segment's left.
            for seg in segments {
                if let Some(color) = seg.color {
                    scene.set_paint(color);
                }
                paint_styled_underline(
                    scene,
                    seg.style,
                    left + seg.x0,
                    left + seg.x1,
                    top,
                    f64::from(size),
                );
            }
            continue;
        }
        scene.fill_rect(&Rect::new(left, top, left + width, top + f64::from(size)));
    }
}

/// 0.6.18: a wavy, dotted, dashed or double underline, from `underline::shapes`, in the paint
/// already set.
fn paint_styled_underline(
    scene: &mut Scene,
    style: UnderlineStyle,
    left: f64,
    right: f64,
    top: f64,
    thickness: f64,
) {
    for shape in underline::shapes(style, left, right, top, thickness) {
        match shape {
            underline::Shape2::Rect(rect) => scene.fill_rect(&rect),
            underline::Shape2::Dot { cx, cy, r } => {
                scene.fill_path(&underline::dot_path(cx, cy, r));
            }
            underline::Shape2::Wave(points) => {
                let mut path = peniko::kurbo::BezPath::new();
                for (i, p) in points.into_iter().enumerate() {
                    if i == 0 {
                        path.move_to(p);
                    } else {
                        path.line_to(p);
                    }
                }
                scene.set_stroke(peniko::kurbo::Stroke::new(thickness));
                scene.stroke_path(&path);
            }
        }
    }
}

/// 0.6.18: where a layout's glyph runs are in their shaped runs, so the underline style of the
/// text under each can be found by position. parley merges ranged styles that are the same to it
/// (`underline_style` is not one of its properties), so a style index cannot say which span a
/// glyph is in; its clusters' byte offsets can. `None` unless some underlining span asks for a
/// non-solid style, so the common case walks nothing.
struct UnderlineWalk<'a> {
    spans: &'a [TextSpan],
    /// The shaped run the last glyph run was cut from, and how many of its style groups have
    /// been painted.
    run: Range<usize>,
    next: usize,
    last_offset: f32,
}

impl<'a> UnderlineWalk<'a> {
    fn new(spans: &'a [TextSpan]) -> Option<Self> {
        spans
            .iter()
            .any(|s| s.underline && s.underline_style != UnderlineStyle::Solid)
            .then_some(Self {
                spans,
                run: 0..0,
                next: 0,
                last_offset: f32::MAX,
            })
    }

    /// The decoration segments of `glyph_run`, `x` relative to its left edge. A shaped run is cut
    /// into glyph runs at each change of parley style index, in order, so the `n`th glyph run of
    /// a run is its `n`th group of clusters with one style index.
    fn segments(&mut self, glyph_run: &parley::GlyphRun<'_, [u8; 4]>) -> Vec<underline::Segment> {
        let run = glyph_run.run();
        let range = run.text_range();
        if range != self.run || glyph_run.offset() <= self.last_offset {
            self.run = range;
            self.next = 0;
        }
        self.last_offset = glyph_run.offset();
        let mut groups: Vec<Vec<(Range<usize>, f64)>> = Vec::new();
        let mut current = None;
        for cluster in run.visual_clusters() {
            let index = cluster.glyphs().next().map(|g| g.style_index());
            if let Some(index) = index
                && current != Some(index)
            {
                groups.push(Vec::new());
                current = Some(index);
            }
            if let Some(group) = groups.last_mut() {
                group.push((cluster.text_range(), f64::from(cluster.advance())));
            }
        }
        let group = groups.get(self.next).map(Vec::as_slice).unwrap_or(&[]);
        self.next += 1;
        underline::segments(group, self.spans)
    }
}

/// The brush of text that has no color of its own: shaped with this, and
/// painted in whatever color the node has at paint time, so a color change
/// never reshapes the text (0.5.4, review).
const NO_BRUSH: [u8; 4] = [0, 0, 0, 0];

/// `color` as a brush. A span that really is `(0, 0, 0, 0)` becomes the other
/// fully transparent value, so it is never mistaken for "no color".
fn brush_of(color: Color) -> [u8; 4] {
    let rgba = color.to_rgba8();
    let brush = [rgba.r, rgba.g, rgba.b, rgba.a];
    if brush == NO_BRUSH {
        [1, 1, 1, 0]
    } else {
        brush
    }
}

/// A glyph run's color: its own brush, or `default` where it has none.
fn resolve_brush(brush: [u8; 4], default: Color) -> Color {
    if brush == NO_BRUSH {
        default
    } else {
        Color::from_rgba8(brush[0], brush[1], brush[2], brush[3])
    }
}

/// `range` as a style run `parley` accepts over `content`: its ends clamped to the text and down to
/// character boundaries, `None` if nothing is left (an empty, inverted or fully collapsed range).
/// `parley` asserts `start < end` for every run, so every range that reaches it goes through here.
fn usable_range(content: &str, range: &Range<usize>) -> Option<Range<usize>> {
    let clamp = |mut offset: usize| {
        offset = offset.min(content.len());
        while !content.is_char_boundary(offset) {
            offset -= 1;
        }
        offset
    };
    let (start, end) = (clamp(range.start), clamp(range.end));
    (start < end).then_some(start..end)
}

/// The no-break space a tab is shaped as.
const NO_BREAK_SPACE: char = '\u{A0}';

/// With `tab_stops`, a tab in the shown text is one of these until it is shaped, so that it is told
/// from a no-break space of the text: as long in UTF-8 as what it is shaped as (the space, or with
/// `show_whitespace` the arrow), so no offset moves. A text's own such character is shown as
/// another of the same length (`Columns::show`).
const TAB_MARK: char = '\u{89}';
const ARROW_MARK: char = '\u{FDD0}';

fn has_tab_marks(content: &str) -> bool {
    content.contains([TAB_MARK, ARROW_MARK])
}

/// `content` as it is shaped, and where its tabs are (byte offsets, the same in both).
fn unmark_tabs(content: &str) -> (String, Vec<usize>) {
    let mut at = Vec::new();
    let shown = content
        .char_indices()
        .map(|(offset, c)| match c {
            TAB_MARK => {
                at.push(offset);
                NO_BREAK_SPACE
            }
            ARROW_MARK => {
                at.push(offset);
                whitespace_glyph('\t')
            }
            c => c,
        })
        .collect();
    (shown, at)
}

/// Where a tab starting at `x` ends: the first stop at least half a space further on, and past the
/// last stop the next multiple of `width` spaces from the line's start that is.
fn next_tab_stop(x: f32, space: f32, tabs: &TabStops) -> f32 {
    let least = x + 0.5 * space;
    if let Some(&stop) = tabs.stops.iter().find(|&&stop| stop >= least) {
        return stop;
    }
    let step = tabs.width as f32 * space;
    if step > 0.0 {
        (least / step).ceil() * step
    } else {
        x + space.max(0.0)
    }
}

/// The `letter_spacing` of each tab of `tabs_at`, from `natural`: the text shaped with the node's
/// spacing on the tabs and not broken into lines, so that a line is a logical one. Positions add up
/// in the order of the text, from the start of the line (the right in a right-to-left one, where a
/// line of one direction is drawn in that order).
fn tab_spacing(
    natural: &parley::Layout<[u8; 4]>,
    tabs_at: &[usize],
    tabs: &TabStops,
    space: f32,
    letter_spacing: f32,
    boxes: &[FieldBox],
) -> Vec<(usize, f32)> {
    let mut spacing = Vec::with_capacity(tabs_at.len());
    for i in 0..natural.len() {
        let Some(line) = natural.get(i) else {
            continue;
        };
        // (offset, whether it is text, advance): an inline box comes before its character.
        let mut pieces: Vec<(usize, bool, f32)> = Vec::new();
        for run in line.runs() {
            pieces.extend(
                run.clusters()
                    .map(|cluster| (cluster.text_range().start, true, cluster.advance())),
            );
        }
        let range = line.text_range();
        pieces.extend(
            boxes
                .iter()
                .filter(|b| range.contains(&b.at))
                .map(|b| (b.at, false, b.width)),
        );
        pieces.sort_by_key(|&(at, text, _)| (at, text));
        let mut x = 0.0;
        for (at, text, advance) in pieces {
            if text && tabs_at.binary_search(&at).is_ok() {
                let stop = next_tab_stop(x, space, tabs);
                spacing.push((at, stop - x - advance + letter_spacing));
                x = stop;
            } else {
                x += advance;
            }
        }
    }
    spacing
}

/// Pushes each tab's spacing over its one character, over the node's and the spans'.
fn push_tab_spacing(
    builder: &mut parley::RangedBuilder<'_, [u8; 4]>,
    content: &str,
    spacing: &[(usize, f32)],
) {
    for &(at, width) in spacing {
        if let Some(c) = content.get(at..).and_then(|rest| rest.chars().next()) {
            builder.push(StyleProperty::LetterSpacing(width), at..at + c.len_utf8());
        }
    }
}

/// The advance of one space in `font`, its `letter_spacing` included.
fn space_advance(
    font_cx: &mut FontContext,
    layout_cx: &mut LayoutContext<[u8; 4]>,
    font: &FontSpec<'_>,
) -> f32 {
    let options = TextOptions {
        spans: Vec::new(),
        ..font.options.clone()
    };
    let font = FontSpec {
        options: &options,
        ..*font
    };
    let mut space = shape_runs(font_cx, layout_cx, "\u{A0}", &font, &[], &[]);
    space.break_all_lines(None);
    space.full_width()
}

/// Shapes `content` with every style pushed, before line breaking. With `tab_stops` it is shaped
/// twice: once to find where each tab starts, then with the spacing that takes it to its stop.
fn shape_text(
    font_cx: &mut FontContext,
    layout_cx: &mut LayoutContext<[u8; 4]>,
    content: &str,
    font: &FontSpec<'_>,
    spans: &[(Range<usize>, Color)],
) -> parley::Layout<[u8; 4]> {
    let tabs = font.options.font_settings.tabs.as_ref();
    let Some(tabs) = tabs.filter(|_| has_tab_marks(content)) else {
        return shape_runs(font_cx, layout_cx, content, font, spans, &[]);
    };
    let (content, tabs_at) = unmark_tabs(content);
    let space = space_advance(font_cx, layout_cx, font);
    let mut natural = shape_runs(font_cx, layout_cx, &content, font, spans, &[]);
    natural.break_all_lines(None);
    let spacing = tab_spacing(
        &natural,
        &tabs_at,
        tabs,
        space,
        font.options.letter_spacing,
        &[],
    );
    shape_runs(font_cx, layout_cx, &content, font, spans, &spacing)
}

/// `shape_text`'s one pass.
fn shape_runs(
    font_cx: &mut FontContext,
    layout_cx: &mut LayoutContext<[u8; 4]>,
    content: &str,
    font: &FontSpec<'_>,
    spans: &[(Range<usize>, Color)],
    tabs: &[(usize, f32)],
) -> parley::Layout<[u8; 4]> {
    let mut builder = layout_cx.ranged_builder(font_cx, content, 1.0, true);
    let fallback = fonts::fallback_families();
    builder.push_default(StyleProperty::FontFamily(family_stack(
        font.family,
        &fallback,
    )));
    builder.push_default(StyleProperty::FontWeight(FontWeight::new(font.weight)));
    builder.push_default(StyleProperty::FontSize(font.size));
    // M62 Phase 1 (§7.1, §16.3): `None` pushes nothing, keeping `parley`'s
    // own default, so an un-set line height lays out exactly as before.
    if let Some(ratio) = font.line_height {
        builder.push_default(StyleProperty::LineHeight(
            parley::LineHeight::FontSizeRelative(ratio),
        ));
    }
    if font.options.italic {
        builder.push_default(StyleProperty::FontStyle(FontStyle::Italic));
    }
    if font.options.letter_spacing != 0.0 {
        builder.push_default(StyleProperty::LetterSpacing(font.options.letter_spacing));
    }
    push_default_font_settings(&mut builder, &font.options.font_settings);
    // M31 Phase 4 (§5, §8): a default brush over the whole content, then a
    // per-range override for each syntax span -- every glyph needs a real
    // brush, since painting reads each glyph's own back.
    builder.push_default(StyleProperty::Brush(NO_BRUSH));
    for (range, color) in spans {
        // The app's ranges are not trusted: one a fold or the whitespace marks collapsed to nothing
        // (a span inside a folded body maps to one offset), an empty one, or one past the text or
        // inside a character would make parley assert and take the whole process down.
        let Some(range) = usable_range(content, range) else {
            continue;
        };
        builder.push(StyleProperty::Brush(brush_of(*color)), range);
    }
    // 0.5.4 (#112): a text node's own spans, over the node's style.
    push_span_styles(&mut builder, content, &font.options.spans, &fallback);
    push_tab_spacing(&mut builder, content, tabs);
    builder.build(content)
}

/// `settings`' features as `parley` takes them; empty (and unallocated) for none.
fn parley_features(settings: &FontSettings) -> Vec<parley::FontFeature> {
    settings
        .features
        .iter()
        .map(|(tag, value)| {
            parley::FontFeature::new(parley::setting::Tag::from_bytes(*tag), *value)
        })
        .collect()
}

/// `settings`' variation-axis values as `parley` takes them; empty (and unallocated) for none.
fn parley_variations(settings: &FontSettings) -> Vec<parley::FontVariation> {
    settings
        .variations
        .iter()
        .map(|(tag, value)| {
            parley::FontVariation::new(parley::setting::Tag::from_bytes(*tag), *value)
        })
        .collect()
}

/// Pushes `settings` as the builder's defaults. Pushes nothing for a kind with no settings, so
/// the default path shapes, and allocates, exactly as before the settings existed.
fn push_default_font_settings(
    builder: &mut parley::RangedBuilder<'_, [u8; 4]>,
    settings: &FontSettings,
) {
    if !settings.features.is_empty() {
        builder.push_default(StyleProperty::FontFeatures(parley::FontFeatures::List(
            Cow::Owned(parley_features(settings)),
        )));
    }
    if !settings.variations.is_empty() {
        builder.push_default(StyleProperty::FontVariations(parley::FontVariations::List(
            Cow::Owned(parley_variations(settings)),
        )));
    }
}

/// Pushes `settings` over `range`: each kind it has replaces the builder's whole list of that
/// kind there, and a kind it lacks leaves the node's.
fn push_range_font_settings(
    builder: &mut parley::RangedBuilder<'_, [u8; 4]>,
    settings: &FontSettings,
    range: Range<usize>,
) {
    if !settings.features.is_empty() {
        builder.push(
            StyleProperty::FontFeatures(parley::FontFeatures::List(Cow::Owned(parley_features(
                settings,
            )))),
            range.clone(),
        );
    }
    if !settings.variations.is_empty() {
        builder.push(
            StyleProperty::FontVariations(parley::FontVariations::List(Cow::Owned(
                parley_variations(settings),
            ))),
            range,
        );
    }
}

/// 0.5.4 (#112): pushes each of `spans`' styles over its range of `content` (offsets clamped to
/// the text and to character boundaries), after whatever the builder already has, so a later
/// span wins where they overlap. 0.6.17: shared by `shape_text` and the layouts a text input is
/// measured by (`build_field_layout`), so a bold or italic range is as wide in both.
fn push_span_styles(
    builder: &mut parley::RangedBuilder<'_, [u8; 4]>,
    content: &str,
    spans: &[TextSpan],
    fallback: &[String],
) {
    let len = content.len();
    let clamp = |mut offset: usize| {
        offset = offset.min(len);
        while !content.is_char_boundary(offset) {
            offset -= 1;
        }
        offset
    };
    for span in spans {
        let range = clamp(span.start)..clamp(span.end);
        if range.is_empty() {
            continue;
        }
        if let Some(color) = span.color {
            builder.push(StyleProperty::Brush(brush_of(color)), range.clone());
        }
        if let Some(weight) = span.weight {
            builder.push(
                StyleProperty::FontWeight(FontWeight::new(weight)),
                range.clone(),
            );
        }
        if let Some(italic) = span.italic {
            let style = if italic {
                FontStyle::Italic
            } else {
                FontStyle::Normal
            };
            builder.push(StyleProperty::FontStyle(style), range.clone());
        }
        if let Some(size) = span.font_size {
            builder.push(StyleProperty::FontSize(size), range.clone());
        }
        if let Some(family) = &span.font_family {
            builder.push(
                StyleProperty::FontFamily(family_stack(family, fallback)),
                range.clone(),
            );
        }
        push_range_font_settings(builder, &span.font_settings, range.clone());
        if span.underline {
            builder.push(StyleProperty::Underline(true), range.clone());
            // 0.6.18: reset by a later underlined span with no color of its own.
            builder.push(
                StyleProperty::UnderlineBrush(span.underline_color.map(brush_of)),
                range.clone(),
            );
        }
        if span.strikethrough {
            builder.push(StyleProperty::Strikethrough(true), range);
        }
    }
}

/// Breaks `layout` into lines -- within `max_width` when wrapping, one per
/// paragraph otherwise -- and aligns them.
fn break_and_align(
    layout: &mut parley::Layout<[u8; 4]>,
    font: &FontSpec<'_>,
    max_width: f32,
    align: TextAlign,
) {
    layout.break_all_lines(font.options.wrap.then_some(max_width));
    let alignment = match align {
        TextAlign::Start => Alignment::Start,
        TextAlign::Center => Alignment::Center,
        TextAlign::End => Alignment::End,
    };
    layout.align(alignment, AlignmentOptions::default());
}

/// The paragraph direction of a text node of `direction` holding `text`, as its `text_direction`
/// chooses it: the first strong character (else the node's direction), the node's direction, or
/// a fixed one.
fn paragraph_direction(
    base: engine_core::TextDirection,
    direction: engine_core::Direction,
    text: &str,
) -> engine_core::Direction {
    base.paragraph(direction, engine_core::first_strong_direction(text))
}

/// The direction `parley` lays `text` out in: that of its first strong character, else left to
/// right. It takes a paragraph's direction from there and has no setting for it.
fn shaped_direction(text: &str) -> engine_core::Direction {
    engine_core::first_strong_direction(text).unwrap_or(engine_core::Direction::LeftToRight)
}

/// The alignment a text node shapes with: what it set, but with `Start` and `End` swapped when the
/// node's paragraph direction (`text_direction`) is not the one `parley` laid the text out in
/// (`Start` is the shaped paragraph's own side). `Center` never moves. The result is what the
/// layout cache and the shaping take, so a change of `direction` or `text_direction` reshapes.
fn effective_align(state: &engine_core::TextState) -> TextAlign {
    let wanted = paragraph_direction(
        state.options.base_direction,
        state.options.direction,
        &state.content,
    );
    if wanted == shaped_direction(&state.content) {
        return state.align;
    }
    match state.align {
        TextAlign::Start => TextAlign::End,
        TextAlign::End => TextAlign::Start,
        TextAlign::Center => TextAlign::Center,
    }
}

/// `aligned`, for a text input, which also moves the text to the right edge of its box when its
/// paragraph is right to left and it would otherwise sit at the left. The paragraph direction is
/// the input's `text_direction`: by default the first strong character of what it holds or is
/// composing, else the node's `direction`. `parley` lays a line out against the width the layout was broken at: a wrapping
/// input breaks at the box width, so a right-to-left line is already flush right, unless it has
/// no strong character (`parley` then lays it out left to right); an input that does not wrap is
/// laid out whole and a line is aligned to the widest one, so its text, strong or not, starts at
/// the left edge of the box. In those two cases the text is `layout_width` wide and the block is
/// moved by the room left in the box: a text that fills the box (one that scrolls) is not moved.
/// Room is kept for the caret bar, so an empty input's caret is drawn at the edge, not past it.
/// Paint, caret, selection, hit tests and the IME area all take their placement from here, so
/// they agree.
fn aligned_field(
    at: TextPlacement,
    state: &TextFieldState,
    layout_width: f32,
    layout_height: f32,
) -> TextPlacement {
    let mut at = aligned(at, state.effective_vertical_align(), layout_height);
    let composing = state.preedit.as_deref().unwrap_or("");
    let strong = engine_core::first_strong_direction(&state.content)
        .or_else(|| engine_core::first_strong_direction(composing));
    let paragraph_rtl = state
        .base_direction
        .paragraph(state.bar.direction, strong)
        .is_rtl();
    let laid_out_rtl = strong.is_some_and(|d| d.is_rtl());
    if paragraph_rtl && (!laid_out_rtl || !state.wraps()) {
        let room = at.max_width - layout_width - state.caret_width.max(0.0);
        at.x += f64::from(room.max(0.0));
    }
    at
}

/// Perf (R1a): one shaped row of a text input as the damage tracker compares it: where it is (in
/// the node's coordinates) and a hash of every glyph it paints (font, size, glyph, place, color).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct RowSig {
    pub top: f64,
    pub bottom: f64,
    pub hash: u64,
}

/// A text input's rows as the damage tracker reads them: where each is below the top of the
/// input's text (`RelRow`s, shared by the layout) and how far down the text is placed (`dy`),
/// added as a row is read. A row's top is `dy` plus its own, as `draw_field` places it.
#[derive(Clone)]
pub(crate) struct RowSigs {
    rows: Arc<Vec<RelRow>>,
    dy: f64,
}

impl RowSigs {
    fn sig(&self, row: &RelRow) -> RowSig {
        RowSig {
            top: self.dy + f64::from(row.top),
            bottom: self.dy + f64::from(row.bottom),
            hash: row.hash,
        }
    }

    pub(crate) fn len(&self) -> usize {
        self.rows.len()
    }

    #[cfg(test)]
    pub(crate) fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    pub(crate) fn get(&self, index: usize) -> Option<RowSig> {
        self.rows.get(index).map(|row| self.sig(row))
    }

    /// Row `index`, which must be one of `len`.
    pub(crate) fn row(&self, index: usize) -> RowSig {
        self.sig(&self.rows[index])
    }

    pub(crate) fn iter(&self) -> impl Iterator<Item = RowSig> + '_ {
        self.rows.iter().map(|row| self.sig(row))
    }

    /// For a test that has rows made by hand.
    #[cfg(test)]
    pub(crate) fn from_sigs(sigs: Vec<RowSig>) -> Self {
        Self {
            rows: Arc::new(
                sigs.iter()
                    .map(|sig| RelRow {
                        top: sig.top as f32,
                        bottom: sig.bottom as f32,
                        hash: sig.hash,
                    })
                    .collect(),
            ),
            dy: 0.0,
        }
    }
}

impl PartialEq for RowSigs {
    /// The same rows, row by row, as the sigs they give. The same rows at the same place are
    /// equal without a look.
    fn eq(&self, other: &Self) -> bool {
        (Arc::ptr_eq(&self.rows, &other.rows) && self.dy.to_bits() == other.dy.to_bits())
            || (self.len() == other.len() && self.iter().zip(other.iter()).all(|(a, b)| a == b))
    }
}

/// `layout`'s rows, each with the hash of what it paints and where it is in the layout: what
/// `RowSigs` is made of. A glyph's place is relative to the layout, so a row that only moved down
/// the text through an edit above it, with every row between unchanged, has the same signature
/// only when it is at the same height too.
fn row_rels(layout: Laid<'_>, state: &TextFieldState) -> Vec<RelRow> {
    count_row_build(0);
    let mut out = Vec::with_capacity(layout.len());
    // The inline boxes of the rows above, so each box's node is known.
    let mut boxes_above = 0;
    // Which image is in an inline box comes from the node: with none, a chunk's rows are all
    // the layout's, and are kept for the next text it is a chunk of.
    let keep = state.inline_nodes().is_empty();
    for chunk in layout.chunks() {
        // What each row of the chunk's own layout paints, taken once per layout (the chunks of a
        // text most of which an edit did not touch are the same layouts as before it).
        let computed;
        let local: &[u64] = match chunk.sigs {
            Some(kept) => kept.local.get_or_init(|| local_sigs(chunk.layout)),
            None => {
                computed = local_sigs(chunk.layout);
                &computed
            }
        };
        if let (true, Some(kept)) = (keep, chunk.sigs) {
            let (y, rows) = (chunk.y.to_bits(), chunk.rows);
            let placed = kept.placed.get_or_init(|| {
                count_row_build(1);
                PlacedRows {
                    y,
                    rows,
                    sigs: chunk
                        .rows()
                        .map(|row| {
                            let mut hash = local[row.index - chunk.row0];
                            mix_sig(&mut hash, u64::from(row.offset.to_bits()));
                            RelRow {
                                top: row.top(),
                                bottom: row.bottom(),
                                hash,
                            }
                        })
                        .collect(),
                }
            });
            if placed.y == y && placed.rows == rows {
                out.extend_from_slice(&placed.sigs);
                continue;
            }
        }
        for row in chunk.rows() {
            let mut hash = local[row.index - chunk.row0];
            mix_sig(&mut hash, u64::from(row.offset.to_bits()));
            // `local_sigs` has where each box is; which image is in it comes from the node.
            if !state.inline_nodes().is_empty() {
                for item in row.line.items() {
                    if let PositionedLayoutItem::InlineBox(_) = item {
                        if let Some(node) = state.inline_nodes().get(boxes_above) {
                            mix_sig(&mut hash, node.image.data.id());
                        }
                        boxes_above += 1;
                    }
                }
            }
            out.push(RelRow {
                top: row.top(),
                bottom: row.bottom(),
                hash,
            });
        }
    }
    out
}

/// `layout`'s rows as `RowSig`s, placed by `at` as `draw_field` places them (what `RowSigs` gives,
/// as a list, for the tests).
#[cfg(test)]
fn row_sigs(layout: Laid<'_>, state: &TextFieldState, at: TextPlacement) -> Vec<RowSig> {
    let at = aligned_field(at, state, layout.width(), layout.height());
    row_rels(layout, state)
        .iter()
        .map(|row| RowSig {
            top: at.y + f64::from(row.top),
            bottom: at.y + f64::from(row.bottom),
            hash: row.hash,
        })
        .collect()
}

fn mix_sig(hash: &mut u64, value: u64) {
    *hash = (*hash ^ value)
        .wrapping_mul(0x0100_0000_01b3)
        .rotate_left(23);
}

/// A hash of every glyph (font, size, glyph, place in the layout, color) of each row of `layout`,
/// before the row is placed in a text: `row_sigs` mixes in how far down the row is moved.
fn local_sigs(layout: &parley::Layout<[u8; 4]>) -> Vec<u64> {
    count_row_build(2);
    let styles = layout.styles();
    layout
        .lines()
        .map(|line| {
            let mut hash = 0xcbf2_9ce4_8422_2325_u64;
            for item in line.items() {
                let run = match item {
                    PositionedLayoutItem::GlyphRun(run) => run,
                    PositionedLayoutItem::InlineBox(placed) => {
                        // Where the box is and how big: a box that moves repaints its row.
                        mix_sig(&mut hash, placed.id);
                        for value in [placed.x, placed.y, placed.width, placed.height] {
                            mix_sig(&mut hash, u64::from(value.to_bits()));
                        }
                        continue;
                    }
                };
                let font = run.run().font();
                mix_sig(&mut hash, font.data.id());
                mix_sig(&mut hash, u64::from(font.index));
                mix_sig(&mut hash, u64::from(run.run().font_size().to_bits()));
                mix_sig(&mut hash, u64::from(run.run().synthesis().skew().is_some()));
                // A range's variation axes change the outlines, not the glyph ids, and its
                // underline and strikethrough (what `paint_decorations` draws from the run) are
                // no glyph at all: both are part of what the row paints.
                for &coord in run.run().normalized_coords() {
                    mix_sig(&mut hash, u64::from(coord as u16));
                }
                mix_sig(&mut hash, u64::from(run.offset().to_bits()));
                mix_sig(&mut hash, u64::from(run.advance().to_bits()));
                let style = run.style();
                for decoration in [&style.underline, &style.strikethrough] {
                    match decoration {
                        None => mix_sig(&mut hash, 0),
                        Some(decoration) => {
                            mix_sig(&mut hash, 1);
                            mix_sig(&mut hash, u64::from(u32::from_le_bytes(decoration.brush)));
                            mix_sig(
                                &mut hash,
                                decoration.offset.map_or(0, |v| 1 + u64::from(v.to_bits())),
                            );
                            mix_sig(
                                &mut hash,
                                decoration.size.map_or(0, |v| 1 + u64::from(v.to_bits())),
                            );
                        }
                    }
                }
                for glyph in run.positioned_glyphs() {
                    mix_sig(&mut hash, u64::from(glyph.id));
                    mix_sig(&mut hash, u64::from(glyph.x.to_bits()));
                    mix_sig(&mut hash, u64::from(glyph.y.to_bits()));
                    mix_sig(
                        &mut hash,
                        u64::from(u32::from_le_bytes(styles[glyph.style_index as usize].brush)),
                    );
                }
            }
            hash
        })
        .collect()
}

/// The accessibility lines of the first `shown` lines of `layout`, shaped from `content` (the text
/// the layout was built from), placed by `at`: each line's box, where each character sits and the
/// stretches that run right to left. Byte offsets are in `content`.
fn shaped_access_lines(
    layout: &parley::Layout<[u8; 4]>,
    content: &str,
    shown: usize,
    at: &TextPlacement,
    offsets: &[f32],
    base: usize,
) -> Vec<engine_core::AccessLine> {
    let mut out = Vec::new();
    for (index, line) in layout.lines().take(shown).enumerate() {
        // R5d: a chunk's own layout puts a row a few pixels off where the whole has it, and its
        // bytes are `base` into the text.
        let down = f64::from(offsets.get(index).copied().unwrap_or(0.0));
        let range = line.text_range();
        let (start, end) = (range.start.min(content.len()), range.end.min(content.len()));
        if start >= end || !content.is_char_boundary(start) || !content.is_char_boundary(end) {
            continue;
        }
        let metrics = line.metrics();
        // (byte offset, left edge, advance) per character, from the clusters.
        let mut placed: Vec<(usize, f32, f32)> = Vec::new();
        // The right-to-left runs of the line, as the line shows them (left to right); cut
        // into text order and joined below.
        let mut rtl_runs: Vec<Range<usize>> = Vec::new();
        for item in line.items() {
            let PositionedLayoutItem::GlyphRun(glyph_run) = item else {
                continue;
            };
            let mut x = glyph_run.offset();
            let rtl = glyph_run.run().is_rtl();
            if rtl {
                let range = glyph_run.run().text_range();
                let (a, b) = (range.start.max(start), range.end.min(end));
                if a < b {
                    rtl_runs.push(a..b);
                }
            }
            for cluster in glyph_run.run().visual_clusters() {
                let cluster_range = cluster.text_range();
                if cluster_range.start < start || cluster_range.end > end {
                    continue;
                }
                let advance = cluster.advance();
                let chars: Vec<usize> = content[cluster_range.clone()]
                    .char_indices()
                    .map(|(i, _)| cluster_range.start + i)
                    .collect();
                let each = advance / chars.len().max(1) as f32;
                let count = chars.len();
                for (k, byte) in chars.into_iter().enumerate() {
                    // The characters of a right-to-left cluster follow each other leftward.
                    let slot = if rtl { count - 1 - k } else { k };
                    placed.push((byte, x + each * slot as f32, each));
                }
                x += advance;
            }
        }
        placed.sort_by_key(|p| p.0);
        rtl_runs.sort_by_key(|r| r.start);
        let mut joined: Vec<Range<usize>> = Vec::with_capacity(rtl_runs.len());
        for run in rtl_runs {
            match joined.last_mut() {
                Some(last) if last.end >= run.start => last.end = last.end.max(run.end),
                _ => joined.push(run),
            }
        }
        let rtl_runs = joined;
        // One entry per character of the line; a character no cluster
        // placed (a trailing newline) sits at the line's end, no wide.
        let line_end = metrics.offset + metrics.advance;
        let chars: Vec<(f32, f32)> = content[start..end]
            .char_indices()
            .map(|(i, _)| {
                placed
                    .binary_search_by_key(&(start + i), |p| p.0)
                    .map_or((line_end, 0.0), |at| (placed[at].1, placed[at].2))
            })
            .collect();
        out.push(engine_core::AccessLine {
            start: start + base,
            end: end + base,
            x0: at.x,
            y0: at.y + down + f64::from(metrics.block_min_coord),
            x1: at.x + f64::from(line_end),
            y1: at.y + down + f64::from(metrics.block_max_coord),
            chars,
            rtl: rtl_runs
                .into_iter()
                .map(|run| run.start + base..run.end + base)
                .collect(),
        });
    }
    out
}

/// The most shaped rows of a text input that are exposed to a screen reader by character; a longer
/// one is exposed by its value alone.
pub const FIELD_ACCESS_LINE_CAP: usize = 5000;

/// How many phases `TextRenderer::phase_bytes` tells apart.
pub const PHASE_SLOTS: usize = 16;

/// The names of the phases `TextRenderer::phase_bytes` counts, in its order (nested ones are
/// inside the ones before them).
pub const PHASE_NAMES: [&str; PHASE_SLOTS] = [
    "layout",
    "hashes",
    "follow",
    "chunk_layouts",
    "chunk_brushes",
    "chunk_brush_sort",
    "chunk_spans",
    "chunk_loop",
    "chunk_shaping",
    "entry_build",
    "brushes_closure",
    "geometry_inputs",
    "chunk_hash",
    "chunk_match",
    "hashes_place",
    "hashes_rows",
];

/// How many counts `TextRenderer::phase_counts` keeps.
pub const PHASE_COUNT_SLOTS: usize = 5;

/// The names of the counts of `TextRenderer::phase_counts`: the chunk memo's entries compared
/// (`ChunkEntry::matches`), and the `partition_point` searches that cut the colors and the styled
/// ranges by chunk.
pub const PHASE_COUNT_NAMES: [&str; PHASE_COUNT_SLOTS] = [
    "chunk_matches",
    "partition_points",
    "row_rels_built",
    "row_placed_built",
    "row_local_built",
];

thread_local! {
    /// How many times, on this thread, a layout's rows were taken (`row_rels`), a chunk's rows
    /// for a place were taken, and a layout's row hashes were taken (`local_sigs`): the last
    /// three of `PHASE_COUNT_NAMES`, for the bench.
    static ROW_BUILDS: [std::cell::Cell<u64>; 3] = const { [const { std::cell::Cell::new(0) }; 3] };
}

fn count_row_build(which: usize) {
    ROW_BUILDS.with(|builds| builds[which].set(builds[which].get() + 1));
}

/// What `TextRenderer::set_alloc_probe` is given: the calling thread's allocations so far, (calls, bytes).
type AllocProbe = fn() -> (u64, u64);

/// A reading of the allocation probe and the clock (`TextRenderer::mark`).
#[derive(Clone, Copy, Default)]
pub(crate) struct Mark {
    calls: u64,
    bytes: u64,
    at: Option<std::time::Instant>,
}

/// Lines made over the shaped text (`display`) as lines over the text the user edits (`content`):
/// `to_display` maps a byte offset of `content` to one of `display`. A character of `content`
/// is on the line its display offset is on; it takes the left edge of the first character it
/// shows and the width of all it shows (a tab, a whitespace marker), and none if a fold hides it
/// (then it sits where the fold's marker is). Lines with no character of `content` are dropped.
fn remap_access_lines(
    shaped: Vec<engine_core::AccessLine>,
    display: &str,
    content: &str,
    to_display: &dyn Fn(usize) -> usize,
) -> Vec<engine_core::AccessLine> {
    // Each character of `content` as (its byte, where it starts in `display`, where it ends).
    let chars: Vec<(usize, usize, usize)> = {
        let mut out: Vec<(usize, usize, usize)> = content
            .char_indices()
            .map(|(i, c)| {
                (
                    i,
                    to_display(i).min(display.len()),
                    to_display(i + c.len_utf8()),
                )
            })
            .collect();
        for entry in &mut out {
            entry.2 = entry.2.min(display.len()).max(entry.1);
        }
        out
    };
    let mut out = Vec::with_capacity(shaped.len());
    let mut next = 0usize;
    for line in shaped {
        // The first character of `content` that shows at or after this line's start and starts
        // before its end.
        let first = next;
        let mut last = first;
        while last < chars.len() && chars[last].1 < line.end {
            last += 1;
        }
        next = last;
        if first >= last {
            continue;
        }
        // The line's display characters: their byte offsets, to find a character by its offset.
        let offsets: Vec<usize> = display[line.start..line.end]
            .char_indices()
            .map(|(i, _)| line.start + i)
            .collect();
        let width_of = |from: usize, to: usize| -> (f32, f32) {
            let a = offsets.partition_point(|&o| o < from);
            let b = offsets.partition_point(|&o| o < to).max(a);
            let slots = &line.chars[a.min(line.chars.len())..b.min(line.chars.len())];
            match slots.first() {
                Some(first) => {
                    let left = slots.iter().map(|c| c.0).fold(first.0, f32::min);
                    let right = slots
                        .iter()
                        .map(|c| c.0 + c.1)
                        .fold(first.0 + first.1, f32::max);
                    (left, right - left)
                }
                // Nothing shown for it: it is where the next shown character is.
                None => (
                    line.chars
                        .get(a)
                        .or(line.chars.last())
                        .map_or(0.0, |c| if a < line.chars.len() { c.0 } else { c.0 + c.1 }),
                    0.0,
                ),
            }
        };
        let placed: Vec<(f32, f32)> = chars[first..last]
            .iter()
            .map(|&(_, from, to)| width_of(from, to))
            .collect();
        let (start, end) = (
            chars[first].0,
            chars[last - 1].0
                + content[chars[last - 1].0..]
                    .chars()
                    .next()
                    .map_or(0, char::len_utf8),
        );
        // A right-to-left stretch of the display is the characters of `content` that show in it.
        let mut rtl: Vec<Range<usize>> = Vec::new();
        for range in &line.rtl {
            let inside: Vec<&(usize, usize, usize)> = chars[first..last]
                .iter()
                .filter(|c| c.1 >= range.start && c.1 < range.end)
                .collect();
            if let (Some(a), Some(b)) = (inside.first(), inside.last()) {
                let b_end = b.0 + content[b.0..].chars().next().map_or(0, char::len_utf8);
                rtl.push(a.0..b_end);
            }
        }
        out.push(engine_core::AccessLine {
            start,
            end,
            chars: placed,
            rtl,
            ..line
        });
    }
    out
}

/// How many of `layout`'s lines are shown.
pub(crate) fn visible_lines(layout: &parley::Layout<[u8; 4]>, options: &TextOptions) -> usize {
    layout.len().min(options.max_lines.unwrap_or(usize::MAX))
}

/// A line's width without its trailing whitespace -- what it shows.
fn inked_width(metrics: &parley::LineMetrics) -> f32 {
    metrics.advance - metrics.trailing_whitespace
}

/// The height of `layout`'s shown lines.
fn visible_height(layout: &parley::Layout<[u8; 4]>, options: &TextOptions) -> f32 {
    match visible_lines(layout, options).checked_sub(1) {
        Some(last) => layout
            .get(last)
            .map_or(0.0, |line| line.metrics().block_max_coord),
        None => 0.0,
    }
}

/// What `TextRenderer::shape_measure` found: the size, and from which width on it is the same.
struct Measured {
    size: (f32, f32),
    /// `Some(n)`: the size is this one at every width from `n` up (`fitting_advance`).
    fits_from: Option<f32>,
}

/// The width from which `layout`, broken at `width`, is the layout every wider width gives too,
/// so the size measured from it is the same at all of them: `Some(n)` when no line was broken
/// for the width (each ends at a newline or at the end of the text), no line is wider than
/// `width`, and no cluster has a negative advance. `n` is the widest line's advance, its
/// trailing whitespace included.
///
/// Why `n` and up is exact: `parley` breaks a line when appending the next cluster takes it past
/// the width (`next_x > max_advance`), and a line's `advance` is the sum it ends with. With
/// no negative advance the sum only grows along a line, so every partial sum is at most the
/// line's advance, at most `n`: at `n` or more no cluster overflows, there is no break but the
/// newlines (which the width does not decide), and the same decisions are taken at every such
/// width. The layout under `width` is one of them, because none of its lines broke, and no line
/// is wider than `width`: nothing in it overflowed (an overflowing word with no break
/// opportunity before it is appended and widens its line past `width`, which this checks). Shaping
/// does not depend on the width; alignment only moves lines. A line's height, and so the
/// measured height, depends on the lines and their order only.
fn fitting_advance(layout: &parley::Layout<[u8; 4]>, width: f32) -> Option<f32> {
    let mut widest = 0.0_f32;
    for i in 0..layout.len() {
        let line = layout.get(i)?;
        if matches!(
            line.break_reason(),
            parley::BreakReason::Regular | parley::BreakReason::Emergency
        ) {
            return None;
        }
        let advance = line.metrics().advance;
        // Also false for NaN.
        if !(0.0..=width).contains(&advance) {
            return None;
        }
        // A NaN advance is not a good one either.
        let negative = |advance: f32| advance.is_nan() || advance < 0.0;
        if line
            .runs()
            .any(|run| run.clusters().any(|cluster| negative(cluster.advance())))
        {
            return None;
        }
        widest = widest.max(advance);
    }
    Some(widest)
}

/// M96: `content` laid out for a text node: styled, broken into lines, and
/// -- with `ellipsis` -- each shown line that's cut (the last one past
/// `max_lines`, or any wider than `max_width` when not wrapping) shortened
/// to what fits beside "…". The cut text is laid out again, joined at the
/// same breaks, so earlier lines stay exactly as they were.
#[allow(clippy::too_many_arguments)]
fn build_text_layout(
    font_cx: &mut FontContext,
    layout_cx: &mut LayoutContext<[u8; 4]>,
    content: &str,
    font: &FontSpec<'_>,
    max_width: f32,
    align: TextAlign,
    spans: &[(Range<usize>, Color)],
) -> parley::Layout<[u8; 4]> {
    let mut layout = shape_text(font_cx, layout_cx, content, font, spans);
    break_and_align(&mut layout, font, max_width, align);
    if !font.options.ellipsis {
        return layout;
    }
    let shown = visible_lines(&layout, font.options);
    let cut_after_limit = layout.len() > shown;
    let lines: Vec<(Range<usize>, f32)> = (0..shown)
        .filter_map(|i| layout.get(i))
        .map(|line| (line.text_range(), inked_width(line.metrics())))
        .collect();
    let needs_cut =
        |i: usize, advance: f32| (cut_after_limit && i + 1 == shown) || advance > max_width;
    if !lines
        .iter()
        .enumerate()
        .any(|(i, (_, advance))| needs_cut(i, *advance))
    {
        return layout;
    }
    // The widest single-line width of `text`.
    let mut width_of = |text: &str| {
        let mut probe = shape_text(font_cx, layout_cx, text, font, &[]);
        probe.break_all_lines(None);
        probe.width()
    };
    let mut display = String::new();
    for (i, (range, advance)) in lines.iter().enumerate() {
        let text = content[range.clone()].trim_end_matches(['\n', '\r']);
        if i > 0 {
            display.push('\n');
        }
        if !needs_cut(i, *advance) {
            display.push_str(text);
            continue;
        }
        // The longest prefix, at a character boundary, that fits with "…".
        let boundaries: Vec<usize> = text
            .char_indices()
            .map(|(at, _)| at)
            .chain([text.len()])
            .collect();
        let (mut lo, mut hi) = (0, boundaries.len() - 1);
        while lo < hi {
            let mid = (lo + hi).div_ceil(2);
            let candidate = format!("{}…", text[..boundaries[mid]].trim_end());
            if width_of(&candidate) <= max_width {
                lo = mid;
            } else {
                hi = mid - 1;
            }
        }
        display.push_str(text[..boundaries[lo]].trim_end());
        display.push('…');
    }
    let mut layout = shape_text(font_cx, layout_cx, &display, font, &[]);
    break_and_align(&mut layout, font, max_width, align);
    layout
}

/// Plain event counts of a `TextRenderer`, since it was made: how much text work it did. They are
/// deterministic (unlike timings), so a benchmark can compare them exactly before and after a
/// change. Read with [`TextRenderer::counters`]; counting costs one integer add per event.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TextCounters {
    /// Layouts `shaped_layout` built (the per-node paint cache missed): text nodes and `draw_field`.
    pub paint_shapes: u64,
    /// Layouts the interactive paths' memo (`field_layout`) built: it missed.
    pub field_shapes: u64,
    /// Times that memo answered from a layout it had.
    pub field_memo_hits: u64,
    /// Every `build_field_layout` run: the memo's misses and any caller that shapes around it.
    pub field_builds: u64,
    /// Bytes of text given to `shaped_layout` and `build_field_layout` to shape.
    pub shaped_bytes: u64,
    /// Glyphs `draw_field` put in the scene: those of the rows the clip culls are not counted.
    pub glyphs_emitted: u64,
    /// Rows (shaped lines) `draw_field` put in the scene: the rows the clip culls are not counted.
    pub rows_emitted: u64,
    /// Glyph runs `draw_field` put in the scene: the runs the clip culls are not counted.
    pub runs_emitted: u64,
    /// Offsets `draw_field` mapped to display offsets for syntax spans (two per span per paint).
    pub display_span_maps: u64,
    /// Bytes of an input's text hashed to make its follow, extent and line-block stamps. The text
    /// is hashed once after each change (`FieldText::hash64`), not on every check of a stamp, so
    /// it is 0 for an event that edits nothing.
    pub stamp_hash_bytes: u64,
    /// Calls of `TextRenderer::measure` (a fit-content text node's size).
    pub measure_calls: u64,
    /// Layouts `measure` shaped: the calls its memo had no answer for.
    pub measure_shapes: u64,
    /// Calls `measure` answered from its memo, without shaping: `measure_calls` is
    /// `measure_shapes` plus this.
    pub measure_hits: u64,
    /// Rectangles the per-glyph selected check (`glyph_selected`) looked at, when a text or an
    /// input has `selection_foreground` set and some of it is selected. Each glyph is tested
    /// against the selection's rectangles, one per selected line, until one holds it, so a
    /// select-all makes it as many tests per glyph as the glyph's line has rectangles before it.
    pub selection_rect_tests: u64,
}

/// Plain event counts of what painting a terminal did, since its `TextRenderer` was made (read
/// with [`TextRenderer::terminal_counters`]; counting costs one integer add per event).
/// Fingerprinting a terminal reads no cell: `TerminalCells::revision` stands for them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TerminalCounters {
    /// Strings `draw_terminal_with` built for a run's text: one per run the run cache missed (a
    /// run that is blank, or the cache holds, builds none).
    pub run_strings: u64,
    /// Calls of `terminal_cell_effective_colors`: one per cell whose colors differ from the
    /// cell before it in the row, in each paint.
    pub color_lookups: u64,
}

/// Owns `parley`'s font/layout state across frames -- font discovery and
/// registration are real, one-time costs that shouldn't repeat every
/// frame the way shaping itself reasonably can, so this is built once
/// and threaded through every `build_tree_scene` call. Same "bundle the
/// long-lived state so callers see one object" reasoning `FrameRenderer`
/// already applies to `Renderer` + `Resources`.
///
/// System font discovery is deliberately OFF
/// (`CollectionOptions { system_fonts: false, .. }`): this project's own
/// vendored fonts (`assets/fonts/README.md`) are registered explicitly
/// instead, so text rendering is hermetic and doesn't depend on whatever
/// happens to be installed on the machine running `cargo test` -- the
/// same headless-CI-safe discipline this codebase already applies to
/// GPU/display absence (TRE v1 finding #261).
pub struct TextRenderer {
    /// 0.5.4 (#127): draw glyphs from the renderer's cache of rendered glyph
    /// images instead of drawing each glyph's outline every frame. Cheaper
    /// (see `set_glyph_cache`) and not pixel-identical; off by default.
    glyph_cache: bool,
    font_cx: FontContext,
    layout_cx: LayoutContext<[u8; 4]>,
    /// M28 Phase 1 (review follow-through, §5/§6): one shaped `Layout`
    /// per real `Text`/`TextField` node, reused across frames instead
    /// of re-running font matching/line-breaking/BiDi on every single
    /// paint regardless of whether anything changed -- the review's own
    /// finding. Keyed by `NodeId` rather than by content string, so its
    /// size tracks the tree's own text-node count, not how many
    /// distinct strings a live-updating label has ever shown; see
    /// `evict_stale_layouts`.
    layout_cache: HashMap<NodeId, CachedLayout>,
    /// How many text layouts have been built so far. Each cached layout
    /// remembers which one it is (`built`), so what is derived from a layout
    /// can tell when it has been replaced; a working cache leaves the count
    /// alone when only a color changes.
    shapes: u64,
    /// The layouts the interactive paths (a click's hit test, the caret and range geometry, the
    /// rows) and `draw_field` were last given, most recent first, at most `FIELD_LAYOUT_MEMO` of
    /// them: see `field_layout`. A pointer drag asks for the same layout on every move, and a
    /// frame paints the layout a keystroke's geometry just made. Shared with other renderers on
    /// request (`share_field_memo`).
    field_memo: SharedFieldMemo,
    /// The `style_spans` of the inputs lately shaped, as the spans over the shaped text
    /// (`SpanCache`).
    span_cache: SpanCache,
    /// A tag of this renderer's collection (its bundled faces and whether it reads system fonts),
    /// part of every memo entry's key: renderers with another font set never share a layout.
    font_tag: u64,
    /// The entry each text input was last painted from, by node (`draw_field`): a frame of
    /// unchanged text answers from here, by comparing the entry's own key, not by asking the
    /// memo, so painting never depends on the bounded memo still holding the layout. Dropped with
    /// the node (`evict_stale_layouts`) and when fonts are registered.
    field_pins: HashMap<NodeId, Arc<FieldLayoutEntry>>,
    /// The most the memo may hold, in bytes (see `field_layout_bytes`).
    field_layout_cap: usize,
    /// The chunks long texts were shaped as (`chunk_layouts`), by a hash of everything that
    /// shapes one: an edit of one line finds every other line here. Pruned by use, not by age:
    /// see `prune_chunks`.
    chunk_memo: HashMap<u64, Vec<ChunkEntry>>,
    /// How many chunks `chunk_memo` holds, and which build of chunks it is (what an entry was
    /// last used in).
    chunk_count: usize,
    chunk_epoch: u64,
    /// How many chunks were really shaped (the memo missed), for tests.
    chunk_shapes: u64,
    /// How many chunks `chunk_layouts` took from the last build of a text a little changed,
    /// checked input by input (no hash, no memo lookup), and whether it tries (tests turn it off
    /// to compare with the full path).
    chunk_reuses: u64,
    incremental_chunks: bool,
    /// Wall time spent in the damage tracker's row hashes (`row_sigs`) and in `chunk_layouts`,
    /// in nanoseconds, for the bench's timing split (`phase_ns`).
    row_sig_ns: std::cell::Cell<u64>,
    chunk_ns: std::cell::Cell<u64>,
    /// A benchmark's reading of the bytes the calling thread has allocated so far
    /// (`set_alloc_probe`), and what the damage phases took: `field_rows_now`'s layout, the row
    /// hashes, and the whole of `follow_rects` (which holds the other two).
    alloc_probe: std::cell::Cell<Option<AllocProbe>>,
    phase_allocs: [std::cell::Cell<u64>; PHASE_SLOTS],
    phase_bytes: [std::cell::Cell<u64>; PHASE_SLOTS],
    phase_nanos: [std::cell::Cell<u64>; PHASE_SLOTS],
    phase_counts: [std::cell::Cell<u64>; PHASE_COUNT_SLOTS],
    /// How many layouts `field_layout` really shaped (its memo missed).
    field_shapes: u64,
    /// How many times `field_layout` was answered from its memo.
    field_memo_hits: u64,
    /// How many times `build_field_layout` ran, from the memo or around it.
    field_builds: u64,
    /// The bytes of text every shaping (`shaped_layout`, `build_field_layout`) was given.
    shaped_bytes: u64,
    /// The glyphs `draw_field_with` put in the scene.
    glyphs_emitted: u64,
    rows_emitted: u64,
    runs_emitted: u64,
    /// The offsets `draw_field_with` mapped to display offsets for syntax spans (two per span).
    display_span_maps: u64,
    /// Bytes hashed for follow, extent and line-block stamps (`note_stamp`).
    stamp_hash_bytes: u64,
    measure_calls: u64,
    measure_shapes: u64,
    measure_hits: u64,
    /// Rectangles the per-glyph selected check looked at (`TextCounters::selection_rect_tests`).
    selection_rect_tests: u64,
    /// What painting terminals did (`TerminalCounters`).
    terminal_counters: TerminalCounters,
    /// What `measure` has measured, kept by everything that decides the answer.
    measure_cache: MeasureCache,
    /// The accessibility lines last made for a node, with what they were made
    /// from (the layout's `built` and the placement), so an unchanged node is
    /// not walked again on every accessibility refresh.
    access_cache: HashMap<NodeId, CachedAccessLines>,
    /// How many times lines were really worked out, for tests.
    access_builds: u64,
    /// M32 Phase 1 (§5, §8, §10): real per-`(font_family, font_size)`
    /// monospace cell metrics, memoized -- see `monospace_cell_size`.
    /// Unbounded like `layout_cache` was before `evict_stale_layouts`
    /// existed, but real, honest, and low-risk here: keyed by a font
    /// size in bits, not a `NodeId`, so its size tracks how many
    /// distinct `(family, size)` combinations an app has ever actually
    /// used -- a handful in practice (an app doesn't animate its own
    /// terminal's font size every frame), never one entry per node.
    monospace_cell_cache: HashMap<(String, u32), (f32, f32)>,
    /// M64 (§8, §11.3): `draw_terminal`'s own real per-run shaping
    /// cache -- terminal rows/runs have no stable `NodeId` of their
    /// own (only the whole terminal widget does), so this is keyed by
    /// a real compound `(NodeId, row, col)` tuple instead of the bare
    /// `NodeId` `layout_cache` uses. `col` is the run's own starting
    /// column -- a stable real slot for as long as the terminal's own
    /// content at that position hasn't scrolled/changed, not a
    /// synthetic per-row run index that would shift every later run on
    /// the same row whenever an earlier one changed shape. See
    /// `evict_stale_layouts` for real eviction (both "the terminal
    /// node itself was removed" and "this row/col fell outside the
    /// terminal's own current bounds after a resize shrunk it").
    terminal_run_cache: HashMap<(NodeId, u16, u16), CachedTerminalRun>,
    /// 0.6.17: where each logical line of a text input sits in its shaped text, per input, for
    /// `line_rect`, the visible-line metrics and the line fills. Built on the first question
    /// about an input and again only when what shapes its text changed (`lines_stamp`); see
    /// `evict_stale_layouts`.
    line_cache: HashMap<NodeId, FieldLineBlocks>,
    /// Perf (F4): what the damage tracker last recorded for each text input or terminal it
    /// walked, a hash of everything but the caret's blink phase that decides the node's pixels
    /// (`note_field_stamp`). `draw_field_clipped` and `draw_terminal_with` copy it into
    /// `caret_paints`.
    field_stamps: HashMap<NodeId, u64>,
    /// Perf (F4): where each focused input's or terminal's caret was last painted, so a blink
    /// toggle can be damaged as the caret's rect alone, without shaping (`caret_paint`).
    caret_paints: HashMap<NodeId, CaretPaint>,
    /// M86: the `fonts::generation()` this renderer last synced to, and
    /// how many registry blobs it has registered so far (the registry is
    /// append-only, so the next sync only needs the ones past this).
    font_generation: u64,
    registered_font_count: usize,
    /// 0.5.4 (#111): the faces this renderer was built with, and whether its
    /// collection reads the system's fonts -- to rebuild the collection when
    /// `fonts::set_system_fonts` changes.
    bundled: Vec<Blob<u8>>,
    system_fonts: bool,
    /// The scripts whose system fallback font has been checked in this collection (see
    /// `script_fallback`); cleared when the collection is replaced.
    script_fallbacks: ScriptFallbacks,
}

impl Default for TextRenderer {
    fn default() -> Self {
        Self::new()
    }
}

impl TextRenderer {
    pub fn new() -> Self {
        Self::with_bundled_fonts(&[
            ROBOTO_REGULAR,
            ROBOTO_MEDIUM,
            NOTO_SANS_ARABIC,
            HACK_NERD_FONT_MONO,
        ])
    }

    /// `new`'s body, parameterized over which vendored faces get
    /// registered -- lets a test build a renderer that genuinely lacks a
    /// family, to prove a later `fonts::register_font` is what supplies
    /// it. Every font already in the M86 registry is registered too.
    fn with_bundled_fonts(bundled: &[&'static [u8]]) -> Self {
        // 0.5.9 (#235): the font files are the program's own static data, shared by every renderer
        // as they are. Copying them (`to_vec`) made every window hold its own copy of a
        // Nerd Font among others: about 3 MiB of memory a window.
        let bundled: Vec<Blob<u8>> = bundled
            .iter()
            .map(|bytes| Blob::new(Arc::new(*bytes)))
            .collect();
        let system_fonts = fonts::system_fonts();
        let font_tag = font_set_tag(&bundled, system_fonts);
        let (font_generation, registered_font_count, registered) = fonts::registered_since(0);
        let collection = Self::collection(&bundled, &registered, system_fonts);
        Self {
            glyph_cache: false,
            font_cx: FontContext {
                collection,
                source_cache: Default::default(),
            },
            layout_cx: LayoutContext::new(),
            layout_cache: HashMap::new(),
            shapes: 0,
            field_memo: SharedFieldMemo::new(),
            span_cache: SpanCache::default(),
            font_tag,
            field_pins: HashMap::new(),
            field_layout_cap: FIELD_LAYOUT_MEMO_BYTES,
            chunk_memo: HashMap::new(),
            chunk_count: 0,
            chunk_epoch: 0,
            chunk_shapes: 0,
            chunk_reuses: 0,
            incremental_chunks: true,
            row_sig_ns: std::cell::Cell::new(0),
            alloc_probe: std::cell::Cell::new(None),
            phase_allocs: Default::default(),
            phase_bytes: Default::default(),
            phase_nanos: Default::default(),
            phase_counts: Default::default(),
            chunk_ns: std::cell::Cell::new(0),
            field_shapes: 0,
            field_memo_hits: 0,
            field_builds: 0,
            shaped_bytes: 0,
            glyphs_emitted: 0,
            rows_emitted: 0,
            runs_emitted: 0,
            display_span_maps: 0,
            stamp_hash_bytes: 0,
            measure_calls: 0,
            measure_shapes: 0,
            measure_hits: 0,
            selection_rect_tests: 0,
            terminal_counters: TerminalCounters::default(),
            measure_cache: MeasureCache::new(),
            access_cache: HashMap::new(),
            access_builds: 0,
            monospace_cell_cache: HashMap::new(),
            terminal_run_cache: HashMap::new(),
            line_cache: HashMap::new(),
            field_stamps: HashMap::new(),
            caret_paints: HashMap::new(),
            font_generation,
            registered_font_count,
            bundled,
            system_fonts,
            script_fallbacks: ScriptFallbacks::default(),
        }
    }

    /// A collection of the bundled faces and the registered ones, reading
    /// the system's installed fonts too when `system_fonts`.
    fn collection(bundled: &[Blob<u8>], registered: &[Blob<u8>], system_fonts: bool) -> Collection {
        let mut collection = Collection::new(CollectionOptions {
            shared: false,
            system_fonts,
        });
        for blob in bundled.iter().chain(registered) {
            collection.register_fonts(blob.clone(), None);
        }
        collection
    }

    /// 0.5.4 (#125): which fonts this renderer has synced to; it changes
    /// when the set (and so every measured text) does.
    pub(crate) fn font_generation(&self) -> u64 {
        self.font_generation
    }

    /// Makes this renderer keep its field layouts (see `field_layout`) in `memo`, which other
    /// renderers may share: a layout one made (for a click, a caret, a frame) is then the one
    /// another takes when its fonts are the same (the entries are keyed by the font set), so the
    /// same text is not shaped once by each. Replaces the renderer's own memo, which is dropped.
    pub fn share_field_memo(&mut self, memo: &SharedFieldMemo) {
        self.field_memo = memo.clone();
    }

    /// A test's view of the layouts the memo holds, most recently used first.
    #[cfg(test)]
    fn field_layouts(&self) -> MutexGuard<'_, Vec<Arc<FieldLayoutEntry>>> {
        self.field_memo.lock()
    }

    /// 0.5.4 (#127): draws glyphs from a cache of rendered glyph images (the
    /// renderer's glyph atlas) instead of drawing every glyph's outline every
    /// frame. About four times cheaper to build (a 36-character label: 28 us ->
    /// 6 us), but the images are rasterized once and then placed, so edge pixels
    /// differ from drawing the outline (measured: up to about 45 of 255 on an
    /// antialiased edge, 80 at 2x, the text in the same place) and the upstream
    /// code calls itself experimental. Off by default.
    pub fn set_glyph_cache(&mut self, on: bool) {
        self.glyph_cache = on;
    }

    pub fn glyph_cache(&self) -> bool {
        self.glyph_cache
    }

    /// Nanoseconds spent so far in the damage tracker's row hashes and in shaping a long text as
    /// chunks. Wall time, for the bench's `BENCH_TIME` split, never compared.
    pub fn phase_ns(&self) -> (u64, u64) {
        (self.row_sig_ns.get(), self.chunk_ns.get())
    }

    /// Gives the renderer a reading of the calling thread's allocations (calls, bytes) so far, for `phase_allocs` and `phase_bytes`.
    /// For the bench; with none set the phases count nothing.
    pub fn set_alloc_probe(&self, probe: fn() -> (u64, u64)) {
        self.alloc_probe.set(Some(probe));
    }

    /// Allocations made so far in the phases named by `PHASE_NAMES`, counted as `phase_bytes` counts bytes (see `set_alloc_probe`).
    /// Never compared.
    pub fn phase_allocs(&self) -> [u64; PHASE_SLOTS] {
        std::array::from_fn(|i| self.phase_allocs[i].get())
    }

    /// Bytes allocated so far in the phases named by `PHASE_NAMES` (see `set_alloc_probe`); the
    /// first three are the damage phases (the layout `field_rows_now` fetches, the row hashes, the
    /// whole of `follow_rects`, which includes the other two), the rest the parts of shaping a
    /// text as chunks. Never compared.
    pub fn phase_bytes(&self) -> [u64; PHASE_SLOTS] {
        std::array::from_fn(|i| self.phase_bytes[i].get())
    }

    /// Nanoseconds spent so far in the phases of `PHASE_NAMES` (read only where
    /// `set_alloc_probe` was called: with none set no clock is read and these stay 0). Wall
    /// time, never compared.
    pub fn phase_nanos(&self) -> [u64; PHASE_SLOTS] {
        std::array::from_fn(|i| self.phase_nanos[i].get())
    }

    /// How many times the work of `PHASE_COUNT_NAMES` was done so far: counts, always kept.
    pub fn phase_counts(&self) -> [u64; PHASE_COUNT_SLOTS] {
        std::array::from_fn(|i| match i {
            0 | 1 => self.phase_counts[i].get(),
            _ => ROW_BUILDS.with(|builds| builds[i - 2].get()),
        })
    }

    /// The probe's reading and the clock now (both empty with no probe set: nothing is read).
    pub(crate) fn mark(&self) -> Mark {
        match self.alloc_probe.get() {
            Some(probe) => {
                let (calls, bytes) = probe();
                Mark {
                    calls,
                    bytes,
                    at: Some(std::time::Instant::now()),
                }
            }
            None => Mark::default(),
        }
    }

    /// Adds what was allocated and the time spent since `since` (a `mark`) to phase `at`; nothing
    /// if `since` was taken with no probe set.
    pub(crate) fn add_phase(&self, at: usize, since: Mark) {
        let (Some(started), Some(probe)) = (since.at, self.alloc_probe.get()) else {
            return;
        };
        let (calls_now, bytes_now) = probe();
        let calls = &self.phase_allocs[at];
        calls.set(calls.get() + calls_now.saturating_sub(since.calls));
        let bytes = &self.phase_bytes[at];
        bytes.set(bytes.get() + bytes_now.saturating_sub(since.bytes));
        let nanos = &self.phase_nanos[at];
        nanos.set(nanos.get() + started.elapsed().as_nanos() as u64);
    }

    /// The text work done so far, as plain counts (see [`TextCounters`]). Read-only; for
    /// benchmarks (`tests/editor_bench.rs`), which subtract two readings to count a span of work.
    pub fn counters(&self) -> TextCounters {
        TextCounters {
            paint_shapes: self.shapes,
            field_shapes: self.field_shapes,
            field_memo_hits: self.field_memo_hits,
            field_builds: self.field_builds,
            shaped_bytes: self.shaped_bytes,
            glyphs_emitted: self.glyphs_emitted,
            rows_emitted: self.rows_emitted,
            runs_emitted: self.runs_emitted,
            display_span_maps: self.display_span_maps,
            stamp_hash_bytes: self.stamp_hash_bytes,
            measure_calls: self.measure_calls,
            measure_shapes: self.measure_shapes,
            measure_hits: self.measure_hits,
            selection_rect_tests: self.selection_rect_tests,
        }
    }

    /// What painting terminals did so far (see [`TerminalCounters`]). Read-only; for benchmarks.
    pub fn terminal_counters(&self) -> TerminalCounters {
        self.terminal_counters
    }

    /// M86: registers any fonts added to the process-global registry
    /// (`fonts::register_font`) since this renderer last synced.
    /// Returns `true` when something new was registered -- every shaping
    /// cache is cleared then, since a family that used to fall back may
    /// now resolve to a real face, and the caller should repaint.
    /// Cheap when nothing changed: one atomic load.
    pub fn sync_registered_fonts(&mut self) -> bool {
        if fonts::generation() == self.font_generation {
            return false;
        }
        let system_fonts = fonts::system_fonts();
        if system_fonts != self.system_fonts {
            // The set of fonts a collection reads from is fixed when it is
            // made: build another, with everything registered so far.
            let (font_generation, registered_font_count, all) = fonts::registered_since(0);
            self.font_cx.collection = Self::collection(&self.bundled, &all, system_fonts);
            self.system_fonts = system_fonts;
            self.script_fallbacks.reset();
            self.font_tag = font_set_tag(&self.bundled, system_fonts);
            self.font_generation = font_generation;
            self.registered_font_count = registered_font_count;
        } else {
            let (font_generation, registered_font_count, new_blobs) =
                fonts::registered_since(self.registered_font_count);
            for blob in new_blobs {
                self.font_cx.collection.register_fonts(blob, None);
            }
            self.font_generation = font_generation;
            self.registered_font_count = registered_font_count;
        }
        self.layout_cache.clear();
        self.field_pins.clear();
        // What the older fonts shaped is not served again; what a renderer with the newer ones did
        // (the memo may be shared) stays.
        let (generation, tag) = (self.font_generation, self.font_tag);
        self.field_memo
            .lock()
            .retain(|e| e.generation == generation && e.fonts == tag);
        self.chunk_memo.clear();
        self.chunk_count = 0;
        self.line_cache.clear();
        self.monospace_cell_cache.clear();
        self.terminal_run_cache.clear();
        true
    }

    /// Counts the text an input's stamp is about to hash (`TextCounters::stamp_hash_bytes`): the
    /// whole of it if it changed since the hash was last taken, none if the kept hash serves.
    fn note_stamp(&mut self, state: &TextFieldState) {
        if state.content.hash_pending() {
            self.stamp_hash_bytes += state.content.len() as u64;
        }
    }

    /// M96: the size `content` takes laid out with `font` -- wrapped within
    /// `max_width` when given (and when `font.options.wrap`), cut to its
    /// line limit -- as `(width, height)`, exactly as a text node with
    /// those properties paints it. Not cached per node: answered from a bounded memo of what
    /// this renderer measured (`MeasureCache`), kept by every input below, so a layout pass
    /// that asks again about an unchanged text shapes nothing.
    ///
    /// What decides the answer, line by line of `shape_measure` (each is in the memo's key, or
    /// fixed, or cannot change it):
    /// - `content`, `font.family`, `font.weight`, `font.size`, `font.line_height`: the key.
    /// - `font.options`: `italic`, `letter_spacing`, `wrap`, `max_lines`, `ellipsis` and `spans`
    ///   (every styled range, compared whole, a color or link included) are the key; the other
    ///   fields (the selection, `selectable`, `vertical_align`) are paint and input state that
    ///   `shape_measure` never reads, and the destructuring below stops compiling when one is
    ///   added, until it is put on one side or the other.
    /// - `max_width`: the width the lines break at, `None` being `f32::MAX`. It enters
    ///   `build_text_layout` only to break lines when `wrap` and to cut a line with `ellipsis`,
    ///   so a text with neither is measured at one width, whatever is asked. At a width a text
    ///   with `wrap` and no `ellipsis` fits whole (see `fitting_advance`) the answer is the same
    ///   at every wider one.
    /// - Fixed: no per-span brushes (`&[]`, painting passes them, measuring has no use for
    ///   them), alignment `Start` (it moves lines, it does not size them), scale 1.0.
    /// - The fonts: the collection this renderer shapes with (`font_generation`, which also
    ///   changes with the system-fonts setting) and the families text falls back to, read from
    ///   the process-wide registry as it is at the call (its `generation`). The memo is emptied
    ///   when either moves.
    pub fn measure(
        &mut self,
        content: &str,
        font: &FontSpec<'_>,
        max_width: Option<f32>,
    ) -> (f32, f32) {
        // TRE-9: a tab is measured as the spaces it is shown as.
        if content.contains('\t') {
            let glyphs = Glyphs::tabs(font.options);
            let shown = substitute(content, glyphs);
            let mut options = font.options.clone();
            remap_options(&mut options, content, glyphs);
            let font = FontSpec {
                options: &options,
                ..*font
            };
            return self.measure(&shown, &font, max_width);
        }
        self.measure_calls += 1;
        let FontSpec {
            family,
            weight,
            size,
            line_height,
            options,
        } = font;
        let TextOptions {
            italic,
            letter_spacing,
            font_settings,
            wrap,
            max_lines,
            ellipsis,
            spans,
            selectable: _,
            selection: _,
            vertical_align: _,
            selection_fill: _,
            selection_foreground: _,
            selection_radius: _,
            direction: _,
            base_direction: _,
            // Expanded into `content` above.
            tab_width: _,
        } = options;
        let key = MeasureKey {
            content,
            family,
            weight: *weight,
            size: *size,
            line_height: *line_height,
            italic: *italic,
            letter_spacing: *letter_spacing,
            font_settings,
            wrap: *wrap,
            max_lines: *max_lines,
            ellipsis: *ellipsis,
            spans,
        };
        let width = if *wrap || *ellipsis {
            max_width.unwrap_or(f32::MAX)
        } else {
            f32::MAX
        };
        self.measure_cache
            .sync((fonts::generation(), self.font_generation));
        let hash = self.measure_cache.hash(&key);
        if let Some(size) = self.measure_cache.get(hash, &key, width) {
            self.measure_hits += 1;
            return size;
        }
        self.measure_shapes += 1;
        let measured = self.shape_measure(content, font, width);
        self.measure_cache
            .insert(hash, &key, width, measured.size, measured.fits_from);
        measured.size
    }

    /// `measure` without its memo: shapes and breaks `content` at `width` and reads the size of
    /// the lines shown. The only place a measurement is made; tests compare the memo with it.
    fn shape_measure(&mut self, content: &str, font: &FontSpec<'_>, width: f32) -> Measured {
        // TRE-9: `measure` expands first, so the memo is keyed on what is shaped; a caller that
        // comes here direct (the tests' oracle) gets the same answer.
        if content.contains('\t') {
            let glyphs = Glyphs::tabs(font.options);
            let shown = substitute(content, glyphs);
            let mut options = font.options.clone();
            remap_options(&mut options, content, glyphs);
            let font = FontSpec {
                options: &options,
                ..*font
            };
            return self.shape_measure(&shown, &font, width);
        }
        if self.system_fonts {
            self.script_fallbacks.vet(&mut self.font_cx, content);
        }
        let layout = build_text_layout(
            &mut self.font_cx,
            &mut self.layout_cx,
            content,
            font,
            width,
            TextAlign::Start,
            &[],
        );
        let shown = visible_lines(&layout, font.options);
        let widest = (0..shown)
            .filter_map(|i| layout.get(i))
            .map(|line| inked_width(line.metrics()))
            .fold(0.0_f32, f32::max);
        // With `ellipsis` a cut line's text depends on the width; with no `wrap` the width is
        // not used at all (`measure` passes one width for it).
        let fits_from = if font.options.wrap && !font.options.ellipsis {
            fitting_advance(&layout, width)
        } else {
            None
        };
        Measured {
            size: (widest, visible_height(&layout, font.options)),
            fits_from,
        }
    }

    /// M32 Phase 1 (§5, §8, §10): the real per-font-size monospace cell
    /// size `draw_terminal` positions every cell on, replacing the old
    /// `engine_core::terminal_cell_size` analytic estimate (`font_size *
    /// 0.6`/`* 1.3`) now that a real bundled monospace face exists to
    /// measure. Shapes a single `"M"` glyph through the exact same
    /// `build_field_layout` every other real text path in this module
    /// already uses (zero new shaping logic) and reads back its real
    /// `Layout::width()`/`Layout::height()` -- for a genuinely monospace
    /// face every glyph shares one real advance width, so measuring any
    /// single glyph gives the exact real per-cell width, and shaping a
    /// single line gives the exact real per-cell height (ascent +
    /// descent + line gap, the same real metrics a terminal emulator's
    /// own cell grid is built from). Cached by `(font_family, font_size)`
    /// -- `draw_terminal` calls this every frame, and re-shaping `"M"`
    /// on every single frame for a value that only changes when the app
    /// changes `font_size`/`font_family` would be real, avoidable work,
    /// the identical "cache what a frame doesn't need to redo" reasoning
    /// `layout_cache` above already established.
    pub fn monospace_cell_size(&mut self, font_family: &str, font_size: f32) -> (f32, f32) {
        let key = (font_family.to_string(), font_size.to_bits());
        if let Some(&size) = self.monospace_cell_cache.get(&key) {
            return size;
        }
        let layout = self.build_field_layout(
            "M",
            font_family,
            400.0,
            font_size,
            (0.0, None, &FontSettings::default()),
            f32::MAX,
            &[],
            &[],
            &[],
        );
        let size = (layout.width(), layout.height());
        self.monospace_cell_cache.insert(key, size);
        size
    }

    /// Returns the already-shaped `Layout` for `node_id` if `content`/
    /// `font_family`/`font_weight`/`font_size`/`max_width` still match
    /// what it was last shaped with, otherwise re-shapes and replaces
    /// it. Comparing against the cached key's own fields (below) *is*
    /// the invalidation check -- every input that can change a
    /// `Layout`'s shape is part of the comparison, so there's no
    /// separate "remember to invalidate" bookkeeping that a future
    /// change could forget to update. M66 (§8): the comparison itself
    /// is against the *borrowed* new inputs -- no owned `LayoutCacheKey`
    /// is ever allocated on the cache-hit path (the common case: an
    /// unchanged node, reshaped every paint before this), only inside
    /// the real stale/miss branch where a reshape is happening anyway.
    /// Before this, a full `content`/`spans` clone was paid on *every*
    /// call regardless, just to build a key that got thrown away the
    /// instant the comparison confirmed nothing changed -- found and
    /// adversarially verified by a `/review-project` pass.
    #[allow(clippy::too_many_arguments)]
    fn shaped_layout(
        &mut self,
        node_id: NodeId,
        content: &str,
        font_family: &str,
        font_weight: f32,
        font_size: f32,
        max_width: f32,
        align: TextAlign,
        line_height: Option<f32>,
        spans: &[(Range<usize>, Color)],
        options: &TextOptions,
    ) -> &parley::Layout<[u8; 4]> {
        let stale = self.layout_cache.get(&node_id).is_none_or(|cached| {
            cached.key.content != content
                || cached.key.font_family != font_family
                || cached.key.font_weight != font_weight
                || cached.key.font_size != font_size
                || cached.key.max_width != max_width
                || cached.key.align != align
                || cached.key.line_height != line_height
                || cached.key.spans != spans
                || !cached.key.options.same_layout(options)
        });
        let Self {
            glyph_cache: _,
            font_cx,
            layout_cx,
            layout_cache,
            shapes,
            field_memo: _,
            span_cache: _,
            font_tag: _,
            field_pins: _,
            field_layout_cap: _,
            chunk_memo: _,
            chunk_count: _,
            chunk_epoch: _,
            chunk_shapes: _,
            chunk_reuses: _,
            incremental_chunks: _,
            row_sig_ns: _,
            chunk_ns: _,
            alloc_probe: _,
            phase_allocs: _,
            phase_bytes: _,
            phase_nanos: _,
            phase_counts: _,
            field_shapes: _,
            field_memo_hits: _,
            field_builds: _,
            shaped_bytes,
            glyphs_emitted: _,
            rows_emitted: _,
            runs_emitted: _,
            display_span_maps: _,
            access_cache: _,
            access_builds: _,
            line_cache: _,
            monospace_cell_cache: _,
            terminal_run_cache: _,
            font_generation: _,
            registered_font_count: _,
            bundled: _,
            system_fonts,
            script_fallbacks,
            field_stamps: _,
            caret_paints: _,
            stamp_hash_bytes: _,
            measure_calls: _,
            measure_shapes: _,
            measure_hits: _,
            selection_rect_tests: _,
            terminal_counters: _,
            measure_cache: _,
        } = self;
        if stale {
            *shapes += 1;
            *shaped_bytes += content.len() as u64;
            if *system_fonts {
                script_fallbacks.vet(font_cx, content);
            }
            let font = FontSpec {
                family: font_family,
                weight: font_weight,
                size: font_size,
                line_height,
                options,
            };
            let layout =
                build_text_layout(font_cx, layout_cx, content, &font, max_width, align, spans);
            layout_cache.insert(
                node_id,
                CachedLayout {
                    built: *shapes,
                    key: LayoutCacheKey {
                        content: content.to_string(),
                        font_family: font_family.to_string(),
                        font_weight,
                        font_size,
                        max_width,
                        align,
                        line_height,
                        spans: spans.to_vec(),
                        options: options.clone(),
                    },
                    layout,
                },
            );
        }
        &layout_cache
            .get(&node_id)
            .expect("just inserted above, or already present")
            .layout
    }

    /// Perf (F4): the damage tracker's word on text input or terminal `id`: `stamp` hashes
    /// everything that decides its pixels except the caret's blink phase (for an input its
    /// content, cursor, scroll, size, placement, focus; for a terminal its cells' revision, its
    /// cursor, appearance, size, focus). Called while the frame is walked, before it is painted;
    /// the paint stores it with the caret's rect.
    pub(crate) fn note_field_stamp(&mut self, id: NodeId, stamp: u64) {
        self.field_stamps.insert(id, stamp);
    }

    /// Perf (F4): where `id`'s caret was painted, in the node's own coordinates, if it was
    /// painted (or was only in the off phase of its blink) in a frame whose stamp was `stamp`,
    /// and was not painted since in another state. `None` when it is not known to be exactly
    /// where the state of `stamp` puts it: the caller must then treat the whole input as changed.
    pub(crate) fn caret_paint(&self, id: NodeId, stamp: u64) -> Option<Rect> {
        self.caret_paints
            .get(&id)
            .filter(|paint| paint.stamp == Some(stamp))
            .map(|paint| paint.rect)
    }

    /// A test's stand-in for a paint of input `id` in the state of `stamp`: its caret at `rect`.
    #[cfg(test)]
    pub(crate) fn set_caret_paint_for_test(&mut self, id: NodeId, stamp: u64, rect: Rect) {
        self.caret_paints.insert(
            id,
            CaretPaint {
                stamp: Some(stamp),
                rect,
            },
        );
    }

    /// Mirrors `ImageTextureCache::sync`'s own real GPU-texture-leak fix
    /// (the same review pass found this exact class of gap twice, in
    /// two different per-node caches): a text node removed from the
    /// tree left its shaped `Layout` cached here forever otherwise.
    /// `NodeId` is a `slotmap` generational key (`image_cache.rs`'s own
    /// established convention), so `tree.get` on a removed id is a
    /// real, safe staleness check even if its slot has since been
    /// reused by an unrelated new node. Call once per frame, alongside
    /// `sync_image_textures`.
    pub fn evict_stale_layouts(&mut self, tree: &Tree) {
        self.layout_cache.retain(|id, _| tree.get(*id).is_some());
        self.access_cache.retain(|id, _| tree.get(*id).is_some());
        self.line_cache.retain(|id, _| tree.get(*id).is_some());
        self.field_stamps.retain(|id, _| tree.get(*id).is_some());
        self.caret_paints.retain(|id, _| tree.get(*id).is_some());
        self.field_pins.retain(|id, _| tree.get(*id).is_some());
        // M64 (§8, §11.3): the terminal run cache's own real eviction
        // -- drop every entry whose terminal node no longer exists at
        // all (the identical "NodeId removed" case `layout_cache`
        // above already handles), plus every entry whose own `(row,
        // col)` has fallen outside the terminal's own current real
        // `rows`/`cols` bounds after a resize shrunk it. `layout_cache`
        // has no equivalent second case -- a plain `Text`/`TextField`
        // node has no internal sub-grid of its own that can shrink out
        // from under a cached sub-key the way a terminal's rows/cols
        // can.
        self.terminal_run_cache.retain(|(id, row, col), _| {
            let Some(node) = tree.get(*id) else {
                return false;
            };
            let NodeKind::Terminal(state) = &node.kind else {
                return false;
            };
            *row < state.rows && *col < state.cols
        });
    }

    /// `draw_terminal`'s own real per-run cached shape -- the identical
    /// "equality on the key is the whole invalidation check" contract
    /// `shaped_layout` establishes, applied to a compound `(NodeId,
    /// row, col)` key since one terminal `NodeId` covers many
    /// independently-cacheable runs rather than one `Layout` per node.
    /// Perf: the run is passed as its cells and compared with the cached text character by
    /// character, so asking costs nothing to allocate: the run's `String` is built, and counted
    /// (`TerminalCounters::run_strings`), only for a run that has to be shaped.
    #[allow(clippy::too_many_arguments)]
    fn shaped_terminal_run(
        &mut self,
        node_id: NodeId,
        row: u16,
        col: u16,
        run: &[TerminalCell],
        font_family: &str,
        font_weight: f32,
        font_size: f32,
    ) -> &parley::Layout<[u8; 4]> {
        let cache_key = (node_id, row, col);
        let stale = self
            .terminal_run_cache
            .get(&cache_key)
            .is_none_or(|cached| {
                !cached
                    .key
                    .content
                    .chars()
                    .eq(run.iter().map(|cell| cell.ch))
                    || cached.key.font_family != font_family
                    || cached.key.font_weight != font_weight
                    || cached.key.font_size != font_size
            });
        if stale {
            let content: String = run.iter().map(|cell| cell.ch).collect();
            self.terminal_counters.run_strings += 1;
            let layout = self.build_field_layout(
                &content,
                font_family,
                font_weight,
                font_size,
                (0.0, None, &FontSettings::default()),
                f32::MAX,
                &[],
                &[],
                &[],
            );
            self.terminal_run_cache.insert(
                cache_key,
                CachedTerminalRun {
                    key: TerminalRunKey {
                        content,
                        font_family: font_family.to_string(),
                        font_weight,
                        font_size,
                    },
                    layout,
                },
            );
        }
        &self
            .terminal_run_cache
            .get(&cache_key)
            .expect("just inserted above, or already present")
            .layout
    }

    /// 0.4.0 M4: the size of what `draw` paints for a text node with
    /// these inputs, from its box's origin -- the shown lines' width and
    /// height, or the box width where `draw` clips an overflowing line.
    /// Asks `shaped_layout` exactly as `draw` does, so it reuses the same
    /// cached layout rather than shaping again (color is not part of what is
    /// shaped).
    pub(crate) fn text_extent(
        &mut self,
        state: &TextState,
        max_width: f32,
        node_id: NodeId,
    ) -> (f32, f32) {
        if let Some((shown, _)) = tabbed(state) {
            return self.text_extent(&shown, max_width, node_id);
        }
        let layout = self.shaped_layout(
            node_id,
            &state.content,
            &state.font_family,
            state.font_weight,
            state.font_size,
            max_width,
            effective_align(state),
            state.line_height,
            &[],
            &state.options,
        );
        let clips_width =
            !state.options.ellipsis && !state.options.wrap && layout.width() > max_width;
        let width = if clips_width {
            max_width
        } else {
            layout.width().max(max_width)
        };
        (width, visible_height(layout, &state.options))
    }

    /// Shapes `state.content` at `state.font_family`/`state.font_size`,
    /// breaks it to fit `at.max_width`, and draws every resulting glyph
    /// run into `scene` at `(at.x, at.y)` -- the text node's
    /// taffy-computed top-left corner -- filled with `at.color`.
    /// `resources` is `FrameRenderer`'s own glyph-atlas state
    /// (`FrameRenderer::resources_mut`): glyph atlasing happens here,
    /// during scene construction, not inside `FrameRenderer::render`, so
    /// the same `Resources` instance has to be reachable at both points.
    /// `node_id` is this text node's own real identity in the caller's
    /// `Tree` (`draw_own`'s own `id`) -- `shaped_layout`'s cache key,
    /// so the shaping pipeline itself only actually runs again when
    /// something about `state`/`at.max_width` genuinely changed since
    /// this node's last paint.
    pub fn draw(
        &mut self,
        scene: &mut Scene,
        resources: &mut Resources,
        state: &TextState,
        at: TextPlacement,
        node_id: NodeId,
    ) {
        self.draw_painted(scene, resources, state, at, node_id, None, None);
    }

    /// `draw`, with the glyphs painted by a gradient (0.5.4, #129) instead of
    /// the flat `at.color`, resolved against the shaped text's own extent
    /// (not the node's box, which a text sized by its content can leave
    /// zero wide). A rich-text span with its own color keeps it.
    /// 0.6.11: `selection_fill` is the color of the highlight behind selected text; `None` is
    /// `at.color` at 30%.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_painted(
        &mut self,
        scene: &mut Scene,
        resources: &mut Resources,
        state: &TextState,
        at: TextPlacement,
        node_id: NodeId,
        gradient: Option<&engine_core::Gradient>,
        selection_fill: Option<Color>,
    ) {
        if let Some((shown, _)) = tabbed(state) {
            return self.draw_painted(
                scene,
                resources,
                &shown,
                at,
                node_id,
                gradient,
                selection_fill,
            );
        }
        let glyph_cache = self.glyph_cache;
        // M28 Phase 1: `shaped_layout` reuses the prior frame's
        // `Layout` unchanged whenever nothing about this node's real
        // shaping inputs moved -- see its own doc comment. The
        // direction-aware alignment pass (M30 Phase 1: `state.align`,
        // previously always `Alignment::Start`) only needs to run once,
        // at build time, not on every reuse.
        let layout = self.shaped_layout(
            node_id,
            &state.content,
            &state.font_family,
            state.font_weight,
            state.font_size,
            at.max_width,
            effective_align(state),
            state.line_height,
            &[],
            &state.options,
        );
        let at = aligned(
            at,
            state.options.vertical_align,
            visible_height(layout, &state.options),
        );

        // M96: a cut without an ellipsis -- lines past `max_lines`, or a
        // line wider than the box when not wrapping -- is clipped to the
        // shown lines within the node's width.
        let shown = visible_lines(layout, &state.options);
        let clipped = !state.options.ellipsis
            && (shown < layout.len() || (!state.options.wrap && layout.width() > at.max_width));
        if clipped {
            let clip = Rect::new(
                at.x,
                at.y,
                at.x + f64::from(at.max_width),
                at.y + f64::from(visible_height(layout, &state.options)),
            );
            scene.push_layer(Some(&clip.to_path(0.1)), None, None, None, None);
        }
        // 0.5.4 (#112): the selection, behind the glyphs, in the text color at 30%.
        // 0.6.12 (P8): or in `selection_fill`, as rounded as `selection_radius` says, and the
        // glyphs in it in `selection_foreground`.
        let mut selected_rects: Vec<(usize, Rect)> = Vec::new();
        let mut rect_tests: u64 = 0;
        if let Some((anchor, focus)) = state.options.selection
            && anchor != focus
        {
            let len = state.content.len();
            let clamp = |offset: usize| {
                let mut offset = offset.min(len);
                while !state.content.is_char_boundary(offset) {
                    offset -= 1;
                }
                offset
            };
            let selection = Selection::new(
                Cursor::from_byte_index(layout, clamp(anchor), Affinity::Downstream),
                Cursor::from_byte_index(layout, clamp(focus), Affinity::Downstream),
            );
            let fill = state
                .options
                .selection_fill
                .or(selection_fill)
                .unwrap_or_else(|| crate::with_opacity(at.color, 0.3));
            scene.set_paint(fill);
            selected_rects = selection_rects(layout, &selection);
            for (_line, rect) in &selected_rects {
                fill_highlight(
                    scene,
                    *rect + peniko::kurbo::Vec2::new(at.x, at.y),
                    state.options.selection_radius,
                    false,
                );
            }
        }
        let selection_foreground = state
            .options
            .selection_foreground
            .filter(|_| !selected_rects.is_empty());
        let selection_index =
            build_selection_index(&selected_rects, selection_foreground.is_some());
        // What a run with no color of its own is painted with: the gradient
        // across the text, or the node's color.
        let base = gradient.map(|gradient| {
            let (w, h) = (f64::from(layout.width()), f64::from(layout.height()));
            gradient.resolve(w, h)
        });
        let shaped = base.is_some();
        match &base {
            Some((paint, transform)) => {
                scene.set_paint(paint.clone());
                scene.set_paint_transform(Affine::translate((at.x, at.y)) * *transform);
            }
            None => scene.set_paint(at.color),
        }
        let rich = !state.options.spans.is_empty();
        let mut underline_walk = UnderlineWalk::new(&state.options.spans);
        for (line_index, line) in layout.lines().take(shown).enumerate() {
            for item in line.items() {
                let PositionedLayoutItem::GlyphRun(glyph_run) = item else {
                    continue;
                };
                let run = glyph_run.run();
                let font = run.font();
                let font_size = run.font_size();
                let glyphs = glyph_run.positioned_glyphs();
                // 0.5.4 (#112): a span's color is the run's brush.
                if rich {
                    let brush = glyph_run.style().brush;
                    if brush != NO_BRUSH {
                        scene.set_paint(Color::from_rgba8(brush[0], brush[1], brush[2], brush[3]));
                    } else if let Some((paint, _)) = &base {
                        scene.set_paint(paint.clone());
                    } else {
                        scene.set_paint(at.color);
                    }
                }
                // M96: italics with no italic face -- slanted by the angle
                // font matching suggests (y-down, so the shear is negated;
                // see `draw_terminal`'s own synthetic italic).
                let skew = run
                    .synthesis()
                    .skew()
                    .map(|degrees| Affine::skew(-f64::from(degrees).to_radians().tan(), 0.0));
                let run_glyphs = RunGlyphs {
                    font,
                    font_size,
                    atlas: atlas_for(font, glyph_cache),
                    skew,
                };
                let place = |g: &parley::layout::Glyph| glifo::Glyph {
                    id: g.id,
                    x: g.x + at.x as f32,
                    y: g.y + at.y as f32,
                };
                match selection_foreground {
                    None => run_glyphs.fill(scene, resources, glyphs.map(|g| place(&g))),
                    // 0.6.12 (P8): the glyphs the selection covers are drawn after the rest, in
                    // `selection_foreground`.
                    Some(foreground) => {
                        let (selected, rest): (Vec<_>, Vec<_>) = glyphs.partition(|g| {
                            selection_index.glyph_selected(
                                line_index,
                                g.x,
                                g.advance,
                                &mut rect_tests,
                            )
                        });
                        run_glyphs.fill(scene, resources, rest.iter().map(&place));
                        if !selected.is_empty() {
                            scene.set_paint(foreground);
                            run_glyphs.fill(scene, resources, selected.iter().map(&place));
                            // The next run with no color of its own is painted as before.
                            match &base {
                                Some((paint, _)) => scene.set_paint(paint.clone()),
                                None => scene.set_paint(at.color),
                            }
                        }
                    }
                }
                if rich {
                    paint_decorations(
                        scene,
                        &glyph_run,
                        at.x,
                        at.y,
                        at.color,
                        underline_walk.as_mut(),
                    );
                }
            }
        }
        if shaped {
            scene.reset_paint_transform();
        }
        if clipped {
            scene.pop_layer();
        }
        self.selection_rect_tests += rect_tests;
    }

    /// Shared by `draw_field` and `hit_test_position` (M18 Phase 1,
    /// §8, §10, §11.9, §11.10) -- both need the identical real `Layout`
    /// (same content/font fields, same line-break width) that paint
    /// derives its glyph/caret/selection geometry from and a real click
    /// resolves a byte offset against; building it once here means a
    /// hit-test can never silently drift from what was actually painted.
    #[allow(clippy::too_many_arguments)]
    fn build_field_layout(
        &mut self,
        content: &str,
        font_family: &str,
        font_weight: f32,
        font_size: f32,
        (letter_spacing, line_height, font_settings): (f32, Option<f32>, &FontSettings),
        max_width: f32,
        spans: &[TextSpan],
        boxes: &[FieldBox],
        brushes: &[(Range<usize>, Color)],
    ) -> parley::Layout<[u8; 4]> {
        self.field_builds += 1;
        self.shaped_bytes += content.len() as u64;
        let settings = (letter_spacing, line_height, font_settings);
        let tabs = font_settings
            .tabs
            .as_ref()
            .filter(|_| has_tab_marks(content));
        let mut layout = if let Some(tabs) = tabs {
            let (content, tabs_at) = unmark_tabs(content);
            let font = (font_family, font_weight, font_size);
            let mut space = self.field_runs("\u{A0}", font, settings, &[], &[], &[], &[]);
            space.break_all_lines(None);
            let mut natural = self.field_runs(&content, font, settings, spans, boxes, &[], &[]);
            natural.break_all_lines(None);
            let spacing = tab_spacing(
                &natural,
                &tabs_at,
                tabs,
                space.full_width(),
                letter_spacing,
                boxes,
            );
            self.field_runs(&content, font, settings, spans, boxes, brushes, &spacing)
        } else {
            let font = (font_family, font_weight, font_size);
            self.field_runs(content, font, settings, spans, boxes, brushes, &[])
        };
        layout.break_all_lines(Some(max_width));
        layout.align(Alignment::Start, AlignmentOptions::default());
        layout
    }

    /// `build_field_layout`'s one shaping pass, not yet broken into lines.
    #[allow(clippy::too_many_arguments)]
    fn field_runs(
        &mut self,
        content: &str,
        (font_family, font_weight, font_size): (&str, f32, f32),
        (letter_spacing, line_height, font_settings): (f32, Option<f32>, &FontSettings),
        spans: &[TextSpan],
        boxes: &[FieldBox],
        brushes: &[(Range<usize>, Color)],
        tabs: &[(usize, f32)],
    ) -> parley::Layout<[u8; 4]> {
        if self.system_fonts {
            self.script_fallbacks.vet(&mut self.font_cx, content);
        }
        let mut builder = self
            .layout_cx
            .ranged_builder(&mut self.font_cx, content, 1.0, true);
        let fallback = fonts::fallback_families();
        builder.push_default(StyleProperty::FontFamily(family_stack(
            font_family,
            &fallback,
        )));
        builder.push_default(StyleProperty::FontWeight(FontWeight::new(font_weight)));
        builder.push_default(StyleProperty::FontSize(font_size));
        if let Some(ratio) = line_height {
            builder.push_default(StyleProperty::LineHeight(
                parley::LineHeight::FontSizeRelative(ratio),
            ));
        }
        if letter_spacing != 0.0 {
            builder.push_default(StyleProperty::LetterSpacing(letter_spacing));
        }
        push_default_font_settings(&mut builder, font_settings);
        // The colors the glyph runs carry (`draw_field` paints with them): no shaping input, as
        // `shape_text` pushes them, so a text input shaped here can be the one it paints.
        for (range, color) in brushes {
            if let Some(range) = usable_range(content, range) {
                builder.push(StyleProperty::Brush(brush_of(*color)), range);
            }
        }
        // 0.6.17: a text input's `style_spans` (display offsets), so a bold range is as wide here
        // as where it is painted.
        push_span_styles(&mut builder, content, spans, &fallback);
        for b in boxes {
            if content.is_char_boundary(b.at) {
                builder.push_inline_box(b.inline_box(font_size));
            }
        }
        push_tab_spacing(&mut builder, content, tabs);
        builder.build(content)
    }

    /// `build_field_layout` through a small memo: the layout the arguments make, shared, built
    /// only when none of the last `FIELD_LAYOUT_MEMO` calls (and no more than
    /// `field_layout_cap` bytes of them) had the same ones. The key is every input of
    /// `build_field_layout`: the shaped text (the callers have folded it, substituted the
    /// whitespace or bullets and spliced a composition into it, so each of those is in it, and a
    /// composition's place is where it sits in it), family, weight, size, letter spacing, line
    /// height, the width it breaks at (a wrap, or none), the styled spans (colors, weights,
    /// italics, sizes, families, at their display offsets) and, for a caller that paints it, the
    /// colored ranges (`Brushes`); and the font set: the registry generation this renderer has
    /// synced to and its collection's tag. What `build_field_layout` does not take is fixed in it:
    /// the scale (1.0), the alignment (start), no tab width (`parley`'s own), no wrap switch (it
    /// breaks at `max_width`, which a caller that does not wrap sets to `f32::MAX`) and no
    /// ellipsis. A hit is the layout a fresh build would give; the comparison is `memcmp` of the
    /// text, not a hash of it. A brush is no shaping input (`parley` never splits or selects a
    /// font by it), so a caller that wants the geometry (`Brushes::Any`) takes whichever layout
    /// of the rest of the key it finds; one that paints (`Brushes::Exactly`) only one with its own
    /// colors.
    ///
    /// Used by the interactive paths (a drag in a long text asked for a full shape on every
    /// pointer move) and by `draw_field`, so a keystroke's geometry (the caret, the follow) and
    /// its paint are one shape, not two.
    ///
    /// The memo keeps the text of what it shaped, whether or not its input is still there, until
    /// newer layouts push it out (see `SharedFieldMemo`).
    #[cfg(test)]
    #[allow(clippy::too_many_arguments)]
    fn field_layout(
        &mut self,
        content: &str,
        font_family: &str,
        font_weight: f32,
        font_size: f32,
        spacing_and_line_height: (f32, Option<f32>, &FontSettings),
        max_width: f32,
        spans: &[TextSpan],
        boxes: &[FieldBox],
        brushes: Brushes<'_>,
    ) -> FieldLayout {
        self.field_layout_for(
            content,
            font_family,
            font_weight,
            font_size,
            spacing_and_line_height,
            max_width,
            spans,
            boxes,
            brushes,
            Want::Whole,
        )
    }

    /// `field_layout` for a caller that can use the shape `want` (one that asks `parley` itself
    /// wants one layout of the whole text, as `field_layout` gives).
    #[allow(clippy::too_many_arguments)]
    fn field_layout_for(
        &mut self,
        content: &str,
        font_family: &str,
        font_weight: f32,
        font_size: f32,
        spacing_and_line_height: (f32, Option<f32>, &FontSettings),
        max_width: f32,
        spans: &[TextSpan],
        boxes: &[FieldBox],
        brushes: Brushes<'_>,
        want: Want,
    ) -> FieldLayout {
        let entry = self.field_entry_for(
            content,
            font_family,
            font_weight,
            font_size,
            spacing_and_line_height,
            max_width,
            spans,
            boxes,
            brushes,
            want,
        );
        entry.layout.clone()
    }

    /// The layout of `content` as chunks of whole lines (see `FieldLayout`), each from the chunk
    /// memo or shaped. `content` is `chunkable_lines`, and `brushes` are its colors (offsets in
    /// `content`). The geometry is what shaping the text whole gives: a line feed ends a line in
    /// either, so no line, wrap or run reaches over a chunk's end, and a chunk is as tall as its
    /// rows (the empty row `parley` puts after a final line feed is the next chunk's first, or
    /// the text's last).
    #[allow(clippy::too_many_arguments)]
    fn chunk_layouts(
        &mut self,
        content: &str,
        font_family: &str,
        font_weight: f32,
        font_size: f32,
        (letter_spacing, line_height, font_settings): (f32, Option<f32>, &FontSettings),
        max_width: f32,
        spans: &[TextSpan],
        boxes: &[FieldBox],
        brushes: &[(Range<usize>, Color)],
        previous: Option<&Previous>,
    ) -> FieldLayout {
        self.chunk_epoch += 1;
        let epoch = self.chunk_epoch;
        // Where each chunk starts: the text, and after each line feed that is not its end.
        let mut starts = vec![0usize];
        starts.extend(
            content
                .match_indices('\n')
                .map(|(at, _)| at + 1)
                .filter(|&at| at < content.len()),
        );
        // The colors, cut at the chunks they cross and moved to be relative to them, in the order
        // they were given within each.
        let probed = self.mark();
        // The colors at the front and back of the list that the last build had the same (see
        // `Previous::brush_runs`) are not cut again: their pieces are its pieces.
        let runs = previous.map_or_else(BrushRuns::default, |p| p.brush_runs(brushes, &starts));
        let mut relative: Vec<ChunkBrush> = Vec::with_capacity(brushes.len());
        let mut brush_ends: Vec<u32> = Vec::with_capacity(brushes.len());
        if let (Some(previous), true) = (previous, runs.lead > 0) {
            relative
                .extend_from_slice(&previous.inputs.relative[..previous.pieces_before(runs.lead)]);
            brush_ends.extend_from_slice(&previous.inputs.brush_ends[..runs.lead]);
        }
        for (range, color) in &brushes[runs.lead..brushes.len() - runs.trail] {
            if let Some(range) = usable_range(content, range) {
                let counted = &self.phase_counts[1];
                counted.set(counted.get() + 1);
                let mut k = starts.partition_point(|&start| start <= range.start) - 1;
                while k < starts.len() && starts[k] < range.end {
                    let start = starts[k];
                    let end = starts.get(k + 1).copied().unwrap_or(content.len());
                    relative.push((
                        k,
                        range.start.max(start) - start..range.end.min(end) - start,
                        *color,
                    ));
                    k += 1;
                }
            }
            brush_ends.push(relative.len() as u32);
        }
        if let (Some(previous), true) = (previous, runs.trail > 0) {
            let first = previous.inputs.brush_ends.len() - runs.trail;
            let from = previous.pieces_before(first);
            let to = relative.len();
            relative.extend(
                previous.inputs.relative[from..]
                    .iter()
                    .map(|(k, range, color)| {
                        (k.wrapping_add_signed(runs.moved), range.clone(), *color)
                    }),
            );
            brush_ends.extend(
                previous.inputs.brush_ends[first..]
                    .iter()
                    .map(|&end| end - from as u32 + to as u32),
            );
        }
        self.add_phase(4, probed);
        // Spans come in text order, so this is sorted already, and sorting copies the list.
        let probed = self.mark();
        let ordered = relative.is_sorted_by_key(|(k, _, _)| *k);
        if !ordered {
            relative.sort_by_key(|(k, _, _)| *k);
        }
        self.add_phase(5, probed);
        // The styled ranges the same way: clamped as `push_span_styles` clamps them, and listed
        // under each chunk they touch.
        let clamp = |mut offset: usize| {
            offset = offset.min(content.len());
            while !content.is_char_boundary(offset) {
                offset -= 1;
            }
            offset
        };
        let probed = self.mark();
        let mut clamped = Vec::with_capacity(spans.len());
        let mut span_refs: Vec<(usize, usize)> = Vec::new();
        for (at, span) in spans.iter().enumerate() {
            let (from, to) = (clamp(span.start), clamp(span.end));
            clamped.push((from, to));
            if from >= to {
                continue;
            }
            let counted = &self.phase_counts[1];
            counted.set(counted.get() + 1);
            let mut k = starts.partition_point(|&start| start <= from) - 1;
            while k < starts.len() && starts[k] < to {
                span_refs.push((k, at));
                k += 1;
            }
        }
        if !span_refs.is_sorted_by_key(|(k, _)| *k) {
            span_refs.sort_by_key(|(k, _)| *k);
        }
        self.add_phase(6, probed);
        let probed_loop = self.mark();
        let mut next_span = 0;
        let mut chunks = Vec::with_capacity(starts.len());
        let (mut y, mut row0, mut width, mut full_width) = (0.0f64, 0usize, 0.0f32, 0.0f32);
        let mut next_brush = 0;
        let mut brush_at: Vec<u32> = Vec::with_capacity(starts.len() + 1);
        let mut span_at: Vec<u32> = Vec::with_capacity(starts.len() + 1);
        let mut hint = None;
        for (k, &start) in starts.iter().enumerate() {
            let end = starts.get(k + 1).copied().unwrap_or(content.len());
            let text = &content[start..end];
            let from = next_brush;
            while next_brush < relative.len() && relative[next_brush].0 == k {
                next_brush += 1;
            }
            let mine = &relative[from..next_brush];
            let first_span = next_span;
            brush_at.push(from as u32);
            span_at.push(first_span as u32);
            while next_span < span_refs.len() && span_refs[next_span].0 == k {
                next_span += 1;
            }
            let mine_spans = ChunkSpans {
                all: spans,
                clamped: &clamped,
                refs: &span_refs[first_span..next_span],
                start,
                end,
            };
            let key = FieldKey {
                generation: self.font_generation,
                fonts: self.font_tag,
                content: text,
                font_family,
                font_weight,
                font_size,
                letter_spacing,
                line_height,
                font_settings,
                max_width,
                spans: &[],
                boxes: &[],
            };
            let first_box = boxes.partition_point(|b| b.at < start);
            let chunk_boxes: Vec<FieldBox> = boxes[first_box..]
                .iter()
                .take_while(|b| b.at < end)
                .map(|b| FieldBox {
                    at: b.at - start,
                    ..*b
                })
                .collect();
            let key = FieldKey {
                boxes: &chunk_boxes,
                ..key
            };
            // A chunk of the last build of this text, with every input the same (checked, not
            // assumed: its text, colors and styled ranges), is the same layout: no hash, no memo.
            let reused = previous.and_then(|previous| {
                previous.reuse(
                    hint,
                    &[start, shifted_start(start, previous.delta)],
                    text,
                    mine,
                    &mine_spans,
                )
            });
            hint = reused.as_ref().map(|reused| reused.at + 1);
            let last = k + 1 == starts.len();
            let mut known_height = None;
            let hash;
            let found = if let Some(reused) = reused {
                hash = 0;
                self.chunk_reuses += 1;
                if reused.last == last {
                    known_height = Some(reused.height);
                }
                Some((reused.layout, reused.sigs))
            } else {
                let probed_hash = self.mark();
                hash = chunk_hash(&key, mine, &mine_spans);
                self.add_phase(12, probed_hash);
                let probed_match = self.mark();
                let compared = &self.phase_counts[0];
                let found = self.chunk_memo.get_mut(&hash).and_then(|bucket| {
                    bucket
                        .iter_mut()
                        .find(|e| {
                            compared.set(compared.get() + 1);
                            e.matches(&key, mine, &mine_spans)
                        })
                        .map(|e| {
                            e.used = epoch;
                            (Arc::clone(&e.layout), Arc::clone(&e.sigs))
                        })
                });
                self.add_phase(13, probed_match);
                found
            };
            let (layout, sigs) = match found {
                Some(found) => found,
                None => {
                    let probed = self.mark();
                    self.chunk_shapes += 1;
                    let colors: Vec<(Range<usize>, Color)> = mine
                        .iter()
                        .map(|(_, range, color)| (range.clone(), *color))
                        .collect();
                    let sigs = Arc::<ChunkSigs>::default();
                    let relative_spans: Vec<TextSpan> = mine_spans
                        .relative()
                        .map(|(span, start, end)| TextSpan {
                            start,
                            end,
                            ..span.clone()
                        })
                        .collect();
                    let layout = Arc::new(self.build_field_layout(
                        text,
                        font_family,
                        font_weight,
                        font_size,
                        (letter_spacing, line_height, font_settings),
                        max_width,
                        &relative_spans,
                        &chunk_boxes,
                        &colors,
                    ));
                    self.chunk_memo.entry(hash).or_default().push(ChunkEntry {
                        generation: self.font_generation,
                        fonts: self.font_tag,
                        text: text.to_string(),
                        font_family: font_family.to_string(),
                        font_weight,
                        font_size,
                        letter_spacing,
                        font_settings: font_settings.clone(),
                        line_height,
                        max_width,
                        brushes: colors,
                        spans: relative_spans,
                        boxes: chunk_boxes.clone(),
                        layout: Arc::clone(&layout),
                        sigs: Arc::clone(&sigs),
                        used: epoch,
                    });
                    self.chunk_count += 1;
                    self.add_phase(8, probed);
                    (layout, sigs)
                }
            };
            let rows = if text.ends_with('\n') && !last {
                layout.len().saturating_sub(1)
            } else {
                layout.len()
            };
            // Where the next chunk starts: below the line heights of the rows shown, not the
            // layout's height (after a final line feed `parley` counts the empty row it puts
            // there, which is the next chunk's first). The last chunk's is `parley`'s own.
            let height: f64 = if let Some(height) = known_height {
                height
            } else if last {
                f64::from(layout.height())
            } else {
                layout
                    .lines()
                    .take(rows)
                    .map(|line| f64::from(line.metrics().line_height))
                    .sum()
            };
            width = width.max(layout.width());
            full_width = full_width.max(layout.full_width());
            // Its top, exactly: the whole pixel each row is at is worked out from it (`ChunkRef::rows`).
            chunks.push(Chunk {
                layout,
                start,
                y,
                row0,
                rows,
                height,
                sigs,
            });
            y += height;
            row0 += rows;
        }
        brush_at.push(relative.len() as u32);
        span_at.push(span_refs.len() as u32);
        self.add_phase(7, probed_loop);
        if self.chunk_count > FIELD_CHUNK_MEMO {
            // The chunks of the last few builds stay (a text and the one it is edited to); an
            // older one has no text that asks for it.
            let oldest = epoch.saturating_sub(8);
            self.chunk_memo.retain(|_, bucket| {
                bucket.retain(|e| e.used >= oldest);
                !bucket.is_empty()
            });
            self.chunk_count = self.chunk_memo.values().map(Vec::len).sum();
        }
        FieldLayout(Arc::new(FieldLayoutData {
            chunks,
            width,
            full_width,
            height: y as f32,
            rows: row0,
            inputs: Some(Arc::new(ChunkInputs {
                relative,
                clamped,
                span_refs,
                brush_at,
                span_at,
                brush_ends: if ordered { brush_ends } else { Vec::new() },
                ordered,
            })),
            rows_kept: OnceLock::new(),
        }))
    }

    /// The memoized chunked layout of the text nearest this one under the same shaping inputs, if
    /// most of the two texts is the same (its start and end), for `chunk_layouts` to take the
    /// chunks it can from. A choice only: every chunk taken is checked (`Previous::reuse`).
    fn previous_build(
        &self,
        content: &str,
        font_family: &str,
        (font_weight, font_size, letter_spacing, line_height): (f32, f32, f32, Option<f32>),
        font_settings: &FontSettings,
        max_width: f32,
        boxes: &[FieldBox],
    ) -> Option<Previous> {
        if !boxes.is_empty() {
            return None;
        }
        let candidates: Vec<Arc<FieldLayoutEntry>> = self
            .field_memo
            .lock()
            .iter()
            .filter(|e| {
                e.generation == self.font_generation
                    && e.fonts == self.font_tag
                    && e.boxes.is_empty()
                    && e.max_width == max_width
                    && e.font_size == font_size
                    && e.font_weight == font_weight
                    && e.letter_spacing == letter_spacing
                    && e.line_height == line_height
                    && e.font_settings == *font_settings
                    && e.font_family == font_family
                    && !e.layout.is_whole()
                    && e.layout.0.inputs.is_some()
            })
            .cloned()
            .collect();
        let new = content.as_bytes();
        let (best, (prefix, suffix)) = candidates
            .into_iter()
            .map(|entry| {
                let old = entry.content.as_bytes();
                let prefix = common_prefix(old, new);
                let suffix = common_suffix(old, new, old.len().min(new.len()) - prefix);
                (entry, (prefix, suffix))
            })
            .max_by_key(|(_, (prefix, suffix))| prefix + suffix)?;
        if (prefix + suffix) * 2 < new.len() {
            return None;
        }
        let inputs = Arc::clone(best.layout.0.inputs.as_ref()?);
        let delta = new.len() as isize - best.content.len() as isize;
        Some(Previous {
            entry: best,
            inputs,
            delta,
            prefix,
            suffix,
        })
    }

    /// `field_layout`, as the entry (key and layout) so that a painting node can keep it, for a
    /// caller that can use the shape `want`. A long plain text asked for as
    /// `Want::Chunks` is shaped as chunks of lines (`chunk_layouts`): the entry is still the one
    /// of the whole text, so a keystroke's layout is still what the paint after it finds.
    #[allow(clippy::too_many_arguments)]
    fn field_entry_for(
        &mut self,
        content: &str,
        font_family: &str,
        font_weight: f32,
        font_size: f32,
        (letter_spacing, line_height, font_settings): (f32, Option<f32>, &FontSettings),
        max_width: f32,
        spans: &[TextSpan],
        boxes: &[FieldBox],
        brushes: Brushes<'_>,
        want: Want,
    ) -> Arc<FieldLayoutEntry> {
        let key = FieldKey {
            generation: self.font_generation,
            fonts: self.font_tag,
            content,
            font_family,
            font_weight,
            font_size,
            letter_spacing,
            line_height,
            font_settings,
            max_width,
            spans,
            boxes,
        };
        let wanted = match &brushes {
            Brushes::Any(_) => None,
            Brushes::Exactly(colors) => Some(*colors),
        };
        let hit = {
            let mut memo = self.field_memo.lock();
            memo.iter()
                .position(|e| e.serves(want) && e.matches(&key, wanted))
                .map(|at| {
                    let entry = memo.remove(at);
                    memo.insert(0, Arc::clone(&entry));
                    entry
                })
        };
        if let Some(entry) = hit {
            self.field_memo_hits += 1;
            return entry;
        }
        self.field_shapes += 1;
        // Shaped, and its entry made (the copies of the key), with no lock held: the lock is the
        // one every window and shaper takes each frame.
        let probed = self.mark();
        let colors = match brushes {
            Brushes::Any(colors) => colors(),
            Brushes::Exactly(colors) => colors.to_vec(),
        };
        self.add_phase(10, probed);
        let settings = (letter_spacing, line_height, font_settings);
        let layout =
            if want == Want::Chunks && chunkable_spans(spans) && chunkable_lines(content).is_some()
            {
                let builds = self.field_builds;
                let started = std::time::Instant::now();
                let probed = self.mark();
                let previous = if self.incremental_chunks {
                    self.previous_build(
                        content,
                        font_family,
                        (font_weight, font_size, letter_spacing, line_height),
                        font_settings,
                        max_width,
                        boxes,
                    )
                } else {
                    None
                };
                let layout = self.chunk_layouts(
                    content,
                    font_family,
                    font_weight,
                    font_size,
                    settings,
                    max_width,
                    spans,
                    boxes,
                    &colors,
                    previous.as_ref(),
                );
                self.add_phase(3, probed);
                // One input shaped, however many chunks it took (`chunk_shapes` counts those).
                self.field_builds = builds + 1;
                self.chunk_ns
                    .set(self.chunk_ns.get() + started.elapsed().as_nanos() as u64);
                layout
            } else {
                FieldLayout::new(self.build_field_layout(
                    content,
                    font_family,
                    font_weight,
                    font_size,
                    settings,
                    max_width,
                    spans,
                    boxes,
                    &colors,
                ))
            };
        let probed = self.mark();
        let entry = Arc::new(FieldLayoutEntry {
            generation: key.generation,
            fonts: key.fonts,
            bytes: field_memo_bytes(content.len(), spans.len(), colors.len())
                + std::mem::size_of_val(boxes)
                + layout.inputs_bytes(),
            content: content.to_string(),
            font_family: font_family.to_string(),
            font_weight,
            font_size,
            letter_spacing,
            font_settings: font_settings.clone(),
            line_height,
            max_width,
            spans: spans.to_vec(),
            boxes: boxes.to_vec(),
            brushes: colors,
            layout,
        });
        self.add_phase(9, probed);
        let mut memo = self.field_memo.lock();
        // Another renderer may have shaped the same meanwhile: one entry, the one already there.
        if let Some(at) = memo
            .iter()
            .position(|e| e.serves(want) && e.matches(&key, Some(&entry.brushes)))
        {
            let existing = memo.remove(at);
            memo.insert(0, Arc::clone(&existing));
            return existing;
        }
        memo.insert(0, Arc::clone(&entry));
        // Over a limit: the least recently used go. A layout over the byte cap on its own (a text
        // of many thousands of lines) is kept too, the most recent such one, outside the budget of
        // the others: without it every caller that asks for the geometry (the caret, a click, the
        // follow step) shaped the whole text again, and only the painting node's pin held it.
        let (cap, mut total, mut small, mut big) = (self.field_layout_cap, 0, 0, false);
        memo.retain(|e| {
            if e.bytes > cap {
                !std::mem::replace(&mut big, true)
            } else {
                total += e.bytes;
                small += 1;
                small <= FIELD_LAYOUT_MEMO && total <= cap
            }
        });
        entry
    }

    /// M18 Phase 1 (§8, §10, §11.9, §11.10): the real per-glyph-shaping
    /// half of click-to-position -- `engine-core` has no visibility into
    /// `parley` at all (§4), so it cannot itself turn a click point into
    /// a byte offset; this is the one place that real answer can be
    /// computed, using the exact same `Layout` `draw_field` paints from.
    ///
    /// **Deliberate scope simplification, stated in `PLAN.md`:** hit-
    /// tests against `state.content` alone, ignoring an active
    /// `preedit` (M17 Phase 2) -- a real click landing mid-composition
    /// is a genuine corner case `winit`'s own real behavior already
    /// keeps rare (composing and plain pointer/keyboard input aren't
    /// coordinated here), out of this phase's stated scope.
    ///
    /// `point` is in the same local coordinate space `at.x`/`at.y`
    /// place the field's own painted origin at -- the caller (`engine-
    /// py`'s `on_input` closure) is expected to pass `Tree::
    /// hit_test_local`'s own already-transform-aware local point, not a
    /// raw window-space one.
    pub fn hit_test_position(
        &mut self,
        state: &TextFieldState,
        at: TextPlacement,
        point: Point,
    ) -> usize {
        // M31 Phase 5 (§5, §8) then M31 Phase 3 (§5, §8): a real click
        // resolves against whatever is actually *painted* -- folded
        // ranges collapsed to a marker, then whitespace substituted on
        // top of that -- so the layout built here must match the
        // identical real chain `draw_field` builds, and the real
        // display-space byte offset `Cursor::from_point` returns has
        // to be mapped back through *both* steps, in reverse order,
        // into `state.content`'s own real byte space before this
        // returns it.
        let marker = marker_of(state);
        let shown = state.shown_content();
        let folded_content = elide_folded_ranges(&shown, &state.folded_ranges, marker);
        // M67 (§8): `Cow` rather than `String` -- when `folded_content`
        // is already `Cow::Borrowed` (nothing folded, the common real
        // case), `.clone()` in the `!show_whitespace` branch is a
        // cheap reference copy, not a real allocation.
        let glyphs = Glyphs::of(state);
        let content: Cow<'_, str> = if glyphs.active() {
            Cow::Owned(substitute(&folded_content, glyphs))
        } else {
            folded_content.clone()
        };
        let spans = self.span_cache.get(
            state,
            state.folded_ranges.is_empty() && !glyphs.active(),
            || {
                field_text_spans(state, true, || {
                    let map = DisplayMap::new(
                        state.content.len(),
                        &state.folded_ranges,
                        marker,
                        Cow::Borrowed(&*folded_content),
                        glyphs,
                    );
                    move |offset, _| map.map(offset)
                })
            },
        );
        // Display offsets of the syntax colors, if there are any, for a layout that has to be
        // built: the ones `draw_field` paints it with, so painting takes this layout.
        let brushes = || {
            if state.syntax_spans.is_empty() {
                return Vec::new();
            }
            let map = DisplayMap::new(
                state.content.len(),
                &state.folded_ranges,
                marker,
                Cow::Borrowed(&*folded_content),
                glyphs,
            );
            display_syntax_spans(state, |offset| map.map(offset))
        };
        let want = if state.folded_ranges.is_empty() {
            Want::Chunks
        } else {
            Want::Whole
        };
        let max_width = field_max_width(state, at.max_width);
        let boxes = field_boxes(state, None, max_width, |offset| {
            DisplayMap::new(
                state.content.len(),
                &state.folded_ranges,
                marker,
                Cow::Borrowed(&*folded_content),
                glyphs,
            )
            .map(offset)
        });
        let layout = self.field_layout_for(
            &content,
            &state.font_family,
            state.font_weight,
            state.font_size,
            (
                state.letter_spacing,
                state.line_height,
                &state.font_settings,
            ),
            max_width,
            &spans,
            &boxes,
            Brushes::Any(&brushes),
            want,
        );
        let at = aligned_field(at, state, layout.width(), layout.height());
        let display_offset =
            layout
                .shown()
                .click(&content, (point.x - at.x) as f32, (point.y - at.y) as f32);
        let folded_offset = if glyphs.active() {
            from_display_offset(&folded_content, display_offset, glyphs)
        } else {
            display_offset
        };
        from_display_offset_folded(
            state.content.len(),
            &state.folded_ranges,
            marker,
            folded_offset,
        )
    }

    /// 0.5.4 (#112): the byte offset in a text node's content nearest `point`,
    /// a local point in the node, resolved against the layout the node paints
    /// (`draw`): how a press or drag in selectable text finds its place.
    pub fn hit_test_text(
        &mut self,
        node_id: NodeId,
        state: &TextState,
        at: TextPlacement,
        point: Point,
    ) -> usize {
        if let Some((shown, glyphs)) = tabbed(state) {
            let offset = self.hit_test_text(node_id, &shown, at, point);
            return from_display_offset(&state.content, offset, glyphs);
        }
        let (layout, at) = self.static_layout(node_id, state, at);
        click_offset(
            layout,
            &state.content,
            (point.x - at.x) as f32,
            (point.y - at.y) as f32,
        )
    }

    /// 0.5.4 (#131): the layout `draw` paints for a static text node, for the
    /// point queries below.
    fn static_layout(
        &mut self,
        node_id: NodeId,
        state: &TextState,
        at: TextPlacement,
    ) -> (&parley::Layout<[u8; 4]>, TextPlacement) {
        let layout = self.shaped_layout(
            node_id,
            &state.content,
            &state.font_family,
            state.font_weight,
            state.font_size,
            at.max_width,
            effective_align(state),
            state.line_height,
            &[],
            &state.options,
        );
        let at = aligned(
            at,
            state.options.vertical_align,
            visible_height(layout, &state.options),
        );
        (layout, at)
    }

    /// 0.5.4 (#131): the byte offset of the character *under* `point` (a local
    /// point in the node), or `None` when the point is past the text. Unlike
    /// `hit_test_text`, which returns the nearest caret position (the right
    /// half of a character is the offset after it), this is for asking what was
    /// clicked: a link's last character.
    pub fn text_offset_under(
        &mut self,
        node_id: NodeId,
        state: &TextState,
        at: TextPlacement,
        point: Point,
    ) -> Option<usize> {
        if let Some((shown, glyphs)) = tabbed(state) {
            let offset = self.text_offset_under(node_id, &shown, at, point)?;
            return Some(snap_display_offset(&state.content, offset, glyphs, false));
        }
        let (layout, at) = self.static_layout(node_id, state, at);
        let (x, y) = ((point.x - at.x) as f32, (point.y - at.y) as f32);
        if x < 0.0 || y < 0.0 || y > layout.height() {
            return None;
        }
        let (cluster, _) = parley::Cluster::from_point(layout, x, y)?;
        // `from_point` clamps to the nearest cluster on the line; past the
        // end of the line is not "on" it.
        let line = cluster.path().line(layout)?;
        (x <= line.metrics().offset + line.metrics().advance)
            .then(|| grapheme_start(&state.content, cluster.text_range().start))
    }

    /// 0.5.4 (#153): the shown lines of a static text node, with where each
    /// character sits, for its accessibility runs. Coordinates are in the node
    /// (`at` included). Each character's place is where it is drawn; the stretches that run
    /// right to left are listed in `AccessLine::rtl`.
    pub fn access_lines(
        &mut self,
        node_id: NodeId,
        state: &TextState,
        at: TextPlacement,
    ) -> Vec<engine_core::AccessLine> {
        if let Some((shown, glyphs)) = tabbed(state) {
            let lines = self.access_lines(node_id, &shown, at);
            return collapse_tabs(lines, &state.content, glyphs);
        }
        // The lines follow from the shaped layout and where it is placed; when
        // neither has changed since they were last made, they are the same.
        let (_, at) = self.static_layout(node_id, state, at);
        let built = self.layout_cache.get(&node_id).map_or(0, |c| c.built);
        let key = (built, at.x.to_bits(), at.y.to_bits());
        if let Some((cached, lines)) = self.access_cache.get(&node_id)
            && *cached == key
        {
            return lines.clone();
        }
        self.access_builds += 1;
        let lines = self.build_access_lines(node_id, state, &at);
        self.access_cache.insert(node_id, (key, lines.clone()));
        lines
    }

    fn build_access_lines(
        &mut self,
        node_id: NodeId,
        state: &TextState,
        at: &TextPlacement,
    ) -> Vec<engine_core::AccessLine> {
        let (layout, _) = self.static_layout(node_id, state, *at);
        let shown = visible_lines(layout, &state.options);
        shaped_access_lines(layout, &state.content, shown, at, &[], 0)
    }

    /// 0.5.4 (#154): where the selection's moving end goes when moved `delta`
    /// lines (negative up) in a static text node, keeping the horizontal place
    /// it was at: the new byte offset. At the first or last line it goes to that
    /// line's start or end.
    pub fn move_focus_lines(
        &mut self,
        node_id: NodeId,
        state: &TextState,
        at: TextPlacement,
        anchor: usize,
        focus: usize,
        delta: isize,
    ) -> usize {
        if let Some((shown, glyphs)) = tabbed(state) {
            let (anchor, focus) = (
                to_display_offset(&state.content, anchor, glyphs),
                to_display_offset(&state.content, focus, glyphs),
            );
            let offset = self.move_focus_lines(node_id, &shown, at, anchor, focus, delta);
            return from_display_offset(&state.content, offset, glyphs);
        }
        let (layout, _) = self.static_layout(node_id, state, at);
        let len = state.content.len();
        let cursor = |offset: usize| {
            let mut offset = offset.min(len);
            while !state.content.is_char_boundary(offset) {
                offset -= 1;
            }
            Cursor::from_byte_index(layout, offset, Affinity::Downstream)
        };
        Selection::new(cursor(anchor), cursor(focus))
            .move_lines(layout, delta, true)
            .focus()
            .index()
    }

    /// 0.5.4 (#131): the bytes of the word (`lines == false`) or the visual
    /// line (`lines == true`) at `point`, for a double or triple click.
    pub fn text_range_at(
        &mut self,
        node_id: NodeId,
        state: &TextState,
        at: TextPlacement,
        point: Point,
        line: bool,
    ) -> (usize, usize) {
        if let Some((shown, glyphs)) = tabbed(state) {
            // A tab is one unit: a range that touches it takes all of it.
            let (start, end) = self.text_range_at(node_id, &shown, at, point, line);
            return (
                snap_display_offset(&state.content, start, glyphs, false),
                snap_display_offset(&state.content, end, glyphs, true),
            );
        }
        let (layout, at) = self.static_layout(node_id, state, at);
        let (x, y) = ((point.x - at.x) as f32, (point.y - at.y) as f32);
        let selection = if line {
            Selection::line_from_point(layout, x, y)
        } else {
            Selection::word_from_point(layout, x, y)
        };
        let range = selection.text_range();
        (range.start, range.end)
    }

    /// M15 Phase 1 (§5, §16.7): `draw`'s own real editable-field
    /// sibling -- builds the identical kind of `Layout` `draw` does
    /// (same content/font fields, `TextFieldState` mirrors `TextState`
    /// exactly for this reason), but from that *one* `Layout` also
    /// derives real caret/selection-highlight paint geometry via
    /// `parley::{Cursor, Selection}` -- not a second, disconnected
    /// measurement, so the geometry always lines up with the glyphs
    /// actually painted. Stacking order: selection highlight
    /// first (behind text), then glyphs, then the caret last (on top)
    /// -- the same order any real text editor paints these three
    /// layers in. The caret and the highlight both derive from
    /// `at.color` (`engine-render` has no design system, §4). `node_id`
    /// keys the same per-node shaping cache `draw` uses -- see its own
    /// doc comment; keyed on `display_content` (below), so an active
    /// IME composition -- which changes what's displayed every
    /// keystroke -- still reshapes exactly when it should.
    pub fn draw_field(
        &mut self,
        scene: &mut Scene,
        resources: &mut Resources,
        state: &TextFieldState,
        at: TextPlacement,
        show_caret: bool,
        node_id: NodeId,
    ) {
        let colors = FieldColors::from_tint(state, at.color);
        self.draw_field_with(scene, resources, state, at, show_caret, node_id, colors);
    }

    /// 0.6.11: `draw_field` with the placeholder, caret and selection colors given, for a
    /// field whose colors the window's scheme decides (`FieldColors::from_scheme`).
    /// `at.color` is the text.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_field_with(
        &mut self,
        scene: &mut Scene,
        resources: &mut Resources,
        state: &TextFieldState,
        at: TextPlacement,
        show_caret: bool,
        node_id: NodeId,
        colors: FieldColors,
    ) {
        self.draw_field_clipped(
            scene, resources, state, at, show_caret, node_id, colors, None,
        );
    }

    /// `draw_field_with` for a field the caller paints inside a clip: `clip_y` is the spans of
    /// the clip, each a top, a bottom, a left and a right in the scene's coordinates (what `at.y`
    /// and `at.x` are in). The lines whose glyphs, decorations and selection highlight lie wholly
    /// outside every span, a line's height of margin aside, are not put in the scene, and in a
    /// line only the runs and glyphs that reach a span that reaches the line; `None` paints
    /// everything.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_field_clipped(
        &mut self,
        scene: &mut Scene,
        resources: &mut Resources,
        state: &TextFieldState,
        at: TextPlacement,
        show_caret: bool,
        node_id: NodeId,
        colors: FieldColors,
        clip_y: Option<&[(f64, f64, f64, f64)]>,
    ) {
        // M17 Phase 2 (§8): a real, in-progress IME composition is
        // spliced into the *displayed* text at `cursor` -- purely for
        // painting, `state.content` itself stays uncommitted the whole
        // time (`TextFieldState.preedit`'s own doc comment). Real IME
        // caret behavior: while composing, the caret sits at the end of
        // the in-progress composition, not at the real, frozen `cursor`
        // underneath it.
        // M67 (§8): `preedit_display` only ever holds a real value in
        // the real-preedit arm -- the old `_ => (state.content.clone(),
        // ...)` placeholder was a real, wasted full-content clone,
        // unconditionally discarded a few lines below the instant
        // `preedit_range.is_none()` (exactly this arm's own condition)
        // -- found and adversarially verified by a `/review-project`
        // pass.
        let (preedit_display, preedit_range, caret_at) = match &state.preedit {
            Some(preedit) if !preedit.is_empty() => {
                let mut combined = state.shown_content().into_owned();
                combined.insert_str(state.cursor, preedit);
                let end = state.cursor + preedit.len();
                (Some(combined), Some(state.cursor..end), end)
            }
            _ => (None, None, state.cursor),
        };

        // M31 Phase 5 (§5, §8) then M31 Phase 3 (§5, §8): two real,
        // paint-only transforms, chained in this order -- content
        // folding first (collapsing whole real byte ranges to one
        // marker), then visible whitespace glyphs on whatever real
        // text that folding left behind. Both are skipped while a
        // real preedit is active (a vanishingly rare combination in
        // practice; the preedit splice above keeps its own already-
        // correct byte offsets untouched in that case). Each real
        // offset used below to query the final `layout` has to be
        // mapped through *both* steps, in the same order, or cursor/
        // selection/caret/spans would silently desync from what's
        // actually painted.
        let marker = marker_of(state);
        let shown = state.shown_content();
        let folded_content = elide_folded_ranges(&shown, &state.folded_ranges, marker);
        let glyphs = Glyphs::of(state);
        let map = DisplayMap::new(
            state.content.len(),
            &state.folded_ranges,
            marker,
            Cow::Borrowed(&*folded_content),
            glyphs,
        );
        let to_display = |offset: usize| -> usize {
            if preedit_range.is_some() {
                return offset;
            }
            map.map(offset)
        };

        // M67 (§8): `Cow` rather than `String` -- when `folded_content`
        // is already `Cow::Borrowed` (nothing folded, the common real
        // case), `.clone()` in the no-preedit/`!show_whitespace` branch
        // is a cheap reference copy, not a real allocation.
        let display_content: Cow<'_, str> = match preedit_display {
            Some(combined) => Cow::Owned(combined),
            None => {
                if glyphs.active() {
                    Cow::Owned(substitute(&folded_content, glyphs))
                } else {
                    folded_content.clone()
                }
            }
        };

        let cursor_for_layout = to_display(state.cursor);
        let anchor_for_layout = state.selection_anchor.map(to_display);
        let caret_at = to_display(caret_at);

        // M31 Phase 4 (§5, §8): the app's own real syntax spans,
        // remapped through the identical real chained offset map
        // whenever folding/whitespace substitution shifted `display_
        // content`'s own byte layout -- every real feature addressing
        // the same real `display_content` has to agree on its offsets.
        // F3: borrowed as they are when no mapping changes them: while a composition is
        // spliced in (`to_display` is then the identity), or with no folds and no substitution
        // and every span inside the text (the identity map clamps to the text's end).
        let spans_unchanged = preedit_range.is_some()
            || (map.is_identity()
                && state.syntax_spans.iter().all(|(range, _)| {
                    range.start <= state.content.len() && range.end <= state.content.len()
                }));
        let display_spans: Cow<'_, [(Range<usize>, Color)]> = if spans_unchanged {
            Cow::Borrowed(state.syntax_spans.as_slice())
        } else {
            self.display_span_maps += 2 * state.syntax_spans.len() as u64;
            Cow::Owned(
                state
                    .syntax_spans
                    .iter()
                    .map(|(range, color)| (to_display(range.start)..to_display(range.end), *color))
                    .collect(),
            )
        };

        // M95: an empty field shows its placeholder instead, in its own
        // color, with the caret at its start.
        let showing_placeholder =
            state.content.is_empty() && preedit_range.is_none() && !state.placeholder.is_empty();
        let (display_content, display_spans, text_color) = if showing_placeholder {
            let color = colors.placeholder;
            (
                Cow::Borrowed(state.placeholder.as_str()),
                Cow::Borrowed(&[][..]),
                color,
            )
        } else {
            (display_content, display_spans, at.color)
        };

        // #285: a single-line input with `overflow="ellipsis"` that is not being edited shows a
        // line cut to its box and ended with "…". The cut text is not `content`, so no
        // selection is drawn over it; there is no caret either (it is not focused).
        let ellipsize = !state.multiline
            && state.overflow == Some(engine_core::FieldOverflow::Ellipsis)
            && !show_caret
            && !showing_placeholder
            // The cut text is shaped again, where an inline node's offset would not hold.
            && state.inline_nodes().is_empty();
        // 0.6.17: `style_spans` and the fold marker's color as spans over the shaped text. Not on
        // the line cut with an ellipsis, which is shaped again from the cut text, where these
        // offsets would not hold.
        let field_spans = if showing_placeholder || ellipsize {
            Arc::new(Vec::new())
        } else {
            self.span_cache.get(
                state,
                preedit_range.is_none() && state.folded_ranges.is_empty() && !glyphs.active(),
                || {
                    field_text_spans(state, preedit_range.is_none(), || {
                        |offset: usize, starts: bool| match &preedit_range {
                            // The folds are not applied while composing; the composition is
                            // spliced in at the cursor, so what is after it moves by its length
                            // -- and a range that starts at the cursor starts after the
                            // composition, not with it.
                            Some(range)
                                if offset > state.cursor || (starts && offset == state.cursor) =>
                            {
                                offset + (range.end - range.start)
                            }
                            Some(_) => offset,
                            None => to_display(offset),
                        }
                    })
                },
            )
        };
        let ellipsis_options = TextOptions {
            wrap: false,
            ellipsis: true,
            letter_spacing: state.letter_spacing,
            font_settings: state.font_settings.clone(),
            ..TextOptions::default()
        };
        // The layout the interactive paths (the caret, a click, the rows) ask for is this one
        // when no line is cut for an ellipsis: the same text, style, width and colors give the
        // same `Layout`, so a keystroke is shaped once for both and the frame after it finds it
        // made. The node keeps (pins) the entry it painted from, so a frame of unchanged text
        // answers from the node, as the per-node cache did, and never depends on the shared memo
        // (a bounded LRU that a screen of many inputs would cycle through) still holding it; the
        // memo is asked only when the node's own is stale, and may serve what the geometry made.
        // (An ellipsis shapes the cut text again, in the per-node cache.)
        // R5b: a long plain text is held as chunks of lines (`FieldLayout`), so a keystroke shapes
        // the lines it touches. R5d: so does a selection (`Laid::selection_rects`). A composition
        // and folds are drawn by `parley`'s own geometry over one layout of the whole text.
        let want = if preedit_range.is_none() && state.folded_ranges.is_empty() {
            Want::Chunks
        } else {
            Want::Whole
        };
        let shared;
        let layout: Laid<'_> = if ellipsize {
            Laid::One(self.shaped_layout(
                node_id,
                &display_content,
                &state.font_family,
                state.font_weight,
                state.font_size,
                at.max_width,
                TextAlign::Start,
                // 0.6.11 (P3): the input's own `line_height` (`None`, the font's, by default).
                state.line_height,
                &display_spans,
                &ellipsis_options,
            ))
        } else {
            let max_width = field_max_width(state, at.max_width);
            let boxes = if showing_placeholder {
                Vec::new()
            } else {
                let preedit = preedit_range.as_ref().and(state.preedit.as_deref());
                field_boxes(state, preedit, max_width, to_display)
            };
            let key = FieldKey {
                generation: self.font_generation,
                fonts: self.font_tag,
                content: &display_content,
                font_family: &state.font_family,
                font_weight: state.font_weight,
                font_size: state.font_size,
                letter_spacing: state.letter_spacing,
                line_height: state.line_height,
                font_settings: &state.font_settings,
                max_width,
                spans: &field_spans,
                boxes: &boxes,
            };
            let pinned = self
                .field_pins
                .get(&node_id)
                .filter(|entry| entry.serves(want) && entry.matches(&key, Some(&display_spans)))
                .map(Arc::clone);
            shared = match pinned {
                Some(entry) => entry,
                None => {
                    let entry = self.field_entry_for(
                        &display_content,
                        &state.font_family,
                        state.font_weight,
                        state.font_size,
                        (
                            state.letter_spacing,
                            state.line_height,
                            &state.font_settings,
                        ),
                        max_width,
                        &field_spans,
                        &boxes,
                        Brushes::Exactly(&display_spans),
                        want,
                    );
                    self.field_pins.insert(node_id, Arc::clone(&entry));
                    entry
                }
            };
            shared.layout.shown()
        };
        let max_width_given = at.max_width;
        let at = aligned_field(at, state, layout.width(), layout.height());

        // Selection highlight, painted first (behind the glyphs below).
        // Real selection and a real active composition are mutually
        // exclusive in practice (an IME owns keyboard input entirely
        // while composing, confirmed via direct source read of
        // `winit::window::Window::set_ime_allowed`'s own doc comment),
        // so this stays keyed on `cursor_for_layout` unconditionally --
        // `state.cursor` itself, remapped through `to_display_offset`
        // whenever whitespace substitution is active (M31 Phase 3).
        let mut emitted: u64 = 0;
        let mut rows_emitted: u64 = 0;
        let mut runs_emitted: u64 = 0;
        let mut rect_tests: u64 = 0;
        let mut selected_rects: Vec<(usize, Rect)> = Vec::new();
        if let Some(anchor) = anchor_for_layout
            && anchor != cursor_for_layout
            && !ellipsize
        {
            scene.set_paint(colors.selection);
            // R5d: only the chunks that show in the clip.
            selected_rects = layout.selection_rects(anchor, cursor_for_layout, |top, bottom| {
                span_in_rows(at.y + top, at.y + bottom, clip_y)
            });
            for (_line, rect) in &selected_rects {
                if !span_in_rows(at.y + rect.y0, at.y + rect.y1, clip_y) {
                    continue;
                }
                // 0.6.12 (P8): rounded by `selection_radius`.
                fill_highlight(
                    scene,
                    *rect + peniko::kurbo::Vec2::new(at.x, at.y),
                    state.selection_radius,
                    true,
                );
            }
        }
        // 0.6.12 (P8): the glyphs the selection covers take `selection_foreground`.
        let selection_foreground = state
            .selection_foreground
            .filter(|_| !selected_rects.is_empty());
        let selection_index =
            build_selection_index(&selected_rects, selection_foreground.is_some());

        // The inline nodes' images, by the shaped offset of the box each is painted in.
        let images = if layout.has_boxes() {
            let preedit = preedit_range.as_ref().and(state.preedit.as_deref());
            field_box_nodes(
                state,
                preedit,
                field_max_width(state, max_width_given),
                to_display,
            )
        } else {
            Vec::new()
        };

        let mut underline_walk = UnderlineWalk::new(&field_spans);
        // The columns a row has to be painted in (R1d: a few, when the damage is a strip at one
        // side and a bar at the other).
        let mut reach: Vec<(f64, f64)> = Vec::new();
        for row in layout.rows() {
            let line_index = row.index;
            // The row is `row.offset` below where its chunk's own layout has it (0 for a whole one).
            let top = at.y + f64::from(row.offset);
            if !row_reach(
                at.y + f64::from(row.top()),
                at.y + f64::from(row.bottom()),
                clip_y,
                &mut reach,
            ) {
                continue;
            }
            rows_emitted += 1;
            if !images.is_empty() {
                // Over the selection highlight, which shows around and through the image.
                for placed in Laid::row_boxes(&row) {
                    let Ok(found) = images.binary_search_by_key(&placed.at, |(b, _)| b.at) else {
                        continue;
                    };
                    let rect = placed.rect + peniko::kurbo::Vec2::new(at.x, at.y);
                    paint_inline_image(scene, &images[found].1.image, rect, colors.images);
                }
            }
            for item in row.line.items() {
                let PositionedLayoutItem::GlyphRun(glyph_run) = item else {
                    continue;
                };
                let run = glyph_run.run();
                let font = run.font();
                let font_size = run.font_size();
                // R1b: a run that is wholly beside what the clip reaches in this row (a font
                // size of margin for what overhangs a glyph) is left out.
                let margin = f64::from(font_size);
                let run_left = at.x + f64::from(glyph_run.offset());
                let run_right = run_left + f64::from(glyph_run.advance());
                if !in_reach(&reach, run_left, run_right, margin) {
                    continue;
                }
                runs_emitted += 1;
                // M31 Phase 4 (§5, §8): real per-glyph syntax coloring
                // -- each real `parley::Glyph` (from `positioned_
                // glyphs()`) carries its own real `style_index` into
                // `layout.styles()`, confirmed via direct source read
                // (the identical real lookup `parley::Cluster::first_
                // style` itself does; no public per-run brush read-back
                // exists, so this reads it per-glyph instead). Batches
                // consecutive glyphs that resolve to the same real
                // color into one real `fill_glyphs` call -- mirrors the
                // identical real "background/glyph run" batching
                // `TextRenderer::draw_terminal` already uses, not one
                // draw call per glyph.
                let styles = row.chunk.layout.styles();
                // 0.6.17: an italic range with no italic face is slanted, as in a text node.
                let run_glyphs = RunGlyphs {
                    font,
                    font_size,
                    atlas: atlas_for(font, false),
                    skew: run
                        .synthesis()
                        .skew()
                        .map(|degrees| Affine::skew(-f64::from(degrees).to_radians().tan(), 0.0)),
                };
                let mut batch: Vec<glifo::Glyph> = Vec::new();
                let mut batch_color = text_color;
                for g in glyph_run.positioned_glyphs() {
                    let glyph_left = at.x + f64::from(g.x);
                    if !in_reach(
                        &reach,
                        glyph_left,
                        glyph_left + f64::from(g.advance),
                        margin,
                    ) {
                        continue;
                    }
                    emitted += 1;
                    let color = match selection_foreground {
                        Some(foreground)
                            if selection_index.glyph_selected(
                                line_index,
                                g.x,
                                g.advance,
                                &mut rect_tests,
                            ) =>
                        {
                            foreground
                        }
                        _ => resolve_brush(styles[g.style_index as usize].brush, text_color),
                    };
                    if !batch.is_empty() && color != batch_color {
                        scene.set_paint(batch_color);
                        run_glyphs.fill(scene, resources, std::mem::take(&mut batch).into_iter());
                    }
                    batch_color = color;
                    batch.push(glifo::Glyph {
                        id: g.id,
                        x: g.x + at.x as f32,
                        y: g.y + top as f32,
                    });
                }
                if !batch.is_empty() {
                    scene.set_paint(batch_color);
                    run_glyphs.fill(scene, resources, batch.into_iter());
                }
                // 0.6.17: the underline and strikethrough a `style_spans` range asks for (a run
                // with none draws nothing).
                let run_color = resolve_brush(glyph_run.style().brush, text_color);
                paint_decorations(
                    scene,
                    &glyph_run,
                    at.x,
                    top,
                    run_color,
                    underline_walk.as_mut(),
                );
            }
        }

        // M17 Phase 2 (§8): a real preedit underline, painted on top of
        // the glyphs above (a composition preview is visually "live" the
        // same way a caret is) -- reuses the identical `Selection::
        // geometry` mechanism the selection highlight above already
        // does, since a `[start, end)` byte range's own real geometry
        // is the same shape either way; only a thin line at each rect's
        // own bottom edge, not a fill.
        if let Some(range) = preedit_range
            && let Some(whole) = layout.whole()
        {
            let start_cursor = Cursor::from_byte_index(whole, range.start, Affinity::Downstream);
            let end_cursor = Cursor::from_byte_index(whole, range.end, Affinity::Downstream);
            let preedit_selection = Selection::new(start_cursor, end_cursor);
            scene.set_paint(at.color);
            for (_line, bounds) in selection_rects(whole, &preedit_selection) {
                let underline = Rect::new(
                    bounds.x0 + at.x,
                    bounds.y1 + at.y - 1.0,
                    bounds.x1 + at.x,
                    bounds.y1 + at.y,
                );
                scene.fill_path(&underline.to_path(0.1));
            }
        }

        // Caret, painted last (on top of everything above) -- only when
        // this field is the `Tree`'s own real, live focused node
        // (`draw_own`'s own real caller decides `show_caret`).
        // `caret_at` is the real, in-progress composition's own end
        // while a preedit is active, `state.cursor` otherwise.
        // 0.5.6 (#165): `caret_visible` hides it for a framework that draws its
        // own, `caret_on` is the blink's phase, and the shape is a bar, a box
        // over the next character, or a line under it.
        if show_caret && state.caret_visible {
            let width = state.caret_width.max(0.0);
            let bar = layout.caret(caret_at, caret_affinity(state), width);
            let width = f64::from(width);
            let next_width = {
                let text: &str = &display_content;
                let advance = text
                    .get(caret_at..)
                    .and_then(|rest| rest.chars().next())
                    .and_then(|c| {
                        let after =
                            layout.caret(caret_at + c.len_utf8(), Affinity::Downstream, 0.0);
                        // Only if the next character is on the same line.
                        ((after.y0 - bar.y0).abs() < 1.0 && after.x0 > bar.x0)
                            .then_some(after.x0 - bar.x0)
                    });
                advance.unwrap_or(f64::from(state.font_size) * 0.5)
            };
            // #288: in overwrite mode a bar caret is drawn as a block over the character it
            // would replace; a shape the app chose (block, underline) stays.
            let shape = if state.overwrite && state.caret_shape == engine_core::CaretShape::Bar {
                engine_core::CaretShape::Block
            } else {
                state.caret_shape
            };
            let bounds = match shape {
                engine_core::CaretShape::Bar => bar,
                engine_core::CaretShape::Block => {
                    Rect::new(bar.x0, bar.y0, bar.x0 + next_width, bar.y1)
                }
                engine_core::CaretShape::Underline => {
                    Rect::new(bar.x0, bar.y1 - width.max(1.0), bar.x0 + next_width, bar.y1)
                }
            };
            let rect = Rect::new(
                bounds.x0 + at.x,
                bounds.y0 + at.y,
                bounds.x1 + at.x,
                bounds.y1 + at.y,
            );
            // Perf (F4): kept in either phase of the blink, so the damage of a toggle is this
            // rect and no more.
            let stamp = self.field_stamps.get(&node_id).copied();
            self.caret_paints
                .insert(node_id, CaretPaint { stamp, rect });
            if state.caret_on {
                scene.set_paint(colors.caret);
                scene.fill_path(&rect.to_path(0.1));
            }
        } else {
            self.caret_paints.remove(&node_id);
        }
        self.glyphs_emitted += emitted;
        self.rows_emitted += rows_emitted;
        self.runs_emitted += runs_emitted;
        self.selection_rect_tests += rect_tests;
    }

    /// 0.5.6 (#165): the layout a field paints, built without drawing, and a
    /// map from a byte offset in `state.content` to the same place in what is
    /// shaped (folded ranges collapsed, whitespace shown, a composition spliced
    /// in at the cursor). Same chain as `draw_field` and `hit_test_position`. A long plain text
    /// is chunks of lines (`Want::Chunks`, read as `Laid` by a caret, the follow, the extent, a
    /// selection), which an edit shapes only where it is. While composing and with folds it is
    /// the whole.
    fn field_geometry_chunks(
        &mut self,
        state: &TextFieldState,
        at: TextPlacement,
        placeholder: bool,
    ) -> FieldGeometry {
        let (layout, map, caret_at, _) =
            self.field_geometry_for(state, at, placeholder, chunks_want(state));
        (layout, map, caret_at)
    }

    fn field_geometry_for<'s>(
        &mut self,
        state: &'s TextFieldState,
        at: TextPlacement,
        placeholder: bool,
        want: Want,
    ) -> FieldGeometryShown<'s> {
        let probed_inputs = self.mark();
        let preedit = state.preedit.as_deref().filter(|p| !p.is_empty());
        let marker = marker_of(state);
        let glyphs = Glyphs::of(state);
        // 0.6.17: `placeholder` is `false` for the line metrics, which are those of the text, not of
        // the hint shown in its place.
        let showing_placeholder = placeholder
            && state.content.is_empty()
            && preedit.is_none()
            && !state.placeholder.is_empty();
        // The text shown is the state's own, borrowed, unless something changes it (a fold, a
        // whitespace marker, a composition): a long text was copied twice on every call.
        let (display, map): (Cow<'s, str>, Box<dyn Fn(usize) -> usize>) = if showing_placeholder {
            (Cow::Borrowed(state.placeholder.as_str()), Box::new(|_| 0))
        } else if let Some(preedit) = preedit {
            let mut combined = state.shown_content().into_owned();
            combined.insert_str(state.cursor, preedit);
            let (cursor, len) = (state.cursor, preedit.len());
            (
                Cow::Owned(combined),
                Box::new(move |offset| {
                    if offset > cursor {
                        offset + len
                    } else {
                        offset
                    }
                }),
            )
        } else {
            let shown = state.shown_content();
            let folded: Cow<'s, str> = if state.folded_ranges.is_empty() {
                shown
            } else {
                Cow::Owned(elide_folded_ranges(&shown, &state.folded_ranges, marker).into_owned())
            };
            // With no folds and no substitution the map is the identity and reads no text.
            let identity = state.folded_ranges.is_empty() && !glyphs.active();
            let display_map = DisplayMap::new(
                state.content.len(),
                &state.folded_ranges,
                marker,
                if identity {
                    Cow::Borrowed("")
                } else {
                    Cow::Owned(folded.to_string())
                },
                glyphs,
            );
            let display = if glyphs.active() {
                Cow::Owned(substitute(&folded, glyphs))
            } else {
                folded
            };
            (display, Box::new(move |offset| display_map.map(offset)))
        };
        let spans = if showing_placeholder {
            Arc::new(Vec::new())
        } else {
            self.span_cache.get(
                state,
                preedit.is_none() && state.folded_ranges.is_empty() && !glyphs.active(),
                || {
                    field_text_spans(state, preedit.is_none(), || {
                        |offset: usize, starts: bool| match preedit {
                            // What is after the composition moves by its length, and a range that
                            // starts at the cursor starts after it.
                            Some(p)
                                if offset > state.cursor || (starts && offset == state.cursor) =>
                            {
                                offset + p.len()
                            }
                            Some(_) => offset,
                            None => map(offset),
                        }
                    })
                },
            )
        };
        // The colors the painting of this input would give the layout it builds.
        let brushes = || -> Vec<(Range<usize>, Color)> {
            if showing_placeholder || state.syntax_spans.is_empty() {
                Vec::new()
            } else if preedit.is_some() {
                // `draw_field` does not move the colors for a composition.
                state.syntax_spans.clone()
            } else {
                display_syntax_spans(state, &map)
            }
        };
        let max_width = field_max_width(state, at.max_width);
        let boxes = if showing_placeholder {
            Vec::new()
        } else {
            field_boxes(state, preedit, max_width, &map)
        };
        self.add_phase(11, probed_inputs);
        let layout = self.field_layout_for(
            &display,
            &state.font_family,
            state.font_weight,
            state.font_size,
            (
                state.letter_spacing,
                state.line_height,
                &state.font_settings,
            ),
            max_width,
            &spans,
            &boxes,
            Brushes::Any(&brushes),
            want,
        );
        // While composing, the caret sits at the end of the composition.
        let caret_at = match preedit {
            Some(preedit) => state.cursor + preedit.len(),
            None => state.cursor,
        };
        (layout, map, caret_at, display)
    }

    /// TRE-7: the shown lines of text input `state`, for its accessibility runs: one per shaped row
    /// with where each character of `content` sits, so a screen reader can read the text, follow
    /// the caret and find a character. `at` places the text in the node (scroll offsets
    /// included), as for `field_caret_rect`. Byte offsets are in `content`; what the display
    /// changes (a fold, a whitespace marker, a tab's width, a composition) is mapped back, so a
    /// character a fold hides has no width and a tab is one character as wide as it is drawn.
    /// `None` for an obscured input (it has no text to a reader) and for one of more than
    /// `FIELD_ACCESS_LINE_CAP` shaped rows. Kept until the text, its layout or its place changes.
    pub fn field_access_lines(
        &mut self,
        node_id: NodeId,
        state: &TextFieldState,
        at: TextPlacement,
    ) -> Option<Vec<engine_core::AccessLine>> {
        if state.obscured {
            return None;
        }
        let (layout, map, _, display) =
            self.field_geometry_for(state, at, false, chunks_want(state));
        if layout.len() > FIELD_ACCESS_LINE_CAP {
            return None;
        }
        let placed = aligned_field(at, state, layout.width(), layout.height());
        let key_id = layout.id();
        let layout = layout.shown();
        // The layout is shared and only replaced when its inputs change; the content is in the
        // key as well because two contents can show the same text (a tab and the spaces it shows).
        let key = (
            key_id as u64 ^ state.content.hash64().rotate_left(17),
            placed.x.to_bits(),
            placed.y.to_bits(),
        );
        if let Some((cached, lines)) = self.access_cache.get(&node_id)
            && *cached == key
        {
            return Some(lines.clone());
        }
        self.access_builds += 1;
        // R5d: the lines of each chunk, from its own layout, moved to where they are in the whole.
        let mut shaped = Vec::new();
        let chunks: Vec<ChunkRef<'_>> = layout.chunks().collect();
        for (n, chunk) in chunks.iter().enumerate() {
            let end = chunks.get(n + 1).map_or(display.len(), |next| next.start);
            let offsets: Vec<f32> = chunk.rows().map(|row| row.offset).collect();
            shaped.extend(shaped_access_lines(
                chunk.layout,
                &display[chunk.start.min(display.len())..end.min(display.len())],
                chunk.rows,
                &placed,
                &offsets,
                chunk.start,
            ));
        }
        let mut lines = remap_access_lines(shaped, &display, &state.content, &*map);
        // An inline node's character is shaped with no width: it is as wide as its box, where
        // the box is.
        for (offset, rect) in self.field_inline_rects(state, at) {
            let Some(line) = lines
                .iter_mut()
                .find(|line| line.start <= offset && offset < line.end)
            else {
                continue;
            };
            let index = state.content[line.start..offset].chars().count();
            if let Some(slot) = line.chars.get_mut(index) {
                *slot = ((rect.x0 - line.x0) as f32, rect.width() as f32);
            }
        }
        self.access_cache.insert(node_id, (key, lines.clone()));
        Some(lines)
    }

    /// 0.6.17: where each logical line of text input `node_id` sits, shaped like the text it paints
    /// (so after a fold, a wrap or a bold range) and kept until what shapes it changes. Shaped
    /// fresh when asked, so it is right straight after an edit.
    fn field_line_blocks(
        &mut self,
        node_id: NodeId,
        state: &TextFieldState,
        at: TextPlacement,
    ) -> &FieldLineBlocks {
        self.note_stamp(state);
        let stamp = lines_stamp(state, field_max_width(state, at.max_width));
        if self
            .line_cache
            .get(&node_id)
            .is_none_or(|cached| cached.stamp != stamp)
        {
            let blocks = if state.obscured {
                // Every character, line feeds too, is shown as a bullet: there are no lines.
                FieldLineBlocks {
                    stamp,
                    height: 0.0,
                    lines: vec![None; state.line_count()],
                    shown: Vec::new(),
                }
            } else {
                let (layout, map, _) = self.field_geometry_chunks(state, at, false);
                let composing = state.preedit.as_deref().is_some_and(|p| !p.is_empty());
                FieldLineBlocks::build(state, layout.shown(), !composing, &map, stamp)
            };
            self.line_cache.insert(node_id, blocks);
        }
        &self.line_cache[&node_id]
    }

    /// 0.6.17: the block of logical line `line` (0-based) of text input `node_id` -- from the top of
    /// its first visual row to the bottom of its last, so all of a wrapped line -- as `(y, height)`
    /// in the node's own coordinates: `at` places the text in the node, scroll offsets and
    /// vertical alignment in it. `None` for a line a fold hides, and for one the text does not have.
    pub fn field_line_rect(
        &mut self,
        node_id: NodeId,
        state: &TextFieldState,
        at: TextPlacement,
        line: usize,
    ) -> Option<(f64, f64)> {
        let blocks = self.field_line_blocks(node_id, state, at);
        let (top, bottom) = (*blocks.lines.get(line)?)?;
        let at = aligned(at, state.effective_vertical_align(), blocks.height);
        Some((at.y + f64::from(top), f64::from(bottom - top)))
    }

    /// 0.6.17: the first and last logical lines of text input `node_id` whose blocks intersect the
    /// vertical range `view` (top, bottom, in the node's own coordinates: its content box),
    /// placed as `field_line_rect` places them. Lines a fold hides are not counted. When no block
    /// intersects the range (it is empty, or nothing is shown) both are the line nearest its top.
    pub fn field_visible_lines(
        &mut self,
        node_id: NodeId,
        state: &TextFieldState,
        at: TextPlacement,
        view: (f64, f64),
    ) -> (usize, usize) {
        let blocks = self.field_line_blocks(node_id, state, at);
        let offset = aligned(at, state.effective_vertical_align(), blocks.height).y;
        let block = |line: usize| blocks.lines[line].unwrap_or((0.0, 0.0));
        let first = blocks
            .shown
            .partition_point(|&line| offset + f64::from(block(line).1) <= view.0);
        let past = blocks
            .shown
            .partition_point(|&line| offset + f64::from(block(line).0) < view.1);
        match (blocks.shown.get(first), past.checked_sub(1)) {
            (Some(&top), Some(last)) if first <= last => (top, blocks.shown[last]),
            _ => {
                let line = blocks
                    .shown
                    .get(first.min(blocks.shown.len().saturating_sub(1)))
                    .copied()
                    .unwrap_or(0);
                (line, line)
            }
        }
    }

    /// 0.6.17: the fills text input `node_id` paints behind its lines, as `(y, height, color)` in the
    /// node's own coordinates, in paint order: its `current_line_fill` on the caret's line while
    /// `focused`, then each of its `line_fills` (a line the text does not have, or a fold hides,
    /// has none). Nothing -- and no shaping -- for an input with neither.
    pub fn field_line_fills(
        &mut self,
        node_id: NodeId,
        state: &TextFieldState,
        at: TextPlacement,
        focused: bool,
    ) -> Vec<(f64, f64, Color)> {
        let current = state.current_line_fill().filter(|_| focused);
        let fills = state.line_fills();
        if current.is_none() && fills.is_empty() {
            return Vec::new();
        }
        let mut out = Vec::with_capacity(fills.len() + 1);
        if let Some(color) = current
            && let Some((y, height)) = self.field_line_rect(node_id, state, at, state.caret_line())
        {
            out.push((y, height, color));
        }
        for &(line, color) in fills {
            if let Some((y, height)) = self.field_line_rect(node_id, state, at, line) {
                out.push((y, height, color));
            }
        }
        out
    }

    /// 0.5.6 (#165): the caret's rectangle in the field's own coordinates
    /// (`at` placing the text in the node, scroll offsets already in it): the
    /// bar's, with `state.caret_width`. While composing it is at the end of the
    /// composition. Shaped fresh, so it is right straight after an edit.
    pub fn field_caret_rect(&mut self, state: &TextFieldState, at: TextPlacement) -> Rect {
        let (layout, map, caret_at) = self.field_geometry_chunks(state, at, true);
        let at_offset = if state.preedit.as_deref().is_some_and(|p| !p.is_empty()) {
            caret_at
        } else {
            map(caret_at)
        };
        let bounds =
            layout
                .shown()
                .caret(at_offset, caret_affinity(state), state.caret_width.max(0.0));
        let at = aligned_field(at, state, layout.width(), layout.height());
        Rect::new(
            bounds.x0 + at.x,
            bounds.y0 + at.y,
            bounds.x1 + at.x,
            bounds.y1 + at.y,
        )
    }

    /// Perf (R1a): whether the damage tracker may judge a change of `state`'s text by the rows it
    /// paints: a multiline (clipping) input of plain, left-to-right text (wrapped or not: a wrap
    /// point that moves changes the rows after it, which the row hashes show), shown as it is
    /// (no folds, no whitespace marks, no bullets, no tab expansion, no placeholder), with no
    /// `style_spans` (their underlines and sizes reach outside a row) and no composition (the
    /// tracker checks that with the caret's own test). A selection does not matter to the rows:
    /// the tracker judges the highlight by `field_range_rects`. `style_spans` are allowed
    /// (R5c follow-up): a range's color, weight, size, family, italic, variation axes, solid
    /// underline and strikethrough are all in a row's hash (`local_sigs`), and a taller row moves
    /// the rows below it, which shows in their places. A range underlined in a style that is not
    /// solid is drawn from offsets over the whole text (`UnderlineWalk`), so it keeps the full
    /// paint.
    pub(crate) fn field_rows_plain(state: &TextFieldState) -> bool {
        state.clips()
            && !state.content.is_empty()
            && state.folded_ranges.is_empty()
            && state
                .style_spans()
                .iter()
                .all(|span| !span.underline || span.underline_style == UnderlineStyle::Solid)
            && state.preedit.as_deref().is_none_or(str::is_empty)
            && !Glyphs::of(state).active()
            // Bidirectional and right-to-left text is laid out by the text's own rules: left to
            // the full paint.
            // (An inline node's character is shaped as a word joiner, in either direction.)
            && state
                .content
                .chars()
                .all(|c| u32::from(c) < 0x590 || c == engine_core::INLINE_NODE_CHAR)
    }

    /// Perf (R1a): the rows `state` would paint now, as the painting would shape them (the same
    /// text, spans and colors, so the paint that follows finds this layout in the memo), and the
    /// caret's rectangle, both in the node's coordinates. `at` is the painting's own placement.
    /// `None` unless `field_rows_plain`.
    pub(crate) fn field_rows_now(
        &mut self,
        state: &TextFieldState,
        at: TextPlacement,
    ) -> Option<(RowSigs, Rect)> {
        if !Self::field_rows_plain(state) {
            return None;
        }
        let length = state.content.len();
        // The colors as the paint passes them: the offsets clamped to the text. Borrowed as they
        // are when every span lies within it (the clamp changes none), as `draw_field` does:
        // a long text has a span a word, and a copy of them all each call was megabytes.
        let colors: Cow<'_, [(Range<usize>, Color)]> = if state
            .syntax_spans
            .iter()
            .all(|(range, _)| range.start <= length && range.end <= length)
        {
            Cow::Borrowed(state.syntax_spans.as_slice())
        } else {
            Cow::Owned(display_syntax_spans(state, |offset| offset.min(length)))
        };
        let max_width = field_max_width(state, at.max_width);
        // The ranges and the boxes as the paint passes them (no folds, no composition, nothing
        // shown in place of the text: the display offsets are the offsets), so that it finds this
        // layout.
        let spans = self.span_cache.get(state, true, || {
            field_text_spans(state, true, || |offset: usize, _: bool| offset)
        });
        let boxes = field_boxes(state, None, max_width, |offset| offset);
        let probed = self.mark();
        let entry = self.field_entry_for(
            &state.content,
            &state.font_family,
            state.font_weight,
            state.font_size,
            (
                state.letter_spacing,
                state.line_height,
                &state.font_settings,
            ),
            max_width,
            &spans,
            &boxes,
            Brushes::Exactly(&colors),
            Want::Chunks,
        );
        self.add_phase(0, probed);
        let started = std::time::Instant::now();
        let probed = self.mark();
        let rows = self.kept_rows(&entry.layout, state, at);
        self.add_phase(1, probed);
        self.row_sig_ns
            .set(self.row_sig_ns.get() + started.elapsed().as_nanos() as u64);
        Some((rows, self.field_caret_rect(state, at)))
    }

    /// The layout's `RowSigs`, with the two parts of it (where the input's text is placed, and the
    /// rows) told apart in the phases.
    fn kept_rows(
        &self,
        layout: &FieldLayout,
        state: &TextFieldState,
        at: TextPlacement,
    ) -> RowSigs {
        let probed = self.mark();
        let dy = layout.row_top(state, at);
        self.add_phase(14, probed);
        let probed = self.mark();
        let rows = layout.rows_kept(state);
        self.add_phase(15, probed);
        RowSigs { rows, dy }
    }

    /// Perf (R1a): the rows `id`'s last paint put on the screen, from the layout that paint kept
    /// (`None` if there is none). The caller knows, from `caret_paint`'s stamp, that the last paint
    /// was of the state it is comparing against.
    pub(crate) fn field_rows_painted(
        &self,
        id: NodeId,
        state: &TextFieldState,
        at: TextPlacement,
    ) -> Option<RowSigs> {
        let entry = self.field_pins.get(&id)?;
        let started = std::time::Instant::now();
        let probed = self.mark();
        let rows = self.kept_rows(&entry.layout, state, at);
        self.add_phase(1, probed);
        self.row_sig_ns
            .set(self.row_sig_ns.get() + started.elapsed().as_nanos() as u64);
        Some(rows)
    }

    /// #288: the shaped rows of text input `state` laid out in `max_width`, with the text that was
    /// shaped (`display`: folds collapsed, whitespace or bullets shown) and the maps between byte
    /// offsets in `content` and in `display`. `None` while a composition is in progress.
    fn field_rows_layout(
        &mut self,
        state: &TextFieldState,
        max_width: f32,
        want: Want,
    ) -> Option<RowsLayout> {
        if state.preedit.as_deref().is_some_and(|p| !p.is_empty()) {
            return None;
        }
        let marker = marker_of(state);
        let shown = state.shown_content();
        let folded = elide_folded_ranges(&shown, &state.folded_ranges, marker).into_owned();
        let glyphs = Glyphs::of(state);
        let display = if glyphs.active() {
            substitute(&folded, glyphs)
        } else {
            folded.clone()
        };
        let spans = self.span_cache.get(
            state,
            state.folded_ranges.is_empty() && !glyphs.active(),
            || {
                field_text_spans(state, true, || {
                    let map = DisplayMap::new(
                        state.content.len(),
                        &state.folded_ranges,
                        marker,
                        Cow::Borrowed(folded.as_str()),
                        glyphs,
                    );
                    move |offset, _| map.map(offset)
                })
            },
        );
        let brushes = || {
            if state.syntax_spans.is_empty() {
                return Vec::new();
            }
            let map = DisplayMap::new(
                state.content.len(),
                &state.folded_ranges,
                marker,
                Cow::Borrowed(folded.as_str()),
                glyphs,
            );
            display_syntax_spans(state, |offset| map.map(offset))
        };
        let boxes = field_boxes(state, None, max_width, |offset| {
            DisplayMap::new(
                state.content.len(),
                &state.folded_ranges,
                marker,
                Cow::Borrowed(folded.as_str()),
                glyphs,
            )
            .map(offset)
        });
        // R5d: a long plain text answers a vertical step from its chunks.
        let want = if want == Want::Chunks {
            chunks_want(state)
        } else {
            Want::Whole
        };
        let layout = self.field_layout_for(
            &display,
            &state.font_family,
            state.font_weight,
            state.font_size,
            (
                state.letter_spacing,
                state.line_height,
                &state.font_settings,
            ),
            max_width,
            &spans,
            &boxes,
            Brushes::Any(&brushes),
            want,
        );
        Some(RowsLayout {
            layout,
            display,
            folded,
            glyphs,
            content_len: state.content.len(),
            folded_ranges: state.folded_ranges.clone(),
            marker: marker.to_string(),
        })
    }

    /// Answers a [`engine_core::RowQuery`] about `subject` (a text input, or static text whose
    /// selection is moved by keys), the way the window installs it with `Tree::set_field_rows`.
    pub fn rows(
        &mut self,
        subject: engine_core::RowSubject<'_>,
        viewport: (f32, f32),
        query: engine_core::RowQuery,
    ) -> Option<engine_core::RowAnswer> {
        match subject {
            engine_core::RowSubject::Field(state) => self.field_rows(state, viewport, query),
            engine_core::RowSubject::Static {
                node,
                text,
                focus,
                upstream,
            } => self.static_rows(node, text, focus, upstream, viewport, query),
        }
    }

    /// The `Visual` query for the moving end `focus` of a selection in static text `text`
    /// (`upstream`: its side at a run boundary), answered from the layout the node paints
    /// (`static_layout`: the effective alignment and the same width as `hit_test_text`). Other
    /// queries are a text input's: `None`.
    fn static_rows(
        &mut self,
        node: NodeId,
        text: &TextState,
        focus: usize,
        upstream: bool,
        viewport: (f32, f32),
        query: engine_core::RowQuery,
    ) -> Option<engine_core::RowAnswer> {
        let engine_core::RowQuery::Visual { right, word, .. } = query else {
            return None;
        };
        if let Some((shown, glyphs)) = tabbed(text) {
            let from = to_display_offset(&text.content, focus, glyphs);
            let mut answer = self.static_rows(node, &shown, from, upstream, viewport, query)?;
            // A step lands past a tab or before it, never inside: the way the step went.
            answer.offset =
                snap_display_offset(&text.content, answer.offset, glyphs, answer.offset >= from);
            answer.moved = answer.offset != focus;
            return Some(answer);
        }
        let at = TextPlacement {
            x: 0.0,
            y: 0.0,
            max_width: viewport.0,
            color: Color::TRANSPARENT,
            box_height: Some(viewport.1),
        };
        let (layout, _) = self.static_layout(node, text, at);
        if text.content.is_empty() || layout.is_empty() {
            return None;
        }
        let affinity = if upstream {
            Affinity::Upstream
        } else {
            Affinity::Downstream
        };
        let from = Cursor::from_byte_index(layout, focus, affinity);
        let to = visual_step(layout, &text.content, from, right, word);
        Some(engine_core::RowAnswer {
            offset: to.index(),
            goal_x: 0.0,
            moved: to != from,
            upstream: to.affinity() == Affinity::Upstream,
        })
    }

    /// #288: answers a [`engine_core::RowQuery`] about text input `state` shown in a content box
    /// of `viewport` (width, height), by the shaped rows (the same layout it paints from).
    pub fn field_rows(
        &mut self,
        state: &TextFieldState,
        viewport: (f32, f32),
        query: engine_core::RowQuery,
    ) -> Option<engine_core::RowAnswer> {
        // A step along a row is `parley`'s own, over the whole text.
        let want = match query {
            engine_core::RowQuery::Visual { .. } => Want::Whole,
            _ => Want::Chunks,
        };
        self.field_rows_with(state, viewport, query, want)
    }

    /// `field_rows` from a layout of the shape `want` (a long plain text is chunks only if
    /// `Want::Chunks`): the answer is the same either way.
    fn field_rows_with(
        &mut self,
        state: &TextFieldState,
        viewport: (f32, f32),
        query: engine_core::RowQuery,
        want: Want,
    ) -> Option<engine_core::RowAnswer> {
        let rows = self.field_rows_layout(state, field_max_width(state, viewport.0), want)?;
        let shown = rows.layout.shown();
        if rows.display.is_empty() || shown.is_empty() {
            return Some(engine_core::RowAnswer {
                offset: 0,
                goal_x: 0.0,
                moved: false,
                upstream: false,
            });
        }
        let d = rows.display_offset(state.cursor);
        let current = rows.row_of(d);
        let last = shown.len() - 1;
        let caret_x = rows.caret_x(d);
        match query {
            engine_core::RowQuery::Start => {
                let range = rows.range(current);
                Some(engine_core::RowAnswer {
                    offset: rows.content_offset(range.start),
                    goal_x: caret_x,
                    moved: false,
                    upstream: false,
                })
            }
            engine_core::RowQuery::End => Some(engine_core::RowAnswer {
                offset: rows.content_offset(rows.ink_end(current)),
                goal_x: caret_x,
                moved: false,
                upstream: false,
            }),
            engine_core::RowQuery::Visual {
                right,
                word,
                extend,
            } => {
                let layout = shown.whole()?;
                let focus = Cursor::from_byte_index(layout, d, caret_affinity(state));
                let collapse = state.selection_anchor.filter(|_| !extend && !word);
                let to = if let Some(anchor) = collapse {
                    // A plain press over a selection collapses it to the edge that is further left
                    // (or right) on screen, on one row; across rows, to the earlier (or later)
                    // row's end. With Ctrl it steps by word from the moving end instead, as in
                    // left-to-right text.
                    let anchor = Cursor::from_byte_index(
                        layout,
                        rows.display_offset(anchor),
                        Affinity::Downstream,
                    );
                    let place = |c: &Cursor| {
                        let g = caret_geometry(layout, *c, 0.0);
                        (g.y0, g.x0)
                    };
                    let (fy, fx) = place(&focus);
                    let (ay, ax) = place(&anchor);
                    let anchor_first = if (fy - ay).abs() < 1.0 {
                        ax < fx
                    } else {
                        ay < fy
                    };
                    let chosen = if anchor_first != right { anchor } else { focus };
                    // An edge inside a grapheme (a letter and its combining mark are two
                    // clusters) goes back to the start of the grapheme.
                    let mut at = chosen.index();
                    while at > 0 && !is_grapheme_boundary(&rows.display, at) {
                        at -= 1;
                        while !rows.display.is_char_boundary(at) {
                            at -= 1;
                        }
                    }
                    if at == chosen.index() {
                        chosen
                    } else {
                        Cursor::from_byte_index(layout, at, chosen.affinity())
                    }
                } else {
                    visual_step(layout, &rows.display, focus, right, word)
                };
                Some(engine_core::RowAnswer {
                    offset: rows.content_offset(to.index()),
                    goal_x: caret_x,
                    moved: to != focus,
                    upstream: to.affinity() == Affinity::Upstream,
                })
            }
            engine_core::RowQuery::Vertical { down, page, goal_x } => {
                let x = goal_x.unwrap_or(caret_x);
                let step = if page {
                    let line = shown.row(current)?;
                    let height = (line.bottom() - line.top()).max(1.0);
                    ((viewport.1 / height).floor() as usize).max(1)
                } else {
                    1
                };
                let target = if down {
                    (current + step).min(last)
                } else {
                    current.saturating_sub(step)
                };
                if target == current {
                    // Nowhere to go: the start or the end of the whole text.
                    let edge = if down { rows.content_len } else { 0 };
                    return Some(engine_core::RowAnswer {
                        offset: edge,
                        goal_x: x,
                        moved: false,
                        upstream: false,
                    });
                }
                let line = shown.row(target)?;
                let y = (line.top() + line.bottom()) / 2.0;
                let at = shown.click(&rows.display, x, y);
                let range = rows.range(target);
                let at = at.clamp(range.start, rows.ink_end(target));
                Some(engine_core::RowAnswer {
                    offset: rows.content_offset(at),
                    goal_x: x,
                    moved: true,
                    upstream: false,
                })
            }
        }
    }

    /// #288: for a double or triple click at `point` (in the same space as `at`, which places the
    /// text in the node, scroll included): the byte offset in `content` of the character under
    /// it, and the bytes `(start, end)` of the visual row it is in, without that row's trailing
    /// spaces and line break. `None` while a composition is in progress or with no text.
    pub fn field_unit_at(
        &mut self,
        state: &TextFieldState,
        at: TextPlacement,
        point: Point,
    ) -> Option<(usize, usize, usize)> {
        let rows =
            self.field_rows_layout(state, field_max_width(state, at.max_width), Want::Whole)?;
        if rows.display.is_empty() {
            return None;
        }
        let at = aligned_field(at, state, rows.layout.width(), rows.layout.height());
        let (x, y) = ((point.x - at.x) as f32, (point.y - at.y) as f32);
        let (cluster, _) = parley::layout::Cluster::from_point(rows.layout.whole(), x, y)?;
        let character = grapheme_start(&rows.display, cluster.text_range().start);
        let row = rows.row_of(character);
        Some((
            rows.content_offset(character),
            rows.content_offset(rows.range(row).start),
            rows.content_offset(rows.ink_end(row)),
        ))
    }

    /// #285: where text input `state`'s scroll offsets should be so its caret is in view, for a
    /// content box of `viewport` (width, height) and the offsets it has now, or `None` when the
    /// answer is what it was (`state.follow_stamp` says what it was worked out from). Moves
    /// the offsets only as far as the caret needs, and never past the text's own extent, so
    /// shortening the text or widening the box brings it back. The shaped layout is the
    /// one the input paints from, so a proportional font and a wrapped line are exact.
    pub fn follow_caret(
        &mut self,
        state: &TextFieldState,
        viewport: (f32, f32),
    ) -> Option<(f64, f64, u64)> {
        self.note_stamp(state);
        let stamp = follow_stamp(
            state,
            viewport,
            state.horizontal_scroll_offset.current,
            state.scroll_offset.current,
        );
        if state.follow_stamp == stamp {
            return None;
        }
        let at = TextPlacement {
            x: 0.0,
            y: 0.0,
            max_width: viewport.0,
            color: peniko::Color::TRANSPARENT,
            box_height: None,
        };
        let (layout, map, caret_at) = self.field_geometry_chunks(state, at, true);
        let at_offset = if state.preedit.as_deref().is_some_and(|p| !p.is_empty()) {
            caret_at
        } else {
            map(caret_at)
        };
        let (horizontal, vertical) = follow_in(
            state,
            viewport,
            layout.shown(),
            at_offset,
            (
                state.horizontal_scroll_offset.current,
                state.scroll_offset.current,
            ),
        );
        // What the stamp must say next time is the stamp of the *new* offsets.
        self.note_stamp(state);
        Some((
            horizontal,
            vertical,
            follow_stamp(state, viewport, horizontal, vertical),
        ))
    }

    /// The first half of keeping a multiline input's view when its `wrap` changes, run on the
    /// input as it was shaped before the change (`state` carries the old `wrap` and `overflow`):
    /// where the row at the top of the viewport starts, as a byte offset in what is shaped (which
    /// does not depend on the wrap), and whether the caret was in view. `scroll` is the offsets
    /// `(horizontal, vertical)` the old layout was shown at.
    pub fn field_top_row(
        &mut self,
        state: &TextFieldState,
        viewport: (f32, f32),
        scroll: (f64, f64),
    ) -> (usize, bool) {
        let at = TextPlacement {
            x: 0.0,
            y: 0.0,
            max_width: viewport.0,
            color: peniko::Color::TRANSPARENT,
            box_height: None,
        };
        let (layout, map, caret_at) = self.field_geometry_chunks(state, at, true);
        let at_offset = if state.preedit.as_deref().is_some_and(|p| !p.is_empty()) {
            caret_at
        } else {
            map(caret_at)
        };
        // The row at the top is the first one that ends below the top edge, a row ending where the
        // next begins (a row's own extent overlaps its neighbors' by a pixel, so the extent
        // would name the row above one that starts exactly at the edge): as the line blocks
        // `first_visible_line` is read from tile.
        let layout = layout.shown();
        let rows: Vec<_> = layout.rows().collect();
        let top = rows
            .iter()
            .enumerate()
            .find(|&(at, row)| {
                let end = rows.get(at + 1).map_or(row.bottom(), Row::top);
                f64::from(end) > scroll.1
            })
            .or_else(|| rows.iter().enumerate().next_back())
            .map_or(0, |(_, row)| row.text_range().start);
        // The caret is in view when following it would not move the view (the test `follow_caret`
        // makes, so the two cannot disagree), give or take the pixel a row overlaps by.
        let followed = follow_in(state, viewport, layout, at_offset, scroll);
        let in_view =
            (followed.0 - scroll.0).abs() <= ROW_SLOP && (followed.1 - scroll.1).abs() <= ROW_SLOP;
        (top, in_view)
    }

    /// The second half, run on the input as it is now: the offsets `(horizontal, vertical)` that
    /// put the row holding byte `top` of what is shaped (`field_top_row`) at the top of the new
    /// layout, as far as the text allows, and the stamp of them. Sideways it starts at the left
    /// edge. With `follow` (the caret was in view before the change) it is then brought into
    /// view if the new layout moved it out, as far as it needs; without it the view stays where
    /// the row put it, as the change did not hide a caret that was already out of view.
    pub fn field_scroll_to_row(
        &mut self,
        state: &TextFieldState,
        viewport: (f32, f32),
        top: usize,
        follow: bool,
    ) -> (f64, f64, u64) {
        let at = TextPlacement {
            x: 0.0,
            y: 0.0,
            max_width: viewport.0,
            color: peniko::Color::TRANSPARENT,
            box_height: None,
        };
        let (layout, map, caret_at) = self.field_geometry_chunks(state, at, true);
        let at_offset = if state.preedit.as_deref().is_some_and(|p| !p.is_empty()) {
            caret_at
        } else {
            map(caret_at)
        };
        let layout = layout.shown();
        let row_top = layout
            .rows()
            .find(|row| row.text_range().end > top)
            .or_else(|| layout.rows().last())
            .map_or(0.0, |row| f64::from(row.top()));
        let room = (f64::from(layout.height()) - f64::from(viewport.1)).max(0.0);
        let anchored = (0.0, row_top.clamp(0.0, room));
        let (horizontal, vertical) = if follow {
            // A caret within a pixel of the edge is in view: the caret of the row at the top
            // starts a pixel above the row's block, and must not pull the view up a row.
            let followed = follow_in(state, viewport, layout, at_offset, anchored);
            let keep = |anchored: f64, followed: f64| {
                if (followed - anchored).abs() <= ROW_SLOP {
                    anchored
                } else {
                    followed
                }
            };
            (keep(anchored.0, followed.0), keep(anchored.1, followed.1))
        } else {
            anchored
        };
        (
            horizontal,
            vertical,
            follow_stamp(state, viewport, horizontal, vertical),
        )
    }

    /// 0.6.13: how big the shaped text of input `state` is, `(width, height)` in pixels, for a
    /// content box `viewport` wide (a wrapped input's lines break at it), which is what its
    /// scrollbar's thumb is sized from, and the stamp of what it was measured from; `None` when
    /// the answer is what it was (`state.extent_stamp`). The width has room for the caret after
    /// the last character, so the end of a line can be scrolled to with it in view.
    pub fn field_content_extent(
        &mut self,
        state: &TextFieldState,
        viewport: (f32, f32),
    ) -> Option<((f64, f64), u64)> {
        self.note_stamp(state);
        let stamp = extent_stamp(state, viewport.0);
        if state.extent_stamp == stamp {
            return None;
        }
        let at = TextPlacement {
            x: 0.0,
            y: 0.0,
            max_width: viewport.0,
            color: peniko::Color::TRANSPARENT,
            box_height: None,
        };
        let (layout, _, _) = self.field_geometry_chunks(state, at, true);
        let width = if state.wraps() {
            f64::from(viewport.0)
        } else {
            f64::from(layout.full_width()) + f64::from(state.caret_width.max(0.0))
        };
        Some(((width, f64::from(layout.height())), stamp))
    }

    /// New: where the layout puts the image of each inline node of `state`: its offset in
    /// `content` and its rectangle in the field's own coordinates (`at` placing the text in the
    /// node, scroll offsets included), in text order. A node a fold hides, and every node of an
    /// obscured input or under the placeholder, has none. Not clipped to the field.
    pub fn field_inline_rects(
        &mut self,
        state: &TextFieldState,
        at: TextPlacement,
    ) -> Vec<(usize, Rect)> {
        if state.inline_nodes().is_empty() {
            return Vec::new();
        }
        let (layout, map, _) = self.field_geometry_chunks(state, at, true);
        let at = aligned_field(at, state, layout.width(), layout.height());
        let placed = layout.shown().boxes();
        let preedit = state.preedit.as_deref().filter(|p| !p.is_empty());
        state
            .inline_nodes()
            .iter()
            .filter_map(|node| {
                let shaped = match preedit {
                    Some(preedit) if node.offset >= state.cursor => node.offset + preedit.len(),
                    Some(_) => node.offset,
                    None => map(node.offset),
                };
                let found = placed.iter().find(|b| b.at == shaped)?;
                Some((
                    node.offset,
                    found.rect + peniko::kurbo::Vec2::new(at.x, at.y),
                ))
            })
            .collect()
    }

    /// 0.5.6 (#165): the rectangles covering `start..end` (bytes of
    /// `state.content`), one per line it crosses, in the field's coordinates.
    pub fn field_range_rects(
        &mut self,
        state: &TextFieldState,
        at: TextPlacement,
        start: usize,
        end: usize,
    ) -> Vec<Rect> {
        let (layout, map, _) = self.field_geometry_chunks(state, at, true);
        let at = aligned_field(at, state, layout.width(), layout.height());
        layout
            .shown()
            .selection_rects(map(start), map(end), |_, _| true)
            .into_iter()
            .map(|(_, bounds)| {
                Rect::new(
                    bounds.x0 + at.x,
                    bounds.y0 + at.y,
                    bounds.x1 + at.x,
                    bounds.y1 + at.y,
                )
            })
            .collect()
    }

    /// M30 Phase 9 Step 4 (§5, §8, §10): a real terminal's own cell
    /// grid, painted on an analytic `col * cell_width, row * cell_
    /// height` grid -- the identical real "cell backgrounds/cursor
    /// positioned analytically, glyphs inside a run of same-styled
    /// cells shaped with the text engine's ordinary shaping" split the
    /// sibling `pyCopper` project's own real `Terminal` widget already
    /// established, reused here directly. **M32 Phase 1 (§5, §8, §10):**
    /// `cell_width`/`cell_height` are now the real per-`state.font_
    /// family`/`state.font_size` measured monospace metrics
    /// (`monospace_cell_size`, cached), not the old fixed `font_size *
    /// 0.6`/`* 1.3` analytic estimate -- a genuinely monospace bundled
    /// face (`Hack Nerd Font Mono`) means every glyph really does share
    /// one advance width, so the grid glyphs are shaped onto now
    /// reflects the real font actually being painted, not a guess.
    ///
    /// Each row's own cells are grouped into real runs (a contiguous
    /// span sharing one background, or one foreground/bold pair) so a
    /// full row of differently-styled text needs only a handful of
    /// real fill/shape calls, not one per character -- `bittty`'s own
    /// real "a run of same-styled cells is laid out with the text
    /// engine's ordinary shaping" precedent, applied here too.
    pub fn draw_terminal(
        &mut self,
        scene: &mut Scene,
        resources: &mut Resources,
        state: &TerminalState,
        at: TextPlacement,
        show_caret: bool,
        node_id: NodeId,
    ) {
        let palette = state.palette.resolve(&engine_core::SchemeColors::default());
        self.draw_terminal_with(scene, resources, state, at, show_caret, node_id, &palette);
    }

    /// 0.6.11: `draw_terminal` with the palette resolved by the caller: the terminal's own
    /// colors and, where it has none, its window's scheme (`TerminalPalette::resolve`).
    #[allow(clippy::too_many_arguments)]
    pub fn draw_terminal_with(
        &mut self,
        scene: &mut Scene,
        resources: &mut Resources,
        state: &TerminalState,
        at: TextPlacement,
        show_caret: bool,
        node_id: NodeId,
        palette: &ResolvedPalette,
    ) {
        let glyph_cache = self.glyph_cache;
        let natural = self.monospace_cell_size(&state.font_family, state.font_size);
        let (cell_width, cell_height) = state.cell_size(natural);
        let cell_width = f64::from(cell_width);
        let cell_height = f64::from(cell_height);
        // 0.6.12 (P8): with a `line_height` the glyphs stay centered in their cell.
        let glyph_dy = (cell_height - f64::from(natural.1)) / 2.0;

        // M32 Phase 6 (§4, §5, §8): the real, normalized selection
        // range (if any) -- computed once, outside the row loop, the
        // identical real "collapsed (start == end) means no real
        // selection" contract `Tree::terminal_selected_text` already
        // established.
        let selection = match (state.selection_start, state.selection_end) {
            (Some(a), Some(b)) if a != b => Some(if a <= b { (a, b) } else { (b, a) }),
            _ => None,
        };

        // Counted here, added to the renderer's at the end.
        let mut color_lookups = 0u64;
        // Each cell's effective (ink, background) colors for the row being painted, resolved
        // once and read by the background loop and the glyph loop alike.
        let mut resolved: Vec<(Color, Color)> = Vec::with_capacity(usize::from(state.cols));

        for row in 0..state.rows {
            let row_start = usize::from(row) * usize::from(state.cols);
            let cells = &state.cells[row_start..row_start + usize::from(state.cols)];
            resolved.clear();
            // The colors are a function of the cell's colors and `inverse` alone, so a cell
            // alike a neighbor in those takes its colors (the common case: a row of one style).
            let mut previous: Option<(&TerminalCell, (Color, Color))> = None;
            for cell in cells {
                let colors = match previous {
                    Some((p, colors))
                        if p.fg == cell.fg && p.bg == cell.bg && p.inverse == cell.inverse =>
                    {
                        colors
                    }
                    _ => {
                        color_lookups += 1;
                        terminal_cell_effective_colors(cell, palette)
                    }
                };
                previous = Some((cell, colors));
                resolved.push(colors);
            }
            // Real background runs: a contiguous span of cells sharing
            // one real *effective* bg color, painted as one rect --
            // `TRANSPARENT` (`TerminalCell::blank`'s own real default)
            // is skipped entirely, the same "don't paint a real
            // default" every other `NodeKind` arm here already does.
            // M39 Phase 4 (§5, §7): "effective" now accounts for a
            // real `inverse` cell -- see `terminal_cell_effective_
            // colors`'s own doc comment.
            let mut col = 0u16;
            while col < state.cols {
                let bg = resolved[usize::from(col)].1;
                let mut end = col + 1;
                while end < state.cols && resolved[usize::from(end)].1 == bg {
                    end += 1;
                }
                if bg != Color::TRANSPARENT {
                    let x0 = at.x + f64::from(col) * cell_width;
                    let y0 = at.y + f64::from(row) * cell_height;
                    let rect = Rect::new(
                        x0,
                        y0,
                        x0 + f64::from(end - col) * cell_width,
                        y0 + cell_height,
                    );
                    scene.set_paint(bg);
                    scene.fill_path(&rect.to_path(0.1));
                }
                col = end;
            }

            // M32 Phase 6 (§4, §5, §8): the real selection highlight
            // for this row, painted after real cell backgrounds (so it
            // genuinely tints them, the same real "highlight over
            // whatever's already there" layering `draw_field`'s own
            // selection painting already established) but before the
            // glyph runs below (so real text still reads on top of it,
            // matching `draw_field`'s own explicit real stacking
            // order). Real *linear* selection: the middle row of a
            // multi-row range highlights its own whole width; the
            // first/last rows highlight only their own real column
            // span.
            if let Some(((start_row, start_col), (end_row, end_col))) = selection
                && row >= start_row
                && row <= end_row
            {
                let col_start = if row == start_row { start_col } else { 0 };
                let col_end = if row == end_row { end_col } else { state.cols };
                if col_end > col_start {
                    let x0 = at.x + f64::from(col_start) * cell_width;
                    let y0 = at.y + f64::from(row) * cell_height;
                    let rect = Rect::new(
                        x0,
                        y0,
                        x0 + f64::from(col_end - col_start) * cell_width,
                        y0 + cell_height,
                    );
                    scene.set_paint(palette.selection);
                    // 0.6.12 (P8): rounded by `selection_radius` (square at 0, as it was).
                    fill_highlight(scene, rect, state.selection_radius, true);
                }
            }

            // Real glyph runs: a contiguous span of cells sharing one
            // real (effective ink color, bold, italic, underline)
            // tuple, shaped and painted as one string -- a blank
            // cell's own real transparent effective foreground
            // (`TerminalCell::blank`'s own default) never reaches
            // `build_field_layout` at all (an empty/whitespace-only
            // run has no real glyphs to paint), so a genuinely empty
            // terminal costs nothing beyond the background loop above.
            // M39 Phase 4 (§5, §7): "effective ink color" now folds in
            // both `inverse` (via `terminal_cell_effective_colors`)
            // and `dim` (a real, reduced-opacity tint applied once
            // here, so two adjacent cells that only differ by `dim`
            // naturally break into separate runs -- their resolved
            // colors are simply no longer equal).
            // 0.6.12 (P8): a cell inside the selection takes `selection_foreground`.
            let selected_cols = selection
                .filter(|_| state.selection_foreground.is_some())
                .and_then(|((start_row, start_col), (end_row, end_col))| {
                    (row >= start_row && row <= end_row).then_some((
                        if row == start_row { start_col } else { 0 },
                        if row == end_row { end_col } else { state.cols },
                    ))
                });
            let ink = |cell: &TerminalCell, col: u16| -> Color {
                if let (Some((from, to)), Some(foreground)) =
                    (selected_cols, state.selection_foreground)
                    && (from..to).contains(&col)
                {
                    return foreground;
                }
                let fg = resolved[usize::from(col)].0;
                if cell.dim {
                    crate::with_opacity(fg, f64::from(state.dim_opacity))
                } else {
                    fg
                }
            };
            let mut col = 0u16;
            while col < state.cols {
                let first = state.cell(row, col);
                let fg = ink(first, col);
                let (bold, italic, underline) = (first.bold, first.italic, first.underline);
                let mut end = col + 1;
                while end < state.cols {
                    let next = state.cell(row, end);
                    if ink(next, end) != fg
                        || next.bold != bold
                        || next.italic != italic
                        || next.underline != underline
                    {
                        break;
                    }
                    end += 1;
                }
                // The run's cells, not a string: the run cache is asked with them, and builds
                // the text only for a run it has to shape.
                let run = &cells[usize::from(col)..usize::from(end)];
                if fg != Color::TRANSPARENT && run.iter().any(|c| !c.ch.is_whitespace()) {
                    let font_weight = if bold { state.bold_weight } else { 400.0 };
                    let layout = self.shaped_terminal_run(
                        node_id,
                        row,
                        col,
                        run,
                        &state.font_family,
                        font_weight,
                        state.font_size,
                    );
                    let x0 = at.x + f64::from(col) * cell_width;
                    let y0 = at.y + f64::from(row) * cell_height;
                    scene.set_paint(fg);
                    for line in layout.lines() {
                        for item in line.items() {
                            let PositionedLayoutItem::GlyphRun(glyph_run) = item else {
                                continue;
                            };
                            let glyph_run_font = glyph_run.run();
                            let font = glyph_run_font.font();
                            let font_size = glyph_run_font.font_size();
                            let glyphs = glyph_run.positioned_glyphs().map(|g| glifo::Glyph {
                                id: g.id,
                                x: g.x + x0 as f32,
                                y: g.y + (y0 + glyph_dy) as f32,
                            });
                            let mut builder = scene
                                .glyph_run(resources, font)
                                .font_size(font_size)
                                .atlas_cache(atlas_for(font, glyph_cache));
                            if italic {
                                // M39 Phase 4 (§5, §7): a real synthetic-
                                // italic shear -- the bundled monospace
                                // face (`Hack Nerd Font Mono`) has no
                                // real italic variant of its own, so
                                // this leans the glyph outlines directly
                                // instead, `glifo::GlyphRunBuilder::
                                // glyph_transform`'s own doc comment's
                                // exact sanctioned technique ("Use
                                // `Affine::skew` with a horizontal-only
                                // skew to simulate italic text"). 20
                                // degrees is `kurbo::Affine::skew`'s own
                                // doc example angle; negated on the x
                                // axis for this codebase's own real
                                // y-down screen space (that doc example
                                // assumes Y-up) -- a positive shear
                                // there leans the glyph's *top* right,
                                // which in y-down space needs a negative
                                // `skew_x` to lean the same visual
                                // direction (smaller/negative `y` is
                                // "up" here).
                                let shear = -(20f64.to_radians().tan());
                                builder = builder.glyph_transform(Affine::skew(shear, 0.0));
                            }
                            report_glyph_errors(builder.fill_glyphs(glyphs));
                        }
                    }
                    if underline {
                        // A real, analytic underline rule -- positioned
                        // as a fixed fraction of the real measured
                        // `cell_height` (near the row's own bottom,
                        // roughly where a monospace face's own real
                        // baseline sits), not derived from the font's
                        // own true underline-position/thickness metrics
                        // (`skrifa`'s `OS/2`/`post` tables would have
                        // that) -- a real, stated v1 approximation, the
                        // same "analytic grid, not exact font metrics"
                        // scope this whole function's own cell grid
                        // already operates at for backgrounds/cursor.
                        // 0.6.12 (P8): or where `underline_offset` and `underline_thickness` say.
                        let underline_y =
                            y0 + state.underline_offset.map_or(cell_height * 0.85, f64::from);
                        let underline_h = state
                            .underline_thickness
                            .map_or((cell_height * 0.06).max(1.0), f64::from);
                        let rule = Rect::new(
                            x0,
                            underline_y,
                            x0 + f64::from(end - col) * cell_width,
                            underline_y + underline_h,
                        );
                        scene.set_paint(fg);
                        scene.fill_path(&rule.to_path(0.1));
                    }
                }
                col = end;
            }
        }
        self.terminal_counters.color_lookups += color_lookups;

        // The real cursor, painted last (on top of every real cell) -- only while this terminal
        // is the `Tree`'s own real, live focused node, the identical real `show_caret` gate
        // `draw_field`'s own caret already uses. 0.6.12 (P8): its shape, width and blink are the
        // terminal's (`caret_shape`, `caret_width`, `caret_blink`), and a terminal without focus
        // draws it as an outline when `caret_unfocused` says so.
        let outline = !show_caret && state.caret_unfocused == engine_core::UnfocusedCursor::Outline;
        if (show_caret || outline)
            && state.cursor_visible
            && state.cursor_row < state.rows
            && state.cursor_col < state.cols
        {
            let x0 = at.x + f64::from(state.cursor_col) * cell_width;
            let y0 = at.y + f64::from(state.cursor_row) * cell_height;
            let width = f64::from(state.caret_width.max(0.0));
            let rect = match state.caret_shape {
                engine_core::CaretShape::Block => {
                    Rect::new(x0, y0, x0 + cell_width, y0 + cell_height)
                }
                engine_core::CaretShape::Bar => {
                    Rect::new(x0, y0, x0 + width.min(cell_width), y0 + cell_height)
                }
                engine_core::CaretShape::Underline => Rect::new(
                    x0,
                    y0 + cell_height - width.max(1.0).min(cell_height),
                    x0 + cell_width,
                    y0 + cell_height,
                ),
            };
            // Perf: kept in either phase of the blink (and for the outline), so a toggle can be
            // damaged as this rect alone: see `caret_paint`.
            let stamp = self.field_stamps.get(&node_id).copied();
            self.caret_paints
                .insert(node_id, CaretPaint { stamp, rect });
            if (show_caret && state.caret_on) || outline {
                scene.set_paint(palette.cursor);
                if outline && state.caret_shape == engine_core::CaretShape::Block {
                    // A one-pixel frame: four rectangles round the box's edge.
                    let t = 1.0_f64.min(rect.width() / 2.0).min(rect.height() / 2.0);
                    for edge in [
                        Rect::new(rect.x0, rect.y0, rect.x1, rect.y0 + t),
                        Rect::new(rect.x0, rect.y1 - t, rect.x1, rect.y1),
                        Rect::new(rect.x0, rect.y0 + t, rect.x0 + t, rect.y1 - t),
                        Rect::new(rect.x1 - t, rect.y0 + t, rect.x1, rect.y1 - t),
                    ] {
                        scene.fill_path(&edge.to_path(0.1));
                    }
                } else {
                    scene.fill_path(&rect.to_path(0.1));
                }
            }
        } else {
            self.caret_paints.remove(&node_id);
        }
    }

    /// M32 Phase 6 (§4, §5, §8): the real, pure-geometry half of mouse
    /// text selection -- turns a real local point (the same local
    /// coordinate space `draw_terminal`'s own `at.x`/`at.y` place a
    /// terminal's own painted origin at) into the real `(row, col)`
    /// cell it lands on, using the identical real `monospace_cell_size`
    /// metrics `draw_terminal` positions every cell on -- so a real
    /// click always resolves to the exact cell it's visually over, by
    /// construction, never a coordinate space that could drift from
    /// what's actually painted. Much simpler than `TextField`'s own
    /// per-glyph `hit_test_position`: every real cell in this grid
    /// shares one uniform width/height, so this is plain division, not
    /// a real `parley::Cursor::from_point` shaping-aware lookup.
    /// Clamps to the real, valid `0..rows`/`0..cols` range -- a real
    /// click/drag past a terminal's own edge (a real, plausible drag
    /// overshoot) still resolves to its nearest real edge cell, the
    /// same real "clamp, don't reject" contract `hit_test_position`'s
    /// own far-past-the-end case already established for `TextField`.
    pub fn terminal_hit_cell(&mut self, state: &TerminalState, point: Point) -> (u16, u16) {
        let natural = self.monospace_cell_size(&state.font_family, state.font_size);
        let (cell_width, cell_height) = state.cell_size(natural);
        let col = (point.x / f64::from(cell_width)).floor().max(0.0) as u16;
        let row = (point.y / f64::from(cell_height)).floor().max(0.0) as u16;
        (
            row.min(state.rows.saturating_sub(1)),
            col.min(state.cols.saturating_sub(1)),
        )
    }
}

/// M30 Phase 9 Step 3 (§5): `Code Editor`'s own real "never wraps"
/// layout need (this module's own doc comment already states the
/// established convention -- a hard `\n` always starts a new `Layout`
/// line regardless of wrapping, `Layout::break_all_lines`'s own real
/// contract, confirmed via direct source read) -- `Some(f32::MAX)`
/// and `None` are the identical real no-wrap value to `break_all_
/// lines` (`max_advance.unwrap_or(f32::MAX)`), so this needs no new
/// `Option`-typed plumbing through `shaped_layout`/`build_field_
/// layout`'s own existing `f32` parameter, just the right value at
/// the two real call sites that know `state.multiline`.
/// How far, in pixels, a caret may be outside the box and still count as in view when a `wrap`
/// change keeps the scroll: a row's extent, and the caret drawn on it, overlap their neighbors'.
const ROW_SLOP: f64 = 1.0;

/// #285: the scroll offsets `(horizontal, vertical)` that bring the caret, at byte `at_offset` of
/// `layout`, into the content box of `viewport`, from the offsets `from`: moved only as far as the
/// caret needs, and never past the text's own extent.
fn follow_in(
    state: &TextFieldState,
    viewport: (f32, f32),
    layout: Laid<'_>,
    at_offset: usize,
    from: (f64, f64),
) -> (f64, f64) {
    let caret = layout.caret(at_offset, caret_affinity(state), state.caret_width.max(0.0));
    let (vw, vh) = (f64::from(viewport.0), f64::from(viewport.1));
    // R1d: a horizontal move is made in whole pixels (to the one that keeps the caret in view), so
    // that the damage tracker can carry the box by a copy: a glyph moved by a fraction of a
    // pixel is not the same raster. The vertical follow keeps its exact values.
    let follow = |scroll: f64, lo: f64, hi: f64, extent: f64, view: f64, whole: bool| {
        let mut scroll = scroll;
        if lo < scroll {
            scroll = if whole { lo.floor() } else { lo };
        } else if hi > scroll + view {
            scroll = if whole { (hi - view).ceil() } else { hi - view };
        }
        scroll.clamp(0.0, (extent - view).max(0.0))
    };
    let horizontal = if state.wraps() {
        0.0
    } else {
        follow(
            from.0,
            caret.x0,
            caret.x1,
            // Room for the caret after the last character, so the end of the text can be
            // reached with the caret in view, and stays so when the caret moves back.
            (f64::from(layout.full_width()) + f64::from(state.caret_width.max(0.0))).max(caret.x1),
            vw,
            true,
        )
    };
    let vertical = if state.multiline {
        follow(
            from.1,
            caret.y0,
            caret.y1,
            f64::from(layout.height()).max(caret.y1),
            vh,
            false,
        )
    } else {
        from.1
    };
    (horizontal, vertical)
}

/// #285: what `follow_caret` worked an input's scroll out from -- its text, caret, font, wrap
/// mode and box, and the offsets in force -- so an input that did not change is not shaped again.
/// 0.6.13: with the input's scrollbar on the offsets are not in it: a scrollbar or a wheel that
/// moved them away from the caret is not undone until the caret moves or the text changes. An
/// input without the bar keeps the stamp it always had.
fn follow_stamp(
    state: &TextFieldState,
    viewport: (f32, f32),
    horizontal: f64,
    vertical: f64,
) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    state.content.hash64().hash(&mut h);
    state.cursor.hash(&mut h);
    state.font_family.hash(&mut h);
    state.font_weight.to_bits().hash(&mut h);
    state.font_size.to_bits().hash(&mut h);
    state.caret_width.to_bits().hash(&mut h);
    (state.multiline, state.wrap).hash(&mut h);
    (
        state.letter_spacing.to_bits(),
        state.line_height.map(f32::to_bits),
    )
        .hash(&mut h);
    state.font_settings.hash(&mut h);
    state
        .overflow
        .map(engine_core::FieldOverflow::name)
        .hash(&mut h);
    state.preedit.hash(&mut h);
    // 0.6.17: what a fold shows, and the styled ranges' weights and italics, shape the text.
    state.fold_marker().hash(&mut h);
    hash_style_shapes(state, &mut h);
    (viewport.0.to_bits(), viewport.1.to_bits()).hash(&mut h);
    if !state.bar_on() {
        (horizontal.to_bits(), vertical.to_bits()).hash(&mut h);
    }
    h.finish() | 1
}

/// 0.6.13: what `field_content_extent` measured an input's text from: what shapes it (the text,
/// what is shown in its place, the font, the wrap and the width it breaks at), not the caret.
fn extent_stamp(state: &TextFieldState, width: f32) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    state.content.hash64().hash(&mut h);
    state.preedit.hash(&mut h);
    state.placeholder.hash(&mut h);
    state.folded_ranges.hash(&mut h);
    state.fold_marker().hash(&mut h);
    hash_style_shapes(state, &mut h);
    (state.show_whitespace, state.obscured, state.multiline).hash(&mut h);
    state.tab_width.hash(&mut h);
    state.font_family.hash(&mut h);
    state.font_weight.to_bits().hash(&mut h);
    (state.font_size.to_bits(), state.caret_width.to_bits()).hash(&mut h);
    (state.wraps(), width.to_bits()).hash(&mut h);
    (
        state.letter_spacing.to_bits(),
        state.line_height.map(f32::to_bits),
    )
        .hash(&mut h);
    state.font_settings.hash(&mut h);
    // The cursor matters only while a composition is spliced in at it.
    state
        .preedit
        .as_deref()
        .filter(|p| !p.is_empty())
        .map(|_| state.cursor)
        .hash(&mut h);
    h.finish() | 1
}

fn field_max_width(state: &TextFieldState, max_width: f32) -> f32 {
    // #285: broken at the width when the input wraps (`TextFieldState::wraps`), else laid out whole.
    if state.wraps() { max_width } else { f32::MAX }
}

/// `state`'s syntax colors with their ranges mapped to display offsets by `map`, as `draw_field`
/// maps them for the layout it paints.
fn display_syntax_spans(
    state: &TextFieldState,
    map: impl Fn(usize) -> usize,
) -> Vec<(Range<usize>, Color)> {
    state
        .syntax_spans
        .iter()
        .map(|(range, color)| (map(range.start)..map(range.end), *color))
        .collect()
}

/// M39 Phase 4 (§5, §7): `draw_terminal`'s own real `inverse`
/// resolution -- a real `vt100` "reverse video" cell paints with its
/// own foreground and background swapped, real terminal
/// emulator behavior this function makes real for both the background-
/// run loop and the glyph-run loop (both need the identical swap, so
/// this is the one real place it's computed, not duplicated).
///
/// **Real, stated v1 simplification:** a swapped foreground can land on
/// `Color::TRANSPARENT` when the cell's own real background was never
/// set (`TerminalCell`'s own `vt100::Color::Default` sentinel,
/// `engine-py::terminal.rs`'s own `screen_cell_to_terminal_cell`) --
/// painting a genuinely invisible glyph there would be a real, visible
/// bug (inverse text silently vanishing), not a defensible edge case,
/// so this falls back to `Color::BLACK` instead: always legible against
/// whatever the swapped-in background block now is, even though it
/// isn't a true resolution of "the terminal's own real background
/// color" (threading the container's own `PaintProperties.background`
/// through this per-cell path is real, further plumbing this pass
/// doesn't need for a real, legible result).
fn terminal_cell_effective_colors(
    cell: &TerminalCell,
    palette: &ResolvedPalette,
) -> (Color, Color) {
    let fg = palette.foreground_of(cell.fg);
    let bg = palette.background_of(cell.bg);
    if !cell.inverse {
        return (fg, bg);
    }
    let inverse_fg = if bg == Color::TRANSPARENT {
        Color::BLACK
    } else {
        bg
    };
    (inverse_fg, fg)
}

/// M31 Phase 3 (§5, §8): the real substitute for each whitespace
/// character `TextFieldState.show_whitespace` asks to make visible --
/// middle dot for space (`·`, U+00B7) and a rightward arrow for tab
/// (`→`, U+2192), the same real convention VS Code/Sublime Text use.
/// A real, honest v1 simplification: a tab paints as one arrow glyph,
/// not a real glyph spanning to the next tab stop's own column (this
/// codebase tracks no tab-stop width anywhere).
fn whitespace_glyph(c: char) -> char {
    match c {
        ' ' => '\u{B7}',
        '\t' => '\u{2192}',
        other => other,
    }
}

/// M95: the bullet an obscured (password) field shows for every
/// character.
const OBSCURED_GLYPH: char = engine_core::OBSCURED_GLYPH;

/// M95: which paint-only character substitution a field shows --
/// whitespace markers, password bullets (which win), or none. Every
/// substitution is one character for one character, which is what lets
/// `to_display_offset`/`from_display_offset` map cursor and click
/// offsets between the real content and what's shaped.
/// #288: a text input's shaped rows and what maps their text back to the input's `content`.
struct RowsLayout {
    layout: FieldLayout,
    display: String,
    folded: String,
    glyphs: Glyphs,
    content_len: usize,
    folded_ranges: Vec<Range<usize>>,
    marker: String,
}

impl RowsLayout {
    /// A byte offset in `content` as one in the shaped text.
    fn display_offset(&self, offset: usize) -> usize {
        let folded =
            to_display_offset_folded(self.content_len, &self.folded_ranges, &self.marker, offset);
        if self.glyphs.active() {
            to_display_offset(&self.folded, folded, self.glyphs)
        } else {
            folded
        }
    }

    /// The inverse of `to_display`.
    fn content_offset(&self, display_offset: usize) -> usize {
        let folded = if self.glyphs.active() {
            from_display_offset(&self.folded, display_offset, self.glyphs)
        } else {
            display_offset
        };
        from_display_offset_folded(self.content_len, &self.folded_ranges, &self.marker, folded)
    }

    /// The row a caret at shaped offset `d` is in: at a wrap it is the row that starts there.
    fn row_of(&self, d: usize) -> usize {
        let shown = self.layout.shown();
        shown
            .chunk_at(d)
            .rows()
            .find(|row| d < row.text_range().end)
            .map_or_else(|| shown.len().saturating_sub(1), |row| row.index)
    }

    fn range(&self, row: usize) -> Range<usize> {
        self.layout
            .shown()
            .row(row)
            .map_or(0..0, |row| row.text_range())
    }

    /// Where the caret at shaped offset `d` is, sideways (`f64_x`, in the chunk it is in).
    fn caret_x(&self, d: usize) -> f32 {
        let chunk = self.layout.shown().chunk_at(d);
        f64_x(chunk.layout, d.saturating_sub(chunk.start))
    }

    /// Where a caret goes for End on `row`: after its last character, leaving out the line
    /// break, and, on a row that only wraps (the text goes on below), the spaces the wrap fell on.
    fn ink_end(&self, row: usize) -> usize {
        let range = self.range(row);
        let text = &self.display[range.clone()];
        let hard = text.ends_with(['\n', '\r']) || row + 1 >= self.layout.len();
        let trimmed = if hard {
            text.trim_end_matches(['\n', '\r'])
        } else {
            text.trim_end_matches(char::is_whitespace)
        };
        range.start + trimmed.len()
    }
}

/// `from` one step left or right *on screen* (`right`), by cluster or, `word`, by word. A shaping
/// cluster is not always a whole grapheme (a base letter and its combining mark can be two): it
/// goes on until the caret is on a boundary of `text`, the text that was shaped. Shared by text
/// inputs and static text.
/// Whether `line` holds right-to-left text, or is a line of a right-to-left paragraph.
fn line_is_bidi(layout: &parley::Layout<[u8; 4]>, line: &parley::Line<'_, [u8; 4]>) -> bool {
    layout.is_rtl() || line.runs().any(|run| run.is_rtl())
}

/// The caret's box in `layout`: `Cursor::geometry`, kept on the line its side of the offset is on.
///
/// `parley` (0.11.1) finds a caret by the clusters that are its visual neighbors, and takes the
/// neighbor of the last cluster on a line from the next line (of the first, from the line
/// before). Beside a right-to-left letter at the edge of a line that puts the caret on the
/// wrong line. Left-to-right text is answered by `parley` as it is.
fn caret_geometry(
    layout: &parley::Layout<[u8; 4]>,
    cursor: Cursor,
    width: f32,
) -> parley::BoundingBox {
    let bounds = cursor.geometry(layout, width);
    // The cluster the caret belongs to: the one after its offset, or the one before it when the
    // caret sits upstream. (After a line break there is no upstream side to sit on.)
    let before = (cursor.affinity() == Affinity::Upstream)
        .then(|| cursor.index().checked_sub(1))
        .flatten()
        .and_then(|index| parley::Cluster::from_byte_index(layout, index))
        .filter(|cluster| !cluster.is_hard_line_break());
    let trailing = before.is_some();
    let Some(cluster) = before.or_else(|| parley::Cluster::from_byte_index(layout, cursor.index()))
    else {
        return bounds;
    };
    let line = cluster.line();
    let metrics = line.metrics();
    if (bounds.y0 - f64::from(metrics.block_min_coord)).abs() < 0.5 || !line_is_bidi(layout, &line)
    {
        return bounds;
    }
    // The leading edge of the cluster after the offset, the trailing edge of the one before.
    let mut x = cluster.visual_offset().unwrap_or_default();
    if cluster.is_rtl() != trailing {
        x += cluster.advance();
    }
    parley::BoundingBox::new(
        f64::from(x),
        f64::from(metrics.block_min_coord),
        f64::from(x + width),
        f64::from(metrics.block_max_coord),
    )
}

/// The index of the line `cursor`'s caret is drawn on.
fn caret_line(layout: &parley::Layout<[u8; 4]>, cursor: Cursor) -> usize {
    let top = caret_geometry(layout, cursor, 0.0).y0;
    (0..layout.len())
        .filter_map(|i| Some((i, layout.get(i)?.metrics().block_min_coord)))
        .min_by(|a, b| {
            let d = |y: f32| (f64::from(y) - top).abs();
            d(a.1).total_cmp(&d(b.1))
        })
        .map_or(0, |(i, _)| i)
}

/// `to`, the step `parley` took from `from`, corrected at the end of a row beside right-to-left
/// text (see [`caret_geometry`]): a step off the edge of a row goes into the next row when it
/// goes the way the paragraph reads, and into the row before when not. At a line break that is
/// the other side of the break; where a line wraps, the offset the two rows share is one stop,
/// so it is one character into the other row.
fn across_rows(
    layout: &parley::Layout<[u8; 4]>,
    text: &str,
    from: Cursor,
    to: Cursor,
    right: bool,
) -> Cursor {
    let at = caret_line(layout, from);
    let Some(line) = layout.get(at) else {
        return to;
    };
    if !line_is_bidi(layout, &line) || (to != from && caret_line(layout, to) == at) {
        return to;
    }
    // The break the step crosses: the one ending this row, or the one before it.
    let forward = right != layout.is_rtl();
    let crossed = if forward {
        Some(line.break_reason())
    } else {
        at.checked_sub(1)
            .and_then(|i| layout.get(i))
            .map(|before| before.break_reason())
    };
    let index = match crossed {
        Some(parley::BreakReason::Explicit) if forward => line.text_range().end,
        Some(parley::BreakReason::Explicit) => line.text_range().start - 1,
        Some(parley::BreakReason::Regular | parley::BreakReason::Emergency) => {
            let next = if forward {
                Some(at + 1)
            } else {
                at.checked_sub(1)
            };
            // `parley`'s own step, when it did go into the neighboring row.
            if to != from && next == Some(caret_line(layout, to)) {
                return to;
            }
            let (shared, forward_by) = if forward {
                (line.text_range().end, true)
            } else {
                (line.text_range().start, false)
            };
            let mut cursor = unicode_segmentation::GraphemeCursor::new(shared, text.len(), true);
            let found = if forward_by {
                cursor.next_boundary(text, 0)
            } else {
                cursor.prev_boundary(text, 0)
            };
            found.ok().flatten().unwrap_or(shared)
        }
        // The first or the last row of the text: nowhere to go.
        Some(parley::BreakReason::None) | None => return from,
    };
    Cursor::from_byte_index(layout, index, Affinity::Downstream)
}

fn visual_step(
    layout: &parley::Layout<[u8; 4]>,
    text: &str,
    from: Cursor,
    right: bool,
    word: bool,
) -> Cursor {
    let step = |from: Cursor| match (right, word) {
        (true, false) => from.next_visual(layout),
        (false, false) => from.previous_visual(layout),
        (true, true) => from.next_visual_word(layout),
        (false, true) => from.previous_visual_word(layout),
    };
    let mut to = step(from);
    while to != from && !is_grapheme_boundary(text, to.index()) && step(to) != to {
        to = step(to);
    }
    across_rows(layout, text, from, to, right)
}

/// The byte offset of `text` (the text `layout` was shaped from) nearest the point `(x, y)`, always
/// on a grapheme boundary. `Cursor::from_point` stops at every character of a multi-character
/// cluster (parley splits the cluster's advance equally among them), so a click could land
/// between a letter and its combining mark or inside an emoji sequence, and a typed character
/// would then split the grapheme. Shared by every pointer lookup of a text offset, and the
/// vertical caret move.
fn click_offset(layout: &parley::Layout<[u8; 4]>, text: &str, x: f32, y: f32) -> usize {
    let index = Cursor::from_point(layout, x, y).index();
    snap_to_grapheme(layout, text, index, x)
}

/// `index`, or when it is inside a grapheme of `text`, the start or the end of that grapheme,
/// whichever of the two carets is nearer `x` on screen (so a right-to-left run, where the start
/// is on the right, needs no special case). Costs one boundary test for the common case of an
/// index that is already on a boundary.
fn snap_to_grapheme(layout: &parley::Layout<[u8; 4]>, text: &str, index: usize, x: f32) -> usize {
    if is_grapheme_boundary(text, index) {
        return index;
    }
    let mut before = unicode_segmentation::GraphemeCursor::new(index, text.len(), true);
    let mut after = unicode_segmentation::GraphemeCursor::new(index, text.len(), true);
    let (Ok(start), Ok(end)) = (before.prev_boundary(text, 0), after.next_boundary(text, 0)) else {
        return index;
    };
    let (start, end) = (start.unwrap_or(0), end.unwrap_or(text.len()));
    // The leading edge of the grapheme's first cluster and the trailing edge of its last.
    let edge = |offset: usize, affinity: Affinity| {
        let cursor = Cursor::from_byte_index(layout, offset, affinity);
        caret_geometry(layout, cursor, 0.0).x0 as f32
    };
    let (left, right) = (
        edge(start, Affinity::Downstream),
        edge(end, Affinity::Upstream),
    );
    if (x - left).abs() <= (x - right).abs() {
        start
    } else {
        end
    }
}

/// `offset`, or when it is inside a grapheme of `text`, the start of that grapheme: a shaping
/// cluster can begin at a combining mark.
fn grapheme_start(text: &str, offset: usize) -> usize {
    if is_grapheme_boundary(text, offset) {
        return offset;
    }
    unicode_segmentation::GraphemeCursor::new(offset, text.len(), true)
        .prev_boundary(text, 0)
        .ok()
        .flatten()
        .unwrap_or(offset)
}

/// Whether byte `offset` of `text` is between two grapheme clusters (or at an end).
fn is_grapheme_boundary(text: &str, offset: usize) -> bool {
    if let (Some(&before), Some(&after)) = (
        offset.checked_sub(1).and_then(|i| text.as_bytes().get(i)),
        text.as_bytes().get(offset),
    ) {
        // Two ASCII characters are two graphemes, but a carriage return and a line feed.
        if before.is_ascii() && after.is_ascii() && (before, after) != (b'\r', b'\n') {
            return true;
        }
    }
    unicode_segmentation::GraphemeCursor::new(offset, text.len(), true)
        .is_boundary(text, 0)
        .unwrap_or(true)
}

/// The side of its offset the caret of `state` sits on (`TextFieldState::caret_upstream`):
/// downstream unless a visual arrow key put it upstream at this very offset, and while a
/// composition is shown (its end is the caret then).
fn caret_affinity(state: &TextFieldState) -> Affinity {
    let composing = state.preedit.as_deref().is_some_and(|p| !p.is_empty());
    if !composing && state.caret_upstream == Some(state.cursor) {
        Affinity::Upstream
    } else {
        Affinity::Downstream
    }
}

/// The x of the caret at shaped offset `d`.
fn f64_x(layout: &parley::Layout<[u8; 4]>, d: usize) -> f32 {
    let cursor = Cursor::from_byte_index(layout, d, Affinity::Downstream);
    caret_geometry(layout, cursor, 0.0).x0 as f32
}

/// 0.5.6 (#165): a field's shaped layout, the map from a byte offset in its
/// content to one in what is shaped, and where the caret is (in content bytes).
/// `FieldGeometry` and the text that was shaped.
type FieldGeometryShown<'s> = (
    FieldLayout,
    Box<dyn Fn(usize) -> usize>,
    usize,
    Cow<'s, str>,
);

type FieldGeometry = (FieldLayout, Box<dyn Fn(usize) -> usize>, usize);

#[derive(Clone, Copy)]
struct Glyphs {
    whitespace: bool,
    obscured: bool,
    /// New (TRE-9): the tab width in columns while the text has a tab to expand, else 0. Unlike the
    /// two substitutions above, a tab becomes several characters, so the text it makes is longer.
    tab: u32,
    /// `tab_stops` are set: a tab is one mark that shaping spaces, not columns of cells.
    stops: bool,
}

impl Glyphs {
    fn of(state: &TextFieldState) -> Self {
        Self {
            whitespace: state.show_whitespace,
            obscured: state.obscured,
            // The scan is a `memchr`, and the text may only have the tab inside a fold: the width
            // is then used for nothing, which is harmless.
            tab: if !state.obscured
                && (state.content.contains('\t')
                    || (state.font_settings.tabs.is_some() && has_tab_marks(&state.content)))
            {
                state.tab_width.clamp(1, engine_core::MAX_TAB_WIDTH)
            } else {
                0
            },
            stops: state.font_settings.tabs.is_some(),
        }
    }

    /// Static text: only tabs expand, to `width` columns or to the node's stops.
    fn tabs(options: &TextOptions) -> Self {
        Self {
            whitespace: false,
            obscured: false,
            tab: options.tab_width.clamp(1, engine_core::MAX_TAB_WIDTH),
            stops: options.font_settings.tabs.is_some(),
        }
    }

    /// Whether static text `content` has anything to show as something else.
    fn expands(content: &str, options: &TextOptions) -> bool {
        content.contains('\t') || (options.font_settings.tabs.is_some() && has_tab_marks(content))
    }

    fn active(self) -> bool {
        self.whitespace || self.obscured || self.tab > 0
    }

    fn glyph(self, c: char) -> char {
        if self.obscured {
            OBSCURED_GLYPH
        } else if self.whitespace {
            whitespace_glyph(c)
        } else {
            c
        }
    }
}

/// `draw_field`'s own real, paint-only transform -- `content` itself
/// is never touched (`TextFieldState.show_whitespace`'s own doc
/// comment); this only ever changes what gets shaped and painted.
fn substitute(content: &str, glyphs: Glyphs) -> String {
    if glyphs.tab == 0 {
        return content.chars().map(|c| glyphs.glyph(c)).collect();
    }
    let mut columns = Columns::new(glyphs);
    let mut out = String::with_capacity(content.len() + 8);
    for c in content.chars() {
        columns.show(c).push_to(&mut out);
    }
    out
}

/// New (TRE-9): what one character of the text becomes as it is shaped. Everything but a tab is
/// one character for one (see `Glyphs::glyph`); a tab is the characters that fill it to its stop.
#[derive(Clone, Copy)]
enum Shown {
    One(char),
    /// `cells` columns wide: no-break spaces (U+00A0, which never collapse or wrap), the first
    /// an arrow when `show_whitespace` is on.
    Tab {
        cells: usize,
        arrow: bool,
        /// One mark for `tab_stops` to space, not cells.
        mark: bool,
    },
}

impl Shown {
    /// How many characters it is in the shaped text.
    fn chars(self) -> usize {
        match self {
            Shown::One(_) => 1,
            Shown::Tab { cells, .. } => cells,
        }
    }

    /// Its length in the shaped text, in bytes.
    fn len(self) -> usize {
        match self {
            Shown::One(c) => c.len_utf8(),
            Shown::Tab { cells, arrow, .. } => {
                let first = if arrow {
                    whitespace_glyph('\t').len_utf8()
                } else {
                    NO_BREAK_SPACE.len_utf8()
                };
                first + (cells - 1) * NO_BREAK_SPACE.len_utf8()
            }
        }
    }

    fn push_to(self, out: &mut String) {
        match self {
            Shown::One(c) => out.push(c),
            Shown::Tab { cells, arrow, mark } => {
                out.push(match (mark, arrow) {
                    (false, false) => NO_BREAK_SPACE,
                    (false, true) => whitespace_glyph('\t'),
                    (true, false) => TAB_MARK,
                    (true, true) => ARROW_MARK,
                });
                out.extend(std::iter::repeat_n(NO_BREAK_SPACE, cells - 1));
            }
        }
    }
}

/// New (TRE-9): the column a walk along the text has reached, to say how wide each tab is. A column
/// is a cell of a monospace grid: a character takes its `unicode-width` (2 for a wide East Asian
/// one, 0 for a combining mark or a control), and a line break starts the count again. Characters
/// joined by a zero-width joiner count each part.
struct Columns {
    glyphs: Glyphs,
    column: usize,
}

impl Columns {
    fn new(glyphs: Glyphs) -> Self {
        Self { glyphs, column: 0 }
    }

    fn show(&mut self, c: char) -> Shown {
        if c == '\t' && self.glyphs.tab > 0 {
            let width = self.glyphs.tab as usize;
            let cells = if self.glyphs.stops {
                1
            } else {
                width - self.column % width
            };
            self.column += cells;
            return Shown::Tab {
                cells,
                arrow: self.glyphs.whitespace,
                mark: self.glyphs.stops,
            };
        }
        if c == '\n' {
            self.column = 0;
        } else {
            self.column += unicode_width::UnicodeWidthChar::width(c).unwrap_or(0);
        }
        Shown::One(match self.glyphs.glyph(c) {
            TAB_MARK if self.glyphs.stops => '\u{88}',
            ARROW_MARK if self.glyphs.stops => '\u{FDD1}',
            shown => shown,
        })
    }
}

/// New (TRE-9): static text shown with its tabs expanded, or `None` when it has no tab (the
/// common case, which costs one scan). The copy has the expanded content with its spans and
/// selection moved to match; every query on static text runs on it and maps its answer back
/// with the `Glyphs` it returns.
fn tabbed(state: &TextState) -> Option<(TextState, Glyphs)> {
    if !Glyphs::expands(&state.content, &state.options) {
        return None;
    }
    let glyphs = Glyphs::tabs(&state.options);
    let mut shown = state.clone();
    shown.content = substitute(&state.content, glyphs);
    remap_options(&mut shown.options, &state.content, glyphs);
    Some((shown, glyphs))
}

/// The spans and selection of `options`, which are byte offsets into `content`, moved to the
/// same places in `substitute(content, glyphs)`.
fn remap_options(options: &mut TextOptions, content: &str, glyphs: Glyphs) {
    if options.spans.is_empty() && options.selection.is_none() {
        return;
    }
    // One pass for every offset (`to_display_offset` for each would be a walk of the text per
    // span): `shown[o]` is what it gives for `o`.
    let mut columns = Columns::new(glyphs);
    let mut shown = vec![0; content.len() + 1];
    let mut after = 0;
    for (i, c) in content.char_indices() {
        shown[i] = after;
        after += columns.show(c).len();
        shown[i + 1..=i + c.len_utf8()].fill(after);
    }
    let map = |offset: usize| shown[offset.min(content.len())];
    for span in &mut options.spans {
        span.start = map(span.start);
        span.end = map(span.end);
    }
    if let Some((anchor, focus)) = &mut options.selection {
        *anchor = map(*anchor);
        *focus = map(*focus);
    }
}

/// A byte offset of the shown text as one of `content`; one inside a character (a tab is many
/// shown characters) goes to the character's end when `up`, else to its start.
fn snap_display_offset(content: &str, display_offset: usize, glyphs: Glyphs, up: bool) -> usize {
    let mut columns = Columns::new(glyphs);
    let mut acc = 0;
    for (i, c) in content.char_indices() {
        if acc >= display_offset {
            return i;
        }
        acc += columns.show(c).len();
        if display_offset < acc {
            return if up { i + c.len_utf8() } else { i };
        }
    }
    content.len()
}

/// The access lines of a tabbed text's shown form, as lines of `content`: offsets are
/// `content`'s, and a tab's shown characters are one entry (the first's place, all their widths).
fn collapse_tabs(
    lines: Vec<engine_core::AccessLine>,
    content: &str,
    glyphs: Glyphs,
) -> Vec<engine_core::AccessLine> {
    // Per character of `content`: its byte offset, and how many shown characters it is.
    let mut columns = Columns::new(glyphs);
    let mut shown_at = 0;
    let mut table: Vec<(usize, usize, usize)> = Vec::new(); // (content byte, shown byte, shown chars)
    for (i, c) in content.char_indices() {
        let shown = columns.show(c);
        table.push((i, shown_at, shown.chars()));
        shown_at += shown.len();
    }
    let place = |display: usize| table.partition_point(|t| t.1 < display);
    lines
        .into_iter()
        .map(|mut line| {
            let first = place(line.start);
            let last = place(line.end);
            let mut at = 0;
            let mut chars = Vec::with_capacity(last.saturating_sub(first));
            for &(_, _, count) in &table[first..last.max(first)] {
                let part =
                    &line.chars[at.min(line.chars.len())..(at + count).min(line.chars.len())];
                at += count;
                let x = part.iter().map(|p| p.0).fold(f32::INFINITY, f32::min);
                let width: f32 = part.iter().map(|p| p.1).sum();
                chars.push(if part.is_empty() {
                    line.chars.last().map_or((0.0, 0.0), |l| (l.0 + l.1, 0.0))
                } else {
                    (x, width)
                });
            }
            let content_offset =
                |display: usize| table.get(place(display)).map_or(content.len(), |t| t.0);
            line.rtl = line
                .rtl
                .iter()
                .map(|r| content_offset(r.start)..content_offset(r.end))
                .collect();
            line.start = content_offset(line.start);
            line.end = content_offset(line.end);
            line.chars = chars;
            line
        })
        .collect()
}

/// Maps a real byte offset into `content` to the corresponding byte
/// offset into `substitute_whitespace(content)` -- correct because the
/// substitution is exactly one real char in for one real char out,
/// even though `·`/`→` are multi-byte in UTF-8 while the space/tab
/// they replace are one byte each, so `content`'s own real cursor/
/// selection byte offsets can't be used against the substituted
/// `Layout` directly without this.
fn to_display_offset(content: &str, original_offset: usize, glyphs: Glyphs) -> usize {
    if glyphs.tab > 0 {
        let mut columns = Columns::new(glyphs);
        let mut shown = 0;
        for (i, c) in content.char_indices() {
            if i >= original_offset {
                break;
            }
            shown += columns.show(c).len();
        }
        return shown;
    }
    content
        .char_indices()
        .take_while(|&(i, _)| i < original_offset)
        .map(|(_, c)| glyphs.glyph(c).len_utf8())
        .sum()
}

/// `to_display_offset`'s own real inverse -- `hit_test_position`'s own
/// real need, translating a real click's resolved *display*-space byte
/// offset back into `content`'s real byte space before it's stored as
/// `TextFieldState.cursor`.
fn from_display_offset(content: &str, display_offset: usize, glyphs: Glyphs) -> usize {
    if glyphs.tab > 0 {
        // A spot inside a tab's width goes to the nearer end of the tab (the first on a tie): a
        // caret is never inside a character. Elsewhere as below: inside a character, past it.
        let mut columns = Columns::new(glyphs);
        let mut acc = 0;
        for (i, c) in content.char_indices() {
            if acc >= display_offset {
                return i;
            }
            let shown = columns.show(c);
            let end = acc + shown.len();
            if display_offset < end {
                let nearer_start = matches!(shown, Shown::Tab { .. })
                    && display_offset - acc <= end - display_offset;
                return if nearer_start { i } else { i + c.len_utf8() };
            }
            acc = end;
        }
        return content.len();
    }
    let mut acc = 0;
    for (i, c) in content.char_indices() {
        if acc >= display_offset {
            return i;
        }
        acc += glyphs.glyph(c).len_utf8();
    }
    content.len()
}

/// M31 Phase 5 (§5, §8): real, paint-only content folding -- the real
/// visible marker a folded range collapses to (`⋯`, U+22EF MIDLINE
/// HORIZONTAL ELLIPSIS, the same real "something is hidden here" glyph
/// convention VS Code/Sublime Text both use, not a silent vanish).
const FOLD_MARKER: &str = "\u{22EF}";

/// 0.6.17: what a fold shows in `state`: its own `fold_marker`, else the default.
fn marker_of(state: &TextFieldState) -> &str {
    state.fold_marker().unwrap_or(FOLD_MARKER)
}

/// One real stretch of `content` on the real content-to-display
/// mapping every fold-aware function below walks identically --
/// either passed through byte-for-byte (`Verbatim`) or collapsed to
/// one real `FOLD_MARKER` glyph (`Folded`). Factored out once so
/// `elide_folded_ranges`/`to_display_offset_folded`/`from_display_
/// offset_folded` can never silently disagree about where a fold's
/// own real boundaries fall.
enum FoldSegment {
    Verbatim(Range<usize>),
    Folded(Range<usize>),
}

/// Real, defensive normalization of `folded` against `content_len` --
/// `engine-core` never validates `TextFieldState.folded_ranges`
/// itself (`syntax_spans`'s own identical real "the app's own
/// concern" contract), so a malformed real range (out of order,
/// overlapping, out of bounds) is skipped here rather than corrupting
/// every real offset computed downstream of it.
fn fold_segments(content_len: usize, folded: &[Range<usize>]) -> Vec<FoldSegment> {
    let mut segments = Vec::new();
    let mut cursor = 0;
    for range in folded {
        if range.start < cursor || range.end <= range.start || range.end > content_len {
            continue;
        }
        if range.start > cursor {
            segments.push(FoldSegment::Verbatim(cursor..range.start));
        }
        segments.push(FoldSegment::Folded(range.clone()));
        cursor = range.end;
    }
    if cursor < content_len {
        segments.push(FoldSegment::Verbatim(cursor..content_len));
    }
    segments
}

/// `draw_field`'s own real, paint-only transform -- `state.content`
/// itself is never touched (`TextFieldState.folded_ranges`'s own doc
/// comment); every real folded byte range collapses into one real
/// `FOLD_MARKER` glyph. M67 (§8): returns `Cow<'_, str>` -- `folded`
/// empty (a text field with no active folding at all, the overwhelming
/// common real case) borrows `content` directly with zero allocation;
/// only a real, non-empty fold set pays the real `String::with_
/// capacity`/copy this always paid unconditionally before -- found and
/// adversarially verified by a `/review-project` pass.
fn elide_folded_ranges<'a>(
    content: &'a str,
    folded: &[Range<usize>],
    marker: &str,
) -> Cow<'a, str> {
    if folded.is_empty() {
        return Cow::Borrowed(content);
    }
    let mut out = String::with_capacity(content.len());
    for segment in fold_segments(content.len(), folded) {
        match segment {
            FoldSegment::Verbatim(range) => out.push_str(&content[range]),
            FoldSegment::Folded(_) => out.push_str(marker),
        }
    }
    Cow::Owned(out)
}

/// Maps a real byte offset into `content` to the corresponding byte
/// offset into `elide_folded_ranges(content, folded)`. A real clamp
/// for an offset landing *inside* a real folded range: resolves to
/// right after that fold's own real marker, the same "can't usefully
/// distinguish a position inside genuinely hidden content" reasoning
/// `to_display_offset`'s own real one-char-in-one-char-out design
/// never has to make. M38 Phase 3 (§5, §8): `engine-core`'s own
/// `Tree::snap_out_of_fold` now applies the identical convention
/// directly to `TextFieldState.cursor` for `Home`/`End`/`ArrowUp`/
/// `ArrowDown`, so this clamp is no longer the *only* real defense --
/// but it's still a genuinely necessary fallback for every other path
/// that can still place `cursor` inside a fold (a real click via
/// `Tree::set_text_field_cursor`'s own hit-test, a programmatic move,
/// or a future caller this file can't see), not dead code once those
/// four keys became fold-aware.
fn to_display_offset_folded(
    content_len: usize,
    folded: &[Range<usize>],
    marker: &str,
    offset: usize,
) -> usize {
    // No folds: one verbatim segment, the identity up to the end of the text.
    if folded.is_empty() {
        return offset.min(content_len);
    }
    let mut display = 0;
    for segment in fold_segments(content_len, folded) {
        match segment {
            FoldSegment::Verbatim(range) => {
                if offset <= range.end {
                    return display + offset.saturating_sub(range.start);
                }
                display += range.end - range.start;
            }
            FoldSegment::Folded(range) => {
                if offset < range.end {
                    return display + marker.len();
                }
                display += marker.len();
            }
        }
    }
    display
}

/// `to_display_offset_folded`'s own real inverse -- `hit_test_
/// position`'s own real need, translating a real click's resolved
/// *display*-space byte offset (against the real folded/elided
/// layout) back into `content`'s own real byte space. A click
/// resolving inside a real marker's own glyph lands at that fold's
/// own real start byte -- clicking a collapsed "⋯" is a real,
/// reasonable place to land a caret right before what it hides.
fn from_display_offset_folded(
    content_len: usize,
    folded: &[Range<usize>],
    marker: &str,
    display_offset: usize,
) -> usize {
    if folded.is_empty() {
        return display_offset.min(content_len);
    }
    let mut display = 0;
    for segment in fold_segments(content_len, folded) {
        match segment {
            FoldSegment::Verbatim(range) => {
                let len = range.end - range.start;
                if display_offset <= display + len {
                    return range.start + (display_offset - display);
                }
                display += len;
            }
            FoldSegment::Folded(range) => {
                if display_offset < display + marker.len() {
                    return range.start;
                }
                display += marker.len();
            }
        }
    }
    content_len
}

/// 0.6.17: the map from a byte offset in a text input's `content` to the same place in what is
/// shaped (folds collapsed, then whitespace or bullets shown), built once for a call that maps
/// many offsets (the spans): the folds are segmented once and found by binary search, and the
/// one-character-for-one-character substitution is a running sum over the text made on first
/// use. Gives what `to_display_offset_folded` and then `to_display_offset` give, offset by offset.
struct DisplayMap<'a> {
    /// No folds and no substitution: every offset maps to itself (up to `content_len`), and
    /// nothing below is built.
    identity: bool,
    content_len: usize,
    segments: Vec<FoldSegment>,
    /// Where each segment starts in the folded text.
    starts: Vec<usize>,
    /// The folded text's length: where an offset past every segment lands.
    folded_len: usize,
    marker_len: usize,
    folded: Cow<'a, str>,
    glyphs: Glyphs,
    /// `sums[k]`: the shaped length of the folded text's characters that start before byte `k`.
    sums: std::cell::OnceCell<Vec<usize>>,
}

impl<'a> DisplayMap<'a> {
    /// Whether `map` is the identity on offsets within the text (no folds, no substitution).
    fn is_identity(&self) -> bool {
        self.identity
    }

    fn new(
        content_len: usize,
        folded_ranges: &[Range<usize>],
        marker: &str,
        folded: Cow<'a, str>,
        glyphs: Glyphs,
    ) -> Self {
        if folded_ranges.is_empty() && !glyphs.active() {
            return Self {
                identity: true,
                content_len,
                segments: Vec::new(),
                starts: Vec::new(),
                folded_len: content_len,
                marker_len: marker.len(),
                folded,
                glyphs,
                sums: std::cell::OnceCell::new(),
            };
        }
        let segments = fold_segments(content_len, folded_ranges);
        let mut starts = Vec::with_capacity(segments.len());
        let mut at = 0;
        for segment in &segments {
            starts.push(at);
            at += match segment {
                FoldSegment::Verbatim(range) => range.end - range.start,
                FoldSegment::Folded(_) => marker.len(),
            };
        }
        Self {
            identity: false,
            content_len,
            segments,
            starts,
            folded_len: at,
            marker_len: marker.len(),
            folded,
            glyphs,
            sums: std::cell::OnceCell::new(),
        }
    }

    /// `to_display_offset_folded`: an offset in `content` as one in the folded text.
    fn folded(&self, offset: usize) -> usize {
        let at = self.segments.partition_point(|segment| match segment {
            FoldSegment::Verbatim(range) => offset > range.end,
            FoldSegment::Folded(range) => offset >= range.end,
        });
        match self.segments.get(at) {
            Some(FoldSegment::Verbatim(range)) => {
                self.starts[at] + offset.saturating_sub(range.start)
            }
            Some(FoldSegment::Folded(_)) => self.starts[at] + self.marker_len,
            None => self.folded_len,
        }
    }

    /// An offset in `content` as one in the shaped text.
    fn map(&self, offset: usize) -> usize {
        if self.identity {
            return offset.min(self.content_len);
        }
        let folded = self.folded(offset);
        if !self.glyphs.active() {
            return folded;
        }
        let sums = self.sums.get_or_init(|| {
            let mut sums = vec![0; self.folded.len() + 1];
            let mut shaped = 0;
            let mut columns = Columns::new(self.glyphs);
            for (at, c) in self.folded.char_indices() {
                shaped += if self.glyphs.tab > 0 {
                    columns.show(c).len()
                } else {
                    self.glyphs.glyph(c).len_utf8()
                };
                for sum in &mut sums[at + 1..=at + c.len_utf8()] {
                    *sum = shaped;
                }
            }
            sums
        });
        sums[folded.min(self.folded.len())]
    }
}

/// The shaped spans (`field_text_spans`) of the inputs lately shaped, most recent first, so that the
/// many asks of one keystroke (the geometry of the caret, the extent, the rows, the layout and its
/// memo key) share one `Vec<TextSpan>` rather than each building and cloning every range's family
/// and settings. Only for the plain case: no fold, no substitution and no composition (the offsets
/// are the content's own), the text is ASCII (a range is skipped only when it runs past the end,
/// which the length in the key settles) and the input's `style_stamp` is set (it is new with every
/// change of the `style_spans`).
#[derive(Default)]
struct SpanCache(Mutex<Vec<KeptSpans>>);

/// An input's `style_stamp` and content length, and the spans they were shaped to.
type KeptSpans = (u64, usize, Arc<Vec<TextSpan>>);

impl SpanCache {
    const KEPT: usize = 4;

    /// The spans `build` makes for `state`, from the last time if `identity` (the map from content
    /// offsets to shaped ones is the identity) and the spans are what they were.
    fn get(
        &self,
        state: &TextFieldState,
        identity: bool,
        build: impl FnOnce() -> Vec<TextSpan>,
    ) -> Arc<Vec<TextSpan>> {
        if !identity
            || state.style_stamp == 0
            || state.style_spans().is_empty()
            || !state.content.is_ascii()
        {
            return Arc::new(build());
        }
        let (stamp, length) = (state.style_stamp, state.content.len());
        let mut kept = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(at) = kept
            .iter()
            .position(|entry| entry.0 == stamp && entry.1 == length)
        {
            let entry = kept.remove(at);
            let spans = Arc::clone(&entry.2);
            kept.insert(0, entry);
            return spans;
        }
        let spans = Arc::new(build());
        kept.insert(0, (stamp, length, Arc::clone(&spans)));
        kept.truncate(Self::KEPT);
        spans
    }
}

/// 0.6.17: a text input's `style_spans`, and the color of its fold markers, as spans over the shaped
/// text. `make_map` makes, only if there is anything to map, the function that takes a byte offset
/// in `content` to the same place in the shaped text (its flag is whether the offset starts a
/// range: a composition spliced in at the caret goes before a range that starts there, and inside
/// one that spans it); `folds` is `false` while a composition is spliced in (the folds are not
/// applied then). A range outside the text or inside a character is skipped. Empty, and free, for
/// an input with neither.
fn field_text_spans<M: Fn(usize, bool) -> usize>(
    state: &TextFieldState,
    folds: bool,
    make_map: impl FnOnce() -> M,
) -> Vec<TextSpan> {
    let styled = state.style_spans();
    let marker_color = state
        .fold_marker_color()
        .filter(|_| folds && !state.folded_ranges.is_empty());
    if styled.is_empty() && marker_color.is_none() {
        return Vec::new();
    }
    let map = make_map();
    let content = &state.content;
    let mut out = Vec::with_capacity(styled.len());
    for span in styled {
        let range = &span.range;
        if range.start >= range.end
            || range.end > content.len()
            || !content.is_char_boundary(range.start)
            || !content.is_char_boundary(range.end)
        {
            continue;
        }
        out.push(TextSpan {
            start: map(range.start, true),
            end: map(range.end, false),
            color: span.color,
            weight: span.weight,
            italic: span.italic,
            underline: span.underline,
            underline_style: span.underline_style,
            underline_color: span.underline_color,
            strikethrough: span.strikethrough,
            font_size: span.font_size,
            font_family: span.font_family.clone(),
            font_settings: span.font_settings.clone(),
            ..TextSpan::default()
        });
    }
    // The marker's own color goes last, so it wins over every range that covers the fold.
    if let Some(color) = marker_color {
        for segment in fold_segments(content.len(), &state.folded_ranges) {
            if let FoldSegment::Folded(range) = segment {
                out.push(TextSpan {
                    start: map(range.start, true),
                    end: map(range.end, false),
                    color: Some(color),
                    ..TextSpan::default()
                });
            }
        }
    }
    out
}

/// 0.6.17: where each logical line of a text input sits in its shaped text: see
/// `TextRenderer::field_line_rect`.
struct FieldLineBlocks {
    /// What the blocks were worked out from (`lines_stamp`).
    stamp: u64,
    /// The height of the whole shaped text, which its vertical alignment places by.
    height: f32,
    /// Per logical line, its block's `(top, bottom)` in the shaped text's own coordinates: from
    /// the top of its first visual row to the bottom of its last. `None` for a line a fold hides.
    lines: Vec<Option<(f32, f32)>>,
    /// The lines that are not hidden, in order (so their blocks are too).
    shown: Vec<usize>,
}

impl FieldLineBlocks {
    /// The blocks of every logical line of `state`'s content in `layout`, with `map` taking a byte
    /// offset in `content` to one in the shaped text.
    ///
    /// A line is hidden when the line feed before it is inside a fold: the shaped text then
    /// continues the row of the line the fold began on, whose block runs on down to the next line
    /// that is not hidden. So a fold from the middle of line 3 to the middle of line 7 hides lines
    /// 4 to 7, and line 3 is as tall as the rows it now shows.
    fn build(
        state: &TextFieldState,
        layout: Laid<'_>,
        folds: bool,
        map: &dyn Fn(usize) -> usize,
        stamp: u64,
    ) -> Self {
        let content = state.content.as_bytes();
        let mut starts = vec![0usize];
        starts.extend(
            content
                .iter()
                .enumerate()
                .filter(|&(_, &b)| b == b'\n')
                .map(|(at, _)| at + 1),
        );
        let height = layout.height();
        if layout.is_empty() {
            // An empty text has no rows but one line, as tall as the caret there.
            let caret = layout.caret(0, Affinity::Downstream, 0.0);
            return Self {
                stamp,
                height,
                lines: vec![Some((caret.y0 as f32, caret.y1 as f32)); starts.len()],
                shown: (0..starts.len()).collect(),
            };
        }
        let folded: Vec<Range<usize>> = if folds {
            fold_segments(content.len(), &state.folded_ranges)
                .into_iter()
                .filter_map(|segment| match segment {
                    FoldSegment::Folded(range) => Some(range),
                    FoldSegment::Verbatim(_) => None,
                })
                .collect()
        } else {
            Vec::new()
        };
        // The shown lines, each with the row it starts on.
        let rows = layout.len();
        // The first row that ends after `d`, by binary search over the rows (they ascend).
        let row_of = |d: usize| {
            let (mut low, mut high) = (0, rows);
            while low < high {
                let mid = low + (high - low) / 2;
                if layout.row(mid).is_some_and(|l| l.text_range().end <= d) {
                    low = mid + 1;
                } else {
                    high = mid;
                }
            }
            low.min(rows - 1)
        };
        let mut shown: Vec<(usize, usize)> = Vec::new();
        let mut fold = 0;
        for (line, &start) in starts.iter().enumerate() {
            let hidden = line > 0 && {
                let feed = start - 1;
                while fold < folded.len() && folded[fold].end <= feed {
                    fold += 1;
                }
                fold < folded.len() && folded[fold].start <= feed
            };
            if !hidden {
                shown.push((line, row_of(map(start))));
            }
        }
        let top_of = |row: usize| layout.row(row).map_or(0.0, |l| l.top());
        let bottom_of = |row: usize| layout.row(row).map_or(0.0, |l| l.bottom());
        let mut lines = vec![None; starts.len()];
        for (at, &(line, row)) in shown.iter().enumerate() {
            let top = top_of(row);
            // A block ends where the next one begins, so they tile (a row's own extent is
            // rounded out and overlaps its neighbors' by a pixel); the last one at its last row.
            let bottom = match shown.get(at + 1) {
                Some(&(_, next)) if top_of(next) > top => top_of(next),
                Some(&(_, next)) => bottom_of(next.saturating_sub(1).max(row)),
                None => bottom_of(rows - 1),
            };
            lines[line] = Some((top, bottom));
        }
        Self {
            stamp,
            height,
            lines,
            shown: shown.into_iter().map(|(line, _)| line).collect(),
        }
    }
}

/// 0.6.17: what `FieldLineBlocks` of text input `state` shaped in `width` are worked out from: what
/// shapes its text (the text, what is shown in its place, the font, the styled ranges' weights and
/// italics, the wrap and the width it breaks at), not the caret or any color.
fn lines_stamp(state: &TextFieldState, width: f32) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    state.content.hash64().hash(&mut h);
    state.folded_ranges.hash(&mut h);
    state.fold_marker().hash(&mut h);
    (state.show_whitespace, state.obscured, state.multiline).hash(&mut h);
    state.tab_width.hash(&mut h);
    state.font_family.hash(&mut h);
    state.font_weight.to_bits().hash(&mut h);
    state.font_size.to_bits().hash(&mut h);
    (state.wraps(), width.to_bits()).hash(&mut h);
    (
        state.letter_spacing.to_bits(),
        state.line_height.map(f32::to_bits),
    )
        .hash(&mut h);
    state.font_settings.hash(&mut h);
    hash_style_shapes(state, &mut h);
    let preedit = state.preedit.as_deref().filter(|p| !p.is_empty());
    preedit.hash(&mut h);
    preedit.map(|_| state.cursor).hash(&mut h);
    h.finish() | 1
}

/// 0.6.17: the part of `state`'s `style_spans` that changes how wide its text is.
fn hash_style_shapes(state: &TextFieldState, h: &mut impl std::hash::Hasher) {
    use std::hash::Hash;
    for span in state.style_spans() {
        (span.range.start, span.range.end).hash(h);
        span.weight.map(f32::to_bits).hash(h);
        span.italic.hash(h);
        span.font_size.map(f32::to_bits).hash(h);
        span.font_family.hash(h);
        span.font_settings.hash(h);
    }
    // Which characters are inline nodes changes what is shaped.
    for inline in state.inline_nodes() {
        inline.offset.hash(h);
        (inline.width.to_bits(), inline.height.to_bits()).hash(h);
    }
}

/// 0.6.11: the three colors a text input paints besides its text: what `draw_field_with` takes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FieldColors {
    pub placeholder: Color,
    pub caret: Color,
    pub selection: Color,
    /// How the images of the field's inline nodes are painted.
    pub images: InlineImagePaint,
}

/// How a field's inline node images are painted: the node's opacity, and the field's box, in the
/// scene's coordinates, that none reaches out of (`None`: not cut).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct InlineImagePaint {
    pub opacity: f32,
    pub clip: Option<Rect>,
}

impl Default for InlineImagePaint {
    fn default() -> Self {
        Self {
            opacity: 1.0,
            clip: None,
        }
    }
}

/// Puts the image of one inline node into `rect`, stretched to it (the box keeps the shape the
/// app gave), from the texture `ImageTextureCache` uploaded for it. An image too large to upload
/// has none, and leaves its box empty.
fn paint_inline_image(
    scene: &mut Scene,
    image: &peniko::ImageData,
    rect: Rect,
    paint: InlineImagePaint,
) {
    let (width, height) = (image.width, image.height);
    let shown = paint.clip.map_or(rect, |clip| rect.intersect(clip));
    if width == 0
        || height == 0
        || width > crate::image_cache::MAX_IMAGE_DIMENSION
        || height > crate::image_cache::MAX_IMAGE_DIMENSION
        || paint.opacity <= 0.0
        || shown.width() <= 0.0
        || shown.height() <= 0.0
    {
        return;
    }
    let texels = peniko::kurbo::Affine::translate((rect.x0, rect.y0))
        * peniko::kurbo::Affine::scale_non_uniform(
            rect.width() / f64::from(width),
            rect.height() / f64::from(height),
        );
    let faded = paint.opacity < 1.0;
    if faded {
        scene.push_layer(None, None, Some(paint.opacity), None, None);
    }
    scene.set_paint(vello_common::paint::Image {
        image: vello_common::paint::ImageSource::external_texture(
            crate::image_cache::inline_texture_id(image.data.id()),
            vello_common::paint::TextureRegion::Full,
            true,
        ),
        sampler: peniko::ImageSampler {
            x_extend: peniko::Extend::Pad,
            y_extend: peniko::Extend::Pad,
            quality: peniko::ImageQuality::Medium,
            ..Default::default()
        },
    });
    scene.set_paint_transform(texels);
    scene.fill_rect(&shown);
    scene.reset_paint_transform();
    if faded {
        scene.pop_layer();
    }
}

impl FieldColors {
    /// A field with a color of its own: each of the three is the field's own setting, or
    /// `text` at 60% (placeholder), as it is (caret) and at 30% (selection) -- as it always was.
    pub fn from_tint(state: &TextFieldState, text: Color) -> Self {
        Self {
            placeholder: state
                .placeholder_fill
                .unwrap_or_else(|| crate::with_opacity(text, 0.6)),
            caret: state.caret_color.as_ref().map_or(text, |c| c.current),
            selection: state
                .selection_fill
                .unwrap_or_else(|| crate::with_opacity(text, 0.3)),
            images: InlineImagePaint::default(),
        }
    }

    /// A field with no color of its own: each of the three is the field's own setting, or the
    /// scheme's role -- `on_surface_variant`, `primary`, `primary` at 30% -- at `alpha`
    /// (the node's own opacity).
    pub fn from_scheme(
        state: &TextFieldState,
        scheme: &engine_core::SchemeColors,
        alpha: f64,
    ) -> Self {
        Self {
            placeholder: state
                .placeholder_fill
                .unwrap_or_else(|| crate::with_opacity(scheme.placeholder(), alpha)),
            caret: state
                .caret_color
                .as_ref()
                .map_or_else(|| crate::with_opacity(scheme.caret(), alpha), |c| c.current),
            selection: state
                .selection_fill
                .unwrap_or_else(|| crate::with_opacity(scheme.selection(), alpha)),
            images: InlineImagePaint::default(),
        }
    }
}

/// Where and how wide to draw one text node -- bundled so
/// `TextRenderer::draw` stays under clippy's argument-count lint without
/// losing any of these genuinely-distinct-per-call values.
#[derive(Clone, Copy)]
pub struct TextPlacement {
    /// Node-local top-left corner, under whatever transform the caller's
    /// `Scene` currently has set (M5 Phase 1, §11.9) -- `draw_own`
    /// always passes `(0.0, 0.0)` today (a text node paints at its own
    /// origin), kept as real fields rather than hardcoded so a future
    /// caller with genuine local padding/inset doesn't need a shape
    /// change here.
    pub x: f64,
    pub y: f64,
    /// The node's taffy-computed box width -- what `parley` wraps to.
    pub max_width: f32,
    pub color: Color,
    /// 0.6.11 (P3): the height of the node's content box, when the text is to be aligned
    /// vertically in it (the node's own `vertical_align`: the lines' own height is taken from
    /// the shaped layout). `None` puts the text's top at `y`. Callers that place text in a
    /// node pass `Some`, so painting, caret, selection, hit testing and the IME's area all
    /// share the one offset.
    pub box_height: Option<f32>,
}

/// Whether something spanning `top..bottom` (in the scene's coordinates) can show inside any of
/// the spans of `clip` (R1b: a scroll damages a strip at one end and a thumb in the middle, and
/// the rows between are not to be painted). `None`, or no span, is everything.
fn span_in_rows(top: f64, bottom: f64, clip: Option<&[(f64, f64, f64, f64)]>) -> bool {
    clip.filter(|spans| !spans.is_empty()).is_none_or(|spans| {
        spans
            .iter()
            .any(|&(t, b, _, _)| span_is_visible(top, bottom, Some((t, b))))
    })
}

/// Whether something spanning `top..bottom` can show inside `clip` at all; `reach` is then the
/// columns (left, right) it has to be painted in: those of the spans of `clip` it can show inside,
/// one each (a strip at the left edge and a bar at the right are two, not the whole width).
fn row_reach(
    top: f64,
    bottom: f64,
    clip: Option<&[(f64, f64, f64, f64)]>,
    reach: &mut Vec<(f64, f64)>,
) -> bool {
    reach.clear();
    let Some(spans) = clip.filter(|spans| !spans.is_empty()) else {
        reach.push((f64::NEG_INFINITY, f64::INFINITY));
        return true;
    };
    reach.extend(
        spans
            .iter()
            .filter(|&&(t, b, _, _)| span_is_visible(top, bottom, Some((t, b))))
            .map(|&(_, _, left, right)| (left, right)),
    );
    !reach.is_empty()
}

/// Whether something spanning `left..right` (a font size of `margin` more on each side, for what
/// overhangs) is in any of the columns of `reach`.
fn in_reach(reach: &[(f64, f64)], left: f64, right: f64, margin: f64) -> bool {
    reach
        .iter()
        .any(|&(from, to)| !(right + margin < from || left - margin > to))
}

/// Whether something spanning `top..bottom` (in the scene's coordinates) can show inside `clip`
/// (its top and bottom), with a margin of its own height on each side for what overhangs a
/// line box (glyph ascenders and descenders, underlines). `None` clip, or a number that is not
/// finite, is visible: culling only ever drops what is certainly outside.
fn span_is_visible(top: f64, bottom: f64, clip: Option<(f64, f64)>) -> bool {
    let Some((clip_top, clip_bottom)) = clip else {
        return true;
    };
    let margin = (bottom - top).abs();
    // Written so a NaN makes both tests false.
    !(bottom + margin < clip_top || top - margin > clip_bottom)
}

/// `at`, moved down by what `valign` leaves above text `text_height` tall in `at.box_height`.
fn aligned(
    at: TextPlacement,
    valign: engine_core::VerticalAlign,
    text_height: f32,
) -> TextPlacement {
    match at.box_height {
        Some(h) => TextPlacement {
            y: at.y + f64::from(valign.offset(h, text_height)),
            box_height: None,
            ..at
        },
        None => at,
    }
}

/// Whether `font` carries bitmap strikes (CBDT, as the Noto Color Emoji package
/// on most Linux distributions, or `sbix`, as on macOS). Looked up once per
/// face: the answer is a table-directory read, but this runs for every glyph run
/// of every frame.
fn has_bitmap_strikes(font: &peniko::FontData) -> bool {
    use skrifa::MetadataProvider;
    static CACHE: std::sync::OnceLock<std::sync::Mutex<HashMap<(u64, u32), bool>>> =
        std::sync::OnceLock::new();
    let key = (font.data.id(), font.index);
    let cache = CACHE.get_or_init(Default::default);
    let known = cache.lock().ok().and_then(|c| c.get(&key).copied());
    if let Some(known) = known {
        return known;
    }
    let has = skrifa::FontRef::from_index(font.data.data(), font.index)
        .map(|f| !f.bitmap_strikes().is_empty())
        .unwrap_or(false);
    if let Ok(mut c) = cache.lock() {
        c.insert(key, has);
    }
    has
}

/// Whether a glyph run of `font` draws through glifo's atlas. `glyph_cache` is
/// the process-wide switch (#127); a bitmap font is atlased whatever it says
/// (#175): glifo's uncached path gives `vello_gpu` a pixmap, which it panics on,
/// while the atlas path gives it an image it supports. Outline and COLR fonts
/// follow `glyph_cache`, so their pixels are unchanged.
fn atlas_for(font: &peniko::FontData, glyph_cache: bool) -> bool {
    glyph_cache || has_bitmap_strikes(font)
}

/// 0.6.12 (P8): the glyphs of one run, with what it takes to draw them.
struct RunGlyphs<'a> {
    font: &'a peniko::FontData,
    font_size: f32,
    atlas: bool,
    skew: Option<Affine>,
}

impl RunGlyphs<'_> {
    fn fill(
        &self,
        scene: &mut Scene,
        resources: &mut Resources,
        glyphs: impl Iterator<Item = glifo::Glyph> + Clone,
    ) {
        let mut builder = scene
            .glyph_run(resources, self.font)
            .font_size(self.font_size)
            .atlas_cache(self.atlas);
        if let Some(shear) = self.skew {
            builder = builder.glyph_transform(shear);
        }
        report_glyph_errors(builder.fill_glyphs(glyphs));
    }
}

/// 0.6.12 (P8): the rectangles `selection` highlights in `layout`, each with the index of its
/// line, in the layout's own coordinates.
fn selection_rects(layout: &parley::Layout<[u8; 4]>, selection: &Selection) -> Vec<(usize, Rect)> {
    let bidi = layout.is_rtl()
        || layout
            .lines()
            .any(|line| line.runs().any(|run| run.is_rtl()));
    let mut rects: Vec<(usize, Rect)> = if bidi {
        bidi_selection_rects(layout, selection.text_range())
    } else {
        selection
            .geometry(layout)
            .into_iter()
            .map(|(b, line)| (line, Rect::new(b.x0, b.y0, b.x1, b.y1)))
            .collect()
    };
    cover_leading_boxes(layout, selection.text_range(), &mut rects);
    rects
}

/// The highlight of the bytes `selected` in a layout with right-to-left text, row by row from
/// where each cluster is drawn. `Selection::geometry` starts and ends at the rows of its two
/// carets, which `parley` gets wrong beside a right-to-left letter at the edge of a row (see
/// [`caret_geometry`]), and puts a selected line break at the right of a right-to-left line.
fn bidi_selection_rects(
    layout: &parley::Layout<[u8; 4]>,
    selected: Range<usize>,
) -> Vec<(usize, Rect)> {
    let mut rects = Vec::new();
    if selected.is_empty() {
        return rects;
    }
    for (index, line) in layout.lines().enumerate() {
        let range = line.text_range();
        if range.end <= selected.start || range.start >= selected.end {
            continue;
        }
        let metrics = line.metrics();
        let (top, bottom) = (
            f64::from(metrics.block_min_coord),
            f64::from(metrics.block_max_coord),
        );
        // The stretches of the row that are selected, left to right.
        let mut spans: Vec<(f64, f64)> = Vec::new();
        let mut add = |from: f64, to: f64| match spans.last_mut() {
            Some(last) if from - last.1 < 0.01 => last.1 = last.1.max(to),
            _ if to > from => spans.push((from, to)),
            _ => {}
        };
        let mut walked = None;
        let mut box_start = None;
        for item in line.items() {
            match item {
                PositionedLayoutItem::GlyphRun(glyphs) => {
                    // A run of several styles is several glyph runs: walked once, from the first.
                    let run = glyphs.run();
                    if walked == Some(run.index()) {
                        continue;
                    }
                    walked = Some(run.index());
                    let mut x = f64::from(glyphs.offset());
                    for cluster in run.visual_clusters() {
                        let end = x + f64::from(cluster.advance());
                        if selected.contains(&cluster.text_range().start) {
                            add(box_start.unwrap_or(x), end);
                        }
                        box_start = None;
                        x = end;
                    }
                }
                // A box goes with the cluster after it (the first of a row: `cover_leading_boxes`).
                PositionedLayoutItem::InlineBox(placed) => {
                    box_start = walked.map(|_| f64::from(placed.x));
                }
            }
        }
        // A selected line break shows past the end of its line: the left one, right to left.
        if line.break_reason() == parley::BreakReason::Explicit
            && selected.start < range.end
            && selected.end >= range.end
        {
            let width = f64::from(metrics.ascent + metrics.descent) * 0.25;
            let left = f64::from(metrics.offset + metrics.inline_min_coord);
            if layout.is_rtl() {
                match spans.first_mut() {
                    Some(first) if first.0 - left < 0.01 => first.0 -= width,
                    _ => spans.insert(0, (left - width, left)),
                }
            } else {
                let right = left + f64::from(metrics.advance);
                match spans.last_mut() {
                    Some(last) if right - last.1 < 0.01 => last.1 += width,
                    _ => spans.push((right, right + width)),
                }
            }
        }
        rects.extend(
            spans
                .into_iter()
                .map(|(x0, x1)| (index, Rect::new(x0, top, x1, bottom))),
        );
    }
    rects
}

/// `parley` leaves a box that starts its row out of the highlight (it has no run before it):
/// adds each such selected box to its row's first rectangle, or as a rectangle of its own.
fn cover_leading_boxes(
    layout: &parley::Layout<[u8; 4]>,
    selected: Range<usize>,
    rects: &mut Vec<(usize, Rect)>,
) {
    if layout.inline_boxes().is_empty() {
        return;
    }
    for row in Laid::One(layout).rows() {
        for item in row.line.items() {
            let PositionedLayoutItem::InlineBox(placed) = item else {
                break;
            };
            let placed = placed_box(&row, &placed);
            if !selected.contains(&placed.at) {
                continue;
            }
            let (x0, x1) = (placed.rect.x0, placed.rect.x1);
            let next = rects
                .iter_mut()
                .find(|(line, r)| *line == row.index && (r.x0 - x1).abs() < 0.5);
            match next {
                Some((_, r)) => r.x0 = x0,
                None => rects.push((
                    row.index,
                    Rect::new(x0, f64::from(row.top()), x1, f64::from(row.bottom())),
                )),
            }
        }
    }
}

/// 0.6.12 (P8): the selection's rectangles grouped by the layout line they lie on, built once a
/// paint so that the per-glyph check looks at its own line's rectangles (one, or a few for
/// bidirectional text) and not at all of them. The rectangles of a line keep their order;
/// rectangles of lines with no glyphs, and any order of lines in the input, are fine.
#[derive(Default)]
struct SelectionIndex {
    /// `starts[line]..starts[line + 1]` is the range of `rects` that lie on `line`. Empty for no
    /// rectangles.
    starts: Vec<usize>,
    rects: Vec<Rect>,
}

impl SelectionIndex {
    /// A counting sort of `rects` by line: two passes, no comparison.
    fn new(rects: &[(usize, Rect)]) -> Self {
        let Some(last) = rects.iter().map(|(line, _)| *line).max() else {
            return Self::default();
        };
        let mut starts = vec![0usize; last + 2];
        for (line, _) in rects {
            starts[line + 1] += 1;
        }
        for line in 0..=last {
            starts[line + 1] += starts[line];
        }
        let mut next = starts.clone();
        let mut sorted = vec![Rect::ZERO; rects.len()];
        for (line, rect) in rects {
            sorted[next[*line]] = *rect;
            next[*line] += 1;
        }
        Self {
            starts,
            rects: sorted,
        }
    }

    /// The rectangles on `line`.
    fn on_line(&self, line: usize) -> &[Rect] {
        match (self.starts.get(line), self.starts.get(line + 1)) {
            (Some(&from), Some(&to)) => &self.rects[from..to],
            _ => &[],
        }
    }

    /// Whether a glyph at `x` (layout coordinates, `advance` wide) on line `line` is inside one
    /// of the selection's rectangles: the glyph's middle is the test, so a ligature or a glyph
    /// the highlight's edge cuts goes with the side most of it is on.
    /// `tests` counts the rectangles looked at (`TextCounters::selection_rect_tests`): only
    /// those of the glyph's own line, up to the one that holds it.
    fn glyph_selected(&self, line: usize, x: f32, advance: f32, tests: &mut u64) -> bool {
        let middle = f64::from(x + advance / 2.0);
        self.on_line(line).iter().any(|r| {
            *tests += 1;
            (r.x0..r.x1).contains(&middle)
        })
    }
}

/// The index `selection_foreground` needs: built only when the glyphs are going to be asked.
fn build_selection_index(rects: &[(usize, Rect)], needed: bool) -> SelectionIndex {
    if needed {
        SelectionIndex::new(rects)
    } else {
        SelectionIndex::default()
    }
}

/// What `SelectionIndex::glyph_selected` replaced: every rectangle scanned for every glyph.
/// Kept as the reference the tests compare the index against.
#[cfg(test)]
fn glyph_selected_linear(
    rects: &[(usize, Rect)],
    line: usize,
    x: f32,
    advance: f32,
    tests: &mut u64,
) -> bool {
    let middle = f64::from(x + advance / 2.0);
    rects.iter().any(|(l, r)| {
        *tests += 1;
        *l == line && (r.x0..r.x1).contains(&middle)
    })
}

/// 0.6.12 (P8): fills one highlight rectangle with the paint already set, its corners rounded by
/// `radius` (never more than half its shorter side); `0` is the square one as it always was
/// (`as_path`: through `fill_path`, as a text input draws it, else `fill_rect`).
fn fill_highlight(scene: &mut Scene, rect: Rect, radius: f32, as_path: bool) {
    let radius = f64::from(radius)
        .min(rect.width() / 2.0)
        .min(rect.height() / 2.0);
    if radius > 0.0 {
        scene.fill_path(&peniko::kurbo::RoundedRect::from_rect(rect, radius).to_path(0.1));
    } else if as_path {
        scene.fill_path(&rect.to_path(0.1));
    } else {
        scene.fill_rect(&rect);
    }
}

/// `vello_gpu` draws every glyph it can and reports the ones it couldn't.
/// Warned once per process: a glyph that fails fails every frame.
fn report_glyph_errors<E: std::fmt::Debug>(result: Result<(), E>) {
    static WARNED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if let Err(err) = result
        && !WARNED.swap(true, std::sync::atomic::Ordering::Relaxed)
    {
        tracing::warn!("some glyphs couldn't be drawn (warned once): {err:?}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    /// A small deterministic generator (xorshift), so the tests need no extra dependency.
    struct Lcg(u64);
    impl Lcg {
        fn next(&mut self, bound: u64) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0 % bound
        }
    }

    /// The indexed lookup answers exactly as the linear scan it replaced, on random rectangle
    /// sets (several per line, split ones as bidirectional text makes, lines with no glyphs,
    /// unsorted lines, empty and zero-width ones) and random glyph queries, edges included.
    #[test]
    fn selection_index_matches_the_linear_scan() {
        let mut rng = Lcg(0x9E37_79B9_7F4A_7C15);
        for _ in 0..300 {
            let count = rng.next(31) as usize;
            let rects: Vec<(usize, Rect)> = (0..count)
                .map(|_| {
                    let line = rng.next(20) as usize;
                    let x0 = rng.next(400) as f64 / 2.0;
                    let width = rng.next(120) as f64 / 2.0;
                    (line, Rect::new(x0, 0.0, x0 + width, 10.0))
                })
                .collect();
            let index = SelectionIndex::new(&rects);
            for _ in 0..400 {
                // Lines past the last rectangle's, too.
                let line = rng.next(26) as usize;
                let x = rng.next(560) as f32 / 2.0 - 10.0;
                let advance = rng.next(40) as f32 / 2.0;
                let (mut indexed_tests, mut linear_tests) = (0, 0);
                let indexed = index.glyph_selected(line, x, advance, &mut indexed_tests);
                let linear = glyph_selected_linear(&rects, line, x, advance, &mut linear_tests);
                assert_eq!(indexed, linear, "line {line} x {x} advance {advance}");
                let on_line = rects.iter().filter(|(l, _)| *l == line).count() as u64;
                assert!(indexed_tests <= on_line, "looked at more than its line's");
            }
        }
    }

    /// The edges of the predicate are the old ones: a glyph whose middle is a rectangle's left
    /// edge is in it, one whose middle is its right edge is not; no selection selects nothing.
    #[test]
    fn selection_index_edges_and_empty() {
        let rects = vec![
            (2, Rect::new(10.0, 0.0, 20.0, 10.0)),
            (2, Rect::new(30.0, 0.0, 40.0, 10.0)),
        ];
        let index = SelectionIndex::new(&rects);
        let mut tests = 0;
        assert!(index.glyph_selected(2, 6.0, 8.0, &mut tests)); // middle 10: left edge
        assert!(!index.glyph_selected(2, 16.0, 8.0, &mut tests)); // middle 20: right edge
        assert!(index.glyph_selected(2, 31.0, 2.0, &mut tests)); // second rect of the line
        assert!(!index.glyph_selected(1, 15.0, 0.0, &mut tests)); // a line with no rectangles
        assert!(!index.glyph_selected(9, 15.0, 0.0, &mut tests)); // past the last line
        let none = SelectionIndex::new(&[]);
        assert!(!none.glyph_selected(0, 1.0, 1.0, &mut tests));
        assert!(!SelectionIndex::default().glyph_selected(0, 1.0, 1.0, &mut tests));
    }

    /// With one rectangle a line (select all), a glyph costs one test, not one per line before
    /// it: 200 lines of 5 glyphs each is 1,000 tests, where the scan made 100,500.
    #[test]
    fn selection_index_tests_one_rect_per_glyph() {
        let rects: Vec<(usize, Rect)> = (0..200)
            .map(|line| (line, Rect::new(0.0, 0.0, 100.0, 10.0)))
            .collect();
        let index = SelectionIndex::new(&rects);
        let (mut indexed, mut linear) = (0u64, 0u64);
        for line in 0..200 {
            for glyph in 0..5 {
                let x = glyph as f32 * 10.0;
                assert!(index.glyph_selected(line, x, 10.0, &mut indexed));
                assert!(glyph_selected_linear(&rects, line, x, 10.0, &mut linear));
            }
        }
        assert_eq!(indexed, 1_000);
        assert_eq!(linear, 100_500);
    }

    const WHITESPACE: Glyphs = Glyphs {
        whitespace: true,
        obscured: false,
        tab: 0,
        stops: false,
    };
    use crate::FrameRenderer;
    use engine_core::{NodeKind, PaintProperties, Tree};
    use taffy::prelude::{Size, Style, length};
    use vello_gpu::RenderTargetConfig;

    async fn frame_renderer_for_test() -> FrameRenderer {
        let instance = wgpu::Instance::default();
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::default(),
                force_fallback_adapter: false,
                apply_limit_buckets: false,
                compatible_surface: None,
            })
            .await
            .expect("no wgpu adapter available in this environment");
        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor {
                label: Some("text.rs layout-cache test device"),
                required_features: wgpu::Features::empty(),
                ..Default::default()
            })
            .await
            .expect("failed to create wgpu device");
        FrameRenderer::new(
            &device,
            &queue,
            &RenderTargetConfig {
                format: wgpu::TextureFormat::Rgba8Unorm,
                width: 100,
                height: 100,
            },
        )
    }

    fn text_node(tree: &mut Tree, content: &str) -> engine_core::NodeId {
        tree.insert(
            NodeKind::Text(TextState {
                content: content.to_string(),
                font_family: "Roboto".to_string(),
                font_weight: 400.0,
                font_size: 16.0,
                align: TextAlign::Start,
                line_height: None,
                options: Default::default(),
            }),
            Style {
                size: Size {
                    width: length(100.0),
                    height: length(20.0),
                },
                ..Default::default()
            },
            PaintProperties::new(Color::from_rgba8(0, 0, 0, 0), 0.0, 1.0),
        )
    }

    /// M64 (§8, §11.3): a real `NodeKind::Terminal` node -- `draw_
    /// terminal` itself never consults the tree, only `evict_stale_
    /// layouts` does (to know whether a cached run's own terminal
    /// still exists, and at what current `rows`/`cols`), so this is
    /// what the eviction tests below need a real `NodeId` for.
    fn terminal_node(tree: &mut Tree, state: TerminalState) -> engine_core::NodeId {
        tree.insert(
            NodeKind::Terminal(Box::new(state)),
            Style {
                size: Size {
                    width: length(200.0),
                    height: length(100.0),
                },
                ..Default::default()
            },
            PaintProperties::new(Color::from_rgba8(0, 0, 0, 0), 0.0, 1.0),
        )
    }

    /// A single real, non-blank cell at `(row, col)` -- `draw_terminal`
    /// skips a blank cell's own real transparent default foreground
    /// entirely (no glyphs to paint), so a real cache-behavior test
    /// needs at least one cell with a real, opaque `fg` to produce an
    /// actual shaped run at all.
    fn set_cell(state: &mut TerminalState, row: u16, col: u16, ch: char, fg: Color) {
        let index = usize::from(row) * usize::from(state.cols) + usize::from(col);
        state.cells[index] = TerminalCell {
            ch,
            fg: engine_core::CellColor::Rgb(fg),
            ..TerminalCell::blank()
        };
    }

    fn placement() -> TextPlacement {
        TextPlacement {
            x: 0.0,
            y: 0.0,
            max_width: 100.0,
            color: Color::from_rgba8(255, 255, 255, 255),
            box_height: None,
        }
    }

    /// Real regression coverage for the review-found gap: every
    /// `Text`/`TextField` paint used to rebuild its `Layout` from
    /// scratch every frame regardless of whether anything changed.
    /// Proves the cache actually caches (repainting an unchanged node
    /// doesn't grow it) and actually evicts (mirroring `image_cache.
    /// rs`'s own already-established test for the identical class of
    /// per-node-cache leak).
    #[test]
    fn shaped_layout_is_cached_per_node_and_evicted_on_removal() {
        pollster::block_on(async {
            let frame_renderer = frame_renderer_for_test().await;
            let mut renderer = TextRenderer::new();
            let mut scene = Scene::new(100, 100);
            let mut tree = Tree::new();

            let a = text_node(&mut tree, "hello");
            let b = text_node(&mut tree, "world");

            let NodeKind::Text(state_a) = &tree.get(a).unwrap().kind else {
                panic!("expected Text");
            };
            renderer.draw(
                &mut scene,
                &mut frame_renderer.resources_mut(),
                state_a,
                placement(),
                a,
            );
            assert_eq!(renderer.layout_cache.len(), 1);

            // Repainting the same node, completely unchanged, must not
            // grow the cache -- it's keyed on the node's own identity,
            // not on every draw call.
            let NodeKind::Text(state_a) = &tree.get(a).unwrap().kind else {
                panic!("expected Text");
            };
            renderer.draw(
                &mut scene,
                &mut frame_renderer.resources_mut(),
                state_a,
                placement(),
                a,
            );
            assert_eq!(
                renderer.layout_cache.len(),
                1,
                "repainting an unchanged node must not create a second entry"
            );

            let NodeKind::Text(state_b) = &tree.get(b).unwrap().kind else {
                panic!("expected Text");
            };
            renderer.draw(
                &mut scene,
                &mut frame_renderer.resources_mut(),
                state_b,
                placement(),
                b,
            );
            assert_eq!(
                renderer.layout_cache.len(),
                2,
                "a genuinely different node must get its own entry"
            );

            tree.remove(a);
            renderer.evict_stale_layouts(&tree);
            assert_eq!(
                renderer.layout_cache.len(),
                1,
                "a removed node's cached layout must be evicted, not kept forever"
            );
            assert!(renderer.layout_cache.contains_key(&b));
        });
    }

    /// M66 (§8): real, per-field regression coverage for `shaped_
    /// layout`'s own hand-written staleness comparison (M66 replaced
    /// the derived `PartialEq` whole-key comparison with one that
    /// checks the *borrowed* new inputs against the cached key's own
    /// fields, to avoid allocating an owned key on the cache-hit path)
    /// -- a real, non-hypothetical risk a hand-written comparison has
    /// that a derived one doesn't: a field silently missing from it
    /// would make that one input stop invalidating the cache at all.
    /// Changes exactly one real shaping input at a time, keeping every
    /// other one identical, and confirms the cached key's own field
    /// actually updated -- real, direct proof of a genuine reshape,
    /// not just "the cache didn't grow" (which a bug that silently
    /// *always* reshapes would also satisfy).
    #[test]
    fn shaped_layout_reshapes_on_a_change_to_any_single_real_field() {
        let mut renderer = TextRenderer::new();
        let id = Tree::new().insert(
            NodeKind::Text(TextState {
                content: "placeholder".to_string(),
                font_family: "Roboto".to_string(),
                font_weight: 400.0,
                font_size: 16.0,
                align: TextAlign::Start,
                line_height: None,
                options: Default::default(),
            }),
            Style::default(),
            PaintProperties::new(Color::from_rgba8(0, 0, 0, 0), 0.0, 1.0),
        );

        let base_spans: Vec<(Range<usize>, Color)> =
            vec![(0..2, Color::from_rgba8(255, 0, 0, 255))];
        renderer.shaped_layout(
            id,
            "hello",
            "Roboto",
            400.0,
            16.0,
            100.0,
            TextAlign::Start,
            None,
            &base_spans,
            &TextOptions::default(),
        );

        renderer.shaped_layout(
            id,
            "goodbye",
            "Roboto",
            400.0,
            16.0,
            100.0,
            TextAlign::Start,
            None,
            &base_spans,
            &TextOptions::default(),
        );
        assert_eq!(
            renderer.layout_cache.get(&id).unwrap().key.content,
            "goodbye"
        );

        renderer.shaped_layout(
            id,
            "goodbye",
            MONOSPACE_FONT_FAMILY,
            400.0,
            16.0,
            100.0,
            TextAlign::Start,
            None,
            &base_spans,
            &TextOptions::default(),
        );
        assert_eq!(
            renderer.layout_cache.get(&id).unwrap().key.font_family,
            MONOSPACE_FONT_FAMILY
        );

        renderer.shaped_layout(
            id,
            "goodbye",
            MONOSPACE_FONT_FAMILY,
            700.0,
            16.0,
            100.0,
            TextAlign::Start,
            None,
            &base_spans,
            &TextOptions::default(),
        );
        assert_eq!(
            renderer.layout_cache.get(&id).unwrap().key.font_weight,
            700.0
        );

        renderer.shaped_layout(
            id,
            "goodbye",
            MONOSPACE_FONT_FAMILY,
            700.0,
            24.0,
            100.0,
            TextAlign::Start,
            None,
            &base_spans,
            &TextOptions::default(),
        );
        assert_eq!(renderer.layout_cache.get(&id).unwrap().key.font_size, 24.0);

        renderer.shaped_layout(
            id,
            "goodbye",
            MONOSPACE_FONT_FAMILY,
            700.0,
            24.0,
            50.0,
            TextAlign::Start,
            None,
            &base_spans,
            &TextOptions::default(),
        );
        assert_eq!(renderer.layout_cache.get(&id).unwrap().key.max_width, 50.0);

        renderer.shaped_layout(
            id,
            "goodbye",
            MONOSPACE_FONT_FAMILY,
            700.0,
            24.0,
            50.0,
            TextAlign::Center,
            None,
            &base_spans,
            &TextOptions::default(),
        );
        assert_eq!(
            renderer.layout_cache.get(&id).unwrap().key.align,
            TextAlign::Center
        );

        renderer.shaped_layout(
            id,
            "goodbye",
            MONOSPACE_FONT_FAMILY,
            700.0,
            24.0,
            50.0,
            TextAlign::Center,
            Some(1.5),
            &base_spans,
            &TextOptions::default(),
        );
        assert_eq!(
            renderer.layout_cache.get(&id).unwrap().key.line_height,
            Some(1.5)
        );

        let changed_spans: Vec<(Range<usize>, Color)> =
            vec![(0..2, Color::from_rgba8(0, 255, 0, 255))];
        renderer.shaped_layout(
            id,
            "goodbye",
            MONOSPACE_FONT_FAMILY,
            700.0,
            24.0,
            50.0,
            TextAlign::Center,
            Some(1.5),
            &changed_spans,
            &TextOptions::default(),
        );
        assert_eq!(
            renderer.layout_cache.get(&id).unwrap().key.spans,
            changed_spans
        );
    }

    /// 0.5.4 (review): color is applied when painting, not when shaping, so a
    /// pointer query (which has no color) and the draw (which has) share one
    /// layout, and recoloring a node reshapes nothing.
    #[test]
    fn querying_and_painting_a_text_node_shapes_it_once_whatever_the_color() {
        pollster::block_on(async {
            let frame_renderer = frame_renderer_for_test().await;
            let mut renderer = TextRenderer::new();
            let mut scene = Scene::new(100, 100);
            let mut tree = Tree::new();
            let a = text_node(&mut tree, "hello world");
            let NodeKind::Text(state) = &tree.get(a).unwrap().kind else {
                panic!("expected Text");
            };
            renderer.draw(
                &mut scene,
                &mut frame_renderer.resources_mut(),
                state,
                placement(),
                a,
            );
            assert_eq!(renderer.shapes, 1);
            let clear = TextPlacement {
                color: Color::TRANSPARENT,
                ..placement()
            };
            renderer.hit_test_text(a, state, clear, Point::new(5.0, 5.0));
            let red = TextPlacement {
                color: Color::from_rgba8(255, 0, 0, 255),
                ..placement()
            };
            renderer.draw(
                &mut scene,
                &mut frame_renderer.resources_mut(),
                state,
                red,
                a,
            );
            assert_eq!(renderer.shapes, 1, "a query and a recolor reuse the layout");
        });
    }

    /// 0.5.4 (review): the accessibility lines of a text node are worked out
    /// again only when its layout or its placement changed.
    #[test]
    fn access_lines_are_made_again_only_when_the_layout_or_placement_changes() {
        let mut tree = Tree::new();
        let a = text_node(&mut tree, "hello world");
        let mut renderer = TextRenderer::new();
        let base_x = placement().x;
        let first = {
            let NodeKind::Text(state) = &tree.get(a).unwrap().kind else {
                panic!("expected Text");
            };
            let first = renderer.access_lines(a, state, placement());
            assert_eq!(renderer.access_builds, 1);
            // The same again, and with a different color: nothing is redone.
            let red = TextPlacement {
                color: Color::from_rgba8(255, 0, 0, 255),
                ..placement()
            };
            assert_eq!(renderer.access_lines(a, state, red), first);
            assert_eq!(renderer.access_lines(a, state, placement()), first);
            assert_eq!(renderer.access_builds, 1, "cached");
            // Moved: the lines move with it.
            let moved = TextPlacement {
                x: base_x + 7.0,
                ..placement()
            };
            let again = renderer.access_lines(a, state, moved);
            assert_eq!(renderer.access_builds, 2);
            assert_eq!(again[0].x0, first[0].x0 + 7.0);
            first
        };
        // Changed text: a new layout, new lines.
        if let NodeKind::Text(state) = &mut tree.get_mut(a).unwrap().kind {
            state.content = "hello there world".to_string();
        }
        let NodeKind::Text(state) = &tree.get(a).unwrap().kind else {
            panic!("expected Text");
        };
        let changed = renderer.access_lines(a, state, placement());
        assert_eq!(renderer.access_builds, 3);
        assert_ne!(changed[0].end, first[0].end);
        // A removed node's lines are let go.
        tree.remove(a);
        renderer.evict_stale_layouts(&tree);
        assert!(renderer.access_cache.is_empty());
    }

    /// M31 Phase 1 (§5, §8): the real finding that closes this phase's
    /// own "real, open technical question" (the 0.3 line's M31
    /// Phase 1 scoping note) without any new per-line-position API at
    /// all -- `draw` (plain `Text`) and `draw_field` (`TextField`) both
    /// build their `Layout` through this exact same `shaped_layout`
    /// method, confirmed by direct source read, not assumed. So a
    /// gutter composed as an ordinary sibling `Text` node (real digits
    /// joined by `\n`, same `font_family`/`font_weight`/`font_size` as
    /// the editor, wide enough not to wrap) lines up with the editor's
    /// own real per-line Y positions *by construction*, with zero new
    /// engine capability needed -- proven here directly against real
    /// `parley::Layout::lines()` geometry, not just plausible-sounding.
    #[test]
    fn a_plain_texts_own_multiline_content_lines_up_with_a_matching_multiline_textfields_own_lines()
    {
        let mut tree = Tree::new();
        let gutter_id = text_node(&mut tree, "1\n2\n3");
        let editor_id = text_node(&mut tree, "3\n2\n1"); // a second, distinct real NodeId

        let mut renderer = TextRenderer::new();
        let gutter_ys: Vec<f32> = renderer
            .shaped_layout(
                gutter_id,
                "1\n2\n3",
                "Roboto",
                400.0,
                16.0,
                100.0,
                TextAlign::Start,
                None,
                &[],
                &TextOptions::default(),
            )
            .lines()
            .map(|line| line.metrics().block_min_coord)
            .collect();
        let field_ys: Vec<f32> = renderer
            .shaped_layout(
                editor_id,
                "1\n2\n3",
                "Roboto",
                400.0,
                16.0,
                f32::MAX,
                TextAlign::Start,
                None,
                &[],
                &TextOptions::default(),
            )
            .lines()
            .map(|line| line.metrics().block_min_coord)
            .collect();

        assert_eq!(
            gutter_ys.len(),
            3,
            "three source lines must produce three real layout lines"
        );
        assert_eq!(
            gutter_ys, field_ys,
            "a plain Text's own per-line Y offsets must exactly match a matching multiline \
             TextField's, real proof that a gutter can be composed as an ordinary sibling node"
        );
    }

    /// M62 Phase 1 (§7.1, §16.3): real proof `line_height` isn't just
    /// inert stored data -- a `Some(ratio)` must genuinely change the
    /// real `parley::Layout`'s own per-line vertical advance, read back
    /// via `Layout::lines()`'s own real geometry (the identical real
    /// verification technique the gutter-alignment test above already
    /// established for this module), not merely "doesn't panic."
    #[test]
    fn a_larger_line_height_genuinely_widens_the_real_per_line_advance() {
        let mut tree = Tree::new();
        let default_id = text_node(&mut tree, "one\ntwo");
        let doubled_id = text_node(&mut tree, "one\ntwo"); // a second, distinct real NodeId

        let mut renderer = TextRenderer::new();
        let default_ys: Vec<f32> = renderer
            .shaped_layout(
                default_id,
                "one\ntwo",
                "Roboto",
                400.0,
                16.0,
                100.0,
                TextAlign::Start,
                None,
                &[],
                &TextOptions::default(),
            )
            .lines()
            .map(|line| line.metrics().block_min_coord)
            .collect();
        let doubled_ys: Vec<f32> = renderer
            .shaped_layout(
                doubled_id,
                "one\ntwo",
                "Roboto",
                400.0,
                16.0,
                100.0,
                TextAlign::Start,
                Some(2.0),
                &[],
                &TextOptions::default(),
            )
            .lines()
            .map(|line| line.metrics().block_min_coord)
            .collect();

        assert_eq!(default_ys.len(), 2);
        assert_eq!(doubled_ys.len(), 2);
        // A larger line_height distributes extra leading on both sides
        // of each line (real `parley` behavior, confirmed here rather
        // than assumed -- it also nudges the first line's own top up
        // slightly to fit half the extra leading above it), so the
        // real claim isn't "the first line never moves," it's "the gap
        // between consecutive lines genuinely widens."
        let default_advance = default_ys[1] - default_ys[0];
        let doubled_advance = doubled_ys[1] - doubled_ys[0];
        assert!(
            doubled_advance > default_advance * 1.5,
            "a 2.0x font-size-relative line_height must produce a real, substantially larger \
             per-line advance than the default (font-metrics-relative) one -- got default={default_advance}, doubled={doubled_advance}"
        );
    }

    /// M31 Phase 3 (§5, §8): white-box proof of the real offset-mapping
    /// machinery `hit_test_position`'s own integration test (`crates/
    /// engine-render/tests/text_field_paint.rs`) only exercises
    /// end-to-end -- every real char boundary in a mixed ASCII/space/
    /// tab/multi-byte string must round-trip through `to_display_
    /// offset`/`from_display_offset` exactly, not just at the two
    /// endpoints.
    #[test]
    fn display_offset_mapping_round_trips_every_real_char_boundary() {
        let content = "a b\tcafé d";
        for (byte_offset, _) in content.char_indices() {
            let display = to_display_offset(content, byte_offset, WHITESPACE);
            let back = from_display_offset(content, display, WHITESPACE);
            assert_eq!(
                back, byte_offset,
                "byte offset {byte_offset} in {content:?} must round-trip through the real \
                 display-offset mapping unchanged, got {back} (via display offset {display})"
            );
        }
        // And the real, whole-string end, the same real off-by-one-prone
        // edge `from_display_offset`'s own `content.len()` fallback
        // guards.
        let end_display = to_display_offset(content, content.len(), WHITESPACE);
        assert_eq!(
            from_display_offset(content, end_display, WHITESPACE),
            content.len()
        );
    }

    #[test]
    fn obscured_fields_show_one_bullet_per_character_and_map_offsets() {
        let obscured = Glyphs {
            whitespace: true,
            obscured: true,
            tab: 0,
            stops: false,
        };
        assert_eq!(substitute("pé s", obscured), "\u{2022}".repeat(4));
        // 'é' is two bytes; its bullet is three -- offsets still map.
        let display = to_display_offset("pé s", 3, obscured);
        assert_eq!(display, 6);
        assert_eq!(from_display_offset("pé s", display, obscured), 3);
    }

    #[test]
    fn substitute_whitespace_replaces_only_space_and_tab_with_real_visible_glyphs() {
        assert_eq!(substitute("a b\tc", WHITESPACE), "a\u{B7}b\u{2192}c");
        assert_eq!(
            substitute("café", WHITESPACE),
            "café",
            "a real non-whitespace character must never be substituted"
        );
    }

    /// TRE-9: `Glyphs` for tab stops of `width` columns.
    fn tabs(width: u32, whitespace: bool) -> Glyphs {
        Glyphs {
            whitespace,
            obscured: false,
            tab: width,
            stops: false,
        }
    }

    /// The shaped text with each no-break space shown as `_`.
    fn shown(content: &str, glyphs: Glyphs) -> String {
        substitute(content, glyphs).replace('\u{A0}', "_")
    }

    #[test]
    fn a_tab_fills_to_the_next_multiple_of_the_width_from_the_line_start() {
        assert_eq!(shown("a\tb", tabs(4, false)), "a___b");
        assert_eq!(shown("\tb", tabs(4, false)), "____b");
        // At a stop already: a whole width.
        assert_eq!(shown("abcd\tb", tabs(4, false)), "abcd____b");
        assert_eq!(shown("abc\t|", tabs(4, false)), "abc_|");
        assert_eq!(
            shown("a\t\tb", tabs(4, false)),
            "a___".to_string() + "____b"
        );
        // Width 1: every tab is one column.
        assert_eq!(shown("a\tb", tabs(1, false)), "a_b");
        // A line break starts the count again.
        assert_eq!(shown("abc\n\tx", tabs(4, false)), "abc\n____x");
    }

    #[test]
    fn a_wide_character_takes_two_columns_and_a_combining_mark_none() {
        assert_eq!(shown("漢\tx", tabs(4, false)), "漢__x");
        assert_eq!(shown("e\u{301}\tx", tabs(4, false)), "e\u{301}___x");
    }

    #[test]
    fn show_whitespace_draws_the_arrow_in_a_tabs_first_cell() {
        assert_eq!(shown("a\tb", tabs(4, true)), "a\u{2192}__b");
        assert_eq!(shown("a b", tabs(4, true)), "a\u{B7}b");
    }

    #[test]
    fn display_offsets_map_across_a_tab_and_a_click_inside_it_goes_to_the_nearer_end() {
        let g = tabs(4, false);
        let content = "a\tb";
        // 'a' is one byte, the tab three no-break spaces of two bytes each.
        assert_eq!(to_display_offset(content, 0, g), 0);
        assert_eq!(to_display_offset(content, 1, g), 1);
        assert_eq!(to_display_offset(content, 2, g), 7);
        assert_eq!(to_display_offset(content, 3, g), 8);
        assert_eq!(from_display_offset(content, 0, g), 0);
        assert_eq!(from_display_offset(content, 1, g), 1);
        assert_eq!(from_display_offset(content, 7, g), 2);
        assert_eq!(from_display_offset(content, 8, g), 3);
        // Inside the tab (display bytes 1 to 7): the middle (4) is a tie and goes to the start.
        assert_eq!(from_display_offset(content, 3, g), 1);
        assert_eq!(from_display_offset(content, 4, g), 1);
        assert_eq!(from_display_offset(content, 5, g), 2);
        assert_eq!(from_display_offset(content, 6, g), 2);
        // Every real boundary round trips.
        for offset in [0, 1, 2, 3] {
            let display = to_display_offset(content, offset, g);
            assert_eq!(from_display_offset(content, display, g), offset);
        }
    }

    #[test]
    fn the_display_map_counts_a_tabs_expansion() {
        let g = tabs(4, false);
        let content = "a\tb";
        let map = DisplayMap::new(content.len(), &[], FOLD_MARKER, Cow::Borrowed(content), g);
        assert!(!map.is_identity());
        assert_eq!(
            (0..=content.len()).map(|o| map.map(o)).collect::<Vec<_>>(),
            [0, 1, 7, 8]
        );
    }

    #[test]
    fn a_tab_is_expanded_only_when_there_is_one_and_not_in_an_obscured_field() {
        let mut state = TextFieldState::new("plain", "Roboto", 400.0, 14.0);
        assert_eq!(Glyphs::of(&state).tab, 0, "no tab in the text");
        state.content = "a\tb".into();
        state.tab_width = 4;
        assert_eq!(Glyphs::of(&state).tab, 4);
        assert!(Glyphs::of(&state).active());
        state.obscured = true;
        assert_eq!(
            Glyphs::of(&state).tab,
            0,
            "a password shows bullets, not tabs"
        );
    }

    fn tabbed_state(content: &str, tab_width: u32) -> TextState {
        TextState {
            content: content.to_string(),
            font_family: "Roboto".to_string(),
            font_weight: 400.0,
            font_size: 16.0,
            align: TextAlign::Start,
            line_height: None,
            options: TextOptions {
                tab_width,
                wrap: false,
                ..Default::default()
            },
        }
    }

    #[test]
    fn static_text_is_shown_expanded_with_its_spans_and_selection_moved() {
        assert!(tabbed(&tabbed_state("no tab", 4)).is_none());
        let mut state = tabbed_state("a\tb\tc", 4);
        state.options.selection = Some((3, 4));
        state.options.spans = vec![TextSpan {
            start: 2,
            end: 3,
            ..TextSpan::default()
        }];
        let (shown, glyphs) = tabbed(&state).unwrap();
        // "a" then 3 cells, "b", then 3 cells, "c".
        assert_eq!(shown.content, "a\u{A0}\u{A0}\u{A0}b\u{A0}\u{A0}\u{A0}c");
        let nbsp = '\u{A0}'.len_utf8();
        let b = 1 + 3 * nbsp;
        assert_eq!(
            (shown.options.spans[0].start, shown.options.spans[0].end),
            (b, b + 1)
        );
        assert_eq!(shown.options.selection, Some((b + 1, b + 1 + 3 * nbsp)));
        assert_eq!(
            snap_display_offset(&state.content, 1 + nbsp, glyphs, false),
            1
        );
        assert_eq!(
            snap_display_offset(&state.content, 1 + nbsp, glyphs, true),
            2
        );
        assert_eq!(snap_display_offset(&state.content, b, glyphs, true), 2);
        assert_eq!(
            snap_display_offset(&state.content, shown.content.len(), glyphs, false),
            5
        );
    }

    #[test]
    fn remapping_options_agrees_with_the_offset_walk_at_every_byte() {
        let content = "a\tb\u{e9}\t\u{4e2d}\n\tz";
        let glyphs = tabs(4, false);
        for offset in 0..=content.len() + 2 {
            let mut options = TextOptions {
                selection: Some((offset, offset)),
                ..Default::default()
            };
            remap_options(&mut options, content, glyphs);
            assert_eq!(
                options.selection,
                Some((
                    to_display_offset(content, offset, glyphs),
                    to_display_offset(content, offset, glyphs)
                )),
                "offset {offset}"
            );
        }
    }

    #[test]
    fn static_text_measures_a_tab_as_its_columns() {
        let mut renderer = TextRenderer::new();
        let state = tabbed_state("a\tb", 4);
        let font = FontSpec {
            family: "Roboto",
            weight: 400.0,
            size: 16.0,
            line_height: None,
            options: &state.options,
        };
        let tabbed = renderer.measure("a\tb", &font, None);
        let spaced = renderer.measure("a\u{A0}\u{A0}\u{A0}b", &font, None);
        assert_eq!(tabbed, spaced);
        let plain = renderer.measure("ab", &font, None);
        assert!(tabbed.0 > plain.0, "the tab has width");
        let wide = TextOptions {
            tab_width: 8,
            ..state.options.clone()
        };
        let font = FontSpec {
            options: &wide,
            ..font
        };
        assert!(renderer.measure("a\tb", &font, None).0 > tabbed.0);
    }

    /// R12: `tab_stops` shows each tab as one no-break space with a `letter_spacing` of its own.
    /// This checks that `parley` then starts the text after it exactly on the asked position.
    #[test]
    fn letter_spacing_on_a_no_break_space_places_the_next_character_exactly() {
        const NBSP: char = '\u{A0}';
        let mut renderer = TextRenderer::new();
        // Where each no-break space ends, from the start edge of the one line, with the
        // letter spacing `node` everywhere and `own[i]` on the i-th space.
        let mut ends = |content: &str, node: f32, own: &[f32], bold: Range<usize>, rtl: bool| {
            let mut builder =
                renderer
                    .layout_cx
                    .ranged_builder(&mut renderer.font_cx, content, 1.0, true);
            let fallback = fonts::fallback_families();
            builder.push_default(StyleProperty::FontFamily(family_stack("Roboto", &fallback)));
            builder.push_default(StyleProperty::FontSize(16.0));
            builder.push_default(StyleProperty::LetterSpacing(node));
            if !bold.is_empty() {
                builder.push(StyleProperty::FontWeight(FontWeight::new(700.0)), bold);
            }
            let tabs: Vec<usize> = content.match_indices(NBSP).map(|(at, _)| at).collect();
            for (&at, &spacing) in tabs.iter().zip(own) {
                builder.push(
                    StyleProperty::LetterSpacing(spacing),
                    at..at + NBSP.len_utf8(),
                );
            }
            let mut layout: parley::Layout<[u8; 4]> = builder.build(content);
            layout.break_all_lines(None);
            layout.align(Alignment::Start, AlignmentOptions::default());
            assert_eq!(layout.len(), 1);
            let metrics = *layout.get(0).unwrap().metrics();
            let x = |byte: usize| {
                let cursor = Cursor::from_byte_index(&layout, byte, Affinity::Downstream);
                cursor.geometry(&layout, 0.0).x0 as f32
            };
            tabs.iter()
                .map(|&at| {
                    let (before, after) = (x(at), x(at + NBSP.len_utf8()));
                    let start = if rtl {
                        metrics.offset + metrics.advance
                    } else {
                        metrics.offset
                    };
                    ((before - start).abs(), (after - start).abs())
                })
                .collect::<Vec<_>>()
        };
        // (content, node letter spacing, bold range, right to left, stops).
        type Case<'a> = (&'a str, f32, Range<usize>, bool, &'a [f32]);
        let cases: &[Case<'_>] = &[
            (
                "Name\u{A0}Qty\u{A0}Price",
                0.0,
                0..0,
                false,
                &[160.0, 220.5],
            ),
            (
                "AV\u{A0}To\u{A0}fi\u{A0}x",
                0.0,
                0..0,
                false,
                &[40.25, 90.0, 130.75],
            ),
            ("a\u{A0}\u{A0}b", 0.0, 0..0, false, &[50.0, 100.0]),
            ("Bold text\u{A0}x", 0.0, 0..4, false, &[120.0]),
            ("spaced\u{A0}out\u{A0}x", 2.0, 0..0, false, &[100.0, 180.0]),
            // Closer than the space itself is wide: a negative spacing.
            ("ab\u{A0}c", 0.0, 0..0, false, &[19.0]),
            (
                "\u{5E9}\u{5DC}\u{5D5}\u{5DD}\u{A0}\u{5D0}\u{5D1}\u{A0}\u{5D2}",
                0.0,
                0..0,
                true,
                &[80.0, 150.0],
            ),
        ];
        for (content, node, bold, rtl, stops) in cases {
            let mut own = vec![*node; stops.len()];
            for i in 0..stops.len() {
                // The tabs before this one are already on their stops.
                let (before, after) = ends(content, *node, &own, bold.clone(), *rtl)[i];
                let advance = after - before;
                own[i] += stops[i] - before - advance;
                let placed = ends(content, *node, &own, bold.clone(), *rtl)[i].1;
                assert!(
                    (placed - stops[i]).abs() < 0.05,
                    "{content:?} stop {i}: asked {}, placed {placed} (space {advance}, spacing {})",
                    stops[i],
                    own[i]
                );
            }
            let all = ends(content, *node, &own, bold.clone(), *rtl);
            for (i, stop) in stops.iter().enumerate() {
                assert!(
                    (all[i].1 - stop).abs() < 0.05,
                    "{content:?} all stops: {all:?}"
                );
            }
        }
    }

    #[test]
    fn a_tab_goes_to_the_first_stop_half_a_space_on_and_past_the_last_to_the_width() {
        let tabs = TabStops {
            stops: vec![40.0, 100.0],
            width: 4,
        };
        assert_eq!(next_tab_stop(0.0, 8.0, &tabs), 40.0);
        assert_eq!(next_tab_stop(36.0, 8.0, &tabs), 40.0);
        assert_eq!(next_tab_stop(36.5, 8.0, &tabs), 100.0);
        // Past the last stop: multiples of 4 spaces of 8.
        assert_eq!(next_tab_stop(100.0, 8.0, &tabs), 128.0);
        assert_eq!(next_tab_stop(127.0, 8.0, &tabs), 160.0);
        // A letter spacing that leaves no width: nothing to count in.
        assert_eq!(next_tab_stop(120.0, -1.0, &tabs), 120.0);
    }

    #[test]
    fn static_text_puts_what_follows_a_tab_on_its_stop() {
        let mut renderer = TextRenderer::new();
        let mut tree = Tree::new();
        let mut state = tabbed_state("a\tb\t\u{A0}c", 4);
        state.options.font_settings.tabs = Some(TabStops {
            stops: vec![60.0, 130.5],
            width: 4,
        });
        let id = tree.insert(
            NodeKind::Text(state),
            Style::default(),
            PaintProperties::new(Color::from_rgba8(0, 0, 0, 0), 0.0, 1.0),
        );
        let NodeKind::Text(state) = &tree.get(id).unwrap().kind else {
            panic!("expected Text");
        };
        let at = TextPlacement {
            max_width: 400.0,
            ..placement()
        };
        let lines = renderer.access_lines(id, state, at);
        assert_eq!(lines.len(), 1);
        let line = &lines[0];
        assert_eq!(line.chars.len(), 6, "one entry per content character");
        let from_start = |i: usize| line.chars[i].0 - line.chars[0].0;
        assert!((from_start(2) - 60.0).abs() < 0.5, "{:?}", line.chars);
        assert!((from_start(4) - 130.5).abs() < 0.5, "{:?}", line.chars);
    }

    #[test]
    fn static_text_queries_answer_in_content_bytes() {
        let mut renderer = TextRenderer::new();
        let mut tree = Tree::new();
        let id = tree.insert(
            NodeKind::Text(tabbed_state("a\tb", 4)),
            Style::default(),
            PaintProperties::new(Color::from_rgba8(0, 0, 0, 0), 0.0, 1.0),
        );
        let NodeKind::Text(state) = &tree.get(id).unwrap().kind else {
            panic!("expected Text");
        };
        let at = TextPlacement {
            max_width: 400.0,
            ..placement()
        };
        // One entry per content character: the tab's cells are one.
        let lines = renderer.access_lines(id, state, at);
        assert_eq!(lines.len(), 1);
        let line = &lines[0];
        assert_eq!((line.start, line.end), (0, 3));
        assert_eq!(line.chars.len(), 3);
        let (a, tab, b) = (line.chars[0], line.chars[1], line.chars[2]);
        assert!(tab.1 > a.1, "the tab spans several cells");
        assert!((tab.0 - (a.0 + a.1)).abs() < 0.01);
        assert!((b.0 - (tab.0 + tab.1)).abs() < 0.01);
        // A click far right is the end; a click in the tab is one of its two ends.
        let far = renderer.hit_test_text(id, state, at, Point::new(300.0, 5.0));
        assert_eq!(far, 3);
        let inside_left =
            renderer.hit_test_text(id, state, at, Point::new(f64::from(tab.0) + 1.0, 5.0));
        assert_eq!(inside_left, 1);
        let inside_right = renderer.hit_test_text(
            id,
            state,
            at,
            Point::new(f64::from(tab.0 + tab.1) - 1.0, 5.0),
        );
        assert_eq!(inside_right, 2);
        // What is under the tab is the tab, the character at byte 1.
        let under = renderer.text_offset_under(
            id,
            state,
            at,
            Point::new(f64::from(tab.0 + tab.1 / 2.0), 5.0),
        );
        assert_eq!(under, Some(1));
        // A double click on the tab takes the whole tab.
        let (start, end) = renderer.text_range_at(
            id,
            state,
            at,
            Point::new(f64::from(tab.0 + tab.1 / 2.0), 5.0),
            false,
        );
        assert!(start <= 1 && (2..=3).contains(&end), "{start}..{end}");
    }

    #[test]
    #[allow(clippy::single_range_in_vec_init)]
    fn elide_folded_ranges_collapses_each_real_range_to_one_marker() {
        // "0123456789" with 3..6 ("345") folded.
        assert_eq!(
            elide_folded_ranges("0123456789", &[3..6], FOLD_MARKER),
            "012\u{22EF}6789"
        );
        // Two real, non-adjacent folds.
        assert_eq!(
            elide_folded_ranges("0123456789", &[1..3, 7..9], FOLD_MARKER),
            "0\u{22EF}3456\u{22EF}9"
        );
        // No real folds at all -- byte-for-byte unchanged.
        assert_eq!(elide_folded_ranges("hello", &[], FOLD_MARKER), "hello");
    }

    /// M67 (§8): the actual real point of Cow-ifying this function --
    /// an empty `folded` (a text field with no active folding at all,
    /// the overwhelming common real case) must genuinely borrow
    /// `content` with zero allocation, not merely *equal* it after
    /// still copying. A real, non-empty fold set must still allocate,
    /// since it genuinely produces different content.
    /// 0.6.17: `DisplayMap` gives, offset by offset, what the two functions it replaces gave in
    /// sequence: folds with a marker of any length, malformed folds, visible whitespace and
    /// bullets, multi-byte characters, offsets past the end.
    #[test]
    #[allow(clippy::single_range_in_vec_init)]
    fn display_map_matches_the_fold_and_substitution_functions() {
        let content = "a b\tc\u{e9} d\nef gh  ij";
        let whitespace = Glyphs {
            whitespace: true,
            obscured: false,
            tab: 0,
            stops: false,
        };
        let obscured = Glyphs {
            whitespace: false,
            obscured: true,
            tab: 0,
            stops: false,
        };
        let none = Glyphs {
            whitespace: false,
            obscured: false,
            tab: 0,
            stops: false,
        };
        let fold_sets: [Vec<Range<usize>>; 5] = [
            vec![],
            vec![2..5],
            vec![1..3, 8..12],
            vec![3..5, 4..5, 0..0, 5..9, 40..50],
            vec![0..content.len()],
        ];
        for folds in &fold_sets {
            for marker in ["\u{22EF}", "[..]", "x"] {
                for glyphs in [none, whitespace, obscured] {
                    let folded = elide_folded_ranges(content, folds, marker);
                    let map = DisplayMap::new(content.len(), folds, marker, folded.clone(), glyphs);
                    for offset in 0..content.len() + 4 {
                        let by_folds =
                            to_display_offset_folded(content.len(), folds, marker, offset);
                        let expected = if glyphs.active() {
                            to_display_offset(&folded, by_folds, glyphs)
                        } else {
                            by_folds
                        };
                        assert_eq!(
                            map.map(offset),
                            expected,
                            "offset {offset}, folds {folds:?}, marker {marker:?}"
                        );
                    }
                }
            }
        }
        let empty = DisplayMap::new(0, &[], "x", Cow::Borrowed(""), none);
        assert_eq!(empty.map(0), 0);
    }

    /// F2: the culling test keeps what can show in the clip, a line's height of margin included,
    /// and drops only what is certainly outside.
    #[test]
    fn span_visibility_is_the_clip_with_a_line_of_margin() {
        let clip = Some((0.0, 100.0));
        // No clip: always visible.
        assert!(span_is_visible(-1e9, -1e9 + 20.0, None));
        // Inside, straddling either edge.
        assert!(span_is_visible(40.0, 60.0, clip));
        assert!(span_is_visible(-10.0, 10.0, clip));
        assert!(span_is_visible(90.0, 110.0, clip));
        // Margin: a 20 tall span may end up to 20 above the top and start 20 below the bottom.
        assert!(span_is_visible(-40.0, -20.0, clip));
        assert!(!span_is_visible(-41.0, -21.0, clip));
        assert!(span_is_visible(120.0, 140.0, clip));
        assert!(!span_is_visible(121.0, 141.0, clip));
        // Far above and far below (a huge scroll offset either way).
        assert!(!span_is_visible(-1e9, -1e9 + 20.0, clip));
        assert!(!span_is_visible(1e9, 1e9 + 20.0, clip));
        // A zero height span has no margin: only its own point counts.
        assert!(span_is_visible(0.0, 0.0, clip));
        assert!(span_is_visible(100.0, 100.0, clip));
        assert!(!span_is_visible(100.5, 100.5, clip));
        assert!(!span_is_visible(-0.5, -0.5, clip));
        // A clip of no height still shows what is on it.
        assert!(span_is_visible(0.0, 20.0, Some((5.0, 5.0))));
        // Not finite: painted, never dropped.
        assert!(span_is_visible(f64::NAN, 10.0, clip));
        assert!(span_is_visible(0.0, f64::NAN, clip));
        assert!(span_is_visible(0.0, 10.0, Some((f64::NAN, f64::NAN))));
    }

    /// F3: with no folds and no substitution the map is the identity (clamped to the text), and
    /// agrees with the slow functions at every offset; with folds or substitution it is not.
    #[test]
    #[allow(clippy::single_range_in_vec_init)]
    fn display_map_identity_fast_path_equals_the_slow_path() {
        let none = Glyphs {
            whitespace: false,
            obscured: false,
            tab: 0,
            stops: false,
        };
        for content in ["", "abc", "a b\u{e9}\tc\n\u{22EF}x"] {
            let map = DisplayMap::new(content.len(), &[], "x", Cow::Borrowed(content), none);
            assert!(map.is_identity());
            for offset in 0..content.len() + 5 {
                assert_eq!(map.map(offset), offset.min(content.len()));
                assert_eq!(
                    map.map(offset),
                    to_display_offset_folded(content.len(), &[], "x", offset)
                );
                assert_eq!(
                    from_display_offset_folded(content.len(), &[], "x", offset),
                    offset.min(content.len())
                );
            }
        }
        let folds = vec![1..3];
        let folded = elide_folded_ranges("abcdef", &folds, "x");
        assert!(!DisplayMap::new(6, &folds, "x", folded, none).is_identity());
        let whitespace = Glyphs {
            whitespace: true,
            obscured: false,
            tab: 0,
            stops: false,
        };
        assert!(!DisplayMap::new(6, &[], "x", Cow::Borrowed("a b"), whitespace).is_identity());
    }

    /// 0.6.17: a field's own `fold_marker` is what elision shows, and the offset maps count its
    /// bytes, not the default marker's.
    #[test]
    #[allow(clippy::single_range_in_vec_init)]
    fn a_custom_fold_marker_is_what_elision_and_the_offset_maps_use() {
        let marker = "[..]";
        let folded = [3..6];
        assert_eq!(
            elide_folded_ranges("0123456789", &folded, marker),
            "012[..]6789"
        );
        let at = |offset| to_display_offset_folded(10, &folded, marker, offset);
        assert_eq!((at(3), at(4), at(6), at(7)), (3, 7, 7, 8));
        let back = |display| from_display_offset_folded(10, &folded, marker, display);
        assert_eq!((back(3), back(5), back(7), back(8)), (3, 3, 6, 7));
    }

    #[test]
    #[allow(clippy::single_range_in_vec_init)]
    fn elide_folded_ranges_borrows_when_nothing_is_folded_and_owns_when_something_is() {
        assert!(
            matches!(
                elide_folded_ranges("hello", &[], FOLD_MARKER),
                Cow::Borrowed(_)
            ),
            "an empty fold set must borrow, not allocate a copy"
        );
        assert!(
            matches!(
                elide_folded_ranges("0123456789", &[3..6], FOLD_MARKER),
                Cow::Owned(_)
            ),
            "a real, non-empty fold set genuinely produces different content and must own it"
        );
    }

    #[test]
    #[allow(clippy::single_range_in_vec_init)]
    fn elide_folded_ranges_skips_a_real_malformed_range_rather_than_corrupting_output() {
        // Out of order (starts before the previous fold's own end),
        // inverted (end <= start), and out of bounds -- each must be
        // skipped, not panic or corrupt the real unfolded remainder.
        assert_eq!(
            elide_folded_ranges("0123456789", &[3..6, 4..5], FOLD_MARKER),
            "012\u{22EF}6789"
        );
        assert_eq!(
            elide_folded_ranges("0123456789", &[5..5], FOLD_MARKER),
            "0123456789"
        );
        assert_eq!(
            elide_folded_ranges("0123456789", &[8..100], FOLD_MARKER),
            "0123456789"
        );
    }

    #[test]
    #[allow(clippy::single_range_in_vec_init)]
    fn folded_display_offset_mapping_round_trips_every_real_char_boundary_outside_a_fold() {
        let content = "0123456789";
        let folded = [3..6];
        for (byte_offset, _) in content.char_indices() {
            if (3..6).contains(&byte_offset) {
                continue; // real, deliberate v1 clamp -- tested separately below.
            }
            let display =
                to_display_offset_folded(content.len(), &folded, FOLD_MARKER, byte_offset);
            let back = from_display_offset_folded(content.len(), &folded, FOLD_MARKER, display);
            assert_eq!(
                back, byte_offset,
                "byte offset {byte_offset} outside any real fold must round-trip unchanged, \
                 got {back} (via display offset {display})"
            );
        }
    }

    #[test]
    #[allow(clippy::single_range_in_vec_init)]
    fn folded_display_offset_clamps_a_real_offset_inside_a_fold_to_just_after_its_marker() {
        let content = "0123456789";
        let folded = [3..6];
        // Every real offset strictly inside the fold (4, 5) must clamp
        // to the identical real display position -- right after the
        // one real marker glyph -- the same real "can't usefully
        // distinguish a position inside genuinely hidden content"
        // reasoning `to_display_offset_folded`'s own doc comment
        // states.
        let at_3 = to_display_offset_folded(content.len(), &folded, FOLD_MARKER, 3);
        let at_4 = to_display_offset_folded(content.len(), &folded, FOLD_MARKER, 4);
        let at_5 = to_display_offset_folded(content.len(), &folded, FOLD_MARKER, 5);
        assert_eq!(at_4, at_3 + FOLD_MARKER.len());
        assert_eq!(at_5, at_3 + FOLD_MARKER.len());
    }

    #[test]
    #[allow(clippy::single_range_in_vec_init)]
    fn from_folded_display_offset_inside_the_marker_lands_at_the_folds_own_real_start() {
        let content = "0123456789";
        let folded = [3..6];
        let marker_start = to_display_offset_folded(content.len(), &folded, FOLD_MARKER, 3);
        assert_eq!(
            from_display_offset_folded(content.len(), &folded, FOLD_MARKER, marker_start),
            3,
            "a real display offset landing on the marker's own glyph must resolve to the \
             fold's own real start byte"
        );
    }

    /// M32 Phase 1 (§5, §8, §10): the real, load-bearing claim this
    /// phase exists to prove -- the bundled `MONOSPACE_FONT_FAMILY` face
    /// genuinely has one uniform advance width across visually
    /// different-width glyphs ("M" wide, "i" narrow), unlike a real
    /// proportional face (`Roboto`, already bundled), which does not.
    /// If the family name failed to resolve to the real bundled font
    /// (a typo'd string, a registration bug), this would either fall
    /// back to a real proportional fallback face (this test would then
    /// fail the same way the `Roboto` half already does) or shape with
    /// zero real glyphs -- either way a real, meaningful failure, not a
    /// vacuous pass.
    #[test]
    fn the_bundled_monospace_face_has_uniform_advance_unlike_a_real_proportional_face() {
        let mut renderer = TextRenderer::new();
        let m_width = renderer
            .build_field_layout(
                "M",
                MONOSPACE_FONT_FAMILY,
                400.0,
                16.0,
                (0.0, None, &FontSettings::default()),
                f32::MAX,
                &[],
                &[],
                &[],
            )
            .width();
        let i_width = renderer
            .build_field_layout(
                "i",
                MONOSPACE_FONT_FAMILY,
                400.0,
                16.0,
                (0.0, None, &FontSettings::default()),
                f32::MAX,
                &[],
                &[],
                &[],
            )
            .width();
        assert!(
            (m_width - i_width).abs() < 0.01,
            "a genuinely monospace face must give \"M\" and \"i\" the identical real advance \
             width, got M={m_width} i={i_width}"
        );

        let roboto_m_width = renderer
            .build_field_layout(
                "M",
                "Roboto",
                400.0,
                16.0,
                (0.0, None, &FontSettings::default()),
                f32::MAX,
                &[],
                &[],
                &[],
            )
            .width();
        let roboto_i_width = renderer
            .build_field_layout(
                "i",
                "Roboto",
                400.0,
                16.0,
                (0.0, None, &FontSettings::default()),
                f32::MAX,
                &[],
                &[],
                &[],
            )
            .width();
        assert!(
            (roboto_m_width - roboto_i_width).abs() > 1.0,
            "the real contrast case: Roboto is genuinely proportional, so its own \"M\"/\"i\" \
             advances must differ by a real, visible amount, got M={roboto_m_width} \
             i={roboto_i_width} -- if this ever fails, the contrast this test relies on to \
             prove the monospace claim meaningful no longer holds"
        );
    }

    /// Real, direct coverage of `monospace_cell_size`'s own stated
    /// contract: a real per-font-size measurement (scales with
    /// `font_size`, not a constant), and a real cache that returns the
    /// identical value on a repeat call rather than silently drifting.
    #[test]
    fn monospace_cell_size_scales_with_font_size_and_is_cached() {
        let mut renderer = TextRenderer::new();
        let (w14, h14) = renderer.monospace_cell_size(MONOSPACE_FONT_FAMILY, 14.0);
        let (w28, h28) = renderer.monospace_cell_size(MONOSPACE_FONT_FAMILY, 28.0);
        assert!(
            w14 > 0.0 && h14 > 0.0,
            "a real font's own measured cell size must be strictly positive"
        );
        assert!(
            w28 > w14 && h28 > h14,
            "doubling font_size must genuinely grow both real measured dimensions, got \
             14pt=({w14}, {h14}) 28pt=({w28}, {h28})"
        );
        let (w14_again, h14_again) = renderer.monospace_cell_size(MONOSPACE_FONT_FAMILY, 14.0);
        assert_eq!(
            (w14, h14),
            (w14_again, h14_again),
            "a repeat call at the identical (font_family, font_size) must return the identical \
             cached value, not reshape and silently drift"
        );
    }

    /// M32 Phase 6 (§4, §5, §8): `terminal_hit_cell`'s own real
    /// contract -- a point inside a given real cell's own box resolves
    /// to that exact `(row, col)`, using the identical real metrics
    /// `draw_terminal` positions every cell on.
    #[test]
    fn terminal_hit_cell_resolves_a_point_to_its_own_real_cell() {
        let mut renderer = TextRenderer::new();
        let state = engine_core::TerminalState::new(10, 5, MONOSPACE_FONT_FAMILY, 16.0);
        let (cell_width, cell_height) = renderer.monospace_cell_size(MONOSPACE_FONT_FAMILY, 16.0);

        assert_eq!(
            renderer.terminal_hit_cell(&state, Point::new(0.0, 0.0)),
            (0, 0),
            "the real top-left origin must resolve to the real first cell"
        );
        // The real center of cell (row 2, col 3).
        let x = f64::from(cell_width) * 3.5;
        let y = f64::from(cell_height) * 2.5;
        assert_eq!(renderer.terminal_hit_cell(&state, Point::new(x, y)), (2, 3));
    }

    #[test]
    fn terminal_hit_cell_clamps_a_real_point_past_the_grids_own_edge() {
        let mut renderer = TextRenderer::new();
        let state = engine_core::TerminalState::new(10, 5, MONOSPACE_FONT_FAMILY, 16.0);
        assert_eq!(
            renderer.terminal_hit_cell(&state, Point::new(10_000.0, 10_000.0)),
            (4, 9),
            "a real point far past the grid's own edge (a plausible drag overshoot) must clamp \
             to the nearest real edge cell, not panic or return an out-of-bounds index"
        );
        assert_eq!(
            renderer.terminal_hit_cell(&state, Point::new(-5.0, -5.0)),
            (0, 0),
            "a real point before the grid's own origin must clamp to the first real cell"
        );
    }

    // --- M64 (§8, §11.3): draw_terminal's own real per-row/per-run
    // shaping cache. ------------------------------------------------

    #[test]
    fn terminal_run_cache_does_not_grow_on_an_unchanged_repaint() {
        pollster::block_on(async {
            let frame_renderer = frame_renderer_for_test().await;
            let mut renderer = TextRenderer::new();
            let mut scene = Scene::new(100, 100);
            let mut tree = Tree::new();

            let mut state = TerminalState::new(10, 3, MONOSPACE_FONT_FAMILY, 16.0);
            set_cell(&mut state, 0, 0, 'h', Color::from_rgba8(255, 255, 255, 255));
            set_cell(&mut state, 0, 1, 'i', Color::from_rgba8(255, 255, 255, 255));
            let id = terminal_node(&mut tree, state.clone());

            renderer.draw_terminal(
                &mut scene,
                &mut frame_renderer.resources_mut(),
                &state,
                placement(),
                false,
                id,
            );
            assert_eq!(
                renderer.terminal_run_cache.len(),
                1,
                "one real contiguous same-style run (\"hi\") must produce exactly one cache entry"
            );

            // Repainting the identical, unchanged terminal must not
            // grow the cache -- the whole real point of this milestone.
            renderer.draw_terminal(
                &mut scene,
                &mut frame_renderer.resources_mut(),
                &state,
                placement(),
                false,
                id,
            );
            assert_eq!(
                renderer.terminal_run_cache.len(),
                1,
                "repainting an unchanged terminal must not create a second entry"
            );
        });
    }

    #[test]
    fn terminal_run_cache_reshapes_only_the_row_whose_content_actually_changed() {
        pollster::block_on(async {
            let frame_renderer = frame_renderer_for_test().await;
            let mut renderer = TextRenderer::new();
            let mut scene = Scene::new(100, 100);
            let mut tree = Tree::new();

            let mut state = TerminalState::new(10, 2, MONOSPACE_FONT_FAMILY, 16.0);
            set_cell(&mut state, 0, 0, 'a', Color::from_rgba8(255, 255, 255, 255));
            set_cell(&mut state, 1, 0, 'b', Color::from_rgba8(255, 255, 255, 255));
            let id = terminal_node(&mut tree, state.clone());

            renderer.draw_terminal(
                &mut scene,
                &mut frame_renderer.resources_mut(),
                &state,
                placement(),
                false,
                id,
            );
            assert_eq!(renderer.terminal_run_cache.len(), 2, "one run per row");
            let row0_key_before = renderer
                .terminal_run_cache
                .get(&(id, 0, 0))
                .expect("row 0's own run must be cached")
                .key
                .content
                .clone();
            assert_eq!(row0_key_before, "a");

            // Only row 1's own content changes -- row 0 stays identical.
            set_cell(&mut state, 1, 0, 'c', Color::from_rgba8(255, 255, 255, 255));
            renderer.draw_terminal(
                &mut scene,
                &mut frame_renderer.resources_mut(),
                &state,
                placement(),
                false,
                id,
            );
            assert_eq!(
                renderer.terminal_run_cache.len(),
                2,
                "still exactly one real entry per row, no leak from the reshape"
            );
            assert_eq!(
                renderer
                    .terminal_run_cache
                    .get(&(id, 0, 0))
                    .expect("row 0's own entry must still be present")
                    .key
                    .content,
                "a",
                "row 0's own cached run must be untouched -- its real content never changed"
            );
            assert_eq!(
                renderer
                    .terminal_run_cache
                    .get(&(id, 1, 0))
                    .expect("row 1's own entry must still be present")
                    .key
                    .content,
                "c",
                "row 1's own cached run must reflect the real, changed content"
            );
        });
    }

    // --- Perf (F10): the run cache is asked without a String, each cell's colors are resolved
    // once, and the cursor's rect is kept in both phases of its blink. ----------------------

    #[test]
    fn terminal_run_strings_are_built_only_for_the_runs_the_cache_missed() {
        pollster::block_on(async {
            let frame_renderer = frame_renderer_for_test().await;
            let mut renderer = TextRenderer::new();
            let mut scene = Scene::new(100, 100);
            let mut tree = Tree::new();
            let white = Color::from_rgba8(255, 255, 255, 255);

            let mut state = TerminalState::new(10, 3, MONOSPACE_FONT_FAMILY, 16.0);
            set_cell(&mut state, 0, 0, 'h', white);
            set_cell(&mut state, 0, 1, 'i', white);
            set_cell(&mut state, 2, 4, 'x', white);
            let id = terminal_node(&mut tree, state.clone());
            let mut paint = |renderer: &mut TextRenderer, state: &TerminalState| {
                renderer.draw_terminal(
                    &mut scene,
                    &mut frame_renderer.resources_mut(),
                    state,
                    placement(),
                    false,
                    id,
                );
                renderer.terminal_counters()
            };

            // Two runs to shape ("hi" and "x"); the blank ones build no string at all.
            assert_eq!(paint(&mut renderer, &state).run_strings, 2);
            // Repainted unchanged: every run is a cache hit, and nothing is built.
            assert_eq!(paint(&mut renderer, &state).run_strings, 2);
            assert_eq!(paint(&mut renderer, &state).run_strings, 2);
            // One run's text changes: one string, for it alone.
            set_cell(&mut state, 2, 4, 'y', white);
            assert_eq!(paint(&mut renderer, &state).run_strings, 3);
            assert_eq!(paint(&mut renderer, &state).run_strings, 3);
            // A bold cell splits its run in two (the weight is part of what is shaped): two
            // strings, and the run of the other row is still a hit.
            state.cells[0].bold = true;
            assert_eq!(paint(&mut renderer, &state).run_strings, 5);
            assert_eq!(paint(&mut renderer, &state).run_strings, 5);
        });
    }

    #[test]
    fn terminal_a_cached_run_is_compared_with_the_cells_exactly() {
        pollster::block_on(async {
            let frame_renderer = frame_renderer_for_test().await;
            let mut renderer = TextRenderer::new();
            let mut scene = Scene::new(100, 100);
            let mut tree = Tree::new();
            let white = Color::from_rgba8(255, 255, 255, 255);

            // The same prefix and length with a different last character, a different length
            // with the same prefix, and the same text again.
            let mut state = TerminalState::new(10, 1, MONOSPACE_FONT_FAMILY, 16.0);
            for (col, ch) in "abc".chars().enumerate() {
                set_cell(&mut state, 0, col as u16, ch, white);
            }
            let id = terminal_node(&mut tree, state.clone());
            let mut shaped = |renderer: &mut TextRenderer, state: &TerminalState| {
                renderer.draw_terminal(
                    &mut scene,
                    &mut frame_renderer.resources_mut(),
                    state,
                    placement(),
                    false,
                    id,
                );
                renderer.terminal_counters().run_strings
            };
            assert_eq!(shaped(&mut renderer, &state), 1);
            set_cell(&mut state, 0, 2, 'd', white);
            assert_eq!(shaped(&mut renderer, &state), 2, "abd is not abc");
            set_cell(&mut state, 0, 2, ' ', white);
            assert_eq!(shaped(&mut renderer, &state), 3, "'ab ' is not abd");
            set_cell(&mut state, 0, 2, 'd', white);
            set_cell(&mut state, 0, 3, 'e', white);
            assert_eq!(shaped(&mut renderer, &state), 4, "abde is not 'ab '");
            assert_eq!(shaped(&mut renderer, &state), 4);
            assert_eq!(
                renderer
                    .terminal_run_cache
                    .get(&(id, 0, 0))
                    .map(|run| run.key.content.as_str()),
                Some("abde")
            );
        });
    }

    #[test]
    fn terminal_colors_are_resolved_once_per_change_of_style_along_a_row() {
        pollster::block_on(async {
            let frame_renderer = frame_renderer_for_test().await;
            let mut renderer = TextRenderer::new();
            let mut scene = Scene::new(100, 100);
            let mut tree = Tree::new();
            let white = Color::from_rgba8(255, 255, 255, 255);

            let mut state = TerminalState::new(10, 3, MONOSPACE_FONT_FAMILY, 16.0);
            // Row 0: two white cells, then default ones: two styles. Row 1: all default: one.
            // Row 2: default, one white cell, default: three.
            set_cell(&mut state, 0, 0, 'h', white);
            set_cell(&mut state, 0, 1, 'i', white);
            set_cell(&mut state, 2, 4, 'x', white);
            let id = terminal_node(&mut tree, state.clone());
            renderer.draw_terminal(
                &mut scene,
                &mut frame_renderer.resources_mut(),
                &state,
                placement(),
                false,
                id,
            );
            assert_eq!(renderer.terminal_counters().color_lookups, 2 + 1 + 3);

            // Each paint resolves again (the palette may have changed): the same count.
            renderer.draw_terminal(
                &mut scene,
                &mut frame_renderer.resources_mut(),
                &state,
                placement(),
                false,
                id,
            );
            assert_eq!(renderer.terminal_counters().color_lookups, 2 * (2 + 1 + 3));
        });
    }

    #[test]
    fn terminal_the_cursors_rect_is_kept_in_both_phases_for_every_shape_and_only_where_drawn() {
        pollster::block_on(async {
            let frame_renderer = frame_renderer_for_test().await;
            let mut renderer = TextRenderer::new();
            let mut scene = Scene::new(100, 100);
            let mut tree = Tree::new();

            let mut state = TerminalState::new(10, 3, MONOSPACE_FONT_FAMILY, 16.0);
            state.cursor_row = 1;
            state.cursor_col = 4;
            state.caret_width = 3.0;
            let id = terminal_node(&mut tree, state.clone());
            let (cw, ch) = renderer.monospace_cell_size(MONOSPACE_FONT_FAMILY, 16.0);
            let (cw, ch) = (f64::from(cw), f64::from(ch));
            let (x0, y0) = (4.0 * cw, ch);
            let cell = Rect::new(x0, y0, x0 + cw, y0 + ch);
            let stamp = 11;
            let mut kept = |renderer: &mut TextRenderer, state: &TerminalState, focused: bool| {
                renderer.note_field_stamp(id, stamp);
                renderer.draw_terminal(
                    &mut scene,
                    &mut frame_renderer.resources_mut(),
                    state,
                    placement(),
                    focused,
                    id,
                );
                let rect = renderer.caret_paint(id, stamp);
                assert_eq!(renderer.caret_paint(id, stamp + 1), None, "another state");
                rect
            };

            for (shape, expected) in [
                (engine_core::CaretShape::Block, cell),
                (
                    engine_core::CaretShape::Bar,
                    Rect::new(x0, y0, x0 + 3.0_f64.min(cw), y0 + ch),
                ),
                (
                    engine_core::CaretShape::Underline,
                    Rect::new(x0, y0 + ch - 3.0_f64.min(ch), x0 + cw, y0 + ch),
                ),
            ] {
                state.caret_shape = shape;
                for on in [true, false, true] {
                    state.caret_on = on;
                    assert_eq!(
                        kept(&mut renderer, &state, true),
                        Some(expected),
                        "{shape:?}, caret_on {on}"
                    );
                }
            }

            // Without focus the cursor is hidden (nothing kept) or an outline of its box.
            state.caret_shape = engine_core::CaretShape::Block;
            state.caret_unfocused = engine_core::UnfocusedCursor::Hidden;
            assert_eq!(kept(&mut renderer, &state, false), None);
            state.caret_unfocused = engine_core::UnfocusedCursor::Outline;
            assert_eq!(kept(&mut renderer, &state, false), Some(cell));

            // Not drawn at all: hidden by the program, or outside the grid.
            state.cursor_visible = false;
            assert_eq!(kept(&mut renderer, &state, true), None);
            state.cursor_visible = true;
            state.cursor_col = 10;
            assert_eq!(kept(&mut renderer, &state, true), None);
        });
    }

    #[test]
    fn terminal_run_cache_is_evicted_on_removal_and_on_resize_shrink() {
        pollster::block_on(async {
            let frame_renderer = frame_renderer_for_test().await;
            let mut renderer = TextRenderer::new();
            let mut scene = Scene::new(100, 100);
            let mut tree = Tree::new();

            let mut state = TerminalState::new(10, 3, MONOSPACE_FONT_FAMILY, 16.0);
            for row in 0..3u16 {
                set_cell(
                    &mut state,
                    row,
                    0,
                    'x',
                    Color::from_rgba8(255, 255, 255, 255),
                );
            }
            let id = terminal_node(&mut tree, state.clone());
            renderer.draw_terminal(
                &mut scene,
                &mut frame_renderer.resources_mut(),
                &state,
                placement(),
                false,
                id,
            );
            assert_eq!(
                renderer.terminal_run_cache.len(),
                3,
                "one run per row, 3 rows"
            );

            // A real resize down to 1 row -- `evict_stale_layouts` must
            // drop the now-out-of-bounds rows 1/2 even though the
            // terminal's own NodeId is still alive, the real case
            // `layout_cache`'s own eviction has no equivalent of.
            let NodeKind::Terminal(live_state) = &mut tree.get_mut(id).unwrap().kind else {
                panic!("expected Terminal");
            };
            live_state.rows = 1;
            renderer.evict_stale_layouts(&tree);
            assert_eq!(
                renderer.terminal_run_cache.len(),
                1,
                "rows beyond the terminal's own new, smaller real row count must be evicted"
            );
            assert!(renderer.terminal_run_cache.contains_key(&(id, 0, 0)));

            // Removing the node entirely must evict what's left too.
            tree.remove(id);
            renderer.evict_stale_layouts(&tree);
            assert_eq!(
                renderer.terminal_run_cache.len(),
                0,
                "a removed terminal's own cached runs must not be kept forever"
            );
        });
    }

    /// M86: a family registered through `fonts::register_font` is what a
    /// renderer actually shapes with -- not a silent fallback. Hack's
    /// real advance is ~0.6em; Roboto (what a missing family falls back
    /// to here) is ~0.85em for "M", so the two are distinguishable.
    ///
    /// The renderer is built with Roboto only, then forced to look
    /// stale (as if built before the registration) so the real
    /// `sync_registered_fonts` path does the work, independent of test
    /// ordering against the process-global registry.
    #[test]
    fn a_registered_font_is_synced_into_a_live_renderer_and_actually_used() {
        let _guard = crate::fonts::REGISTRY_TEST_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        crate::fonts::register_font(HACK_NERD_FONT_MONO.to_vec()).expect("real font");

        let mut renderer = TextRenderer::with_bundled_fonts(&[ROBOTO_REGULAR]);
        let (roboto_m, _) = renderer.monospace_cell_size("Roboto", 100.0);
        assert!(
            roboto_m > 70.0,
            "Roboto's M must be wide enough to tell apart: {roboto_m}"
        );

        renderer.font_generation = u64::MAX;
        renderer.registered_font_count = 0;
        renderer.monospace_cell_cache.clear();
        renderer.font_cx.collection = Collection::new(CollectionOptions {
            shared: false,
            system_fonts: false,
        });
        renderer
            .font_cx
            .collection
            .register_fonts(Blob::new(Arc::new(ROBOTO_REGULAR.to_vec())), None);
        renderer.monospace_cell_size(MONOSPACE_FONT_FAMILY, 100.0);
        assert!(!renderer.monospace_cell_cache.is_empty());

        assert!(
            renderer.sync_registered_fonts(),
            "a stale renderer must pick up the registry"
        );
        assert!(
            renderer.monospace_cell_cache.is_empty(),
            "shaping caches must be cleared when fonts change"
        );
        let (hack_m, _) = renderer.monospace_cell_size(MONOSPACE_FONT_FAMILY, 100.0);
        assert!(
            (55.0..65.0).contains(&hack_m),
            "the registered Hack face (~60) must be used, not a Roboto fallback: {hack_m}"
        );
        assert!(
            !renderer.sync_registered_fonts(),
            "nothing new: a second sync is a no-op"
        );
    }

    /// #285: `follow_caret` brings a single-line input's caret into view, moves only as far as the
    /// caret needs, comes back when the caret does, and settles (`None`) once nothing changed.
    #[test]
    fn follow_caret_keeps_a_single_line_caret_in_view_and_settles() {
        let text = "the quick brown fox jumps over the lazy dog and keeps going on";
        let mut renderer = TextRenderer::new();
        let mut state = TextFieldState::new(text, "Roboto", 400.0, 14.0);
        state.overflow = Some(engine_core::FieldOverflow::Scroll);
        let viewport = (100.0, 20.0);
        // The caret starts at the end (a field made with text): scrolled to show it.
        let (h, v, stamp) = renderer
            .follow_caret(&state, viewport)
            .expect("must scroll");
        assert!(
            h > 100.0 && v == 0.0,
            "scrolled right by more than a box: {h}"
        );
        state.horizontal_scroll_offset.current = h;
        state.follow_stamp = stamp;
        assert_eq!(renderer.follow_caret(&state, viewport), None, "settled");
        // A few characters left: the caret is still in view, so the scroll does not move.
        state.cursor = text.len() - 3;
        let moved = renderer.follow_caret(&state, viewport);
        assert!(moved.is_none_or(|(h2, _, _)| (h2 - h).abs() < 1e-9));
        // At the start the text goes back to the left edge.
        state.cursor = 0;
        let (h0, _, _) = renderer
            .follow_caret(&state, viewport)
            .expect("must scroll back");
        assert_eq!(h0, 0.0);
    }

    /// R1d: a horizontal follow lands on a whole pixel, with the caret still in view.
    #[test]
    fn the_horizontal_follow_moves_by_whole_pixels() {
        let text = "the quick brown fox jumps over the lazy dog and keeps going on";
        let mut renderer = TextRenderer::new();
        let mut state = TextFieldState::new(text, "Roboto", 400.0, 14.0);
        state.overflow = Some(engine_core::FieldOverflow::Scroll);
        let viewport = (100.0, 20.0);
        let mut offset = 0.0;
        let mut moved = 0;
        // (Not to the very end: there the offset is clamped to the text's own, fractional, width.)
        for cursor in (0..text.len() - 6).step_by(3) {
            state.cursor = cursor;
            if let Some((h, _, stamp)) = renderer.follow_caret(&state, viewport) {
                assert!(
                    (h - h.round()).abs() < 1e-9 || h == 0.0,
                    "cursor {cursor}: scrolled to {h}"
                );
                offset = h;
                moved += 1;
                state.follow_stamp = stamp;
                state.horizontal_scroll_offset.current = h;
            }
        }
        assert!(
            moved >= 2 && offset > 0.0,
            "the caret walked off the box {moved} times"
        );
    }

    /// 0.6.13: a wrapped multiline input WITHOUT the scrollbar follows its caret as it always did:
    /// a scroll set away from the caret is pulled back on the next pass (the offsets are in its
    /// stamp); with the bar on it stays where the bar or the wheel put it until the caret or the
    /// text moves.
    #[test]
    fn the_bar_decides_whether_a_scroll_away_from_the_caret_is_pulled_back() {
        use engine_core::{PropValue as Value, ScrollProp as Prop, Show};
        let text = "the quick brown fox jumps over the lazy dog and keeps going on ".repeat(6);
        let viewport = (100.0, 40.0);
        let settled = |bar: bool| {
            let mut renderer = TextRenderer::new();
            let mut state = TextFieldState::new(&text, "Roboto", 400.0, 14.0);
            state.multiline = true;
            state.wrap = Some(true);
            if bar {
                assert!(
                    state
                        .bar
                        .settings
                        .set(Prop::Show, Some(Value::Choice(Show::Always.index())))
                );
            }
            let (h, v, stamp) = renderer
                .follow_caret(&state, viewport)
                .expect("the caret at the end scrolls down");
            state.horizontal_scroll_offset.current = h;
            state.scroll_offset.current = v;
            state.follow_stamp = stamp;
            assert_eq!(renderer.follow_caret(&state, viewport), None, "settled");
            // The scroll is moved away from the caret (a wheel, a thumb, `set`).
            state.scroll_offset.current = 0.0;
            renderer.follow_caret(&state, viewport)
        };
        assert!(
            settled(false).is_some_and(|(_, v, _)| v > 0.0),
            "without the bar the scroll is pulled back to the caret"
        );
        assert_eq!(
            settled(true),
            None,
            "with the bar on it stays where it was put"
        );
    }

    /// #285: a wrapped multiline input scrolls down to a caret on a later line, by the shaped
    /// lines (a wrapped line is several), and never sideways.
    #[test]
    fn follow_caret_scrolls_a_wrapped_input_by_its_shaped_lines() {
        let text = "the quick brown fox jumps over the lazy dog and keeps going on ".repeat(4);
        let mut renderer = TextRenderer::new();
        let mut state = TextFieldState::new(text.clone(), "Roboto", 400.0, 14.0);
        state.multiline = true;
        state.wrap = Some(true);
        let (h, v, _) = renderer
            .follow_caret(&state, (100.0, 40.0))
            .expect("must scroll");
        assert_eq!(h, 0.0, "a wrapped line has nothing to scroll sideways");
        assert!(
            v > 20.0,
            "the caret at the end is lines below a 40 px box: {v}"
        );
        state.cursor = 0;
        let (_, back, _) = renderer
            .follow_caret(&state, (100.0, 40.0))
            .expect("must scroll back");
        assert_eq!(back, 0.0);
    }

    fn registry_lock() -> std::sync::MutexGuard<'static, ()> {
        crate::fonts::REGISTRY_TEST_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// A 400-line input like the one a drag selects in: shaped for a click, the caret and the
    /// follow only when what shapes it changes.
    fn long_field() -> TextFieldState {
        let text = (0..400)
            .map(|i| format!("line {i:03} the quick brown fox jumps over the lazy dog, again"))
            .collect::<Vec<_>>()
            .join("\n");
        let mut state = TextFieldState::new(text, "Roboto", 400.0, 14.0);
        state.multiline = true;
        state
    }

    fn field_at(width: f32) -> TextPlacement {
        TextPlacement {
            max_width: width,
            ..placement()
        }
    }

    fn a_node() -> NodeId {
        Tree::new().insert(
            NodeKind::TextField(Box::new(long_field())),
            Style::default(),
            PaintProperties::new(Color::from_rgba8(0, 0, 0, 0), 0.0, 1.0),
        )
    }

    /// Everything the interactive paths ask of an input's layout: a click, the caret.
    fn probe(renderer: &mut TextRenderer, state: &TextFieldState, width: f32) {
        renderer.hit_test_position(state, field_at(width), Point::new(20.0, 100.0));
        renderer.field_caret_rect(state, field_at(width));
    }

    #[test]
    fn many_hit_tests_of_unchanged_text_shape_it_once() {
        let _guard = registry_lock();
        let mut renderer = TextRenderer::new();
        let mut state = long_field();
        let first = renderer.hit_test_position(&state, field_at(300.0), Point::new(40.0, 500.0));
        for i in 0..50 {
            let at = Point::new(f64::from(i) * 3.0, 400.0 + f64::from(i) * 7.0);
            renderer.hit_test_position(&state, field_at(300.0), at);
        }
        assert_eq!(renderer.field_shapes, 1);
        // The answer is what a fresh shape gives.
        let fresh =
            TextRenderer::new().hit_test_position(&state, field_at(300.0), Point::new(40.0, 500.0));
        assert_eq!(first, fresh);
        // A selection drag moves the cursor and asks for the caret and the follow too: the same
        // layout serves them all.
        for cursor in [10, 500, 4000, 12000] {
            state.cursor = cursor;
            state.selection_anchor = Some(0);
            renderer.hit_test_position(&state, field_at(300.0), Point::new(5.0, 5.0));
            renderer.field_caret_rect(&state, field_at(300.0));
            renderer.follow_caret(&state, (300.0, 100.0));
        }
        assert_eq!(renderer.field_shapes, 1);
    }

    /// One input to `field_layout`, to change one at a time.
    #[derive(Clone)]
    struct Shaped {
        content: String,
        family: String,
        weight: f32,
        size: f32,
        letter_spacing: f32,
        font_settings: FontSettings,
        line_height: Option<f32>,
        max_width: f32,
        spans: Vec<TextSpan>,
    }

    impl Shaped {
        fn new() -> Self {
            Self {
                content: "the quick brown fox\njumps over the lazy dog\t,".repeat(20),
                family: "Roboto".to_string(),
                weight: 400.0,
                size: 14.0,
                letter_spacing: 0.0,
                font_settings: FontSettings::default(),
                line_height: None,
                max_width: 200.0,
                spans: vec![TextSpan {
                    start: 4,
                    end: 9,
                    ..TextSpan::default()
                }],
            }
        }

        fn shape(&self, renderer: &mut TextRenderer) -> FieldLayout {
            renderer.field_layout(
                &self.content,
                &self.family,
                self.weight,
                self.size,
                (self.letter_spacing, self.line_height, &self.font_settings),
                self.max_width,
                &self.spans,
                &[],
                Brushes::Any(&Vec::new),
            )
        }
    }

    /// Each input `field_layout` is keyed by: change only that one and it shapes again; ask again
    /// with the same and it does not.
    #[allow(clippy::type_complexity)]
    #[test]
    fn each_input_of_a_field_layout_is_part_of_its_key() {
        let _guard = registry_lock();
        let changes: Vec<(&str, Box<dyn Fn(&mut Shaped)>)> = vec![
            ("text", Box::new(|k| k.content.push('x'))),
            (
                "text, same length",
                Box::new(|k| k.content.replace_range(0..1, "T")),
            ),
            (
                "family",
                Box::new(|k| k.family = MONOSPACE_FONT_FAMILY.into()),
            ),
            ("weight", Box::new(|k| k.weight = 700.0)),
            ("size", Box::new(|k| k.size = 15.0)),
            ("letter spacing", Box::new(|k| k.letter_spacing = 1.0)),
            ("line height", Box::new(|k| k.line_height = Some(1.5))),
            ("width", Box::new(|k| k.max_width = 150.0)),
            ("no wrap", Box::new(|k| k.max_width = f32::MAX)),
            ("span range", Box::new(|k| k.spans[0].end = 10)),
            (
                "span color",
                Box::new(|k| k.spans[0].color = Some(Color::WHITE)),
            ),
            ("span weight", Box::new(|k| k.spans[0].weight = Some(700.0))),
            ("span italic", Box::new(|k| k.spans[0].italic = Some(true))),
            ("span size", Box::new(|k| k.spans[0].font_size = Some(20.0))),
            (
                "span family",
                Box::new(|k| k.spans[0].font_family = Some(MONOSPACE_FONT_FAMILY.into())),
            ),
            (
                "another span",
                Box::new(|k| k.spans.push(TextSpan::default())),
            ),
            ("no spans", Box::new(|k| k.spans.clear())),
            (
                "features",
                Box::new(|k| k.font_settings.set_features(vec![(*b"tnum", 1)])),
            ),
            (
                "variations",
                Box::new(|k| k.font_settings.set_variations(vec![(*b"wght", 650.0)])),
            ),
            (
                "span features",
                Box::new(|k| k.spans[0].font_settings.set_features(vec![(*b"smcp", 1)])),
            ),
            (
                "span variations",
                Box::new(|k| {
                    k.spans[0]
                        .font_settings
                        .set_variations(vec![(*b"wdth", 90.0)]);
                }),
            ),
        ];
        for (name, change) in changes {
            let mut renderer = TextRenderer::new();
            let base = Shaped::new();
            base.shape(&mut renderer);
            base.shape(&mut renderer);
            assert_eq!(renderer.field_shapes, 1, "{name}: an unchanged repeat hits");
            let mut changed = base.clone();
            change(&mut changed);
            changed.shape(&mut renderer);
            assert_eq!(renderer.field_shapes, 2, "{name}: a change misses");
            changed.shape(&mut renderer);
            assert_eq!(renderer.field_shapes, 2, "{name}: and then hits");
            // The base is still kept beside it.
            base.shape(&mut renderer);
            assert_eq!(renderer.field_shapes, 2, "{name}: the earlier one is kept");
        }
    }

    /// The memo's answer is what a fresh shape gives, for each of those.
    #[test]
    fn a_memoized_layout_is_the_one_a_fresh_shape_gives() {
        let _guard = registry_lock();
        let mut renderer = TextRenderer::new();
        let mut k = Shaped::new();
        for width in [150.0, 400.0, 150.0] {
            k.max_width = width;
            let memo = k.shape(&mut renderer);
            let fresh = k.shape(&mut TextRenderer::new());
            assert_eq!(memo.height(), fresh.height());
            assert_eq!(memo.full_width(), fresh.full_width());
            assert_eq!(memo.len(), fresh.len());
        }
        assert_eq!(renderer.field_shapes, 2);
    }

    /// A layout shaped before the font registry changed is not served after.
    #[test]
    fn a_change_of_the_font_registry_misses() {
        let _guard = registry_lock();
        let mut renderer = TextRenderer::new();
        let k = Shaped::new();
        k.shape(&mut renderer);
        k.shape(&mut renderer);
        assert_eq!(renderer.field_shapes, 1);
        // As if shaped under the generation before this one.
        {
            let mut memo = renderer.field_layouts();
            let entry = Arc::get_mut(&mut memo[0]).expect("only the memo holds it");
            entry.generation = entry.generation.wrapping_sub(1);
        }
        k.shape(&mut renderer);
        assert_eq!(renderer.field_shapes, 2);
        k.shape(&mut renderer);
        assert_eq!(renderer.field_shapes, 2);
    }

    /// What the callers derive from an input's state is in the key through what they pass.
    #[allow(clippy::single_range_in_vec_init)]
    #[test]
    fn each_state_that_changes_an_inputs_layout_shapes_it_again() {
        let _guard = registry_lock();
        type Change = Box<dyn Fn(&mut TextFieldState)>;
        let changes: Vec<(&str, f32, Change)> = vec![
            ("text", 300.0, Box::new(|s| s.content.insert(0, 'x'))),
            ("font size", 300.0, Box::new(|s| s.font_size = 18.0)),
            ("font weight", 300.0, Box::new(|s| s.font_weight = 700.0)),
            (
                "font family",
                300.0,
                Box::new(|s| s.font_family = MONOSPACE_FONT_FAMILY.into()),
            ),
            (
                "letter spacing",
                300.0,
                Box::new(|s| s.letter_spacing = 2.0),
            ),
            (
                "line height",
                300.0,
                Box::new(|s| s.line_height = Some(1.6)),
            ),
            ("wrap", 300.0, Box::new(|s| s.wrap = Some(true))),
            (
                "whitespace shown",
                300.0,
                Box::new(|s| s.show_whitespace = true),
            ),
            ("obscured", 300.0, Box::new(|s| s.obscured = true)),
            (
                "a fold",
                300.0,
                Box::new(|s| s.folded_ranges = vec![10..400]),
            ),
            (
                "a fold's marker",
                300.0,
                Box::new(|s| {
                    s.folded_ranges = vec![10..400];
                    s.edit_hooks(|h| h.fold_marker = Some("[..]".into()));
                }),
            ),
            (
                "a composition",
                300.0,
                Box::new(|s| s.preedit = Some("ab".into())),
            ),
            (
                "a styled color",
                300.0,
                Box::new(|s| {
                    s.edit_hooks(|h| {
                        h.style_spans = vec![engine_core::FieldSpan {
                            range: 0..10,
                            color: Some(Color::WHITE),
                            ..engine_core::FieldSpan::default()
                        }];
                    });
                }),
            ),
            (
                "a fold marker's color",
                300.0,
                Box::new(|s| {
                    s.folded_ranges = vec![10..400];
                    s.edit_hooks(|h| h.fold_marker_color = Some(Color::WHITE));
                }),
            ),
            (
                "a styled bold range",
                300.0,
                Box::new(|s| {
                    s.edit_hooks(|h| {
                        h.style_spans = vec![engine_core::FieldSpan {
                            range: 0..10,
                            weight: Some(700.0),
                            ..engine_core::FieldSpan::default()
                        }];
                    });
                }),
            ),
        ];
        for (name, width, change) in changes {
            let mut renderer = TextRenderer::new();
            probe(&mut renderer, &long_field(), 300.0);
            probe(&mut renderer, &long_field(), 300.0);
            assert_eq!(
                renderer.field_shapes, 1,
                "{name}: the click and the caret share"
            );
            let mut changed = long_field();
            change(&mut changed);
            probe(&mut renderer, &changed, width);
            assert_eq!(renderer.field_shapes, 2, "{name}: a change shapes again");
            probe(&mut renderer, &changed, width);
            assert_eq!(renderer.field_shapes, 2, "{name}: and then does not");
        }
    }

    /// The width a wrapped input breaks at, and a composition's text and place.
    #[test]
    fn a_wrapped_inputs_width_and_a_compositions_place_shape_again() {
        let _guard = registry_lock();
        let mut renderer = TextRenderer::new();
        let mut wrapped = long_field();
        wrapped.wrap = Some(true);
        probe(&mut renderer, &wrapped, 300.0);
        probe(&mut renderer, &wrapped, 300.0);
        assert_eq!(renderer.field_shapes, 1);
        probe(&mut renderer, &wrapped, 250.0);
        assert_eq!(renderer.field_shapes, 2);
        // An input that does not wrap does not care about its width.
        let plain = long_field();
        probe(&mut renderer, &plain, 300.0);
        assert_eq!(renderer.field_shapes, 3);
        probe(&mut renderer, &plain, 250.0);
        assert_eq!(renderer.field_shapes, 3);

        // A composition: its text, and where in the text it sits (the cursor).
        let mut composing = long_field();
        composing.preedit = Some("ab".into());
        composing.cursor = 5;
        probe(&mut renderer, &composing, 300.0);
        assert_eq!(renderer.field_shapes, 4);
        composing.cursor = 9;
        probe(&mut renderer, &composing, 300.0);
        assert_eq!(renderer.field_shapes, 5);
        composing.preedit = Some("ac".into());
        probe(&mut renderer, &composing, 300.0);
        assert_eq!(renderer.field_shapes, 6);
        probe(&mut renderer, &composing, 300.0);
        assert_eq!(renderer.field_shapes, 6);

        // A color changes no geometry, and is not in what the callers pass: no new shape.
        let before = renderer.field_shapes;
        let mut colored = long_field();
        colored.cursor = 3;
        colored.syntax_spans = vec![(0..4, Color::WHITE)];
        probe(&mut renderer, &colored, 300.0);
        assert_eq!(renderer.field_shapes, before);

        // What an empty input shows in its place.
        let mut empty = TextFieldState::new("", "Roboto", 400.0, 14.0);
        empty.placeholder = "Search".into();
        renderer.field_caret_rect(&empty, field_at(300.0));
        assert_eq!(renderer.field_shapes, 7);
        empty.placeholder = "Searcx".into();
        renderer.field_caret_rect(&empty, field_at(300.0));
        assert_eq!(renderer.field_shapes, 8);
        renderer.field_caret_rect(&empty, field_at(300.0));
        assert_eq!(renderer.field_shapes, 8);
    }

    /// The geometry the Python side asks for goes through the memo: a gutter asking for the line
    /// of every row, the visible lines, the extent, the ranges, the caret (and so the input
    /// method's area) and the rows.
    #[test]
    fn the_python_facing_geometry_shapes_unchanged_text_once() {
        let _guard = registry_lock();
        let mut renderer = TextRenderer::new();
        let id = a_node();
        let state = long_field();
        let at = field_at(300.0);
        // 40 `line_rect` calls, as a gutter makes per refresh.
        for line in 0..40 {
            assert!(renderer.field_line_rect(id, &state, at, line).is_some());
        }
        assert_eq!(renderer.field_shapes, 1);
        renderer.field_visible_lines(id, &state, at, (0.0, 200.0));
        renderer.field_caret_rect(&state, at);
        renderer.field_content_extent(&state, (300.0, 200.0));
        renderer.follow_caret(&state, (300.0, 200.0));
        renderer.hit_test_position(&state, at, Point::new(10.0, 10.0));
        assert_eq!(renderer.field_shapes, 1);
        // R5d: the ranges and the rows are asked of the same chunks, so they shape nothing more.
        renderer.field_range_rects(&state, at, 10, 3000);
        renderer.field_rows(&state, (300.0, 200.0), engine_core::RowQuery::Start);
        renderer.field_rows(
            &state,
            (300.0, 200.0),
            engine_core::RowQuery::Vertical {
                down: true,
                page: false,
                goal_x: None,
            },
        );
        assert_eq!(renderer.field_shapes, 1);
        // The visual steps and a double click ask `parley` itself, which is given one layout of
        // the whole text, once, which then serves them all.
        renderer.field_rows(
            &state,
            (300.0, 200.0),
            engine_core::RowQuery::Visual {
                right: true,
                word: false,
                extend: false,
            },
        );
        assert_eq!(renderer.field_shapes, 2);
        // Another input with the same text is its own line blocks but not another shape.
        let other = a_node();
        renderer.field_line_rect(other, &state, at, 3);
        assert_eq!(renderer.field_shapes, 2);
        // A new line blocks cache (the node's is dropped) comes from the memo too.
        renderer.line_cache.clear();
        renderer.field_line_rect(id, &state, at, 3);
        assert_eq!(renderer.field_shapes, 2);
        // An edit shapes once, however many lines are then asked for.
        let mut edited = long_field();
        edited.content.push_str("\nmore");
        for line in 0..40 {
            renderer.field_line_rect(id, &edited, at, line);
        }
        assert_eq!(renderer.field_shapes, 3);
    }

    #[test]
    fn a_few_inputs_do_not_push_each_other_out_and_the_memo_is_bounded() {
        let _guard = registry_lock();
        let mut renderer = TextRenderer::new();
        let a = long_field();
        let mut b = long_field();
        b.content.push_str(" and more");
        for _ in 0..10 {
            renderer.hit_test_position(&a, field_at(300.0), Point::new(1.0, 1.0));
            renderer.hit_test_position(&b, field_at(300.0), Point::new(1.0, 1.0));
        }
        assert_eq!(
            renderer.field_shapes, 2,
            "two inputs on screen shape once each"
        );
        for i in 0..FIELD_LAYOUT_MEMO + 20 {
            let mut c = TextFieldState::new(format!("text {i}"), "Roboto", 400.0, 14.0);
            c.multiline = true;
            renderer.hit_test_position(&c, field_at(300.0), Point::new(1.0, 1.0));
        }
        assert_eq!(renderer.field_layouts().len(), FIELD_LAYOUT_MEMO);
    }

    /// The memo is bounded by bytes too: the least recently used go to stay under the cap, and a
    /// layout that is over it alone is kept apart from that budget (only the newest such one).
    #[test]
    fn the_memo_is_capped_by_bytes() {
        let _guard = registry_lock();
        let mut renderer = TextRenderer::new();
        let text = |n: usize| "abcdefgh ".repeat(n);
        let one = field_layout_bytes(text(100).len(), 0);
        // Room for two of these, not three.
        renderer.field_layout_cap = one * 2 + one / 2;
        let shape = |renderer: &mut TextRenderer, content: &str| {
            renderer.field_layout(
                content,
                "Roboto",
                400.0,
                14.0,
                (0.0, None, &FontSettings::default()),
                200.0,
                &[],
                &[],
                Brushes::Any(&Vec::new),
            )
        };
        let (a, b, c) = (text(100), text(100) + "b", text(100) + "c");
        shape(&mut renderer, &a);
        shape(&mut renderer, &b);
        assert_eq!(renderer.field_layouts().len(), 2);
        shape(&mut renderer, &c);
        assert_eq!(renderer.field_layouts().len(), 2, "the oldest went");
        assert_eq!(renderer.field_shapes, 3);
        shape(&mut renderer, &c);
        shape(&mut renderer, &b);
        assert_eq!(renderer.field_shapes, 3, "the two newest stay");
        shape(&mut renderer, &a);
        assert_eq!(renderer.field_shapes, 4, "the oldest was dropped");
        assert!(
            renderer
                .field_layouts()
                .iter()
                .map(|e| e.bytes)
                .sum::<usize>()
                <= renderer.field_layout_cap
        );

        // One over the cap on its own is kept, and does not push the others out.
        let big = text(2000);
        assert!(field_layout_bytes(big.len(), 0) > renderer.field_layout_cap);
        let kept: Vec<usize> = renderer.field_layouts().iter().map(|e| e.bytes).collect();
        let layout = shape(&mut renderer, &big);
        assert!(layout.height() > 0.0);
        let after: Vec<usize> = renderer.field_layouts().iter().map(|e| e.bytes).collect();
        assert_eq!(after[1..], kept[..], "the others stay");
        assert!(after[0] > renderer.field_layout_cap, "the big one is first");
        let shapes = renderer.field_shapes;
        shape(&mut renderer, &big);
        assert_eq!(renderer.field_shapes, shapes, "not shaped again");
        // Only the newest one over the cap stays.
        let bigger = text(2000) + "b";
        shape(&mut renderer, &bigger);
        let big_ones = renderer
            .field_layouts()
            .iter()
            .filter(|e| e.bytes > renderer.field_layout_cap)
            .count();
        assert_eq!(big_ones, 1);
    }

    /// A 40-line multiline input (each line wraps to several rows at 100 px), the byte offset
    /// each line starts at, and the box it is shown in.
    fn wrap_toggle_field(wrap: bool) -> (TextRenderer, TextFieldState, Vec<usize>, (f32, f32)) {
        let lines: Vec<String> = (0..40)
            .map(|i| format!("line {i} the quick brown fox jumps over the lazy dog"))
            .collect();
        let mut starts = Vec::new();
        let mut at = 0;
        for line in &lines {
            starts.push(at);
            at += line.len() + 1;
        }
        let mut state = TextFieldState::new(lines.join("\n"), "Roboto", 400.0, 14.0);
        state.multiline = true;
        state.wrap = Some(wrap);
        state.cursor = 0;
        (TextRenderer::new(), state, starts, (100.0, 120.0))
    }

    /// Where the caret at `cursor` is, `(top, bottom)`, with the text scrolled to the top.
    fn caret_span(
        renderer: &mut TextRenderer,
        state: &mut TextFieldState,
        cursor: usize,
        width: f32,
    ) -> (f64, f64) {
        state.cursor = cursor;
        let rect = renderer.field_caret_rect(
            state,
            TextPlacement {
                x: 0.0,
                y: 0.0,
                max_width: width,
                color: peniko::Color::TRANSPARENT,
                box_height: None,
            },
        );
        (rect.y0, rect.y1)
    }

    /// Switches `state` to the other wrap and returns the offsets the view gets, as the engine's
    /// `follow_fields` does: the top row from the old layout, then the new one scrolled to it.
    fn toggle_wrap(
        renderer: &mut TextRenderer,
        state: &mut TextFieldState,
        viewport: (f32, f32),
        scroll: (f64, f64),
        wrap: bool,
    ) -> (f64, f64, u64) {
        let (top, in_view) = renderer.field_top_row(state, viewport, scroll);
        state.wrap = Some(wrap);
        renderer.field_scroll_to_row(state, viewport, top, in_view)
    }

    /// Toggling `wrap` keeps the row at the top of the view there, however far the view was
    /// scrolled into it, and a caret that stays in view does not move it.
    #[test]
    fn toggling_wrap_keeps_the_first_visible_line_at_the_top() {
        let (mut renderer, mut state, starts, viewport) = wrap_toggle_field(false);
        let (top, _) = caret_span(&mut renderer, &mut state, starts[20], viewport.0);
        // The view is a little way into line 20, which is the first one showing; the caret is
        // on the line below it, in view before and after.
        let scroll = (0.0, top + 3.0);
        state.cursor = starts[21];
        let (top_row, in_view) = renderer.field_top_row(&state, viewport, scroll);
        assert_eq!(
            top_row, starts[20],
            "the row under the top edge of the view"
        );
        assert!(in_view, "the caret is in view");
        state.wrap = Some(true);
        let (h, v, _) = renderer.field_scroll_to_row(&state, viewport, top_row, in_view);
        let (want, _) = caret_span(&mut renderer, &mut state, starts[20], viewport.0);
        assert_eq!(h, 0.0, "a wrapped input never scrolls sideways");
        assert!(
            want > 100.0 && (v - want).abs() < 0.01,
            "line 20 is at the top of the wrapped view: {v} vs {want}"
        );
        // And back: line 20 is the top of the unwrapped view again.
        state.cursor = starts[21];
        let (back_h, back, _) = toggle_wrap(&mut renderer, &mut state, viewport, (0.0, v), false);
        let (want, _) = caret_span(&mut renderer, &mut state, starts[20], viewport.0);
        assert_eq!(back_h, 0.0);
        assert!((back - want).abs() < 0.01, "{back} vs {want}");
        // A view that starts exactly where a row does names that row as its top, not the one
        // above (rows overlap by a pixel), and a caret on it is in view.
        state.cursor = starts[20];
        let (row, in_view) = renderer.field_top_row(&state, viewport, (0.0, back));
        assert_eq!(row, starts[20]);
        assert!(in_view);
        let (settled, _, _) = renderer.field_scroll_to_row(&state, viewport, row, in_view);
        assert_eq!(settled, 0.0);
    }

    /// A caret that was in view and is pushed out of it by the new layout is followed, by the
    /// least scroll that shows it.
    #[test]
    fn toggling_wrap_follows_a_caret_the_new_layout_moves_out_of_view() {
        let (mut renderer, mut state, starts, viewport) = wrap_toggle_field(false);
        let (top, _) = caret_span(&mut renderer, &mut state, starts[10], viewport.0);
        // Line 15 is five lines down: in view without wrapping (7 lines show), far below once
        // each line takes several rows.
        state.cursor = starts[15];
        let (h, v, _) = toggle_wrap(&mut renderer, &mut state, viewport, (0.0, top), true);
        let (_, bottom) = caret_span(&mut renderer, &mut state, starts[15], viewport.0);
        assert_eq!(h, 0.0);
        assert!(
            (v - (bottom - f64::from(viewport.1))).abs() < 0.01,
            "scrolled just far enough to show the caret's row at the bottom: {v}, caret ends at {bottom}"
        );
    }

    /// A caret the view was already scrolled away from is not chased by a `wrap` change.
    #[test]
    fn toggling_wrap_does_not_chase_a_caret_that_was_out_of_view() {
        let (mut renderer, mut state, starts, viewport) = wrap_toggle_field(false);
        let (top, _) = caret_span(&mut renderer, &mut state, starts[30], viewport.0);
        state.cursor = starts[2];
        let (top_row, in_view) = renderer.field_top_row(&state, viewport, (0.0, top));
        assert_eq!(top_row, starts[30]);
        assert!(!in_view, "the caret is lines above the view");
        state.wrap = Some(true);
        let (_, v, stamp) = renderer.field_scroll_to_row(&state, viewport, top_row, in_view);
        let (want, _) = caret_span(&mut renderer, &mut state, starts[30], viewport.0);
        assert!(
            (v - want).abs() < 0.01,
            "line 30 stays at the top: {v} vs {want}"
        );
        // The view is settled there: following the caret does not pull it away until it moves.
        state.cursor = starts[2];
        state.scroll_offset.current = v;
        state.follow_stamp = stamp;
        assert_eq!(renderer.follow_caret(&state, viewport), None);
    }

    /// Wrapping to none shortens the text, so the old top row's place is clamped to what is left:
    /// the view ends at the end of the text instead of past it.
    #[test]
    fn toggling_wrap_clamps_to_the_end_of_the_new_layout() {
        let (mut renderer, mut state, starts, viewport) = wrap_toggle_field(true);
        let last = starts[39];
        state.cursor = state.content.len();
        let (_, end, _) = renderer
            .follow_caret(&state, viewport)
            .expect("the caret at the end scrolls down");
        let (_, v, _) = toggle_wrap(&mut renderer, &mut state, viewport, (0.0, end), false);
        let (_, bottom) = caret_span(&mut renderer, &mut state, last, viewport.0);
        assert!(
            (v - (bottom - f64::from(viewport.1))).abs() < 0.5,
            "line 39 is the last row of the unwrapped text and ends the view: {v} vs {bottom}"
        );
    }

    /// Perf (F7): the text an input's stamps hash is hashed once after each change
    /// (`FieldText::hash64`), not on every check of a stamp.
    mod event_sweeps {
        use super::*;

        fn wrapped_field() -> TextFieldState {
            let text = "the quick brown fox jumps over the lazy dog\n".repeat(40);
            let mut state = TextFieldState::new(text, "Roboto", 400.0, 14.0);
            state.multiline = true;
            state.wrap = Some(true);
            state
        }

        /// The stamps a settled input holds, as the window's follow step leaves them.
        fn settle(renderer: &mut TextRenderer, state: &mut TextFieldState, viewport: (f32, f32)) {
            let (h, v, stamp) = renderer
                .follow_caret(state, viewport)
                .expect("the caret at the end scrolls down");
            state.horizontal_scroll_offset.current = h;
            state.scroll_offset.current = v;
            state.follow_stamp = stamp;
            let (extent, stamp) = renderer
                .field_content_extent(state, viewport)
                .expect("measured");
            state.content_extent = extent;
            state.extent_stamp = stamp;
        }

        #[test]
        fn a_stamp_hashes_the_text_once_per_change_and_not_per_check() {
            let _guard = registry_lock();
            let mut renderer = TextRenderer::new();
            let mut state = wrapped_field();
            let viewport = (200.0, 80.0);
            let len = state.content.len() as u64;
            let bytes = |renderer: &TextRenderer| renderer.counters().stamp_hash_bytes;
            assert_eq!(bytes(&renderer), 0);

            // A new text: the follow reads it once, and the extent after it finds the hash kept.
            settle(&mut renderer, &mut state, viewport);
            assert_eq!(bytes(&renderer), len);

            // Settled: however many events check the stamps, no text is hashed.
            for _ in 0..50 {
                assert_eq!(renderer.follow_caret(&state, viewport), None);
                assert_eq!(renderer.field_content_extent(&state, viewport), None);
            }
            assert_eq!(bytes(&renderer), len);

            // The caret moves (an arrow key, a click): the follow works it out again, and still no
            // text is hashed.
            state.cursor = 0;
            assert!(renderer.follow_caret(&state, viewport).is_some());
            assert_eq!(bytes(&renderer), len);

            // A change of the text is read once more, for both stamps together.
            state.content.push('x');
            assert!(renderer.follow_caret(&state, viewport).is_some());
            assert!(renderer.field_content_extent(&state, viewport).is_some());
            assert_eq!(bytes(&renderer), len + state.content.len() as u64);
        }

        /// What each stamp is worked out from: the hash of the text stands for the text, so a
        /// text of the same length differs, the same text again does not, and the caret is in the
        /// follow stamp only.
        #[test]
        fn the_stamps_follow_the_text_and_the_caret() {
            let viewport = (100.0f32, 20.0f32);
            let stamps = |state: &TextFieldState| {
                (
                    follow_stamp(state, viewport, 0.0, 0.0),
                    extent_stamp(state, viewport.0),
                    lines_stamp(state, viewport.0),
                )
            };
            let mut state = TextFieldState::new("hello world", "Roboto", 400.0, 14.0);
            let base = stamps(&state);
            // The same text in another state (and the hash taken or not) is the same stamps.
            let twin = TextFieldState::new("hello world", "Roboto", 400.0, 14.0);
            twin.content.hash64();
            assert_eq!(stamps(&twin), base);

            // The caret only: the follow stamp changes, those of the text's shape do not.
            state.cursor = 3;
            let moved = stamps(&state);
            assert_ne!(moved.0, base.0, "the caret is part of the follow stamp");
            assert_eq!((moved.1, moved.2), (base.1, base.2));
            state.cursor = 11;
            assert_eq!(stamps(&state), base);

            // The text, the same length: all three change, and change back with it.
            state.content.replace_range(0..1, "J");
            let edited = stamps(&state);
            assert!(edited.0 != base.0 && edited.1 != base.1 && edited.2 != base.2);
            state.content.replace_range(0..1, "h");
            assert_eq!(stamps(&state), base);
            // Longer, shorter, and replaced as a whole.
            state.content.push('!');
            assert!(stamps(&state).0 != base.0);
            state.content.set("hello world");
            assert_eq!(stamps(&state), base);
            state.content.set("");
            assert!(stamps(&state).1 != base.1);
        }
    }

    /// Draws input `state` into a scratch scene, as a frame does.
    fn paint_field(
        renderer: &mut TextRenderer,
        frame: &FrameRenderer,
        state: &TextFieldState,
        id: NodeId,
    ) {
        let mut scene = Scene::new(400, 400);
        renderer.draw_field(
            &mut scene,
            &mut frame.resources_mut(),
            state,
            field_at(300.0),
            false,
            id,
        );
    }

    /// Syntax colors on every few characters, in alternating colors.
    fn colored(state: &mut TextFieldState) {
        state.syntax_spans = (0..200)
            .map(|i| {
                let color = if i % 2 == 0 {
                    Color::WHITE
                } else {
                    Color::from_rgba8(200, 40, 40, 255)
                };
                (i * 5..i * 5 + 4, color)
            })
            .collect();
    }

    /// What a keystroke asks of the text: the geometry (a click, the caret, a gutter's line) and
    /// the frame's paint of it. The layout is shaped once for all of them, whichever comes first
    /// -- also with syntax colors, folds, shown whitespace and wrapping, whose offsets the paint
    /// and the geometry both map.
    #[allow(clippy::single_range_in_vec_init)]
    #[test]
    fn a_paint_and_the_geometry_of_unchanged_text_shape_it_once() {
        let _guard = registry_lock();
        type Setup = Box<dyn Fn(&mut TextFieldState)>;
        let variants: Vec<(&str, Setup)> = vec![
            ("plain", Box::new(|_| {})),
            ("colored", Box::new(colored)),
            (
                "folded and colored",
                Box::new(|s| {
                    colored(s);
                    s.folded_ranges = vec![10..400];
                }),
            ),
            (
                "whitespace shown and colored",
                Box::new(|s| {
                    colored(s);
                    s.show_whitespace = true;
                }),
            ),
            (
                "wrapped and colored",
                Box::new(|s| {
                    colored(s);
                    s.wrap = Some(true);
                }),
            ),
        ];
        pollster::block_on(async {
            let frame = frame_renderer_for_test().await;
            for (name, setup) in variants {
                let mut state = long_field();
                setup(&mut state);
                let id = a_node();
                let at = field_at(300.0);
                let geometry = |renderer: &mut TextRenderer, state: &TextFieldState| {
                    probe(renderer, state, 300.0);
                    assert!(renderer.field_line_rect(id, state, at, 0).is_some());
                    renderer.field_range_rects(state, at, 10, 300);
                };
                // The geometry asked first (the key's dispatch), then the frame.
                let mut renderer = TextRenderer::new();
                geometry(&mut renderer, &state);
                paint_field(&mut renderer, &frame, &state, id);
                paint_field(&mut renderer, &frame, &state, id);
                let c = renderer.counters();
                assert!(
                    (1..=2).contains(&c.field_builds),
                    "{name}: geometry, then paint: {}",
                    c.field_builds
                );
                assert_eq!(
                    c.paint_shapes, 0,
                    "{name}: paint does not shape around the memo"
                );
                // The frame first, then the geometry.
                let mut renderer = TextRenderer::new();
                paint_field(&mut renderer, &frame, &state, id);
                geometry(&mut renderer, &state);
                let c = renderer.counters();
                // The range's rectangles are asked of `parley` itself: of one layout of the whole
                // text, which a paint of chunks is not.
                assert!(
                    (1..=2).contains(&c.field_builds),
                    "{name}: paint, then geometry: {}",
                    c.field_builds
                );
                assert_eq!(c.paint_shapes, 0, "{name}");
                // A keystroke changes the text, and is one shape for both again.
                let before = renderer.counters().field_builds;
                state.content.insert(5, 'x');
                state.cursor = 6;
                geometry(&mut renderer, &state);
                paint_field(&mut renderer, &frame, &state, id);
                // One shape for the caret, the click and the paint, and the whole layout the
                // range's rectangles ask of `parley` itself, when the others are chunks.
                let shaped = renderer.counters().field_builds - before;
                assert!(
                    (1..=2).contains(&shaped),
                    "{name}: shapes for the edit: {shaped}"
                );
            }
        });
    }

    /// A composition spliced into the text is shaped once for the caret and the paint.
    #[test]
    fn a_paint_and_the_caret_of_a_composition_shape_it_once() {
        let _guard = registry_lock();
        pollster::block_on(async {
            let frame = frame_renderer_for_test().await;
            let mut state = long_field();
            colored(&mut state);
            state.cursor = 5;
            state.preedit = Some("ab".into());
            let id = a_node();
            let mut renderer = TextRenderer::new();
            renderer.field_caret_rect(&state, field_at(300.0));
            paint_field(&mut renderer, &frame, &state, id);
            let c = renderer.counters();
            assert_eq!((c.field_builds, c.paint_shapes), (1, 0));
        });
    }

    /// What painting needs from a memoized layout is its colors: one without them (or with
    /// others) is shaped again; the geometry takes any.
    #[test]
    fn a_paint_takes_only_a_layout_with_its_own_colors() {
        let _guard = registry_lock();
        let mut renderer = TextRenderer::new();
        let shape = |renderer: &mut TextRenderer, brushes: Brushes<'_>| {
            renderer.field_layout(
                "hello world",
                "Roboto",
                400.0,
                14.0,
                (0.0, None, &FontSettings::default()),
                200.0,
                &[],
                &[],
                brushes,
            )
        };
        let red = vec![(0..5, Color::from_rgba8(200, 0, 0, 255))];
        let blue = vec![(0..5, Color::from_rgba8(0, 0, 200, 255))];
        shape(&mut renderer, Brushes::Any(&Vec::new));
        assert_eq!(renderer.field_shapes, 1);
        shape(&mut renderer, Brushes::Exactly(&red));
        assert_eq!(
            renderer.field_shapes, 2,
            "none of those colors: shaped again"
        );
        shape(&mut renderer, Brushes::Exactly(&red));
        shape(&mut renderer, Brushes::Any(&Vec::new));
        shape(&mut renderer, Brushes::Any(&|| blue.clone()));
        assert_eq!(renderer.field_shapes, 2, "the geometry takes any");
        shape(&mut renderer, Brushes::Exactly(&blue));
        assert_eq!(renderer.field_shapes, 3);
        shape(&mut renderer, Brushes::Exactly(&Vec::new()));
        assert_eq!(renderer.field_shapes, 3, "the first one had no colors");
    }

    /// Every glyph of every run as (id, x, y in hundredths, brush).
    fn glyph_trace(layout: Laid<'_>) -> Vec<(u64, i32, i32, [u8; 4])> {
        let mut out = Vec::new();
        for row in layout.rows() {
            for item in row.line.items() {
                let PositionedLayoutItem::GlyphRun(run) = item else {
                    continue;
                };
                let brush = run.style().brush;
                for glyph in run.positioned_glyphs() {
                    out.push((
                        u64::from(glyph.id),
                        (glyph.x * 100.0).round() as i32,
                        ((glyph.y + row.offset) * 100.0).round() as i32,
                        brush,
                    ));
                }
            }
        }
        out
    }

    /// R5b, stage 1: the layout the field code holds (`FieldLayout`, from the memo) is the one
    /// `build_field_layout` makes of the same inputs, glyph for glyph, and the caret and a range
    /// of the field come out where that layout puts them: a plain text, a wrapped one, a mixed
    /// left-to-right and right-to-left one, one with `style_spans`, and one with a composition.
    /// Stage 2 changes what is behind `FieldLayout`, and this is what it must keep giving.
    #[test]
    fn the_field_layout_is_the_layout_a_direct_build_makes() {
        let _guard = registry_lock();
        let mut renderer = TextRenderer::new();
        let mut cases: Vec<(&str, TextFieldState, f32)> = Vec::new();
        let mut plain = TextFieldState::new("hello world\nsecond line here", "Roboto", 400.0, 14.0);
        plain.multiline = true;
        plain.cursor = 8;
        cases.push(("plain", plain, 300.0));
        let mut wrapped = TextFieldState::new(
            "the quick brown fox jumps over the lazy dog\nand a second paragraph that wraps too",
            "Roboto",
            400.0,
            14.0,
        );
        wrapped.multiline = true;
        wrapped.wrap = Some(true);
        wrapped.cursor = 30;
        cases.push(("wrapped", wrapped, 90.0));
        let mut mixed = TextFieldState::new(
            "abc \u{5E9}\u{5DC}\u{5D5}\u{5DD} def\nxyz \u{645}\u{631}\u{62D}\u{628}\u{627} 123",
            "Roboto",
            400.0,
            14.0,
        );
        mixed.multiline = true;
        mixed.cursor = 6;
        cases.push(("mixed directions", mixed, 300.0));
        let mut styled =
            TextFieldState::new("big and bold words here\nnext line", "Roboto", 400.0, 14.0);
        styled.multiline = true;
        styled.cursor = 9;
        styled.edit_hooks(|hooks| {
            hooks.style_spans = vec![
                engine_core::FieldSpan {
                    range: 0..3,
                    font_size: Some(24.0),
                    ..engine_core::FieldSpan::default()
                },
                engine_core::FieldSpan {
                    range: 8..12,
                    weight: Some(700.0),
                    ..engine_core::FieldSpan::default()
                },
            ];
        });
        cases.push(("style spans", styled, 300.0));
        let mut composing = TextFieldState::new("one two three\nfour", "Roboto", 400.0, 14.0);
        composing.multiline = true;
        composing.cursor = 7;
        composing.preedit = Some("xyz".to_string());
        cases.push(("composition", composing, 300.0));

        for (name, state, width) in &cases {
            let at = field_at(*width);
            let composing = state.preedit.as_deref().filter(|p| !p.is_empty());
            let display = match composing {
                Some(p) => {
                    let mut combined = state.content.clone();
                    combined.insert_str(state.cursor, p);
                    combined
                }
                None => state.content.clone(),
            };
            let spans = field_text_spans(state, composing.is_none(), || {
                |offset: usize, starts: bool| match composing {
                    Some(p) if offset > state.cursor || (starts && offset == state.cursor) => {
                        offset + p.len()
                    }
                    _ => offset,
                }
            });
            let settings = (
                state.letter_spacing,
                state.line_height,
                &state.font_settings,
            );
            let max_width = field_max_width(state, at.max_width);
            let direct = renderer.build_field_layout(
                &display,
                &state.font_family,
                state.font_weight,
                state.font_size,
                settings,
                max_width,
                &spans,
                &[],
                &[],
            );
            let held = renderer.field_layout(
                &display,
                &state.font_family,
                state.font_weight,
                state.font_size,
                settings,
                max_width,
                &spans,
                &[],
                Brushes::Exactly(&[]),
            );
            assert_eq!(
                glyph_trace(held.shown()),
                glyph_trace(Laid::One(&direct)),
                "{name}: glyphs"
            );
            assert_eq!(held.len(), direct.len(), "{name}: rows");
            assert_eq!(held.height(), direct.height(), "{name}: height");
            assert_eq!(held.width(), direct.width(), "{name}: width");

            // The caret, at the end of the composition while composing.
            let placed = aligned_field(at, state, direct.width(), direct.height());
            let caret_at = state.cursor + composing.map_or(0, str::len);
            let bounds = Cursor::from_byte_index(&direct, caret_at, caret_affinity(state))
                .geometry(&direct, state.caret_width.max(0.0));
            let caret = Rect::new(
                bounds.x0 + placed.x,
                bounds.y0 + placed.y,
                bounds.x1 + placed.x,
                bounds.y1 + placed.y,
            );
            assert_eq!(renderer.field_caret_rect(state, at), caret, "{name}: caret");

            // A range before the caret, across the first rows.
            let (start, end) = (2, 6.min(state.cursor));
            let selection = Selection::new(
                Cursor::from_byte_index(&direct, start, Affinity::Downstream),
                Cursor::from_byte_index(&direct, end, Affinity::Downstream),
            );
            let wanted: Vec<Rect> = selection
                .geometry(&direct)
                .into_iter()
                .map(|(b, _)| {
                    Rect::new(
                        b.x0 + placed.x,
                        b.y0 + placed.y,
                        b.x1 + placed.x,
                        b.y1 + placed.y,
                    )
                })
                .collect();
            assert!(!wanted.is_empty(), "{name}: a range with rects");
            assert_eq!(
                renderer.field_range_rects(state, at, start, end),
                wanted,
                "{name}: range"
            );
        }
    }

    /// Whether two rectangles are the same to within a hundredth of a pixel: a chunk's top is the
    /// sum of the heights above it, which `parley` sums in its own order.
    fn near_rect(a: Rect, b: Rect) -> bool {
        [(a.x0, b.x0), (a.y0, b.y0), (a.x1, b.x1), (a.y1, b.y1)]
            .iter()
            .all(|(p, q)| (p - q).abs() < 0.01)
    }

    /// R5b, stage 2: a long plain text held as chunks of lines is, row for row and glyph for
    /// glyph, the layout shaping it whole gives, with the same heights and widths, and the caret
    /// at the same place; and an edit shapes only the lines it touches.
    #[test]
    fn a_chunked_layout_is_the_layout_a_whole_shaping_makes() {
        let _guard = registry_lock();
        let mut renderer = TextRenderer::new();
        let font_settings = FontSettings::default();
        let settings = (0.0_f32, None, &font_settings);
        let red = Color::from_rgba8(200, 0, 0, 255);
        let blue = Color::from_rgba8(0, 0, 200, 255);

        let check = |renderer: &mut TextRenderer,
                     name: &str,
                     content: &str,
                     width: f32,
                     colors: &[(Range<usize>, Color)]|
         -> u64 {
            let before = renderer.chunk_shapes;
            let held = renderer.field_layout_for(
                content,
                "Roboto",
                400.0,
                14.0,
                settings,
                width,
                &[],
                &[],
                Brushes::Exactly(colors),
                Want::Chunks,
            );
            let shaped = renderer.chunk_shapes - before;
            assert!(!held.is_whole(), "{name}: chunks");
            let direct = renderer.build_field_layout(
                content,
                "Roboto",
                400.0,
                14.0,
                settings,
                width,
                &[],
                &[],
                colors,
            );
            assert_eq!(
                glyph_trace(held.shown()),
                glyph_trace(Laid::One(&direct)),
                "{name}: glyphs and colors"
            );
            assert_eq!(held.len(), direct.len(), "{name}: rows");
            assert!(
                (held.height() - direct.height()).abs() < 0.01,
                "{name}: height {} and {}",
                held.height(),
                direct.height()
            );
            assert_eq!(held.width(), direct.width(), "{name}: width");
            assert_eq!(held.full_width(), direct.full_width(), "{name}: full width");
            let rows: Vec<Range<usize>> = held.shown().rows().map(|row| row.text_range()).collect();
            let wanted: Vec<Range<usize>> = direct.lines().map(|line| line.text_range()).collect();
            assert_eq!(rows, wanted, "{name}: the text of each row");
            let tops: Vec<(f32, f32)> =
                held.shown().rows().map(|r| (r.top(), r.bottom())).collect();
            let wanted: Vec<(f32, f32)> = direct
                .lines()
                .map(|l| (l.metrics().block_min_coord, l.metrics().block_max_coord))
                .collect();
            assert_eq!(tops.len(), wanted.len(), "{name}: rows");
            for (at, (got, want)) in tops.iter().zip(&wanted).enumerate() {
                assert!(
                    (got.0 - want.0).abs() < 0.01 && (got.1 - want.1).abs() < 0.01,
                    "{name}: row {at} is at {got:?}, not {want:?}"
                );
            }
            // The caret at the start, the end, the start of every line and a place in each.
            let mut offsets = vec![0, content.len()];
            for (at, _) in content.match_indices('\n') {
                offsets.extend([at, at + 1, (at + 1 + 3).min(content.len())]);
            }
            for offset in offsets {
                if !content.is_char_boundary(offset) {
                    continue;
                }
                let bar = Cursor::from_byte_index(&direct, offset, Affinity::Downstream)
                    .geometry(&direct, 1.5);
                let got = held.shown().caret(offset, Affinity::Downstream, 1.5);
                assert!(
                    near_rect(got, Rect::new(bar.x0, bar.y0, bar.x1, bar.y1)),
                    "{name}: caret at {offset}: {got:?}"
                );
            }
            shaped
        };

        let lines: Vec<String> = (0..40)
            .map(|i| format!("line number {i} of the sample text"))
            .collect();
        let base = lines.join("\n");
        let colors = vec![
            (5..9, red),
            // Across a line feed.
            (30..50, blue),
            (base.len() - 6..base.len(), red),
        ];
        assert_eq!(check(&mut renderer, "plain", &base, 400.0, &[]), 40);
        // The colors are part of a chunk, and relative to it: the three lines they touch.
        assert_eq!(check(&mut renderer, "colored", &base, 400.0, &colors), 3);
        assert_eq!(
            check(&mut renderer, "colored again", &base, 400.0, &colors),
            0,
            "an unchanged text is every chunk from the memo"
        );

        // An edit in the first, a middle and the last line shapes that line alone.
        let at_start = format!("X{base}");
        assert_eq!(check(&mut renderer, "first", &at_start, 400.0, &[]), 1);
        let middle_at: usize = lines[..20].iter().map(|l| l.len() + 1).sum();
        let mut middle = base.clone();
        middle.insert(middle_at + 4, 'Z');
        assert_eq!(check(&mut renderer, "middle", &middle, 400.0, &[]), 1);
        let last = format!("{base}!");
        assert_eq!(check(&mut renderer, "last", &last, 400.0, &[]), 1);
        let mut split = base.clone();
        split.insert(middle_at + 8, '\n');
        assert_eq!(check(&mut renderer, "split", &split, 400.0, &[]), 2);
        let mut joined = base.clone();
        joined.remove(lines[0].len());
        assert_eq!(check(&mut renderer, "join", &joined, 400.0, &[]), 1);
        let mut blank = base.clone();
        blank.insert(middle_at, '\n');
        check(&mut renderer, "a blank line", &blank, 400.0, &[]);
        check(
            &mut renderer,
            "a final line feed",
            &format!("{base}\n"),
            400.0,
            &[],
        );
        check(
            &mut renderer,
            "two final line feeds",
            &format!("{base}\n\n"),
            400.0,
            &[],
        );
        check(
            &mut renderer,
            "a first blank line",
            &format!("\n{base}"),
            400.0,
            &[],
        );

        // A long line that wraps, between others.
        let long = "words that go on and on and wrap more than once in a narrow box ".repeat(6);
        let mut wrapped = lines.clone();
        wrapped[12] = long;
        let wrapped = wrapped.join("\n");
        check(&mut renderer, "wrapped", &wrapped, 120.0, &[(2..400, red)]);

        // What is not plain left-to-right text is one layout of the whole.
        for (name, odd) in [
            (
                "right to left",
                format!("{base}\n\u{5E9}\u{5DC}\u{5D5}\u{5DD}"),
            ),
            (
                "carriage return",
                base.replace("\n\n", "\n").replacen('\n', "\r\n", 1),
            ),
        ] {
            let held = renderer.field_layout_for(
                &odd,
                "Roboto",
                400.0,
                14.0,
                settings,
                400.0,
                &[],
                &[],
                Brushes::Exactly(&[]),
                Want::Chunks,
            );
            assert!(held.is_whole(), "{name}: one layout");
        }
        let few = renderer.field_layout_for(
            "a\nb\nc",
            "Roboto",
            400.0,
            14.0,
            settings,
            400.0,
            &[],
            &[],
            Brushes::Exactly(&[]),
            Want::Chunks,
        );
        assert!(few.is_whole(), "a short text is one layout");
        // A caller that asks `parley` itself is given one layout of a long text, too.
        let whole = renderer.field_layout(
            &base,
            "Roboto",
            400.0,
            14.0,
            settings,
            400.0,
            &[],
            &[],
            Brushes::Exactly(&colors),
        );
        assert!(whole.is_whole(), "asked for whole");
    }

    /// A row's hash shows what a range changes without moving a glyph: an underline or a
    /// strikethrough (drawn from the run, not as glyphs), and its color; and only that row's.
    #[test]
    fn a_rows_hash_shows_a_decoration_that_moves_no_glyph() {
        let _guard = registry_lock();
        let mut renderer = TextRenderer::new();
        let font_settings = FontSettings::default();
        let settings = (0.0_f32, None, &font_settings);
        let lines: Vec<String> = (0..20).map(|i| format!("line number {i} here")).collect();
        let base = lines.join("\n");
        let at: usize = lines[..7].iter().map(|l| l.len() + 1).sum();
        let sigs = |renderer: &mut TextRenderer, spans: &[TextSpan]| -> Vec<u64> {
            let held = renderer.field_layout_for(
                &base,
                "Roboto",
                400.0,
                14.0,
                settings,
                400.0,
                spans,
                &[],
                Brushes::Exactly(&[]),
                Want::Chunks,
            );
            assert!(!held.is_whole());
            let state = TextFieldState::new("", "Roboto", 400.0, 14.0);
            let at = TextPlacement {
                x: 0.0,
                y: 0.0,
                max_width: 400.0,
                color: Color::TRANSPARENT,
                box_height: None,
            };
            row_sigs(held.shown(), &state, at)
                .into_iter()
                .map(|row| row.hash)
                .collect()
        };
        let span = |f: &dyn Fn(&mut TextSpan)| {
            let mut span = TextSpan {
                start: at + 5,
                end: at + 11,
                ..TextSpan::default()
            };
            f(&mut span);
            [span]
        };
        let plain = sigs(&mut renderer, &[]);
        let variants: Vec<(&str, [TextSpan; 1])> = vec![
            ("underline", span(&|s| s.underline = true)),
            ("strikethrough", span(&|s| s.strikethrough = true)),
            (
                "underline in a color",
                span(&|s| {
                    s.underline = true;
                    s.underline_color = Some(Color::from_rgba8(200, 0, 0, 255));
                }),
            ),
        ];
        let mut seen = vec![plain.clone()];
        for (name, spans) in &variants {
            let got = sigs(&mut renderer, spans);
            assert_eq!(got.len(), plain.len(), "{name}");
            let changed: Vec<usize> = (0..got.len()).filter(|&i| got[i] != plain[i]).collect();
            assert_eq!(changed, vec![7], "{name}: only the styled row differs");
            assert!(!seen.contains(&got), "{name}: each is told from the others");
            seen.push(got);
        }
    }

    /// R5c: a long plain text with styled ranges (`style_spans`) held as chunks is, glyph for glyph
    /// and row for row, the layout shaping it whole with them gives: a color, a weight, a size, a
    /// family, a link, an italic, a range across a line feed, one over a whole line or the whole
    /// text, several over one another; and an edit shapes only its own line, also before and
    /// after a range (whose offsets move with the text).
    #[test]
    fn a_chunked_layout_with_styled_ranges_is_the_layout_a_whole_shaping_makes() {
        let _guard = registry_lock();
        let mut renderer = TextRenderer::new();
        let font_settings = FontSettings::default();
        let settings = (0.0_f32, None, &font_settings);
        let check =
            |renderer: &mut TextRenderer, name: &str, content: &str, spans: &[TextSpan]| -> u64 {
                let before = renderer.chunk_shapes;
                let held = renderer.field_layout_for(
                    content,
                    "Roboto",
                    400.0,
                    14.0,
                    settings,
                    400.0,
                    spans,
                    &[],
                    Brushes::Exactly(&[]),
                    Want::Chunks,
                );
                let shaped = renderer.chunk_shapes - before;
                assert!(!held.is_whole(), "{name}: chunks");
                let direct = renderer.build_field_layout(
                    content,
                    "Roboto",
                    400.0,
                    14.0,
                    settings,
                    400.0,
                    spans,
                    &[],
                    &[],
                );
                assert_eq!(
                    glyph_trace(held.shown()),
                    glyph_trace(Laid::One(&direct)),
                    "{name}: glyphs and colors"
                );
                assert_eq!(held.len(), direct.len(), "{name}: rows");
                assert!(
                    (held.height() - direct.height()).abs() < 0.01,
                    "{name}: height"
                );
                assert_eq!(held.width(), direct.width(), "{name}: width");
                let tops: Vec<(f32, f32)> =
                    held.shown().rows().map(|r| (r.top(), r.bottom())).collect();
                let wanted: Vec<(f32, f32)> = direct
                    .lines()
                    .map(|l| (l.metrics().block_min_coord, l.metrics().block_max_coord))
                    .collect();
                assert_eq!(tops, wanted, "{name}: where each row is");
                for (at, _) in content.match_indices('\n') {
                    for offset in [at, at + 1] {
                        let bar = Cursor::from_byte_index(&direct, offset, Affinity::Downstream)
                            .geometry(&direct, 1.5);
                        let got = held.shown().caret(offset, Affinity::Downstream, 1.5);
                        assert!(
                            near_rect(got, Rect::new(bar.x0, bar.y0, bar.x1, bar.y1)),
                            "{name}: caret at {offset}: {got:?}"
                        );
                    }
                }
                shaped
            };
        let lines: Vec<String> = (0..40)
            .map(|i| format!("line number {i} of the sample text"))
            .collect();
        let base = lines.join("\n");
        let start_of = |line: usize| -> usize { lines[..line].iter().map(|l| l.len() + 1).sum() };
        let span = |start: usize, end: usize| TextSpan {
            start,
            end,
            ..TextSpan::default()
        };
        let red = Color::from_rgba8(200, 0, 0, 255);
        let styled = vec![
            TextSpan {
                color: Some(red),
                ..span(start_of(2) + 5, start_of(2) + 11)
            },
            TextSpan {
                weight: Some(700.0),
                ..span(start_of(5), start_of(5) + 20)
            },
            TextSpan {
                font_size: Some(24.0),
                ..span(start_of(8) + 3, start_of(8) + 9)
            },
            TextSpan {
                font_family: Some("Roboto".into()),
                italic: Some(true),
                ..span(start_of(11) + 2, start_of(11) + 15)
            },
            TextSpan {
                link: Some("https://example.org".into()),
                color: Some(red),
                underline: true,
                ..span(start_of(14), start_of(14) + 10)
            },
            // Across a line feed.
            TextSpan {
                weight: Some(600.0),
                strikethrough: true,
                ..span(start_of(20) + 25, start_of(22) + 6)
            },
            // A whole line, with and without its line feed.
            TextSpan {
                font_size: Some(18.0),
                ..span(start_of(30), start_of(31) - 1)
            },
            TextSpan {
                color: Some(red),
                ..span(start_of(33), start_of(34))
            },
            // Over one another, the later winning.
            TextSpan {
                weight: Some(300.0),
                ..span(start_of(36), start_of(36) + 20)
            },
            TextSpan {
                weight: Some(800.0),
                ..span(start_of(36) + 5, start_of(36) + 12)
            },
        ];
        assert_eq!(check(&mut renderer, "plain", &base, &[]), 40);
        let first = check(&mut renderer, "styled", &base, &styled);
        assert!(
            first < 40,
            "only the lines with a range are shaped again: {first}"
        );
        assert_eq!(check(&mut renderer, "styled again", &base, &styled), 0);
        for (at, one) in styled.iter().enumerate() {
            check(
                &mut renderer,
                &format!("range {at} alone"),
                &base,
                std::slice::from_ref(one),
            );
        }
        check(
            &mut renderer,
            "the whole text",
            &base,
            &[span(0, base.len())],
        );
        check(
            &mut renderer,
            "past the end",
            &base,
            &[TextSpan {
                weight: Some(700.0),
                ..span(base.len() - 8, base.len() + 100)
            }],
        );

        // An edit in a line with no range shapes that line; before or after a range, the
        // ranges (whose offsets are moved by the app) cost no more.
        let moved = |from: usize, by: usize| -> Vec<TextSpan> {
            styled
                .iter()
                .map(|s| TextSpan {
                    start: if s.start >= from {
                        s.start + by
                    } else {
                        s.start
                    },
                    end: if s.end >= from { s.end + by } else { s.end },
                    ..s.clone()
                })
                .collect()
        };
        let mut before_ranges = base.clone();
        before_ranges.insert_str(3, "XY");
        assert_eq!(
            check(
                &mut renderer,
                "edit before the ranges",
                &before_ranges,
                &moved(3, 2)
            ),
            1
        );
        let mut after_ranges = base.clone();
        after_ranges.insert(start_of(38) + 4, 'Z');
        assert_eq!(
            check(
                &mut renderer,
                "edit after the ranges",
                &after_ranges,
                &styled
            ),
            1
        );
        let mut inside = base.clone();
        let at = start_of(5) + 8;
        inside.insert(at, 'W');
        let grown: Vec<TextSpan> = styled
            .iter()
            .map(|s| TextSpan {
                start: if s.start >= at { s.start + 1 } else { s.start },
                end: if s.end > at { s.end + 1 } else { s.end },
                ..s.clone()
            })
            .collect();
        assert_eq!(
            check(&mut renderer, "edit inside a range", &inside, &grown),
            1
        );
        let mut split = base.clone();
        split.insert(start_of(20) + 30, '\n');
        check(&mut renderer, "a split inside a range", &split, &styled);

        // A range underlined in a style that is not solid is the whole layout's.
        let dotted = [TextSpan {
            underline: true,
            underline_style: UnderlineStyle::Dotted,
            ..span(5, 20)
        }];
        let held = renderer.field_layout_for(
            &base,
            "Roboto",
            400.0,
            14.0,
            settings,
            400.0,
            &dotted,
            &[],
            Brushes::Exactly(&[]),
            Want::Chunks,
        );
        assert!(held.is_whole(), "a dotted underline is one layout");
    }

    /// Production reads no clock and counts no bytes: with no alloc probe set the phases stay at
    /// zero however much is shaped, while the counts (plain integers) are kept; with a probe set
    /// the phases take time.
    #[test]
    fn the_phases_read_no_clock_unless_an_alloc_probe_is_set() {
        let _guard = registry_lock();
        let font_settings = FontSettings::default();
        let text: String = (0..60)
            .map(|i| format!("line number {i} of the sample text"))
            .collect::<Vec<_>>()
            .join("\n");
        let colors = [(2..6, Color::from_rgba8(0xE0, 0x6C, 0x75, 0xFF))];
        let shape = |renderer: &mut TextRenderer| {
            let held = renderer.field_layout_for(
                &text,
                "Roboto",
                400.0,
                14.0,
                (0.0, None, &font_settings),
                400.0,
                &[],
                &[],
                Brushes::Exactly(&colors),
                Want::Chunks,
            );
            assert!(!held.is_whole());
        };
        let mut plain = TextRenderer::new();
        shape(&mut plain);
        assert_eq!(plain.phase_nanos(), [0; PHASE_SLOTS], "no clock read");
        assert_eq!(plain.phase_bytes(), [0; PHASE_SLOTS], "no bytes read");
        assert!(plain.phase_counts()[1] > 0, "the counts are kept");
        let mut probed = TextRenderer::new();
        probed.set_alloc_probe(|| (0, 0));
        shape(&mut probed);
        let nanos = probed.phase_nanos();
        assert!(nanos[3] > 0 && nanos[12] > 0, "timed: {nanos:?}");
    }

    /// A text shaped as chunks comes out the same however its colors are listed: in text order
    /// (the sort is skipped), or out of it (the sort runs), including a color across lines.
    #[test]
    fn chunks_are_shaped_alike_for_colors_listed_in_text_order_or_out_of_it() {
        let _guard = registry_lock();
        let mut renderer = TextRenderer::new();
        let font_settings = FontSettings::default();
        let text: String = (0..60)
            .map(|i| format!("line number {i} of the sample text"))
            .collect::<Vec<_>>()
            .join("\n");
        let red = Color::from_rgba8(0xE0, 0x6C, 0x75, 0xFF);
        let green = Color::from_rgba8(0x98, 0xC3, 0x79, 0xFF);
        let blue = Color::from_rgba8(0x61, 0xAF, 0xEF, 0xFF);
        let line = |n: usize| {
            text.match_indices('\n')
                .nth(n - 1)
                .map_or(0, |(at, _)| at + 1)
        };
        let ordered = vec![
            (2..6, red),
            (line(3) + 2..line(3) + 9, green),
            // Across two lines.
            (line(10) + 20..line(12) + 4, blue),
            (line(40)..line(40) + 4, red),
        ];
        let mut shuffled = ordered.clone();
        shuffled.swap(0, 3);
        shuffled.swap(1, 2);
        let state = TextFieldState::new("", "Roboto", 400.0, 14.0);
        let at = TextPlacement {
            x: 0.0,
            y: 0.0,
            max_width: 400.0,
            color: Color::TRANSPARENT,
            box_height: None,
        };
        let mut rows_of = |brushes: &[(Range<usize>, Color)]| {
            let held = renderer.field_layout_for(
                &text,
                "Roboto",
                400.0,
                14.0,
                (0.0, None, &font_settings),
                400.0,
                &[],
                &[],
                Brushes::Exactly(brushes),
                Want::Chunks,
            );
            assert!(!held.is_whole());
            row_sigs(held.shown(), &state, at)
        };
        let sorted = rows_of(&ordered);
        assert!(sorted == rows_of(&shuffled), "the same rows");
        let plain = rows_of(&[]);
        assert!(sorted != plain, "the colors do show");
    }

    /// `field_geometry_for` lends the text it shows when nothing changes it (no fold, no
    /// substitution, no composition), and gives the same text and the same offset map as the
    /// copying code did in every other state: the folded text, the text with its whitespace
    /// shown, the placeholder, and the text with a composition spliced in.
    #[test]
    fn the_geometry_of_a_field_lends_the_text_it_shows_when_nothing_changes_it() {
        let _guard = registry_lock();
        let mut renderer = TextRenderer::new();
        let text = "alpha beta\n  gamma delta\nepsilon";
        let at = TextPlacement {
            x: 0.0,
            y: 0.0,
            max_width: 300.0,
            color: Color::TRANSPARENT,
            box_height: Some(200.0),
        };
        let new_state = || {
            let mut state = TextFieldState::new(text, "Roboto", 400.0, 14.0);
            state.multiline = true;
            state.cursor = 8;
            state
        };
        type Change = fn(&mut TextFieldState);
        let cases: [(&str, Change); 6] = [
            ("plain", |_| {}),
            ("folded", |s| {
                s.folded_ranges = std::iter::once(6..10).collect()
            }),
            ("whitespace shown", |s| s.show_whitespace = true),
            ("tab", |s| s.content.set("alpha\tbeta gamma".to_string())),
            ("composing", |s| s.preedit = Some("xyz".to_string())),
            ("placeholder", |s| {
                s.content.set(String::new());
                s.cursor = 0;
                s.placeholder = "type here".to_string();
            }),
        ];
        for (name, change) in cases {
            let mut state = new_state();
            change(&mut state);
            let (_, map, _, display) = renderer.field_geometry_for(&state, at, true, Want::Whole);
            let glyphs = Glyphs::of(&state);
            let content = state.content.to_string();
            let expected_display = match name {
                "folded" => elide_folded_ranges(&content, &state.folded_ranges, marker_of(&state))
                    .into_owned(),
                "whitespace shown" | "tab" => substitute(&content, glyphs),
                "composing" => {
                    let mut combined = content.clone();
                    combined.insert_str(state.cursor, "xyz");
                    combined
                }
                "placeholder" => "type here".to_string(),
                _ => content.clone(),
            };
            assert_eq!(&*display, expected_display, "{name}: the text shown");
            assert_eq!(
                matches!(display, Cow::Borrowed(_)),
                matches!(name, "plain" | "placeholder"),
                "{name}: lent only when nothing changes it"
            );
            // The offsets: through the fold or the substitution as `DisplayMap` makes them, past
            // the cursor by the composition's length, to the start for a placeholder.
            let reference = DisplayMap::new(
                content.len(),
                &state.folded_ranges,
                marker_of(&state),
                Cow::Owned(
                    elide_folded_ranges(&content, &state.folded_ranges, marker_of(&state))
                        .into_owned(),
                ),
                glyphs,
            );
            for offset in 0..=content.len() {
                let want = match name {
                    "composing" if offset > state.cursor => offset + 3,
                    "composing" => offset,
                    "placeholder" => 0,
                    _ => reference.map(offset),
                };
                assert_eq!(map(offset), want, "{name}: offset {offset}");
            }
        }
    }

    /// The rows and the caret's rectangle `field_rows_now` gives do not depend on how it holds
    /// the syntax spans: borrowed as they are when every one lies within the text, or clamped
    /// to it (a copy) when one does not. A span past the end is the same coloring as one that
    /// ends at the end, and an empty span at the end colors nothing.
    #[test]
    fn rows_now_are_the_same_for_syntax_spans_inside_or_past_the_end_of_the_text() {
        let _guard = registry_lock();
        let mut renderer = TextRenderer::new();
        let text: String = (0..30)
            .map(|i| format!("line number {i} of the sample text"))
            .collect::<Vec<_>>()
            .join("\n");
        let end = text.len();
        let red = Color::from_rgba8(0xE0, 0x6C, 0x75, 0xFF);
        let green = Color::from_rgba8(0x98, 0xC3, 0x79, 0xFF);
        let at = TextPlacement {
            x: 0.0,
            y: 0.0,
            max_width: 300.0,
            color: Color::TRANSPARENT,
            box_height: Some(200.0),
        };
        let mut rows_of = |spans: Vec<(Range<usize>, Color)>| {
            let mut state = TextFieldState::new(&text, "Roboto", 400.0, 14.0);
            state.multiline = true;
            state.cursor = 40;
            state.syntax_spans = spans;
            renderer
                .field_rows_now(&state, at)
                .expect("a plain input has rows")
        };
        let inside = vec![(0..4, red), (10..20, green), (end - 8..end, red)];
        let base = rows_of(inside.clone());
        assert!(!base.0.is_empty());
        // Borrowed or copied, the same coloring: an empty span past the end clamps to nothing.
        let mut with_empty = inside.clone();
        with_empty.push((end + 5..end + 9, green));
        assert!(base == rows_of(with_empty), "an empty span past the end");
        // A span that ends past the end is the span that ends at it.
        let mut past = inside.clone();
        past[2] = (end - 8..end + 30, red);
        assert!(base == rows_of(past), "a span ending past the end");
        // And colors that do differ do show in the rows.
        let mut other = inside.clone();
        other[1].1 = red;
        assert!(base != rows_of(other), "a different color");
    }

    /// The row hashes the damage tracker compares, taken from the chunks' kept hashes, show the
    /// same rows changed by an edit as hashes of one layout of the whole text do, and place the
    /// rows alike: an edit in the first, a middle and the last line, a split, a join, blank and
    /// final lines, and a wrapped line.
    #[test]
    fn row_hashes_of_chunks_find_the_rows_an_edit_changed_as_a_whole_layout_does() {
        let _guard = registry_lock();
        let mut renderer = TextRenderer::new();
        let font_settings = FontSettings::default();
        let settings = (0.0_f32, None, &font_settings);
        let mut state = TextFieldState::new("", "Roboto", 400.0, 14.0);
        state.multiline = true;
        let lines: Vec<String> = (0..40)
            .map(|i| format!("line number {i} of the sample text"))
            .collect();
        let base = lines.join("\n");
        let long = "words that go on and on and wrap more than once in a narrow box ".repeat(6);
        let mut wrapped = lines.clone();
        wrapped[12] = long;
        let wrapped = wrapped.join("\n");
        let middle_at: usize = lines[..20].iter().map(|l| l.len() + 1).sum();
        let wrapped_at: usize = lines[..12].iter().map(|l| l.len() + 1).sum();
        let edit = |text: &str, at: usize, insert: &str| {
            let mut out = text.to_string();
            out.insert_str(at, insert);
            out
        };
        let mut joined = base.clone();
        joined.remove(lines[0].len());
        let cases: Vec<(&str, String, String, f32)> = vec![
            ("first line", base.clone(), edit(&base, 3, "X"), 400.0),
            (
                "middle line",
                base.clone(),
                edit(&base, middle_at + 4, "Z"),
                400.0,
            ),
            ("last line", base.clone(), format!("{base}!"), 400.0),
            (
                "split",
                base.clone(),
                edit(&base, middle_at + 8, "\n"),
                400.0,
            ),
            ("join", base.clone(), joined, 400.0),
            (
                "blank line",
                base.clone(),
                edit(&base, middle_at, "\n"),
                400.0,
            ),
            ("final line feed", base.clone(), format!("{base}\n"), 400.0),
            (
                "wrapped",
                wrapped.clone(),
                edit(&wrapped, wrapped_at + 20, "Q"),
                120.0,
            ),
        ];
        let at = field_at(400.0);
        let sigs = |renderer: &mut TextRenderer, text: &str, width: f32| {
            let held = renderer.field_layout_for(
                text,
                "Roboto",
                400.0,
                14.0,
                settings,
                width,
                &[],
                &[],
                Brushes::Exactly(&[]),
                Want::Chunks,
            );
            assert!(!held.is_whole());
            let direct = renderer.build_field_layout(
                text,
                "Roboto",
                400.0,
                14.0,
                settings,
                width,
                &[],
                &[],
                &[],
            );
            (
                row_sigs(held.shown(), &state, at),
                row_sigs(Laid::One(&direct), &state, at),
            )
        };
        let changed = |old: &[RowSig], new: &[RowSig]| -> Vec<usize> {
            (0..old.len().max(new.len()))
                .filter(|&i| old.get(i) != new.get(i))
                .collect()
        };
        for (name, before, after, width) in cases {
            let (old_chunks, old_whole) = sigs(&mut renderer, &before, width);
            let (new_chunks, new_whole) = sigs(&mut renderer, &after, width);
            assert_eq!(old_chunks.len(), old_whole.len(), "{name}: rows before");
            assert_eq!(new_chunks.len(), new_whole.len(), "{name}: rows after");
            for (got, want) in new_chunks.iter().zip(&new_whole) {
                assert_eq!(
                    (got.top, got.bottom),
                    (want.top, want.bottom),
                    "{name}: place"
                );
            }
            let found = changed(&old_chunks, &new_chunks);
            assert!(!found.is_empty(), "{name}: the edit changes rows");
            assert_eq!(
                found,
                changed(&old_whole, &new_whole),
                "{name}: changed rows"
            );
            // Asked again, from the kept hashes: the same.
            assert_eq!(
                sigs(&mut renderer, &after, width).0,
                new_chunks,
                "{name}: kept"
            );
        }
    }

    /// R5b, stage 2: the caret and the extent of a long text, which are asked of chunks, are what
    /// the whole layout gives.
    #[test]
    fn the_caret_and_extent_of_a_chunked_text_are_the_whole_layouts() {
        let _guard = registry_lock();
        let mut renderer = TextRenderer::new();
        let content = (0..60)
            .map(|i| format!("line number {i} of the sample text"))
            .collect::<Vec<_>>()
            .join("\n");
        let mut state = TextFieldState::new(&content, "Roboto", 400.0, 14.0);
        state.multiline = true;
        let at = field_at(300.0);
        let direct = renderer.build_field_layout(
            &content,
            "Roboto",
            400.0,
            14.0,
            (
                state.letter_spacing,
                state.line_height,
                &state.font_settings,
            ),
            field_max_width(&state, at.max_width),
            &[],
            &[],
            &[],
        );
        for cursor in [0, 7, 400, 1000, content.len()] {
            state.cursor = cursor;
            let placed = aligned_field(at, &state, direct.width(), direct.height());
            let bar = Cursor::from_byte_index(&direct, cursor, caret_affinity(&state))
                .geometry(&direct, state.caret_width.max(0.0));
            let got = renderer.field_caret_rect(&state, at);
            assert!(
                near_rect(
                    got,
                    Rect::new(
                        bar.x0 + placed.x,
                        bar.y0 + placed.y,
                        bar.x1 + placed.x,
                        bar.y1 + placed.y
                    )
                ),
                "caret at {cursor}: {got:?}"
            );
        }
        assert!(renderer.chunk_shapes > 0, "it was asked of chunks");
        let viewport = (300.0, 200.0);
        let ((width, height), _) = renderer
            .field_content_extent(&state, viewport)
            .expect("an extent");
        assert!((height - f64::from(direct.height())).abs() < 0.01);
        assert_eq!(
            width,
            if state.wraps() {
                f64::from(viewport.0)
            } else {
                f64::from(direct.full_width()) + f64::from(state.caret_width.max(0.0))
            }
        );
    }

    /// A multiline text of `lines` lines of different lengths (the long ones wrap), with empty
    /// lines among them.
    fn varied_text(lines: usize) -> String {
        (0..lines)
            .map(|i| match i % 7 {
                3 => String::new(),
                5 => format!("a long line number {i} of the sample ").repeat(6),
                _ => format!("line number {i} of the sample text"),
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// R5d: the rectangles a range of a long text highlights, made from the chunks it crosses, are
    /// the ones `parley` gives one layout of the whole text: a range inside a line, over several,
    /// from the start of a line to the start of the next, over everything, both ways round.
    #[test]
    fn the_rects_of_a_range_in_a_chunked_text_are_the_whole_layouts() {
        let _guard = registry_lock();
        for wraps in [false, true] {
            let mut renderer = TextRenderer::new();
            let content = varied_text(60);
            let mut state = TextFieldState::new(&content, "Roboto", 400.0, 14.0);
            state.multiline = true;
            state.wrap = Some(wraps);
            let at = field_at(300.0);
            let direct = renderer.build_field_layout(
                &content,
                "Roboto",
                400.0,
                14.0,
                (
                    state.letter_spacing,
                    state.line_height,
                    &state.font_settings,
                ),
                field_max_width(&state, at.max_width),
                &[],
                &[],
                &[],
            );
            let placed = aligned_field(at, &state, direct.width(), direct.height());
            let starts: Vec<usize> = std::iter::once(0)
                .chain(content.match_indices('\n').map(|(i, _)| i + 1))
                .collect();
            let mut ranges = vec![
                (0, 5),
                (7, 20),
                (20, 7),
                (7, content.len()),
                (0, content.len()),
                (3, 3),
                (content.len() - 4, content.len()),
                (starts[4], starts[5]),
                (starts[3], starts[3] + 1),
                (starts[5] + 40, starts[8] + 2),
                (starts[9] - 1, starts[9] + 1),
            ];
            ranges.extend(starts.windows(2).take(12).map(|w| (w[0], w[1])));
            for (start, end) in ranges {
                let selection = Selection::new(
                    Cursor::from_byte_index(&direct, start, Affinity::Downstream),
                    Cursor::from_byte_index(&direct, end, Affinity::Downstream),
                );
                let want: Vec<Rect> = selection_rects(&direct, &selection)
                    .into_iter()
                    .map(|(_, b)| {
                        Rect::new(
                            b.x0 + placed.x,
                            b.y0 + placed.y,
                            b.x1 + placed.x,
                            b.y1 + placed.y,
                        )
                    })
                    .collect();
                let got = renderer.field_range_rects(&state, at, start, end);
                assert_eq!(
                    got.len(),
                    want.len(),
                    "wrap {wraps}, {start}..{end}: {got:?} against {want:?}"
                );
                for (got, want) in got.iter().zip(&want) {
                    assert!(
                        near_rect(*got, *want),
                        "wrap {wraps}, {start}..{end}: {got:?} against {want:?}"
                    );
                }
            }
            assert!(renderer.chunk_shapes > 0, "it was asked of chunks");
            // A paint keeps the chunks that show in its clip, and each of those is as it is whole.
            let chunked = renderer.field_geometry_chunks(&state, at, true).0;
            let everything = chunked
                .shown()
                .selection_rects(0, content.len(), |_, _| true);
            let (top, bottom) = (200.0, 400.0);
            let clipped = chunked.shown().selection_rects(0, content.len(), |t, b| {
                span_is_visible(t, b, Some((top, bottom)))
            });
            assert!(!clipped.is_empty() && clipped.len() < everything.len());
            for found in &clipped {
                assert!(
                    everything
                        .iter()
                        .any(|all| all.0 == found.0 && all.1 == found.1)
                );
            }
            for (line, rect) in &everything {
                if span_is_visible(rect.y0, rect.y1, Some((top, bottom))) {
                    assert!(
                        clipped.iter().any(|c| c.0 == *line && c.1 == *rect),
                        "row {line} shows in the clip"
                    );
                }
            }
        }
    }

    /// R5d: the accessibility lines of a long text, made chunk by chunk, are the ones its whole
    /// layout gives.
    #[test]
    fn the_access_lines_of_a_chunked_text_are_the_whole_layouts() {
        let _guard = registry_lock();
        for wraps in [false, true] {
            let mut renderer = TextRenderer::new();
            let content = varied_text(50);
            let mut state = TextFieldState::new(&content, "Roboto", 400.0, 14.0);
            state.multiline = true;
            state.wrap = Some(wraps);
            let at = field_at(300.0);
            let direct = renderer.build_field_layout(
                &content,
                "Roboto",
                400.0,
                14.0,
                (
                    state.letter_spacing,
                    state.line_height,
                    &state.font_settings,
                ),
                field_max_width(&state, at.max_width),
                &[],
                &[],
                &[],
            );
            let placed = aligned_field(at, &state, direct.width(), direct.height());
            let want = remap_access_lines(
                shaped_access_lines(&direct, &content, direct.len(), &placed, &[], 0),
                &content,
                &content,
                &|offset| offset,
            );
            let got = renderer
                .field_access_lines(a_node(), &state, at)
                .expect("lines");
            assert!(renderer.chunk_shapes > 0, "it was asked of chunks");
            assert_eq!(got.len(), want.len(), "wrap {wraps}: lines");
            for (got, want) in got.iter().zip(&want) {
                assert_eq!(
                    (got.start, got.end, &got.chars, &got.rtl),
                    (want.start, want.end, &want.chars, &want.rtl),
                    "wrap {wraps}"
                );
                assert!(
                    near_rect(
                        Rect::new(got.x0, got.y0, got.x1, got.y1),
                        Rect::new(want.x0, want.y0, want.x1, want.y1)
                    ),
                    "wrap {wraps}: {got:?} against {want:?}"
                );
            }
        }
    }

    /// R5d: the answers to Home, End and a step up or down, asked of the chunks of a long text,
    /// are those it gives asked of one layout of the whole text.
    #[test]
    fn the_row_answers_of_a_chunked_text_are_the_whole_layouts() {
        let _guard = registry_lock();
        for wraps in [false, true] {
            let mut renderer = TextRenderer::new();
            let content = varied_text(60);
            let mut state = TextFieldState::new(&content, "Roboto", 400.0, 14.0);
            state.multiline = true;
            state.wrap = Some(wraps);
            let viewport = (300.0, 120.0);
            let starts: Vec<usize> = std::iter::once(0)
                .chain(content.match_indices('\n').map(|(i, _)| i + 1))
                .collect();
            let mut cursors = vec![0, 1, 7, content.len() - 1, content.len()];
            cursors.extend(starts.iter().step_by(5).copied());
            cursors.extend(starts.iter().step_by(7).map(|s| s + 3));
            let mut queries = vec![engine_core::RowQuery::Start, engine_core::RowQuery::End];
            for down in [false, true] {
                for page in [false, true] {
                    for goal_x in [None, Some(40.0)] {
                        queries.push(engine_core::RowQuery::Vertical { down, page, goal_x });
                    }
                }
            }
            for cursor in cursors {
                state.cursor = cursor;
                for query in &queries {
                    let chunked = renderer.field_rows_with(&state, viewport, *query, Want::Chunks);
                    let whole = renderer.field_rows_with(&state, viewport, *query, Want::Whole);
                    assert_eq!(chunked, whole, "wrap {wraps}, cursor {cursor}, {query:?}");
                }
            }
            assert!(renderer.chunk_shapes > 0, "it was asked of chunks");
        }
    }

    /// The layout the memo gives a paint is the one the paint's own shaping (`shaped_layout`'s
    /// `build_text_layout`) makes of the same inputs: every glyph in the same place with the same
    /// color, so painting from the memo changes nothing on screen.
    #[test]
    fn the_memoized_layout_is_the_one_painting_shapes() {
        let _guard = registry_lock();
        let mut renderer = TextRenderer::new();
        let content = long_field().content;
        let colors: Vec<(Range<usize>, Color)> = (0..60)
            .map(|i| {
                let color = Color::from_rgba8(30 + i as u8, 200, 90, 255);
                (i * 7..i * 7 + 5, color)
            })
            .collect();
        let spans = vec![TextSpan {
            start: 30,
            end: 60,
            weight: Some(700.0),
            ..TextSpan::default()
        }];
        for width in [150.0, 300.0, f32::MAX] {
            let options = TextOptions {
                spans: spans.clone(),
                ..TextOptions::default()
            };
            let font = FontSpec {
                family: "Roboto",
                weight: 400.0,
                size: 14.0,
                line_height: Some(1.4),
                options: &options,
            };
            let want = build_text_layout(
                &mut renderer.font_cx,
                &mut renderer.layout_cx,
                &content,
                &font,
                width,
                TextAlign::Start,
                &colors,
            );
            let got = renderer.field_layout(
                &content,
                "Roboto",
                400.0,
                14.0,
                (0.0, Some(1.4), &FontSettings::default()),
                width,
                &spans,
                &[],
                Brushes::Exactly(&colors),
            );
            assert_eq!(got.len(), want.len(), "{width}: lines");
            assert_eq!(got.height(), want.height(), "{width}: height");
            assert_eq!(got.full_width(), want.full_width(), "{width}: width");
            let trace = glyph_trace(got.shown());
            assert!(trace.iter().any(|g| g.3 != NO_BRUSH), "{width}: colored");
            assert_eq!(
                trace,
                glyph_trace(Laid::One(&want)),
                "{width}: glyphs and colors"
            );
        }
    }

    /// Text too big for the memo's budget is kept in it apart from that budget, and the node that
    /// paints it keeps the entry too: shaped once, not again every frame.
    #[test]
    fn text_too_big_for_the_memo_is_painted_from_its_nodes_pin() {
        let _guard = registry_lock();
        pollster::block_on(async {
            let frame = frame_renderer_for_test().await;
            let state = long_field();
            let id = a_node();
            let mut renderer = TextRenderer::new();
            renderer.field_layout_cap = 1000;
            for _ in 0..3 {
                paint_field(&mut renderer, &frame, &state, id);
            }
            let c = renderer.counters();
            assert_eq!((c.paint_shapes, c.field_builds), (0, 1));
            assert_eq!(renderer.field_layouts().len(), 1, "kept in the memo");
        });
    }

    /// More inputs on screen than the memo holds, each painted every frame in the same order (the
    /// worst case for a least-recently-used cache): after the first frame nothing is shaped, since
    /// each node paints from the entry it pinned and not from the memo.
    #[test]
    fn more_inputs_than_the_memo_holds_are_shaped_once_not_every_frame() {
        let _guard = registry_lock();
        pollster::block_on(async {
            let frame = frame_renderer_for_test().await;
            // One tree: nodes of separate trees can share an id.
            let mut tree = Tree::new();
            let inputs: Vec<(NodeId, TextFieldState)> = (0..=FIELD_LAYOUT_MEMO)
                .map(|i| {
                    let text = format!("input {i} with a little text");
                    let state = TextFieldState::new(text, "Roboto", 400.0, 14.0);
                    let id = tree.insert(
                        NodeKind::TextField(Box::new(long_field())),
                        Style::default(),
                        PaintProperties::new(Color::from_rgba8(0, 0, 0, 0), 0.0, 1.0),
                    );
                    (id, state)
                })
                .collect();
            let mut renderer = TextRenderer::new();
            for frame_number in 0..3 {
                for (id, state) in &inputs {
                    paint_field(&mut renderer, &frame, state, *id);
                }
                let c = renderer.counters();
                assert_eq!(
                    c.field_builds,
                    inputs.len() as u64,
                    "frame {frame_number}: shaped once each, on the first"
                );
                assert_eq!(c.paint_shapes, 0);
            }
            assert_eq!(renderer.field_layouts().len(), FIELD_LAYOUT_MEMO);
        });
    }

    /// A frame that changes only a syntax color paints the new color: the pinned entry is not the
    /// layout for the new colors, so another is made (the geometry would have taken either).
    #[test]
    fn a_frame_that_changes_only_a_syntax_color_paints_the_new_color() {
        let _guard = registry_lock();
        pollster::block_on(async {
            let frame = frame_renderer_for_test().await;
            let mut state = long_field();
            colored(&mut state);
            let id = a_node();
            let mut renderer = TextRenderer::new();
            paint_field(&mut renderer, &frame, &state, id);
            paint_field(&mut renderer, &frame, &state, id);
            assert_eq!(renderer.counters().field_builds, 1);
            let new_color = Color::from_rgba8(1, 2, 3, 255);
            state.syntax_spans[0].1 = new_color;
            paint_field(&mut renderer, &frame, &state, id);
            assert_eq!(
                renderer.counters().field_builds,
                2,
                "the colors are in the key"
            );
            let trace = glyph_trace(renderer.field_pins[&id].layout.shown());
            assert!(trace.iter().any(|g| g.3 == [1, 2, 3, 255]), "the new color");
            paint_field(&mut renderer, &frame, &state, id);
            assert_eq!(
                renderer.counters().field_builds,
                2,
                "and then the pin answers"
            );
            // The geometry takes either layout without shaping.
            renderer.field_caret_rect(&state, field_at(300.0));
            assert_eq!(renderer.counters().field_builds, 2);
        });
    }

    /// What a node pinned is, glyph by glyph and color by color, what the paint's own shaping
    /// (`build_text_layout`) makes of the same text, style, width and colors.
    fn assert_pinned_layout_is_what_painting_shapes(
        renderer: &mut TextRenderer,
        id: NodeId,
        name: &str,
    ) {
        let entry = Arc::clone(&renderer.field_pins[&id]);
        let options = TextOptions {
            letter_spacing: entry.letter_spacing,
            font_settings: entry.font_settings.clone(),
            spans: entry.spans.clone(),
            ..TextOptions::default()
        };
        let font = FontSpec {
            family: &entry.font_family,
            weight: entry.font_weight,
            size: entry.font_size,
            line_height: entry.line_height,
            options: &options,
        };
        let want = build_text_layout(
            &mut renderer.font_cx,
            &mut renderer.layout_cx,
            &entry.content,
            &font,
            entry.max_width,
            TextAlign::Start,
            &entry.brushes,
        );
        assert_eq!(entry.layout.len(), want.len(), "{name}: lines");
        assert_eq!(entry.layout.height(), want.height(), "{name}: height");
        assert_eq!(
            entry.layout.full_width(),
            want.full_width(),
            "{name}: width"
        );
        assert_eq!(
            glyph_trace(entry.layout.shown()),
            glyph_trace(Laid::One(&want)),
            "{name}: glyphs and colors"
        );
    }

    /// The layouts the paint takes from the memo equal its own shaping for the cases that change
    /// what is shaped: the placeholder, obscured text, no wrapping, a composition with colors,
    /// folds and shown whitespace.
    #[allow(clippy::single_range_in_vec_init)]
    #[test]
    fn painted_layouts_equal_the_paints_own_shaping_in_each_display_mode() {
        let _guard = registry_lock();
        type Setup = Box<dyn Fn(&mut TextFieldState)>;
        let modes: Vec<(&str, Setup)> = vec![
            ("plain", Box::new(|_| {})),
            (
                "placeholder",
                Box::new(|s| {
                    s.content.clear();
                    s.cursor = 0;
                    s.placeholder = "Search the whole documentation".into();
                }),
            ),
            (
                "obscured",
                Box::new(|s| {
                    s.content = "a secret password".into();
                    s.cursor = 3;
                    s.obscured = true;
                }),
            ),
            (
                "no wrapping",
                Box::new(|s| {
                    colored(s);
                    s.wrap = Some(false);
                }),
            ),
            (
                "composition with colors",
                Box::new(|s| {
                    colored(s);
                    s.cursor = 5;
                    s.preedit = Some("ab".into());
                }),
            ),
            (
                "folded, whitespace shown, colors",
                Box::new(|s| {
                    colored(s);
                    s.folded_ranges = vec![10..400];
                    s.show_whitespace = true;
                }),
            ),
        ];
        pollster::block_on(async {
            let frame = frame_renderer_for_test().await;
            for (name, setup) in modes {
                let mut state = long_field();
                setup(&mut state);
                let id = a_node();
                let mut renderer = TextRenderer::new();
                paint_field(&mut renderer, &frame, &state, id);
                assert_pinned_layout_is_what_painting_shapes(&mut renderer, id, name);
            }
        });
    }

    /// Renderers that share a memo but not a font generation (one has not synced a registration
    /// yet) never take each other's layouts, and syncing drops only the older generation's.
    #[test]
    fn renderers_at_different_font_generations_do_not_share_layouts() {
        let _guard = registry_lock();
        let memo = SharedFieldMemo::new();
        let state = long_field();
        let mut a = TextRenderer::new();
        a.share_field_memo(&memo);
        let mut b = TextRenderer::new();
        b.share_field_memo(&memo);
        let current = a.font_generation;
        // As if a font had been registered since b last synced.
        b.font_generation = current.wrapping_sub(1);
        a.field_caret_rect(&state, field_at(300.0));
        b.field_caret_rect(&state, field_at(300.0));
        assert_eq!(a.counters().field_builds, 1);
        assert_eq!(b.counters().field_builds, 1, "b did not take a's layout");
        assert_eq!(a.field_layouts().len(), 2);
        assert!(b.sync_registered_fonts());
        assert!(
            a.field_layouts().iter().all(|e| e.generation == current),
            "the older generation's entry is gone, a's stays"
        );
        assert_eq!(a.field_layouts().len(), 1);
        b.field_caret_rect(&state, field_at(300.0));
        assert_eq!(b.counters().field_builds, 1, "synced, b takes a's");
    }

    /// The memo's bounds are the memo's, whichever renderer fills it: one renderer's insertions
    /// push another's entries out.
    #[test]
    fn renderers_sharing_a_memo_evict_each_others_layouts() {
        let _guard = registry_lock();
        let memo = SharedFieldMemo::new();
        let mut a = TextRenderer::new();
        a.share_field_memo(&memo);
        let mut b = TextRenderer::new();
        b.share_field_memo(&memo);
        let text = |n: usize| "abcdefgh ".repeat(n);
        let one = field_layout_bytes(text(100).len(), 0);
        a.field_layout_cap = one * 2 + one / 2;
        let shape = |renderer: &mut TextRenderer, content: &str| {
            renderer.field_layout(
                content,
                "Roboto",
                400.0,
                14.0,
                (0.0, None, &FontSettings::default()),
                200.0,
                &[],
                &[],
                Brushes::Any(&Vec::new),
            )
        };
        let (x, y, z) = (text(100), text(100) + "y", text(100) + "z");
        shape(&mut b, &x);
        shape(&mut a, &y);
        shape(&mut a, &z);
        assert_eq!(a.field_layouts().len(), 2, "a's cap pushed b's entry out");
        shape(&mut b, &x);
        assert_eq!(b.field_shapes, 2, "b shapes its own again");
    }

    /// Renderers given one memo (the extension's per-thread shaper and a window's renderer) shape
    /// a text once between them, also across threads; one with another set of fonts does not take
    /// their layouts.
    #[test]
    fn renderers_sharing_a_memo_shape_a_text_once() {
        fn send_sync<T: Send + Sync>() {}
        send_sync::<SharedFieldMemo>();
        let _guard = registry_lock();
        let memo = SharedFieldMemo::new();
        let state = long_field();
        let mut a = TextRenderer::new();
        a.share_field_memo(&memo);
        let mut b = TextRenderer::new();
        b.share_field_memo(&memo);
        a.field_caret_rect(&state, field_at(300.0));
        assert_eq!(a.counters().field_builds, 1);
        b.field_caret_rect(&state, field_at(300.0));
        b.hit_test_position(&state, field_at(300.0), Point::new(5.0, 5.0));
        assert_eq!(b.counters().field_builds, 0, "b took what a shaped");
        assert!(b.counters().field_memo_hits >= 2);

        // Other bundled faces: another collection, another layout.
        let mut other = TextRenderer::with_bundled_fonts(&[ROBOTO_REGULAR]);
        other.share_field_memo(&memo);
        other.field_caret_rect(&state, field_at(300.0));
        assert_eq!(other.counters().field_builds, 1, "not a's layout");
        a.field_caret_rect(&state, field_at(300.0));
        assert_eq!(a.counters().field_builds, 1, "a's is still there");

        let from_thread = std::thread::spawn({
            let memo = memo.clone();
            move || {
                let mut t = TextRenderer::new();
                t.share_field_memo(&memo);
                t.field_caret_rect(&long_field(), field_at(300.0));
                t.counters().field_builds
            }
        })
        .join()
        .unwrap();
        assert_eq!(from_thread, 0, "another thread took it too");
    }
    /// A text input's layouts take the settings too: on the input and on a styled range.
    #[test]
    fn font_features_change_a_field_layout() {
        let _guard = registry_lock();
        let mut renderer = TextRenderer::new();
        let mut k = Shaped::new();
        k.content = "1111".to_string();
        k.max_width = f32::MAX;
        k.spans.clear();
        let plain = k.shape(&mut renderer).full_width();
        k.font_settings = settings(&[(b"pnum", 1)], &[]);
        let pnum = k.shape(&mut renderer).full_width();
        assert!(pnum < plain, "{pnum} vs {plain}");
        assert_eq!(renderer.field_shapes, 2);
        // A styled range of the input.
        k.font_settings = FontSettings::default();
        k.spans.push(TextSpan {
            start: 0,
            end: 2,
            font_settings: settings(&[(b"pnum", 1)], &[]),
            ..TextSpan::default()
        });
        let half = k.shape(&mut renderer).full_width();
        assert!(pnum < half && half < plain, "{pnum} {half} {plain}");
        assert_eq!(renderer.field_shapes, 3);
    }

    /// `font_settings` with these features and variations.
    fn settings(features: &[(&[u8; 4], u16)], variations: &[(&[u8; 4], f32)]) -> FontSettings {
        let mut s = FontSettings::default();
        s.set_features(features.iter().map(|(t, v)| (**t, *v)).collect());
        s.set_variations(variations.iter().map(|(t, v)| (**t, *v)).collect());
        s
    }

    /// A multiline input holding `content` with an inline node `(offset, width, height)` on each
    /// of the listed U+FFFC.
    fn boxed(content: &str, nodes: &[(usize, f32, f32)]) -> TextFieldState {
        let mut state = TextFieldState::new(content, "Roboto", 400.0, 14.0);
        state.multiline = true;
        state.edit_hooks(|hooks| {
            hooks.inline_nodes = nodes
                .iter()
                .map(|&(offset, width, height)| engine_core::InlineNode {
                    offset,
                    image: engine_core::ImageState::blank().image,
                    width,
                    height,
                    alt: String::new(),
                })
                .collect();
        });
        state
    }

    fn caret_at(
        renderer: &mut TextRenderer,
        state: &mut TextFieldState,
        width: f32,
        offset: usize,
    ) -> Rect {
        state.cursor = offset;
        renderer.field_caret_rect(state, field_at(width))
    }

    /// An inline node is a box of its size with the image's bottom on the baseline, and the caret
    /// stands on either side of it, at the start of a text too.
    #[test]
    fn an_inline_node_takes_a_box_and_the_caret_goes_round_it() {
        let _guard = registry_lock();
        let mut renderer = TextRenderer::new();
        for content in ["ab\u{FFFC}cd", "\u{FFFC}cd", "ab\u{FFFC}"] {
            let offset = content.find('\u{FFFC}').unwrap();
            let mut state = boxed(content, &[(offset, 20.0, 30.0)]);
            let rects = renderer.field_inline_rects(&state, field_at(300.0));
            assert_eq!(rects.len(), 1, "{content:?}");
            let (at, rect) = rects[0];
            assert_eq!(at, offset);
            assert!((rect.width() - 20.0).abs() < 0.01, "{content:?}: {rect:?}");
            assert!((rect.height() - 30.0).abs() < 0.01, "{content:?}: {rect:?}");
            let before = caret_at(&mut renderer, &mut state, 300.0, offset);
            let after = caret_at(&mut renderer, &mut state, 300.0, offset + 3);
            assert!(
                (before.x0 - rect.x0).abs() < 0.01,
                "{content:?}: {before:?}"
            );
            assert!((after.x0 - rect.x1).abs() < 0.01, "{content:?}: {after:?}");
            // The row holds the whole box.
            assert!(
                before.y0 <= rect.y0 + 0.01 && rect.y1 <= before.y1 + 0.01,
                "{content:?}: {before:?} {rect:?}"
            );
            // A click on a half of the box goes to that side.
            let y = rect.center().y;
            let at = field_at(300.0);
            let left = renderer.hit_test_position(&state, at, Point::new(rect.x0 + 2.0, y));
            let right = renderer.hit_test_position(&state, at, Point::new(rect.x1 - 2.0, y));
            assert_eq!((left, right), (offset, offset + 3), "{content:?}");
            // The selection of the box covers it, at the start of a row too.
            let selected = renderer.field_range_rects(&state, at, offset, offset + 3);
            assert!(
                selected
                    .iter()
                    .any(|r| r.x0 <= rect.x0 + 0.01 && r.x1 >= rect.x1 - 0.01),
                "{content:?}: {selected:?}"
            );
        }
    }

    /// In right-to-left text a box stands where its character does in the line as read: the last
    /// of the text at the left, one between the letters between them. One that starts the text
    /// does not: `parley` 0.11 gives a box the direction of the run before it, left to right when
    /// there is none, so it stands at the left, not the right. Pinned here to be seen if that
    /// changes.
    #[test]
    fn a_box_in_right_to_left_text_stands_in_reading_order() {
        let _guard = registry_lock();
        let mut renderer = TextRenderer::new();
        let at = field_at(300.0);
        let place = |renderer: &mut TextRenderer, content: &str| {
            let offset = content.find('\u{FFFC}').unwrap();
            let state = boxed(content, &[(offset, 20.0, 20.0)]);
            let rect = renderer.field_inline_rects(&state, at)[0].1;
            let line = renderer.field_range_rects(&state, at, 0, content.len());
            let left = line.iter().map(|r| r.x0).fold(f64::MAX, f64::min);
            let right = line.iter().map(|r| r.x1).fold(f64::MIN, f64::max);
            (rect, left, right)
        };
        let (rect, left, _) = place(&mut renderer, "\u{5D0}\u{5D1}\u{5D2}\u{FFFC}");
        assert!((rect.x0 - left).abs() < 0.5, "last: {rect:?} {left}");
        let (rect, left, _) = place(&mut renderer, "\u{FFFC}\u{5D0}\u{5D1}\u{5D2}");
        assert!((rect.x0 - left).abs() < 0.5, "first: {rect:?} {left}");
        let (rect, left, right) = place(&mut renderer, "\u{5D0}\u{5D1}\u{FFFC}\u{5D2}\u{5D3}");
        assert!(
            rect.x0 > left + 1.0 && rect.x1 < right - 1.0,
            "between: {rect:?} {left} {right}"
        );
    }

    /// A box that does not fit goes to the next row, and one wider than the line is scaled to it,
    /// keeping its shape.
    #[test]
    fn an_inline_box_wraps_and_is_clamped_to_the_line() {
        let _guard = registry_lock();
        let mut renderer = TextRenderer::new();
        let mut state = boxed("aaaa \u{FFFC}", &[(5, 90.0, 20.0)]);
        state.wrap = Some(true);
        let (_, wide) = renderer.field_inline_rects(&state, field_at(400.0))[0];
        let (_, wrapped) = renderer.field_inline_rects(&state, field_at(100.0))[0];
        assert!(
            wrapped.y0 > wide.y0 && wrapped.x0 < wide.x0,
            "{wide:?} {wrapped:?}"
        );
        let mut clamped = boxed("\u{FFFC}", &[(0, 300.0, 60.0)]);
        clamped.wrap = Some(true);
        let (_, rect) = renderer.field_inline_rects(&clamped, field_at(100.0))[0];
        let max_width = f64::from(field_max_width(&clamped, 100.0));
        assert!((rect.width() - max_width).abs() < 0.01, "{rect:?}");
        assert!((rect.height() - max_width / 5.0).abs() < 0.01, "{rect:?}");
    }

    /// The layout memo keys on the boxes: the same sizes hit it, another size shapes again, and an
    /// edit moves the box with its character.
    #[test]
    fn a_box_size_is_part_of_the_layout_key_and_edits_move_the_box() {
        let _guard = registry_lock();
        let mut renderer = TextRenderer::new();
        let at = field_at(300.0);
        let mut state = boxed("ab\u{FFFC}cd", &[(2, 20.0, 20.0)]);
        let first = renderer.field_inline_rects(&state, at)[0].1;
        let shapes = renderer.field_shapes;
        renderer.field_inline_rects(&state, at);
        assert_eq!(renderer.field_shapes, shapes, "the same boxes hit the memo");
        state.edit_hooks(|hooks| hooks.inline_nodes[0].width = 40.0);
        let wider = renderer.field_inline_rects(&state, at)[0].1;
        assert_eq!(renderer.field_shapes, shapes + 1);
        assert!((wider.width() - 40.0).abs() < 0.01);
        // Typing before the box moves it right; after it, not; deleting it removes it.
        state.splice(0..0, "xx");
        let moved = renderer.field_inline_rects(&state, at);
        assert_eq!(moved[0].0, 4);
        assert!(moved[0].1.x0 > first.x0);
        state.splice(9..9, "yy");
        assert_eq!(renderer.field_inline_rects(&state, at)[0].1, moved[0].1);
        state.splice(4..7, "");
        assert!(renderer.field_inline_rects(&state, at).is_empty());
    }

    /// A long text with inline nodes held as chunks of lines is the layout shaping it whole gives:
    /// glyphs, rows, boxes and carets, wrapped or not, and an edit shapes only its line.
    #[test]
    fn a_chunked_layout_with_inline_boxes_is_the_whole_one() {
        let _guard = registry_lock();
        let mut renderer = TextRenderer::new();
        let font_settings = FontSettings::default();
        let settings = (0.0_f32, None, &font_settings);
        let lines: Vec<String> = (0..24)
            .map(|i| match i % 4 {
                0 => "\u{FFFC} starts the line".to_string(),
                1 => "ends the line with \u{FFFC}".to_string(),
                2 => "two \u{FFFC}\u{FFFC} side by side, and more words to wrap".to_string(),
                _ => format!("plain line {i}"),
            })
            .collect();
        let content = lines.join("\n") + "\n";
        let boxes: Vec<FieldBox> = content
            .match_indices('\u{FFFC}')
            .enumerate()
            .map(|(n, (at, _))| FieldBox {
                at,
                width: 24.0,
                height: 10.0 + (n % 3) as f32 * 20.0,
            })
            .collect();
        // What is shaped: the characters of the boxes as word joiners, which are as long.
        let content = content.replace('\u{FFFC}', "\u{2060}");
        for width in [f32::MAX, 110.0] {
            let held = renderer.field_layout_for(
                &content,
                "Roboto",
                400.0,
                14.0,
                settings,
                width,
                &[],
                &boxes,
                Brushes::Exactly(&[]),
                Want::Chunks,
            );
            assert!(!held.is_whole(), "{width}: chunks");
            let direct = renderer.build_field_layout(
                &content,
                "Roboto",
                400.0,
                14.0,
                settings,
                width,
                &[],
                &boxes,
                &[],
            );
            assert_eq!(
                glyph_trace(held.shown()),
                glyph_trace(Laid::One(&direct)),
                "{width}: glyphs"
            );
            assert_eq!(held.len(), direct.len(), "{width}: rows");
            assert!((held.height() - direct.height()).abs() < 0.01, "{width}");
            assert_eq!(held.width(), direct.width(), "{width}: width");
            let got = held.shown().boxes();
            let want = Laid::One(&direct).boxes();
            assert_eq!(got.len(), boxes.len(), "{width}");
            for (got, want) in got.iter().zip(&want) {
                assert_eq!((got.at, got.row), (want.at, want.row), "{width}");
                assert!(near_rect(got.rect, want.rect), "{width}: {got:?} {want:?}");
            }
            for placed in &want {
                for offset in [placed.at, placed.at + 3] {
                    let a = held.shown().caret(offset, Affinity::Downstream, 1.0);
                    let b = Laid::One(&direct).caret(offset, Affinity::Downstream, 1.0);
                    assert!(near_rect(a, b), "{width}: caret at {offset}: {a:?} {b:?}");
                }
            }
        }
        // A size change shapes the one line it is in.
        let shapes = renderer.chunk_shapes;
        let mut taller = boxes.clone();
        taller[0].height += 5.0;
        renderer.field_layout_for(
            &content,
            "Roboto",
            400.0,
            14.0,
            settings,
            110.0,
            &[],
            &taller,
            Brushes::Exactly(&[]),
            Want::Chunks,
        );
        assert_eq!(renderer.chunk_shapes, shapes + 1);
    }

    /// The row hashes the damage tracker compares include the boxes: a box of another size
    /// changes its row's and leaves a row it did not move alone.
    #[test]
    fn a_row_hash_sees_an_inline_box() {
        let _guard = registry_lock();
        let mut renderer = TextRenderer::new();
        let font_settings = FontSettings::default();
        let mut sigs = |width: f32| {
            let layout = renderer.build_field_layout(
                "one\n\u{2060}",
                "Roboto",
                400.0,
                14.0,
                (0.0, None, &font_settings),
                f32::MAX,
                &[],
                &[FieldBox {
                    at: 4,
                    width,
                    height: 20.0,
                }],
                &[],
            );
            local_sigs(&layout)
        };
        let (narrow, wide) = (sigs(10.0), sigs(12.0));
        assert_eq!(narrow[0], wide[0]);
        assert_ne!(narrow[1], wide[1]);
    }

    /// The row hashes of a layout kept (by chunk, for each place a chunk is at, and for the whole
    /// at a place of the input) are the rows computed fresh: for the edited text of a renderer
    /// that has hashed the text before it (a character, a line feed that moves every row below),
    /// and the same layout asked at another place.
    #[test]
    fn kept_row_hashes_are_the_rows_computed_fresh() {
        let _guard = registry_lock();
        let font_settings = FontSettings::default();
        let settings = (0.0_f32, None, &font_settings);
        let base: String = (0..300)
            .map(|n| format!("let value_{n} = compute({n});\n"))
            .collect();
        let middle = base.find("value_150 ").expect("the line is there");
        let tall = format!("{}\n{}", &base[..middle], &base[middle..]);
        let texts = [
            base.clone(),
            format!("{}x{}", &base[..middle], &base[middle..]),
            tall,
            format!("y{base}"),
        ];
        let at = |y: f64| TextPlacement {
            x: 0.0,
            y,
            max_width: 400.0,
            color: Color::TRANSPARENT,
            box_height: Some(200.0),
        };
        let layout = |renderer: &mut TextRenderer, content: &str| {
            renderer.field_layout_for(
                content,
                "Roboto",
                400.0,
                14.0,
                settings,
                400.0,
                &[],
                &[],
                Brushes::Exactly(&[]),
                Want::Chunks,
            )
        };
        let mut warm = TextRenderer::new();
        for (n, text) in texts.iter().enumerate() {
            let mut state = TextFieldState::new(text, "Roboto", 400.0, 14.0);
            state.multiline = true;
            let held = layout(&mut warm, text);
            assert!(!held.is_whole(), "{n}: chunks");
            // The same text shaped again with nothing kept (the memos set aside, then put back for
            // the next text: the hashes carry the renderer's own font ids, so another renderer
            // would not do).
            let memo = std::mem::take(&mut *warm.field_memo.lock());
            let chunk_memo = std::mem::take(&mut warm.chunk_memo);
            let chunk_count = std::mem::take(&mut warm.chunk_count);
            warm.incremental_chunks = false;
            let fresh = layout(&mut warm, text);
            warm.incremental_chunks = true;
            *warm.field_memo.lock() = memo;
            warm.chunk_memo = chunk_memo;
            warm.chunk_count = chunk_count;
            for y in [0.0, 12.5, 0.0] {
                let wanted = row_sigs(fresh.shown(), &state, at(y));
                assert!(
                    row_sigs(held.shown(), &state, at(y)) == wanted,
                    "{n}: rows at {y}"
                );
                let kept = held.row_sigs_kept(&state, at(y));
                assert!(
                    kept.iter().collect::<Vec<_>>() == wanted,
                    "{n}: the kept rows at {y}"
                );
                // Asked again, at this place or another, the rows are the layout's own, not
                // taken again.
                for other in [y, y + 30.0] {
                    assert!(
                        Arc::ptr_eq(&kept.rows, &held.row_sigs_kept(&state, at(other)).rows),
                        "{n}: asked again at {other}"
                    );
                }
                assert!(
                    held.row_sigs_kept(&state, at(y)) == kept,
                    "{n}: equal at the same place"
                );
                assert!(
                    kept.len() < 2 || held.row_sigs_kept(&state, at(y + 30.0)) != kept,
                    "{n}: not equal at another"
                );
            }
        }
    }

    /// Incremental chunks: a text built from the last build of one it is an edit of is, chunk
    /// for chunk and bit for bit, what the full path gives, for an edit at the start, in the
    /// middle and at the end, over several lines, with styled ranges changed and with colors
    /// changed; and the lines an edit leaves alone are taken, not hashed.
    #[test]
    fn an_incremental_build_is_the_full_build() {
        let _guard = registry_lock();
        let font_settings = FontSettings::default();
        let settings = (0.0_f32, None, &font_settings);
        let base: String = (0..300)
            .map(|n| format!("let value_{n} = compute({n}, \"text {n}\");\n"))
            .collect();
        let at = |needle: &str| base.find(needle).expect("the line is there");
        let shifted = |ranges: &[(Range<usize>, Color)], from: usize, by: isize| {
            ranges
                .iter()
                .map(|(range, color)| {
                    let move_by = |o: usize| {
                        if o >= from {
                            o.wrapping_add_signed(by)
                        } else {
                            o
                        }
                    };
                    (move_by(range.start)..move_by(range.end), *color)
                })
                .collect::<Vec<_>>()
        };
        let red = Color::from_rgba8(200, 0, 0, 255);
        let blue = Color::from_rgba8(0, 0, 200, 255);
        let span = |start: usize, end: usize, color: Color| TextSpan {
            start,
            end,
            color: Some(color),
            ..TextSpan::default()
        };
        let colors: Vec<(Range<usize>, Color)> = (0..300)
            .step_by(7)
            .map(|n| {
                let start = at(&format!("value_{n} "));
                (start..start + 5, red)
            })
            .collect();
        let spans: Vec<TextSpan> = (0..300)
            .step_by(11)
            .map(|n| {
                let start = at(&format!("compute({n},"));
                span(start, start + 7, blue)
            })
            .collect();

        let middle = at("value_150 ");
        let end = base.len();
        type Case = (
            &'static str,
            String,
            Vec<(Range<usize>, Color)>,
            Vec<TextSpan>,
        );
        let mut cases: Vec<Case> = Vec::new();
        let edit = |text: &str, from: usize, to: usize, with: &str| {
            format!("{}{}{}", &text[..from], with, &text[to..])
        };
        let moved_spans = |from: usize, by: isize| -> Vec<TextSpan> {
            spans
                .iter()
                .map(|s| {
                    let move_by = |o: usize| {
                        if o >= from {
                            o.wrapping_add_signed(by)
                        } else {
                            o
                        }
                    };
                    span(move_by(s.start), move_by(s.end), blue)
                })
                .collect()
        };
        cases.push((
            "start",
            edit(&base, 0, 0, "x"),
            shifted(&colors, 0, 1),
            moved_spans(0, 1),
        ));
        cases.push((
            "middle",
            edit(&base, middle, middle, "x"),
            shifted(&colors, middle, 1),
            moved_spans(middle, 1),
        ));
        cases.push((
            "end",
            edit(&base, end, end, "tail"),
            colors.clone(),
            spans.clone(),
        ));
        cases.push((
            "a line feed in the middle",
            edit(&base, middle, middle, "\n"),
            shifted(&colors, middle, 1),
            moved_spans(middle, 1),
        ));
        let (low, high) = (at("value_100 "), at("value_200 "));
        cases.push((
            "lines deleted",
            edit(&base, low, high, ""),
            shifted(
                &colors
                    .iter()
                    .filter(|(r, _)| r.end <= low || r.start >= high)
                    .cloned()
                    .collect::<Vec<_>>(),
                high,
                -((high - low) as isize),
            ),
            Vec::new(),
        ));
        cases.push((
            "two edits",
            edit(&edit(&base, middle, middle, "yy"), 0, 0, "z"),
            Vec::new(),
            Vec::new(),
        ));
        // An edit inside a colored range: the range grows with it.
        let inside = at("value_150 ") + 2;
        let grown: Vec<(Range<usize>, Color)> = colors
            .iter()
            .map(|(range, color)| {
                let start = if range.start >= inside {
                    range.start + 1
                } else {
                    range.start
                };
                let end = if range.end > inside {
                    range.end + 1
                } else {
                    range.end
                };
                (start..end, *color)
            })
            .collect();
        cases.push((
            "inside a color",
            edit(&base, inside, inside, "x"),
            grown,
            moved_spans(inside, 1),
        ));
        let mut recolored = colors.clone();
        recolored[10].1 = blue;
        cases.push(("a color", base.clone(), recolored, spans.clone()));
        let mut restyled = spans.clone();
        restyled[10].color = Some(red);
        cases.push(("a span", base.clone(), colors.clone(), restyled));
        let mut longer = spans.clone();
        longer[10].end += 2;
        cases.push(("a span's end", base.clone(), colors.clone(), longer));

        for (name, text, text_colors, text_spans) in cases {
            let mut results = Vec::new();
            for incremental in [true, false] {
                let mut renderer = TextRenderer::new();
                renderer.incremental_chunks = incremental;
                let build = |renderer: &mut TextRenderer,
                             content: &str,
                             colors: &[(Range<usize>, Color)],
                             spans: &[TextSpan]| {
                    renderer.field_layout_for(
                        content,
                        "Roboto",
                        400.0,
                        14.0,
                        settings,
                        400.0,
                        spans,
                        &[],
                        Brushes::Exactly(colors),
                        Want::Chunks,
                    )
                };
                let first = build(&mut renderer, &base, &colors, &spans);
                assert!(!first.is_whole(), "{name}: chunks");
                let (reuses, cuts) = (renderer.chunk_reuses, renderer.phase_counts()[1]);
                let second = build(&mut renderer, &text, &text_colors, &text_spans);
                results.push((
                    second,
                    renderer.chunk_reuses - reuses,
                    renderer.phase_counts()[1] - cuts,
                ));
            }
            let (got, reused, cut) = &results[0];
            let (wanted, never, full_cut) = &results[1];
            let (got_inputs, wanted_inputs) = (
                got.0.inputs.as_ref().expect("chunked"),
                wanted.0.inputs.as_ref().expect("chunked"),
            );
            let pieces = |inputs: &ChunkInputs| {
                inputs
                    .relative
                    .iter()
                    .map(|(k, range, color)| (*k, range.clone(), brush_of(*color)))
                    .collect::<Vec<_>>()
            };
            assert_eq!(
                pieces(got_inputs),
                pieces(wanted_inputs),
                "{name}: color pieces"
            );
            assert_eq!(
                got_inputs.brush_at, wanted_inputs.brush_at,
                "{name}: colors by chunk"
            );
            assert_eq!(
                got_inputs.span_at, wanted_inputs.span_at,
                "{name}: spans by chunk"
            );
            assert_eq!(
                got_inputs.brush_ends, wanted_inputs.brush_ends,
                "{name}: pieces by color"
            );
            assert_eq!(
                got_inputs.clamped, wanted_inputs.clamped,
                "{name}: clamped spans"
            );
            assert_eq!(
                got_inputs.span_refs, wanted_inputs.span_refs,
                "{name}: span refs"
            );
            let heights = |layout: &FieldLayout| {
                layout
                    .0
                    .chunks
                    .iter()
                    .map(|c| c.height.to_bits())
                    .collect::<Vec<_>>()
            };
            assert_eq!(heights(got), heights(wanted), "{name}: heights");
            if name == "middle" || name == "end" || name == "start" {
                assert!(
                    cut * 2 < *full_cut,
                    "{name}: colors cut again: {cut} of {full_cut}"
                );
            }
            assert_eq!(*never, 0, "{name}: the full path takes none");
            let shape = |layout: &FieldLayout| {
                layout
                    .0
                    .chunks
                    .iter()
                    .map(|c| (c.start, c.y.to_bits(), c.row0, c.rows, c.layout.len()))
                    .collect::<Vec<_>>()
            };
            assert_eq!(shape(got), shape(wanted), "{name}: chunks");
            assert_eq!(
                got.0.width.to_bits(),
                wanted.0.width.to_bits(),
                "{name}: width"
            );
            assert_eq!(
                got.0.full_width.to_bits(),
                wanted.0.full_width.to_bits(),
                "{name}: full width"
            );
            assert_eq!(
                got.0.height.to_bits(),
                wanted.0.height.to_bits(),
                "{name}: height"
            );
            assert_eq!(got.0.rows, wanted.0.rows, "{name}: rows");
            assert_eq!(
                glyph_trace(got.shown()),
                glyph_trace(wanted.shown()),
                "{name}: glyphs and colors"
            );
            let rows_of = |layout: &FieldLayout| {
                layout
                    .0
                    .chunks
                    .iter()
                    .map(|c| c.layout.lines().count())
                    .collect::<Vec<_>>()
            };
            assert_eq!(rows_of(got), rows_of(wanted), "{name}: rows of each chunk");
            assert!(*reused > 0, "{name}: the lines left alone are taken");
            if name == "middle" || name == "end" {
                assert!(
                    *reused >= 250,
                    "{name}: only the edited line is not taken ({reused})"
                );
            }
        }
    }
}

/// `TextRenderer::measure` and its memo (`MeasureCache`): a memoized answer is the one a fresh
/// measurement gives, for every input that decides it, and a repeated layout pass shapes nothing.
/// CPU only: no GPU, no window.
#[cfg(test)]
mod measure_tests {
    use super::*;
    use crate::measure_cache::MeasureCache;
    use engine_core::{FitContent, PaintProperties};
    use std::sync::Mutex;
    use taffy::prelude::{AvailableSpace, FlexWrap, Size, Style, length};

    /// A deterministic generator: the same cases on every run.
    struct Lcg(u64);

    impl Lcg {
        fn below(&mut self, n: usize) -> usize {
            self.0 = self
                .0
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            ((self.0 >> 33) % n as u64) as usize
        }

        fn pick<'a, T>(&mut self, of: &'a [T]) -> &'a T {
            &of[self.below(of.len())]
        }
    }

    /// Registering a font moves the process-wide generation every memo is keyed by, and tests that
    /// do hold this lock.
    fn registry_lock() -> std::sync::MutexGuard<'static, ()> {
        crate::fonts::REGISTRY_TEST_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// The inputs of a `measure` call, owned.
    #[derive(Clone)]
    struct Case {
        content: String,
        family: &'static str,
        weight: f32,
        size: f32,
        line_height: Option<f32>,
        options: TextOptions,
    }

    impl Case {
        fn new(content: &str) -> Self {
            Self {
                content: content.to_string(),
                family: "Roboto",
                weight: 400.0,
                size: 14.0,
                line_height: None,
                options: TextOptions::default(),
            }
        }

        fn font(&self) -> FontSpec<'_> {
            FontSpec {
                family: self.family,
                weight: self.weight,
                size: self.size,
                line_height: self.line_height,
                options: &self.options,
            }
        }

        /// Through the memo.
        fn measure(&self, renderer: &mut TextRenderer, width: Option<f32>) -> (f32, f32) {
            renderer.measure(&self.content, &self.font(), width)
        }

        /// What a measurement was before the memo: shaped and broken from nothing.
        fn uncached(&self, renderer: &mut TextRenderer, width: Option<f32>) -> (f32, f32) {
            renderer
                .shape_measure(&self.content, &self.font(), width.unwrap_or(f32::MAX))
                .size
        }

        /// The width from which the size does not change, when the text has one.
        fn fits_from(&self, renderer: &mut TextRenderer) -> Option<f32> {
            renderer
                .shape_measure(&self.content, &self.font(), f32::MAX)
                .fits_from
        }
    }

    /// Text of every kind that decides a break: words, runs of spaces, trailing space, newlines,
    /// tabs, no-break spaces, one word wider than any line, right-to-left words, characters the
    /// font lacks, ligatures and combining marks.
    const PIECES: [&str; 22] = [
        "a",
        "hello",
        "wor ld",
        "Tesserae",
        "quick",
        "brown fox",
        "Supercalifragilisticexpialidocious",
        "https://example.com/a/very/long/path?with=query&and=more",
        "مرحبا",
        "مرحبا بالعالم",
        "日本語のテキスト",
        "שלום",
        "naïve",
        "e\u{301}e\u{301}",
        "fi ffi fl",
        "—",
        "a\u{a0}b",
        "😀",
        "x-y-z",
        "12,345.67",
        "(parens) [brackets]",
        "tab\tbed",
    ];
    const SEPARATORS: [&str; 8] = [" ", " ", " ", "  ", "\n", "\r\n", "\t", "\u{a0}"];

    fn random_text(rng: &mut Lcg) -> String {
        let mut text = String::new();
        for i in 0..rng.below(9) {
            // `let` first: inferring the element type from `push_str`'s argument alone picks the
            // unsized `str` on some compilers (the MSRV one).
            if i > 0 || rng.below(12) == 0 {
                let separator = rng.pick(&SEPARATORS);
                text.push_str(separator);
            }
            let piece = rng.pick(&PIECES);
            text.push_str(piece);
        }
        if rng.below(4) == 0 {
            let separator = rng.pick(&SEPARATORS);
            text.push_str(separator);
        }
        text
    }

    fn random_case(rng: &mut Lcg) -> Case {
        let mut case = Case::new(&random_text(rng));
        case.family = *rng.pick(&["Roboto", "Roboto", "Hack Nerd Font Mono", "No Such Family"]);
        case.weight = *rng.pick(&[400.0, 400.0, 500.0, 700.0]);
        case.size = *rng.pick(&[10.0, 12.0, 14.0, 14.5, 20.0, 31.3]);
        case.line_height = *rng.pick(&[None, None, Some(1.0_f32), Some(1.5)]);
        case.options.italic = rng.below(5) == 0;
        // Zero, positive and negative: a negative spacing can give a cluster a negative advance.
        case.options.letter_spacing = *rng.pick(&[0.0, 0.0, 0.0, 0.5, 2.0, -0.4]);
        case.options.wrap = rng.below(10) != 0;
        case.options.max_lines = *rng.pick(&[None, None, Some(1_usize), Some(2), Some(3)]);
        case.options.ellipsis = rng.below(4) == 0;
        for _ in 0..rng.below(3) {
            let len = case.content.len() + 3;
            let start = rng.below(len);
            case.options.spans.push(TextSpan {
                start,
                end: start + rng.below(len),
                weight: *rng.pick(&[None, Some(700.0_f32)]),
                italic: *rng.pick(&[None, Some(true), Some(false)]),
                font_size: *rng.pick(&[None, Some(20.0_f32)]),
                font_family: rng
                    .pick(&[None, Some("Hack Nerd Font Mono".to_string())])
                    .clone(),
                underline: rng.below(2) == 0,
                color: *rng.pick(&[None, Some(Color::from_rgba8(9, 8, 7, 255))]),
                ..Default::default()
            });
        }
        case
    }

    /// The widths a case is asked at: the usual probes, around the widths its text breaks at
    /// (`fits_from` and a float either side of it, a pixel either side), and arbitrary ones.
    fn widths_for(rng: &mut Lcg, fits_from: Option<f32>) -> Vec<Option<f32>> {
        let mut widths = vec![None, Some(0.0), Some(1.0), Some(f32::MAX)];
        if let Some(n) = fits_from {
            let bits = n.to_bits();
            widths.extend([n, n + 1.0, n - 1.0, n - 0.5, n * 2.0 + 10.0].map(Some));
            widths.push(Some(f32::from_bits(bits + 1)));
            if bits > 0 {
                widths.push(Some(f32::from_bits(bits - 1)));
            }
        }
        for _ in 0..4 {
            widths.push(Some(rng.below(4000) as f32 / 10.0));
        }
        widths.retain(|w| w.is_none_or(|w| w >= 0.0));
        widths
    }

    /// The memo is invisible: for random texts, options and widths, in every order, a memoized
    /// answer is bit for bit the uncached one, the first time and again.
    #[test]
    fn the_memo_gives_the_answer_an_uncached_measure_gives() {
        let _guard = registry_lock();
        let mut renderer = TextRenderer::new();
        let mut rng = Lcg(0x5EED);
        let mut asked = 0;
        for _ in 0..110 {
            let case = random_case(&mut rng);
            let fits_from = case.fits_from(&mut renderer);
            let mut widths = widths_for(&mut rng, fits_from);
            // A different order for every case: what is known when a width is asked changes.
            for i in (1..widths.len()).rev() {
                widths.swap(i, rng.below(i + 1));
            }
            for pass in 0..2 {
                for &width in &widths {
                    let got = case.measure(&mut renderer, width);
                    let want = case.uncached(&mut renderer, width);
                    assert_eq!(
                        got, want,
                        "pass {pass}: {:?} at {width:?}, {:?} {} {:?} {:?}",
                        case.content, case.family, case.size, case.line_height, case.options
                    );
                    asked += 1;
                }
            }
        }
        let counters = renderer.counters();
        assert_eq!(counters.measure_calls, asked);
        assert_eq!(
            counters.measure_calls,
            counters.measure_shapes + counters.measure_hits,
            "every call is a shape or a hit"
        );
        // A case is asked at up to 16 widths and an entry keeps 8, so not every repeat hits.
        assert!(
            counters.measure_hits * 3 > counters.measure_calls,
            "many repeats and widths a natural size covers are hits: {counters:?}"
        );
    }

    /// The edge of the natural-size shortcut: at the width a text fits whole, and a float either
    /// side of it, the memo agrees with a fresh measurement, for the texts where a break
    /// decision is closest (a trailing space that may or may not hang, a newline, a word wider
    /// than the line, mixed directions, negative letter spacing).
    #[test]
    fn the_natural_size_is_exact_at_the_width_a_text_fits() {
        let _guard = registry_lock();
        let mut renderer = TextRenderer::new();
        let texts = [
            "",
            " ",
            "   ",
            "foo ",
            "foo  ",
            "foo\n",
            "foo\n\n",
            "foo\nbar baz",
            " leading",
            "a b c d e f g h",
            "Supercalifragilisticexpialidocious",
            "one Supercalifragilisticexpialidocious two",
            "مرحبا بالعالم",
            "hello مرحبا world",
            "a\u{a0}b c",
            "日本語のテキスト",
            "fi ffi fl",
            "e\u{301}e\u{301} x",
            "tab\tsep x",
            "12,345.67 (a) [b]-c",
        ];
        type Tweak = fn(&mut Case);
        let tweaks: [Tweak; 9] = [
            |_| {},
            |c| c.options.max_lines = Some(1),
            |c| c.options.max_lines = Some(2),
            |c| c.line_height = Some(1.5),
            |c| c.options.italic = true,
            |c| c.options.letter_spacing = 1.0,
            |c| c.options.letter_spacing = -0.5,
            |c| c.family = "Hack Nerd Font Mono",
            |c| {
                c.size = 31.3;
                c.options.spans.push(TextSpan {
                    start: 1,
                    end: 4,
                    weight: Some(700.0),
                    ..Default::default()
                });
            },
        ];
        let mut shortcut_taken = 0;
        for text in texts {
            for tweak in tweaks {
                let mut case = Case::new(text);
                tweak(&mut case);
                let Some(n) = case.fits_from(&mut renderer) else {
                    continue;
                };
                let mut around = vec![n, n + 0.001, n + 1.0, n + 100.0, n - 0.001, n - 1.0];
                around.push(f32::from_bits(n.to_bits() + 1));
                if n > 0.0 {
                    around.push(f32::from_bits(n.to_bits() - 1));
                }
                // The widest line known first, as `fit_size` asks (no width).
                let natural = case.measure(&mut renderer, None);
                assert_eq!(natural, case.uncached(&mut renderer, None));
                for width in around.into_iter().filter(|w| *w >= 0.0) {
                    let shapes = renderer.counters().measure_shapes;
                    let got = case.measure(&mut renderer, Some(width));
                    let want = case.uncached(&mut renderer, Some(width));
                    assert_eq!(
                        got, want,
                        "{text:?} at {width:?} (fits from {n:?}): {:?}",
                        case.options
                    );
                    if width >= n {
                        assert_eq!(
                            renderer.counters().measure_shapes,
                            shapes,
                            "{text:?} at {width:?}, at or over {n:?}, is answered from the natural size"
                        );
                        assert_eq!(got, natural, "{text:?} at {width:?}");
                        shortcut_taken += 1;
                    }
                }
            }
        }
        assert!(shortcut_taken > 100, "{shortcut_taken}");
    }

    /// A text that wraps, a text that cuts with an ellipsis, a text that cannot wrap and a text
    /// with a negative advance each have the memo they should: the first is answered at every
    /// width from its natural one, the second only at the widths it was measured at, the third
    /// at any, and the last at the widths it was measured at, as no natural size is proved for it.
    #[test]
    fn which_widths_a_memoized_text_answers() {
        let _guard = registry_lock();
        let mut renderer = TextRenderer::new();
        let shapes = |r: &TextRenderer| r.counters().measure_shapes;

        let wrapping = Case::new("hello wrapping world");
        let natural = wrapping.measure(&mut renderer, None);
        let before = shapes(&renderer);
        for width in [natural.0 + 1.0, 1000.0, 99999.0, f32::MAX] {
            assert_eq!(wrapping.measure(&mut renderer, Some(width)), natural);
        }
        assert_eq!(shapes(&renderer), before, "wide enough: no shaping");
        let narrow = wrapping.measure(&mut renderer, Some(30.0));
        assert_eq!(
            shapes(&renderer),
            before + 1,
            "a narrow width wraps: shaped"
        );
        assert!(
            narrow.1 > natural.1,
            "it wrapped: {narrow:?} vs {natural:?}"
        );
        assert_eq!(wrapping.measure(&mut renderer, Some(30.0)), narrow);
        assert_eq!(shapes(&renderer), before + 1, "and then it is known");

        let mut cutting = Case::new("hello cutting world");
        cutting.options.wrap = false;
        cutting.options.ellipsis = true;
        let wide = cutting.measure(&mut renderer, None);
        let before = shapes(&renderer);
        let cut = cutting.measure(&mut renderer, Some(40.0));
        assert!(cut.0 < wide.0, "{cut:?} vs {wide:?}");
        assert_eq!(
            shapes(&renderer),
            before + 1,
            "an ellipsis depends on the width"
        );
        let wider = cutting.measure(&mut renderer, Some(wide.0 + 3.0));
        assert_eq!(wider, cutting.uncached(&mut renderer, Some(wide.0 + 3.0)));
        assert_eq!(
            shapes(&renderer),
            before + 2,
            "no shortcut with an ellipsis"
        );

        let mut one_line = Case::new("hello one line world");
        one_line.options.wrap = false;
        let line = one_line.measure(&mut renderer, None);
        let before = shapes(&renderer);
        for width in [0.0, 1.0, 40.0, 1000.0] {
            assert_eq!(one_line.measure(&mut renderer, Some(width)), line);
        }
        assert_eq!(shapes(&renderer), before, "no wrap: the width is not used");

        // A letter spacing of -20 px at 14 px gives every cluster a negative advance: a line's
        // advance is no longer the largest sum along it, so no natural size is known.
        let mut squeezed = Case::new("hello squeezed world");
        squeezed.options.letter_spacing = -20.0;
        assert_eq!(squeezed.fits_from(&mut renderer), None);
        let first = squeezed.measure(&mut renderer, None);
        let before = shapes(&renderer);
        let wide = squeezed.measure(&mut renderer, Some(500.0));
        assert_eq!(wide, squeezed.uncached(&mut renderer, Some(500.0)));
        assert_eq!(
            shapes(&renderer),
            before + 1,
            "no natural size: measured at its own width"
        );
        assert_eq!(squeezed.measure(&mut renderer, Some(500.0)), wide);
        assert_eq!(squeezed.measure(&mut renderer, None), first);
        assert_eq!(shapes(&renderer), before + 1);
    }

    /// Each input of the key changes the answer or is measured again, and what cannot change it
    /// (the selection, `selectable`, the vertical alignment and the other paint state) is not in
    /// the key; a span's color is, and a link-only span is measured once.
    #[test]
    fn a_changed_input_is_measured_again_and_paint_state_is_not() {
        let _guard = registry_lock();
        let mut renderer = TextRenderer::new();
        let base = Case::new("The quick brown fox jumps over the lazy dog");
        let reference = base.measure(&mut renderer, Some(120.0));
        let shapes = |r: &TextRenderer| r.counters().measure_shapes;
        assert_eq!(base.measure(&mut renderer, Some(120.0)), reference);
        let mut count = shapes(&renderer);

        type Change = fn(&mut Case);
        let shaping: [(&str, Change); 14] = [
            ("content", |c| c.content.push('!')),
            ("family", |c| c.family = "Hack Nerd Font Mono"),
            ("weight", |c| c.weight = 700.0),
            ("size", |c| c.size = 15.0),
            ("line height", |c| c.line_height = Some(2.0)),
            ("italic", |c| c.options.italic = true),
            ("letter spacing", |c| c.options.letter_spacing = 1.0),
            ("wrap", |c| c.options.wrap = false),
            ("max lines", |c| c.options.max_lines = Some(1)),
            ("ellipsis", |c| c.options.ellipsis = true),
            ("span weight", |c| {
                c.options.spans = vec![TextSpan {
                    start: 0,
                    end: 9,
                    weight: Some(700.0),
                    ..Default::default()
                }]
            }),
            ("span size", |c| {
                c.options.spans = vec![TextSpan {
                    start: 4,
                    end: 9,
                    font_size: Some(30.0),
                    ..Default::default()
                }]
            }),
            ("span color", |c| {
                c.options.spans = vec![TextSpan {
                    start: 4,
                    end: 9,
                    color: Some(Color::from_rgba8(1, 2, 3, 255)),
                    ..Default::default()
                }]
            }),
            ("span range", |c| {
                c.options.spans = vec![TextSpan {
                    start: 4,
                    end: 10,
                    underline: true,
                    ..Default::default()
                }]
            }),
        ];
        for (what, change) in shaping {
            let mut case = base.clone();
            change(&mut case);
            let got = case.measure(&mut renderer, Some(120.0));
            count += 1;
            assert_eq!(shapes(&renderer), count, "{what}: shaped again");
            assert_eq!(got, case.uncached(&mut renderer, Some(120.0)), "{what}");
        }
        // A width the text does not wrap at is not the same width: the wrapped one is not it.
        let narrow = base.measure(&mut renderer, Some(60.0));
        assert_ne!(narrow, reference);
        assert_eq!(shapes(&renderer), count + 1);
        // And the original is still known.
        assert_eq!(base.measure(&mut renderer, Some(120.0)), reference);
        assert_eq!(shapes(&renderer), count + 1);

        let mut painted = base.clone();
        painted.options.selectable = true;
        painted.options.selection = Some((2, 9));
        painted.options.vertical_align = engine_core::VerticalAlign::End;
        painted.options.selection_fill = Some(Color::from_rgba8(1, 2, 3, 255));
        painted.options.selection_foreground = Some(Color::from_rgba8(4, 5, 6, 255));
        painted.options.selection_radius = 3.0;
        assert_eq!(painted.measure(&mut renderer, Some(120.0)), reference);
        assert_eq!(
            shapes(&renderer),
            count + 1,
            "paint state is not in the key"
        );
        let mut linked = base.clone();
        linked.options.spans = vec![TextSpan {
            start: 0,
            end: 3,
            link: Some("https://example.com".to_string()),
            ..Default::default()
        }];
        let first = linked.measure(&mut renderer, Some(120.0));
        assert_eq!(first, reference, "a link adds no styling");
        let after = shapes(&renderer);
        assert_eq!(linked.measure(&mut renderer, Some(120.0)), first);
        assert_eq!(shapes(&renderer), after);
    }

    /// Registering a font changes what the families a text falls back to, and the renderer's own
    /// collection, resolve to: the memo is emptied, and the text is measured with the new font.
    #[test]
    fn registering_a_font_empties_the_memo() {
        let _guard = registry_lock();
        crate::fonts::register_font(HACK_NERD_FONT_MONO.to_vec()).expect("real font");
        let mut renderer = TextRenderer::with_bundled_fonts(&[ROBOTO_REGULAR]);
        // As if built before the registration: Roboto only, and behind the registry.
        renderer.font_generation = u64::MAX;
        renderer.registered_font_count = 0;
        renderer.font_cx.collection = Collection::new(CollectionOptions {
            shared: false,
            system_fonts: false,
        });
        renderer
            .font_cx
            .collection
            .register_fonts(Blob::new(Arc::new(ROBOTO_REGULAR.to_vec())), None);

        let mut case = Case::new("MMMMMMMMMM");
        case.family = MONOSPACE_FONT_FAMILY;
        case.size = 100.0;
        let roboto = case.measure(&mut renderer, None);
        assert_eq!(case.measure(&mut renderer, None), roboto);
        let counters = renderer.counters();
        assert_eq!((counters.measure_shapes, counters.measure_hits), (1, 1));

        assert!(
            renderer.sync_registered_fonts(),
            "a stale renderer picks up the registry"
        );
        let hack = case.measure(&mut renderer, None);
        assert_eq!(
            renderer.counters().measure_shapes,
            2,
            "measured again with the new font"
        );
        assert_ne!(hack, roboto, "Hack is a different width from Roboto");
        assert!(
            (550.0..650.0).contains(&hack.0),
            "ten Hack Ms at 100 px are about 600 wide: {hack:?}"
        );
        assert_eq!(hack, case.uncached(&mut renderer, None));
        assert_eq!(case.measure(&mut renderer, None), hack);
        assert_eq!(renderer.counters().measure_hits, 2);
    }

    /// The memo holds at most what it is given, whatever is measured, and the answers stay right.
    #[test]
    fn the_memo_is_bounded() {
        let _guard = registry_lock();
        let mut renderer = TextRenderer::new();
        renderer.measure_cache = MeasureCache::with_limits(40, 64 << 10);
        let mut rng = Lcg(77);
        for i in 0..300 {
            let case = Case::new(&format!("{} {}", random_text(&mut rng), i));
            let width = Some(20.0 + rng.below(200) as f32);
            assert_eq!(
                case.measure(&mut renderer, width),
                case.uncached(&mut renderer, width)
            );
            assert!(
                renderer.measure_cache.len() <= 40,
                "{}",
                renderer.measure_cache.len()
            );
            assert!(renderer.measure_cache.bytes() <= 64 << 10);
        }
        assert!(renderer.measure_cache.len() >= 20);
    }

    /// The `editor_labels` benchmark's setup (300 fit-content wrapping labels in a wrapping flex
    /// container whose width changes 10 times), counted: the first layout measures every label,
    /// and no later layout shapes any text again.
    #[test]
    fn fit_content_labels_are_not_shaped_again_by_later_layouts() {
        let _guard = registry_lock();
        const LABELS: usize = 300;
        const PASSES: usize = 10;
        let shaper = Arc::new(Mutex::new(TextRenderer::new()));
        let mut tree = Tree::new();
        let measuring = Arc::clone(&shaper);
        tree.set_text_measure(Box::new(move |state, max_width| {
            let font = FontSpec {
                family: &state.font_family,
                weight: state.font_weight,
                size: state.font_size,
                line_height: state.line_height,
                options: &state.options,
            };
            measuring
                .lock()
                .unwrap()
                .measure(&state.content, &font, max_width)
        }));
        let root = tree.insert(
            NodeKind::Container,
            Style {
                display: taffy::Display::Flex,
                flex_wrap: FlexWrap::Wrap,
                gap: Size {
                    width: length(6.0),
                    height: length(6.0),
                },
                ..Default::default()
            },
            PaintProperties::new(Color::from_rgba8(0x1C, 0x1B, 0x1F, 0xFF), 0.0, 1.0),
        );
        let mut rng = Lcg(0x1ABE1);
        for _ in 0..LABELS {
            let mut content = String::new();
            for word in 0..1 + rng.below(4) {
                if word > 0 {
                    content.push(' ');
                }
                for _ in 0..2 + rng.below(7) {
                    content.push((b'a' + rng.below(26) as u8) as char);
                }
            }
            let mut state = TextState {
                content,
                font_family: "Roboto".to_string(),
                font_weight: 400.0,
                font_size: 14.0,
                align: TextAlign::Start,
                line_height: None,
                options: Default::default(),
            };
            state.options.wrap = true;
            let label = tree.insert(
                NodeKind::Text(state),
                Style::default(),
                PaintProperties::new(Color::from_rgba8(0xEE, 0xEE, 0xEE, 0xFF), 0.0, 1.0),
            );
            tree.add_child(root, label);
            tree.set_fit_content(
                label,
                FitContent {
                    width: true,
                    height: true,
                },
            );
        }
        let layout = |tree: &mut Tree, width: f32| {
            tree.compute_layout(
                root,
                Size {
                    width: AvailableSpace::Definite(width),
                    height: AvailableSpace::Definite(700.0),
                },
            );
        };
        layout(&mut tree, 1100.0);
        let setup = shaper.lock().unwrap().counters();
        assert!(setup.measure_shapes >= LABELS as u64, "{setup:?}");
        for pass in 0..PASSES {
            layout(&mut tree, 1100.0 - 40.0 * (pass + 1) as f32);
        }
        let after = shaper.lock().unwrap().counters();
        let calls = after.measure_calls - setup.measure_calls;
        let shapes = after.measure_shapes - setup.measure_shapes;
        let hits = after.measure_hits - setup.measure_hits;
        eprintln!(
            "editor_labels shape: setup {setup:?}; later {PASSES} layouts: {calls} calls, \
             {shapes} shapes, {hits} hits"
        );
        assert_eq!(calls, shapes + hits);
        assert!(calls >= (PASSES * LABELS) as u64, "{calls} calls");
        assert_eq!(
            shapes, 0,
            "every size a later layout asks for was asked for by the first"
        );
    }
    /// The settings reach `parley` as sorted lists of tags and values, and a default
    /// `FontSettings` makes none.
    #[test]
    fn font_settings_become_parley_lists() {
        assert!(parley_features(&FontSettings::default()).is_empty());
        assert!(parley_variations(&FontSettings::default()).is_empty());
        let s = settings(
            &[(b"tnum", 1), (b"liga", 0)],
            &[(b"wght", 650.0), (b"wdth", 90.5)],
        );
        let features = parley_features(&s);
        let tags: Vec<_> = features
            .iter()
            .map(|f| (f.tag.to_bytes(), f.value))
            .collect();
        assert_eq!(tags, vec![(*b"liga", 0), (*b"tnum", 1)]);
        let variations = parley_variations(&s);
        let axes: Vec<_> = variations
            .iter()
            .map(|v| (v.tag.to_bytes(), v.value))
            .collect();
        assert_eq!(axes, vec![(*b"wdth", 90.5), (*b"wght", 650.0)]);
    }
    /// Roboto's figures are tabular by default; `pnum` makes them proportional (a `1` is
    /// narrower), `smcp` sets lowercase in small capitals. The measure follows, and the memo
    /// keeps the settings apart: each is shaped once, then answered from the memo, and every
    /// answer is what an uncached shaping gives.
    #[test]
    fn font_features_change_the_measure_and_the_measure_memo_keeps_them_apart() {
        let _guard = registry_lock();
        let mut renderer = TextRenderer::new();
        let figures = Case::new("1111 1111");
        let mut proportional = Case::new("1111 1111");
        proportional.options.font_settings = settings(&[(b"pnum", 1)], &[]);
        let mut tabular = Case::new("1111 1111");
        tabular.options.font_settings = settings(&[(b"tnum", 1)], &[]);
        let words = Case::new("Hello World");
        let mut small_caps = Case::new("Hello World");
        small_caps.options.font_settings = settings(&[(b"smcp", 1)], &[]);

        let plain = figures.measure(&mut renderer, None);
        let pnum = proportional.measure(&mut renderer, None);
        let tnum = tabular.measure(&mut renderer, None);
        assert!(
            pnum.0 < plain.0,
            "pnum narrows the ones: {pnum:?} vs {plain:?}"
        );
        assert_eq!(tnum, plain, "Roboto's default figures are tabular");
        let plain_words = words.measure(&mut renderer, None);
        let caps = small_caps.measure(&mut renderer, None);
        assert_ne!(caps.0, plain_words.0, "smcp changes the glyphs: {caps:?}");
        assert_eq!(renderer.counters().measure_shapes, 5);
        for case in [&figures, &proportional, &tabular, &words, &small_caps] {
            let again = case.measure(&mut renderer, None);
            assert_eq!(again, case.uncached(&mut renderer, None));
        }
        assert_eq!(renderer.counters().measure_shapes, 5, "all five were hits");
        // The settings' value is part of the key, not just their tags.
        let mut off = Case::new("1111 1111");
        off.options.font_settings = settings(&[(b"pnum", 0)], &[]);
        assert_eq!(off.measure(&mut renderer, None), plain);
        assert_eq!(renderer.counters().measure_shapes, 6);
    }

    /// A range's settings shape just that range, over the node's.
    #[test]
    fn a_spans_font_features_shape_its_range_over_the_nodes() {
        let _guard = registry_lock();
        let mut renderer = TextRenderer::new();
        let plain = Case::new("1111 1111").measure(&mut renderer, None);
        let mut whole = Case::new("1111 1111");
        whole.options.font_settings = settings(&[(b"pnum", 1)], &[]);
        let whole = whole.measure(&mut renderer, None);
        let mut first_half = Case::new("1111 1111");
        first_half.options.spans.push(TextSpan {
            start: 0,
            end: 4,
            font_settings: settings(&[(b"pnum", 1)], &[]),
            ..TextSpan::default()
        });
        let half = first_half.measure(&mut renderer, None);
        assert!(
            whole.0 < half.0 && half.0 < plain.0,
            "{whole:?} {half:?} {plain:?}"
        );
        assert_eq!(half, first_half.uncached(&mut renderer, None));
        // A span replaces the node's list of that kind for its range.
        let mut replaced = Case::new("1111 1111");
        replaced.options.font_settings = settings(&[(b"pnum", 1)], &[]);
        replaced.options.spans.push(TextSpan {
            start: 0,
            end: 4,
            font_settings: settings(&[(b"pnum", 0)], &[]),
            ..TextSpan::default()
        });
        let replaced = replaced.measure(&mut renderer, None);
        assert!(
            (replaced.0 - half.0).abs() < 0.01,
            "pnum on the other half only"
        );
    }

    /// `font_settings` with these features and variations.
    fn settings(features: &[(&[u8; 4], u16)], variations: &[(&[u8; 4], f32)]) -> FontSettings {
        let mut s = FontSettings::default();
        s.set_features(features.iter().map(|(t, v)| (**t, *v)).collect());
        s.set_variations(variations.iter().map(|(t, v)| (**t, *v)).collect());
        s
    }
}

/// Direction PR 2: the arrow keys of a text input go by what is on screen in text with a
/// right-to-left character, through the same `Tree` key path and shaper the window installs, and
/// the accessibility runs carry the shaped direction. CPU only: no GPU, no window.
#[cfg(test)]
mod bidi_caret_tests {
    use super::*;
    use engine_core::{AccessLine, InputEvent, Key, Modifiers, PaintProperties};
    use std::cell::{Cell, RefCell};
    use std::time::Instant;
    use taffy::prelude::{AvailableSpace, Size, Style, length};

    thread_local! {
        static SHAPER: RefCell<TextRenderer> = RefCell::new(TextRenderer::new());
        static ASKED: Cell<usize> = const { Cell::new(0) };
    }

    fn registry_lock() -> std::sync::MutexGuard<'static, ()> {
        crate::fonts::REGISTRY_TEST_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// `abc `, Hebrew שלום (bytes 4..12), ` def`: drawn `abc ` then the Hebrew letters from the
    /// right (ם ו ל ש) then ` def`.
    const MIXED: &str = "abc \u{5E9}\u{5DC}\u{5D5}\u{5DD} def";
    const ARABIC: &str = "abc \u{645}\u{631}\u{62D}\u{628}\u{627} def";

    struct Rig {
        tree: Tree,
        root: NodeId,
        field: NodeId,
    }

    impl Rig {
        fn new(content: &str) -> Self {
            Self::build(content, false, 30.0)
        }

        fn multiline(content: &str) -> Self {
            Self::build(content, true, 100.0)
        }

        fn build(content: &str, multiline: bool, height: f32) -> Self {
            let mut tree = Tree::new();
            let root = tree.insert(
                NodeKind::Container,
                Style::default(),
                PaintProperties::new(Color::from_rgba8(0, 0, 0, 0), 0.0, 1.0),
            );
            let mut state = TextFieldState::new(content, "Roboto", 400.0, 16.0);
            state.cursor = 0;
            state.multiline = multiline;
            let field = tree.insert(
                NodeKind::TextField(Box::new(state)),
                Style {
                    size: Size {
                        width: length(400.0),
                        height: length(height),
                    },
                    ..Default::default()
                },
                PaintProperties::new(Color::from_rgba8(0, 0, 0, 0), 0.0, 1.0),
            );
            tree.add_child(root, field);
            tree.compute_layout(
                root,
                Size {
                    width: AvailableSpace::Definite(400.0),
                    height: AvailableSpace::Definite(height),
                },
            );
            tree.set_field_rows(Box::new(|state, viewport, query| {
                ASKED.with(|n| n.set(n.get() + 1));
                SHAPER.with(|s| s.borrow_mut().rows(state, viewport, query))
            }));
            tree.set_focus_to(field);
            ASKED.with(|n| n.set(0));
            Self { tree, root, field }
        }

        fn state(&self) -> &TextFieldState {
            let NodeKind::TextField(state) = &self.tree.get(self.field).unwrap().kind else {
                unreachable!()
            };
            state
        }

        fn place(&mut self, anchor: Option<usize>, cursor: usize) {
            let NodeKind::TextField(state) = &mut self.tree.get_mut(self.field).unwrap().kind
            else {
                unreachable!()
            };
            state.selection_anchor = anchor;
            state.cursor = cursor;
            state.caret_upstream = None;
        }

        fn press(&mut self, key: Key, shift: bool, ctrl: bool) {
            self.tree.set_held_modifiers(Modifiers {
                ctrl,
                shift,
                ..Modifiers::default()
            });
            self.tree.dispatch(
                self.root,
                InputEvent::KeyPressed { key, shift },
                Instant::now(),
            );
            self.tree.set_held_modifiers(Modifiers::default());
        }

        /// The x of the caret as painted.
        fn caret_x(&self) -> f64 {
            let at = TextPlacement {
                x: 0.0,
                y: 0.0,
                max_width: 400.0,
                color: Color::TRANSPARENT,
                box_height: None,
            };
            SHAPER.with(|s| s.borrow_mut().field_caret_rect(self.state(), at).x0)
        }

        fn placement() -> TextPlacement {
            TextPlacement {
                x: 0.0,
                y: 0.0,
                max_width: 400.0,
                color: Color::TRANSPARENT,
                box_height: None,
            }
        }

        fn rects(&self, start: usize, end: usize) -> Vec<Rect> {
            SHAPER.with(|s| {
                s.borrow_mut()
                    .field_range_rects(self.state(), Self::placement(), start, end)
            })
        }

        /// The caret as painted, at byte `offset`.
        fn caret_at(&mut self, offset: usize) -> Rect {
            self.place(None, offset);
            SHAPER.with(|s| {
                s.borrow_mut()
                    .field_caret_rect(self.state(), Self::placement())
            })
        }

        /// Presses `key` until the caret stops, giving each stop as (offset, upstream, x).
        fn walk(&mut self, key: Key, ctrl: bool) -> Vec<(usize, bool, f64)> {
            let mut stops = Vec::new();
            for _ in 0..60 {
                let before = (self.state().cursor, self.state().caret_upstream);
                self.press(key, false, ctrl);
                let state = self.state();
                if (state.cursor, state.caret_upstream) == before {
                    return stops;
                }
                stops.push((
                    state.cursor,
                    state.caret_upstream == Some(state.cursor),
                    self.caret_x(),
                ));
            }
            panic!("the caret did not stop: {stops:?}");
        }
    }

    fn offsets(stops: &[(usize, bool, f64)]) -> Vec<usize> {
        stops.iter().map(|s| s.0).collect()
    }

    /// שלום, a line break, `ab`: a right-to-left paragraph of two lines. Byte 8 is the break.
    const RTL_LINES: &str = "\u{5E9}\u{5DC}\u{5D5}\u{5DD}\nab";

    #[test]
    fn bidi_lines_every_character_before_a_line_break_is_highlighted_on_its_line() {
        let _guard = registry_lock();
        let rig = Rig::multiline(RTL_LINES);
        let letters: Vec<Rect> = [0, 2, 4, 6]
            .iter()
            .map(|&at| {
                let rects = rig.rects(at, at + 2);
                assert_eq!(rects.len(), 1, "the letter at {at}: {rects:?}");
                rects[0]
            })
            .collect();
        for pair in letters.windows(2) {
            assert!((pair[1].x1 - pair[0].x0).abs() < 0.5, "{letters:?}");
            assert_eq!(pair[1].y0, pair[0].y0, "{letters:?}");
        }
        let word = rig.rects(0, 8);
        assert_eq!(word.len(), 1, "{word:?}");
        assert!((word[0].x0 - letters[3].x0).abs() < 0.5);
        assert!((word[0].x1 - letters[0].x1).abs() < 0.5);
        // The selected line break shows at the left of its right-to-left line.
        let line_break = rig.rects(8, 9);
        assert_eq!(line_break.len(), 1, "{line_break:?}");
        assert!(line_break[0].x1 <= letters[3].x0 + 0.5, "{line_break:?}");
        assert!(line_break[0].x0 < letters[3].x0, "{line_break:?}");
        // And the whole text is one stretch on each of the two lines.
        let all = rig.rects(0, RTL_LINES.len());
        assert_eq!(all.len(), 2, "{all:?}");
        assert!(all[1].y0 > all[0].y0, "{all:?}");
    }

    #[test]
    fn bidi_lines_the_caret_before_the_first_letter_is_on_its_own_line() {
        let _guard = registry_lock();
        let mut rig = Rig::multiline(RTL_LINES);
        let first = rig.rects(0, 2)[0];
        let caret = rig.caret_at(0);
        assert!((caret.y0 - first.y0).abs() < 1.5, "{caret:?} {first:?}");
        assert!((caret.x0 - first.x1).abs() < 2.0, "{caret:?} {first:?}");
        // The next line's start stays on the next line.
        assert!(rig.caret_at(9).y0 > caret.y0 + 5.0);
    }

    #[test]
    fn bidi_lines_arrows_cross_a_line_break_in_a_right_to_left_paragraph() {
        let _guard = registry_lock();
        let mut rig = Rig::multiline(RTL_LINES);
        // Left is the way the paragraph reads: through שלום, then to the next line.
        let left = rig.walk(Key::ArrowLeft, false);
        assert_eq!(offsets(&left), [2, 4, 6, 8, 9], "{left:?}");
        // Right walks `ab` across the screen, then returns to the end of the first line.
        let right = rig.walk(Key::ArrowRight, false);
        assert_eq!(offsets(&right), [10, 11, 8, 6, 4, 2, 0], "{right:?}");
    }

    #[test]
    fn bidi_lines_arrows_cross_a_wrapped_line_in_a_right_to_left_paragraph() {
        let _guard = registry_lock();
        // Twenty words of four letters and a space: more than one row of the 400 wide field.
        let content = "\u{5E9}\u{5DC}\u{5D5}\u{5DD} ".repeat(20);
        let mut rig = Rig::multiline(&content);
        let NodeKind::TextField(state) = &mut rig.tree.get_mut(rig.field).unwrap().kind else {
            unreachable!()
        };
        state.wrap = Some(true);
        assert!(rig.caret_at(content.len() - 9).y0 > rig.caret_at(0).y0 + 5.0);
        rig.place(None, 0);
        // Left is the way the paragraph reads, to the end; Right is the way back.
        for (key, end) in [(Key::ArrowLeft, content.len()), (Key::ArrowRight, 0)] {
            let mut seen = vec![rig.state().cursor];
            loop {
                let before = (rig.state().cursor, rig.state().caret_upstream);
                rig.press(key, false, false);
                if (rig.state().cursor, rig.state().caret_upstream) == before {
                    break;
                }
                seen.push(rig.state().cursor);
                assert!(seen.len() < 150, "the caret loops: {seen:?}");
            }
            assert_eq!(seen.last(), Some(&end), "{seen:?}");
            assert!(
                seen.windows(2)
                    .all(|w| if end == 0 { w[1] <= w[0] } else { w[1] >= w[0] }),
                "{seen:?}"
            );
        }
    }

    /// Thirty words of four letters and a space, wrapped: three rows of the 400 wide field.
    fn wrapped_rtl() -> (String, Rig) {
        let content = "\u{5E9}\u{5DC}\u{5D5}\u{5DD} ".repeat(30);
        let mut rig = Rig::multiline(&content);
        let NodeKind::TextField(state) = &mut rig.tree.get_mut(rig.field).unwrap().kind else {
            unreachable!()
        };
        state.wrap = Some(true);
        (content, rig)
    }

    /// Presses `key` until the caret stops, giving the offset after each press.
    fn walk_far(rig: &mut Rig, key: Key, shift: bool, ctrl: bool) -> Vec<usize> {
        let mut seen = Vec::new();
        loop {
            let before = (rig.state().cursor, rig.state().caret_upstream);
            rig.press(key, shift, ctrl);
            if (rig.state().cursor, rig.state().caret_upstream) == before {
                return seen;
            }
            seen.push(rig.state().cursor);
            assert!(seen.len() < 200, "the caret loops: {seen:?}");
        }
    }

    #[test]
    fn bidi_lines_shift_arrows_extend_across_wrapped_rows_like_the_caret_moves() {
        let _guard = registry_lock();
        let (content, mut rig) = wrapped_rtl();
        for (key, start, end) in [
            (Key::ArrowLeft, 0, content.len()),
            (Key::ArrowRight, content.len(), 0),
        ] {
            rig.place(None, start);
            let plain = walk_far(&mut rig, key, false, false);
            rig.place(None, start);
            let shifted = walk_far(&mut rig, key, true, false);
            assert_eq!(shifted, plain);
            assert_eq!(rig.state().selection_anchor, Some(start));
            assert_eq!(rig.state().cursor, end, "{shifted:?}");
        }
    }

    #[test]
    fn bidi_lines_word_arrows_cross_wrapped_rows() {
        let _guard = registry_lock();
        let (content, mut rig) = wrapped_rtl();
        let left = walk_far(&mut rig, Key::ArrowLeft, false, true);
        assert!(
            left.last().is_some_and(|&at| at >= content.len() - 1),
            "{left:?}"
        );
        let right = walk_far(&mut rig, Key::ArrowRight, false, true);
        assert_eq!(right.last(), Some(&0), "{right:?}");
    }

    #[test]
    fn bidi_lines_the_stops_beside_a_wrap_are_on_their_rows() {
        let _guard = registry_lock();
        let (_, mut rig) = wrapped_rtl();
        let rows = [rig.caret_at(0).y0, rig.caret_at(126).y0];
        let step = |rig: &mut Rig, key| {
            rig.press(key, false, false);
            let at = SHAPER.with(|s| {
                s.borrow_mut()
                    .field_caret_rect(rig.state(), Rig::placement())
            });
            let row = rows.iter().position(|&y| (y - at.y0).abs() < 1.0);
            (rig.state().cursor, row)
        };
        rig.place(None, 105);
        let left: Vec<_> = (0..4).map(|_| step(&mut rig, Key::ArrowLeft)).collect();
        assert_eq!(
            left,
            [
                (107, Some(0)),
                (108, Some(0)),
                (110, Some(1)),
                (112, Some(1))
            ]
        );
        let right: Vec<_> = (0..4).map(|_| step(&mut rig, Key::ArrowRight)).collect();
        assert_eq!(
            right,
            [
                (110, Some(1)),
                (108, Some(1)),
                (107, Some(0)),
                (105, Some(0))
            ]
        );
    }

    #[test]
    fn bidi_lines_arrows_cross_wrapped_hebrew_in_a_left_to_right_paragraph() {
        let _guard = registry_lock();
        let content = format!("abc {}", "\u{5E9}\u{5DC}\u{5D5}\u{5DD} ".repeat(30));
        let mut rig = Rig::multiline(&content);
        let NodeKind::TextField(state) = &mut rig.tree.get_mut(rig.field).unwrap().kind else {
            unreachable!()
        };
        state.wrap = Some(true);
        let right = walk_far(&mut rig, Key::ArrowRight, false, false);
        let last_row = rig.caret_at(content.len() - 3).y0;
        assert!(last_row > rig.caret_at(0).y0 + 30.0, "three rows");
        rig.place(None, 0);
        assert_eq!(walk_far(&mut rig, Key::ArrowRight, false, false), right);
        let end = SHAPER.with(|s| {
            s.borrow_mut()
                .field_caret_rect(rig.state(), Rig::placement())
        });
        assert_eq!(end.y0, last_row, "{right:?}");
        walk_far(&mut rig, Key::ArrowLeft, false, false);
        assert_eq!(rig.state().cursor, 0, "{right:?}");
    }

    #[test]
    fn bidi_lines_home_and_end_keep_to_the_wrapped_row() {
        let _guard = registry_lock();
        let (_, mut rig) = wrapped_rtl();
        // Twelve words to a row: the second is bytes 108 to 216, the last of them its space.
        let row = rig.caret_at(126).y0;
        rig.press(Key::Home, false, false);
        assert_eq!(rig.state().cursor, 108);
        rig.press(Key::End, false, false);
        assert_eq!(rig.state().cursor, 215);
        let end = SHAPER.with(|s| {
            s.borrow_mut()
                .field_caret_rect(rig.state(), Rig::placement())
        });
        assert_eq!(end.y0, row);
    }

    #[test]
    fn bidi_caret_right_walks_the_screen_left_to_right_through_a_hebrew_run() {
        let _guard = registry_lock();
        let mut rig = Rig::new(MIXED);
        let stops = rig.walk(Key::ArrowRight, false);
        assert_eq!(
            offsets(&stops),
            [1, 2, 3, 4, 10, 8, 6, 4, 13, 14, 15, 16],
            "{stops:?}"
        );
        // The two stops at offset 4 are two places: after the space, and (the text going on
        // right to left) at the right end of the Hebrew.
        assert!(stops[3].1, "after the space it is the upstream side");
        assert!(!stops[7].1, "at the Hebrew's right end the downstream side");
        assert!(
            stops.windows(2).all(|w| w[1].2 > w[0].2),
            "every step is to the right on screen: {stops:?}"
        );
    }

    #[test]
    fn bidi_caret_left_walks_the_screen_right_to_left_through_a_hebrew_run() {
        let _guard = registry_lock();
        let mut rig = Rig::new(MIXED);
        let end = MIXED.len();
        rig.place(None, end);
        let stops = rig.walk(Key::ArrowLeft, false);
        assert_eq!(
            offsets(&stops),
            [15, 14, 13, 12, 6, 8, 10, 12, 3, 2, 1, 0],
            "{stops:?}"
        );
        assert!(
            stops.windows(2).all(|w| w[1].2 < w[0].2),
            "every step is to the left on screen: {stops:?}"
        );
    }

    #[test]
    fn bidi_caret_arabic_walks_in_both_directions_and_the_caret_follows() {
        let _guard = registry_lock();
        for content in [ARABIC, "\u{645}\u{631}\u{62D}\u{628}\u{627}", "a\u{5D0}"] {
            let mut rig = Rig::new(content);
            // From the start of the text to the left edge on screen (nothing to do when the
            // text starts on the left), then all the way right and all the way back.
            let to_left = rig.walk(Key::ArrowLeft, false);
            assert!(to_left.windows(2).all(|w| w[1].2 < w[0].2), "{to_left:?}");
            let right = rig.walk(Key::ArrowRight, false);
            assert!(!right.is_empty(), "{content:?}");
            assert!(
                right.windows(2).all(|w| w[1].2 > w[0].2),
                "{content:?} {right:?}"
            );
            let at_right_end = rig.caret_x();
            let left = rig.walk(Key::ArrowLeft, false);
            assert!(
                left.windows(2).all(|w| w[1].2 < w[0].2),
                "{content:?} {left:?}"
            );
            assert!(left.last().unwrap().2 < at_right_end);
            assert_eq!(left.len(), right.len(), "the same places both ways");
            for (offset, ..) in to_left.iter().chain(&right).chain(&left) {
                assert!(content.is_char_boundary(*offset));
            }
        }
    }

    #[test]
    fn bidi_caret_stays_on_cluster_boundaries() {
        let _guard = registry_lock();
        // A combining acute after a Latin letter and after a Hebrew one.
        let content = "e\u{301}x \u{5D0}\u{5B8}\u{5D1} e\u{301}";
        let mut rig = Rig::new(content);
        for key in [Key::ArrowRight, Key::ArrowLeft] {
            if key == Key::ArrowLeft {
                rig.place(None, content.len());
            }
            let stops = rig.walk(key, false);
            for (offset, ..) in &stops {
                assert!(
                    !content[*offset..].starts_with(['\u{301}', '\u{5B8}']),
                    "stopped inside a cluster at {offset}: {stops:?}"
                );
            }
            assert!(stops.len() >= 6, "{stops:?}");
        }
    }

    #[test]
    fn bidi_caret_ctrl_moves_by_words_on_the_screen() {
        let _guard = registry_lock();
        let mut rig = Rig::new(MIXED);
        let by_char = rig.walk(Key::ArrowRight, false).len();
        rig.place(None, 0);
        let words = rig.walk(Key::ArrowRight, true);
        assert!(
            words.len() < by_char && words.len() >= 2,
            "{} words, {by_char} characters: {words:?}",
            words.len()
        );
        assert!(words.windows(2).all(|w| w[1].2 > w[0].2), "{words:?}");
        let back = rig.walk(Key::ArrowLeft, true);
        assert!(back.windows(2).all(|w| w[1].2 < w[0].2), "{back:?}");
        assert_eq!(back.last().unwrap().0, 0);
    }

    #[test]
    fn bidi_caret_shift_keeps_the_anchor_and_extends_by_the_screen() {
        let _guard = registry_lock();
        let mut rig = Rig::new(MIXED);
        let mut seen = Vec::new();
        for _ in 0..5 {
            rig.press(Key::ArrowRight, true, false);
            seen.push(rig.state().cursor);
            assert_eq!(rig.state().selection_anchor, Some(0));
        }
        assert_eq!(seen, [1, 2, 3, 4, 10]);
        // Back over the same letter: the left end of the Hebrew is offset 12 (after its last
        // letter), where the walk to the right had it as 4 (before its first).
        rig.press(Key::ArrowLeft, true, false);
        assert_eq!(rig.state().cursor, 12);
        assert_eq!(rig.state().selection_anchor, Some(0));
    }

    #[test]
    fn bidi_caret_a_selection_collapses_to_its_visual_edge() {
        let _guard = registry_lock();
        let mut rig = Rig::new(MIXED);
        // Inside the Hebrew (right to left): ל and ו, bytes 6..10. The end of the text order is
        // on the left of the screen.
        rig.place(Some(6), 10);
        rig.press(Key::ArrowLeft, false, false);
        assert_eq!(
            (rig.state().selection_anchor, rig.state().cursor),
            (None, 10)
        );
        rig.place(Some(6), 10);
        rig.press(Key::ArrowRight, false, false);
        assert_eq!(
            (rig.state().selection_anchor, rig.state().cursor),
            (None, 6)
        );
        rig.place(Some(10), 6);
        rig.press(Key::ArrowLeft, false, false);
        assert_eq!(rig.state().cursor, 10);
        // In the left-to-right part it is the first and the last of the text, as before.
        rig.place(Some(1), 3);
        rig.press(Key::ArrowLeft, false, false);
        assert_eq!(
            (rig.state().selection_anchor, rig.state().cursor),
            (None, 1)
        );
        rig.place(Some(3), 1);
        rig.press(Key::ArrowRight, false, false);
        assert_eq!(rig.state().cursor, 3);
    }

    #[test]
    fn bidi_caret_ctrl_over_a_selection_steps_by_word_from_the_moving_end() {
        let _guard = registry_lock();
        for (key, from) in [
            (Key::ArrowRight, 10),
            (Key::ArrowLeft, 10),
            (Key::ArrowRight, 3),
        ] {
            let mut plain = Rig::new(MIXED);
            plain.place(None, from);
            plain.press(key, false, true);
            let mut selected = Rig::new(MIXED);
            selected.place(Some(1), from);
            selected.press(key, false, true);
            assert_eq!(
                (selected.state().selection_anchor, selected.state().cursor),
                (None, plain.state().cursor),
                "{key:?} from {from}: the selection goes and the word step is the plain one"
            );
            // With Shift the anchor stays and the end takes the same step.
            let mut extended = Rig::new(MIXED);
            extended.place(Some(1), from);
            extended.press(key, true, true);
            assert_eq!(
                (extended.state().selection_anchor, extended.state().cursor),
                (Some(1), plain.state().cursor)
            );
        }
    }

    #[test]
    fn bidi_caret_a_collapse_never_lands_inside_a_grapheme() {
        let _guard = registry_lock();
        // An edge between a letter and its combining mark (bytes 0..3), and one inside a lam-alef.
        let content = "e\u{301}x \u{5D0} \u{644}\u{627}\u{628} y";
        let mut rig = Rig::new(content);
        rig.place(Some(1), 3);
        rig.press(Key::ArrowLeft, false, false);
        assert_eq!(
            (rig.state().selection_anchor, rig.state().cursor),
            (None, 0)
        );
        rig.place(Some(3), 1);
        rig.press(Key::ArrowRight, false, false);
        assert_eq!(
            rig.state().cursor,
            3,
            "the right edge was on a boundary already"
        );
        let lam = content.find('\u{644}').unwrap();
        for (anchor, cursor) in [(lam + 2, content.len()), (content.len(), lam + 2)] {
            for key in [Key::ArrowLeft, Key::ArrowRight] {
                rig.place(Some(anchor), cursor);
                rig.press(key, false, false);
                let at = rig.state().cursor;
                assert!(
                    content.is_char_boundary(at),
                    "{key:?} {anchor} {cursor}: {at}"
                );
                assert!(
                    !content[at..].starts_with(['\u{301}']),
                    "{key:?} {anchor} {cursor}: {at}"
                );
            }
        }
    }

    /// The old byte math, written out: the model pure left-to-right text must still follow.
    fn old_move(
        content: &str,
        cursor: &mut usize,
        anchor: &mut Option<usize>,
        right: bool,
        shift: bool,
    ) {
        if !shift && let Some(a) = anchor.take() {
            *cursor = if right {
                (*cursor).max(a)
            } else {
                (*cursor).min(a)
            };
            return;
        }
        if shift {
            anchor.get_or_insert(*cursor);
        }
        *cursor = if right {
            content[*cursor..]
                .char_indices()
                .nth(1)
                .map_or(content.len(), |(i, _)| *cursor + i)
        } else {
            content[..*cursor]
                .char_indices()
                .next_back()
                .map_or(0, |(i, _)| i)
        };
    }

    #[test]
    fn bidi_caret_text_without_rtl_moves_exactly_as_before_and_asks_nothing() {
        let _guard = registry_lock();
        let content = "ab\u{1F600}e\u{301}c \u{65E5}\u{672C} x\u{1F468}\u{200D}\u{1F469}yz\n  w";
        let mut rig = Rig::new(content);
        let (mut cursor, mut anchor) = (0usize, None::<usize>);
        let mut seed = 0x2545_F491_4F6C_DD1Du64;
        for step in 0..400 {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            let (right, shift) = (seed & 1 == 0, seed & 6 == 0);
            rig.press(
                if right {
                    Key::ArrowRight
                } else {
                    Key::ArrowLeft
                },
                shift,
                false,
            );
            old_move(content, &mut cursor, &mut anchor, right, shift);
            let state = rig.state();
            assert_eq!(
                (state.cursor, state.selection_anchor),
                (cursor, anchor),
                "step {step}"
            );
        }
        assert_eq!(ASKED.with(Cell::get), 0, "the shaper was never asked");
    }

    fn text_node(content: &str, width: f32) -> (Tree, NodeId) {
        let mut tree = Tree::new();
        let id = tree.insert(
            NodeKind::Text(TextState {
                content: content.to_string(),
                font_family: "Roboto".to_string(),
                font_weight: 400.0,
                font_size: 20.0,
                align: TextAlign::Start,
                line_height: None,
                options: TextOptions {
                    selectable: true,
                    ..Default::default()
                },
            }),
            Style {
                size: Size {
                    width: length(width),
                    height: length(200.0),
                },
                ..Default::default()
            },
            PaintProperties::new(Color::from_rgba8(255, 255, 255, 255), 0.0, 1.0),
        );
        tree.compute_layout(
            id,
            Size {
                width: AvailableSpace::Definite(width),
                height: AvailableSpace::Definite(200.0),
            },
        );
        (tree, id)
    }

    fn lines_of(tree: &Tree, id: NodeId, width: f32) -> Vec<AccessLine> {
        let NodeKind::Text(state) = &tree.get(id).unwrap().kind else {
            unreachable!()
        };
        let at = TextPlacement {
            x: 0.0,
            y: 0.0,
            max_width: width,
            color: Color::TRANSPARENT,
            box_height: None,
        };
        TextRenderer::new().access_lines(id, state, at)
    }

    fn run_directions(tree: &Tree, id: NodeId) -> Vec<(String, accesskit::TextDirection)> {
        tree.build_access_update(id)
            .nodes
            .into_iter()
            .filter(|(_, n)| n.role() == accesskit::Role::TextRun)
            .map(|(_, n)| (n.value().unwrap().to_string(), n.text_direction().unwrap()))
            .collect()
    }

    #[test]
    fn bidi_caret_access_runs_carry_the_shaped_direction() {
        let _guard = registry_lock();
        use accesskit::TextDirection::{LeftToRight, RightToLeft};
        let hebrew = "\u{5E9}\u{5DC}\u{5D5}\u{5DD}";
        // Left to right only: one run, `rtl` empty, the direction it always had.
        let (mut tree, id) = text_node("plain latin text", 400.0);
        let lines = lines_of(&tree, id, 400.0);
        assert!(lines.iter().all(|l| l.rtl.is_empty()));
        tree.set_text_access_lines(HashMap::from([(id, lines)]));
        assert_eq!(
            run_directions(&tree, id),
            [("plain latin text".to_string(), LeftToRight)]
        );

        // Mixed: three runs, the middle one right to left, which is where the line says so.
        let (mut tree, id) = text_node(MIXED, 400.0);
        let lines = lines_of(&tree, id, 400.0);
        assert_eq!(lines.len(), 1);
        assert_eq!(
            lines[0].rtl.as_slice(),
            std::slice::from_ref(&(4..12)),
            "{:?}",
            lines[0].rtl
        );
        tree.set_text_access_lines(HashMap::from([(id, lines.clone())]));
        assert_eq!(
            run_directions(&tree, id),
            [
                ("abc ".to_string(), LeftToRight),
                (hebrew.to_string(), RightToLeft),
                (" def".to_string(), LeftToRight),
            ]
        );
        // Each character is where it is drawn: the Hebrew letters run right to left.
        let heb = &lines[0].chars[4..8];
        assert!(heb.windows(2).all(|w| w[1].0 < w[0].0), "{heb:?}");

        // All right to left: one run.
        let (mut tree, id) = text_node(hebrew, 400.0);
        let lines = lines_of(&tree, id, 400.0);
        assert_eq!(
            lines[0].rtl.as_slice(),
            std::slice::from_ref(&(0..hebrew.len()))
        );
        tree.set_text_access_lines(HashMap::from([(id, lines)]));
        assert_eq!(
            run_directions(&tree, id),
            [(hebrew.to_string(), RightToLeft)]
        );
    }

    /// A selectable text node whose selection keys ask the same shaper the window installs.
    fn static_rig(content: &str) -> (Tree, NodeId) {
        let (mut tree, id) = text_node(content, 400.0);
        tree.set_field_rows(Box::new(|subject, viewport, query| {
            ASKED.with(|n| n.set(n.get() + 1));
            SHAPER.with(|s| s.borrow_mut().rows(subject, viewport, query))
        }));
        ASKED.with(|n| n.set(0));
        assert!(tree.set_text_selection(id, 0, 0));
        (tree, id)
    }

    fn focus_of(tree: &Tree) -> (usize, usize) {
        let ((_, anchor), (_, focus)) = tree.static_selection_ends().unwrap();
        (anchor, focus)
    }

    /// Presses Shift+`key` (Ctrl too: `word`) until the moving end stops, giving each focus.
    fn static_walk(tree: &mut Tree, key: Key, word: bool) -> Vec<usize> {
        let mut seen = Vec::new();
        for _ in 0..60 {
            let before = tree.static_selection_ends();
            assert!(tree.extend_static_selection_by(key, word));
            if tree.static_selection_ends() == before {
                return seen;
            }
            seen.push(focus_of(tree).1);
        }
        panic!("the selection did not stop: {seen:?}");
    }

    #[test]
    fn static_selection_in_hebrew_follows_the_screen() {
        let _guard = registry_lock();
        let hebrew = "\u{5E9}\u{5DC}\u{5D5}\u{5DD}";
        let (mut tree, id) = static_rig(hebrew);
        // The text starts at the right edge: Shift+Left grows it to the next letter, on the left.
        tree.extend_static_selection(Key::ArrowLeft);
        assert_eq!(focus_of(&tree), (0, 2));
        tree.extend_static_selection(Key::ArrowLeft);
        assert_eq!(focus_of(&tree), (0, 4));
        tree.extend_static_selection(Key::ArrowRight);
        assert_eq!(focus_of(&tree), (0, 2), "Right takes it back");
        assert_eq!(tree.static_selected_text().as_deref(), Some("\u{5E9}"));
        // The range and the selection read by assistive technology are the same range.
        let NodeKind::Text(state) = &tree.get(id).unwrap().kind else {
            unreachable!()
        };
        assert_eq!(state.options.selection, Some((0, 2)));
        // From the left end of the text Shift+Left has nowhere to go; Shift+Right at the start
        // is the right edge on screen: also nowhere.
        assert_eq!(static_walk(&mut tree, Key::ArrowLeft, false), [4, 6, 8]);
        assert_eq!(static_walk(&mut tree, Key::ArrowRight, false), [6, 4, 2, 0]);
        assert!(ASKED.with(Cell::get) > 0);
    }

    #[test]
    fn static_selection_walks_a_run_boundary_by_places_and_keeps_its_side() {
        let _guard = registry_lock();
        let (mut tree, _) = static_rig(MIXED);
        // The same places the caret of an input visits (offset 4 is two of them).
        assert_eq!(
            static_walk(&mut tree, Key::ArrowRight, false),
            [1, 2, 3, 4, 10, 8, 6, 4, 13, 14, 15, 16]
        );
        let back = static_walk(&mut tree, Key::ArrowLeft, false);
        assert_eq!(back.len(), 12, "the same places the other way: {back:?}");
        assert_eq!(back.last(), Some(&0));
        // The anchor never moved, and the range is in text order whatever the places show.
        assert_eq!(focus_of(&tree).0, 0);
    }

    #[test]
    fn static_selection_by_word_goes_by_words_on_the_screen() {
        let _guard = registry_lock();
        let (mut tree, _) = static_rig(MIXED);
        let by_char = static_walk(&mut tree, Key::ArrowRight, false).len();
        assert!(tree.set_text_selection(tree_text(&tree), 0, 0));
        let words = static_walk(&mut tree, Key::ArrowRight, true);
        assert!(words.len() >= 2 && words.len() < by_char, "{words:?}");
        let back = static_walk(&mut tree, Key::ArrowLeft, true);
        assert_eq!(back.last(), Some(&0), "{back:?}");
    }

    fn tree_text(tree: &Tree) -> NodeId {
        tree.static_selection_ends().unwrap().0.0
    }

    #[test]
    fn static_selection_without_rtl_never_asks_the_shaper() {
        let _guard = registry_lock();
        let (mut tree, _) = static_rig("plain latin \u{65E5}\u{672C} text");
        let forward = static_walk(&mut tree, Key::ArrowRight, false);
        assert_eq!(forward.first(), Some(&1));
        static_walk(&mut tree, Key::ArrowLeft, true);
        static_walk(&mut tree, Key::ArrowRight, true);
        assert_eq!(ASKED.with(Cell::get), 0, "the shaper was never asked");
    }

    #[test]
    fn static_selection_in_a_right_to_left_node_uses_the_painted_layout() {
        let _guard = registry_lock();
        let set = |tree: &mut Tree, id: NodeId, direction, align| {
            if let NodeKind::Text(state) = &mut tree.get_mut(id).unwrap().kind {
                state.options.direction = direction;
                state.align = align;
            }
        };
        // Neutral text (no strong character) in a right-to-left node is drawn on the right but
        // still left to right, and has no right-to-left character: the byte moves, no query.
        let (mut tree, id) = static_rig("12 34 56");
        set(
            &mut tree,
            id,
            engine_core::Direction::RightToLeft,
            TextAlign::Start,
        );
        assert_eq!(
            static_walk(&mut tree, Key::ArrowRight, false),
            [1, 2, 3, 4, 5, 6, 7, 8]
        );
        assert_eq!(ASKED.with(Cell::get), 0);
        // Text with a Hebrew letter has a strong direction: the node's direction and alignment
        // move where it is drawn, not the order of its places.
        let (mut plain, id) = static_rig(MIXED);
        let places = static_walk(&mut plain, Key::ArrowRight, false);
        for align in [TextAlign::Start, TextAlign::End, TextAlign::Center] {
            let (mut tree, id) = static_rig(MIXED);
            set(&mut tree, id, engine_core::Direction::RightToLeft, align);
            assert_eq!(static_walk(&mut tree, Key::ArrowRight, false), places);
        }
        let _ = id;
    }
}

#[cfg(test)]
mod span_cache_tests {
    use super::*;

    fn styled(content: &str) -> TextFieldState {
        let mut state = TextFieldState::new(content, "Roboto", 400.0, 14.0);
        state.edit_hooks(|hooks| {
            hooks.style_spans = vec![
                engine_core::FieldSpan {
                    range: 0..4,
                    weight: Some(700.0),
                    font_family: Some("Roboto".to_string()),
                    ..Default::default()
                },
                engine_core::FieldSpan {
                    range: 5..9,
                    italic: Some(true),
                    ..Default::default()
                },
            ]
        });
        state
    }

    fn built(
        cache: &SpanCache,
        state: &TextFieldState,
        identity: bool,
    ) -> (Arc<Vec<TextSpan>>, u32) {
        let mut builds = 0;
        let spans = cache.get(state, identity, || {
            builds += 1;
            field_text_spans(state, true, || |offset: usize, _: bool| offset)
        });
        (spans, builds)
    }

    #[test]
    fn one_change_of_the_spans_is_shaped_once_and_shared() {
        let cache = SpanCache::default();
        let mut state = styled("abcd efgh ijkl");
        let (first, builds) = built(&cache, &state, true);
        assert_eq!(builds, 1);
        assert_eq!(first.len(), 2);
        let (second, builds) = built(&cache, &state, true);
        assert_eq!(builds, 0, "the same spans are not built again");
        assert!(Arc::ptr_eq(&first, &second));

        // A change of the spans, however small, is built again, and gives what a fresh build does.
        state.edit_hooks(|hooks| hooks.style_spans[1].range = 5..10);
        let (third, builds) = built(&cache, &state, true);
        assert_eq!(builds, 1);
        assert_eq!(
            *third,
            field_text_spans(&state, true, || |offset: usize, _: bool| offset)
        );
        assert_eq!(third[1].end, 10);

        // A text of another length is another entry (a range that now runs past the end is
        // skipped).
        state.content.truncate(8);
        let (fourth, builds) = built(&cache, &state, true);
        assert_eq!(builds, 1);
        assert_eq!(fourth.len(), 1);
    }

    #[test]
    fn spans_that_are_not_the_plain_case_are_never_kept() {
        let cache = SpanCache::default();
        let state = styled("abcd efgh ijkl");
        // The map is not the identity (a fold, a substitution or a composition).
        assert_eq!(built(&cache, &state, false).1, 1);
        assert_eq!(built(&cache, &state, false).1, 1);
        // Text with a character of more than a byte: a range may fall inside one.
        let wide = styled("abcd é efgh ijkl");
        assert_eq!(built(&cache, &wide, true).1, 1);
        assert_eq!(built(&cache, &wide, true).1, 1);
        // No spans at all, and spans never stamped (set through the field itself).
        let mut plain = TextFieldState::new("abcd", "Roboto", 400.0, 14.0);
        assert_eq!(built(&cache, &plain, true).1, 1);
        assert_eq!(built(&cache, &plain, true).1, 1);
        plain.editor = styled("abcd").editor;
        plain.style_stamp = 0;
        assert_eq!(built(&cache, &plain, true).1, 1);
        assert_eq!(built(&cache, &plain, true).1, 1);
    }

    #[test]
    fn the_cache_keeps_a_few_inputs_and_forgets_the_oldest() {
        let cache = SpanCache::default();
        let inputs: Vec<TextFieldState> = (0..SpanCache::KEPT + 1)
            .map(|i| styled(&"x".repeat(12 + i)))
            .collect();
        for input in &inputs {
            assert_eq!(built(&cache, input, true).1, 1);
        }
        // The most recent are kept; the first was pushed out.
        assert_eq!(built(&cache, &inputs[SpanCache::KEPT], true).1, 0);
        assert_eq!(built(&cache, &inputs[0], true).1, 1);
    }
}
