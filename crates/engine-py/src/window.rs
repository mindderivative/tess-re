//! `PyWindow` (§8's own sketch, split back out of `App` at exactly the
//! step `App`'s own module doc comment predicted -- §14 step 14, §11.1
//! multi-window). Owns one `Tree`, its root, and its own size/title,
//! per window instead of assumed singular. `window.create(kind, ...)`
//! and the rest of its Python methods live in the `window_*` modules.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use engine_core::{NodeId, NodeKind, PaintProperties, Tree};
use peniko::Color;
use pyo3::class::{PyTraverseError, PyVisit};
use pyo3::prelude::*;
use taffy::prelude::{Rect as TaffyRect, Size, Style, length};

use crate::dispatch::{CompletionRegistry, HandlerMap, SharedCompletions};
use crate::dock::{self, SharedDockState};
use crate::listeners::WindowListenerMap;
use crate::terminal::TerminalSession;
use crate::thread_bound::{ThreadBound, thread_bound_shell};

const PADDING: f32 = 16.0;
const GAP: f32 = 16.0;

/// M33 Phase 2 (§4, §5, §8): a `Window`'s own real width/height,
/// shared the identical way `HandlerMap`/`SharedDockState` already
/// are -- `Cell`, not `RefCell`, since `u32` is `Copy` and
/// every real access is a plain get/set, never a borrow that could
/// outlive a single statement. Closes the real, stated v1 limit M32
/// Phase 2 left open: a live, winit-driven resize used to reach only
/// `WindowRuntime`'s own separate, non-shared `u32` copy, never this
/// `PyWindow`'s own fields -- `App::run`'s own `WindowSetup`/
/// `WindowRuntime` now clone this same `Rc<Cell<u32>>` instead of
/// copying its value once at startup, so a real resize's own `.set()`
/// call is immediately visible to every `self.handles.width`/`self.handles.height`
/// read, live.
pub(crate) type SharedSize = Rc<Cell<u32>>;

/// `unsendable` (owns `Rc<RefCell<Tree>>`, §9) -- named `Window` to
/// Python, matching `Node`'s own "renamed to match what Python actually
/// sees" precedent (`tess_re.Window`, not `tess_re.PyWindow`); kept as the
/// `PyWindow` identifier on the Rust side since that's the name §8/§11.1
/// use throughout `ARCHITECTURE.md`.
///
/// `handlers` holds every stored Python callback -- `node.on(...)`
/// listeners and a canvas's `draw`, a virtual list's `materialize` and
/// `size_hint` -- a real case of §8's own review note: "storing a long-lived `PyObject` callback... is a
/// new risk class... unless the `#[pyclass]` implements `__traverse__`/
/// `__clear__`," which `node.rs`'s own module doc comment deferred
/// exactly this long, "until something actually stores one." Confirmed
/// directly against pyo3 0.29.2's own real API before implementing
/// (`tests/test_gc.rs`): no `#[pyclass(gc)]` flag exists or is needed in
/// this version -- a `#[pyclass]` simply implementing `__traverse__`/
/// `__clear__` in its `#[pymethods]` is enough to opt into cyclic GC
/// support, see below.
///
/// `handlers` is an `Rc<RefCell<...>>`, not a plain field, because
/// `node.on(...)` (in `node_events.rs`) needs to write into the *same*
/// map from a `Node` Python object that holds no back-reference to this
/// `PyWindow` -- shared the exact way `tree: Rc<RefCell<Tree>>` already
/// is between a `Window` and every `Node` it hands out.
#[pyclass(name = "Window", subclass)]
pub struct PyWindow(ThreadBound<WindowState>);
thread_bound_shell!(PyWindow => WindowState);

/// `Window`'s state (M96: behind a `ThreadBound`, see `thread_bound`).
/// 0.4.0 M6: the handles a window shares with `App.run()`'s frame loop --
/// each an `Rc` (or a copy), so the run clones this once rather than
/// copying field by field into its own structs.
#[derive(Clone)]
pub(crate) struct WindowHandles {
    pub(crate) tree: Rc<RefCell<Tree>>,
    pub(crate) root: NodeId,
    pub(crate) width: SharedSize,
    pub(crate) height: SharedSize,
    pub(crate) handlers: HandlerMap,
    /// M4 Phase 9 (§11.4): real docking state -- `DockLayout` plus
    /// engine-py's own zone-container/drag-handle bookkeeping `Tree`
    /// itself never stores. Plain data, no `Py<PyAny>` involved, the
    /// reason it needs no GC-traversal obligation.
    pub(crate) dock: SharedDockState,
    /// M9 Phase 2 (§5): `Node.animate(..., on_complete=...)`'s own
    /// registry, shared the same way `handlers` is. Holds real
    /// `Py<PyAny>` callbacks (like `handlers`, unlike `dock`) -- needs
    /// the same `__traverse__`/`__clear__` obligation below.
    pub(crate) completions: SharedCompletions,
    /// M30 Phase 9 Step 4 (§5, §8, §10): every real, live `Terminal`
    /// session this `Window` has spawned, keyed by its own real
    /// `NodeId` -- shared with `App.run`'s own per-frame `WindowRuntime`
    /// (`app.rs`'s own real drain loop), the identical real shape
    /// `dock` already has: plain data, no `Py<PyAny>` involved, so no
    /// `__traverse__`/`__clear__` GC obligation either.
    pub(crate) terminals: Rc<RefCell<HashMap<NodeId, TerminalSession>>>,
    /// M94: `window.on(...)` listeners -- the window's own, independent of
    /// which tree it shows.
    pub(crate) window_listeners: WindowListenerMap,
    /// M94: the OS window while `App.run()` has it open -- `None` before
    /// and after. `window.set(title=...)` and `window.get("scale_factor")`
    /// reach it here; `App.run()` fills and clears it.
    pub(crate) os_window: SharedOsWindow,
    /// The portal handle `Window.export_handle()` made for the open window (kept, so asking
    /// again gives the same string, and revoked when the window closes).
    pub(crate) exported: SharedExport,
    /// 0.4.0 M5: whether this window redraws only what changed (the
    /// default) -- `window.set(partial_redraw=False)` turns it off. Shared
    /// with `App.run()`'s frame loop, which reads it every frame.
    pub(crate) partial_redraw: Rc<Cell<bool>>,
    /// 0.4.0 M6: whether the open window's surface allows partial redraw
    /// (it can be copied into) -- `None` until `App.run()` opens it.
    pub(crate) surface_partial: Rc<Cell<Option<bool>>>,
    /// 0.4.1 M8: `window.set(show_damage=True)` -- each presented frame
    /// shows what it redrew. Read every frame, like `partial_redraw`.
    pub(crate) show_damage: Rc<Cell<bool>>,
    /// 0.5.4 (#135): `window.set(profile_nodes=True)` -- time each node the
    /// paint walk reaches, for `frame_stats()['profile']`.
    pub(crate) profile_nodes: Rc<Cell<bool>>,
    /// 0.5.4 (#127): `window.set(glyph_cache=True)` -- draw text from the
    /// glyph cache.
    pub(crate) glyph_cache: Rc<Cell<bool>>,
    /// 0.5.0 M2 (issue #28): whether the OS draws the window's title bar
    /// and borders -- `Window(decorations=False)` or a live `set` turns them
    /// off for the framework to draw its own.
    pub(crate) decorations: Rc<Cell<bool>>,
    /// 0.5.4 (#137): whether the window opens see-through, and (once open)
    /// whether its surface can show it.
    pub(crate) transparent: Rc<Cell<bool>>,
    pub(crate) transparent_active: Rc<Cell<Option<bool>>>,
    /// 0.5.4 (#137): whether the compositor is asked to blur behind the window.
    pub(crate) blur_behind: Rc<Cell<bool>>,
    /// 0.5.4 (#142): `click_through`.
    pub(crate) click_through: Rc<Cell<bool>>,
    /// 0.5.6 (#159): where the window opens (logical pixels), until it is open.
    pub(crate) position: Rc<Cell<Option<(f64, f64)>>>,
    pub(crate) always_on_top: Rc<Cell<bool>>,
    pub(crate) resizable: Rc<Cell<bool>>,
    pub(crate) skip_taskbar: Rc<Cell<bool>>,
    /// 0.5.6 (#163): `Window.after` / `every` timers, on this window's clock.
    pub(crate) timers: crate::timers::SharedTimers,
    /// T-051: the callbacks of `request_activation_token`, waiting for their token.
    pub(crate) activation: crate::activation::SharedActivation,
    /// The window's title, in a `RefCell` so `Window.set` takes `&self`. The accessibility
    /// tree names the root after it, so a screen reader hears the window's name.
    pub(crate) title: Rc<RefCell<String>>,
    /// 0.5.6 (#163): wakes the loop for the earliest timer; set while it runs.
    pub(crate) alarm: crate::timers::SharedAlarm,
    /// 0.5.4 (#146): the font generation this window's SVG text was last
    /// outlined for.
    pub(crate) svg_font_generation: Rc<Cell<u64>>,
    /// 0.5.0 M2: whether the window is maximized, and minimized -- before
    /// `App.run()` opens it, what it opens as.
    pub(crate) maximized: Rc<Cell<bool>>,
    pub(crate) minimized: Rc<Cell<bool>>,
    /// 0.5.0 M2: whether the window has the OS's focus, as last reported
    /// (`WindowEvent::Focused`) -- `false` until it's first focused.
    pub(crate) active: Rc<Cell<bool>>,
    /// 0.5.0 M2: whether the window is fullscreen (borderless on its
    /// monitor) -- before `App.run()`, whether it opens so.
    pub(crate) fullscreen: Rc<Cell<bool>>,
    /// 0.5.0 M4: the OS's window controls' area over the content,
    /// `(height, width)` in logical pixels, as last reported -- non-zero
    /// only for macOS's overlay title bar.
    pub(crate) titlebar_inset: Rc<Cell<(f64, f64)>>,
    /// 0.5.1 (#65): the stall watchdog's limit in seconds; `None` (the
    /// default) is off.
    pub(crate) gpu_watchdog: Rc<Cell<Option<f64>>>,
    /// 0.5.4 (#101): how the swapchain paces frames; `vsync` (the default)
    /// or `low_latency`. Read every frame, so `set` takes effect live.
    pub(crate) present_mode: Rc<Cell<engine_render::PresentChoice>>,
    /// 0.5.4 (#102): whether layout is in logical pixels and the frame is
    /// drawn at the display's scale. Off by default, so an app (or a
    /// framework) that scales for itself is unchanged.
    pub(crate) dpi_scaling: Rc<Cell<bool>>,
    /// 0.5.4 (#102): the scale in effect: the window's scale factor when
    /// `dpi_scaling` is on and the window is open, else `1.0`. Refreshed by
    /// `refresh_scale`.
    pub(crate) scale: Rc<Cell<f64>>,
    /// 0.5.1 (#65): set by the private `_lose_gpu`, a test hook: the frame
    /// loop destroys the device, which then reports itself lost.
    pub(crate) lose_gpu: Rc<Cell<bool>>,
    /// 0.5.0 M2: the smallest inner size the user can resize to, in
    /// logical pixels; `(0.0, 0.0)` for none.
    pub(crate) min_size: Rc<Cell<(f64, f64)>>,
    /// 0.5.0 M2: the window's icon, RGBA8 with its width and height.
    pub(crate) icon: Rc<RefCell<Option<IconPixels>>>,
    /// 0.5.0 M3: a press was taken to move or resize the window
    /// (`pointer_cancel`), so its release, if the platform delivers one at
    /// all, reaches no listener. The next press clears it.
    pub(crate) press_cancelled: Rc<Cell<bool>>,
    /// 0.6.12 (P10): `ime_offset`, `(dx, dy)` in layout pixels added to the caret box the
    /// input method places its candidate window at.
    pub(crate) ime_offset: Rc<Cell<(f64, f64)>>,
    /// 0.5.4 (#113): this window's fingers and gesture recognizer.
    pub(crate) touch: Rc<RefCell<crate::touch::TouchRouter>>,
    /// New: the tablet tools touching this window, and the node each is captured by.
    pub(crate) tablet: Rc<RefCell<engine_core::TabletRouter>>,
    /// 0.6.12 (P6): multi-click time and distance, and the drag start distance.
    pub(crate) pointer: Rc<crate::pointer_settings::PointerSettings>,
    /// 0.5.4 (review): what a drag, a link press and a run of clicks in text
    /// remember between events, for the live loop and `simulate` alike.
    pub(crate) text_interaction: Rc<RefCell<crate::text_interaction::TextInteraction>>,
    /// 0.5.4 (review): the text renderer `simulate` asks for hit tests and line
    /// moves when no live renderer is at hand. Made on first use.
    pub(crate) sim_text: Rc<RefCell<Option<engine_render::TextRenderer>>>,
    /// 0.5.4 (#114): files being dragged over, or just dropped on, this window.
    pub(crate) files: Rc<RefCell<crate::files::FileDrops>>,
    /// New: the typed drag in progress over this window, and what the app accepted of it.
    pub(crate) drag: Rc<RefCell<crate::dnd::DragState>>,
    /// New: whether a `pointer_down` / `pointer_move` handler is running (the only place
    /// `start_drag` is allowed) and whether one started a drag.
    pub(crate) drag_out: Rc<crate::drag_out::DragOut>,
    /// 0.5.4 (#116): this window's recent frames' costs.
    pub(crate) frame_stats: crate::frame_stats::SharedStats,
    /// New: when the oldest input event since the last drawn frame reached the engine (a frame
    /// takes it, so it reports the input that led to it); `None` if there was none.
    pub(crate) input_at: Cell<Option<std::time::Instant>>,
    /// Whether a snapshot of this window is running, so its callbacks can't start another.
    pub(crate) snapshotting: Cell<bool>,
    /// 0.5.0 M3: how many pixels along each edge resize an undecorated
    /// window; 0 for none.
    pub(crate) resize_border: Rc<Cell<f64>>,
    /// 0.5.0 M3: when and where the last press on a drag region was, for a
    /// double-click to toggle maximize.
    pub(crate) last_drag_press: Rc<Cell<Option<(std::time::Instant, peniko::kurbo::Point)>>>,
    /// 0.5.0 M3: whether a secondary press on a drag region (and Alt+Space
    /// on Windows) opens the OS's window menu. Off by default: a framework
    /// opts in, on any platform, unless it shows its own.
    pub(crate) system_menu: Rc<Cell<bool>>,
    /// 0.6.12 (P11): what a double-click on a drag region does; `None` is the default (the OS's
    /// setting on macOS, maximize elsewhere).
    pub(crate) titlebar_double_click: Rc<Cell<Option<crate::window_hooks::DoubleClick>>>,
    /// 0.6.12 (P11): the cursor on each resize-border zone.
    pub(crate) resize_cursors: Rc<Cell<crate::window_hooks::ResizeCursors>>,
    /// 0.6.12 (P11): whether an undecorated window keeps the OS's shadow (Windows only).
    pub(crate) undecorated_shadow: Rc<Cell<bool>>,
    /// 0.5.10 (#246): whether the OS reported the window completely hidden.
    pub(crate) occluded: Rc<Cell<bool>>,
    /// 0.5.10 (#246): whether a hidden window draws nothing (the default).
    pub(crate) pause_when_occluded: Rc<Cell<bool>>,
    /// 0.5.0 M2: the running loop's waker while `App.run()` has the window
    /// open, for `close()` -- `None` before and after.
    pub(crate) waker: Rc<RefCell<Option<engine_platform::EventLoopWaker>>>,
    /// 0.5.8 (#198): the layer surface's settings and state, for a `LayerWindow`; `None`
    /// for an ordinary window.
    pub(crate) layer: Option<Rc<crate::layer_window::LayerState>>,
    /// 0.6.11: the color scheme this window's engine defaults paint in.
    pub(crate) scheme: Rc<crate::scheme::SchemeState>,
    /// 0.6.11 (P12): `Window.set_defaults` -- the baseline look of the nodes `create` and `build`
    /// make. Holds Python values, so `__traverse__` visits it.
    pub(crate) defaults: crate::defaults::SharedDefaults,
    /// 0.6.11 (P12): the defaults of the `App` this window was added to, weaker than the window's
    /// own; `None` until `App.add_window`.
    pub(crate) app_defaults: Rc<RefCell<Option<crate::defaults::SharedDefaults>>>,
    /// 0.6.11 (P5): when the first frame is presented, and the color frames are cleared to.
    pub(crate) first_present: Rc<crate::first_present::FirstPresent>,
}

pub struct WindowState {
    pub(crate) handles: WindowHandles,
}

/// 0.5.0 M2: a window icon -- straight-alpha RGBA8 bytes, width, height.
pub(crate) type IconPixels = (Vec<u8>, u32, u32);

/// What `PyWindow::export_handle` keeps: see `engine_platform::portal_tails`.
#[cfg(target_os = "linux")]
pub(crate) type SharedExport = Rc<RefCell<Option<engine_platform::portal_tails::ExportedHandle>>>;
#[cfg(not(target_os = "linux"))]
pub(crate) type SharedExport = Rc<RefCell<Option<()>>>;

/// M94: see `PyWindow::os_window`.
pub(crate) type SharedOsWindow = Rc<RefCell<Option<std::sync::Arc<winit::window::Window>>>>;

impl WindowHandles {
    /// Whether this is a `LockWindow`: the clipboard, drags and drops are refused on it.
    pub(crate) fn is_lock(&self) -> bool {
        self.layer.as_ref().is_some_and(|layer| layer.lock)
    }

    /// 0.5.4 (#102): the scale in effect right now, from `dpi_scaling` and the
    /// open window; updates `scale` and says whether it changed.
    pub(crate) fn refresh_scale(&self) -> bool {
        let wanted = if !self.dpi_scaling.get() {
            1.0
        } else if let Some(layer) = &self.layer {
            // A layer surface has no `winit` window: its scale is the compositor's.
            layer.scale.get()
        } else {
            self.os_window
                .borrow()
                .as_ref()
                .map_or(1.0, |window| window.scale_factor())
        };
        let wanted = if wanted.is_finite() && wanted > 0.0 {
            wanted
        } else {
            1.0
        };
        if wanted == self.scale.get() {
            return false;
        }
        self.scale.set(wanted);
        true
    }

    /// 0.6.11: rebuilds the tree's scheme colors from the window's scheme state; `true` when
    /// they changed, in which case the tree repaints. Skipped while the tree is borrowed
    /// (a change is then made by whatever holds it, which syncs afterwards).
    pub(crate) fn sync_scheme(&self) -> bool {
        match self.tree.try_borrow_mut() {
            Ok(mut tree) => self.scheme.sync(&mut tree),
            Err(_) => false,
        }
    }

    /// 0.5.4 (#102): the window's size in logical pixels -- what layout
    /// sees. `width`/`height` hold the physical size once the window is open.
    pub(crate) fn logical_size(&self) -> (f64, f64) {
        let scale = self.scale.get();
        (
            f64::from(self.width.get()) / scale,
            f64::from(self.height.get()) / scale,
        )
    }
}

impl PyWindow {
    /// 0.6.11: applies a constructor's `scheme=` argument (`None` leaves the window following
    /// its app).
    pub(crate) fn take_scheme(
        &self,
        scheme: Option<&Bound<'_, PyAny>>,
        what: &str,
    ) -> PyResult<()> {
        if let Some(value) = scheme.filter(|v| !v.is_none()) {
            self.handles
                .scheme
                .set_own(Some(crate::scheme::Setting::parse(value, what)?));
            self.handles.sync_scheme();
        }
        Ok(())
    }

    /// A window, headless until `App.run()` opens it. `padding` and `gap` are the root
    /// container's (an ordinary `Window` has 16; a `LayerWindow`'s root has none, as a
    /// bar's would not want them).
    pub(crate) fn construct(
        width: u32,
        height: u32,
        title: &str,
        decorations: bool,
        padding: f32,
        gap: f32,
    ) -> PyResult<Self> {
        // 0.4.0 review: a GPU surface can't be zero-sized.
        if width == 0 || height == 0 {
            return Err(pyo3::exceptions::PyValueError::new_err(format!(
                "a window needs a positive width and height, got {width}x{height}"
            )));
        }
        let mut tree = Tree::new();
        // 0.5.7 (#176, #177): a text node sized `"fit-content"` is measured by the
        // same shaper `window.measure_text` uses, so it takes the size that
        // call reports.
        tree.set_text_measure(Box::new(|state, max_width| {
            let font = engine_render::FontSpec {
                family: &state.font_family,
                weight: state.font_weight,
                size: state.font_size,
                line_height: state.line_height,
                options: &state.options,
            };
            crate::shaper::with(|shaper| shaper.measure(&state.content, &font, max_width))
        }));
        // #288: a text input's caret keys go by the rows its shaped text shows, which the
        // same shaper works out.
        tree.set_field_rows(Box::new(|state, viewport, query| {
            crate::shaper::with(|shaper| shaper.rows(state, viewport, query))
        }));
        let root = tree.insert(
            NodeKind::Container,
            Style {
                display: taffy::Display::Flex,
                flex_direction: taffy::FlexDirection::Row,
                padding: TaffyRect {
                    left: length(padding),
                    right: length(padding),
                    top: length(padding),
                    bottom: length(padding),
                },
                gap: Size {
                    width: length(gap),
                    height: length(gap),
                },
                size: Size {
                    width: length(width as f32),
                    height: length(height as f32),
                },
                ..Default::default()
            },
            PaintProperties::new(Color::from_rgba8(0, 0, 0, 0), 0.0, 1.0),
        );
        let tree = Rc::new(RefCell::new(tree));
        let handlers: HandlerMap = Rc::new(RefCell::new(HashMap::new()));
        Ok(Self(ThreadBound::new(WindowState {
            handles: WindowHandles {
                title: Rc::new(RefCell::new(title.to_string())),
                tree,
                root,
                width: Rc::new(Cell::new(width)),
                height: Rc::new(Cell::new(height)),
                handlers,
                dock: Rc::new(RefCell::new(dock::DockState::new())),
                completions: Rc::new(RefCell::new(CompletionRegistry::new())),
                terminals: Rc::new(RefCell::new(HashMap::new())),
                window_listeners: Rc::new(RefCell::new(HashMap::new())),
                os_window: Rc::new(RefCell::new(None)),
                exported: Rc::new(RefCell::new(None)),
                partial_redraw: Rc::new(Cell::new(true)),
                surface_partial: Rc::new(Cell::new(None)),
                show_damage: Rc::new(Cell::new(false)),
                profile_nodes: Rc::new(Cell::new(false)),
                glyph_cache: Rc::new(Cell::new(false)),
                decorations: Rc::new(Cell::new(decorations)),
                transparent: Rc::new(Cell::new(false)),
                transparent_active: Rc::new(Cell::new(None)),
                blur_behind: Rc::new(Cell::new(false)),
                click_through: Rc::new(Cell::new(false)),
                position: Rc::new(Cell::new(None)),
                always_on_top: Rc::new(Cell::new(false)),
                resizable: Rc::new(Cell::new(true)),
                skip_taskbar: Rc::new(Cell::new(false)),
                timers: Rc::new(RefCell::new(crate::timers::TimerQueue::default())),
                activation: Rc::new(RefCell::new(Default::default())),
                alarm: Rc::new(RefCell::new(None)),
                svg_font_generation: Rc::new(Cell::new(0)),
                maximized: Rc::new(Cell::new(false)),
                minimized: Rc::new(Cell::new(false)),
                active: Rc::new(Cell::new(false)),
                fullscreen: Rc::new(Cell::new(false)),
                titlebar_inset: Rc::new(Cell::new((0.0, 0.0))),
                gpu_watchdog: Rc::new(Cell::new(None)),
                present_mode: Rc::new(Cell::new(engine_render::PresentChoice::default())),
                dpi_scaling: Rc::new(Cell::new(false)),
                scale: Rc::new(Cell::new(1.0)),
                lose_gpu: Rc::new(Cell::new(false)),
                min_size: Rc::new(Cell::new((0.0, 0.0))),
                icon: Rc::new(RefCell::new(None)),
                press_cancelled: Rc::new(Cell::new(false)),
                ime_offset: Rc::new(Cell::new((0.0, 0.0))),
                touch: Rc::new(RefCell::new(crate::touch::TouchRouter::default())),
                tablet: Rc::new(RefCell::new(engine_core::TabletRouter::default())),
                pointer: Rc::new(Default::default()),
                text_interaction: Rc::new(RefCell::new(Default::default())),
                sim_text: Rc::new(RefCell::new(None)),
                files: Rc::new(RefCell::new(crate::files::FileDrops::default())),
                drag: Rc::new(RefCell::new(crate::dnd::DragState::default())),
                drag_out: Rc::default(),
                frame_stats: Default::default(),
                input_at: Cell::new(None),
                snapshotting: Cell::new(false),
                resize_border: Rc::new(Cell::new(0.0)),
                last_drag_press: Rc::new(Cell::new(None)),
                system_menu: Rc::new(Cell::new(false)),
                titlebar_double_click: Rc::new(Cell::new(None)),
                resize_cursors: Rc::new(Cell::new(Default::default())),
                undecorated_shadow: Rc::new(Cell::new(true)),
                occluded: Rc::new(Cell::new(false)),
                pause_when_occluded: Rc::new(Cell::new(true)),
                waker: Rc::new(RefCell::new(None)),
                layer: None,
                scheme: Rc::new(crate::scheme::SchemeState::new()),
                defaults: Default::default(),
                app_defaults: Rc::new(RefCell::new(None)),
                first_present: Rc::new(crate::first_present::FirstPresent::new()),
            },
        })))
    }
}

#[pymethods]
impl PyWindow {
    #[new]
    #[pyo3(signature = (width=480, height=200, title="tess_re v2", decorations=true, scheme=None, first_present=None, background=None))]
    fn new(
        width: u32,
        height: u32,
        title: &str,
        decorations: bool,
        scheme: Option<&Bound<'_, PyAny>>,
        first_present: Option<&Bound<'_, PyAny>>,
        background: Option<&Bound<'_, PyAny>>,
    ) -> PyResult<Self> {
        let window = Self::construct(width, height, title, decorations, PADDING, GAP)?;
        window.take_scheme(scheme, "Window")?;
        window
            .handles
            .first_present
            .configure(first_present, background)?;
        Ok(window)
    }

    /// 0.6.11 (P5): tells a window built with `first_present='on_ready'` (or a deadline) that
    /// its first frame is complete, so it is presented -- and the window shown -- now. Safe to
    /// call from anywhere on the loop's thread, before or after the window opens; a no-op for a
    /// window that presents immediately, and for every call after the first.
    fn ready(&self) {
        if self.handles.first_present.set_ready() {
            // The held frame left the tree dirty, so it is drawn again; the loop may be asleep.
            if let Some(waker) = self.handles.waker.borrow().as_ref() {
                waker.wake();
            }
        }
    }

    /// §11.7's own claim, matching `App::run`'s existing `PyWindow::
    /// __traverse__` reference in step 14's module doc comment: every
    /// stored `PyObject` a window keeps must be visible to CPython's
    /// cyclic GC, or a callback that captures this very
    /// `Window` (a plausible, real pattern -- e.g. a bound method) forms
    /// a reference cycle the refcounting GC alone can never collect.
    fn __traverse__(&self, visit: PyVisit<'_>) -> Result<(), PyTraverseError> {
        // M96: the collector may run on any thread; elsewhere, report
        // nothing (see `thread_bound`).
        if !self.0.is_owner() {
            return Ok(());
        }
        for (handler, _wants_event) in self.handles.handlers.borrow().values() {
            visit.call(handler)?;
        }
        // M9 Phase 2: `completions` holds real `Py<PyAny>` callbacks --
        // the same cyclic-GC obligation as `handlers`.
        for callback in self.handles.completions.borrow().callbacks() {
            visit.call(callback)?;
        }
        // M94: window listeners are stored callbacks too.
        for (handler, _wants_event) in self.handles.window_listeners.borrow().values() {
            visit.call(handler)?;
        }
        // 0.5.6 (#163): and so are timers.
        for callback in self.handles.timers.borrow().callbacks() {
            visit.call(callback)?;
        }
        // T-051: and activation-token callbacks.
        for callback in self.handles.activation.borrow().callbacks() {
            visit.call(callback)?;
        }
        // 0.6.11 (P12): and so are the defaults' values.
        for dict in self.handles.defaults.borrow().dicts() {
            visit.call(dict)?;
        }
        Ok(())
    }

    fn __clear__(&mut self) {
        if !self.0.is_owner() {
            return;
        }
        self.handles.handlers.borrow_mut().clear();
        self.handles.completions.borrow_mut().entries.clear();
        self.handles.timers.borrow_mut().clear();
        self.handles.activation.borrow_mut().clear();
        self.handles.window_listeners.borrow_mut().clear();
        // Clearing cannot fail for `None`.
        let _ = self.handles.defaults.borrow_mut().clear(None);
    }
}
