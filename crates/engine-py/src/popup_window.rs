//! 0.5.8 (#223): `PopupWindow`, a window whose Wayland role is `xdg_popup`, parented to a
//! `LayerWindow` (or to another popup): a menu or flyout that hangs off a thin bar.
//!
//! It is a layer-thread surface like a `LayerWindow` (so its GPU surface, scale, input, frames,
//! input method and screen-reader tree are the layer path's) with a different role: the
//! compositor places it from the positioner (it flips and slides it to stay on screen), and a
//! grab makes an outside click end it, and Escape does not (the popup hears the key) (`closed`, reason `"dismissed"`).

use std::rc::Rc;

use engine_platform::layer_config::{Availability, PopupConfig, PopupEdge, adjust, availability};
use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;
use pyo3::types::{PyAny, PyDict, PyString};

use crate::layer_window::{LayerState, PopupSpec, Region, UnsupportedPlatform, extract_region_for};
use crate::window::PyWindow;

/// Window keys that mean nothing to a popup the compositor places and sizes.
const REFUSED: &[&str] = &[
    "title",
    "decorations",
    "maximized",
    "minimized",
    "fullscreen",
    "resize_border",
    "system_menu",
    "titlebar_double_click",
    "resize_cursors",
    "undecorated_shadow",
    "min_width",
    "min_height",
    "icon",
    "x",
    "y",
    "always_on_top",
    "resizable",
    "skip_taskbar",
    "blur_behind",
];

/// The popup's own settings: fixed once the popup is made.
const FIXED: &[&str] = &[
    "parent",
    "size",
    "anchor_rect",
    "anchor",
    "gravity",
    "constraint_adjustment",
    "offset",
    "grab",
    "geometry",
    "edge_margin",
];

/// `input_region`: `None` (the whole surface), `[]` (nothing), rectangles in the popup's own
/// logical pixels, or `"geometry"` (the popup's body, `geometry`, or the whole surface without
/// one). Not `"auto"`: a popup is not drawn as shapes the engine follows.
fn popup_region(
    value: &Bound<'_, PyAny>,
    size: (u32, u32),
    geometry: Option<(i32, i32, i32, i32)>,
) -> PyResult<Option<Vec<engine_platform::layer_config::Rect>>> {
    if let Ok(text) = value.cast::<PyString>()
        && text == "geometry"
    {
        return Ok(Some(vec![geometry.unwrap_or((
            0,
            0,
            size.0 as i32,
            size.1 as i32,
        ))]));
    }
    match extract_region_for("PopupWindow", value)? {
        Region::Rects(rects) => Ok(rects),
        Region::Auto => Err(bad(
            "input_region",
            "\"auto\" is for a LayerWindow; use None, [], \"geometry\" or a list of \
             (x, y, width, height) rectangles",
        )),
    }
}

fn bad(key: &str, what: &str) -> PyErr {
    PyValueError::new_err(format!("PopupWindow {key}: {what}"))
}

fn edge(key: &str, value: &str) -> PyResult<PopupEdge> {
    PopupEdge::parse(value).ok_or_else(|| {
        bad(
            key,
            &format!(
                "unknown edge {value:?}; valid: {}",
                PopupEdge::NAMES.join(", ")
            ),
        )
    })
}

fn pair_i32(key: &str, value: &Bound<'_, PyAny>) -> PyResult<(i32, i32)> {
    value
        .extract::<(i32, i32)>()
        .map_err(|_| bad(key, "must be two whole numbers"))
}

/// 0.6.12 (P10): `edge_margin`, whole pixels, zero or more: one number for every side or
/// `(top, right, bottom, left)`.
fn parse_edge_margin(value: &Bound<'_, PyAny>) -> PyResult<(i32, i32, i32, i32)> {
    let expected = "a whole number of pixels, zero or more, or (top, right, bottom, left)";
    if value.is_instance_of::<pyo3::types::PyBool>() {
        return Err(bad("edge_margin", &format!("must be {expected}")));
    }
    let sides = match value.extract::<i32>() {
        Ok(all) => (all, all, all, all),
        Err(_) => value
            .extract::<(i32, i32, i32, i32)>()
            .map_err(|_| bad("edge_margin", &format!("must be {expected}")))?,
    };
    if sides.0 < 0 || sides.1 < 0 || sides.2 < 0 || sides.3 < 0 {
        return Err(bad("edge_margin", &format!("must be {expected}")));
    }
    Ok(sides)
}

/// The parent's layer-thread state, from a `LayerWindow` or a `PopupWindow`.
fn parent_state(parent: &Bound<'_, PyAny>) -> PyResult<Rc<LayerState>> {
    let window = parent
        .cast::<PyWindow>()
        .map_err(|_| bad("parent", "must be a LayerWindow or a PopupWindow"))?;
    let state = window.borrow().handles.layer.clone();
    // A lock surface has no `get_popup`: menus on a lock window are overlays inside it.
    if state.as_ref().is_some_and(|state| state.lock) {
        return Err(bad(
            "parent",
            "a LockWindow cannot have popups; show menus as layers inside the window",
        ));
    }
    state.ok_or_else(|| {
        bad(
            "parent",
            "must be a LayerWindow or a PopupWindow, not an ordinary Window",
        )
    })
}

/// A menu or flyout the compositor places next to a rectangle of its parent.
#[pyclass(name = "PopupWindow", extends = PyWindow)]
pub struct PyPopupWindow;

#[pymethods]
impl PyPopupWindow {
    #[new]
    #[pyo3(signature = (
        parent,
        *,
        size,
        anchor_rect,
        anchor = "bottom_left",
        gravity = "bottom_right",
        constraint_adjustment = None,
        offset = None,
        grab = true,
        geometry = None,
        edge_margin = None,
        input_region = None,
        scheme = None,
        first_present = None,
        background = None
    ))]
    #[allow(clippy::too_many_arguments)]
    fn new(
        parent: &Bound<'_, PyAny>,
        size: &Bound<'_, PyAny>,
        anchor_rect: &Bound<'_, PyAny>,
        anchor: &str,
        gravity: &str,
        constraint_adjustment: Option<&Bound<'_, PyAny>>,
        offset: Option<&Bound<'_, PyAny>>,
        grab: bool,
        geometry: Option<&Bound<'_, PyAny>>,
        edge_margin: Option<&Bound<'_, PyAny>>,
        input_region: Option<&Bound<'_, PyAny>>,
        scheme: Option<&Bound<'_, PyAny>>,
        first_present: Option<&Bound<'_, PyAny>>,
        background: Option<&Bound<'_, PyAny>>,
    ) -> PyResult<PyClassInitializer<Self>> {
        match availability() {
            Availability::Unsupported(why) => return Err(UnsupportedPlatform::new_err(why)),
            Availability::Supported | Availability::Headless => {}
        }
        let parent_state = parent_state(parent)?;
        let (width, height): (u32, u32) = size.extract().map_err(|_| {
            bad(
                "size",
                "must be (width, height), two whole numbers of pixels above 0",
            )
        })?;
        let rect: (i32, i32, i32, i32) = anchor_rect.extract().map_err(|_| {
            bad(
                "anchor_rect",
                "must be (x, y, width, height), whole numbers",
            )
        })?;
        // Names, or one name, as in `constraint_adjustment=("flip_y", "slide_x")`.
        let names: Vec<String> = match constraint_adjustment {
            None => vec!["flip_y".into(), "slide_x".into()],
            Some(value) if value.is_none() => Vec::new(),
            Some(value) => {
                if let Ok(one) = value.cast::<PyString>() {
                    vec![one.to_string()]
                } else {
                    value.extract().map_err(|_| {
                        bad(
                            "constraint_adjustment",
                            "must be a name or a sequence of names",
                        )
                    })?
                }
            }
        };
        let mut adjustments = 0;
        for name in &names {
            adjustments |= adjust::parse(name).ok_or_else(|| {
                bad(
                    "constraint_adjustment",
                    &format!(
                        "unknown adjustment {name:?}; valid: {}",
                        adjust::NAMES.map(|(n, _)| n).join(", ")
                    ),
                )
            })?;
        }
        let config = PopupConfig {
            parent: 0,
            size: (width, height),
            anchor_rect: rect,
            anchor: edge("anchor", anchor)?,
            gravity: edge("gravity", gravity)?,
            adjustments,
            offset: offset
                .map(|v| pair_i32("offset", v))
                .transpose()?
                .unwrap_or((0, 0)),
            grab,
            geometry: match geometry {
                Some(value) if !value.is_none() => {
                    Some(value.extract::<(i32, i32, i32, i32)>().map_err(|_| {
                        bad(
                            "geometry",
                            "must be (x, y, width, height), whole numbers of pixels",
                        )
                    })?)
                }
                _ => None,
            },
            edge_margin: match edge_margin {
                Some(value) if !value.is_none() => parse_edge_margin(value)?,
                _ => (0, 0, 0, 0),
            },
            input_region: None,
        };
        let mut config = config;
        config.input_region = match input_region {
            Some(value) => popup_region(value, config.size, config.geometry)?,
            None => None,
        };
        config
            .validate()
            .map_err(|e| PyValueError::new_err(format!("PopupWindow {e}")))?;
        let mut base = PyWindow::construct(width, height, "popup", false, 0.0, 0.0)?;
        base.take_scheme(scheme, "PopupWindow")?;
        base.handles
            .first_present
            .configure(first_present, background)?;
        let handles = &mut base.handles;
        // Layout in logical pixels, drawn at the surface's scale; transparent so a rounded menu
        // needs no backdrop.
        handles.dpi_scaling.set(true);
        handles.transparent.set(true);
        let mut state = LayerState::new_popup();
        // The live region lives in the state's config, where `set` and `get` read it.
        state.config.borrow_mut().input_region = config.input_region.clone();
        state.popup = Some(PopupSpec {
            parent: parent_state,
            config,
        });
        handles.layer = Some(Rc::new(state));
        handles.tree.borrow_mut().set_window_drag_allowed(false);
        Ok(PyClassInitializer::from(base).add_subclass(Self))
    }

    /// Sets the window keys a popup shares (`touch_slop`, `partial_redraw`, ...). The popup's own
    /// settings are fixed when it is made, and the keys that mean nothing to a popup raise.
    #[pyo3(signature = (**props))]
    fn set(slf: &Bound<'_, Self>, props: Option<&Bound<'_, PyDict>>) -> PyResult<()> {
        let base = slf.as_super().borrow();
        let Some(props) = props else {
            return Ok(());
        };
        // #282: `input_region` is the one popup setting that changes after it is made.
        let mut region = None;
        let rest = PyDict::new(slf.py());
        for (name, value) in props.iter() {
            if name.extract::<String>().is_ok_and(|n| n == "input_region") {
                let state = base
                    .handles
                    .layer
                    .clone()
                    .expect("a PopupWindow has popup state");
                let spec = state
                    .popup
                    .as_ref()
                    .expect("a PopupWindow has a popup spec");
                region = Some(popup_region(
                    &value,
                    spec.config.size,
                    spec.config.geometry,
                )?);
            } else {
                rest.set_item(name, value)?;
            }
        }
        let props = &rest;
        for name in props.keys() {
            let name: String = name.extract()?;
            if FIXED.contains(&name.as_str()) {
                return Err(bad(&name, "can only be given to the constructor"));
            }
            if REFUSED.contains(&name.as_str()) {
                return Err(bad(
                    &name,
                    "means nothing to a popup the compositor places and sizes",
                ));
            }
        }
        // The shared keys first: `Window.set` is all-or-nothing, so a bad one leaves the region alone.
        base.set(Some(props))?;
        if let Some(region) = region {
            let state = base
                .handles
                .layer
                .clone()
                .expect("a PopupWindow has popup state");
            state.config.borrow_mut().input_region = region.clone();
            #[cfg(target_os = "linux")]
            if let (Some(controller), Some(id)) =
                (state.controller.borrow().as_ref(), state.id.get())
            {
                controller.set_input_region(id, region);
            }
        }
        Ok(())
    }

    /// Reads a popup setting (`size`, `anchor_rect`, `anchor`, `gravity`,
    /// `constraint_adjustment`, `offset`, `grab`, `geometry`, `edge_margin`, `edge_margin_applied`, `input_region`), where the compositor put it (`position`, in
    /// the parent's coordinates, `None` until it is placed), or anything `Window.get` reads.
    fn get(slf: &Bound<'_, Self>, name: &str) -> PyResult<Py<PyAny>> {
        let py = slf.py();
        let base = slf.as_super().borrow();
        let state = base
            .handles
            .layer
            .clone()
            .expect("a PopupWindow has popup state");
        let spec = state
            .popup
            .as_ref()
            .expect("a PopupWindow has a popup spec");
        let c = &spec.config;
        Ok(match name {
            "size" => c.size.into_pyobject(py)?.into_any().unbind(),
            "anchor_rect" => c.anchor_rect.into_pyobject(py)?.into_any().unbind(),
            "anchor" => c.anchor.name().into_pyobject(py)?.into_any().unbind(),
            "gravity" => c.gravity.name().into_pyobject(py)?.into_any().unbind(),
            "constraint_adjustment" => pyo3::types::PyTuple::new(py, adjust::names(c.adjustments))?
                .into_any()
                .unbind(),
            "offset" => c.offset.into_pyobject(py)?.into_any().unbind(),
            "grab" => c.grab.into_pyobject(py)?.to_owned().into_any().unbind(),
            "geometry" => c
                .geometry
                .unwrap_or((0, 0, c.size.0 as i32, c.size.1 as i32))
                .into_pyobject(py)?
                .into_any()
                .unbind(),
            "edge_margin" => c.edge_margin.into_pyobject(py)?.into_any().unbind(),
            "edge_margin_applied" => c.edge_fit().applied.into_pyobject(py)?.into_any().unbind(),
            "input_region" => match &state.config.borrow().input_region {
                None => py.None(),
                Some(rects) => pyo3::types::PyList::new(py, rects.iter().copied())?
                    .into_any()
                    .unbind(),
            },
            "position" => state
                .popup_position
                .get()
                .into_pyobject(py)?
                .into_any()
                .unbind(),
            _ => base.get(name, py)?,
        })
    }

    /// Closes the popup: `close_requested` first (a listener may cancel it), then `closed` with
    /// reason `"app"`. It happens on the loop's next turn. Called before the compositor has placed
    /// the popup, the close is remembered and made when it is: the popup never stays on screen.
    fn close(slf: &Bound<'_, Self>) {
        #[cfg(target_os = "linux")]
        {
            let base = slf.as_super().borrow();
            if let (Some(layer), Some(waker)) =
                (&base.handles.layer, base.handles.waker.borrow().as_ref())
            {
                layer.close(waker);
            }
        }
        #[cfg(not(target_os = "linux"))]
        let _ = slf;
    }
}
