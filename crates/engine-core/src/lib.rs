//! Pure-Rust node tree, animation core, and the generic interfaces other
//! crates build on. No `pyo3`, no `winit`, no design system. Does depend
//! directly on the plain `accesskit` data crate (§14 step 7, §4/§10's
//! own reasoning: `accesskit` is small and OS-agnostic, the same class
//! of dependency as `taffy`/`parley`, both already here).
//!
//! `InputEvent` (§4) lands
//! here at M4 Phase 1 step 1, alongside `Tree::dispatch`/`hit_test`/
//! `update_hover`/`move_focus` -- the real dispatch core every M3
//! interaction-dependent step (7, 9, 11, 12, 13, 14, 15) deferred, each
//! exposing a direct `Tree` method instead and explicitly naming this
//! as the eventual real wiring. `input.rs`'s own doc comment has the
//! real correction: this step's original plan sketched a generic
//! `AppHandler` trait alongside `InputEvent` for the one meaning-
//! dependent hook `Tree::dispatch` can't resolve itself -- never
//! actually implemented anywhere; `engine-py::dispatch.rs`'s own
//! `HandlerMap` and `listeners.rs` delivery are the real mechanism
//! instead, so the dead trait was removed.

mod access;
mod animation;
mod box_shape;
mod canvas;
mod direction;
pub mod dnd;
mod dock;
mod easing;
mod edit;
mod font_settings;
mod gesture;
mod gradient;
mod history;
mod input;
mod layout_anim;
mod node;
mod outline;
mod overlay;
mod path;
mod path_template;
pub mod reorder;
mod scheme;
mod scrollbar;
mod scrollbar_props;
pub mod secret;
mod selection;
mod shader;
mod state_layer;
mod svg;
mod svg_smil;
mod tablet;
mod tree;

pub use access::{
    AccessExtra, AccessNodeData, AccessStates, AccessValue, Action, ActionData, AriaCurrent,
    HasPopup, Live, OBSCURED_GLYPH, Orientation, Role, Toggled,
};
pub use animation::{
    ActiveAnimation, Animated, CompletionHandle, Interpolate, MotionCurve, animations_started,
    take_cancelled,
};
pub use box_shape::box_outline;
pub use canvas::{CanvasState, CustomHitTest, DrawCommand};
pub use direction::{
    Direction, DirectionSetting, LogicalEdges, PhysicalEdges, TextDirection, first_strong_direction,
};
pub use dnd::{DndError, DragOffer, DropAction, OfferRef};
pub use dock::{DockLayout, DockSide, DockZone};
pub use easing::{Easing, PRESETS as EASINGS};
pub use edit::{EditError, EditRefused, Splice, apply_to, map_offset, normalize};
pub use font_settings::{
    FontSettings, FontTag, TabStops, check_feature_value, check_tag, check_variation_value,
    normalize_features, normalize_variations, parse_features, parse_variations,
};
pub use gesture::{
    Gesture, GestureConfig, GestureKind, GesturePhase, GestureRecognizer, SwipeDirection,
    TouchPhase,
};
pub use gradient::{Gradient, GradientShape, GradientStop, Spread};
pub use history::{Edit, EditKind, History};
pub use input::{
    ChangedValue, ComposePhase, DispatchOutcome, InputEvent, Key, KeyChord, Modifiers,
    PointerButton, ScrollDelta, ctrl_shortcut,
};
pub use layout_anim::{LayoutAnim, LayoutProp};
pub use node::{
    Anchored, Blend, CalcLen, CalcSize, CaretShape, CellColor, ContentFit, CornerRadii, Cursor,
    DEFAULT_TAB_WIDTH, EditorHooks, FieldOverflow, FieldRanges, FieldSpan, FieldText, FitContent,
    INLINE_NODE_CHAR, ImageSampling, ImageState, InlineNode, InputMode, ItemExtent, MAX_TAB_STOP,
    MAX_TAB_STOPS, MAX_TAB_WIDTH, Mask, Node, NodeId, NodeKind, NodeTransform, PaintProperties,
    ResolvedPalette, SCROLLBAR_GRAB_SLOP, SCROLLBAR_MARGIN, SCROLLBAR_MIN_LENGTH,
    SCROLLBAR_THICKNESS, ScrollAnchor, ScrollViewState, Shadow, Shadows, SnapAlign, TerminalCell,
    TerminalCells, TerminalPalette, TerminalState, TextAlign, TextFieldState, TextOptions,
    TextSpan, TextState, UnderlineStyle, UnfocusedCursor, VerticalAlign, VirtualListState,
    WindowRegion,
};
pub use outline::{OUTLINE_ROLE, Outline, OutlineStyle, Outlines};
pub use overlay::{
    Align, AnchorBox, Edges, LayerDefaults, OverlayMeta, PlaceInput, Placement, place,
};
pub use path::{HitShape, MorphMode, PathData, PathState, StrokeStyle, fit_transform, trim};
pub use path_template::PathTemplate;
pub use reorder::{
    ReorderAxis, ReorderCancel, ReorderEvent, ReorderGhost, ReorderItems, ReorderList, ReorderRow,
    ReorderVisuals, ReorderWhat,
};
pub use scheme::{Role as SchemeRole, Scheme, SchemeColors};
pub use scrollbar::{
    Arrow, Defaults as ScrollDefaults, FADE as SCROLLBAR_FADE, KEY_LINE, PAGE_DELAY, PAGE_FRACTION,
    PAGE_REPEAT, ScrollAxis, ScrollOrientation, ScrollbarMetrics, ScrollbarState, Scroller, Thumb,
    WHEEL_NOTCH,
};
pub use scrollbar_props::{
    Arrows, BarSide, Edge, HORIZONTAL_SIDE_NAMES, Kind as PropKind, LaneClick,
    MAX_MILLIS as MAX_SCROLL_MILLIS, Overrides, Prop as ScrollProp, Show, VERTICAL_SIDE_NAMES,
    Value as PropValue,
};
pub use selection::{RangeSet, SelectionMode, SelectionSource, SelectionState};
pub use shader::{
    FRAME_BLOCK_SIZE, Shader, ShaderError, ShaderMode, UniformKind, UniformValue, frame_block,
    shader_animations_pending,
};
pub use state_layer::{DEFAULT_MS as STATE_LAYER_MS, LayerState, StateHolds, StateLayer};
pub use svg::{
    SvgBitmap, SvgClip, SvgDocument, SvgFill, SvgFonts, SvgGroup, SvgImage, SvgImages, SvgMask,
    SvgNode, SvgPaint, SvgPath, SvgPattern, SvgShadow, SvgState, SvgStroke,
};
pub use tablet::{TabletButtons, TabletPhase, TabletRoute, TabletRouter, TabletTool};
pub use tree::{
    AccessLine, AccessSummary, CancelledGesture, FIT_CONTENT_SLACK, FieldRows, FocusDirection,
    KEY_SCROLL_LINE, LONG_TEXT_NOTE, LayoutAnimError, LayoutChange, ListKey, RowAnswer, RowQuery,
    RowSubject, ScrollAlign, ScrollChange, SecretTick, SelectionChange, SweepStats, TextMeasure,
    TextPart, TextScrollChange, Touched, Tree, from_access_id, node_id_as_u64, to_access_id,
};
