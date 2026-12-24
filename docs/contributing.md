# Contributing

## Development setup

From a fresh machine (Linux only for now; Windows and macOS are paused until the framework is stable and mature):

```bash
# 1. System packages (Debian/Ubuntu names; the same libraries exist elsewhere).
#    The list CI uses is in .forgejo/workflows/ci.yml; see Installation for details.
#    python3-dev is needed here, not in CI: `cargo test` links engine-py against libpython.
sudo apt-get install -y build-essential pkg-config git python3 python3-dev python3-venv \
    libxkbcommon-dev libwayland-dev libx11-dev libxrandr-dev libxi-dev libxcursor-dev \
    libxinerama-dev libudev-dev libfontconfig1-dev mesa-vulkan-drivers libgl1-mesa-dri

# 2. Rust: rustup installs the toolchain pinned in rust-toolchain.toml by itself.
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh

# 3. The code, a venv with the Python tools, and the extension built into it.
git clone https://github.com/mindderivative/tess-re.git
cd tess_re
git checkout 0.5.6                 # or main; see "Branches and releases" below
python3 -m venv .venv
source .venv/bin/activate
pip install -r requirements-dev.txt
maturin develop --release

# 4. Check that everything works.
tools/verify.sh
```

`tools/verify.sh` is the whole check chain in one script (below), and
`tools/verify.sh --cross` adds the Windows and macOS clippy runs and the MSRV
check. The live-window tests run only with a display (a desktop session, X11 or
Wayland) and skip without one. On a machine with no GPU, Mesa's software Vulkan
(`mesa-vulkan-drivers`, lavapipe) is enough: set
`VK_ICD_FILENAMES=/usr/share/vulkan/icd.d/lvp_icd.x86_64.json`.

See [Installation](installation.md) for the Rust toolchain requirement
and portable-wheel build notes.

## Branches and releases

Each minor line has its own branch cut from `main` (`0.5.5`, `0.5.6`, ...); its
work is committed there, one commit per finished item with the issue number
(`0.5.6: what it does (#166)`), and the version in `Cargo.toml`, `pyproject.toml`
and `Cargo.lock` is bumped on the branch. Nothing is released until it is told to:

1. Push the branch and open a pull request into `main`; Forgejo CI (`.forgejo/workflows/ci.yml`) runs on it. Bumping the
   version makes it the [full tier](#ci-tiers), so the release PR gets the whole run.
2. Merge it. The merge also deploys the docs to GitHub Pages (`docs.yml`).
3. Tag the merge commit `vX.Y.Z` (annotated) and push the tag. That starts
   `wheels.yml`: it builds the wheels and sdist, creates the GitHub Release, and
   then waits at the **`pypi` environment** for a reviewer's approval before it
   uploads to PyPI (trusted publishing, no token). PyPI never accepts the same
   version twice, so check the version before tagging.
4. After approval, check the published version by hand: `tools/check_published.sh X.Y.Z` (it does not wait,
   so run it once PyPI serves the version). It installs it in a clean venv, checks that the installed version
   is the tag's and that `tess_re` imports and builds a `Window`, then checks the PyPI files and the GitHub
   Release (the Linux wheels, one sdist, the standalone `.so`, a non-empty body). It only reads. It does not open a
   window, so a real compositor and a GPU are still checked by hand; Windows and macOS are paused.

**Where CI runs.** GitHub runs only two workflows: `wheels.yml` (the release: wheels, sdist, GitHub Release, the
`pypi` environment) and `docs.yml` (the Pages deploy). All CI runs on Forgejo (`.forgejo/workflows/ci.yml`). A tag is
created only after Forgejo CI is green on that commit (the Orchestrator checks before tagging).

**The clipboard on a real KWin.** `kwin-clipboard.yml` (manual dispatch only, not a required check) builds the branch's wheel, installs it in the
`localhost/tess-ci-kwin:arch` image, starts a throwaway KWin (`--virtual`) with Klipper (`tools/ci/kwin/`) and runs `tests/kwin_clipboard_ci.py`:
`app.clipboard` against `ext_data_control`, `wl-copy`/`wl-paste` and Klipper's history (a password-hinted write must not be kept). No real clipboard is touched.
`kwin-orca.yml` (manual, an experiment) runs `tests/kwin_orca_app.py` in the same kind of session on lavapipe with Orca and checks what Orca speaks for it (`tests/kwin_orca_ci.py`); it prints the app's output and the AT-SPI tree before asserting. It also types a sentinel (`hunter2xyz`, with `kwin-input key`) into a `secret_input` and an `obscured` text input and fails if Orca speaks any typed character or the word `hunter`; a plain text input typed the same way is a printed control (if Orca echoes nothing there either, the result is only as strong as that silence). After that it moves the caret in a text input holding `hello world` (Home, Right, Right), selects its first word (F5, from the app) and presses an `Announce` button whose `Window.announce("Saved all")` must be spoken; the speech it checks is read from Orca's own debug log (`SPEECH OUTPUT` plus the key echoes sent straight to speech-dispatcher), not the kit's `speech.txt`, which misses an utterance whose voice dict Orca wraps over several lines (a lone caret character): runs 3455, 3516 and 3553 showed Orca speaking `h`, `e`, `l` while the capture said nothing; the positive control types the sentinel into `Notes` (it first typed into `Masked` again, so it proved nothing); each print-only caret step also prints Orca's debug lines after the key. The focus steps, the announcement, Home, Right and Right (Orca speaks `h`, `e`, `l`; the control echoes all ten typed characters of a plain field, and the password fields are silent: run 3659) are asserted; the speech of the F5 selection step is print-only: Orca does not announce a selection the application makes itself ("reason for change is unknown" in its log, run 5291). That step asserts what the bus carries for `Notes` instead: `text-selection-changed` and `text-caret-moved` to offset 5. Then (R6) it selects with the keyboard (Shift+Right in `Notes`, Shift+Left in a right-to-left Hebrew field, after Home and Left there) and with the pointer (a drag over `world`, a double-click on `hello`, at the rectangles the app prints): each step asserts the selection tre reports, the caret and selection events on the bus and what Orca speaks (the character passed, `selected`, `Text unselected.`). Input method composition is not tried: the image has no input method. The whole transcript is printed (TRE-7).
`kwin-dnd.yml` (manual) drags between two tre windows on a real KWin with the real pointer (`kwin-input move ... press ... release`; `tests/kwin_dnd_ci.py` with `tests/kwin_dnd_app.py` as `source` and `target`): drop with exact bytes and `drag_end("copy")`, release over empty space (`"none"`), a Node icon, and `start_drag` outside a handler; it prints KWin's window list and both logs before asserting. Written blind: not run yet.

## The GitHub project

Work is tracked on the GitHub project **Tesserae Rendering Engine** (project 3 of
`mindderivative`). An item moves **Backlog -> Ready -> In progress -> In review ->
Done**: an issue is drafted into Backlog with a scope comment (what goes in, what
is left out and why, size, risks); once the scope is approved it goes to Ready;
In progress while it is built; In review when it is committed, with a comment of
what was checked and what was not; Done when the work is approved. Findings,
failures and fixes go in the issue's comments.

[Tesserae](https://github.com/mindderivative/tesserae) (the UI framework built on
`tess_re`) files its requests as issues here. For each one, the scope is agreed with
the Tesserae side before the work starts, and a local wheel is handed over for it
to test before anything is published.

Picking those requests up on a timer is written down in
[`tools/intake-routine.md`](https://github.com/mindderivative/tess-re/blob/main/tools/intake-routine.md):
the process and the prompt to run in Claude Code, so it can be restarted on a new
machine.

### What has not been checked on real hardware

Open issues #47, #48, #91, #118 and #132-#134 are checks that need a Mac, a
Windows PC, touch hardware or real GPUs. CI runs on software GPUs, and nothing
else is verified on real hardware yet, notably: an IME (East Asian input) on any
platform, screen-reader output for the accessibility states, the feel of scroll
snapping with a real wheel or touch fling, window placement outside Wayland, and
`skip_taskbar` on Windows.

## CI tiers

The tiers below are what `tools/ci_plan.py` picks; the Forgejo workflow (`.forgejo/workflows/ci.yml`) is the one CI now. A small job, `plan`
(`tools/ci_plan.py`), reads what the change touches and picks one of three tiers; **`CI result`**
is the one job that says whether it passed (a job the tier does not use is skipped, which is fine).
The plan is also printed in the run's summary, with the reason.

| Tier | When | What runs |
|---|---|---|
| **docs** | Only documentation changed: `docs/`, any `*.md`, `mkdocs.yml`, `.claude/`. | `mkdocs build --strict`, the generated Python API page is current, `CLAUDE.md` still only imports `AGENTS.md`, the version agrees. No Rust, no Python tests, no examples of `examples/`; but a change to a guide page (`docs/guide/*.md`) or to `tools/doc_examples.py` also builds the extension and runs the guide's [marked examples](#examples-in-the-guide-pages). |
| **partial** | Code changed: the standard run. | `cargo fmt --check`; clippy and `cargo test` for the **changed crates and every crate that depends on them** (a change to `engine-core` reaches all four, one to `engine-render` reaches `engine-render` and `engine-py`); then, when Python is reached, the extension is built, `mypy --strict`, stubtest and the API page are checked, and the **Python tests that cover the change** run, with **the examples that relate to it** (the ones that name what changed or share a word with the file's name, such as `gradient.rs` and `gradients.py`) and three broad ones (`showcase.py`, `layout.py`, `animation.py`); a change that reaches the Python surface, a guide page or `tools/doc_examples.py` also runs the guide's [marked examples](#examples-in-the-guide-pages). Linux only. |
| **full** | A release (the workspace `version` in `Cargo.toml` moved, such as 0.5.7 to 0.5.8); a build-configuration change (`Cargo.lock`, `rust-toolchain.toml`, the root `Cargo.toml`, `ci.yml`); a change to the cfg-heavy platform files (`crates/engine-platform/src/lib.rs`, `titlebar.rs`, `appearance.rs`: Windows and macOS code Linux does not compile); the `full-ci` label on the PR; or a manual run (`Actions` > `CI` > `Run workflow`). | Everything: Linux (build, test, clippy, fmt, mypy, stubtest, the whole pytest suite, **every example**, the guide's marked examples) and the MSRV check. (Windows and macOS: no jobs while paused.) |

Which Python tests a partial run takes. The crates are layered: `engine-core` is under
`engine-render` and `engine-platform`, which are under `engine-py`, the Python surface. A change to
a lower crate reaches Python indirectly, and its Rust names are not in the Python tests, so it runs
the **whole** pytest suite. A change to `engine-py` or `python/` runs the tests that name what
changed (the same match `tools/tests_for.py` prints) plus a small smoke set, and the whole suite
when a changed file is named by no test or the picks are over 40% of the suite. That match is by
name, not coverage data, so it can miss a test that reaches the code another way; add the `full-ci`
label to a PR that deserves the whole run. The pytest picks, and the live window tests that skip on
a runner with no display, are listed in the job's log.

To see the plan for your branch before pushing: `python3 tools/ci_plan.py --base origin/main`.

## Running the checks

`tools/verify.sh` runs all of these in order and stops at the first failure.
Each on its own:

```bash
cargo test --workspace --release
cargo clippy --workspace --all-targets --release -- -D warnings
cargo fmt --all --check
cargo +1.90 check --workspace --all-targets   # MSRV
python -m pytest tests/
mypy --strict python/tess_re
python -m mypy.stubtest tess_re --allowlist tools/stubtest_allowlist.txt
mkdocs build --strict
```

The damage tracker walks only the nodes that changed (see
`crates/engine-render/src/damage.rs`). `TESS_RE_DAMAGE_VERIFY=1` makes every
tracker also walk the whole tree and panic if the two disagree, so run the
suites that way after touching anything that writes to a node, the layout or
the tracker, and CI does: `TESS_RE_DAMAGE_VERIFY=1 cargo test --workspace`. The
randomized `damage_incremental` tests drive it with thousands of edits.
`TESS_RE_DAMAGE_FULL=1` turns the shortcut off, to compare timings.

`stubtest` compares the type stub with the built extension, so run it after
`maturin develop`; CI runs it and `mypy --strict` on Linux.

Platform-only code (`#[cfg(target_os = ...)]`, such as the macOS title bar
and the Windows double-click time) can be type-checked from Linux without
the other OS's SDK:

```bash
rustup target add aarch64-apple-darwin x86_64-pc-windows-msvc
PYO3_CROSS_PYTHON_VERSION=3.12 CARGO_TARGET_DIR=target/macos \
  cargo clippy --workspace --all-targets --target aarch64-apple-darwin -- -D warnings
PYO3_CROSS_PYTHON_VERSION=3.12 CARGO_TARGET_DIR=target/windows \
  cargo clippy --workspace --all-targets --target x86_64-pc-windows-msvc -- -D warnings
```

This only compiles; nothing runs those targets while Windows and macOS are paused, and CI has no job for them.

Building on Linux needs a few system packages; see
[Installation](installation.md#option-3-build-from-source).

Every real engine capability has its own headless, GPU-backed pixel test
under `crates/engine-render/tests/`, proving it actually paints what it
claims to, not just that the code compiles.

## Counter benchmarks for the editor workload

Timings on a shared CI machine are noise; counts are not. `crates/engine-render/tests/editor_bench.rs` drives a 400-line, 60-column multiline text input (a syntax span per word, scrollbar on, 1100 x 700 window) through the app's own `WindowRenderer` and prints how much work it did, so a performance PR can show exact before and after numbers. It asserts nothing and is `#[ignore]`d. `TextRenderer::counters()` (always on, one integer add per event) is where the text numbers come from.

Run it from the **Bench** workflow (`.forgejo/workflows/bench.yml`, `workflow_dispatch` only: Actions tab, "Bench", Run workflow on the branch; it never runs on a push or a pull request and gates nothing), or locally with a GPU adapter (lavapipe is enough) and the owner's CPU cap:

```bash
tools/with_adapter.sh lvp -- cargo test -p engine-render --test editor_bench --release -- --ignored --nocapture 2>&1 | grep '^BENCH '
```

`BENCH_LINES=40` scales the text down for a quick try. The workflow's last step prints only the `BENCH` lines; read them in the job log (or by the REST log endpoint) and paste the lines of the base commit and of the branch into the PR body. Each line is `BENCH <scenario> <metric> <value>`; the scenarios are `editor_keystroke` (50 typed characters), `editor_wrapped_keystroke` (the wrapped input, a character typed in the middle of a line and deleted again) and `editor_plain_keystroke` (the same input not wrapped, a character typed in the middle of a line and deleted again, 50 steps: the plain input whose edits damage only their rows), `editor_blink` (200 caret blink flips) and `editor_scroll` (100 wheel steps, every tenth a caret move), each with a frame drawn after every step, and `editor_pointer` (100 pointer moves over the input (undo history on) in a window that also holds a background tree of about 2000 nodes; no frames, only hit testing, `Tree::hit_test_visits`/`hit_test_walks`/`hit_test_reused`):

| Metric | Meaning |
|---|---|
| `frames` | frames in the scenario |
| `shapes_per_frame` | layouts shaped per frame: the paint cache's builds plus every `build_field_layout` (the layout memo's misses and anything shaping around it); `paint_shapes_per_frame` and `field_builds_per_frame` are its parts |
| `memo_hits` | total answers of the interactive layout memo (`field_layout`) |
| `glyphs_emitted_per_frame` | glyphs `draw_field` put in the scene (a field that culls to the visible lines lowers it) |
| `runs_emitted_per_frame` | glyph runs `draw_field` put in the scene (`TextCounters::runs_emitted`; in a row that is in the clip only by a scrollbar's piece, the runs and glyphs beside that piece are culled too) |
| `rows_emitted_per_frame` | rows (shaped lines) `draw_field` put in the scene (`TextCounters::rows_emitted`; the rows a partial redraw's clip culls are not counted, so a scroll that damages a strip and a scrollbar's thumb lowers it) |
| `allocs_prepare_per_frame`, `allocs_draw_per_frame` | the part of `allocs_paint_per_frame` made by `prepare` (the damage walk) and by `draw` (the scene, a scroll's copy, the submit) |
| `display_span_maps_per_frame` | syntax-span offsets mapped to display offsets per paint (two per span) |
| `shaped_bytes_per_frame` | bytes of text handed to the shaper per frame |
| `damage_area_fraction_per_frame` | mean damaged part of the window per frame (`Full` is 1, no change is 0) |
| `damage_rects_per_frame`, `full_damage_frames` | mean number of damage rects per frame (a full damage is one rect, no change none) and the number of frames that were full damage; `editor_arrow_down`, `editor_plain_arrow_down` and `editor_style_spans_arrow_down` (100 presses of ArrowDown from the middle of the wrapped, the plain and the styled input, so that the caret's frames are not blurred by wheel steps) are what they are read on |
| `field_shifts`, `shift_declined_axis`, `shift_declined_rows`, `shift_declined_whole`, `shift_declined_kept`, `shift_over_rects`, `field_shift_full` | what became of the scrolls of a text input (`DamageStats`; printed only for a scenario that had any): frames carried by a copy of the box, scrolls turned down because both offsets moved, the text or caret changed in a way a caret-follow does not take, the move was not whole pixels, or kept under a quarter of the box, shifts whose pieces were more than four rects, and shifts that were a full frame after all |
| `field_shift_full_area_fraction`, `field_shift_full_rects` | per shift that was a full frame after all (`DamageStats`; printed only when there were any): the part of the window its pieces covered, and how many pieces it had |
| `alloc_bytes_event_dispatch_per_frame`, `alloc_bytes_event_follow_caret_per_frame`, `alloc_bytes_event_content_extent_per_frame`, `alloc_bytes_event_caret_rect_per_frame`, `alloc_bytes_event_follow_set_per_frame` | bytes allocated per frame by the parts of the event step: the tree's dispatch of the input, the follow step's `follow_caret`, `field_content_extent` and `field_caret_rect`, and what it does with their answers |
| `alloc_bytes_event_per_frame`, `alloc_bytes_paint_per_frame`, `alloc_bytes_prepare_per_frame`, `alloc_bytes_draw_per_frame` | bytes allocated per frame by the input and follow step, the frame, its `prepare` (the damage walk) and its `draw`; the frame's layout and poll are paint less the two |
| `row_rels_built_per_frame`, `row_placed_built_per_frame`, `row_local_built_per_frame` | how many times the rows of a whole layout, of a chunk at a place, and the row hashes of a chunk's layout were taken (not read from what a layout kept) |
| `chunk_matches_per_frame`, `partition_points_per_frame` | how many chunk memo entries were compared (`ChunkEntry::matches`) and how many `partition_point` searches cut the colors and the styled ranges by chunk, per frame |
| `BENCH_TIME` `phase_<name>_us_mean`, `event_<part>_us_mean` | microseconds per frame, the mean over the frames (not a median), of each of `PHASE_NAMES` (including `brushes_closure`, `geometry_inputs`, `chunk_hash`, `chunk_match`, `hashes_place`, `hashes_rows`) and of the event step's parts (`dispatch`, which includes the edit itself, `follow_caret`, `content_extent`, `caret_rect`, `follow_set`); read only with the alloc probe, which the bench sets (the per-chunk phases pay a clock read each) |
| `alloc_calls_layout_per_frame` and the same for every name in the next row | how many allocations the text renderer made per frame in those phases (`TextRenderer::phase_allocs`), printed when any phase allocated |
| `alloc_bytes_layout_per_frame`, `alloc_bytes_hashes_per_frame`, `alloc_bytes_follow_per_frame`, `alloc_bytes_chunk_layouts_per_frame`, `alloc_bytes_chunk_brushes_per_frame`, `alloc_bytes_chunk_brush_sort_per_frame`, `alloc_bytes_chunk_spans_per_frame`, `alloc_bytes_chunk_loop_per_frame`, `alloc_bytes_chunk_shaping_per_frame`, `alloc_bytes_entry_build_per_frame` | bytes the text renderer allocated per frame in the phases of `PHASE_NAMES` (`TextRenderer::phase_bytes`; the bench gives it the test thread's allocation counter): the layout the row hashes are read from, the hashes, the whole of `follow_rects` (which includes the first two); and shaping a text as chunks: the whole `chunk_layouts`, cutting the colors by chunk, sorting them, cutting the styled ranges, the loop over the chunks (the shaping of the changed ones included), the shaping of the chunks the memo missed, and the memo entry's own copies |
| `editor_hscroll`, `editor_arrow_right_edge` | the input not wrapped with lines of 240 columns, wider than its box: 100 horizontal wheel steps (10 right, 10 left in turn), and 100 ArrowRight presses from 100 characters into a line, so that the caret reaches the right edge and the view follows it (its offsets are not whole pixels, so those frames stay full damage) |
| `editor_scroll_bar_appears`, `editor_scroll_bar_visible` | wheel steps (20 and 100) over an input with `scrollbar_show` `auto_hide` (hide delay 600 ms, fade 300 ms): the first starts with the bar hidden, so its first frames fade the bar in; the second starts with it shown, and every step keeps it shown. Read `full_damage_frames` and the damage fraction against `editor_scroll_only`, whose bar is always shown |
| `allocs_per_frame`, `alloc_bytes_per_frame` | allocations (calls, bytes) the scenario's own thread made per frame, counting the input, the follow step and the frame; `allocs_event_per_frame` (the input and the follow step) and `allocs_paint_per_frame` (the frame: damage walk, scene, GPU submission) are its parts. A counting `#[global_allocator]` in the test binary counts them; the GPU driver's threads are not counted |
| `hit_tests_per_move` | `editor_pointer` only: hit-test walks one pointer move runs. The window asks four times (the listener target before `Tree::dispatch`, hover inside it, the text cursor, the pointer shape); a walk's answer is kept while no node is reached mutably and no layout runs, so the later asks are `hit_reused_per_move` and only one walk runs |
| `hit_visits_per_move` | `editor_pointer` only: nodes entered by all of a move's walks. A clipping node (scroll view, virtual list, `clip_children`) that excludes the point is entered but its children are not; a node that does not clip never is skipped by its own bounds |
| `nodes_fingerprinted_per_frame` | `editor_resize` only (`DamageTracker::stats`, via `WindowRenderer::damage_stats`): nodes whose pixels the damage tracker hashed per frame, in full and incremental walks alike (a bailed incremental walk's work too). `full_walks_per_frame` and `incremental_walks_per_frame` are how many of each ran |
| `measure_shapes_per_layout` | `editor_labels` only (`TextCounters::measure_shapes`, with `measure_calls` and `measure_hits`): layouts `TextRenderer::measure` really built per layout pass for 300 fit-content text labels in a wrapping flex container whose width changes 10 times (no GPU, no frames). A call the memo answers is a hit, not a shape: `measure_calls` is shapes plus hits |
| `measure_hits_per_layout` | `editor_labels` only (`TextCounters::measure_hits`): calls of `measure` per layout pass that the memo (`measure_cache.rs`) answered without shaping |
| `shaped_fields_nodes_visited_per_event` | `editor_events` only (`Tree::sweep_stats`): nodes `Tree::shaped_fields` looked at per event: the tree's text inputs, which it keeps a set of, and not every node of the tree; `shaped_fields_calls_per_event` is its calls |
| `stamp_hash_bytes_per_event` | `editor_events` only (`TextCounters::stamp_hash_bytes`): bytes of an input's text hashed per event to make its follow, extent and line-block stamps. The text is hashed once after each change (`FieldText::hash64`), so an event that edits nothing hashes none |
| `selection_rect_tests_per_frame` | `editor_select_all` only (`TextCounters::selection_rect_tests`): rectangles the per-glyph selected check (`SelectionIndex::glyph_selected`) looked at per frame, with `selection_foreground` set and everything selected. The selection's rectangles are indexed by line once a paint, so a glyph is tested against the rectangles of its own line only (one for select-all, a few for bidirectional text): about one test per glyph, i.e. about `glyphs_emitted_per_frame`. Before the index each glyph was tested against the rectangles of every line up to its own, 921,844 a frame for 2,429 glyphs (CI Bench run 1532) |
| `run_strings_per_frame` | `terminal_output` and `terminal_idle` (`TerminalCounters::run_strings`): `String`s `draw_terminal_with` built for a run's text per frame: one per run the run cache missed and had to shape (a blank run, or a run the cache holds, builds none: the cache is asked with the run's cells, compared character by character). Before `perf/terminal-paint` one per run, blank ones included |
| `color_lookups_per_frame` | `terminal_output` and `terminal_idle` (`TerminalCounters::color_lookups`): calls of `terminal_cell_effective_colors` per frame: one per cell whose colors (`fg`, `bg`, `inverse`) differ from the cell before it in its row, resolved once for the background loop and the glyph loop alike. Before `perf/terminal-paint` three or more a cell |

`editor_style_spans_keystroke`, `editor_style_spans_blink` and `editor_style_spans_scroll` are the keystroke, blink and scroll scenarios again with the input colored by 2000 `style_spans` (every fifth with a `font_size`, every seventh bold) instead of `syntax_spans`: the workload of a rich-text editor. The workflow also prints `BENCH_TIME <scenario> event_ms_median|event_ms_max|frame_ms_median|frame_ms_max` lines: wall time of the input and follow step (where a keystroke's one reshape happens) and of the frame. They are wall time on a shared machine with a software GPU, so they are read next to the counters and never compared or trended.

Three more scenarios give the audit items that are not fixed yet a number to move (`editor_resize`: 20 changes of the size layout is asked for, a frame after each, in the 2,000-node window: the layout epoch moves though no node does, which today forces a full damage walk; the window's pixel size stays, since a real resize also changes the target and repaints in full by itself; `editor_events`: 200 events, alternately a pointer move and an arrow key, each followed by the follow step, in the same window; `editor_labels`). Measured on lavapipe with the code of this PR (so these are the before numbers): `editor_resize` `nodes_fingerprinted_per_frame` 1,418 (of 2,005 nodes: the walk does not enter what a clipping node excludes), `full_walks_per_frame` 1.000; `editor_events` `shaped_fields_calls_per_event` 1.000, `shaped_fields_nodes_visited_per_event` 2,005 (every node), `stamp_hash_bytes_per_event` about 59,100 (several whole-text hashes an event: the follow check, the extent check, the line-block check of a paint); `editor_labels` `measure_shapes_per_layout` 990 (about 3.3 measures per label: taffy probes a flex item more than once per pass; the split was not examined).

Expected numbers for the 400-line input (before culling and the display-span fast path, then after; the CI Bench run is the proof): `glyphs_emitted_per_frame` about 23,200 before, about the visible lines' glyphs (roughly 40 lines x 60 columns, plus a line of margin either side, so about 2,400 to 3,500) after, in all three scenarios; `display_span_maps_per_frame` 7,876 before, 0 after (no folds and no whitespace display, so the offsets are the identity and the spans are used as they are). `shapes_per_frame` and `damage_area_fraction_per_frame` do not change (2.0 and 1.0 for a keystroke) for a keystroke). The caret-blink damage (`perf/field-overlay-damage`) changes `damage_area_fraction_per_frame` of `editor_blink` only: from 1.0 (the whole window repainted on every toggle) to about the caret's rect over the window's, roughly 20 x 24 px of 1100 x 700, well under 0.01; `editor_keystroke` and `editor_scroll` stay at 1.0 for now (their content and scroll changes damage the whole input, as the input fills most of the window). A blink that stays at 1.0 means the caret's rect was not known (its input was not painted in the state the damage walk recorded) and the whole input was damaged.

Expected `editor_resize` numbers after `perf/incremental-damage-after-layout` (expectations until a CI Bench run on the branch confirms them; the before numbers are in the paragraph above): `nodes_fingerprinted_per_frame` about 0 (was 1,418), `full_walks_per_frame` 0.000 (was 1.000) and `incremental_walks_per_frame` 1.000 (was 0.000): a layout pass that leaves every node's computed box where it was no longer counts in `Tree::layout_epoch`, so the damage walk stays incremental and visits only what was written. `damage_area_fraction` stays 0 (nothing paints).

Expected `editor_pointer` numbers (about 2,000 background nodes: a clipping container of 1,000 boxes and a scroll view of 600 rows, both skipped below their own node when the pointer is over the input, and a plain container of 400 boxes that every walk enters): `hit_tests_per_move` 4 before, 1 after (also with undo history on in the input: an event that cannot edit opens no history action and so does not write the input); `hit_reused_per_move` 0 before, 3 after; `hit_visits_per_move` about 4 x 405 = 1,620 before, about 405 after (root, the plain container and its 400 boxes, the two clipping nodes, the input). The 400 boxes are what remains: a node that does not clip may be overflowed by its children, so its subtree is entered. The before numbers are what the same walks did on the base commit (it has no counters, so they are derived: four walks of the same tree); the CI Bench run is the proof.

Expected `editor_events` numbers (`perf/event-sweeps`, renderer audit F7; the CI Bench run is the proof): `shaped_fields_calls_per_event` 1.000 before and after; `shaped_fields_nodes_visited_per_event` 2,005 before (every node of the window, on each call), 1 after (the one text input: `Tree` keeps the set of its text inputs, updated where a node is inserted or removed, and `shaped_fields` and `bar_fields` look at those only); `stamp_hash_bytes_per_event` 59,105 before (the whole text, several times per event: the follow stamp, the extent stamp and the line-block stamp each hashed it on every check), 0 after (the events of this scenario, a pointer move or an arrow key, edit nothing, and an input's text keeps the hash taken of it until it changes). A keystroke hashes the text once, not once per stamp check.


Expected numbers of the shared layout memo (`perf/shared-layout-memo`; the base is the counters before it, 2.0 shapes a keystroke): `editor_keystroke` `shapes_per_frame` 2.0 before, 1.0 after (`paint_shapes_per_frame` 1 -> 0, `field_builds_per_frame` stays 1: the follow step's geometry shapes the edited text once, and the frame's paint takes that layout from the memo instead of shaping it itself), `memo_hits` 150 (3 a frame: the follow step's two and the paint's, which asks the memo once because the node's own pinned entry is stale after an edit); `editor_blink` and `editor_scroll` stay at 0.0 shapes a frame. A frame of unchanged text answers from the entry its node pinned (`TextRenderer::field_pins`) and does not ask the memo, so the paint adds nothing to `memo_hits` there. `shaped_bytes_per_frame` of a keystroke is about 23,700, half of what two shapes of the 400 lines cost (the before is derived: the text was shaped twice). These were measured before the node pin was added (a local run, since then CI only): the Bench run is the proof. The window renderer and the Python extension's per-thread shaper share one memo (`TextRenderer::share_field_memo`), so the real app shapes a keystroke once for the caret, the IME's rect and the paint together, not once per renderer; this bench has one renderer, so only the first part is in these numbers.
`editor_bar_fade` (`perf/scrollbar-fade-damage`) is the scrollbar's own scenario: the input's bar auto-hides (`scrollbar_show` `auto_hide`, hide delay 600 ms, fade-out 300 ms on the synthetic clock), one wheel step shows it, 15 frames let the scroll settle, then 60 frames with no input while the bar waits and fades out. It prints `frames` (60), `fade_frames` (frames that damaged anything: the ones where the bar's visibility changed, about the 300 ms of the fade, so around 19), `damage_area_fraction_per_frame` (mean over all 60) and `damage_area_fraction_per_damaged_frame` (mean over the fade frames). Expected: before the change every fade frame damaged the input's whole painted rect, which fills the window here, so `damage_area_fraction_per_damaged_frame` was about 1.0 (and `per_frame` about `fade_frames / 60`); after, a fade frame damages only the bar's rect (track, thumb, arrows, plus a 2 px margin), so the figure is the bar's area over the window's, well under 0.02 for a bar a few pixels wide along the input's height. The CI Bench run is the proof.

Expected `editor_labels` numbers (`perf/measure-cache`, renderer audit F8; the CI Bench run is the proof): `measure_calls_per_layout` stays 990 (taffy asks as often as before), `measure_shapes_per_layout` 990 before and 0.0 after, `measure_hits_per_layout` 0 before and 990.0 after. `TextRenderer::measure` is answered from a bounded memo kept by the text, every styling input, the width and the fonts; the setup layout (not counted) shapes each label twice (600 shapes for 300 labels: the longest-line probe and the zero-width probe; the third ask, the final width `fit_size` computes, is the longest line rounded up plus 2 px, and a text that fits whole has the same size at every wider width, so the first probe answers it), and every later pass asks only for sizes it already has. The same setup run as a unit test (`fit_content_labels_are_not_shaped_again_by_later_layouts`): the first layout 1,800 calls, 600 shapes, 1,200 hits; the 10 counted layouts 9,900 calls, 0 shapes, 9,900 hits (990 each). If a pass ever asks for a width the setup did not (a label wider than the container, so it wraps), that is one shape per label and new width, so at most about 330 a pass in this scenario.

`editor_select_all` and `terminal_output` (renderer audit F9 and F10). `editor_select_all`: the 400-line input with `selection_foreground` set and all of the text selected (`select_all_text_field`), 20 frames, the highlight's color alternating so that the input repaints in full each frame. `terminal_output`: a 120 x 40 terminal in the window, every row ten words of nine letters in four colors with a space after each, then blanks (20 runs of one ink a row, 10 of them words), 200 frames each scrolling the grid up by one row and writing a new bottom row, printed as `terminal_output ...`; then 50 frames with no output in which only the cursor's blink phase flips (the one wake an idle terminal has), printed as `terminal_idle ...`. Both are GPU-based like the others and skip with no adapter. Measured before the fix (CI Bench run 1532): `editor_select_all` `selection_rect_tests_per_frame` 921,844 for `glyphs_emitted_per_frame` 2,429 (about 380 rectangles a visible glyph: the scan stopped at a glyph's own line and the follow step had scrolled the last lines into view). Expected after the selection index (an expectation until a CI Bench run on `perf/selection-scan` measures it; nothing here was run): `selection_rect_tests_per_frame` about equal to `glyphs_emitted_per_frame` (one rectangle a line, one test a glyph; fewer when `selection_foreground` skips a glyph's line, none for lines the selection does not cover). `terminal_output` per frame: `run_strings_per_frame` 800 (40 rows x 20 runs), `cells_hashed_per_frame` 4,800 (the grid, fingerprinted once a frame), `color_lookups_per_frame` 10,360 (per row 120 in the background loop plus 120 + 19 run ends in the glyph loop, times 40), `shapes_per_frame` about 400 (the 10 word runs of each of 40 rows have new text after a scroll, so each misses the run cache: the cache is keyed by row and column, and the blank runs are not shaped), `damage_area_fraction_per_frame` about 0.95 (the terminal's box, 1080 x 680 of 1100 x 700). `terminal_idle`: the same `run_strings_per_frame`, `cells_hashed_per_frame` and `color_lookups_per_frame` (the blink phase is in the fingerprint, so each flip hashes the grid and repaints the whole terminal), `shapes_per_frame` 0 (every run is a cache hit) and the same damage. The fixes to measure with them: compare runs without building the `String`, compute each cell's colors once per row, and a revision counter per terminal in place of hashing every cell.

Expected `terminal_output` and `terminal_idle` numbers after `perf/terminal-paint` (renderer audit F10; expectations until a CI Bench run on the branch confirms them; the numbers of the paragraph above are the before ones, measured in CI run 1532). Three changes. (1) Paint: the run cache is asked with the run's cells and compared character by character, so a string is built only for a run that has to be shaped, and each cell's effective colors are resolved once per row (a cell alike its neighbor in `fg`, `bg` and `inverse` takes its colors). (2) Fingerprint: `TerminalState::cells` is a `TerminalCells`, whose only way to write is `DerefMut` (or `set`), and that takes a fresh revision from one process-wide counter; `terminal_fingerprint` hashes the revision in place of the cells, so no writer can leave it stale and an unchanged grid is not read. `DamageStats::terminal_cells_hashed` and its `cells_hashed_per_frame` line are gone: nothing hashes a cell any more, it was 4,800 a frame before. (3) Blink: a focused terminal's blink phase is kept out of the node's base fingerprint (the overlay, as for a text input's caret) and the paint records the cursor's rect in both phases with the damage stamp (`TextRenderer::caret_paint`), so a toggle damages that one cell and not the terminal; an unfocused terminal's phase is not hashed at all (it is not drawn), nor is it where the cursor is hidden or outside the grid. A selection does not matter to it (the cursor is painted last, over whatever is there), a view scrolled into the history does (the whole terminal, as before). `terminal_output` per frame: `run_strings_per_frame` 400 (the 10 word runs of 40 rows, every one new text after a scroll: it equals `shapes_per_frame`, which stays about 400), `color_lookups_per_frame` 800 (20 changes of style a row, 40 rows; was 10,360), `damage_area_fraction_per_frame` about 0.95 as before (every row changes). `terminal_idle` per frame: `run_strings_per_frame` 0 (every run is a cache hit; was 800), `shapes_per_frame` 0, `damage_area_fraction_per_frame` about the cursor's cell with its margin over the window, a few hundredths of a percent (was 1.0). `color_lookups_per_frame` stays 800 there, not 0: a node whose painted rect meets the damage is painted whole and the scene clips it to the damage, so an idle blink still walks every cell's colors; skipping the rows outside the damage rects is the next step and is not part of this change.

Three scenarios measure the audit items that had no counter yet (renderer audit F1, F4 and F6; they only measure: no expectation is claimed until a CI Bench run prints them). `editor_line_blink`: the caret of a one-line input 28 pixels tall flips 200 times; `damage_area_fraction_per_frame` shows whether a blink damages the input's box or a strip as wide as the window (F4's single-line case: `painted_rect` unions the field's row across the visible width). `editor_drag`: 100 steps that each call what a selection drag (`hit_test_position`), a double click (`field_unit_at`) and Home (`field_rows`) call on the text renderer, then the follow step and a frame, in the 400-line input; `field_builds_per_frame` is the layouts those paths build (F1: they have no layout memo of their own if it is above the keystroke's) and `memo_hits` the ones the memo answers. `editor_list_scroll`: 100 wheel steps (up and down) over the 600-row scroll view of the 2,000-node window, a frame after each; `nodes_fingerprinted_per_frame`, `full_walks_per_frame` and `incremental_walks_per_frame` (as `editor_resize`) say whether scrolling falls back to a full damage walk (F6). The keystroke (F1), blink (F4), resize (F6) and terminal (F10) counters above were already there.

They are deterministic: same code, same numbers, on any machine (the text is generated from a fixed seed and the clock is synthetic). The follow step the window runs after each event is included, on the window renderer's own `TextRenderer`; the app's IME path shapes on a second, thread-local one, which these numbers do not count. Without a GPU adapter the test prints a message and passes.

### Bench trend

The Bench workflow ends by running `tools/bench_trend.py compare` on its `BENCH` lines against the committed `docs/bench-baseline.json` (`{scenario: {metric: number}}`) and printing a table: scenario, metric, baseline, now, delta, percent and a status (`new` without a baseline entry, `ok`, `improved`, `REGRESSION`: a counter that rose by more than 5 percent, or any rise from a baseline of 0). It is informational: the step exits 0 even with a regression (`--strict` makes the script exit 1; the workflow does not use it). The job log then holds the results as JSON between `=====BENCH-JSON-BEGIN=====` and `=====BENCH-JSON-END=====`, plus one history line (`{ref, sha, date, results}`) between the `BENCH-HISTORY` markers. No workflow here uploads artifacts, so the log is the record.

To update the baseline (an empty `{}` means every counter shows as `new`): dispatch Bench on `main`, copy the JSON block into `docs/bench-baseline.json`, or save the `BENCH` lines to a file and run `python3 tools/bench_trend.py update bench.txt`. A PR that changes counters on purpose commits the new baseline the same way, from a Bench run of its branch. The output is sorted and stable, so the diff shows only changed counters.

## Live tests that touch the desktop

**Safety first.** `tests/conftest.py` keeps a test run away from your real session: on Linux, unless
`TESS_RE_PRIVATE_COMPOSITOR=1` (`tools/sway_live.sh` and `tools/kwin_live.sh` set it) or `TESS_RE_ALLOW_REAL_SESSION=1` is in the
environment, it removes `DISPLAY` and `WAYLAND_DISPLAY` for the whole run, so every test that opens a window or
uses the clipboard skips ("no display reachable") instead of acting on the desktop. **The maintainer sets
`TESS_RE_ALLOW_REAL_SESSION=1` for a by-hand run on the desktop** (the commands under "Tests that need hardware or
KWin"), and nobody else's session should. A private compositor does not isolate kernel devices (`/dev/uinput`),
the X server or the session bus; `tools/sway_live.sh` unsets `DISPLAY` and `DBUS_SESSION_BUS_ADDRESS` for that reason.

Tests marked live open real windows on the compositor you are running, and skip without one. Two kinds
need to be asked for, because they act on the real session: `TESS_RE_LIVE_INPUT=1` (a virtual pointer or
keyboard from `/dev/uinput`, which moves the real pointer) and `TESS_RE_LIVE_CLIPBOARD=1`
(`tests/test_clipboard_layer_live.py` overwrites the clipboard, saving the previous text in memory and
putting it back; with no clipboard manager that text is lost when the test ends). Under
`tools/sway_live.sh` the compositor is private, so `TESS_RE_PRIVATE_COMPOSITOR=1` is set and the clipboard
test runs without being asked.

## Live tests in a private KWin

The desktop runs KWin; CI and `tools/sway_live.sh` run a tiling wlroots compositor, and the two differ
(where a new window goes, who gets the keyboard when a popup grabs it, how a held popup's grab behaves).
**`tools/kwin_live.sh -- CMD`** runs CMD inside a private, headless `kwin_wayland --virtual`, the same way
`sway_live.sh` does for sway. It is **local only**: CI has no KWin. It starts

* a private session bus (`dbus-run-session` with a config of its own: no service activation, no system bus)
  in a fresh `XDG_RUNTIME_DIR` (mode 700 under the temporary folder), with private `HOME` and `XDG_*`
  folders, so KWin reads and writes none of the desktop's settings;
* `kwin_wayland --virtual --socket pkwin --no-lockscreen --width 1280 --height 720` in that bus.

CMD gets `WAYLAND_DISPLAY=pkwin`, the private `XDG_RUNTIME_DIR` and `DBUS_SESSION_BUS_ADDRESS`,
`TESS_RE_PRIVATE_COMPOSITOR=1`, `TESS_RE_COMPOSITOR=kwin`, `TESS_RE_KWIN_LOG` (KWin's log, where a KWin
script prints) and no `DISPLAY`. The sandbox (`tests/kwin_sandbox.py`, standard library only, also usable as
`with private_kwin() as kwin:`) **refuses to run** when the bus or the runtime directory it would hand out
is the real one or lies outside the temporary folder; at the end it stops KWin and the bus by their process
groups and kills whatever still carries the private runtime directory in its environment (never by process
name), then removes the folder. It never uses `/dev/uinput`: pointer and keys go in through KWin's own
`org_kde_kwin_fake_input`, which any client of a `--virtual` KWin may use.

```bash
# once: a venv with the extension (the wheel is built once per commit) and the one extra library
uv venv ~/.cache/tre-kwin-venv --python /usr/bin/python3.14
uv pip install --python ~/.cache/tre-kwin-venv/bin/python pytest jeepney "$(~/.orca/bots/orchestrator/bin/tre-wheel)"
# then, from the repository (PATH puts the venv's python first)
tools/kwin_live.sh -- tools/with_adapter.sh lvp -- python -m pytest -m live_kwin tests/test_popup_geometry_live.py -q -rs
tools/kwin_live.sh -- tools/with_adapter.sh lvp -- python -m pytest tests/test_first_present_live.py -q -rs   # the [kwin] variants
```

`jeepney` (pure Python) is for D-Bus with file descriptors: KWin's screenshot interface
(`org.kde.KWin.ScreenShot2`, which the private KWin allows any client) and the KWin script that lists
windows. Without it the KWin variants skip with that reason.

**Writing a test for both lanes.** Ask for the `compositor` fixture (`pytestmark =
pytest.mark.usefixtures("compositor")`): the test runs once, as `[sway]` in `sway_live.sh` and as `[kwin]` in
`kwin_live.sh`, and the other variant skips with its reason (the `[kwin]` variant carries the `live_kwin`
marker, which skips everywhere that is not the KWin lane, CI included; use the marker alone for a test that
only makes sense on KWin). Ask the compositor through `tests/live_compositor.py` and not through `swaymsg` or
`grim`: `screenshot()`, `pixel(x, y)`, `output_rect()`, `toplevel(title)` (the mapped window, or None while it
is held) and `input_device()` (pointer `move`/`click`/`press`/`release` and `key("Escape")`), each answered by
sway's tools in one lane and by KWin's D-Bus, a script in its log and its fake input in the other. Where the
two compositors really differ, write both answers into the test (a dict keyed by `compositor`, with the reason
in a comment), so a change on either side shows, and ask for `pinned_compositor` instead: its sway variant skips on
a CI runner, whose Ubuntu sway is older than the one the answers were taken from. The protocol-log helpers of
`test_first_present_live.py` read both libwayland timestamp formats.

**The pull-request rule:** the body of every PR states the live-compositor result in one line, `sway: x
passed, KWin(virtual): y passed`, or `... / not applicable` with the reason (no live test touches the
change). Run the live tests the change touches in both lanes before opening it.

### What the KWin lane covers

`[kwin]` variants of: `test_first_present_live.py` (window: hold, `ready()`, deadline two-sided bound,
background color), `test_first_present_layers_live.py` (layer surface and popup: hold, `ready()`,
deadline, configure ack while held, settings made while held, parent closed while held),
`test_popup_geometry_live.py` and (with PR #346) `test_popup_edge_margin_live.py` (placement by the body,
flip by the body, edge margin), `test_popup_grab_live.py` (grab, click away, keyboard, Escape, a held
popup), `test_hidden_window_live.py`, `test_resize_present_cap_live.py` and `test_timer_animation_live.py`
(a window hidden by minimizing, a window covered by a fullscreen one, a size change; through
`live_compositor.window_action`), `test_compositor_differences_live.py`; and the pointer-driven tests of
`test_layer_window_live.py` (through `live_compositor.LayoutPointer`; it also gives a sway without
`pywayland` a virtual pointer, so they run there too). `test_kwin_lane_live.py` checks the sandbox itself from
inside. `test_window_controls.py` and `test_window_titlebar.py`, which are listed below as hand-run on a
floating compositor, pass in this lane unchanged. `test_wayland_drop_live.py` (typed drops from a second
Wayland client acting as the drag source, through `live_compositor.input_device()`; it is written for both
compositors, but its `[kwin]` variant has not been run yet) belongs to the same family, and so does
`test_wayland_drag_out_live.py` (a tre window starts a drag with `Window.start_drag` and a second
Wayland client, `wl_drag_target.py`, takes the drop; written for both compositors, run on neither yet).

### What differs in KWin

Each row is pinned by a test, so it stays true.

| What | KWin (virtual) | sway (headless) | Test |
|---|---|---|---|
| A new toplevel | keeps the size it asked for (200x200), centered, with a title bar of its own | tiled over the whole output, size ignored | `test_compositor_differences_live.py` |
| Keyboard while a popup holds a grab (the bar below asked for `keyboard="none"` or `"on_demand"`) | goes to the popup: the focused node gets `key_down`, Escape included (the TRE-REQ-024 finding: an `xdg_popup` grab owns the keyboard) | stays with the bar (or nobody): the popup never hears the key | `test_popup_grab_live.py` |
| Escape with a grabbing popup | the compositor does not end the popup; the key is the popup's | same: nobody ends it | `test_popup_grab_live.py`. The `PopupWindow` docs used to say Escape dismisses; it does not on either compositor (corrected in `layer-window.md` and the stub), an app closes the popup from a `key_down` handler |
| Click away while a popup is **held** (`first_present`) | ignored: the grab is inert until the popup is mapped; `ready()` shows it | dismisses the unmapped popup (`closed`, reason `dismissed`); it is never shown | `test_popup_grab_live.py`. The grab has to be requested with the role (a grab cannot be asked for after the first commit), so tre cannot defer it |
| Same everywhere (no difference found) | first present hold/`ready()`/deadline, layer surface and popup mapping, popup placement by the body and flip by the body, edge margin | same | the `[kwin]`/`[sway]` pairs |

### What could not be ported, and why

* **IME (`ime_offset`, the input-method tests of `test_layer_window_live.py`):** they drive a fake
  `zwp_input_method_v2` client (`tests/wlr_input_method.py`); KWin does not offer `zwp_input_method_manager_v2`
  (checked in `test_kwin_lane_live.py`).
* **Output hot-plug (7 tests in `test_layer_window_live.py`):** they add and remove outputs with `swaymsg create_output`;
  a `--virtual` KWin takes `--output-count` at start and has no command to add or remove one while it runs.
* **`test_a_transparent_bar_shows_the_desktop_behind_it`:** written against `grim -o` and sway tiling a window
  behind the bar.
* **The a11y tests, `test_layer_focus_live.py`, `test_clipboard_layer_live.py`, `test_connection_lost_live.py`:** need
  `at-spi`/`dbus-fast`, a sway-only layout (two exclusive layers), a data-control clipboard tool, and two sways of
  their own; not run in the lane.
* **#248 (the 10,000 commits a second after a fullscreen change on RADV):** `test_resize_present_cap_live.py` passes in
  the lane on lavapipe and on RADV, so it does not reproduce there: the burst needs the real KWin (DRM output,
  dmabuf feedback) and stays a by-hand check.
* **Real hardware:** a virtual KWin draws on the CPU and has one output; DP-1/HDMI-A-1 placement, real GPU
  pacing and the `TESS_RE_LIVE_INPUT=1` tests stay by hand (see below).

## Tests that need hardware or KWin

CI and a private headless sway cannot run every live test. The `live-sway` CI job runs the suite
inside `tools/sway_live.sh` with lavapipe, so layer windows, popups, clipboard, hidden-window and the
other compositor tests run on every pull request that runs Python tests. These skip there, each with
its reason, and run **only by hand** (CI has no display, no real GPU and no KWin; there is no
self-hosted runner). Run each group before a release, on a desktop you can watch, on the second
monitor (HDMI-A-1). Each command opens windows.

| Group | Tests | Why it cannot run in CI | Command |
|---|---|---|---|
| Floating compositor (KWin) | `test_window_controls.py::test_a_live_maximize_and_restore_fire_maximized`, `test_window_titlebar.py::test_live_decorations_and_inset` (2) | sway tiles the window and ignores its size, decorations and maximize. They also pass in a private KWin (`tools/kwin_live.sh`, above); run them on the desktop for the real one | `TESS_RE_ALLOW_REAL_SESSION=1 .venv/bin/python -m pytest tests/test_window_controls.py tests/test_window_titlebar.py -q -rs` |
| Real GPU, video memory | `test_gpu_memory_live.py` (3), `test_gpu_shared_live.py` (3) | `drm-total-vram` is a real driver's per-process figure; lavapipe has none | `TESS_RE_ALLOW_REAL_SESSION=1 env -u VK_ICD_FILENAMES .venv/bin/python -m pytest tests/test_gpu_memory_live.py tests/test_gpu_shared_live.py -q -rs` |
| Real GPU, pacing | `test_present_mode.py::test_an_animating_window_is_paced_by_default` (1) | lavapipe draws on the CPU, so CPU time says nothing about pacing | `TESS_RE_ALLOW_REAL_SESSION=1 env -u VK_ICD_FILENAMES .venv/bin/python -m pytest tests/test_present_mode.py -q -rs` |
| Synthetic input | `test_layer_window_live.py` (3 marked `live_input`) | `/dev/uinput` makes a system-wide device the **real** compositor reads: it moves the real pointer, clicks and types on your session. A private sway does not read it, so they must never run unattended or in CI | `TESS_RE_ALLOW_REAL_SESSION=1 TESS_RE_LIVE_INPUT=1 .venv/bin/python -m pytest tests/test_layer_window_live.py -q -rs -k "real_pointer or keyboard_none or negative_margin"` (watch the screen; keep other windows closed) |
| Real tablet | `tools/tablet_kit.py` (an attended kit, not a test; see "Tablet kit" below) | no private compositor has a tablet and `/dev/uinput` is never used for it, so only a real pen can show what the hardware sends | `TESS_RE_ALLOW_REAL_SESSION=1 TESS_RE_TABLET_KIT=1 python3 tools/tablet_kit.py` (owner only, a pen in hand) |
| Benchmark | `test_virtual_list_benchmark.py` (1) | a timing run, opt-in by design | `TESS_RE_ALLOW_REAL_SESSION=1 TESS_RE_RUN_BENCHMARK=1 .venv/bin/python -m pytest tests/test_virtual_list_benchmark.py -v -s` |

One more check is the maintainer's by hand, and has no test: whether KWin actually **focuses** a window launched with
a token from `request_activation_token` (the token round-trip itself is tested in `tests/test_activation_token.py`).
Launch an app from a `LayerWindow` button with the token in `XDG_ACTIVATION_TOKEN` and see that its window is
focused, then without the token and see that KWin holds it back.

These 13 are an explicit exception to "every test runs somewhere automatically": run them by hand and
say in the release notes that you did, with the machine's GPU and compositor.

## Tablet kit

`tools/tablet_kit.py` (new) is an attended kit for TRE-8: it shows that a real pen reaches `tablet` listeners on
a layer surface (and, with `--window`, an ordinary window). A bot never runs it, CI has no tablet, and it
needs `TESS_RE_ALLOW_REAL_SESSION=1 TESS_RE_TABLET_KIT=1`. It opens on HDMI-A-1 only (it refuses when that
screen is missing and has no option for another), has no quit key (it ends after `--seconds`, 90 by default,
300 at most), sends no input of its own, and writes one JSON line per event and a last `summary` line to
`tablet_kit_results.jsonl`.

Run it on a desktop you can watch, with a graphics tablet or a pen display, then check against the summary:

1. Hover in and out, then draw with the pen: `phases` has `proximity_in`, `move`, `down`, `up`, `proximity_out`;
   `strokes_balanced` and `hovers_balanced` are `true`.
2. Press harder and softer: `pressure_max` is above 0.5 and well below 1 for a light stroke.
3. Tilt and twist the pen if the tablet senses them: `tilt_x`, `tilt_y` and `twist_max` move; otherwise they stay 0.
4. Press each barrel button while the tip is down: `buttons` lists `barrel` (and `barrel2` if it has two).
5. Turn the pen over to the eraser end: `tools` lists `eraser` as well as `pen`.
6. `pointer_events` is 0 on sway. On KWin it says whether the compositor still sends a pen as pointer events to
   an app that listens (the open question in the guide); note the number whichever it is.
7. The window pixels fall where the pen is (the label shows the last report; the corner of the area is near
   (0, 0) after the area's offset), at the screen's scale.

Write the results (compositor, tablet, each line above as pass or fail, the summary) into the pull request or
`LOG.md` **before** deleting the log and `tools/tablet_kit.py`: the kit goes once its results are written down.

## Known gaps

Behavior CI does **not** cover, so a change there is checked by hand:

* **Escape cancels an X11 drag (`tests/test_x11_drag_out_live.py::test_escape_cancels_the_drag`).** The test is
  **skipped** in CI: the private sway has no keyboard on its seat, so Xwayland has no keymap with an Escape key
  and the test cannot press one. The Escape-cancel of an X11 drag-out is therefore *not* covered by CI; run the
  test by hand on a desktop with an X11 session (or Xwayland with a keyboard) before changing `xdnd_x11.rs`.
* **Session lock on a real GPU and a real keyboard.** The lock tests (`test_session_lock_live.py`) run on lavapipe in a private
  sway whose only keyboard is a virtual one: they type a password (the `us` layout), dead keys (`us(intl)`) and a compose key
  (`compose:ralt`) into the secret input and check the exact bytes the engine writes, and the manual `kwin-orca.yml` run checks
  that Orca speaks none of the characters of a password field in an ordinary window. Not covered: the owner's own keymap, a real
  GPU and a real multi-monitor session lock, and a screen reader on a lock surface (KWin has no `ext_session_lock_v1`).
* **Session lock's authentication on the owner's own machine.** `tools/ci_lock_system_test.py` runs in CI, as root in the job
  container, with a throwaway account: the real `install.sh`, the packaged PAM file with the real `pam_unix` and
  `pam_faillock`, the failure counters, the helper killed mid-attempt and a broken install. It cannot prove the PAM
  stack and account of the owner's own system (password aging, other modules, a different hash), the owner's own keymap, a
  compositor session on real hardware, or suspend and resume: those stay with the owner (`--verify` and a
  real session). The test is written to refuse to run outside the CI container.

## Runners

The Linux CI jobs run on `ubuntu-24.04`, not `ubuntu-latest`: on 26.04 the `engine-render` GPU tests
(llvmpipe) segfaulted and a restored cargo cache pinned pyo3 to the old image's Python 3.12 (a
`-lpython3.12` link error), which turned `main` red on 2026-11-02. Move the pin when 26.04 passes a full run.
`docs.yml` and `wheels.yml` still use `ubuntu-latest` (no GPU tests there).

## Helper scripts

Small scripts in `tools/` take over the routine parts of the workflow. All of them read before
they write, and the ones that change something (`pr_chain.py`, `board.py move`/`create`,
`restamp_version.py`) do nothing until told to (`--yes`, `--apply`) or show a dry run first.

| Script | What it does |
|---|---|
| `tools/status.sh` | Branch, the chain of local branches, unpushed work, version, the newest `LOG.md` section and the board, in one screen. |
| `tools/branches.py` | The local branches as a tree: commits over the parent, merged, pushed. |
| `tools/tests_for.py` | The clippy, cargo and pytest commands that cover the files you changed (by name match; it runs nothing). |
| `tools/with_adapter.sh` | Runs a command on one GPU adapter: `radv`, `lvp` (llvmpipe) or `fallback`. |
| `tools/tablet_kit.py` | An attended kit for real tablet hardware (owner only; needs `TESS_RE_TABLET_KIT=1`; HDMI-A-1, no quit key). See "Tablet kit". |
| `tools/sway_live.sh` | Runs a command inside a private headless sway, for the live `LayerWindow` tests, and shuts it down. |
| `tools/kwin_live.sh` | The same for a private headless KWin (own bus and runtime directory; local only): [Live tests in a private KWin](#live-tests-in-a-private-kwin). |
| `tools/pr_chain.py` | Status, push, open, retarget (with the close and reopen that start CI), wait, merge and cleanup for a stack of branches. |
| `tools/board.py` | The project board: `status`, `move` (Done needs `--approved`) and `create` (an issue into Backlog or Ready). |
| `tools/check_version.py` | Every place the version lives agrees; `--expect V --pypi` before a release. |
| `tools/restamp_version.py` | Re-stamps "X.Y.Z (#N)" notes written for a version that was released without that work. |
| `tools/wrapup.py` | What `LOG.md`, the docs and the board still need after a piece of work. |
| `tools/bench_tree_build.py` | Times building a tree through the Python API: `add_child` at 1k, 5k and 20k siblings, `create`, `set`, a 3,100-node tree, and `build`, `apply` and `set_children` (medians, run by hand; no CI assertion). |
| `tools/vram_probe.py` | How much GPU memory a window holds: one, two or five windows, a bar, a full-screen overlay, each in its own process on the current Wayland session. |
| `tools/xdnd_source.py` | A ctypes XDND drag source, to drive X11 file drops with nobody holding the mouse. |
| `tools/xdnd_target.py` | A ctypes XDND drop target (the other half of `xdnd_source.py`): accepts or refuses a drag, reads the data after the drop, prints JSON; used by `tests/test_x11_drag_out_live.py` for the X11 drag source. |
| `tools/check_shaders_live.py` | A live check of the shader pipeline on the machine it runs on (#91): a video-style input repainting every frame, an effect across real resizes, and idle and animated CPU; prints PASS/FAIL. |
| `tools/check_agent_docs.py` | `AGENTS.md` is at most 150 lines and about 2,000 tokens, its backticked paths exist, no LAN address or home path; `CLAUDE.md` only imports it (`--fix` restores it); a `verify.sh` step and its own `agents-md.yml` workflow. |
| `tools/graphify_agents.py`, `tools/graphify_refresh.sh` | Write the graphify section of `AGENTS.md` after a graphify upgrade; refresh the code graph when sources are newer (the `Stop` hook). |
| `tools/gen_python_api.py`, `tools/gen_rust_api.py` | Regenerate `docs/api/python.md` (from `python/tess_re/_core.pyi`) and `docs/api/rust.md` (from rustdoc JSON); the CI docs job fails when either page is stale. |
| `tools/doc_examples.py` | Runs the examples marked `<!-- doctest -->` in `docs/guide/*.md` headless against the built extension, one namespace per page; a failing block prints `page:line` and the error and the run exits 1 after every page ran. CI runs it after "Run every example"; [how to mark a block](#examples-in-the-guide-pages). Its logic is tested by `tests/test_doc_examples.py`, which needs no extension. |
| `tools/ci_lock_system_test.py` | **CI only; it refuses to run anywhere else** (needs `TESS_RE_CI_SYSTEM=1`, root and a container). The session lock's real-root, real-PAM proof: runs the real `install.sh`, authenticates a throwaway account through the packaged PAM stack, counts failures in the private tally directory, kills the helper and breaks the install; removes the account and the files afterwards. Each phase has a floor of assertions that must run and pass (`PHASE_FLOORS`; a degraded run exits 1). Wired into the Rust job (everything but the template CLI) and the Python job (the template CLI exits 64 on a broken install). Its pure parts, the floor included, are tested by `tests/test_ci_lock_system_test.py`. |

## Examples in the guide pages

A guide page keeps its code from drifting away from the API by running it: `tools/doc_examples.py` runs the
Python blocks a page marks, on the built extension and with no display (it removes `DISPLAY` and
`WAYLAND_DISPLAY`, so `App.run()` returns `None` at once and nothing opens a window; a block that takes
longer than a minute ends the run with a stack trace). The marks are Markdown comments, so the site shows
ordinary `python` blocks:

- `<!-- doctest -->` on the line directly above a ```` ```python ```` fence runs that block.
- `<!-- doctest skip -->` the same, for a block that needs a compositor, a GPU or the network: it is counted
  as skipped and never run.
- `<!-- doctest-setup`, the code, then `-->` on a line of its own, anywhere on the page, is a hidden setup that
  runs before every block of the page (a `Window`, the nodes the prose takes for granted). A page can have
  several; they run in order. Do not write `-->` inside it.
- All the blocks of a page share one namespace, so a later block sees the names an earlier one made, as the
  prose does. The expected result is an `assert` in the block; a block that raises, or calls `sys.exit`,
  fails and the report says `docs/guide/page.md:LINE` (the real line of the failing statement).
- Unmarked `python` fences are prose and never run. A marker that is not directly above a ```` ```python ````
  fence, or a fence or setup comment that is never closed, is an error.
- The root of a window has a default padding and gap of 16: a block that asserts layout numbers needs
  `window.root.set(padding=0, gap=0)` in the page's setup. `Event.position` does not exist (use `window_x` and
  `window_y`), and `node.on(event, ...)` replaces an earlier listener for that event on the node.
- A block that starts a shell (`terminal`), loads a file the reader supplies or changes process-wide state
  (`set_system_fonts`) is left unmarked or marked `skip`.

Run it where the wheel is installed: `python tools/doc_examples.py` for every page, or name one
(`python tools/doc_examples.py docs/guide/layers.md`). `tools/ci_plan.py` schedules it for a change to a guide
page, to the tool, or to anything that reaches the Python surface.

## Raw key log

When a key does not arrive the way it should (a chord with no modifier, a key that turned into
text), set `TESS_RE_KEYLOG=/path/to/file` before starting the app. Every raw keyboard event and
modifiers change of a `winit` window is then appended to that file as one JSON line, flushed at
once (unset, nothing is formatted or written). It is a debugging aid that records everything typed, passwords included (it
knows nothing about `obscured` fields): never leave it on, and treat its file as a secret. A key line is
`{"mono": 12.5, "ev": "key", "state": "pressed", "repeat": false, "logical": "Named(Backspace)",
"physical": "Code(Backspace)", "text": null, "text_all_mods": null, "key_no_mods": "Named(Backspace)",
"mods": {"shift": false, "ctrl": true, "alt": false, "meta": false}, "sent": ["Key", "KeyPressed"]}`:
`mono` is seconds on `CLOCK_MONOTONIC` (Python's `time.monotonic()` on Linux), `mods` the window's
modifiers at that moment, `sent` the kinds of input event the engine forwarded for the key
(`Key`, `KeyPressed`, `TextInput`, a clipboard event, ...; empty when it swallowed the key). A
modifiers line is `{"mono": ..., "ev": "mods", "mods": {...}}`. The file holds what was typed:
enable it only for a diagnosis. Layer surfaces read the keyboard through xkbcommon, not `winit`,
and are not logged.

## Accessibility update log

When a screen reader does not follow the focus, set `TESS_RE_A11Y_LOG=1` before starting the app. Every accessibility
update the engine hands to the platform (a `Window`, a `LayerWindow` or a `PopupWindow`) then prints one line on
stderr: `A11Y_UPDATE mono=12.500 window=WindowId(..) nodes=9 focus=Button:Save moved=yes`. `focus` is the node the update
names as focused (the root when nothing is), `moved` says it differs from that window's previous update. No line after
a key means no update was pushed; a line without `moved=yes` means tre's focus did not move. Unset, nothing is formatted.

## Checking transparent windows on a new platform

Transparency, blur-behind and click-through depend on the OS and compositor, and
the test suite can only prove them on the machine it runs on. On Windows, macOS,
GNOME or any other desktop, run `python tools/check_transparency.py`: it opens
a frameless transparent window, steps through three phases (normal,
click-through, normal) and prints a report to paste into the issue. The lines
marked LOOK need your eyes.

## Building this documentation site

```bash
pip install mkdocs mkdocs-material
mkdocs serve   # live preview at http://127.0.0.1:8000
mkdocs build   # static site in site/
```

!!! note
    Don't use `pip install '.[docs]'` for this — installing extras from a
    local `pyproject.toml` always builds the base package too (Tesserae Engine's
    real Rust extension), which needs a full Rust toolchain and
    `fontconfig` dev headers you don't need just to build docs. The
    plain install above only ever runs `mkdocs`, never imports `tess_re`.

## Project discipline

This project holds itself to one discipline end to end for every real
change: investigate → plan → implement → test → document → commit. See
the GitHub project [Tesserae Rendering Engine](https://github.com/users/mindderivative/projects/3) (0.5.0 on; its
README describes how a step is recorded),
[`BUILD_TRACKER_ARCHIVE_0.4.md`](https://github.com/mindderivative/tess-re/blob/main/BUILD_TRACKER_ARCHIVE_0.4.md), and
[`BUILD_TRACKER_ARCHIVE_0.3.md`](https://github.com/mindderivative/tess-re/blob/main/BUILD_TRACKER_ARCHIVE_0.3.md) for the
milestone-by-milestone history this discipline has produced, and
[Architecture](architecture.md) for the design principles that shape it.

Commit messages match the existing history's style (see `git log`); real,
empirically-verified findings are preferred over assumptions — a claim
about behavior is checked by actually running the code, not inferred
from reading it alone.

## The API pages

[`docs/api/rust.md`](api/rust.md) and [`docs/api/python.md`](api/python.md) are
generated, not written by hand. Regenerate them when a public item changes:

```bash
# Rust: rustdoc's JSON, then the page (descriptions come from doc comments;
# tools/rust_api_descriptions*.json replaces any that read badly)
for c in engine-core engine-render engine-platform; do
  RUSTC_BOOTSTRAP=1 cargo rustdoc -p $c --lib -- -Z unstable-options --output-format json
done
python tools/gen_rust_api.py

# Python: from python/tess_re/_core.pyi (the Node and Window property and event
# tables are at the top of the script)
python tools/gen_python_api.py
```

Write a doc comment's first sentence as the one-line description a reader
wants: it is what the page shows.

## Publishing a dev build

A dev build of `tesserae-engine` for the local Forgejo package index (never PyPI, never a tag; the page
[Install from the local Forgejo](install-local.md) says how to install it) is built by one manual workflow run per merge worth
testing: Actions, Dev wheel, Run workflow, ref `main`, version `X.Y.Z.devN` on the current minor line with the next patch
(for example `0.6.18.dev10`). A published version can never be overwritten, so use a new `N` each time; the job prints
the install command. The local install page names the build it was checked with.
