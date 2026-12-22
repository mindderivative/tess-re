//! PyO3 bindings -- the only crate depending on `pyo3`, and the only
//! stability contract for framework users.
//!
//! §14 step 14 (§11.1): `App` collects registered `PyWindow`s and drives
//! them together; each `PyWindow` owns its own `Tree`/root/size,
//! `Node` unchanged by the split. See `app.rs`/`window.rs`'s own
//! module doc comments for the `PyApp`/`PyWindow` split this step made.

mod activation;
mod app;
mod canvas;
mod caret;
mod clipboard;
mod clock;
mod container_selection;
mod cursor_image;
mod defaults;
mod dispatch;
mod dnd;
mod dock;
mod drag_out;
mod easing;
mod error;
mod event;
mod files;
mod first_present;
mod frame_stats;
mod gpu_memory;
mod gpu_message;
mod gpu_share;
mod gradient;
mod grid;
mod idle;
mod inspector;
mod layer_policy;
mod layer_window;
mod list_selection;
mod listeners;
mod lock_api;
mod node;
mod node_callbacks;
mod node_events;
mod node_handles;
mod node_kind_props;
mod node_layout;
mod node_props;
mod outline_props;
mod outputs;
mod page_breaks;
mod pointer_settings;
mod popup_window;
mod reorder;
mod scale;
mod scheme;
mod scrollbar_props;
mod secret_props;
mod shader;
mod shaper;
mod state_layer_props;
mod tablet;
mod terminal;
mod text_interaction;
mod thread_bound;
mod thread_handle;
mod timers;
mod toplevels;
mod touch;
mod trace;
mod window;
mod window_build;
mod window_capture;
mod window_docking;
mod window_events;
mod window_hooks;
mod window_input;
mod window_layers;
mod window_snapshot;

use pyo3::prelude::*;

pub use app::App;
pub use canvas::Painter;
pub use error::EngineError;
pub use event::Event;
pub use layer_window::PyLayerWindow;
pub use lock_api::{PyLockWindow, PySessionLock};
pub use node::Node;
pub use outputs::PyOutput;
pub use popup_window::PyPopupWindow;
pub use shader::Shader;
pub use thread_handle::LoopHandle;
pub use window::PyWindow;

/// The compiled extension module Python actually imports, as
/// `tess_re._core` (`pyproject.toml`'s `module-name`) -- `python/tess_re/
/// __init__.py` re-exports these as the public `tess_re` package surface.
#[pymodule]
fn _core(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_class::<App>()?;
    m.add_class::<PyWindow>()?;
    m.add_class::<PyLayerWindow>()?;
    m.add_class::<PyPopupWindow>()?;
    m.add_class::<PyLockWindow>()?;
    m.add_class::<PySessionLock>()?;
    m.add("LockError", m.py().get_type::<lock_api::LockError>())?;
    m.add(
        "LockStateError",
        m.py().get_type::<lock_api::LockStateError>(),
    )?;
    m.add(
        "UnlockUnconfirmed",
        m.py().get_type::<lock_api::UnlockUnconfirmed>(),
    )?;
    m.add_function(wrap_pyfunction!(lock_api::lock_exit_status, m)?)?;
    m.add_function(wrap_pyfunction!(lock_api::lock_exit, m)?)?;
    m.add_class::<PyOutput>()?;
    m.add_class::<clipboard::PyClipboard>()?;
    m.add_class::<clipboard::PyClipboardEvent>()?;
    m.add_class::<idle::PyIdleWatch>()?;
    m.add_class::<toplevels::PyToplevel>()?;
    m.add_class::<toplevels::PyToplevelWatch>()?;
    m.add_class::<window_capture::PyCapture>()?;
    m.add_class::<window_capture::PyCaptureFrame>()?;
    m.add(
        "UnsupportedPlatform",
        m.py().get_type::<layer_window::UnsupportedPlatform>(),
    )?;
    m.add_function(wrap_pyfunction!(layer_window::supports, m)?)?;
    m.add_function(wrap_pyfunction!(scheme::baseline_colors, m)?)?;
    m.add_class::<Node>()?;
    m.add_class::<Painter>()?;
    m.add_class::<gradient::PyGradient>()?;
    m.add_class::<cursor_image::PyCursorImage>()?;
    m.add_class::<Event>()?;
    m.add_class::<LoopHandle>()?;
    m.add_class::<timers::TimerHandle>()?;
    m.add_class::<frame_stats::StatsHandle>()?;
    m.add_class::<Shader>()?;
    m.add("ShaderError", m.py().get_type::<shader::ShaderError>())?;
    m.add_function(wrap_pyfunction!(register_font, m)?)?;
    m.add_function(wrap_pyfunction!(set_system_fonts, m)?)?;
    m.add_function(wrap_pyfunction!(system_fonts, m)?)?;
    Ok(())
}

/// M86: registers a font the caller already loaded (a `.ttf`/`.otf`/
/// `.ttc` file's raw bytes) with every current and future window in
/// this process -- `tess_re` never reads a font file itself. Returns the
/// family names the data contains, the exact strings a node's
/// `font_family` property must use. Raises `ValueError` if the data
/// holds no parseable font face. `&[u8]` borrows a Python `bytes`
/// directly rather than extracting it element by element.
#[pyfunction]
fn register_font(data: &[u8]) -> PyResult<Vec<String>> {
    engine_render::register_font(data.to_vec())
        .map_err(|e| pyo3::exceptions::PyValueError::new_err(e.to_string()))
}

/// 0.5.4 (#111): lets text use the fonts installed on this machine, for the
/// glyphs the bundled and registered fonts lack (CJK, Hebrew, Indic, color
/// emoji) and for family names that aren't registered. Off by default, so text
/// is the same on every machine; it applies to every window in this process,
/// live.
#[pyfunction]
fn set_system_fonts(enabled: bool) {
    engine_render::set_system_fonts(enabled);
}

/// Whether system fonts are on (`set_system_fonts`).
#[pyfunction]
fn system_fonts() -> bool {
    engine_render::system_fonts()
}
