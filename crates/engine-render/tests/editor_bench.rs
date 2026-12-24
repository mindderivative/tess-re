//! A counter-based benchmark of the code-editor workload: one multiline text input of 400 lines
//! of about 60 columns (one syntax span per word, scrollbar on, wrapped) in a 1100 x 700 window.
//! It counts, it does not time: CI machines are noisy, but how many times text is shaped, how
//! many glyphs go in the scene and how much of the window is damaged are the same on every run,
//! so a change's effect shows exactly when two runs are compared (before and after, in a PR body).
//!
//! The scenarios, the first three, `editor_bar_fade`, `editor_select_all` and the terminal ones each frame going through the app's own `WindowRenderer` (damage walk, scene,
//! GPU) after the input and the follow step the window runs after an event:
//!
//! - `editor_keystroke`: the input is focused, 50 characters are typed through `Tree::dispatch`;
//! - `editor_plain_keystroke`: the same input not wrapped, a character typed in the middle of a line
//!   and deleted again, 50 steps (the plain input whose edits damage only the rows they change);
//! - `editor_wrapped_keystroke`: the wrapped input of `editor_keystroke`, a character typed in the
//!   middle of a line and deleted again, 50 steps;
//! - `editor_blink`: nothing but the caret's blink phase flips, 200 times;
//! - `editor_scroll`: 100 wheel steps, and every tenth a caret move (arrow down), which is a full
//!   frame and weighs on the means;
//! - `editor_scroll_only`: 100 wheel steps and nothing else (the frames a scroll's copy and strip
//!   make), likewise `editor_style_spans_scroll_only` for the input colored by `style_spans`;
//! - `editor_arrow_down`: 100 presses of ArrowDown from the middle of the wrapped input, so the
//!   caret walks down and, once it reaches the bottom, the view follows it by a row a press;
//!   `editor_plain_arrow_down` is the same in the input not wrapped and
//!   `editor_style_spans_arrow_down` in the one colored by `style_spans`;
//! - `editor_hscroll`, `editor_arrow_right_edge`: the input not wrapped with lines of 240 columns
//!   (wider than its box). `editor_hscroll`: 100 horizontal wheel steps, 10 right and 10 left in turn
//!   (the bar is always shown); `editor_arrow_right_edge`: 100 presses of ArrowRight from 100
//!   characters into a line, so the caret reaches the right edge and the view follows it;
//! - `editor_scroll_bar_appears` and `editor_scroll_bar_visible`: 20 and 100 wheel steps over the
//!   input whose scrollbar auto-hides (hide delay 600 ms, fade 300 ms): the first starts after 120
//!   idle frames, with the bar faded out, so its first frames fade the bar in; the second starts after a wheel step and its
//!   settling frames, with the bar shown, and each step keeps it shown. Read `full_damage_frames`
//!   and `damage_area_fraction_per_frame` against `editor_scroll_only` (the bar always shown);
//! - `editor_bar_fade`: the scrollbar auto-hides (`scrollbar_show` `auto_hide`, hide delay 600
//!   ms, fade 300 ms): one wheel step shows it, 15 frames settle the scroll, then 60 frames with
//!   no input while it waits and fades out. Prints `frames`, `fade_frames` (frames that damaged
//!   anything), `damage_area_fraction_per_frame` (mean over all the frames) and
//!   `damage_area_fraction_per_damaged_frame` (mean over the fade frames);
//! - `editor_select_all`: everything selected with `selection_foreground` set, 20 frames (the
//!   highlight's color alternates, so the input repaints in full each frame). Prints the usual
//!   metrics and `selection_rect_tests_per_frame` (`TextCounters::selection_rect_tests`:
//!   rectangles the per-glyph selected check looked at);
//! - `editor_select_extend`: 50 Shift+ArrowDown steps from the start of the text (a vertical step, a
//!   growing selection painted and followed);
//! - `terminal_output`: a 120 x 40 terminal grid of colored words, 200 frames each scrolling one
//!   row and writing a new bottom row, then 50 idle frames in which only the cursor blink phase
//!   flips. Prints, for the output phase (`terminal_output`) and the idle one (`terminal_idle`):
//!   `frames`, `run_strings_per_frame` (`TerminalCounters::run_strings`),
//!   `color_lookups_per_frame`
//!   (`TerminalCounters::color_lookups`), `shapes_per_frame` (runs the run cache missed) and
//!   `damage_area_fraction_per_frame`;
//! - `editor_line_blink` (F4 of the 2026-12-07 renderer audit): the same blink on a one-line
//!   input 28 pixels tall across the window's width: the damage of a blink there is the field's box,
//!   not a strip as wide as the window;
//! - `editor_drag` (F1): 100 steps of what a selection drag, a double click and Home ask of the text
//!   renderer (`hit_test_position`, `field_unit_at`, `field_rows`), each followed by the follow step and
//!   a frame, in the 400-line input: how many layouts they build (`field_builds_per_frame`) and how
//!   many the layout memo answers (`memo_hits`);
//! - `editor_list_scroll` (F6): 100 wheel steps over the 600-row scroll view of the background tree
//!   (about 2000 nodes), a frame after each. Prints `frames`, `nodes`, `nodes_fingerprinted_per_frame`,
//!   `full_walks_per_frame` and `incremental_walks_per_frame` (`DamageTracker::stats`): whether
//!   scrolling falls back to a full damage walk;
//! - `editor_background_keystroke`, `editor_backdrop_keystroke`, `editor_shader_keystroke` (R2): 50
//!   characters typed in the input of the background window, plain, with one backdrop-blur node, and
//!   with one still shader. Print the usual metrics and `nodes`, `nodes_fingerprinted_per_frame`,
//!   `full_walks_per_frame` and `incremental_walks_per_frame`: a special node hands every frame to the
//!   full damage walk of the whole tree, which these show against the plain window's incremental one;
//! - `editor_pointer`: 100 pointer moves over the input (undo history on) in a window that also
//!   holds a background tree of about 2000 nodes (see below). It draws no frames, it counts hit testing.
//!
//! Every metric is one line, `BENCH <scenario> <metric> <value>`:
//!
//! - `frames`: frames drawn (a frame whose damage is `None` is skipped, as the app does, but
//!   still counts and still contributes zero damage);
//! - `shapes_per_frame`: layouts shaped per frame, `paint_shapes + field_builds` (the paint
//!   cache's builds, plus every `build_field_layout`: the interactive memo's misses and any caller
//!   shaping around it);
//! - `paint_shapes_per_frame`, `field_builds_per_frame`: its two parts;
//! - `memo_hits`: total answers of the interactive layout memo (`TextRenderer::field_layout`);
//! - `glyphs_emitted_per_frame`: glyphs `draw_field` put in the scene (the rows its clip culls are
//!   not counted: a field that culls drops this);
//! - `rows_emitted_per_frame`: rows (shaped lines) `draw_field` put in the scene, likewise;
//! - `damage_rects_per_frame`: the mean number of damage rects of a frame (a full damage counts as
//!   one, none as zero), and `full_damage_frames` the frames that were full damage;
//! - `runs_emitted_per_frame`: glyph runs `draw_field` put in the scene, likewise (a row that is in
//!   the clip only by a scrollbar's piece keeps only the runs by it);
//! - `allocs_prepare_per_frame`, `allocs_draw_per_frame`: the part of `allocs_paint_per_frame`
//!   made by `prepare` (the damage walk) and by `draw` (the scene, the copy, the submit);
//! - `alloc_bytes_event_dispatch_per_frame`, `..._follow_caret_...`, `..._content_extent_...`,
//!   `..._caret_rect_...`, `..._follow_set_...`: the bytes of the event step's own parts (the
//!   tree's dispatch of the input; `follow_caret`, `field_content_extent`, `field_caret_rect` and
//!   what is done with their answers);
//! - `alloc_bytes_event_per_frame`, `alloc_bytes_paint_per_frame`, `alloc_bytes_prepare_per_frame`,
//!   `alloc_bytes_draw_per_frame`: the bytes of the same parts as the `allocs_*` counts (the
//!   paint's other bytes are its layout and poll);
//! - `display_span_maps_per_frame`: syntax-span offsets mapped to display offsets per paint;
//! - `shaped_bytes_per_frame`: bytes of text given to the shaper per frame;
//! - `damage_area_fraction_per_frame`: the mean over the frames of the damaged part of the
//!   window (`Full` is 1, `None` is 0, `Rects` their area over the window's).
//!
//! `editor_pointer` prints `moves` and, per move: `hit_tests_per_move` (hit-test walks run: the
//! window asks four times around one `PointerMoved`, for the listener target before dispatch, for
//! hover inside it, for the text cursor and for the pointer shape after it, and a tree that keeps
//! the answer of the first runs one), `hit_reused_per_move` (asks answered from an earlier walk)
//! and `hit_visits_per_move` (nodes entered by all the walks), with the tree's `nodes`.
//!
//! The follow step is the engine-py one (`follow_caret`, the content extent, the caret's rect for
//! the IME) run on the window renderer's own `TextRenderer`; the app's IME path shapes on a
//! second, thread-local one, so its memo and counts are not in these numbers. The clock is
//! synthetic (16 ms a frame), so nothing depends on wall time. It needs a GPU adapter (lavapipe
//! in CI) because painting does: without one it prints a message and passes.
//!
//! Allocations: the test binary counts the allocations its own thread makes (`Counting`, below; not
//! the GPU driver's threads), so a scenario also prints `allocs_per_frame` and
//! `alloc_bytes_per_frame` (all of a step: the input, the follow step and the frame), split into
//! `allocs_event_per_frame` (the input and the follow step) and `allocs_paint_per_frame` (the frame:
//! damage walk, scene, GPU submission). `editor_style_spans` is the keystroke, blink and scroll
//! scenarios on an input colored by 2000 `style_spans` (every fifth with a `font_size`, every
//! seventh bold) instead of `syntax_spans`: the workload of a rich-text editor.
//!
//! Timings are printed, never compared: `BENCH_TIME <scenario> event_ms_median <ms>` (the input
//! and the follow step, where a keystroke's one reshape happens), `event_ms_max`, `frame_ms_median`
//! and `frame_ms_max`; and where a frame's time goes: `layout_ms_median`, `prepare_ms_median` (the
//! damage), `draw_ms_median` (the scene, built and submitted) and `poll_ms_median` (the GPU), and,
//! per frame, `row_sig_ms` (the damage tracker's row hashes) and `chunk_ms` (shaping a long text
//! as chunks). They are wall time on a shared machine with a software GPU, so they are
//! for a human to read next to the counters, not for a trend. The `BENCH ` lines do not include
//! them. `event_<part>_us_mean` and `phase_<name>_us_mean` (microseconds per frame, the mean over
//! the frames) split the event step (`dispatch`, which holds the edit, `follow_caret`,
//! `content_extent`, `caret_rect`, `follow_set`) and the text renderer's phases (`PHASE_NAMES`).
//!
//! `BENCH_LINES` (default 400) scales the text down for a quick run.
//!
//! `#[ignore]`d, run explicitly with `--release`:
//! `cargo test -p engine-render --test editor_bench --release -- --ignored --nocapture`.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use engine_core::{
    CellColor, FitContent, InputEvent, Key, NodeId, NodeKind, PaintProperties, PropValue,
    ScrollDelta, ScrollProp, Show, TerminalCell, TerminalState, TextAlign, TextFieldState,
    TextState, Tree,
};
use engine_render::{
    Damage, DamageStats, FontSpec, MONOSPACE_FONT_FAMILY, TerminalCounters, TextCounters,
    TextPlacement, TextRenderer, WindowRenderer,
};
use peniko::Color;
use peniko::kurbo::Point;
use taffy::prelude::{AvailableSpace, FlexWrap, Size, Style, length};

mod support;

thread_local! {
    static ALLOCS: Cell<u64> = const { Cell::new(0) };
    static ALLOC_BYTES: Cell<u64> = const { Cell::new(0) };
}

/// The system allocator, counting the calls and bytes of the thread that makes them: the
/// scenarios run on the test's thread, and the GPU driver's own threads do not count.
struct Counting;

fn count_alloc(bytes: usize) {
    let _ = ALLOCS.try_with(|c| c.set(c.get() + 1));
    let _ = ALLOC_BYTES.try_with(|c| c.set(c.get() + bytes as u64));
}

// SAFETY: every method forwards to `System` with the same arguments; the counting touches only
// const-initialized thread-locals, which never allocate.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        count_alloc(layout.size());
        unsafe { System.alloc(layout) }
    }
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        count_alloc(layout.size());
        unsafe { System.alloc_zeroed(layout) }
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        count_alloc(new_size);
        unsafe { System.realloc(ptr, layout, new_size) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

/// Allocations (calls, bytes) this thread has made so far.
fn allocated() -> (u64, u64) {
    (ALLOCS.with(Cell::get), ALLOC_BYTES.with(Cell::get))
}

/// Allocations of one part of a scenario.
#[derive(Default, Clone, Copy)]
struct Allocs {
    calls: u64,
    bytes: u64,
}

impl Allocs {
    fn since(before: (u64, u64)) -> Self {
        let now = allocated();
        Self {
            calls: now.0 - before.0,
            bytes: now.1 - before.1,
        }
    }
}

impl std::ops::AddAssign for Allocs {
    fn add_assign(&mut self, other: Self) {
        self.calls += other.calls;
        self.bytes += other.bytes;
    }
}

/// The parts of the event step `Rig::event_parts` tells apart: the tree's `dispatch` of the input,
/// the follow step's `follow_caret`, `field_content_extent` and `field_caret_rect`, and what it
/// does with their answers (the tree's scroll and extent).
const EVENT_PARTS: [&str; 5] = [
    "dispatch",
    "follow_caret",
    "content_extent",
    "caret_rect",
    "follow_set",
];

const WIDTH: u16 = 1100;
const HEIGHT: u16 = 700;
const COLUMNS: usize = 60;
/// The columns of a line of `Rig::long_lines`: wider than the input, so that it scrolls sideways.
const LONG_COLUMNS: usize = 240;
/// The columns `source` makes a line of: `COLUMNS`, or `LONG_COLUMNS` while `Rig::long_lines` builds.
static LINE_COLUMNS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(COLUMNS);
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
/// The input's width when a background tree sits to its right.
const FIELD_WIDTH: f32 = 700.0;
const FRAME: Duration = Duration::from_millis(16);
/// The terminal grid of `terminal_output`.
const TERM_COLS: u16 = 120;
const TERM_ROWS: u16 = 40;
/// Frames of `terminal_output`'s output phase and idle phase.
const TERM_OUTPUT_FRAMES: usize = 200;
const TERM_IDLE_FRAMES: usize = 50;

/// A small deterministic generator (the same text on every run and machine).
struct Lcg(u64);

impl Lcg {
    fn next(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        self.0 >> 33
    }
}

/// `lines` lines of words of 2 to 8 letters up to `COLUMNS` columns, and one syntax span per word.
fn source(lines: usize) -> (String, Vec<(std::ops::Range<usize>, Color)>) {
    let palette = [
        Color::from_rgba8(0xE0, 0x6C, 0x75, 0xFF),
        Color::from_rgba8(0x98, 0xC3, 0x79, 0xFF),
        Color::from_rgba8(0x61, 0xAF, 0xEF, 0xFF),
        Color::from_rgba8(0xC6, 0x78, 0xDD, 0xFF),
    ];
    let mut rng = Lcg(0x5EED);
    let mut text = String::new();
    let mut spans = Vec::new();
    for line in 0..lines {
        if line > 0 {
            text.push('\n');
        }
        let mut column = 0;
        loop {
            let len = 2 + (rng.next() % 7) as usize;
            if column + len > LINE_COLUMNS.load(std::sync::atomic::Ordering::Relaxed) {
                break;
            }
            if column > 0 {
                text.push(' ');
                column += 1;
            }
            let start = text.len();
            for _ in 0..len {
                text.push((b'a' + (rng.next() % 26) as u8) as char);
            }
            column += len;
            spans.push((start..text.len(), palette[(rng.next() % 4) as usize]));
        }
    }
    (text, spans)
}

/// One row of terminal output: ten words of nine letters, each followed by a space, then blank
/// cells to the end of the row. The words take four colors in turn (so neighbors always differ),
/// the spaces and the blanks the default ink: 20 runs of one ink a row (10 words, 9 spaces
/// between them, and the last space with the blanks after it).
fn terminal_line(rng: &mut Lcg, row: &mut [TerminalCell]) {
    for (i, cell) in row.iter_mut().enumerate() {
        *cell = TerminalCell::blank();
        if i < 100 && i % 10 < 9 {
            cell.ch = (b'a' + (rng.next() % 26) as u8) as char;
            cell.fg = CellColor::Indexed(1 + (i / 10 % 4) as u8);
        }
    }
}

/// What a busy window holds besides its editor, to the right of it, about 2000 nodes:
///
/// - a clipping container of 1000 small boxes and a scroll view of 600 rows, both of which a point
///   outside them need not enter;
/// - a plain container of 400 boxes, which may be overflowed by its boxes, so every walk that
///   reaches it enters all of them.
fn add_background(tree: &mut Tree, root: NodeId) {
    let look = |clip: bool| {
        let mut paint = PaintProperties::new(Color::from_rgba8(0x30, 0x30, 0x38, 0xFF), 0.0, 1.0);
        paint.clip_children = clip;
        paint
    };
    let boxed = |tree: &mut Tree, parent: NodeId, x: f32, y: f32, w: f32, h: f32| {
        let id = tree.insert(
            NodeKind::Rect,
            support::placed(x, y, w, h),
            PaintProperties::new(Color::from_rgba8(0x55, 0x66, 0xAA, 0xFF), 0.0, 1.0),
        );
        tree.add_child(parent, id);
    };
    let left = FIELD_WIDTH + 40.0;
    let width = f32::from(WIDTH) - left - 20.0;

    let clipped = tree.insert(
        NodeKind::Container,
        support::placed(left, 20.0, width, 200.0),
        look(true),
    );
    tree.add_child(root, clipped);
    for i in 0..1000_u32 {
        boxed(
            tree,
            clipped,
            (i % 40 * 8) as f32,
            (i / 40 * 8) as f32,
            6.0,
            6.0,
        );
    }

    let scroller = tree.insert(
        NodeKind::ScrollView(engine_core::ScrollViewState::new(false)),
        support::placed(left, 240.0, width, 240.0),
        look(false),
    );
    tree.add_child(root, scroller);
    for i in 0..600_u32 {
        boxed(tree, scroller, 0.0, (i * 20) as f32, width, 18.0);
    }

    let plain = tree.insert(
        NodeKind::Container,
        support::placed(left, 500.0, width, 180.0),
        look(false),
    );
    tree.add_child(root, plain);
    for i in 0..400_u32 {
        boxed(
            tree,
            plain,
            (i % 20 * 8) as f32,
            (i / 20 * 8) as f32,
            6.0,
            6.0,
        );
    }
}

/// One window: the input, its renderer, and a stand-in swapchain image.
struct Rig<'a> {
    device: &'a wgpu::Device,
    queue: &'a wgpu::Queue,
    renderer: WindowRenderer,
    image: wgpu::Texture,
    view: wgpu::TextureView,
    tree: Tree,
    root: NodeId,
    field: NodeId,
    start: Instant,
    frames: u32,
    /// Where the last frame's time went: layout, prepare, draw (build and submit), poll.
    split: [Duration; 4],
    /// The allocations `prepare` and `draw` (build and submit) made over all the frames so far.
    phase_allocs: [Allocs; 2],
    /// The allocations of the parts of the event step over all the steps so far, by `EVENT_PARTS`.
    event_parts: [Allocs; 5],
    /// The nanoseconds of the same parts.
    event_ns: [u64; 5],
    /// The damage rects the frames so far had (a full damage counts as one) and how many of them
    /// were full damage.
    damage_rects: u64,
    full_frames: u32,
    /// What layout is asked for: the window's size, which `editor_resize` changes.
    available: (f32, f32),
}

/// What a scenario measured.
#[derive(Default)]
struct Measured {
    frames: u32,
    counters: TextCounters,
    damage: f64,
    /// The damage rects of the frames (a full damage is one) and the frames that were full damage.
    damage_rects: u64,
    full_frames: u32,
    /// The damage tracker's counts before and after the frames (`DamageStats`).
    stats: (DamageStats, DamageStats),
    /// The input and the follow step, then the frame.
    event_allocs: Allocs,
    frame_allocs: Allocs,
    /// Of the frame's allocations, those of `prepare` (the damage walk) and of `draw`.
    prepare_allocs: Allocs,
    draw_allocs: Allocs,
    event_times: Vec<Duration>,
    frame_times: Vec<Duration>,
    /// `Rig::split` of each frame, and the nanoseconds the row hashes and the chunk shaping took
    /// over all of them.
    splits: Vec<[Duration; 4]>,
    phase_ns: (u64, u64),
    /// Bytes the phases of `PHASE_NAMES` allocated (`TextRenderer::phase_bytes`): the damage
    /// phases, and the parts of shaping a text as chunks.
    phase_bytes: [u64; engine_render::PHASE_SLOTS],
    /// How many allocations they made (`TextRenderer::phase_allocs`).
    phase_allocs: [u64; engine_render::PHASE_SLOTS],
    /// The allocations of the event step's parts (`EVENT_PARTS`).
    event_parts: [Allocs; 5],
    /// The nanoseconds of the event step's parts, those of the text renderer's phases
    /// (`PHASE_NAMES`) and its counts (`PHASE_COUNT_NAMES`).
    event_ns: [u64; 5],
    phase_ns_by: [u64; engine_render::PHASE_SLOTS],
    phase_counts: [u64; engine_render::PHASE_COUNT_SLOTS],
}

impl<'a> Rig<'a> {
    fn new(device: &'a wgpu::Device, queue: &'a wgpu::Queue, lines: usize) -> Self {
        Self::build(device, queue, lines, false, false)
    }

    /// The same window with the input narrowed to the left, a background tree of about 2000
    /// nodes to its right (`add_background`), and undo history on in the input.
    fn with_background(device: &'a wgpu::Device, queue: &'a wgpu::Queue, lines: usize) -> Self {
        Self::build(device, queue, lines, true, true)
    }

    /// The window of `new`, its input colored by 2000 `style_spans` (the words' spans of
    /// `source`, every fifth with a `font_size`, every seventh bold) and no `syntax_spans`: the
    /// workload of a rich-text editor. The setup frames run again, so none of it is measured.
    fn with_style_spans(device: &'a wgpu::Device, queue: &'a wgpu::Queue, lines: usize) -> Self {
        let mut rig = Self::new(device, queue, lines);
        if let NodeKind::TextField(state) = &mut rig.tree.get_mut(rig.field).unwrap().kind {
            let words = std::mem::take(&mut state.syntax_spans);
            state.edit_hooks(|hooks| {
                hooks.style_spans = words
                    .into_iter()
                    .take(2000)
                    .enumerate()
                    .map(|(i, (range, color))| engine_core::FieldSpan {
                        range,
                        color: Some(color),
                        weight: (i % 7 == 0).then_some(700.0),
                        font_size: (i % 5 == 0).then_some(18.0),
                        ..engine_core::FieldSpan::default()
                    })
                    .collect();
            });
        }
        rig.follow();
        rig.frame();
        rig.frame();
        rig
    }

    /// The window of `with_background` with one more node that paints from other nodes or the
    /// clock, far from the input: a backdrop blur (`special == "backdrop"`) or a still shader
    /// (`"shader"`). The damage tracker cannot judge such a tree from the changed nodes alone,
    /// so every frame is a full walk (renderer audit R2). The setup frames run again.
    fn with_special(
        device: &'a wgpu::Device,
        queue: &'a wgpu::Queue,
        lines: usize,
        special: &str,
    ) -> Self {
        let mut rig = Self::with_background(device, queue, lines);
        let node = rig.tree.insert(
            NodeKind::Rect,
            support::placed(
                f32::from(WIDTH) - 160.0,
                f32::from(HEIGHT) - 60.0,
                140.0,
                40.0,
            ),
            PaintProperties::new(Color::from_rgba8(0x55, 0x66, 0xAA, 0xC0), 0.0, 1.0),
        );
        rig.tree.add_child(rig.root, node);
        match special {
            "backdrop" => {
                rig.tree.get_mut(node).unwrap().paint.backdrop_blur =
                    engine_core::Animated::new(8.0);
            }
            "shader" => {
                // A shader that does not move: it needs a full walk, not a frame a tick.
                rig.tree.get_mut(node).unwrap().shader = Some(
                    engine_core::Shader::new(
                        "fn shade(p: Pixel) -> vec4<f32> {\n    return vec4<f32>(p.uv.x, p.uv.y, 0.6, 1.0);\n}\n"
                            .into(),
                        vec![],
                        vec![],
                        engine_core::ShaderMode::Fill,
                        false,
                    )
                    .expect("valid"),
                );
            }
            other => panic!("unknown special node {other}"),
        }
        rig.layout();
        rig.follow();
        rig.frame();
        rig.frame();
        rig
    }

    /// The window of `new` with the input's lines not wrapped (each laid out whole; the box clips
    /// it, as a code editor's does): the plain input the damage tracker judges by its rows. The
    /// setup frames run again, so none of it is measured.
    fn unwrapped(device: &'a wgpu::Device, queue: &'a wgpu::Queue, lines: usize) -> Self {
        let mut rig = Self::new(device, queue, lines);
        if let NodeKind::TextField(state) = &mut rig.tree.get_mut(rig.field).unwrap().kind {
            state.wrap = Some(false);
        }
        rig.layout();
        rig.follow();
        rig.frame();
        rig.frame();
        rig
    }

    /// The window of `unwrapped` with each line `LONG_COLUMNS` columns wide, wider than the input:
    /// the input a code editor scrolls sideways. The setup frames run again.
    fn long_lines(device: &'a wgpu::Device, queue: &'a wgpu::Queue, lines: usize) -> Self {
        LINE_COLUMNS.store(LONG_COLUMNS, std::sync::atomic::Ordering::Relaxed);
        let rig = Self::unwrapped(device, queue, lines);
        LINE_COLUMNS.store(COLUMNS, std::sync::atomic::Ordering::Relaxed);
        rig
    }

    /// A window holding one terminal grid of `TERM_COLS` x `TERM_ROWS` cells, full of colored
    /// words (`terminal_line`), focused. `field` is the terminal.
    fn terminal(device: &'a wgpu::Device, queue: &'a wgpu::Queue) -> Self {
        let mut tree = Tree::new();
        let root = tree.insert(
            NodeKind::Container,
            Style {
                size: Size {
                    width: length(f32::from(WIDTH)),
                    height: length(f32::from(HEIGHT)),
                },
                ..Default::default()
            },
            PaintProperties::new(Color::from_rgba8(0x1C, 0x1B, 0x1F, 0xFF), 0.0, 1.0),
        );
        let mut state = TerminalState::new(TERM_COLS, TERM_ROWS, MONOSPACE_FONT_FAMILY, 12.0);
        let mut rng = Lcg(0x7E57);
        let columns = usize::from(TERM_COLS);
        for row in state.cells.chunks_exact_mut(columns) {
            terminal_line(&mut rng, row);
        }
        state.cursor_row = TERM_ROWS - 1;
        let terminal = tree.insert(
            NodeKind::Terminal(Box::new(state)),
            support::placed(
                10.0,
                10.0,
                f32::from(WIDTH) - 20.0,
                f32::from(HEIGHT) - 20.0,
            ),
            PaintProperties::new(Color::from_rgba8(0x25, 0x24, 0x29, 0xFF), 0.0, 1.0),
        );
        tree.add_child(root, terminal);
        tree.set_focus_to(terminal);
        Self::assemble(device, queue, tree, root, terminal)
    }

    /// A window holding one single-line text input, 28 pixels tall and as wide as the window
    /// less its margins, focused. `field` is the input.
    fn single_line(device: &'a wgpu::Device, queue: &'a wgpu::Queue) -> Self {
        let mut tree = Tree::new();
        let root = tree.insert(
            NodeKind::Container,
            Style {
                size: Size {
                    width: length(f32::from(WIDTH)),
                    height: length(f32::from(HEIGHT)),
                },
                ..Default::default()
            },
            PaintProperties::new(Color::from_rgba8(0x1C, 0x1B, 0x1F, 0xFF), 0.0, 1.0),
        );
        let mut state = TextFieldState::new("let answer = 42;", "Roboto", 400.0, 14.0);
        state.text_tint = engine_core::Animated::new(Color::from_rgba8(0xEE, 0xEE, 0xEE, 0xFF));
        state.cursor = 4;
        let field = tree.insert(
            NodeKind::TextField(Box::new(state)),
            support::placed(20.0, 20.0, f32::from(WIDTH) - 40.0, 28.0),
            PaintProperties::new(Color::from_rgba8(0x25, 0x24, 0x29, 0xFF), 0.0, 1.0),
        );
        tree.add_child(root, field);
        tree.set_focus_to(field);
        Self::assemble(device, queue, tree, root, field)
    }

    fn build(
        device: &'a wgpu::Device,
        queue: &'a wgpu::Queue,
        lines: usize,
        background: bool,
        history: bool,
    ) -> Self {
        let mut tree = Tree::new();
        let root = tree.insert(
            NodeKind::Container,
            Style {
                size: Size {
                    width: length(f32::from(WIDTH)),
                    height: length(f32::from(HEIGHT)),
                },
                ..Default::default()
            },
            PaintProperties::new(Color::from_rgba8(0x1C, 0x1B, 0x1F, 0xFF), 0.0, 1.0),
        );
        let (content, spans) = source(lines);
        let middle = content
            .match_indices('\n')
            .nth(lines / 2)
            .map_or(0, |(at, _)| at + 1);
        let mut state = TextFieldState::new(content, "Roboto", 400.0, 14.0);
        state.multiline = true;
        state.wrap = Some(true);
        state.text_tint = engine_core::Animated::new(Color::from_rgba8(0xEE, 0xEE, 0xEE, 0xFF));
        state.syntax_spans = spans;
        state.cursor = middle;
        // A real editor has undo; it must not make a pointer move cost more.
        state.set_history(history);
        state.bar.settings.set(
            ScrollProp::Show,
            Some(PropValue::Choice(Show::Always.index())),
        );
        let field = tree.insert(
            NodeKind::TextField(Box::new(state)),
            support::placed(
                20.0,
                20.0,
                if background {
                    FIELD_WIDTH
                } else {
                    f32::from(WIDTH) - 40.0
                },
                f32::from(HEIGHT) - 40.0,
            ),
            PaintProperties::new(Color::from_rgba8(0x25, 0x24, 0x29, 0xFF), 0.0, 1.0),
        );
        tree.add_child(root, field);
        if background {
            // After the input, so painted over it, and tested before it.
            add_background(&mut tree, root);
        }
        tree.set_focus_to(field);
        Self::assemble(device, queue, tree, root, field)
    }

    /// The window round `tree`: a renderer, a stand-in swapchain image, the setup frames.
    fn assemble(
        device: &'a wgpu::Device,
        queue: &'a wgpu::Queue,
        tree: Tree,
        root: NodeId,
        field: NodeId,
    ) -> Self {
        let image = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("editor bench swapchain image"),
            size: wgpu::Extent3d {
                width: u32::from(WIDTH),
                height: u32::from(HEIGHT),
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: FORMAT,
            usage: wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let view = image.create_view(&wgpu::TextureViewDescriptor::default());
        let renderer = WindowRenderer::new(
            device,
            queue,
            FORMAT,
            u32::from(WIDTH),
            u32::from(HEIGHT),
            true,
        );
        let mut rig = Self {
            device,
            queue,
            renderer,
            image,
            view,
            tree,
            root,
            field,
            start: Instant::now(),
            frames: 0,
            split: [Duration::ZERO; 4],
            phase_allocs: [Allocs::default(); 2],
            event_parts: [Allocs::default(); 5],
            event_ns: [0; 5],
            damage_rects: 0,
            full_frames: 0,
            available: (f32::from(WIDTH), f32::from(HEIGHT)),
        };
        // Layout, the follow step (the caret into view, the bar's extent) and two frames: the
        // first is a full draw, and nothing of the setup is in a scenario's numbers.
        rig.layout();
        rig.follow();
        rig.frame();
        rig.frame();
        rig
    }

    fn now(&self) -> Instant {
        self.start + FRAME * self.frames
    }

    fn layout(&mut self) {
        self.tree.compute_layout(
            self.root,
            Size {
                width: AvailableSpace::Definite(self.available.0),
                height: AvailableSpace::Definite(self.available.1),
            },
        );
    }

    /// What the window does after an event and before a frame (`follow_fields`, then the IME's
    /// caret rect): the caret into view, the scrollbar's extent, the caret's box.
    fn follow(&mut self) {
        // The window asks the tree which inputs need following, and follows those.
        for id in self.tree.shaped_fields() {
            self.follow_field(id);
        }
    }

    fn follow_field(&mut self, id: NodeId) {
        let layout = self.tree.layout(id);
        let viewport = (layout.size.width, layout.size.height);
        let at = TextPlacement {
            x: 0.0,
            y: 0.0,
            max_width: viewport.0,
            color: Color::TRANSPARENT,
            box_height: Some(viewport.1),
        };
        let (scroll, extent) = {
            let NodeKind::TextField(state) = &self.tree.get(id).unwrap().kind else {
                unreachable!()
            };
            let text = self.renderer.text();
            let (before, started) = (allocated(), Instant::now());
            let scroll = text.follow_caret(state, viewport);
            self.event_parts[1] += Allocs::since(before);
            self.event_ns[1] += started.elapsed().as_nanos() as u64;
            let (before, started) = (allocated(), Instant::now());
            let extent = text.field_content_extent(state, viewport);
            self.event_parts[2] += Allocs::since(before);
            self.event_ns[2] += started.elapsed().as_nanos() as u64;
            let (before, started) = (allocated(), Instant::now());
            text.field_caret_rect(state, at);
            self.event_parts[3] += Allocs::since(before);
            self.event_ns[3] += started.elapsed().as_nanos() as u64;
            (scroll, extent)
        };
        let (before, started) = (allocated(), Instant::now());
        if let Some((horizontal, vertical, stamp)) = scroll {
            self.tree
                .set_text_field_scroll(id, horizontal, vertical, stamp);
        }
        if let Some((extent, stamp)) = extent {
            self.tree.set_text_field_extent(id, extent, stamp);
        }
        self.event_parts[4] += Allocs::since(before);
        self.event_ns[4] += started.elapsed().as_nanos() as u64;
    }

    /// One frame as the app runs it, returning the damaged part of the window.
    fn frame(&mut self) -> f64 {
        self.frames += 1;
        self.tree.tick_all(self.now());
        let started = Instant::now();
        self.layout();
        let laid_out = started.elapsed();
        let (width, height) = (WIDTH, HEIGHT);
        let started = Instant::now();
        let before_prepare = allocated();
        let damage = self.renderer.prepare(
            &self.tree,
            self.root,
            width,
            height,
            true,
            self.device,
            self.queue,
        );
        let prepared = started.elapsed();
        self.phase_allocs[0] += Allocs::since(before_prepare);
        let (mut drawn, mut polled) = (Duration::ZERO, Duration::ZERO);
        self.damage_rects += match &damage {
            Damage::None => 0,
            Damage::Full => 1,
            Damage::Rects(rects) => rects.len() as u64,
        };
        self.full_frames += u32::from(matches!(damage, Damage::Full));
        let fraction = match &damage {
            Damage::None => 0.0,
            Damage::Full => 1.0,
            Damage::Rects(rects) => {
                rects.iter().map(|r| r.area()).sum::<f64>() / (f64::from(WIDTH) * f64::from(HEIGHT))
            }
        };
        if !matches!(damage, Damage::None) {
            let started = Instant::now();
            let before_draw = allocated();
            let mut encoder = self
                .device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
            self.renderer.draw(
                &self.tree,
                self.root,
                width,
                height,
                &damage,
                self.device,
                self.queue,
                &mut encoder,
                &self.image,
                &self.view,
            );
            self.queue.submit([encoder.finish()]);
            self.phase_allocs[1] += Allocs::since(before_draw);
            drawn = started.elapsed();
            let started = Instant::now();
            self.device
                .poll(wgpu::PollType::wait_indefinitely())
                .expect("device poll failed");
            polled = started.elapsed();
        }
        self.split = [laid_out, prepared, drawn, polled];
        fraction
    }

    /// `moves` pointer moves across the input, each asking for hit testing the way the window
    /// does: the listener target before `Tree::dispatch`, then (inside it) hover, then the text
    /// cursor and the pointer shape.
    fn pointer(&mut self, moves: usize) -> PointerMeasured {
        let tree = &mut self.tree;
        let before = (
            tree.hit_test_walks(),
            tree.hit_test_reused(),
            tree.hit_test_visits(),
        );
        for i in 0..moves {
            let position = Point::new(
                30.0 + ((i * 7) % 680) as f64,
                30.0 + ((i * 13) % 640) as f64,
            );
            let target = tree.hit_test_input(self.root, position);
            let now = self.start + FRAME * self.frames;
            tree.dispatch(self.root, InputEvent::PointerMoved { position }, now);
            let text_cursor = tree.hit_test_local(self.root, position).map(|hit| hit.0);
            let shape = tree.hit_test(self.root, position);
            assert_eq!(target, Some(self.field), "move {i}: over the input");
            assert_eq!(text_cursor, target);
            assert_eq!(shape, target);
        }
        PointerMeasured {
            moves,
            nodes: tree.node_count(),
            walks: tree.hit_test_walks() - before.0,
            reused: tree.hit_test_reused() - before.1,
            visits: tree.hit_test_visits() - before.2,
        }
    }

    /// What a selection drag, a double click and Home ask of the text renderer for one step:
    /// the byte under the pointer, the word under it and the row's start. They take the input's
    /// state and a placement and build or reuse a layout of the whole text.
    fn drag_step(&mut self, i: usize) {
        let layout = self.tree.layout(self.field);
        let viewport = (layout.size.width, layout.size.height);
        let at = TextPlacement {
            x: 0.0,
            y: 0.0,
            max_width: viewport.0,
            color: Color::TRANSPARENT,
            box_height: Some(viewport.1),
        };
        let point = Point::new(
            20.0 + ((i * 11) % 600) as f64,
            20.0 + ((i * 17) % 600) as f64,
        );
        let NodeKind::TextField(state) = &self.tree.get(self.field).unwrap().kind else {
            unreachable!()
        };
        let text = self.renderer.text();
        text.hit_test_position(state, at, point);
        text.field_unit_at(state, at, point);
        text.field_rows(state, viewport, engine_core::RowQuery::Start);
    }

    fn dispatch(&mut self, event: InputEvent) {
        let now = self.now();
        let (before, started) = (allocated(), Instant::now());
        self.tree.dispatch(self.root, event, now);
        self.event_parts[0] += Allocs::since(before);
        self.event_ns[0] += started.elapsed().as_nanos() as u64;
    }

    /// How shown the input's scrollbar is now (1 shown, 0 faded out) and where it is going.
    fn bar_shown(&self) -> (f64, f64) {
        let NodeKind::TextField(state) = &self.tree.get(self.field).unwrap().kind else {
            unreachable!()
        };
        (state.bar.shown.current, *state.bar.shown.target())
    }

    /// Makes the bar auto-hide: it hides `hide_ms` after the last scroll and fades out over
    /// `fade_ms`. Two frames past the change.
    fn auto_hide(&mut self, hide_ms: f64, fade_ms: f64) {
        if let NodeKind::TextField(state) = &mut self.tree.get_mut(self.field).unwrap().kind {
            let settings = &mut state.bar.settings;
            settings.set(
                ScrollProp::Show,
                Some(PropValue::Choice(Show::AutoHide.index())),
            );
            settings.set_number(ScrollProp::HideDelay, Some(hide_ms));
            settings.set_number(ScrollProp::FadeOut, Some(fade_ms));
        }
        self.follow();
        self.frame();
        self.frame();
    }

    /// `measure`, with the terminal paint's counters.
    fn measure_terminal(
        &mut self,
        steps: usize,
        step: impl FnMut(&mut Self, usize),
    ) -> TerminalMeasured {
        let terminal = self.renderer.text().terminal_counters();
        let measured = self.measure(steps, step);
        let after = self.renderer.text().terminal_counters();
        TerminalMeasured {
            frames: measured.frames,
            text: measured.counters,
            terminal: TerminalCounters {
                run_strings: after.run_strings - terminal.run_strings,
                color_lookups: after.color_lookups - terminal.color_lookups,
            },
            damage: measured.damage,
        }
    }

    /// Runs `steps` frames, each after `step(rig, i)` (the input), and the follow step; returns
    /// what the text renderer counted and the damage, over those frames only.
    fn measure(&mut self, steps: usize, mut step: impl FnMut(&mut Self, usize)) -> Measured {
        let before = self.renderer.text().counters();
        let mut damage = 0.0;
        let (mut event_allocs, mut frame_allocs) = (Allocs::default(), Allocs::default());
        let (mut event_times, mut frame_times) = (Vec::new(), Vec::new());
        let mut splits = Vec::new();
        self.renderer.text().set_alloc_probe(allocated);
        let phases = self.renderer.text().phase_ns();
        let bytes_before = self.renderer.text().phase_bytes();
        let calls_before = self.renderer.text().phase_allocs();
        let phase_allocs = self.phase_allocs;
        let parts_before = self.event_parts;
        let ns_before = self.event_ns;
        let by_before = self.renderer.text().phase_nanos();
        let counts_before = self.renderer.text().phase_counts();
        let (rects_before, full_before) = (self.damage_rects, self.full_frames);
        let stats_before = self.renderer.damage_stats();
        for i in 0..steps {
            let (started, before_event) = (Instant::now(), allocated());
            step(self, i);
            self.follow();
            event_allocs += Allocs::since(before_event);
            event_times.push(started.elapsed());
            let (started, before_frame) = (Instant::now(), allocated());
            damage += self.frame();
            frame_allocs += Allocs::since(before_frame);
            frame_times.push(started.elapsed());
            splits.push(self.split);
        }
        let after_phases = self.renderer.text().phase_ns();
        let bytes_after = self.renderer.text().phase_bytes();
        let calls_after = self.renderer.text().phase_allocs();
        let by_after = self.renderer.text().phase_nanos();
        let counts_after = self.renderer.text().phase_counts();
        let after = self.renderer.text().counters();
        Measured {
            event_allocs,
            frame_allocs,
            prepare_allocs: Allocs {
                calls: self.phase_allocs[0].calls - phase_allocs[0].calls,
                bytes: self.phase_allocs[0].bytes - phase_allocs[0].bytes,
            },
            draw_allocs: Allocs {
                calls: self.phase_allocs[1].calls - phase_allocs[1].calls,
                bytes: self.phase_allocs[1].bytes - phase_allocs[1].bytes,
            },
            event_times,
            frame_times,
            splits,
            phase_ns: (after_phases.0 - phases.0, after_phases.1 - phases.1),
            phase_bytes: std::array::from_fn(|i| bytes_after[i] - bytes_before[i]),
            phase_allocs: std::array::from_fn(|i| calls_after[i] - calls_before[i]),
            event_ns: std::array::from_fn(|i| self.event_ns[i] - ns_before[i]),
            phase_ns_by: std::array::from_fn(|i| by_after[i] - by_before[i]),
            phase_counts: std::array::from_fn(|i| counts_after[i] - counts_before[i]),
            event_parts: std::array::from_fn(|i| Allocs {
                calls: self.event_parts[i].calls - parts_before[i].calls,
                bytes: self.event_parts[i].bytes - parts_before[i].bytes,
            }),
            frames: u32::try_from(steps).unwrap(),
            counters: TextCounters {
                paint_shapes: after.paint_shapes - before.paint_shapes,
                field_shapes: after.field_shapes - before.field_shapes,
                field_memo_hits: after.field_memo_hits - before.field_memo_hits,
                field_builds: after.field_builds - before.field_builds,
                shaped_bytes: after.shaped_bytes - before.shaped_bytes,
                glyphs_emitted: after.glyphs_emitted - before.glyphs_emitted,
                rows_emitted: after.rows_emitted - before.rows_emitted,
                runs_emitted: after.runs_emitted - before.runs_emitted,
                display_span_maps: after.display_span_maps - before.display_span_maps,
                stamp_hash_bytes: after.stamp_hash_bytes - before.stamp_hash_bytes,
                measure_calls: after.measure_calls - before.measure_calls,
                measure_shapes: after.measure_shapes - before.measure_shapes,
                measure_hits: after.measure_hits - before.measure_hits,
                selection_rect_tests: after.selection_rect_tests - before.selection_rect_tests,
            },
            damage,
            damage_rects: self.damage_rects - rects_before,
            full_frames: self.full_frames - full_before,
            stats: (stats_before, self.renderer.damage_stats()),
        }
    }
}

/// What `editor_pointer` counted.
struct PointerMeasured {
    moves: usize,
    nodes: usize,
    walks: u64,
    reused: u64,
    visits: u64,
}

fn report_pointer(m: &PointerMeasured) {
    let per = |n: u64| n as f64 / m.moves as f64;
    println!("BENCH editor_pointer moves {}", m.moves);
    println!("BENCH editor_pointer nodes {}", m.nodes);
    println!(
        "BENCH editor_pointer hit_tests_per_move {:.3}",
        per(m.walks)
    );
    println!(
        "BENCH editor_pointer hit_reused_per_move {:.3}",
        per(m.reused)
    );
    println!(
        "BENCH editor_pointer hit_visits_per_move {:.1}",
        per(m.visits)
    );
}

fn report(scenario: &str, m: &Measured) {
    let frames = f64::from(m.frames);
    let c = &m.counters;
    let per = |n: u64| n as f64 / frames;
    let line = |metric: &str, value: String| println!("BENCH {scenario} {metric} {value}");
    line("frames", m.frames.to_string());
    line(
        "shapes_per_frame",
        format!("{:.3}", per(c.paint_shapes + c.field_builds)),
    );
    line(
        "paint_shapes_per_frame",
        format!("{:.3}", per(c.paint_shapes)),
    );
    line(
        "field_builds_per_frame",
        format!("{:.3}", per(c.field_builds)),
    );
    line("memo_hits", c.field_memo_hits.to_string());
    line(
        "glyphs_emitted_per_frame",
        format!("{:.1}", per(c.glyphs_emitted)),
    );
    line(
        "rows_emitted_per_frame",
        format!("{:.1}", per(c.rows_emitted)),
    );
    line(
        "runs_emitted_per_frame",
        format!("{:.1}", per(c.runs_emitted)),
    );
    line(
        "display_span_maps_per_frame",
        format!("{:.1}", per(c.display_span_maps)),
    );
    line(
        "shaped_bytes_per_frame",
        format!("{:.1}", per(c.shaped_bytes)),
    );
    line(
        "damage_area_fraction_per_frame",
        format!("{:.5}", m.damage / frames),
    );
    line(
        "damage_rects_per_frame",
        format!("{:.2}", m.damage_rects as f64 / frames),
    );
    line("full_damage_frames", m.full_frames.to_string());
    // R1e: what became of the scrolls of a text input (printed where there were any).
    let (was, now) = m.stats;
    let shifts = [
        ("field_shifts", now.field_shifts - was.field_shifts),
        ("shift_declined_axis", now.declined_axis - was.declined_axis),
        ("shift_declined_rows", now.declined_rows - was.declined_rows),
        (
            "shift_declined_whole",
            now.declined_whole - was.declined_whole,
        ),
        ("shift_declined_kept", now.declined_kept - was.declined_kept),
        (
            "shift_over_rects",
            now.shift_over_rects - was.shift_over_rects,
        ),
        (
            "field_shift_full",
            now.field_shift_full - was.field_shift_full,
        ),
    ];
    if shifts.iter().any(|(_, n)| *n > 0) {
        for (name, n) in shifts {
            line(name, n.to_string());
        }
    }
    // What the Full frames of the shifts were made of, per such shift (`DamageStats`).
    let fulls = now.field_shift_full - was.field_shift_full;
    if fulls > 0 {
        let each = fulls as f64;
        line(
            "field_shift_full_area_fraction",
            format!(
                "{:.4}",
                (now.field_shift_full_area - was.field_shift_full_area) as f64 / 1e6 / each
            ),
        );
        line(
            "field_shift_full_rects",
            format!(
                "{:.2}",
                (now.field_shift_full_rects - was.field_shift_full_rects) as f64 / each
            ),
        );
    }
    let (e, f) = (m.event_allocs, m.frame_allocs);
    line("allocs_per_frame", format!("{:.1}", per(e.calls + f.calls)));
    line(
        "alloc_bytes_per_frame",
        format!("{:.1}", per(e.bytes + f.bytes)),
    );
    line("allocs_event_per_frame", format!("{:.1}", per(e.calls)));
    line("allocs_paint_per_frame", format!("{:.1}", per(f.calls)));
    line(
        "allocs_prepare_per_frame",
        format!("{:.1}", per(m.prepare_allocs.calls)),
    );
    line(
        "allocs_draw_per_frame",
        format!("{:.1}", per(m.draw_allocs.calls)),
    );
    // Where the event step's bytes went (what the parts do not take is the rig's own and the
    // follow step's loop over the tree).
    for (name, part) in EVENT_PARTS.iter().zip(m.event_parts) {
        line(
            &format!("alloc_bytes_event_{name}_per_frame"),
            format!("{:.1}", per(part.bytes)),
        );
    }
    // The bytes of each phase (the frame's others are its layout and poll: paint less prepare and
    // draw).
    for (name, bytes) in [
        ("alloc_bytes_event_per_frame", e.bytes),
        ("alloc_bytes_paint_per_frame", f.bytes),
        ("alloc_bytes_prepare_per_frame", m.prepare_allocs.bytes),
        ("alloc_bytes_draw_per_frame", m.draw_allocs.bytes),
    ] {
        line(name, format!("{:.1}", per(bytes)));
    }
    if m.phase_bytes.iter().any(|bytes| *bytes > 0) {
        for (name, bytes) in engine_render::PHASE_NAMES.iter().zip(m.phase_bytes) {
            line(
                &format!("alloc_bytes_{name}_per_frame"),
                format!("{:.1}", per(bytes)),
            );
        }
    }
    if m.phase_allocs.iter().any(|calls| *calls > 0) {
        for (name, calls) in engine_render::PHASE_NAMES.iter().zip(m.phase_allocs) {
            line(
                &format!("alloc_calls_{name}_per_frame"),
                format!("{:.1}", per(calls)),
            );
        }
    }
    for (name, count) in engine_render::PHASE_COUNT_NAMES.iter().zip(m.phase_counts) {
        if count > 0 {
            line(&format!("{name}_per_frame"), format!("{:.1}", per(count)));
        }
    }
    report_times(scenario, m);
}

/// `BENCH_TIME` lines: wall time of the input and follow step and of the frame, median and
/// slowest. Informational only (see the module's docs); the `BENCH ` lines carry no time.
fn report_times(scenario: &str, m: &Measured) {
    let stats = |times: &[Duration]| {
        let mut sorted = times.to_vec();
        sorted.sort();
        let ms = |d: Option<&Duration>| d.map_or(0.0, |d| d.as_secs_f64() * 1000.0);
        (ms(sorted.get(sorted.len() / 2)), ms(sorted.last()))
    };
    for (what, times) in [("event", &m.event_times), ("frame", &m.frame_times)] {
        let (median, max) = stats(times);
        println!("BENCH_TIME {scenario} {what}_ms_median {median:.3}");
        println!("BENCH_TIME {scenario} {what}_ms_max {max:.3}");
    }
    // Where the frame's time goes: the median of each phase, and, per frame, the time the damage
    // row hashes and the shaping of a long text as chunks took.
    for (at, what) in ["layout", "prepare", "draw", "poll"]
        .into_iter()
        .enumerate()
    {
        let times: Vec<Duration> = m.splits.iter().map(|split| split[at]).collect();
        println!(
            "BENCH_TIME {scenario} {what}_ms_median {:.3}",
            stats(&times).0
        );
    }
    let per_frame = |ns: u64| ns as f64 / 1e6 / f64::from(m.frames.max(1));
    println!(
        "BENCH_TIME {scenario} row_sig_ms {:.3}",
        per_frame(m.phase_ns.0)
    );
    println!(
        "BENCH_TIME {scenario} chunk_ms {:.3}",
        per_frame(m.phase_ns.1)
    );
    // The event step's parts and the text renderer's phases: microseconds per frame, the mean over
    // the frames (a total over the frames divided by their number, not a median). The clock reads
    // of the probe cost a little in the per-chunk phases (`chunk_hash`, `chunk_match`). The edit
    // itself is inside `dispatch`.
    let micros = |ns: u64| ns as f64 / 1e3 / f64::from(m.frames.max(1));
    for (name, ns) in EVENT_PARTS.iter().zip(m.event_ns) {
        println!(
            "BENCH_TIME {scenario} event_{name}_us_mean {:.1}",
            micros(ns)
        );
    }
    if m.phase_ns_by.iter().any(|ns| *ns > 0) {
        for (name, ns) in engine_render::PHASE_NAMES.iter().zip(m.phase_ns_by) {
            println!(
                "BENCH_TIME {scenario} phase_{name}_us_mean {:.1}",
                micros(ns)
            );
        }
    }
}

fn lines() -> usize {
    std::env::var("BENCH_LINES")
        .ok()
        .and_then(|v| v.parse().ok())
        .filter(|&n| n > 0)
        .unwrap_or(400)
}

/// The device, or `None` (with a message) where there is no adapter.
fn device() -> Option<(wgpu::Device, wgpu::Queue)> {
    let found = pollster::block_on(wgpu::Instance::default().request_adapter(
        &wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::default(),
            force_fallback_adapter: std::env::var_os("TESS_RE_TEST_FORCE_FALLBACK").is_some(),
            apply_limit_buckets: false,
            compatible_surface: None,
        },
    ));
    if found.is_err() {
        eprintln!("editor_bench: no wgpu adapter available, skipping");
        return None;
    }
    Some(pollster::block_on(support::device("editor bench device")))
}

#[test]
#[ignore = "counter benchmark -- run with: cargo test -p engine-render --test editor_bench \
            --release -- --ignored --nocapture"]
fn editor_bench() {
    let Some((device, queue)) = device() else {
        return;
    };
    let lines = lines();
    let info = device.adapter_info();
    println!(
        "adapter: {} ({:?}, {:?}), {WIDTH}x{HEIGHT}, {lines} lines",
        info.name, info.device_type, info.backend
    );

    // editor_keystroke: 50 characters typed.
    let mut rig = Rig::new(&device, &queue, lines);
    let m = rig.measure(50, |rig, i| {
        let letter = char::from(b'a' + (i % 26) as u8);
        rig.dispatch(InputEvent::TextInput(letter.to_string()));
    });
    report("editor_keystroke", &m);

    // editor_plain_keystroke: the same input not wrapped; a character is typed in the middle of a
    // line and deleted again (so the longest line, and with it the bar's extent, stays), 50 steps.
    let mut rig = Rig::unwrapped(&device, &queue, lines);
    let m = rig.measure(50, |rig, i| {
        if i % 2 == 0 {
            let letter = char::from(b'a' + (i % 26) as u8);
            rig.dispatch(InputEvent::TextInput(letter.to_string()));
        } else {
            rig.dispatch(InputEvent::KeyPressed {
                key: Key::Backspace,
                shift: false,
            });
        }
    });
    report("editor_plain_keystroke", &m);

    // editor_wrapped_keystroke: the wrapped input of `editor_keystroke`, a character typed in the
    // middle of a line and deleted again (the rows below the edit keep their place and number).
    let mut rig = Rig::new(&device, &queue, lines);
    let m = rig.measure(50, |rig, i| {
        if i % 2 == 0 {
            let letter = char::from(b'a' + (i % 26) as u8);
            rig.dispatch(InputEvent::TextInput(letter.to_string()));
        } else {
            rig.dispatch(InputEvent::KeyPressed {
                key: Key::Backspace,
                shift: false,
            });
        }
    });
    report("editor_wrapped_keystroke", &m);

    // editor_blink: the caret's phase flips, nothing else.
    let mut rig = Rig::new(&device, &queue, lines);
    let field = rig.field;
    let m = rig.measure(200, |rig, i| {
        if let NodeKind::TextField(state) = &mut rig.tree.get_mut(field).unwrap().kind {
            state.caret_on = i % 2 == 1;
        }
    });
    report("editor_blink", &m);

    // editor_scroll: 100 wheel steps over the input; every tenth moves the caret.
    let mut rig = Rig::new(&device, &queue, lines);
    let over = Point::new(f64::from(WIDTH) / 2.0, f64::from(HEIGHT) / 2.0);
    let m = rig.measure(100, |rig, i| {
        if i % 10 == 9 {
            rig.dispatch(InputEvent::KeyPressed {
                key: Key::ArrowDown,
                shift: false,
            });
        } else {
            rig.dispatch(InputEvent::Scroll {
                delta: ScrollDelta::Pixels(0.0, -40.0),
                position: over,
            });
        }
    });
    report("editor_scroll", &m);

    // editor_scroll_only: the wheel steps alone, without the caret moves that are full frames.
    let mut rig = Rig::new(&device, &queue, lines);
    let m = rig.measure(100, |rig, _| {
        rig.dispatch(InputEvent::Scroll {
            delta: ScrollDelta::Pixels(0.0, -40.0),
            position: over,
        });
    });
    report("editor_scroll_only", &m);

    // editor_arrow_down: ArrowDown alone, so the caret's frames are not blurred by scroll steps.
    let arrow = |rig: &mut Rig<'_>, _: usize| {
        rig.dispatch(InputEvent::KeyPressed {
            key: Key::ArrowDown,
            shift: false,
        });
    };
    let mut rig = Rig::new(&device, &queue, lines);
    let m = rig.measure(100, arrow);
    report("editor_arrow_down", &m);
    let mut rig = Rig::unwrapped(&device, &queue, lines);
    let m = rig.measure(100, arrow);
    report("editor_plain_arrow_down", &m);

    // editor_hscroll and editor_arrow_right_edge: sideways scrolling of an input whose lines are
    // wider than its box.
    let mut rig = Rig::long_lines(&device, &queue, lines);
    let m = rig.measure(100, |rig, i| {
        let dx = if i % 20 < 10 { -40.0 } else { 40.0 };
        rig.dispatch(InputEvent::Scroll {
            delta: ScrollDelta::Pixels(dx, 0.0),
            position: over,
        });
    });
    report("editor_hscroll", &m);
    let mut rig = Rig::long_lines(&device, &queue, lines);
    for _ in 0..100 {
        rig.dispatch(InputEvent::KeyPressed {
            key: Key::ArrowRight,
            shift: false,
        });
    }
    rig.follow();
    rig.frame();
    let m = rig.measure(100, |rig, _| {
        rig.dispatch(InputEvent::KeyPressed {
            key: Key::ArrowRight,
            shift: false,
        });
    });
    report("editor_arrow_right_edge", &m);

    // editor_style_spans: the keystroke, blink and scroll scenarios again, with the input colored
    // by 2000 `style_spans` (sizes and weights in them) instead of `syntax_spans`.
    let mut rig = Rig::with_style_spans(&device, &queue, lines);
    let m = rig.measure(50, |rig, i| {
        let letter = char::from(b'a' + (i % 26) as u8);
        rig.dispatch(InputEvent::TextInput(letter.to_string()));
    });
    report("editor_style_spans_keystroke", &m);
    let mut rig = Rig::with_style_spans(&device, &queue, lines);
    let field = rig.field;
    let m = rig.measure(200, |rig, i| {
        if let NodeKind::TextField(state) = &mut rig.tree.get_mut(field).unwrap().kind {
            state.caret_on = i % 2 == 1;
        }
    });
    report("editor_style_spans_blink", &m);
    let mut rig = Rig::with_style_spans(&device, &queue, lines);
    let m = rig.measure(100, |rig, i| {
        if i % 10 == 9 {
            rig.dispatch(InputEvent::KeyPressed {
                key: Key::ArrowDown,
                shift: false,
            });
        } else {
            rig.dispatch(InputEvent::Scroll {
                delta: ScrollDelta::Pixels(0.0, -40.0),
                position: over,
            });
        }
    });
    report("editor_style_spans_scroll", &m);
    let mut rig = Rig::with_style_spans(&device, &queue, lines);
    let m = rig.measure(100, |rig, _| {
        rig.dispatch(InputEvent::Scroll {
            delta: ScrollDelta::Pixels(0.0, -40.0),
            position: over,
        });
    });
    report("editor_style_spans_scroll_only", &m);
    let mut rig = Rig::with_style_spans(&device, &queue, lines);
    let m = rig.measure(100, arrow);
    report("editor_style_spans_arrow_down", &m);

    // editor_line_blink: the caret of a one-line input flips, nothing else.
    let mut rig = Rig::single_line(&device, &queue);
    let field = rig.field;
    let m = rig.measure(200, |rig, i| {
        if let NodeKind::TextField(state) = &mut rig.tree.get_mut(field).unwrap().kind {
            state.caret_on = i % 2 == 1;
        }
    });
    report("editor_line_blink", &m);

    // editor_drag: what a drag, a double click and Home ask of the text renderer, 100 steps.
    let mut rig = Rig::new(&device, &queue, lines);
    let m = rig.measure(100, |rig, i| rig.drag_step(i));
    report("editor_drag", &m);

    // editor_list_scroll: 100 wheel steps over the background tree's 600-row scroll view.
    let mut rig = Rig::with_background(&device, &queue, lines);
    let nodes = rig.tree.node_count();
    let over_list = Point::new(f64::from(FIELD_WIDTH) + 60.0, 360.0);
    let before = rig.renderer.damage_stats();
    let m = rig.measure(100, |rig, i| {
        let dy = if i % 20 < 10 { -40.0 } else { 40.0 };
        rig.dispatch(InputEvent::Scroll {
            delta: ScrollDelta::Pixels(0.0, dy),
            position: over_list,
        });
    });
    let after = rig.renderer.damage_stats();
    report_walks("editor_list_scroll", nodes, &m, before, after);

    // editor_background_keystroke, editor_backdrop_keystroke and editor_shader_keystroke (R2): 50
    // characters typed in the input of the window that also holds 2000 background nodes, without
    // and with one backdrop-blur node or one still shader: the walk counters show whether the
    // special node turns every keystroke into a full damage walk of the whole tree, and the
    // frame split what that costs.
    for (name, special) in [
        ("editor_background_keystroke", None),
        ("editor_backdrop_keystroke", Some("backdrop")),
        ("editor_shader_keystroke", Some("shader")),
    ] {
        let mut rig = match special {
            Some(kind) => Rig::with_special(&device, &queue, lines, kind),
            None => Rig::with_background(&device, &queue, lines),
        };
        let nodes = rig.tree.node_count();
        let before = rig.renderer.damage_stats();
        let m = rig.measure(50, |rig, i| {
            let letter = char::from(b'a' + (i % 26) as u8);
            rig.dispatch(InputEvent::TextInput(letter.to_string()));
        });
        let after = rig.renderer.damage_stats();
        report(name, &m);
        report_walks(name, nodes, &m, before, after);
    }

    // editor_pointer: 100 pointer moves over the input, with 2000 more nodes in the window.
    let mut rig = Rig::with_background(&device, &queue, lines);
    let m = rig.pointer(100);
    report_pointer(&m);

    // editor_resize: 20 window size changes of a few pixels, a frame after each, in the window
    // with 2000 more nodes. The window's size is what layout is asked for; each change bumps
    // the layout epoch though no node moves (the root's own size is fixed).
    let mut rig = Rig::with_background(&device, &queue, lines);
    let nodes = rig.tree.node_count();
    let before = rig.renderer.damage_stats();
    let m = rig.measure(20, |rig, i| {
        let step = (i % 2) as f32 * 3.0 + 3.0;
        rig.available = (f32::from(WIDTH) - step, f32::from(HEIGHT) - step);
    });
    let after = rig.renderer.damage_stats();
    report_walks("editor_resize", nodes, &m, before, after);

    // editor_events: 200 events over the input, half pointer moves and half arrow keys (which
    // move the caret and edit nothing), each followed by the window's follow step and a frame,
    // in the window with 2000 more nodes.
    let mut rig = Rig::with_background(&device, &queue, lines);
    let nodes = rig.tree.node_count();
    let before = rig.tree.sweep_stats();
    let m = rig.measure(200, |rig, i| {
        if i % 2 == 0 {
            let position = Point::new(
                30.0 + ((i * 7) % 680) as f64,
                30.0 + ((i * 13) % 640) as f64,
            );
            rig.dispatch(InputEvent::PointerMoved { position });
        } else {
            let key = if i % 4 == 1 {
                Key::ArrowRight
            } else {
                Key::ArrowLeft
            };
            rig.dispatch(InputEvent::KeyPressed { key, shift: false });
        }
    });
    let after = rig.tree.sweep_stats();
    report_events(nodes, &m, before, after);

    // editor_scroll_bar_appears and editor_scroll_bar_visible: wheel steps over an input whose
    // bar auto-hides (the default `scrollbar_show`), while the bar fades in and while it is shown.
    let wheel = |rig: &mut Rig<'_>, _: usize| {
        rig.dispatch(InputEvent::Scroll {
            delta: ScrollDelta::Pixels(0.0, -40.0),
            position: over,
        });
    };
    let mut rig = Rig::new(&device, &queue, lines);
    rig.auto_hide(600.0, 300.0);
    // A bar starts shown, and only a scroll starts its hide timer (as in `editor_bar_fade`): one
    // wheel step, then idle frames past the 600 ms delay and the 300 ms fade (the frames are 16 ms
    // of the rig's own clock) put it out, so that the next wheel step has to fade it in.
    wheel(&mut rig, 0);
    for _ in 0..90 {
        rig.follow();
        rig.frame();
    }
    let (shown, target) = rig.bar_shown();
    assert!(
        shown < 0.01 && target < 0.01,
        "editor_scroll_bar_appears: the bar is not hidden before the first step \
         (shown {shown}, going to {target})"
    );
    let m = rig.measure(20, wheel);
    let (_, target) = rig.bar_shown();
    assert!(
        target >= 1.0,
        "editor_scroll_bar_appears: the wheel steps did not show the bar again (going to {target})"
    );
    report("editor_scroll_bar_appears", &m);
    let mut rig = Rig::new(&device, &queue, lines);
    rig.auto_hide(600.0, 300.0);
    wheel(&mut rig, 0);
    for _ in 0..15 {
        rig.follow();
        rig.frame();
    }
    let (shown, _) = rig.bar_shown();
    assert!(
        shown >= 1.0,
        "editor_scroll_bar_visible: the bar is not shown before the first step (shown {shown})"
    );
    let m = rig.measure(100, wheel);
    report("editor_scroll_bar_visible", &m);

    // editor_bar_fade: one wheel step shows the auto-hiding bar; it waits, then fades out.
    let mut rig = Rig::new(&device, &queue, lines);
    rig.auto_hide(600.0, 300.0);
    rig.dispatch(InputEvent::Scroll {
        delta: ScrollDelta::Pixels(0.0, -40.0),
        position: over,
    });
    // The wheel's own frames (the scroll settles).
    for _ in 0..15 {
        rig.follow();
        rig.frame();
    }
    let (mut sum, mut damaged) = (0.0, 0u32);
    for _ in 0..60 {
        rig.follow();
        let fraction = rig.frame();
        sum += fraction;
        damaged += u32::from(fraction > 0.0);
    }
    println!("BENCH editor_bar_fade frames 60");
    println!("BENCH editor_bar_fade fade_frames {damaged}");
    println!(
        "BENCH editor_bar_fade damage_area_fraction_per_frame {:.5}",
        sum / 60.0
    );
    println!(
        "BENCH editor_bar_fade damage_area_fraction_per_damaged_frame {:.5}",
        sum / f64::from(damaged.max(1))
    );

    // editor_select_all: everything selected with `selection_foreground` set; 20 frames, each
    // with the highlight's color changed so that the input repaints in full.
    let mut rig = Rig::new(&device, &queue, lines);
    let field = rig.field;
    if let NodeKind::TextField(state) = &mut rig.tree.get_mut(field).unwrap().kind {
        state.selection_foreground = Some(Color::from_rgba8(0xFF, 0xFF, 0xFF, 0xFF));
    }
    assert!(rig.tree.select_all_text_field(field));
    let fills = [
        Color::from_rgba8(0x26, 0x4F, 0x78, 0xFF),
        Color::from_rgba8(0x3A, 0x5F, 0x88, 0xFF),
    ];
    let m = rig.measure(20, |rig, i| {
        if let NodeKind::TextField(state) = &mut rig.tree.get_mut(field).unwrap().kind {
            state.selection_fill = Some(fills[i % 2]);
        }
    });
    report("editor_select_all", &m);
    println!(
        "BENCH editor_select_all selection_rect_tests_per_frame {:.1}",
        m.counters.selection_rect_tests as f64 / f64::from(m.frames)
    );

    // editor_select_extend (R5d): 50 Shift+ArrowDown steps from the start of the text: each frame
    // asks for the row below (a vertical step, answered from the chunks of the layout), grows the
    // selection by a line and follows the caret, so the selection is painted and its rects walked
    // over more and more lines.
    let mut rig = Rig::new(&device, &queue, lines);
    let m = rig.measure(50, |rig, _| {
        rig.dispatch(InputEvent::KeyPressed {
            key: Key::ArrowDown,
            shift: true,
        });
    });
    report("editor_select_extend", &m);

    terminal_output(&device, &queue);

    editor_labels();
}

/// terminal_output: a 120 x 40 terminal in a window. 200 frames each appending one line of
/// output (every row moves up by one, a new row at the bottom: what a scrolling terminal does to
/// its grid), then 50 frames in which nothing is written and only the cursor's blink phase
/// flips (the one wake an idle terminal has). Prints `terminal_output ...` and
/// `terminal_idle ...`, the same metrics for each phase.
fn terminal_output(device: &wgpu::Device, queue: &wgpu::Queue) {
    let mut rig = Rig::terminal(device, queue);
    let terminal = rig.field;
    let mut rng = Lcg(0x0DD5);
    let columns = usize::from(TERM_COLS);
    let output = rig.measure_terminal(TERM_OUTPUT_FRAMES, |rig, _| {
        if let NodeKind::Terminal(state) = &mut rig.tree.get_mut(terminal).unwrap().kind {
            state.cells.copy_within(columns.., 0);
            let last = state.cells.len() - columns;
            terminal_line(&mut rng, &mut state.cells[last..]);
        }
    });
    report_terminal("terminal_output", &output);
    let idle = rig.measure_terminal(TERM_IDLE_FRAMES, |rig, i| {
        if let NodeKind::Terminal(state) = &mut rig.tree.get_mut(terminal).unwrap().kind {
            state.caret_on = i % 2 == 1;
        }
    });
    report_terminal("terminal_idle", &idle);
}

/// What a terminal phase counted.
struct TerminalMeasured {
    frames: u32,
    text: TextCounters,
    terminal: TerminalCounters,
    damage: f64,
}

fn report_terminal(scenario: &str, m: &TerminalMeasured) {
    let frames = f64::from(m.frames);
    let per = |n: u64| n as f64 / frames;
    let line = |metric: &str, value: String| println!("BENCH {scenario} {metric} {value}");
    line("frames", m.frames.to_string());
    line(
        "run_strings_per_frame",
        format!("{:.1}", per(m.terminal.run_strings)),
    );
    line(
        "color_lookups_per_frame",
        format!("{:.1}", per(m.terminal.color_lookups)),
    );
    // Runs shaped: the run cache missed (`field_builds`; a terminal shapes nothing else).
    line(
        "shapes_per_frame",
        format!("{:.1}", per(m.text.paint_shapes + m.text.field_builds)),
    );
    line(
        "damage_area_fraction_per_frame",
        format!("{:.5}", m.damage / frames),
    );
}

/// The damage tracker's walk counts over a scenario's frames.
fn report_walks(
    scenario: &str,
    nodes: usize,
    m: &Measured,
    before: DamageStats,
    after: DamageStats,
) {
    let frames = f64::from(m.frames);
    let per = |n: u64| n as f64 / frames;
    println!("BENCH {scenario} frames {}", m.frames);
    println!("BENCH {scenario} nodes {nodes}");
    println!(
        "BENCH {scenario} nodes_fingerprinted_per_frame {:.1}",
        per(after.nodes_fingerprinted - before.nodes_fingerprinted)
    );
    println!(
        "BENCH {scenario} full_walks_per_frame {:.3}",
        per(after.full_walks - before.full_walks)
    );
    println!(
        "BENCH {scenario} incremental_walks_per_frame {:.3}",
        per(after.incremental_walks - before.incremental_walks)
    );
}

fn report_events(
    nodes: usize,
    m: &Measured,
    before: engine_core::SweepStats,
    after: engine_core::SweepStats,
) {
    let events = f64::from(m.frames);
    let per = |n: u64| n as f64 / events;
    println!("BENCH editor_events events {}", m.frames);
    println!("BENCH editor_events nodes {nodes}");
    println!(
        "BENCH editor_events shaped_fields_calls_per_event {:.3}",
        per(after.shaped_fields_calls - before.shaped_fields_calls)
    );
    println!(
        "BENCH editor_events shaped_fields_nodes_visited_per_event {:.1}",
        per(after.shaped_fields_nodes_visited - before.shaped_fields_nodes_visited)
    );
    println!(
        "BENCH editor_events stamp_hash_bytes_per_event {:.1}",
        per(m.counters.stamp_hash_bytes)
    );
}

/// editor_labels: 300 fit-content text labels in a wrapping flex container, whose width changes
/// 10 times, a layout pass after each. Every pass that finds a label's size unknown asks the
/// text shaper to measure it; no GPU and no frames are needed.
fn editor_labels() {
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
        for word in 0..1 + rng.next() % 4 {
            if word > 0 {
                content.push(' ');
            }
            for _ in 0..2 + rng.next() % 7 {
                content.push((b'a' + (rng.next() % 26) as u8) as char);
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
                height: AvailableSpace::Definite(f32::from(HEIGHT)),
            },
        );
    };
    // The first layout is setup: nothing of it is in the numbers.
    layout(&mut tree, f32::from(WIDTH));
    let before = shaper.lock().unwrap().counters();
    for pass in 0..PASSES {
        layout(&mut tree, f32::from(WIDTH) - 40.0 * (pass + 1) as f32);
    }
    let after = shaper.lock().unwrap().counters();
    let per = |n: u64| n as f64 / PASSES as f64;
    println!("BENCH editor_labels layouts {PASSES}");
    println!("BENCH editor_labels labels {LABELS}");
    println!(
        "BENCH editor_labels measure_calls_per_layout {:.1}",
        per(after.measure_calls - before.measure_calls)
    );
    println!(
        "BENCH editor_labels measure_shapes_per_layout {:.1}",
        per(after.measure_shapes - before.measure_shapes)
    );
    println!(
        "BENCH editor_labels measure_hits_per_layout {:.1}",
        per(after.measure_hits - before.measure_hits)
    );
}
