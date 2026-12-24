//! M96: the properties of `node.set`/`node.get` that belong to one kind of
//! node -- text, text input, image, scroll view, and terminal. Like
//! `node_layout`, each property is one parser (checked against the node's
//! kind before anything is applied) and one reader.

use std::ops::Range;

use engine_core::{ContentFit, NodeKind, TextAlign};
use peniko::Color;
use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;
use pyo3::types::PyDict;

use crate::node::validate_rgba_frame_len;
use crate::node_layout::lookup;
use crate::node_props::{color_to_py, parse_color, parse_non_negative};

/// Every kind-specific property this module handles, in error order.
pub(crate) const KIND_PROPS: [&str; 68] = [
    // New: undo and redo of a text input's edits, opt in.
    "history",
    "text",
    "font_family",
    "font_weight",
    "font_size",
    "line_height",
    "text_align",
    "font_style",
    "letter_spacing",
    // New (TRE-9): the columns a tab fills to (a text or text_input).
    "tab_width",
    "tab_stops",
    "font_features",
    "font_variations",
    "vertical_align",
    "wrap",
    "max_lines",
    "overflow",
    "spans",
    "selectable",
    "multiline",
    "overwrite",
    "tab_navigates",
    "selection",
    "selection_start",
    "selection_end",
    "show_whitespace",
    "syntax_spans",
    "folded_ranges",
    // 0.6.17: a text input's code-editor hooks.
    "style_spans",
    "inline_nodes",
    "current_line_fill",
    "line_fills",
    "fold_marker",
    "fold_marker_color",
    "rgba",
    "pixel_width",
    "pixel_height",
    "fit",
    "orientation",
    "scroll_snap",
    "scroll_offset",
    "scroll_offset_x",
    "cols",
    "rows",
    "escape_chord",
    "escape_chord_reverse",
    // 0.6.12 (P8): how a terminal's cursor, bold, dim and underline are drawn.
    "caret_unfocused",
    "bold_weight",
    "dim_opacity",
    "underline_offset",
    "underline_thickness",
    "item_count",
    "item_extent",
    "svg",
    "svg_size",
    "svg_color",
    "svg_images",
    "svg_time",
    "svg_duration",
    // 0.6.12 (P9): a path's stroke style, and how an image is sampled.
    "stroke_cap",
    "stroke_join",
    "stroke_miter_limit",
    "stroke_dash",
    "stroke_dash_offset",
    "image_sampling",
    // New: a secret input's bullet, submit sink and (read-only) length.
    "bullet",
    "submit_sink",
    "length",
];

const TEXT_ALIGN: [(&str, TextAlign); 3] = [
    ("start", TextAlign::Start),
    ("center", TextAlign::Center),
    ("end", TextAlign::End),
];

pub(crate) const FIT: [(&str, ContentFit); 3] = [
    ("cover", ContentFit::Cover),
    ("contain", ContentFit::Contain),
    ("fill", ContentFit::Fill),
];

pub(crate) const IMAGE_SAMPLING: [(&str, engine_core::ImageSampling); 3] = [
    ("linear", engine_core::ImageSampling::Linear),
    ("nearest", engine_core::ImageSampling::Nearest),
    ("cubic", engine_core::ImageSampling::Cubic),
];

const STROKE_CAP: [(&str, peniko::kurbo::Cap); 3] = [
    ("butt", peniko::kurbo::Cap::Butt),
    ("round", peniko::kurbo::Cap::Round),
    ("square", peniko::kurbo::Cap::Square),
];

const STROKE_JOIN: [(&str, peniko::kurbo::Join); 3] = [
    ("miter", peniko::kurbo::Join::Miter),
    ("round", peniko::kurbo::Join::Round),
    ("bevel", peniko::kurbo::Join::Bevel),
];

/// `true` for italic.
pub(crate) const FONT_STYLE: [(&str, bool); 2] = [("normal", false), ("italic", true)];

/// `true` wraps.
pub(crate) const WRAP: [(&str, bool); 2] = [("word", true), ("none", false)];

/// `true` for an ellipsis.
pub(crate) const OVERFLOW: [(&str, bool); 2] = [("clip", false), ("ellipsis", true)];

/// 0.6.11: `"both"` scrolls on both axes, with the spec scrollbar.
const ORIENTATION: [(&str, engine_core::ScrollOrientation); 3] =
    engine_core::ScrollOrientation::ALL;

/// A parsed, validated write to one node.
pub(crate) struct KindChange {
    pub(crate) edit: Box<dyn FnOnce(&mut engine_core::Node)>,
    /// Applied after every other change in the same `set` -- a
    /// `selection` given with `text` selects in the new text.
    pub(crate) late: bool,
    /// Changes a terminal's grid or font, so its box follows.
    pub(crate) resizes_terminal: bool,
    /// Changes a virtual list's rows, so every built one is released and
    /// rebuilt at the next layout.
    pub(crate) resets_rows: bool,
    /// A new SVG document's width over height: the node's `aspect_ratio`
    /// follows it unless the app set its own.
    pub(crate) svg_ratio: Option<f64>,
}

pub(crate) fn change(edit: impl FnOnce(&mut engine_core::Node) + 'static) -> PyResult<KindChange> {
    Ok(KindChange {
        edit: Box::new(edit),
        late: false,
        resizes_terminal: false,
        resets_rows: false,
        svg_ratio: None,
    })
}

fn parse_svg_color(value: &Bound<'_, PyAny>) -> PyResult<Option<Color>> {
    if value.is_none() {
        return Ok(None);
    }
    parse_color(value, "svg_color").map(Some)
}

fn parse_svg_images(value: &Bound<'_, PyAny>) -> PyResult<engine_core::SvgImages> {
    let expected = "a dict of href -> (rgba bytes, width, height)";
    let dict = value
        .cast::<PyDict>()
        .map_err(|_| invalid("svg_images", expected))?;
    let mut images = Vec::new();
    for (href, entry) in dict.iter() {
        let href: String = href
            .extract()
            .map_err(|_| invalid("svg_images", "keyed by str hrefs"))?;
        let (rgba, width, height): (Vec<u8>, u32, u32) = entry
            .extract()
            .map_err(|_| invalid("svg_images", expected))?;
        validate_rgba_frame_len(
            &format!("node property `svg_images` entry {href:?}"),
            rgba.len(),
            width,
            height,
        )?;
        images.push((
            href,
            std::sync::Arc::new(engine_core::SvgBitmap::new(rgba, width, height)),
        ));
    }
    Ok(engine_core::SvgImages(std::sync::Arc::new(images)))
}

/// `svg`, `svg_color` and `svg_images`: whichever comes first in the call
/// parses the document with the new value of each one given, and the node's
/// current value of each one not.
fn svg_properties(name: &str, kind: &NodeKind, props: &Bound<'_, PyDict>) -> PyResult<KindChange> {
    let owner = ["svg", "svg_color", "svg_images"]
        .into_iter()
        .find(|n| props.contains(*n).unwrap_or(false));
    if owner != Some(name) {
        return change(|_| {});
    }
    let current = match kind {
        NodeKind::Svg(state) => Some(state),
        _ => None,
    };
    let (source, is_text) = match props.get_item("svg")? {
        Some(value) => match value.extract::<String>() {
            Ok(text) => (text.into_bytes(), true),
            Err(_) => (
                value
                    .extract::<Vec<u8>>()
                    .map_err(|_| invalid("svg", "an SVG document as a str or bytes"))?,
                false,
            ),
        },
        None => match current {
            Some(state) => (state.source.to_vec(), state.source_is_text),
            None => return change(|_| {}),
        },
    };
    let color = match props.get_item("svg_color")? {
        Some(v) => parse_svg_color(&v)?,
        None => current.and_then(|state| state.color),
    };
    let images = match props.get_item("svg_images")? {
        Some(v) => parse_svg_images(&v)?,
        None => current
            .map(|state| state.images.clone())
            .unwrap_or_default(),
    };
    svg_change(source, is_text, color, images, !props.contains("svg")?)
}

/// Parses `source` (raising for a bad document) into a change that installs
/// it, and the aspect ratio the node should follow.
fn svg_change(
    source: Vec<u8>,
    is_text: bool,
    color: Option<Color>,
    images: engine_core::SvgImages,
    keep_time: bool,
) -> PyResult<KindChange> {
    let fonts = svg_fonts();
    let document = engine_core::SvgDocument::parse_full(&source, &fonts, color, &images).map_err(
        |reason| PyValueError::new_err(format!("node property `svg` isn't a valid SVG: {reason}")),
    )?;
    let ratio = document.width / document.height;
    let mut kind_change = change(move |node| {
        if let NodeKind::Svg(state) = &mut node.kind {
            // The animation restarts from time 0 with a new document.
            let fresh = engine_core::SvgState::new(document, source, is_text, color, images, fonts);
            let old = std::mem::replace(state, fresh);
            // A new color or images keep the animation where it is; a new document starts over.
            if keep_time && old.source == state.source {
                state.keep_time_of(old);
            }
        }
    })?;
    kind_change.svg_ratio = Some(ratio);
    Ok(kind_change)
}

/// An SVG's text is outlined when its document is parsed, so when the fonts
/// have changed since `seen` (a font registered, system fonts turned on or
/// off) every document with text is parsed again. One atomic load when
/// nothing changed.
pub(crate) fn refresh_svg_text(
    tree: &std::cell::RefCell<engine_core::Tree>,
    seen: &std::cell::Cell<u64>,
) {
    let generation = engine_render::font_generation();
    if generation == seen.get() {
        return;
    }
    seen.set(generation);
    let fonts = svg_fonts();
    tree.borrow_mut().reparse_svgs(&fonts);
}

/// The fonts an SVG's text is shaped with: the engine's own, rebuilt only
/// when a font is registered.
pub(crate) fn svg_fonts() -> engine_core::SvgFonts {
    use std::sync::Mutex;
    static CACHE: Mutex<Option<(u64, engine_core::SvgFonts)>> = Mutex::new(None);
    let mut cache = CACHE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let generation = engine_render::font_generation();
    if let Some((cached, fonts)) = cache.as_ref()
        && *cached == generation
    {
        return fonts.clone();
    }
    let (generation, files) = engine_render::all_fonts();
    let fonts = engine_core::SvgFonts::new(&files, engine_render::system_fonts());
    *cache = Some((generation, fonts.clone()));
    fonts
}

/// `inline_nodes`: `(offset, (rgba, pixel_width, pixel_height), width, height, alt)` entries,
/// sorted by offset, each offset that of a U+FFFC in `content`.
fn parse_inline_nodes(
    value: &Bound<'_, PyAny>,
    content: &str,
) -> PyResult<Vec<engine_core::InlineNode>> {
    let name = "inline_nodes";
    let expected = "a list of (offset, (rgba, pixel_width, pixel_height), width, height, alt) \
                    tuples";
    let items: Vec<Bound<'_, PyAny>> = value.extract().map_err(|_| invalid(name, expected))?;
    let mut out: Vec<engine_core::InlineNode> = Vec::with_capacity(items.len());
    for item in &items {
        type Entry<'py> = (
            Bound<'py, PyAny>,
            Bound<'py, PyAny>,
            Bound<'py, PyAny>,
            Bound<'py, PyAny>,
            Bound<'py, PyAny>,
        );
        let (offset, image, width, height, alt): Entry =
            item.extract().map_err(|_| invalid(name, expected))?;
        not_bool(&offset, name, expected)?;
        let offset: usize = offset.extract().map_err(|_| invalid(name, expected))?;
        if out.last().is_some_and(|last| last.offset >= offset) {
            return Err(invalid(name, "sorted by offset, one entry for each offset"));
        }
        if !content
            .get(offset..)
            .is_some_and(|rest| rest.starts_with(engine_core::INLINE_NODE_CHAR))
        {
            return Err(invalid(
                name,
                &format!("on a U+FFFC of the text: there is none at byte {offset}"),
            ));
        }
        let (rgba, pixel_width, pixel_height): (Vec<u8>, u32, u32) =
            image.extract().map_err(|_| invalid(name, expected))?;
        if pixel_width == 0 || pixel_height == 0 {
            return Err(invalid(name, "images of at least 1x1 pixels"));
        }
        validate_rgba_frame_len(
            &format!("node property `{name}` entry at byte {offset}"),
            rgba.len(),
            pixel_width,
            pixel_height,
        )?;
        let size = |value: &Bound<'_, PyAny>| -> PyResult<f32> {
            let expected = "sizes that are finite numbers above 0";
            not_bool(value, name, expected)?;
            value
                .extract::<f32>()
                .ok()
                .filter(|s| s.is_finite() && *s > 0.0)
                .ok_or_else(|| invalid(name, expected))
        };
        out.push(engine_core::InlineNode {
            offset,
            image: peniko::ImageData {
                data: peniko::Blob::from(rgba),
                format: peniko::ImageFormat::Rgba8,
                alpha_type: peniko::ImageAlphaType::Alpha,
                width: pixel_width,
                height: pixel_height,
            },
            width: size(&width)?,
            height: size(&height)?,
            alt: string(&alt, name)?,
        });
    }
    Ok(out)
}

fn invalid(name: &str, expected: &str) -> PyErr {
    PyValueError::new_err(format!("node property `{name}` must be {expected}"))
}

/// A `tab_stops` value as the stops, checked whole before anything changes.
fn parse_tab_stops(value: &Bound<'_, PyAny>, name: &str) -> PyResult<Vec<f32>> {
    const EXPECTED: &str = "a list of at most 256 finite numbers above 0 and at most 100000, \
                            strictly ascending";
    let items: Vec<Bound<'_, PyAny>> = if let Ok(list) = value.cast::<pyo3::types::PyList>() {
        // The length before the items, so that a huge list costs nothing.
        if list.len() > engine_core::MAX_TAB_STOPS {
            return Err(invalid(name, EXPECTED));
        }
        list.iter().collect()
    } else if let Ok(tuple) = value.cast::<pyo3::types::PyTuple>() {
        if tuple.len() > engine_core::MAX_TAB_STOPS {
            return Err(invalid(name, EXPECTED));
        }
        tuple.iter().collect()
    } else {
        return Err(invalid(name, EXPECTED));
    };
    let mut stops: Vec<f32> = Vec::with_capacity(items.len());
    for item in items {
        if item.is_instance_of::<pyo3::types::PyTuple>()
            || item.is_instance_of::<pyo3::types::PyList>()
        {
            return Err(invalid(
                name,
                "a list of numbers: `(position, kind)` items, for right, center or decimal \
                 stops, are not supported yet",
            ));
        }
        not_bool(&item, name, EXPECTED)?;
        let stop = item.extract::<f64>().map_err(|_| invalid(name, EXPECTED))?;
        // NaN fails the first comparison.
        if !(stop > 0.0 && stop <= engine_core::MAX_TAB_STOP) {
            return Err(invalid(name, EXPECTED));
        }
        // Compared as stored, so two that round to the same position are refused.
        let stop = stop as f32;
        if stop <= stops.last().copied().unwrap_or(0.0) {
            return Err(invalid(name, EXPECTED));
        }
        stops.push(stop);
    }
    Ok(stops)
}

/// A node's `tab_stops` as Python reads it: a new list, empty when there are none.
fn tab_stops(settings: &engine_core::FontSettings) -> Vec<f64> {
    settings.tabs.as_ref().map_or_else(Vec::new, |tabs| {
        tabs.stops.iter().map(|&stop| f64::from(stop)).collect()
    })
}

fn not_bool(value: &Bound<'_, PyAny>, name: &str, expected: &str) -> PyResult<()> {
    if value.is_instance_of::<pyo3::types::PyBool>() {
        return Err(invalid(name, expected));
    }
    Ok(())
}

fn string(value: &Bound<'_, PyAny>, name: &str) -> PyResult<String> {
    value.extract().map_err(|_| invalid(name, "a str"))
}

fn positive(value: &Bound<'_, PyAny>, name: &str) -> PyResult<f32> {
    not_bool(value, name, "a positive number")?;
    let number: f32 = value
        .extract()
        .map_err(|_| invalid(name, "a positive number"))?;
    if number <= 0.0 || !number.is_finite() {
        return Err(invalid(name, "a positive number"));
    }
    Ok(number)
}

fn boolean(value: &Bound<'_, PyAny>, name: &str) -> PyResult<bool> {
    if !value.is_instance_of::<pyo3::types::PyBool>() {
        return Err(invalid(name, "a bool"));
    }
    value.extract()
}

/// The line of a property error for a bad font setting: what the property takes, then what was
/// wrong with the value.
fn bad_font_setting(name: &str, expected: &str, detail: &str) -> PyErr {
    invalid(name, &format!("{expected} ({detail})"))
}

/// `font_features` (or a span's): `None`, a dict of 4-character tags to ints (`0..=65535`) or
/// bools, or a CSS-like str (`"tnum, liga 0"`); normalized (sorted, one entry per tag).
pub(crate) fn parse_font_features(
    value: &Bound<'_, PyAny>,
    name: &str,
) -> PyResult<Vec<(engine_core::FontTag, u16)>> {
    let expected = "None, a dict of 4-character tags to ints (0 to 65535) or bools, or a \
                    CSS-like str such as \"tnum, liga 0\"";
    if value.is_none() {
        return Ok(Vec::new());
    }
    if let Ok(text) = value.extract::<String>() {
        return engine_core::parse_features(&text)
            .map_err(|detail| bad_font_setting(name, expected, &detail));
    }
    let dict = value
        .cast::<PyDict>()
        .map_err(|_| invalid(name, expected))?;
    let mut out = Vec::with_capacity(dict.len());
    for (key, item) in dict.iter() {
        let tag: String = key
            .extract()
            .map_err(|_| bad_font_setting(name, expected, "a tag is not a str"))?;
        let bytes = engine_core::check_tag(&tag)
            .map_err(|detail| bad_font_setting(name, expected, &detail))?;
        let number = if item.is_instance_of::<pyo3::types::PyBool>() {
            i64::from(item.extract::<bool>()?)
        } else {
            item.extract::<i64>().map_err(|_| {
                bad_font_setting(
                    name,
                    expected,
                    &format!("feature {tag:?} needs an int or a bool"),
                )
            })?
        };
        let number = engine_core::check_feature_value(&tag, number)
            .map_err(|detail| bad_font_setting(name, expected, &detail))?;
        out.push((bytes, number));
    }
    Ok(engine_core::normalize_features(out))
}

/// `font_variations` (or a span's): `None`, a dict of 4-character tags to finite numbers, or a
/// CSS-like str (`"'wght' 650, 'wdth' 90"`); normalized (sorted, one entry per tag).
pub(crate) fn parse_font_variations(
    value: &Bound<'_, PyAny>,
    name: &str,
) -> PyResult<Vec<(engine_core::FontTag, f32)>> {
    let expected = "None, a dict of 4-character tags to finite numbers, or a CSS-like str \
                    such as \"'wght' 650, 'wdth' 90\"";
    if value.is_none() {
        return Ok(Vec::new());
    }
    if let Ok(text) = value.extract::<String>() {
        return engine_core::parse_variations(&text)
            .map_err(|detail| bad_font_setting(name, expected, &detail));
    }
    let dict = value
        .cast::<PyDict>()
        .map_err(|_| invalid(name, expected))?;
    let mut out = Vec::with_capacity(dict.len());
    for (key, item) in dict.iter() {
        let tag: String = key
            .extract()
            .map_err(|_| bad_font_setting(name, expected, "a tag is not a str"))?;
        let bytes = engine_core::check_tag(&tag)
            .map_err(|detail| bad_font_setting(name, expected, &detail))?;
        if item.is_instance_of::<pyo3::types::PyBool>() {
            return Err(bad_font_setting(
                name,
                expected,
                &format!("axis {tag:?} needs a number, not a bool"),
            ));
        }
        let number: f64 = item.extract().map_err(|_| {
            bad_font_setting(name, expected, &format!("axis {tag:?} needs a number"))
        })?;
        let number = engine_core::check_variation_value(&tag, number)
            .map_err(|detail| bad_font_setting(name, expected, &detail))?;
        out.push((bytes, number));
    }
    Ok(engine_core::normalize_variations(out))
}

/// A tag as the str it is (a tag is printable ASCII, checked when it was made).
fn tag_str(tag: &engine_core::FontTag) -> String {
    tag.iter().map(|b| char::from(*b)).collect()
}

/// The features as the dict `font_features` reads back; `None` for none.
fn features_to_py(settings: &engine_core::FontSettings, py: Python<'_>) -> PyResult<Py<PyAny>> {
    if settings.features.is_empty() {
        return Ok(py.None());
    }
    let dict = PyDict::new(py);
    for (tag, value) in &settings.features {
        dict.set_item(tag_str(tag), *value)?;
    }
    to_py(dict, py)
}

/// The variations as the dict `font_variations` reads back; `None` for none.
fn variations_to_py(settings: &engine_core::FontSettings, py: Python<'_>) -> PyResult<Py<PyAny>> {
    if settings.variations.is_empty() {
        return Ok(py.None());
    }
    let dict = PyDict::new(py);
    for (tag, value) in &settings.variations {
        dict.set_item(tag_str(tag), f64::from(*value))?;
    }
    to_py(dict, py)
}

/// Adds a span's `font_features` and `font_variations` to the dict it reads back as, for each
/// kind it sets.
fn put_font_settings(
    style: &Bound<'_, PyDict>,
    settings: &engine_core::FontSettings,
) -> PyResult<()> {
    if !settings.features.is_empty() {
        let dict = PyDict::new(style.py());
        for (tag, value) in &settings.features {
            dict.set_item(tag_str(tag), *value)?;
        }
        style.set_item("font_features", dict)?;
    }
    if !settings.variations.is_empty() {
        let dict = PyDict::new(style.py());
        for (tag, value) in &settings.variations {
            dict.set_item(tag_str(tag), f64::from(*value))?;
        }
        style.set_item("font_variations", dict)?;
    }
    Ok(())
}

fn keyword<T: Copy>(table: &[(&str, T)], value: &Bound<'_, PyAny>, name: &str) -> PyResult<T> {
    let text = value.extract::<String>().unwrap_or_default();
    lookup(table, &text).map_err(|expected| invalid(name, &expected))
}

fn name_of<T: PartialEq>(table: &[(&'static str, T)], value: &T) -> &'static str {
    table
        .iter()
        .find(|(_, v)| v == value)
        .map_or("?", |(n, _)| *n)
}

/// A byte range of `text`, on character boundaries.
fn byte_range(text: &str, start: usize, end: usize, name: &str) -> PyResult<Range<usize>> {
    if start > end
        || end > text.len()
        || !text.is_char_boundary(start)
        || !text.is_char_boundary(end)
    {
        return Err(invalid(
            name,
            &format!(
                "byte offsets with start <= end <= {} on character boundaries",
                text.len()
            ),
        ));
    }
    Ok(start..end)
}

/// Which kinds `name` applies to, as words and as a test.
fn applies(name: &str) -> (&'static str, fn(&NodeKind) -> bool) {
    fn text(kind: &NodeKind) -> bool {
        matches!(kind, NodeKind::Text(_))
    }
    fn text_like(kind: &NodeKind) -> bool {
        matches!(kind, NodeKind::Text(_) | NodeKind::TextField(_))
    }
    fn text_input(kind: &NodeKind) -> bool {
        matches!(kind, NodeKind::TextField(_))
    }
    fn sized_text(kind: &NodeKind) -> bool {
        matches!(
            kind,
            NodeKind::Text(_) | NodeKind::TextField(_) | NodeKind::Terminal(_)
        )
    }
    fn selectable(kind: &NodeKind) -> bool {
        matches!(
            kind,
            NodeKind::TextField(_) | NodeKind::Terminal(_) | NodeKind::Text(_)
        )
    }
    fn image(kind: &NodeKind) -> bool {
        matches!(kind, NodeKind::Image(_))
    }
    fn path(kind: &NodeKind) -> bool {
        matches!(kind, NodeKind::Path(_))
    }
    fn svg(kind: &NodeKind) -> bool {
        matches!(kind, NodeKind::Svg(_))
    }
    fn scroll_view(kind: &NodeKind) -> bool {
        matches!(kind, NodeKind::ScrollView(_))
    }
    fn terminal(kind: &NodeKind) -> bool {
        matches!(kind, NodeKind::Terminal(_))
    }
    fn secret_input(kind: &NodeKind) -> bool {
        crate::secret_props::is_secret(kind)
    }
    fn scroller(kind: &NodeKind) -> bool {
        matches!(kind, NodeKind::ScrollView(_) | NodeKind::VirtualList(_))
    }
    fn virtual_list(kind: &NodeKind) -> bool {
        matches!(kind, NodeKind::VirtualList(_))
    }
    match name {
        "text" | "font_weight" => ("a text or text_input", text_like),
        // 0.6.12 (P8): a terminal takes a font family and a line height too.
        "font_size" | "font_family" | "line_height" => {
            ("a text, text_input, or terminal", sized_text)
        }
        "text_align" | "font_style" | "max_lines" | "spans" | "selectable" => ("a text", text),
        // 0.6.11 (P3): a text input takes these too.
        "letter_spacing" | "vertical_align" | "font_features" | "font_variations" => {
            ("a text or text_input", text_like)
        }
        // #285: a text input takes `wrap` and `overflow` too.
        "wrap" | "overflow" => ("a text or text_input", text_like),
        // TRE-9: tab stops, in static text and in a text input.
        "tab_width" | "tab_stops" => ("a text or text_input", text_like),
        "multiline" | "overwrite" | "tab_navigates" | "show_whitespace" | "syntax_spans"
        | "folded_ranges" | "selection_start" | "selection_end" | "style_spans"
        | "inline_nodes" | "current_line_fill" | "line_fills" | "fold_marker"
        | "fold_marker_color" | "history" => ("a text_input", text_input),
        "selection" => ("a text, text_input or terminal", selectable),
        "rgba" | "pixel_width" | "pixel_height" | "fit" | "image_sampling" => ("an image", image),
        "stroke_cap" | "stroke_join" | "stroke_miter_limit" | "stroke_dash"
        | "stroke_dash_offset" => ("a path", path),
        "svg" | "svg_size" | "svg_color" | "svg_images" | "svg_time" | "svg_duration" => {
            ("an svg", svg)
        }
        "orientation" | "scroll_snap" | "scroll_offset_x" => ("a scroll_view", scroll_view),
        "scroll_offset" => ("a scroll_view or virtual_list", scroller),
        "item_count" | "item_extent" => ("a virtual_list", virtual_list),
        "bullet" | "submit_sink" | "length" => ("a secret_input", secret_input),
        _ => ("a terminal", terminal),
    }
}

/// Parses kind property `name` for a node of `kind`, or `None` if it isn't
/// one. `props` is the whole `set` call, for properties set together.
pub(crate) fn parse_kind_prop(
    name: &str,
    value: &Bound<'_, PyAny>,
    kind: &NodeKind,
    props: &Bound<'_, PyDict>,
) -> Option<PyResult<KindChange>> {
    // 0.6.11: the scrollbar and scroll-feel properties of a scroll view and a list.
    if let Some(parsed) = crate::scrollbar_props::parse(name, value, kind) {
        return Some(parsed);
    }
    // 0.6.12: which rows of a virtual list are chosen.
    if let Some(parsed) = crate::list_selection::parse(name, value, kind, props) {
        return Some(parsed);
    }
    // 0.6.18: `reorderable` and the properties of its rows.
    if let Some(parsed) = crate::reorder::parse(name, value, kind) {
        return Some(parsed);
    }
    if !KIND_PROPS.contains(&name) {
        return None;
    }
    let (kinds, test) = applies(name);
    if !test(kind) {
        return Some(Err(PyValueError::new_err(format!(
            "node property `{name}` applies only to {kinds} node"
        ))));
    }
    Some(parse_known(name, value, kind, props))
}

fn parse_known(
    name: &str,
    value: &Bound<'_, PyAny>,
    kind: &NodeKind,
    props: &Bound<'_, PyDict>,
) -> PyResult<KindChange> {
    match name {
        "escape_chord" | "escape_chord_reverse" => {
            let chord = if value.is_none() {
                None
            } else {
                let text: String = value.extract().map_err(|_| {
                    invalid(name, "a chord string like \"ctrl+shift+escape\", or None")
                })?;
                Some(engine_core::KeyChord::parse(&text).map_err(PyValueError::new_err)?)
            };
            let forward = name == "escape_chord";
            change(move |node| {
                if let NodeKind::Terminal(state) = &mut node.kind {
                    if forward {
                        state.escape_chord = chord;
                    } else {
                        state.escape_chord_reverse = chord;
                    }
                }
            })
        }
        "svg_size" | "svg_duration" | "length" => Err(PyValueError::new_err(format!(
            "node property `{name}` is read-only"
        ))),
        "bullet" => crate::secret_props::parse_bullet(value),
        "submit_sink" => crate::secret_props::parse_submit_sink(value),
        // 0.5.10 (#245): the seconds into the document's SMIL animation.
        "svg_time" => {
            not_bool(value, name, "a number of seconds, 0 or more")?;
            let seconds: f64 = value
                .extract()
                .map_err(|_| invalid(name, "a number of seconds, 0 or more"))?;
            if !seconds.is_finite() || seconds < 0.0 {
                return Err(invalid(name, "a number of seconds, 0 or more"));
            }
            let mut time = change(move |node| {
                if let NodeKind::Svg(state) = &mut node.kind {
                    state.set_time(seconds);
                }
            })?;
            // After a new `svg` given in the same call, which starts at time 0.
            time.late = true;
            Ok(time)
        }
        // 0.5.4 (#141, #144, #147): the document, what `currentColor` is, and
        // the decoded images it refers to. They parse together, once, so the
        // first of them in a call does it all with the others' new values.
        "svg" | "svg_color" | "svg_images" => svg_properties(name, kind, props),
        "text" => {
            let text = string(value, name)?;
            change(move |node| match &mut node.kind {
                NodeKind::Text(state) => state.content = text,
                // The same text again (a framework that binds text two-way sets it after every
                // keystroke) leaves the caret and the selection where they are; a different one
                // puts the caret at its end.
                NodeKind::TextField(state) if state.content != text => {
                    state.cursor = text.len();
                    state.selection_anchor = None;
                    state.content.set(text);
                    state.drop_stale_inline_nodes();
                    // A different text is a new document: there is nothing to undo back to.
                    state.clear_history();
                }
                _ => {}
            })
        }
        "font_family" => {
            let family = string(value, name)?;
            if family.is_empty() {
                return Err(invalid(name, "a non-empty str"));
            }
            let mut resize = change(move |node| match &mut node.kind {
                NodeKind::Text(state) => state.font_family = family,
                NodeKind::TextField(state) => state.font_family = family,
                NodeKind::Terminal(state) => state.font_family = family,
                _ => {}
            })?;
            resize.resizes_terminal = matches!(kind, NodeKind::Terminal(_));
            Ok(resize)
        }
        "font_weight" => {
            let expected = "a number from 1 to 1000";
            not_bool(value, name, expected)?;
            let weight: f32 = value.extract().map_err(|_| invalid(name, expected))?;
            if !(1.0..=1000.0).contains(&weight) {
                return Err(invalid(name, expected));
            }
            change(move |node| match &mut node.kind {
                NodeKind::Text(state) => state.font_weight = weight,
                NodeKind::TextField(state) => state.font_weight = weight,
                _ => {}
            })
        }
        "font_size" => {
            let size = positive(value, name)?;
            let mut resize = change(move |node| match &mut node.kind {
                NodeKind::Text(state) => state.font_size = size,
                NodeKind::TextField(state) => state.font_size = size,
                NodeKind::Terminal(state) => state.font_size = size,
                _ => {}
            })?;
            resize.resizes_terminal = matches!(kind, NodeKind::Terminal(_));
            Ok(resize)
        }
        "line_height" => {
            let ratio = if value.is_none() {
                None
            } else {
                Some(positive(value, name)?)
            };
            let mut resize = change(move |node| match &mut node.kind {
                NodeKind::Text(state) => state.line_height = ratio,
                NodeKind::TextField(state) => state.line_height = ratio,
                NodeKind::Terminal(state) => state.line_height = ratio,
                _ => {}
            })?;
            resize.resizes_terminal = matches!(kind, NodeKind::Terminal(_));
            Ok(resize)
        }
        "caret_unfocused" => {
            let mode = keyword(&engine_core::UnfocusedCursor::ALL, value, name)?;
            change(move |node| {
                if let NodeKind::Terminal(state) = &mut node.kind {
                    state.caret_unfocused = mode;
                }
            })
        }
        "bold_weight" => {
            let expected = "a number from 1 to 1000";
            not_bool(value, name, expected)?;
            let weight: f32 = value.extract().map_err(|_| invalid(name, expected))?;
            if !(1.0..=1000.0).contains(&weight) {
                return Err(invalid(name, expected));
            }
            change(move |node| {
                if let NodeKind::Terminal(state) = &mut node.kind {
                    state.bold_weight = weight;
                }
            })
        }
        "dim_opacity" => {
            let expected = "a number from 0 to 1";
            not_bool(value, name, expected)?;
            let opacity: f32 = value.extract().map_err(|_| invalid(name, expected))?;
            if !(0.0..=1.0).contains(&opacity) {
                return Err(invalid(name, expected));
            }
            change(move |node| {
                if let NodeKind::Terminal(state) = &mut node.kind {
                    state.dim_opacity = opacity;
                }
            })
        }
        "underline_offset" | "underline_thickness" => {
            let pixels = if value.is_none() {
                None
            } else {
                Some(parse_non_negative(value, name)? as f32)
            };
            let offset = name == "underline_offset";
            change(move |node| {
                if let NodeKind::Terminal(state) = &mut node.kind {
                    if offset {
                        state.underline_offset = pixels;
                    } else {
                        state.underline_thickness = pixels;
                    }
                }
            })
        }
        // 0.6.11 (P3): `"start"`, `"center"` or `"end"`; on a text input also `None`, which is
        // `"center"` for a single-line input and `"start"` for a multiline one.
        "vertical_align" => {
            let expected = if matches!(kind, NodeKind::TextField(_)) {
                "\"start\", \"center\", \"end\" or None"
            } else {
                "\"start\", \"center\" or \"end\""
            };
            let align = if value.is_none() && matches!(kind, NodeKind::TextField(_)) {
                None
            } else {
                let word: String = value.extract().map_err(|_| invalid(name, expected))?;
                Some(
                    engine_core::VerticalAlign::parse(&word)
                        .ok_or_else(|| invalid(name, expected))?,
                )
            };
            change(move |node| match &mut node.kind {
                NodeKind::Text(state) => {
                    state.options.vertical_align =
                        align.unwrap_or(engine_core::VerticalAlign::Start)
                }
                NodeKind::TextField(state) => {
                    state.vertical_align = align;
                    state.follow_stamp = 0;
                }
                _ => {}
            })
        }
        "text_align" => {
            let align = keyword(&TEXT_ALIGN, value, name)?;
            change(move |node| {
                if let NodeKind::Text(state) = &mut node.kind {
                    state.align = align;
                }
            })
        }
        // #285: on a text input `wrap` is `"word"`, `"none"` or `None` (as it was), and `overflow`
        // is `"scroll"`, `"ellipsis"`, `"clip"` or `None` (as it was).
        "wrap" | "overflow" if matches!(kind, NodeKind::TextField(_)) => {
            let is_wrap = name == "wrap";
            let expected = if is_wrap {
                "\"word\", \"none\" or None"
            } else {
                "\"scroll\", \"ellipsis\", \"clip\" or None"
            };
            let (wrap, overflow) = if value.is_none() {
                (None, None)
            } else {
                let word: String = value.extract().map_err(|_| invalid(name, expected))?;
                if is_wrap {
                    (
                        Some(lookup(&WRAP, &word).map_err(|_| invalid(name, expected))?),
                        None,
                    )
                } else {
                    (
                        None,
                        Some(
                            engine_core::FieldOverflow::parse(&word)
                                .ok_or_else(|| invalid(name, expected))?,
                        ),
                    )
                }
            };
            change(move |node| {
                if let NodeKind::TextField(state) = &mut node.kind {
                    let before = (state.wrap, state.overflow);
                    if is_wrap {
                        state.wrap = wrap;
                    } else {
                        state.overflow = overflow;
                    }
                    let scrolled = state.horizontal_scroll_offset.current != 0.0
                        || state.scroll_offset.current != 0.0;
                    if state.multiline && scrolled {
                        // The scroll was for the old layout: the text renderer keeps the row at
                        // the top of the view there (`follow_fields`). The first change before
                        // that is done keeps its scroll; later ones are for the same view.
                        // An input that has not scrolled has no view to keep: it starts at the
                        // top and follows its caret, as it always did.
                        if before != (state.wrap, state.overflow) && state.scroll_anchor.is_none() {
                            state.scroll_anchor = Some(engine_core::ScrollAnchor {
                                horizontal: state.horizontal_scroll_offset.current,
                                vertical: state.scroll_offset.current,
                                wrap: before.0,
                                overflow: before.1,
                            });
                        }
                    } else {
                        // Nothing to keep: start from the top left.
                        state.scroll_anchor = None;
                        state.horizontal_scroll_offset.current = 0.0;
                        state.scroll_offset.current = 0.0;
                        state.follow_stamp = 0;
                    }
                }
            })
        }
        "font_style" | "wrap" | "overflow" => {
            let table = match name {
                "font_style" => &FONT_STYLE,
                "wrap" => &WRAP,
                _ => &OVERFLOW,
            };
            let on = keyword(table, value, name)?;
            let field = name.to_string();
            change(move |node| {
                if let NodeKind::Text(state) = &mut node.kind {
                    match field.as_str() {
                        "font_style" => state.options.italic = on,
                        "wrap" => state.options.wrap = on,
                        _ => state.options.ellipsis = on,
                    }
                }
            })
        }
        "font_features" => {
            let parsed = parse_font_features(value, name)?;
            change(move |node| match &mut node.kind {
                NodeKind::Text(state) => state.options.font_settings.set_features(parsed),
                NodeKind::TextField(state) => {
                    state.font_settings.set_features(parsed);
                    state.follow_stamp = 0;
                }
                _ => {}
            })
        }
        "font_variations" => {
            let parsed = parse_font_variations(value, name)?;
            change(move |node| match &mut node.kind {
                NodeKind::Text(state) => state.options.font_settings.set_variations(parsed),
                NodeKind::TextField(state) => {
                    state.font_settings.set_variations(parsed);
                    state.follow_stamp = 0;
                }
                _ => {}
            })
        }
        "letter_spacing" => {
            not_bool(value, name, "a number")?;
            let spacing: f32 = value
                .extract()
                .ok()
                .filter(|v: &f32| v.is_finite())
                .ok_or_else(|| invalid(name, "a number"))?;
            change(move |node| match &mut node.kind {
                NodeKind::Text(state) => state.options.letter_spacing = spacing,
                NodeKind::TextField(state) => {
                    state.letter_spacing = spacing;
                    state.follow_stamp = 0;
                }
                _ => {}
            })
        }
        "tab_width" => {
            not_bool(value, name, "an int from 1 to 32")?;
            let width: u32 = value
                .extract::<u32>()
                .ok()
                .filter(|w| (1..=engine_core::MAX_TAB_WIDTH).contains(w))
                .ok_or_else(|| invalid(name, "an int from 1 to 32"))?;
            change(move |node| match &mut node.kind {
                NodeKind::Text(state) => {
                    state.options.tab_width = width;
                    if let Some(tabs) = &mut state.options.font_settings.tabs {
                        tabs.width = width;
                    }
                }
                NodeKind::TextField(state) => {
                    state.tab_width = width;
                    if let Some(tabs) = &mut state.font_settings.tabs {
                        tabs.width = width;
                    }
                    state.follow_stamp = 0;
                }
                _ => {}
            })
        }
        "tab_stops" => {
            let stops = parse_tab_stops(value, name)?;
            change(move |node| {
                let rule = |width| {
                    (!stops.is_empty()).then(|| engine_core::TabStops {
                        stops: stops.clone(),
                        width,
                    })
                };
                match &mut node.kind {
                    NodeKind::Text(state) => {
                        state.options.font_settings.tabs = rule(state.options.tab_width);
                    }
                    NodeKind::TextField(state) => {
                        state.font_settings.tabs = rule(state.tab_width);
                        state.follow_stamp = 0;
                    }
                    _ => {}
                }
            })
        }
        "max_lines" => {
            let lines = if value.is_none() {
                None
            } else {
                not_bool(value, name, "a positive int or None")?;
                Some(
                    value
                        .extract::<usize>()
                        .ok()
                        .filter(|n| *n > 0)
                        .ok_or_else(|| invalid(name, "a positive int or None"))?,
                )
            };
            change(move |node| {
                if let NodeKind::Text(state) = &mut node.kind {
                    state.options.max_lines = lines;
                }
            })
        }
        // #288: overwrite mode; the Insert key toggles it and fires `overwrite_change`.
        "history" => {
            let on = boolean(value, name)?;
            change(move |node| {
                if let NodeKind::TextField(state) = &mut node.kind {
                    state.set_history(on);
                }
            })
        }
        "overwrite" => {
            let on = boolean(value, name)?;
            change(move |node| {
                if let NodeKind::TextField(state) = &mut node.kind {
                    state.overwrite = on;
                }
            })
        }
        // T-018: Tab leaves a multi-line input instead of typing a tab.
        "tab_navigates" => {
            let on = boolean(value, name)?;
            change(move |node| {
                if let NodeKind::TextField(state) = &mut node.kind {
                    state.tab_navigates = on;
                }
            })
        }
        "multiline" | "show_whitespace" => {
            let on = boolean(value, name)?;
            let multiline = name == "multiline";
            change(move |node| {
                if let NodeKind::TextField(state) = &mut node.kind {
                    if multiline {
                        state.multiline = on;
                    } else {
                        state.show_whitespace = on;
                    }
                }
            })
        }
        "selection" => {
            let mut selection = if let NodeKind::Terminal(state) = kind {
                parse_terminal_selection(value, name, state.cols, state.rows)?
            } else if matches!(kind, NodeKind::Text(_)) {
                // 0.5.4 (#112): a static text's selection, or `None` for none.
                let selection = if value.is_none() {
                    None
                } else {
                    let text = match props.get_item("text")? {
                        Some(text) => string(&text, "text")?,
                        None => match kind {
                            NodeKind::Text(state) => state.content.clone(),
                            _ => String::new(),
                        },
                    };
                    let (start, end): (usize, usize) = value.extract().map_err(|_| {
                        invalid(name, "a (start, end) tuple of byte offsets, or None")
                    })?;
                    let range = byte_range(&text, start, end, name)?;
                    Some((range.start, range.end))
                };
                change(move |node| {
                    if let NodeKind::Text(state) = &mut node.kind {
                        state.options.selection = selection;
                    }
                })?
            } else {
                // Checked against the text this same call sets, if any.
                let text = match props.get_item("text")? {
                    Some(text) => string(&text, "text")?,
                    None => match kind {
                        NodeKind::TextField(state) => state.content.clone(),
                        _ => String::new(),
                    },
                };
                let expected = "a (start, end) tuple of byte offsets";
                let (start, end): (usize, usize) =
                    value.extract().map_err(|_| invalid(name, expected))?;
                let range = byte_range(&text, start, end, name)?;
                change(move |node| {
                    if let NodeKind::TextField(state) = &mut node.kind {
                        state.cursor = range.end;
                        state.selection_anchor = (range.start != range.end).then_some(range.start);
                    }
                })?
            };
            selection.late = true;
            Ok(selection)
        }
        // 0.5.6 (#162): the ends of a text input's selection on their own, in
        // order, as byte offsets -- `selection_start <= selection_end`. Setting one
        // keeps the other where it is (moved along, if it would cross).
        "selection_start" | "selection_end" => {
            let start_side = name == "selection_start";
            let other = if start_side {
                "selection_end"
            } else {
                "selection_start"
            };
            // Given together they are one selection, set by the start.
            if !start_side && props.get_item(other)?.is_some() {
                return change(|_| {});
            }
            let text = match props.get_item("text")? {
                Some(text) => string(&text, "text")?,
                None => match kind {
                    NodeKind::TextField(state) => state.content.clone(),
                    _ => String::new(),
                },
            };
            let number = |v: &Bound<'_, PyAny>, n: &str| -> PyResult<usize> {
                if v.is_instance_of::<pyo3::types::PyBool>() {
                    return Err(invalid(n, "a byte offset (a non-negative int)"));
                }
                v.extract()
                    .map_err(|_| invalid(n, "a byte offset (a non-negative int)"))
            };
            let given = number(value, name)?;
            let (current_start, current_end) = match kind {
                NodeKind::TextField(s) => {
                    let a = s.selection_anchor.unwrap_or(s.cursor);
                    (a.min(s.cursor), a.max(s.cursor))
                }
                _ => (0, 0),
            };
            let (start, end) = if start_side {
                let end = match props.get_item(other)? {
                    Some(v) => number(&v, other)?,
                    None => current_end.max(given),
                };
                (given, end)
            } else {
                (current_start.min(given), given)
            };
            let range = byte_range(&text, start, end, name)?;
            let mut selection = change(move |node| {
                if let NodeKind::TextField(state) = &mut node.kind {
                    state.cursor = range.end;
                    state.selection_anchor = (range.start != range.end).then_some(range.start);
                }
            })?;
            selection.late = true;
            Ok(selection)
        }
        "selectable" => {
            let on = boolean(value, name)?;
            change(move |node| {
                if let NodeKind::Text(state) = &mut node.kind {
                    state.options.selectable = on;
                    if !on {
                        state.options.selection = None;
                    }
                }
            })
        }
        "spans" => {
            let expected = "a list of (start, end, style) tuples, each style a dict with any of \
                            color, weight, italic, underline, underline_style, underline_color, \
                            strikethrough, font_size, font_family, link, font_features, \
                            font_variations";
            let items: Vec<Bound<'_, PyAny>> =
                value.extract().map_err(|_| invalid(name, expected))?;
            let mut spans = Vec::with_capacity(items.len());
            for item in &items {
                let (start, end, style): (usize, usize, Bound<'_, pyo3::types::PyDict>) =
                    item.extract().map_err(|_| invalid(name, expected))?;
                if start > end {
                    return Err(invalid(name, expected));
                }
                let mut span = engine_core::TextSpan {
                    start,
                    end,
                    ..Default::default()
                };
                let (mut underline, mut styled) = (None, false);
                for (key, v) in style.iter() {
                    let key: String = key.extract().map_err(|_| invalid(name, expected))?;
                    match key.as_str() {
                        "color" => span.color = Some(parse_color(&v, name)?),
                        "weight" => {
                            not_bool(&v, name, "a weight from 100 to 950")?;
                            span.weight = Some(
                                v.extract::<f32>()
                                    .ok()
                                    .filter(|w| (1.0..=1000.0).contains(w))
                                    .ok_or_else(|| invalid(name, "a weight from 1 to 1000"))?,
                            );
                        }
                        "italic" => span.italic = Some(boolean(&v, name)?),
                        "underline" => underline = Some(boolean(&v, name)?),
                        "underline_style" => {
                            span.underline_style = parse_underline_style(&v, name)?;
                            styled = true;
                        }
                        "underline_color" => span.underline_color = Some(parse_color(&v, name)?),
                        "strikethrough" => span.strikethrough = boolean(&v, name)?,
                        "font_size" => {
                            not_bool(&v, name, "a font size above 0")?;
                            span.font_size = Some(
                                v.extract::<f32>()
                                    .ok()
                                    .filter(|s| s.is_finite() && *s > 0.0)
                                    .ok_or_else(|| invalid(name, "a font size above 0"))?,
                            );
                        }
                        "font_family" => {
                            span.font_family = Some(
                                v.extract::<String>()
                                    .map_err(|_| invalid(name, "a font family name (a str)"))?,
                            );
                        }
                        "font_features" => {
                            span.font_settings
                                .set_features(parse_font_features(&v, name)?);
                        }
                        "font_variations" => {
                            span.font_settings
                                .set_variations(parse_font_variations(&v, name)?);
                        }
                        "link" => {
                            span.link = Some(
                                v.extract::<String>()
                                    .map_err(|_| invalid(name, "a link target (a str)"))?,
                            );
                        }
                        other => {
                            return Err(invalid(
                                name,
                                &format!(
                                    "spans styled with color, weight, italic, underline, \
                                     underline_style, underline_color, strikethrough, \
                                     font_size, font_family, link, font_features or \
                                     font_variations, not {other:?}"
                                ),
                            ));
                        }
                    }
                }
                // `underline_style` alone turns the underline on; `underline=False` wins.
                span.underline = underline.unwrap_or(styled);
                spans.push(span);
            }
            change(move |node| {
                if let NodeKind::Text(state) = &mut node.kind {
                    state.options.spans = spans;
                }
            })
        }
        "syntax_spans" => {
            let expected = "a list of (start, end, color) tuples";
            let items: Vec<Bound<'_, PyAny>> =
                value.extract().map_err(|_| invalid(name, expected))?;
            let mut spans: Vec<(Range<usize>, Color)> = Vec::with_capacity(items.len());
            for item in &items {
                let (start, end, color): (usize, usize, Bound<'_, PyAny>) =
                    item.extract().map_err(|_| invalid(name, expected))?;
                if start > end {
                    return Err(invalid(name, expected));
                }
                spans.push((start..end, parse_color(&color, name)?));
            }
            change(move |node| {
                if let NodeKind::TextField(state) = &mut node.kind {
                    state.syntax_spans = spans;
                }
            })
        }
        "folded_ranges" => {
            let expected = "a list of (start, end) tuples";
            let ranges: Vec<(usize, usize)> =
                value.extract().map_err(|_| invalid(name, expected))?;
            if ranges.iter().any(|(start, end)| start > end) {
                return Err(invalid(name, expected));
            }
            change(move |node| {
                if let NodeKind::TextField(state) = &mut node.kind {
                    state.folded_ranges = ranges.into_iter().map(|(s, e)| s..e).collect();
                }
            })
        }
        "style_spans" => {
            let expected = "a list of (start, end, style) tuples, each style a dict with any of \
                            color, weight (100 to 900), italic, underline, underline_style, \
                            underline_color, strikethrough, font_size (above 0), font_family, link, \
                            font_features, font_variations";
            let items: Vec<Bound<'_, PyAny>> =
                value.extract().map_err(|_| invalid(name, expected))?;
            let mut spans = Vec::with_capacity(items.len());
            for item in &items {
                let (start, end, style): (usize, usize, Bound<'_, PyDict>) =
                    item.extract().map_err(|_| invalid(name, expected))?;
                if start > end {
                    return Err(invalid(name, expected));
                }
                let mut span = engine_core::FieldSpan {
                    range: start..end,
                    ..Default::default()
                };
                let (mut underline, mut styled) = (None, false);
                for (key, v) in style.iter() {
                    let key: String = key.extract().map_err(|_| invalid(name, expected))?;
                    match key.as_str() {
                        "color" => span.color = Some(parse_color(&v, name)?),
                        "weight" => {
                            not_bool(&v, name, "a weight from 100 to 900")?;
                            span.weight = Some(
                                v.extract::<f32>()
                                    .ok()
                                    .filter(|w| (100.0..=900.0).contains(w))
                                    .ok_or_else(|| invalid(name, "a weight from 100 to 900"))?,
                            );
                        }
                        "italic" => span.italic = Some(boolean(&v, name)?),
                        "underline" => underline = Some(boolean(&v, name)?),
                        "underline_style" => {
                            span.underline_style = parse_underline_style(&v, name)?;
                            styled = true;
                        }
                        "underline_color" => span.underline_color = Some(parse_color(&v, name)?),
                        "strikethrough" => span.strikethrough = boolean(&v, name)?,
                        "font_size" => {
                            not_bool(&v, name, "a font size above 0")?;
                            span.font_size = Some(
                                v.extract::<f32>()
                                    .ok()
                                    .filter(|s| s.is_finite() && *s > 0.0)
                                    .ok_or_else(|| invalid(name, "a font size above 0"))?,
                            );
                        }
                        "font_family" => {
                            span.font_family = Some(
                                v.extract::<String>()
                                    .map_err(|_| invalid(name, "a font family name (a str)"))?,
                            );
                        }
                        "link" => {
                            span.link = Some(
                                v.extract::<String>()
                                    .map_err(|_| invalid(name, "a link target (a str)"))?,
                            );
                        }
                        "font_features" => {
                            span.font_settings
                                .set_features(parse_font_features(&v, name)?);
                        }
                        "font_variations" => {
                            span.font_settings
                                .set_variations(parse_font_variations(&v, name)?);
                        }
                        other => {
                            return Err(invalid(
                                name,
                                &format!(
                                    "spans styled with color, weight, italic, underline, \
                                     underline_style, underline_color, strikethrough, \
                                     font_size, font_family, link, font_features or \
                                     font_variations, not {other:?}"
                                ),
                            ));
                        }
                    }
                }
                span.underline = underline.unwrap_or(styled);
                spans.push(span);
            }
            change(move |node| {
                if let NodeKind::TextField(state) = &mut node.kind {
                    state.edit_hooks(|hooks| hooks.style_spans = spans);
                }
            })
        }
        "inline_nodes" => {
            // The offsets are those of the text this call leaves: `text` if it is given.
            let given: Option<String> = match props.get_item("text")? {
                Some(text) => Some(string(&text, "text")?),
                None => None,
            };
            let content: &str = match (&given, kind) {
                (Some(text), _) => text,
                (None, NodeKind::TextField(state)) => &state.content,
                _ => "",
            };
            let inline = parse_inline_nodes(value, content)?;
            change(move |node| {
                if let NodeKind::TextField(state) = &mut node.kind {
                    state.edit_hooks(|hooks| hooks.inline_nodes = inline);
                }
            })
        }
        "current_line_fill" | "fold_marker_color" => {
            let color = if value.is_none() {
                None
            } else {
                Some(parse_color(value, name)?)
            };
            let fill = name == "current_line_fill";
            change(move |node| {
                if let NodeKind::TextField(state) = &mut node.kind {
                    state.edit_hooks(|hooks| {
                        if fill {
                            hooks.current_line_fill = color;
                        } else {
                            hooks.fold_marker_color = color;
                        }
                    });
                }
            })
        }
        "line_fills" => {
            let expected = "a list of (line, color) tuples, each line a non-negative int";
            let items: Vec<Bound<'_, PyAny>> =
                value.extract().map_err(|_| invalid(name, expected))?;
            let mut fills = Vec::with_capacity(items.len());
            for item in &items {
                let (line, color): (Bound<'_, PyAny>, Bound<'_, PyAny>) =
                    item.extract().map_err(|_| invalid(name, expected))?;
                not_bool(&line, name, expected)?;
                let line: usize = line.extract().map_err(|_| invalid(name, expected))?;
                fills.push((line, parse_color(&color, name)?));
            }
            change(move |node| {
                if let NodeKind::TextField(state) = &mut node.kind {
                    state.edit_hooks(|hooks| hooks.line_fills = fills);
                }
            })
        }
        "fold_marker" => {
            let marker = if value.is_none() {
                None
            } else {
                let text = string(value, name)
                    .map_err(|_| invalid(name, "a non-empty one-line str, or None"))?;
                if text.is_empty() || text.contains(['\n', '\r']) {
                    return Err(invalid(name, "a non-empty one-line str, or None"));
                }
                Some(text)
            };
            change(move |node| {
                if let NodeKind::TextField(state) = &mut node.kind {
                    state.edit_hooks(|hooks| hooks.fold_marker = marker);
                }
            })
        }
        "rgba" => {
            let together = "given with `pixel_width` and `pixel_height`";
            let rgba: Vec<u8> = value
                .extract()
                .map_err(|_| invalid(name, "bytes of RGBA8 pixels"))?;
            let dimension = |key: &str| -> PyResult<u32> {
                let dim = props
                    .get_item(key)?
                    .ok_or_else(|| invalid(name, together))?;
                not_bool(&dim, key, "a positive int")?;
                dim.extract::<u32>()
                    .ok()
                    .filter(|d| *d > 0)
                    .ok_or_else(|| invalid(key, "a positive int"))
            };
            let (width, height) = (dimension("pixel_width")?, dimension("pixel_height")?);
            validate_rgba_frame_len("node property `rgba`", rgba.len(), width, height)?;
            change(move |node| {
                if let NodeKind::Image(state) = &mut node.kind {
                    state.image = peniko::ImageData {
                        data: peniko::Blob::from(rgba),
                        format: peniko::ImageFormat::Rgba8,
                        alpha_type: peniko::ImageAlphaType::Alpha,
                        width,
                        height,
                    };
                }
            })
        }
        "pixel_width" | "pixel_height" => {
            // Applied with `rgba`, which it must come with.
            if props.get_item("rgba")?.is_none() {
                return Err(invalid(
                    name,
                    "given with `rgba` -- the three are set together",
                ));
            }
            change(|_| {})
        }
        "fit" => {
            let fit = keyword(&FIT, value, name)?;
            change(move |node| {
                if let NodeKind::Image(state) = &mut node.kind {
                    state.content_fit = fit;
                }
            })
        }
        "image_sampling" => {
            let sampling = if value.is_none() {
                engine_core::ImageSampling::Linear
            } else {
                keyword(&IMAGE_SAMPLING, value, name)
                    .map_err(|_| invalid(name, "\"linear\", \"nearest\" or \"cubic\", or None"))?
            };
            change(move |node| {
                if let NodeKind::Image(state) = &mut node.kind {
                    state.sampling = sampling;
                }
            })
        }
        "stroke_cap" => {
            let cap = if value.is_none() {
                peniko::kurbo::Cap::Round
            } else {
                keyword(&STROKE_CAP, value, name)
                    .map_err(|_| invalid(name, "\"butt\", \"round\" or \"square\", or None"))?
            };
            change(move |node| {
                if let NodeKind::Path(state) = &mut node.kind {
                    state.stroke_style.cap = cap;
                }
            })
        }
        "stroke_join" => {
            let join = if value.is_none() {
                peniko::kurbo::Join::Round
            } else {
                keyword(&STROKE_JOIN, value, name)
                    .map_err(|_| invalid(name, "\"miter\", \"round\" or \"bevel\", or None"))?
            };
            change(move |node| {
                if let NodeKind::Path(state) = &mut node.kind {
                    state.stroke_style.join = join;
                }
            })
        }
        "stroke_miter_limit" => {
            let expected = "a number of at least 1, or None";
            let limit = if value.is_none() {
                4.0
            } else {
                not_bool(value, name, expected)?;
                value
                    .extract::<f64>()
                    .ok()
                    .filter(|v| v.is_finite() && *v >= 1.0)
                    .ok_or_else(|| invalid(name, expected))?
            };
            change(move |node| {
                if let NodeKind::Path(state) = &mut node.kind {
                    state.stroke_style.miter_limit = limit;
                }
            })
        }
        "stroke_dash_offset" => {
            let expected = "a number, or None";
            let offset = if value.is_none() {
                0.0
            } else {
                not_bool(value, name, expected)?;
                value
                    .extract::<f64>()
                    .ok()
                    .filter(|v| v.is_finite())
                    .ok_or_else(|| invalid(name, expected))?
            };
            change(move |node| {
                if let NodeKind::Path(state) = &mut node.kind {
                    state.stroke_style.dash_offset = offset;
                }
            })
        }
        "stroke_dash" => {
            let expected = "a list of non-negative lengths with at least one above zero (on, off, \
                            on, off, ...), or None or [] for a solid line";
            let dash: Vec<f64> = if value.is_none() {
                Vec::new()
            } else {
                let items: Vec<Bound<'_, PyAny>> =
                    value.extract().map_err(|_| invalid(name, expected))?;
                let mut lengths = Vec::with_capacity(items.len());
                for item in &items {
                    not_bool(item, name, expected)?;
                    lengths.push(
                        item.extract::<f64>()
                            .ok()
                            .filter(|v| v.is_finite() && *v >= 0.0)
                            .ok_or_else(|| invalid(name, expected))?,
                    );
                }
                if !lengths.is_empty() && lengths.iter().all(|v| *v == 0.0) {
                    return Err(invalid(name, expected));
                }
                lengths
            };
            change(move |node| {
                if let NodeKind::Path(state) = &mut node.kind {
                    state.stroke_style.dash = dash;
                }
            })
        }
        "orientation" => {
            let orientation = keyword(&ORIENTATION, value, name)?;
            change(move |node| {
                if let NodeKind::ScrollView(state) = &mut node.kind {
                    state.set_orientation(orientation);
                }
            })
        }
        // 0.6.11: a `both` view's horizontal offset (0 and never moving on a one-axis view).
        "scroll_offset_x" => {
            not_bool(value, name, "a non-negative number")?;
            let offset: f64 = value
                .extract()
                .ok()
                .filter(|v: &f64| *v >= 0.0 && v.is_finite())
                .ok_or_else(|| invalid(name, "a non-negative number"))?;
            change(move |node| {
                if let NodeKind::ScrollView(state) = &mut node.kind {
                    state.scroll_x.set_now(offset);
                }
            })
        }
        "scroll_offset" => {
            not_bool(value, name, "a non-negative number")?;
            let offset: f64 = value
                .extract()
                .ok()
                .filter(|v: &f64| *v >= 0.0 && v.is_finite())
                .ok_or_else(|| invalid(name, "a non-negative number"))?;
            change(move |node| match &mut node.kind {
                NodeKind::ScrollView(state) => state.scroll.set_now(offset),
                // 0.5.6 (#166): a virtual list's offset is settable too.
                NodeKind::VirtualList(state) => state.scroll_offset.set_now(offset),
                _ => {}
            })
        }
        // 0.5.6 (#166): where a scroll view settles an item when the user stops.
        "scroll_snap" => {
            let snap = if value.is_none() {
                None
            } else {
                let text: String = value
                    .extract()
                    .map_err(|_| invalid(name, "\"none\", \"start\", \"center\", or \"end\""))?;
                if text == "none" {
                    None
                } else {
                    Some(
                        engine_core::SnapAlign::ALL
                            .iter()
                            .find(|(n, _)| *n == text)
                            .map(|(_, a)| *a)
                            .ok_or_else(|| {
                                invalid(name, "\"none\", \"start\", \"center\", or \"end\"")
                            })?,
                    )
                }
            };
            change(move |node| {
                if let NodeKind::ScrollView(state) = &mut node.kind {
                    state.snap = snap;
                }
            })
        }
        "item_count" => {
            not_bool(value, name, "a non-negative int")?;
            let count: usize = value
                .extract()
                .map_err(|_| invalid(name, "a non-negative int"))?;
            let mut rows = change(move |node| {
                if let NodeKind::VirtualList(state) = &mut node.kind {
                    state.item_count = count;
                    state.resolved_offsets.clear();
                    state.scroll_offset.set_now(0.0);
                    // Rows that are gone are no longer chosen.
                    state
                        .selection
                        .clip(count, engine_core::SelectionSource::Api);
                }
            })?;
            rows.resets_rows = true;
            Ok(rows)
        }
        "item_extent" => {
            let extent = positive(value, name)?;
            let mut rows = change(move |node| {
                if let NodeKind::VirtualList(state) = &mut node.kind {
                    state.item_extent = engine_core::ItemExtent::Fixed(f64::from(extent));
                    state.resolved_offsets.clear();
                }
            })?;
            rows.resets_rows = true;
            Ok(rows)
        }
        _ => {
            // "cols" | "rows"
            not_bool(value, name, "an int from 1 to 1000")?;
            let count: u16 = value
                .extract()
                .ok()
                .filter(|v| (1..=1000).contains(v))
                .ok_or_else(|| invalid(name, "an int from 1 to 1000"))?;
            let cols = name == "cols";
            let mut resize = change(move |node| {
                if let NodeKind::Terminal(state) = &mut node.kind {
                    let (c, r) = if cols {
                        (count, state.rows)
                    } else {
                        (state.cols, count)
                    };
                    state.resize_grid(c, r);
                }
            })?;
            resize.resizes_terminal = true;
            Ok(resize)
        }
    }
}

fn parse_terminal_selection(
    value: &Bound<'_, PyAny>,
    name: &str,
    cols: u16,
    rows: u16,
) -> PyResult<KindChange> {
    let expected = "None or a (start_row, start_col, end_row, end_col) tuple inside the grid";
    let selection = if value.is_none() {
        None
    } else {
        let (sr, sc, er, ec): (u16, u16, u16, u16) =
            value.extract().map_err(|_| invalid(name, expected))?;
        if sr >= rows || er >= rows || sc >= cols || ec >= cols {
            return Err(invalid(name, expected));
        }
        Some(((sr, sc), (er, ec)))
    };
    change(move |node| {
        if let NodeKind::Terminal(state) = &mut node.kind {
            state.selection_start = selection.map(|(start, _)| start);
            state.selection_end = selection.map(|(_, end)| end);
        }
    })
}

fn to_py<'py, T: IntoPyObject<'py>>(value: T, py: Python<'py>) -> PyResult<Py<PyAny>> {
    pyo3::IntoPyObjectExt::into_py_any(value, py)
}

/// Reads kind property `name`, or `None` if it isn't one (or is animatable,
/// read elsewhere). Raises when it doesn't apply to this node's kind.
pub(crate) fn read_kind_prop(
    name: &str,
    node: &engine_core::Node,
    py: Python<'_>,
) -> Option<PyResult<Py<PyAny>>> {
    if let Some(read) = crate::scrollbar_props::read(name, node, py) {
        return Some(read);
    }
    if let Some(read) = crate::list_selection::read(name, node, py) {
        return Some(read);
    }
    if let Some(read) = crate::reorder::read(name, node, py) {
        return Some(read);
    }
    if !KIND_PROPS.contains(&name) || name == "scroll_offset" || name == "scroll_offset_x" {
        return None;
    }
    // M100: a terminal's text is its visible grid -- read-only, one line
    // per row, each row's trailing blanks trimmed (was `get_text()`).
    if let ("text", NodeKind::Terminal(state)) = (name, &node.kind) {
        let lines: Vec<String> = (0..state.rows)
            .map(|row| {
                let line: String = (0..state.cols).map(|col| state.cell(row, col).ch).collect();
                line.trim_end().to_string()
            })
            .collect();
        return Some(to_py(lines.join("\n"), py));
    }
    let (kinds, test) = applies(name);
    if !test(&node.kind) {
        return Some(Err(PyValueError::new_err(format!(
            "node property `{name}` applies only to {kinds} node"
        ))));
    }
    Some(read_known(name, &node.kind, py))
}

fn read_known(name: &str, kind: &NodeKind, py: Python<'_>) -> PyResult<Py<PyAny>> {
    match (name, kind) {
        ("text", NodeKind::Text(s)) => to_py(&s.content, py),
        ("text", NodeKind::TextField(s)) => to_py(&*s.content, py),
        ("bullet" | "submit_sink" | "length", NodeKind::TextField(s)) => {
            crate::secret_props::read_secret(name, s, py)
        }
        ("font_family", NodeKind::Text(s)) => to_py(&s.font_family, py),
        ("font_family", NodeKind::TextField(s)) => to_py(&s.font_family, py),
        ("font_weight", NodeKind::Text(s)) => to_py(f64::from(s.font_weight), py),
        ("font_weight", NodeKind::TextField(s)) => to_py(f64::from(s.font_weight), py),
        ("font_size", NodeKind::Text(s)) => to_py(f64::from(s.font_size), py),
        ("font_size", NodeKind::TextField(s)) => to_py(f64::from(s.font_size), py),
        ("font_size", NodeKind::Terminal(s)) => to_py(f64::from(s.font_size), py),
        ("line_height", NodeKind::Text(s)) => to_py(s.line_height.map(f64::from), py),
        ("line_height", NodeKind::TextField(s)) => to_py(s.line_height.map(f64::from), py),
        ("line_height", NodeKind::Terminal(s)) => to_py(s.line_height.map(f64::from), py),
        ("font_family", NodeKind::Terminal(s)) => to_py(&s.font_family, py),
        ("caret_unfocused", NodeKind::Terminal(s)) => to_py(
            name_of(&engine_core::UnfocusedCursor::ALL, &s.caret_unfocused),
            py,
        ),
        ("bold_weight", NodeKind::Terminal(s)) => to_py(f64::from(s.bold_weight), py),
        ("dim_opacity", NodeKind::Terminal(s)) => to_py(f64::from(s.dim_opacity), py),
        ("underline_offset", NodeKind::Terminal(s)) => to_py(s.underline_offset.map(f64::from), py),
        ("underline_thickness", NodeKind::Terminal(s)) => {
            to_py(s.underline_thickness.map(f64::from), py)
        }
        ("vertical_align", NodeKind::Text(s)) => to_py(s.options.vertical_align.name(), py),
        ("vertical_align", NodeKind::TextField(s)) => to_py(s.vertical_align.map(|a| a.name()), py),
        ("letter_spacing", NodeKind::TextField(s)) => to_py(f64::from(s.letter_spacing), py),
        ("tab_width", NodeKind::Text(s)) => to_py(s.options.tab_width, py),
        ("tab_width", NodeKind::TextField(s)) => to_py(s.tab_width, py),
        ("tab_stops", NodeKind::Text(s)) => to_py(tab_stops(&s.options.font_settings), py),
        ("tab_stops", NodeKind::TextField(s)) => to_py(tab_stops(&s.font_settings), py),
        ("text_align", NodeKind::Text(s)) => to_py(name_of(&TEXT_ALIGN, &s.align), py),
        ("font_style", NodeKind::Text(s)) => to_py(name_of(&FONT_STYLE, &s.options.italic), py),
        ("letter_spacing", NodeKind::Text(s)) => to_py(f64::from(s.options.letter_spacing), py),
        ("font_features", NodeKind::Text(s)) => features_to_py(&s.options.font_settings, py),
        ("font_features", NodeKind::TextField(s)) => features_to_py(&s.font_settings, py),
        ("font_variations", NodeKind::Text(s)) => variations_to_py(&s.options.font_settings, py),
        ("font_variations", NodeKind::TextField(s)) => variations_to_py(&s.font_settings, py),
        ("wrap", NodeKind::Text(s)) => to_py(name_of(&WRAP, &s.options.wrap), py),
        ("wrap", NodeKind::TextField(s)) => to_py(s.wrap.map(|w| name_of(&WRAP, &w)), py),
        ("overflow", NodeKind::TextField(s)) => to_py(s.overflow.map(|o| o.name()), py),
        ("max_lines", NodeKind::Text(s)) => to_py(s.options.max_lines, py),
        ("selectable", NodeKind::Text(s)) => to_py(s.options.selectable, py),
        ("selection", NodeKind::Text(s)) => to_py(s.options.selection, py),
        ("spans", NodeKind::Text(s)) => {
            let mut out = Vec::with_capacity(s.options.spans.len());
            for span in &s.options.spans {
                let style = pyo3::types::PyDict::new(py);
                if let Some(color) = span.color {
                    style.set_item("color", color_to_py(color, py)?)?;
                }
                if let Some(weight) = span.weight {
                    style.set_item("weight", f64::from(weight))?;
                }
                if let Some(italic) = span.italic {
                    style.set_item("italic", italic)?;
                }
                if span.underline {
                    style.set_item("underline", true)?;
                }
                if span.underline_style != engine_core::UnderlineStyle::Solid {
                    style.set_item("underline_style", span.underline_style.name())?;
                }
                if let Some(color) = span.underline_color {
                    style.set_item("underline_color", color_to_py(color, py)?)?;
                }
                if span.strikethrough {
                    style.set_item("strikethrough", true)?;
                }
                if let Some(size) = span.font_size {
                    style.set_item("font_size", f64::from(size))?;
                }
                if let Some(family) = &span.font_family {
                    style.set_item("font_family", family)?;
                }
                put_font_settings(&style, &span.font_settings)?;
                if let Some(link) = &span.link {
                    style.set_item("link", link)?;
                }
                out.push((span.start, span.end, style));
            }
            to_py(out, py)
        }
        ("overflow", NodeKind::Text(s)) => to_py(name_of(&OVERFLOW, &s.options.ellipsis), py),
        ("multiline", NodeKind::TextField(s)) => to_py(s.multiline, py),
        ("overwrite", NodeKind::TextField(s)) => to_py(s.overwrite, py),
        ("tab_navigates", NodeKind::TextField(s)) => to_py(s.tab_navigates, py),
        ("show_whitespace", NodeKind::TextField(s)) => to_py(s.show_whitespace, py),
        ("selection", NodeKind::TextField(s)) => {
            to_py((s.selection_anchor.unwrap_or(s.cursor), s.cursor), py)
        }
        ("selection_start", NodeKind::TextField(s)) => {
            to_py(s.selection_anchor.unwrap_or(s.cursor).min(s.cursor), py)
        }
        ("selection_end", NodeKind::TextField(s)) => {
            to_py(s.selection_anchor.unwrap_or(s.cursor).max(s.cursor), py)
        }
        ("selection", NodeKind::Terminal(s)) => match (s.selection_start, s.selection_end) {
            (Some((sr, sc)), Some((er, ec))) => to_py((sr, sc, er, ec), py),
            _ => Ok(py.None()),
        },
        ("syntax_spans", NodeKind::TextField(s)) => {
            let mut out = Vec::with_capacity(s.syntax_spans.len());
            for (range, color) in &s.syntax_spans {
                out.push((range.start, range.end, color_to_py(*color, py)?));
            }
            to_py(out, py)
        }
        ("folded_ranges", NodeKind::TextField(s)) => {
            let ranges: Vec<(usize, usize)> =
                s.folded_ranges.iter().map(|r| (r.start, r.end)).collect();
            to_py(ranges, py)
        }
        ("style_spans", NodeKind::TextField(s)) => {
            let mut out = Vec::with_capacity(s.style_spans().len());
            for span in s.style_spans() {
                let style = PyDict::new(py);
                if let Some(color) = span.color {
                    style.set_item("color", color_to_py(color, py)?)?;
                }
                if let Some(weight) = span.weight {
                    style.set_item("weight", f64::from(weight))?;
                }
                if let Some(italic) = span.italic {
                    style.set_item("italic", italic)?;
                }
                if span.underline {
                    style.set_item("underline", true)?;
                }
                if span.underline_style != engine_core::UnderlineStyle::Solid {
                    style.set_item("underline_style", span.underline_style.name())?;
                }
                if let Some(color) = span.underline_color {
                    style.set_item("underline_color", color_to_py(color, py)?)?;
                }
                if span.strikethrough {
                    style.set_item("strikethrough", true)?;
                }
                if let Some(size) = span.font_size {
                    style.set_item("font_size", f64::from(size))?;
                }
                if let Some(family) = &span.font_family {
                    style.set_item("font_family", family)?;
                }
                if let Some(link) = &span.link {
                    style.set_item("link", link)?;
                }
                put_font_settings(&style, &span.font_settings)?;
                out.push((span.range.start, span.range.end, style));
            }
            to_py(out, py)
        }
        ("inline_nodes", NodeKind::TextField(s)) => {
            let mut out = Vec::with_capacity(s.inline_nodes().len());
            for inline in s.inline_nodes() {
                let image = (
                    pyo3::types::PyBytes::new(py, inline.image.data.data()),
                    inline.image.width,
                    inline.image.height,
                );
                out.push((
                    inline.offset,
                    image,
                    f64::from(inline.width),
                    f64::from(inline.height),
                    inline.alt.as_str(),
                ));
            }
            to_py(out, py)
        }
        ("history", NodeKind::TextField(s)) => to_py(s.history.is_some(), py),
        ("current_line_fill", NodeKind::TextField(s)) => match s.current_line_fill() {
            Some(color) => color_to_py(color, py),
            None => Ok(py.None()),
        },
        ("fold_marker_color", NodeKind::TextField(s)) => match s.fold_marker_color() {
            Some(color) => color_to_py(color, py),
            None => Ok(py.None()),
        },
        ("line_fills", NodeKind::TextField(s)) => {
            let mut out = Vec::with_capacity(s.line_fills().len());
            for (line, color) in s.line_fills() {
                out.push((*line, color_to_py(*color, py)?));
            }
            to_py(out, py)
        }
        ("fold_marker", NodeKind::TextField(s)) => to_py(s.fold_marker(), py),
        ("svg_size", NodeKind::Svg(s)) => to_py((s.document.width, s.document.height), py),
        ("svg_time", NodeKind::Svg(s)) => to_py(*s.time.target(), py),
        ("svg_duration", NodeKind::Svg(s)) => to_py(s.duration(), py),
        ("svg", NodeKind::Svg(s)) if s.source_is_text => {
            to_py(String::from_utf8_lossy(&s.source).into_owned(), py)
        }
        ("svg", NodeKind::Svg(s)) => to_py(pyo3::types::PyBytes::new(py, &s.source), py),
        ("svg_images", NodeKind::Svg(s)) => {
            let out = PyDict::new(py);
            for (href, bitmap) in s.images.0.iter() {
                let image = &bitmap.image;
                out.set_item(
                    href,
                    (
                        pyo3::types::PyBytes::new(py, image.data.data()),
                        image.width,
                        image.height,
                    ),
                )?;
            }
            to_py(out, py)
        }
        ("svg_color", NodeKind::Svg(s)) => match s.color {
            Some(c) => color_to_py(c, py),
            None => Ok(py.None()),
        },
        ("rgba", NodeKind::Image(s)) => {
            to_py(pyo3::types::PyBytes::new(py, s.image.data.data()), py)
        }
        ("pixel_width", NodeKind::Image(s)) => to_py(s.image.width, py),
        ("pixel_height", NodeKind::Image(s)) => to_py(s.image.height, py),
        ("fit", NodeKind::Image(s)) => to_py(name_of(&FIT, &s.content_fit), py),
        ("image_sampling", NodeKind::Image(s)) => to_py(name_of(&IMAGE_SAMPLING, &s.sampling), py),
        ("stroke_cap", NodeKind::Path(s)) => to_py(name_of(&STROKE_CAP, &s.stroke_style.cap), py),
        ("stroke_join", NodeKind::Path(s)) => {
            to_py(name_of(&STROKE_JOIN, &s.stroke_style.join), py)
        }
        ("stroke_miter_limit", NodeKind::Path(s)) => to_py(s.stroke_style.miter_limit, py),
        ("stroke_dash_offset", NodeKind::Path(s)) => to_py(s.stroke_style.dash_offset, py),
        ("stroke_dash", NodeKind::Path(s)) => {
            if s.stroke_style.dash.is_empty() {
                Ok(py.None())
            } else {
                to_py(s.stroke_style.dash.clone(), py)
            }
        }
        ("scroll_snap", NodeKind::ScrollView(s)) => to_py(
            s.snap.map_or("none", |a| {
                engine_core::SnapAlign::ALL
                    .iter()
                    .find(|(_, x)| *x == a)
                    .map_or("none", |(n, _)| *n)
            }),
            py,
        ),
        ("orientation", NodeKind::ScrollView(s)) => {
            to_py(name_of(&ORIENTATION, &s.orientation()), py)
        }
        ("item_count", NodeKind::VirtualList(s)) => to_py(s.item_count, py),
        ("item_extent", NodeKind::VirtualList(s)) => match s.item_extent {
            engine_core::ItemExtent::Fixed(extent) => to_py(extent, py),
            engine_core::ItemExtent::Variable => Ok(py.None()),
        },
        ("escape_chord", NodeKind::Terminal(s)) => {
            to_py(s.escape_chord.as_ref().map(engine_core::KeyChord::name), py)
        }
        ("escape_chord_reverse", NodeKind::Terminal(s)) => to_py(
            s.escape_chord_reverse
                .as_ref()
                .map(engine_core::KeyChord::name),
            py,
        ),
        ("cols", NodeKind::Terminal(s)) => to_py(s.cols, py),
        ("rows", NodeKind::Terminal(s)) => to_py(s.rows, py),
        _ => unreachable!("read_kind_prop checks the kind first"),
    }
}

/// 0.6.18: a span's `underline_style`: one of the names `UnderlineStyle::ALL` lists.
fn parse_underline_style(
    value: &Bound<'_, PyAny>,
    name: &str,
) -> PyResult<engine_core::UnderlineStyle> {
    let names = || {
        engine_core::UnderlineStyle::ALL
            .iter()
            .map(|(n, _)| format!("{n:?}"))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let text: String = value
        .extract()
        .map_err(|_| invalid(name, &format!("an underline_style, one of {}", names())))?;
    engine_core::UnderlineStyle::ALL
        .iter()
        .find(|(n, _)| *n == text)
        .map(|(_, style)| *style)
        .ok_or_else(|| {
            invalid(
                name,
                &format!("an underline_style, one of {}, not {text:?}", names()),
            )
        })
}
