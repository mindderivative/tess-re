//! 0.5.4 (#108): `Window.snapshot` -- what a window draws, as pixels.

use std::sync::OnceLock;

use std::cell::Cell;
use std::rc::Rc;

use engine_core::{InputEvent, NodeId, Tree};
use pyo3::exceptions::{PyRuntimeError, PyValueError};
use pyo3::prelude::*;
use pyo3::types::PyBytes;
use taffy::prelude::{AvailableSpace, Size};

use crate::node::Node;
use crate::window::PyWindow;

/// The device snapshots render on, made on first use and kept for the life of
/// the process: creating one takes far longer than a small frame. It is no
/// window's device, so a snapshot works before `App.run()` and with no display
/// at all.
///
/// A process-wide static, not a thread-local: a thread-local device is dropped
/// when its thread exits, and a debug build of wgpu checks its locks through a
/// thread-local of its own that may already be gone by then, which aborted the
/// interpreter at exit (0.5.4 CI). A static is never dropped.
static DEVICE: OnceLock<(wgpu::Device, wgpu::Queue)> = OnceLock::new();

/// The snapshot device, made if there is none yet. Two threads racing to make
/// it keep one; the other is dropped normally, on a live thread.
fn snapshot_device() -> Result<&'static (wgpu::Device, wgpu::Queue), String> {
    if let Some(device) = DEVICE.get() {
        return Ok(device);
    }
    let made = headless_device()?;
    Ok(DEVICE.get_or_init(|| made))
}

/// A device on the default adapter, or on a software one where there is no
/// GPU (a headless CI machine).
fn headless_device() -> Result<(wgpu::Device, wgpu::Queue), String> {
    let instance = wgpu::Instance::default();
    let mut last_err = String::from("no adapter found");
    let adapter = [false, true]
        .into_iter()
        .find_map(|fallback| {
            match pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::default(),
                force_fallback_adapter: fallback,
                compatible_surface: None,
                apply_limit_buckets: false,
            })) {
                Ok(adapter) => Some(adapter),
                Err(err) => {
                    last_err = err.to_string();
                    None
                }
            }
        })
        .ok_or_else(|| {
            crate::gpu_message::no_adapter_error(
                "no GPU adapter available to render a snapshot",
                &last_err,
            )
        })?;
    pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some("engine-py snapshot device"),
        required_features: wgpu::Features::empty(),
        memory_hints: crate::gpu_memory::memory_hints(),
        ..Default::default()
    }))
    .map_err(|err| format!("couldn't create a GPU device for the snapshot: {err}"))
}

/// Marks a window's snapshot as running until dropped. A snapshot runs Python
/// (virtual lists' `materialize`, `text_scroll` and focus listeners), and one
/// asked for from there would lay out and materialize inside itself without end.
struct Running<'a>(&'a Cell<bool>);

impl<'a> Running<'a> {
    fn start(flag: &'a Cell<bool>) -> PyResult<Self> {
        if flag.replace(true) {
            return Err(PyRuntimeError::new_err(
                "snapshot: this window is already taking a snapshot",
            ));
        }
        Ok(Self(flag))
    }
}

impl Drop for Running<'_> {
    fn drop(&mut self) {
        self.0.set(false);
    }
}

#[pymethods]
impl PyWindow {
    /// What the window draws, as `(rgba, width, height)`: straight-alpha
    /// RGBA8 bytes, `width * height * 4` of them, top row first.
    ///
    /// Rendered offscreen from the window's tree, so it works before
    /// `App.run()`, with no display, and while a window is open. `width` and
    /// `height` are logical pixels and default to the window's own; `scale`
    /// (default the window's, `1.0` before it opens or with `dpi_scaling` off)
    /// multiplies them into the pixels returned. `time` is the clock, in
    /// seconds, an animated shader sees as `frame.time`. Animations are drawn
    /// at their current values, not advanced.
    ///
    /// With `node`, that node alone is drawn instead, as if it were the whole window: at its
    /// own size however tall, with what its ancestors clip or scroll left out (a document taller
    /// than the window is in one image). The window is laid out at `width` first, if given;
    /// `height` is not allowed with `node`. A node too tall for one texture is drawn in tiles
    /// and stitched, and one over 1 GiB of pixels is a `RuntimeError`: use `snapshot_pages`.
    #[pyo3(signature = (width=None, height=None, scale=None, time=0.0, node=None))]
    fn snapshot(
        &self,
        py: Python<'_>,
        width: Option<f64>,
        height: Option<f64>,
        scale: Option<f64>,
        time: f32,
        node: Option<PyRef<'_, Node>>,
    ) -> PyResult<(Py<PyBytes>, u32, u32)> {
        let shot = match node {
            None => self.render_snapshot(py, width, height, scale, time)?,
            Some(node) => {
                if height.is_some() {
                    return Err(PyValueError::new_err(
                        "snapshot: `height` can't be combined with `node`, which is drawn at its own height",
                    ));
                }
                let id = self.node_of_this_window(&node, "snapshot", "node")?;
                self.render_node(py, id, width, scale, time, None)?
                    .pop()
                    .ok_or_else(|| PyRuntimeError::new_err("snapshot: nothing was drawn"))?
            }
        };
        Ok((
            PyBytes::new(py, &shot.rgba).unbind(),
            shot.width,
            shot.height,
        ))
    }

    /// `node` cut into pages, as a list of `(rgba, width, height)` like `snapshot`, top page
    /// first. Every page is `page_height` logical pixels (times `scale`) tall and the node's
    /// width; a page that ends early, at a block boundary, is clear below its content.
    ///
    /// A page ends between blocks (where one of the node's descendants, down to six levels,
    /// ends or begins) so a paragraph or a card is not sliced through, as late as fits, if
    /// that leaves the page at least a quarter full. A block that fits a page moves whole to
    /// the next; one taller than a page is cut between its own children. Where there is no such
    /// place the page ends at its last row. `width` lays the window out at that width first,
    /// as for `snapshot`. A page is drawn as for `snapshot(node=...)`; with `write_pdf` the
    /// list becomes a PDF, one image per page.
    #[pyo3(signature = (node, page_height, width=None, scale=None, time=0.0))]
    fn snapshot_pages(
        &self,
        py: Python<'_>,
        node: PyRef<'_, Node>,
        page_height: f64,
        width: Option<f64>,
        scale: Option<f64>,
        time: f32,
    ) -> PyResult<Vec<(Py<PyBytes>, u32, u32)>> {
        if !page_height.is_finite() || page_height <= 0.0 {
            return Err(PyValueError::new_err(
                "snapshot_pages `page_height` must be a number greater than 0",
            ));
        }
        let id = self.node_of_this_window(&node, "snapshot_pages", "node")?;
        let pages = self.render_node(py, id, width, scale, time, Some(page_height))?;
        Ok(pages
            .into_iter()
            .map(|shot| {
                (
                    PyBytes::new(py, &shot.rgba).unbind(),
                    shot.width,
                    shot.height,
                )
            })
            .collect())
    }
}

impl PyWindow {
    /// `node`'s id, if it is a node of this window.
    fn node_of_this_window(&self, node: &Node, method: &str, name: &str) -> PyResult<NodeId> {
        if !Rc::ptr_eq(&node.tree, &self.handles.tree) {
            return Err(PyValueError::new_err(format!(
                "{method}: `{name}` is a node of another window"
            )));
        }
        Ok(node.id)
    }

    /// `snapshot`'s render, as the engine's `Snapshot` (New: `start_drag(image=<Node>)` crops
    /// its icon from one).
    pub(crate) fn render_snapshot(
        &self,
        py: Python<'_>,
        width: Option<f64>,
        height: Option<f64>,
        scale: Option<f64>,
        time: f32,
    ) -> PyResult<engine_render::Snapshot> {
        self.laid_out(
            py,
            width,
            height,
            scale,
            |tree, root, (w, h), scale, glyph_cache, device, queue| {
                engine_render::snapshot_with(
                    device,
                    queue,
                    tree,
                    root,
                    crate::scale::to_physical(w, scale),
                    crate::scale::to_physical(h, scale),
                    scale,
                    time,
                    glyph_cache,
                )
            },
        )
    }

    /// A node drawn as the whole scene, whole (`pages` `None`: one snapshot) or cut into pages of
    /// `pages` logical pixels, each padded with clear rows to the page's full height.
    fn render_node(
        &self,
        py: Python<'_>,
        id: NodeId,
        width: Option<f64>,
        scale: Option<f64>,
        time: f32,
        pages: Option<f64>,
    ) -> PyResult<Vec<engine_render::Snapshot>> {
        self.laid_out(
            py,
            width,
            None,
            scale,
            |tree, _root, _size, scale, glyph_cache, device, queue| {
                let (w, h) = engine_render::node_pixel_size(tree, id, scale)
                    .ok_or("snapshot: the node was destroyed")?;
                if w == 0 || h == 0 {
                    return Err("snapshot: the node has no area to draw".to_string());
                }
                let draw = |rows: std::ops::Range<u32>| {
                    engine_render::snapshot_node(
                        device,
                        queue,
                        tree,
                        id,
                        scale,
                        time,
                        glyph_cache,
                        rows,
                        None,
                    )
                };
                let Some(page_height) = pages else {
                    return Ok(vec![draw(0..h)?]);
                };
                let page = crate::scale::to_physical(page_height, scale).max(1);
                let ranges = crate::page_breaks::pages(
                    h,
                    page,
                    &crate::page_breaks::blocks_of(tree, id, scale),
                );
                let bytes = ranges.len() as u64 * u64::from(w) * u64::from(page) * 4;
                if bytes > engine_render::MAX_NODE_SNAPSHOT_BYTES {
                    return Err(format!(
                        "{} pages of {w} x {page} pixels are more than {} MiB; use a smaller scale",
                        ranges.len(),
                        engine_render::MAX_NODE_SNAPSHOT_BYTES >> 20
                    ));
                }
                let mut out = Vec::with_capacity(ranges.len());
                for (start, end) in ranges {
                    let mut shot = draw(start..end)?;
                    // Every page is the same size: the rows a page leaves unused are clear.
                    shot.rgba.resize(w as usize * page as usize * 4, 0);
                    shot.height = page;
                    out.push(shot);
                }
                Ok(out)
            },
        )
    }

    /// Lays the window out at `width` x `height` (logical pixels, default its own) and `scale`,
    /// the way a headless frame is, calls `render` with the laid-out tree, the root, the size and
    /// scale used, whether text draws from the glyph cache, and the snapshot device, then puts the
    /// window's own size and layout back: the caller may be a listener in the middle of an event,
    /// whose next step hit tests against that layout.
    fn laid_out<T>(
        &self,
        py: Python<'_>,
        width: Option<f64>,
        height: Option<f64>,
        scale: Option<f64>,
        render: impl FnOnce(
            &Tree,
            NodeId,
            (f64, f64),
            f64,
            bool,
            &wgpu::Device,
            &wgpu::Queue,
        ) -> Result<T, String>,
    ) -> PyResult<T> {
        let (own_w, own_h) = self.handles.logical_size();
        let (w, h) = (width.unwrap_or(own_w), height.unwrap_or(own_h));
        let scale = scale.unwrap_or_else(|| self.handles.scale.get());
        for (name, value) in [("width", w), ("height", h), ("scale", scale)] {
            if !value.is_finite() || value <= 0.0 {
                return Err(PyValueError::new_err(format!(
                    "snapshot `{name}` must be a number greater than 0"
                )));
            }
        }

        let _running = Running::start(&self.handles.snapshotting)?;

        crate::node_kind_props::refresh_svg_text(
            &self.handles.tree,
            &self.handles.svg_font_generation,
        );
        let (tree, root, handlers) = (
            self.handles.tree.clone(),
            self.handles.root,
            self.handles.handlers.clone(),
        );
        // A different size lays the tree out at that size, then puts it back.
        let resized = (w - own_w).abs() > f64::EPSILON || (h - own_h).abs() > f64::EPSILON;
        let now = crate::clock::now(&tree);
        if resized {
            tree.borrow_mut().dispatch(
                root,
                InputEvent::Resized {
                    width: w as f32,
                    height: h as f32,
                },
                now,
            );
        }
        crate::node_callbacks::layout(
            &tree,
            root,
            Size {
                width: AvailableSpace::Definite(w as f32),
                height: AvailableSpace::Definite(h as f32),
            },
            &handlers,
            &self.handles.completions,
            py,
        );
        // #285: inputs that follow their caret by the shaped text, now they have a box.
        crate::shaper::with(|shaper| crate::text_interaction::follow_fields(&tree, shaper));
        // 0.6.17: a snapshot is the headless frame, so it reports the scroll that following gave.
        crate::listeners::fire_text_scroll_changes(
            &crate::event::NodeContext {
                tree: &tree,
                handlers: &handlers,
                completions: &self.handles.completions,
            },
            py,
        );

        let glyph_cache = self.handles.glyph_cache.get();
        let result = snapshot_device().and_then(|(device, queue)| {
            render(
                &tree.borrow(),
                root,
                (w, h),
                scale,
                glyph_cache,
                device,
                queue,
            )
        });

        if resized {
            tree.borrow_mut().dispatch(
                root,
                InputEvent::Resized {
                    width: own_w as f32,
                    height: own_h as f32,
                },
                now,
            );
            crate::node_callbacks::layout(
                &tree,
                root,
                Size {
                    width: AvailableSpace::Definite(own_w as f32),
                    height: AvailableSpace::Definite(own_h as f32),
                },
                &handlers,
                &self.handles.completions,
                py,
            );
        }
        // Laid out at another size, or its rows materialized for one: the
        // window's next frame lays it out again.
        tree.borrow_mut().mark_dirty();

        result.map_err(PyRuntimeError::new_err)
    }
}
