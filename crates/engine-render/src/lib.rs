//! Vello Scene building and GPU rendering.
//!
//! §14 build-order step 1: one static rounded rect through the renderer
//! (`vello_hybrid` then; 0.4.0 M2: upstream `vello_gpu` at a pinned commit; 0.6.14: `vello_gpu` 0.4.0 from crates.io).
//! No layout, no text, no Python -- proving the render pipeline itself
//! exists before anything is built on top of it (Design Principle 5).
//!
//! §14 build-order step 3 adds `build_tree_scene`: walks a real
//! `engine_core::Tree` (after `compute_layout` has run) and paints every
//! `NodeKind::Rect` at its taffy-computed absolute position, composing
//! layout and paint for the first time -- `build_rect_scene` above still
//! exists unchanged as step 1/2's single-static-rect proof.
//!
//! §14 build-order step 4 adds `NodeKind::Text` handling to that same
//! walk, via the `text` module's `TextRenderer` (`parley` shaping fed
//! into the renderer's low-level glyph API).
//!
//! Depends on `engine-core` for `Tree`/`NodeId`/`NodeKind`/
//! `PaintProperties` and, for windowing, on nothing at all -- this crate
//! never touches `winit`. Window/surface creation is the caller's job
//! (an example, or later `engine-py`); everything here is parameterized
//! over a `wgpu::Device`/`Queue`/`TextureView` the caller already has,
//! matching §4's crate-boundary rule.

mod damage;
mod fonts;
mod geometry_cache;
mod gpu_timer;
mod gpu_watch;
mod image_cache;
mod measure_cache;
mod outline;
mod persistent_target;
mod present;
mod profile;
mod script_fallback;
mod shader_pass;
mod snapshot;
mod text;
mod underline;
mod walk;
mod window_renderer;

use engine_core::{ContentFit, DrawCommand, NodeId, NodeKind, ScrollAxis, Scroller, Tree};
use peniko::Color;
use peniko::kurbo::{Affine, BezPath, Circle, Rect, RoundedRect, Shape, Stroke};
use std::cell::{RefCell, RefMut};
use std::rc::Rc;

use vello_gpu::{RenderOptions, RenderTarget, RenderTargetConfig, Renderer, Resources, Scene};

pub use damage::{
    Damage, DamageStats, DamageTracker, Extents, MAX_RECTS, SCROLL_BLIT_MIN_NODES, Shift,
};
pub use fonts::{
    NoFontFacesFound, all_fonts, generation as font_generation, register_font, set_system_fonts,
    system_fonts,
};
pub use geometry_cache::GeometryCache;
pub use gpu_timer::{GpuTimer, required_features as gpu_timer_features};
pub use gpu_watch::{GpuHub, GpuReport, GpuWatch, any_in_flight, notify_flight, wait_while_idle};
pub use image_cache::MAX_IMAGE_DIMENSION;
pub use persistent_target::PersistentTarget;
pub use present::{
    PresentChoice, RESIZE_HOLD, ResizePacing, linear_surface_format, transparent_alpha_mode,
};
pub use profile::{FrameProfile, KindCost, NodeCost, SLOWEST as PROFILE_SLOWEST};
pub use shader_pass::{ShaderPasses, ShaderTextures};
pub use snapshot::{
    MAX_NODE_SNAPSHOT_BYTES, Snapshot, node_pixel_size, snapshot, snapshot_node, snapshot_with,
};
pub use text::{
    FIELD_ACCESS_LINE_CAP, FieldColors, FontSpec, InlineImagePaint, MONOSPACE_FONT_FAMILY,
    SharedFieldMemo, TerminalCounters, TextCounters, TextPlacement, TextRenderer,
};
pub use window_renderer::WindowRenderer;

/// MD3 seed-adjacent purple (#6750A4) -- an arbitrary but deliberate
/// starting color, not the renderer's own default, so a wrong pixel in a
/// readback test can't be confused with "the renderer drew nothing and
/// left its own default."
pub const INITIAL_COLOR: Color = Color::from_rgba8(0x67, 0x50, 0xA4, 0xFF);

/// Returns `color` with its alpha multiplied by `opacity` (0.0..=1.0).
/// M95: multiplied, where it used to *replace* the alpha -- so a color's
/// own alpha (a translucent fill, a transparent box) finally renders, as
/// the M93 target API's `(r, g, b, a)` colors require.
pub fn with_opacity(color: Color, opacity: f64) -> Color {
    Color {
        components: [
            color.components[0],
            color.components[1],
            color.components[2],
            color.components[3] * opacity as f32,
        ],
        cs: std::marker::PhantomData,
    }
}

/// Builds the one rounded rectangle this step exists to prove -- centered
/// with a fixed margin, filled with `color` at `opacity`. Both are the
/// caller's live, already-ticked `Animated<T>::current` values (§14 step
/// 2); nothing here reads a `Node` yet -- that starts at step 3 (`taffy`
/// layout of multiple *dynamic* nodes).
pub fn build_rect_scene(width: u16, height: u16, color: Color, opacity: f64) -> Scene {
    let mut scene = Scene::new(width, height);
    let margin = 40.0;
    let rect = RoundedRect::new(
        margin,
        margin,
        f64::from(width) - margin,
        f64::from(height) - margin,
        24.0,
    );
    scene.set_transform(Affine::IDENTITY);
    scene.set_paint(with_opacity(color, opacity));
    scene.fill_path(&rect.to_path(0.1));
    scene
}

/// §14 build-order step 8: standalone spike proving the renderer's
/// `Scene::fill_blurred_rounded_rect` (then `vello_hybrid` 0.2.0; 0.4.0:
/// `vello_gpu`, and `tests/shadow_spike.rs` still checks it) produces a real
/// Gaussian-blurred shadow, not just that the call compiles -- the
/// exact risk named in §7.2/§15 ("early-stage per Vello's own release
/// notes, no API stability guarantee yet, uneven parity across the
/// `vello`/`vello_cpu`/`vello_hybrid` variants"). One rect, no `Tree`,
/// no layout.
///
/// `std_dev` is the Gaussian blur's standard deviation in pixels (not a
/// blur "radius" in the CSS `box-shadow` sense); `corner_radius` is the
/// rect's own rounded-corner radius, independent of the blur.
pub fn build_shadow_scene(
    width: u16,
    height: u16,
    color: Color,
    corner_radius: f32,
    std_dev: f32,
) -> Scene {
    let mut scene = Scene::new(width, height);
    let margin = 60.0;
    let rect = peniko::kurbo::Rect::new(
        margin,
        margin,
        f64::from(width) - margin,
        f64::from(height) - margin,
    );
    scene.set_transform(Affine::IDENTITY);
    scene.set_paint(color);
    scene.fill_blurred_rounded_rect(&rect, corner_radius, std_dev);
    scene
}

/// Walks `tree` from `root` (which must already have a computed layout --
/// call `Tree::compute_layout` first) and paints every `NodeKind::Rect`/
/// `NodeKind::Text` at its absolute on-screen position:
/// `taffy::Layout::location` is parent-relative, so this accumulates each
/// ancestor's offset on the way down rather than trusting a child's
/// location alone. A `Container` (a window's root) paints like a `Rect`
/// (0.5.0 M5); a `VirtualList` or `ScrollView` paints nothing itself but
/// still recurses into its children.
///
/// `resources`/`text` are threaded through for `NodeKind::Text` nodes:
/// glyph atlasing (`resources`) and font/shaping state (`text`) both
/// need to persist across frames, so they're the caller's, not built
/// fresh per call -- see `TextRenderer`'s own doc comment for why.
/// `geometry` (M34 Phase 1, §5, §8) is the identical kind of caller-
/// owned, cross-frame cache, for a `Rect`'s own tessellated
/// fill/border paths -- see `GeometryCache`'s own doc comment.
pub fn build_tree_scene(
    tree: &Tree,
    root: NodeId,
    width: u16,
    height: u16,
    resources: &mut Resources,
    text: &mut TextRenderer,
    geometry: &mut GeometryCache,
) -> Scene {
    build_scene(
        tree,
        root,
        width,
        height,
        None,
        None,
        None,
        &ShaderTextures::none(),
        None,
        None,
        1.0,
        resources,
        text,
        geometry,
    )
}

/// 0.4.0 M5: `build_tree_scene` for a partial redraw -- only what paints
/// inside `rects` (window pixels, non-overlapping, from `Damage::Rects`):
/// the scene is clipped to them, and a node is drawn only where what it
/// paints -- shadows and overflow included -- reaches one of them. Rendered with `TargetInit::Clear(ClearSettings::Rects)` over
/// the kept last frame, it matches a full redraw inside the rects.
#[allow(clippy::too_many_arguments)]
pub fn build_tree_scene_in(
    tree: &Tree,
    root: NodeId,
    width: u16,
    height: u16,
    rects: &[Rect],
    resources: &mut Resources,
    text: &mut TextRenderer,
    geometry: &mut GeometryCache,
) -> Scene {
    build_scene(
        tree,
        root,
        width,
        height,
        Some(rects),
        None,
        None,
        &ShaderTextures::none(),
        None,
        None,
        1.0,
        resources,
        text,
        geometry,
    )
}

/// 0.5.1 (#67): `build_tree_scene` (`rects: None`) or `build_tree_scene_in`
/// for a frame whose fill shaders ran: a node in `shaders` paints its box
/// from its shader's texture, behind its own paint. 0.5.4 (#102): `scale` is
/// the display scale -- layout is in logical pixels and the scene, `width`,
/// `height` and `rects` in physical ones.
#[allow(clippy::too_many_arguments)]
pub fn build_tree_scene_shaded(
    tree: &Tree,
    root: NodeId,
    width: u16,
    height: u16,
    rects: Option<&[Rect]>,
    extents: Option<Extents<'_>>,
    profile: Option<&mut FrameProfile>,
    shaders: &ShaderTextures,
    scale: f64,
    resources: &mut Resources,
    text: &mut TextRenderer,
    geometry: &mut GeometryCache,
) -> Scene {
    build_scene(
        tree, root, width, height, rects, extents, profile, shaders, None, None, scale, resources,
        text, geometry,
    )
}

/// 0.5.1 (#69): the scene of an effect node's own content, for its offscreen
/// render: the node as the root at the origin (no transform or opacity of
/// its own), `width` x `height` its box. A shader node inside it paints from
/// `shaders` (an inner effect replaces its subtree), as in the main scene.
#[allow(clippy::too_many_arguments)]
pub(crate) fn build_effect_content(
    tree: &Tree,
    node: NodeId,
    width: u16,
    height: u16,
    shaders: &ShaderTextures,
    scale: f64,
    resources: &mut Resources,
    text: &mut TextRenderer,
    geometry: &mut GeometryCache,
) -> Scene {
    build_scene(
        tree,
        node,
        width,
        height,
        None,
        None,
        None,
        shaders,
        Some(node),
        None,
        scale,
        resources,
        text,
        geometry,
    )
}

/// A node as the whole scene for a snapshot of it: `node` drawn as in an effect's offscreen
/// render (no opacity or transform of its own), its top-left corner at `origin` physical pixels
/// in a `width` x `height` target, so a negative `origin` shows a lower part of a node taller
/// than the target. Only what falls in the target is walked. A backdrop blur inside is not drawn
/// (as for an effect's content).
#[allow(clippy::too_many_arguments)]
pub(crate) fn build_node_scene(
    tree: &Tree,
    node: NodeId,
    width: u16,
    height: u16,
    origin: (f64, f64),
    shaders: &ShaderTextures,
    scale: f64,
    resources: &mut Resources,
    text: &mut TextRenderer,
    geometry: &mut GeometryCache,
) -> Scene {
    build_scene(
        tree,
        node,
        width,
        height,
        None,
        None,
        None,
        shaders,
        Some(node),
        Some(origin),
        scale,
        resources,
        text,
        geometry,
    )
}

/// What every node's transform starts from: the display `scale`, and for a node snapshot the
/// node's corner at `origin` (physical pixels; whole ones, so layout offsets stay on the grid).
fn node_base(origin: Option<(f64, f64)>, scale: f64) -> Affine {
    origin.map_or(Affine::scale(scale), |at| {
        Affine::translate(at) * Affine::scale(scale)
    })
}

#[allow(clippy::too_many_arguments)]
fn build_scene(
    tree: &Tree,
    root: NodeId,
    width: u16,
    height: u16,
    rects: Option<&[Rect]>,
    extents: Option<Extents<'_>>,
    profile: Option<&mut FrameProfile>,
    shaders: &ShaderTextures,
    effect_root: Option<NodeId>,
    origin: Option<(f64, f64)>,
    scale: f64,
    resources: &mut Resources,
    text: &mut TextRenderer,
    geometry: &mut GeometryCache,
) -> Scene {
    let mut scene = Scene::new(width, height);
    scene.set_transform(Affine::IDENTITY);
    // M8 Phase 1 (§11.8): the real, canvas-space "currently visible"
    // rect -- the whole viewport at the top of the walk -- which `walk`
    // narrows under a clipping node on the way into its children. A partial redraw keeps the same
    // `visible`, so it culls exactly as a full redraw does, and tests each
    // node against the damage `rects` besides.
    let visible = Rect::new(0.0, 0.0, f64::from(width), f64::from(height));
    if let Some(rects) = rects {
        let mut clip = BezPath::new();
        for rect in rects {
            // Rounded outward to whole pixels, as `render_into` clears.
            clip.extend(rect.expand().path_elements(0.1));
        }
        scene.push_clip_layer(&clip);
    }
    let mut painter = Painter {
        tree,
        rects,
        extents,
        shaders,
        effect_root,
        scene: &mut scene,
        resources,
        text,
        geometry,
        open: Vec::new(),
        walk_root: root,
        base: node_base(origin, scale),
        window: visible,
        stop_at: None,
        stopped: false,
        depth: 0,
    };
    let base = node_base(origin, scale);
    // A node snapshot walks only what shows in the target.
    let view = origin.map(|_| visible);
    if let Some(profile) = profile {
        // 0.5.4 (#135): the same walk, timing each node.
        let mut timed = Profiled {
            painter: &mut painter,
            profile,
            spent: Vec::new(),
        };
        if effect_root.is_some() {
            walk::walk_root_in(tree, root, base, view, &mut timed);
        } else {
            walk::walk(tree, root, base, visible, &mut timed);
        }
    } else if effect_root.is_some() {
        walk::walk_root_in(tree, root, base, view, &mut painter);
    } else {
        walk::walk(tree, root, base, visible, &mut painter);
    }
    if effect_root.is_none()
        && let Some(visuals) = tree.reorder_visuals()
    {
        painter.paint_reorder(&visuals, scale);
    }
    if rects.is_some() {
        scene.pop_layer();
    }
    scene
}

/// The paint walk with each node's own time added to a [`FrameProfile`]
/// (0.5.4, #135): what it spends in `enter` and `leave`, which is the node's
/// work without its children's.
struct Profiled<'p, 'a> {
    painter: &'p mut Painter<'a>,
    profile: &'p mut FrameProfile,
    /// The time each node entered and not yet left spent entering.
    spent: Vec<std::time::Duration>,
}

impl<'t> walk::Visitor<'t> for Profiled<'_, '_> {
    fn skip(&mut self, child: NodeId) -> bool {
        self.painter.skip(child)
    }

    fn enter(&mut self, v: &walk::Visit<'t>) -> bool {
        let began = std::time::Instant::now();
        let descend = self.painter.enter(v);
        let took = began.elapsed();
        if descend {
            self.spent.push(took);
        } else {
            // Not entered, so never left: its time is complete.
            self.profile.add(v.id, v.node.kind.name(), false, took);
        }
        descend
    }

    fn leave(&mut self, v: &walk::Visit<'t>) {
        let drew = self.painter.open.last().is_some_and(|open| open.2);
        let began = std::time::Instant::now();
        self.painter.leave(v);
        let took = began.elapsed() + self.spent.pop().unwrap_or_default();
        self.profile.add(v.id, v.node.kind.name(), drew, took);
    }
}

/// CSS Backgrounds and Borders Module Level 3's own real conversion,
/// verified directly (`PLAN.md`): "a Gaussian blur with a standard
/// deviation equal to half the blur radius."
fn blur_to_std_dev(blur_px: f32) -> f32 {
    blur_px / 2.0
}

/// #369: the region of an image texture a paint reads. The whole texture is `TextureRegion::Full`, not
/// `Rect` of its size: `vello_gpu` 0.4.0 draws only a `Full` image with the GPU's own sampler (its
/// "native image" path); any `Rect` goes through the slower hand-written sampler.
fn texture_region(
    region: vello_common::geometry::RectU16,
    img_width: u32,
    img_height: u32,
) -> vello_common::paint::TextureRegion {
    if region.x0 == 0
        && region.y0 == 0
        && u32::from(region.x1) == img_width
        && u32::from(region.y1) == img_height
    {
        vello_common::paint::TextureRegion::Full
    } else {
        vello_common::paint::TextureRegion::Rect(region)
    }
}

/// M22 Phase 2 (§16.1): the real `(source_region, transform)` pair
/// `Scene::draw_texture_rects` needs for a given `ContentFit` --
/// `Scene::draw_texture_rects`'s own doc comment states the real
/// contract this relies on: the destination drawn is always `transform`
/// applied to a rect whose size is `source_region`'s own real pixel
/// width/height, not the node's `(w, h)` box directly. `Fill` reuses
/// the identical, unchanged math Phase 1 already shipped (the full
/// image, non-uniformly scaled to `(w, h)` exactly). `Contain` scales
/// the full image *uniformly* by the smaller of the two axis ratios
/// (so it never overflows either axis) and centers the result inside
/// `(w, h)` via a real translate composed on top of the scale --
/// `source_region` stays the full image, since nothing is cropped.
/// `Cover` instead crops `source_region` to the same aspect ratio as
/// `(w, h)` (centered within the full image), so a uniform scale of
/// *that* cropped region already lands exactly on `(w, h)` with zero
/// overflow -- deliberately not "scale the full image up and rely on
/// an implicit clip," since `NodeKind::Image` has none today and
/// adding one is real, unneeded complexity no real use case here asks
/// for.
fn image_sample_rect(
    w: f64,
    h: f64,
    img_width: u32,
    img_height: u32,
    fit: ContentFit,
) -> (vello_common::geometry::RectU16, Affine) {
    let iw = f64::from(img_width);
    let ih = f64::from(img_height);
    let full = vello_common::geometry::RectU16 {
        x0: 0,
        y0: 0,
        x1: img_width as u16,
        y1: img_height as u16,
    };
    match fit {
        ContentFit::Fill => (full, Affine::scale_non_uniform(w / iw, h / ih)),
        ContentFit::Contain => {
            let scale = (w / iw).min(h / ih);
            let offset = ((w - iw * scale) / 2.0, (h - ih * scale) / 2.0);
            (full, Affine::translate(offset) * Affine::scale(scale))
        }
        ContentFit::Cover => {
            let box_aspect = w / h;
            let img_aspect = iw / ih;
            let (sx, sy, sw, sh) = if img_aspect > box_aspect {
                let sw = ih * box_aspect;
                (((iw - sw) / 2.0).max(0.0), 0.0, sw, ih)
            } else {
                let sh = iw / box_aspect;
                (0.0, ((ih - sh) / 2.0).max(0.0), iw, sh)
            };
            let x0 = sx.round() as u16;
            let y0 = sy.round() as u16;
            let x1 = ((sx + sw).round() as i64)
                .clamp(i64::from(x0) + 1, i64::from(img_width))
                .max(0) as u16;
            let y1 = ((sy + sh).round() as i64)
                .clamp(i64::from(y0) + 1, i64::from(img_height))
                .max(0) as u16;
            let region = vello_common::geometry::RectU16 { x0, y0, x1, y1 };
            let transform =
                Affine::scale_non_uniform(w / f64::from(x1 - x0), h / f64::from(y1 - y0));
            (region, transform)
        }
    }
}
/// The transform a node paints under: its parent's, then its layout
/// position, then its own transform parts. 0.4.0 M4: shared by the paint
/// walk and `DamageTracker`, so the two can't disagree.
pub(crate) fn composed_transform(
    parent: Affine,
    position: (f64, f64),
    node: &engine_core::Node,
    w: f64,
    h: f64,
    grid: f64,
) -> Affine {
    snapped_offset(parent, position, grid) * node.paint.local_transform(w, h)
}

/// `parent` moved by a node's layout `position`, with that move rounded to
/// whole device pixels when `parent` is a plain scale and shift (0.5.4,
/// #102). At a fractional display scale a logical offset lands between
/// device pixels (3 at 1.5x is 4.5), and an edge or a glyph there is
/// smeared over two; rounding puts it on the grid. Only the layout offset
/// is rounded, not the parent's own shift, so an animated transform still
/// moves smoothly, and at a scale where offsets are already whole (1x, 2x)
/// nothing changes. A parent that is rotated, skewed, or scaled by anything
/// but the window's own scale `grid` (a node with a paint scale, say) is left
/// exact: its children's offsets are not on the device grid to begin with,
/// and rounding them would step them by whole pixels as the scale animates.
fn snapped_offset(parent: Affine, position: (f64, f64), grid: f64) -> Affine {
    let [a, b, c, d, e, f] = parent.as_coeffs();
    // `a` is `-grid` under a mirrored ancestor (`mirror_in_rtl`): the offset is on the device
    // grid there too, and `position.0 * a` below carries the sign.
    if b != 0.0 || c != 0.0 || (a.abs() - grid).abs() > 1e-9 || (d - grid).abs() > 1e-9 {
        return parent * Affine::translate(position);
    }
    Affine::new([
        a,
        b,
        c,
        d,
        e + (position.0 * a).round(),
        f + (position.1 * d).round(),
    ])
}

/// The window-space bounding box of `rect` (node-local) under
/// `composed` -- all four corners, so it stays right under rotation.
pub(crate) fn transformed_bounds(composed: Affine, rect: Rect) -> Rect {
    composed.transform_rect_bbox(rect)
}

/// `peniko`'s blend for a node's `Blend`: the mixing function over the
/// backdrop (`SrcOver`).
fn blend_mode(blend: engine_core::Blend) -> peniko::BlendMode {
    use engine_core::Blend;
    use peniko::Mix;
    let mix = match blend {
        Blend::Normal => Mix::Normal,
        Blend::Multiply => Mix::Multiply,
        Blend::Screen => Mix::Screen,
        Blend::Overlay => Mix::Overlay,
        Blend::Darken => Mix::Darken,
        Blend::Lighten => Mix::Lighten,
        Blend::ColorDodge => Mix::ColorDodge,
        Blend::ColorBurn => Mix::ColorBurn,
        Blend::HardLight => Mix::HardLight,
        Blend::SoftLight => Mix::SoftLight,
        Blend::Difference => Mix::Difference,
        Blend::Exclusion => Mix::Exclusion,
        Blend::Hue => Mix::Hue,
        Blend::Saturation => Mix::Saturation,
        Blend::Color => Mix::Color,
        Blend::Luminosity => Mix::Luminosity,
    };
    peniko::BlendMode::new(mix, peniko::Compose::SrcOver)
}

/// The paint walk (`walk::Visitor`): each node's own paint, its group
/// opacity layer, and its children's clip layer, which `leave` closes.
struct Painter<'a> {
    tree: &'a Tree,
    /// A partial redraw's damage rects; `None` paints everything.
    rects: Option<&'a [Rect]>,
    /// 0.5.4 (#149): what each subtree paints, to skip those that miss `rects`
    /// without visiting them.
    extents: Option<Extents<'a>>,
    /// 0.5.1 (#67): the nodes whose fill shader ran this frame.
    shaders: &'a ShaderTextures,
    /// 0.5.1 (#69): the effect node whose content this scene is. It draws
    /// itself and its subtree, with no opacity layer of its own, and not as
    /// the effect's result.
    effect_root: Option<NodeId>,
    scene: &'a mut Scene,
    resources: &'a mut Resources,
    text: &'a mut TextRenderer,
    geometry: &'a mut GeometryCache,
    /// Per node entered and not yet left: whether it opened an opacity
    /// layer, whether it opened a clip layer, and whether it drew itself.
    /// Per node entered: layered, masked, clipped, drew its own paint.
    open: Vec<(bool, bool, bool, bool)>,
    /// 0.5.4 (#110): what the walk started from, to walk again for a
    /// backdrop blur (`paint_backdrop`).
    walk_root: NodeId,
    base: Affine,
    window: Rect,
    /// A backdrop pass paints everything behind this node and stops there:
    /// nothing from `stop_at` on is drawn.
    stop_at: Option<NodeId>,
    stopped: bool,
    /// How many backdrop passes this painter is inside of; one inside another
    /// is allowed, a third is not.
    depth: u8,
}

impl Painter<'_> {
    /// 0.6.18: what a drag of a row of a `reorderable` list draws over the whole tree: a copy of
    /// the row, moved to the pointer and faded (its subtree walked again from the row, under the
    /// row's parent's transform, so it draws as the row does), then the line that marks the gap.
    /// Drawn whole whatever the frame's damage: the scene's clip is the damage.
    fn paint_reorder(&mut self, visuals: &engine_core::ReorderVisuals, scale: f64) {
        self.rects = None;
        self.extents = None;
        let tree = self.tree;
        if let Some(ghost) = &visuals.ghost {
            let parent =
                Affine::translate(ghost.offset * scale) * Affine::scale(scale) * ghost.parent;
            let above = tree.get(ghost.row).and_then(|node| node.parent);
            if let Some(here) =
                walk::resolve(tree, ghost.row, parent, self.window, 1.0, above, 0, scale)
            {
                self.scene.set_transform(Affine::IDENTITY);
                let faded = ghost.opacity < 1.0;
                if faded {
                    self.scene
                        .push_layer(None, None, Some(ghost.opacity as f32), None, None);
                }
                walk::descend(tree, &here, self);
                if faded {
                    self.scene.pop_layer();
                }
            }
        }
        if let Some((rect, color)) = visuals.line {
            self.scene.set_transform(Affine::scale(scale));
            self.scene.set_paint(color);
            self.scene.fill_rect(&rect);
        }
    }

    /// 0.6.11 (UXREQ-008): `v`'s outline, if it draws one now.
    fn paint_outline(&mut self, v: &walk::Visit<'_>) {
        if let Some(outline) = self.tree.outline_of(v.id) {
            outline::paint(
                &outline,
                v.w,
                v.h,
                corner_radii(v.node),
                v.composed,
                self.scene,
            );
        }
    }

    /// 0.5.4 (#110): frosted glass. Paints, inside `v`'s box, everything behind
    /// it blurred by `sigma`: the part of the tree that paints before `v`,
    /// drawn again inside a blur layer clipped to the box. The nested walk
    /// is limited to the box and the blur's reach (three standard deviations),
    /// so its cost follows the box, not the window.
    fn paint_backdrop(&mut self, v: &walk::Visit<'_>, sigma: f64) {
        let reach = sigma * 3.0;
        let region = v.bounds.inflate(reach, reach).intersect(self.window);
        if region.width() <= 0.0 || region.height() <= 0.0 {
            return;
        }
        self.scene.set_transform(v.composed);
        let clip = box_path(v.node, v.id, v.w, v.h, self.geometry);
        self.scene.push_layer(Some(clip), None, None, None, None);
        self.scene.push_layer(
            None,
            None,
            None,
            None,
            Some(vello_common::filter_effects::Filter::from_function(
                vello_common::filter_effects::FilterFunction::Blur {
                    radius: sigma as f32,
                },
            )),
        );
        self.scene.set_transform(Affine::IDENTITY);
        let window_clip = region.to_path(0.1);
        self.scene
            .push_layer(Some(&window_clip), None, None, None, None);
        let mut behind = Painter {
            tree: self.tree,
            rects: None,
            extents: None,
            shaders: self.shaders,
            effect_root: None,
            scene: &mut *self.scene,
            resources: &mut *self.resources,
            text: &mut *self.text,
            geometry: &mut *self.geometry,
            open: Vec::new(),
            walk_root: self.walk_root,
            base: self.base,
            window: self.window,
            stop_at: Some(v.id),
            stopped: false,
            depth: self.depth + 1,
        };
        walk::walk(self.tree, self.walk_root, self.base, region, &mut behind);
        self.scene.pop_layer();
        self.scene.pop_layer();
        self.scene.pop_layer();
    }
}

impl<'t> walk::Visitor<'t> for Painter<'_> {
    fn skip(&mut self, child: NodeId) -> bool {
        match (self.rects, &self.extents) {
            (Some(rects), Some(extents)) => extents
                .of(child)
                .is_some_and(|extent| !rects.iter().any(|r| extent.overlaps(*r))),
            _ => false,
        }
    }

    fn enter(&mut self, v: &walk::Visit<'t>) -> bool {
        let node = v.node;
        // A backdrop pass draws what is behind its node, and nothing else.
        if self.stopped {
            return false;
        }
        if self.stop_at == Some(v.id) {
            self.stopped = true;
            return false;
        }
        // 0.4.0 M5: in a partial redraw a node draws only if what it paints
        // (`damage::painted_rect`, the extent the damage walk records --
        // shadows and overflow included, not just its box) reaches a damage
        // rect. A node that clips its children confines its whole subtree to
        // that extent, so missing skips the subtree; any other node's children
        // may overflow it, and still decide for themselves.
        // 0.5.4 (#149): a subtree whose whole extent misses every damage rect
        // is not visited, so the cost follows the damage, not the tree.
        if let (Some(rects), Some(extents)) = (self.rects, &self.extents)
            && let Some(extent) = extents.of(v.id)
            && !rects.iter().any(|r| extent.overlaps(*r))
        {
            return false;
        }
        let draw_self = match self.rects {
            None => true,
            Some(rects) => {
                let painted = damage::painted_rect(
                    self.text, v.id, node, v.composed, v.w, v.h, v.bounds, v.visible,
                );
                let hit = rects.iter().any(|r| painted.overlaps(*r));
                if !hit && node.clips_children() {
                    return false;
                }
                hit
            }
        };

        // M95: group opacity -- the node and its whole subtree composite as
        // one layer at `opacity`, so a fading container fades its children
        // too. The node's own paints are then fully opaque (`own_alpha` in
        // `draw_own`), their colors' own alpha applying through
        // `with_opacity`.
        let is_root = self.effect_root == Some(v.id);
        let opacity = if is_root {
            1.0
        } else {
            node.paint.opacity.current
        };
        // 0.5.4 (#110): a blur or a blend mode makes the node and its subtree
        // a layer too, with the opacity: they act on the group, not each paint.
        let blur = if is_root {
            0.0
        } else {
            node.paint.blur.current
        };
        let blend = if is_root {
            engine_core::Blend::Normal
        } else {
            node.paint.blend
        };
        let layered = opacity < 1.0 || blur > 0.0 || blend != engine_core::Blend::Normal;
        let mask = if is_root {
            None
        } else {
            node.paint.mask.as_deref()
        };
        if layered {
            // A blur's width is in the node's own pixels: the layer takes the
            // scene's current transform, so set the node's.
            self.scene.set_transform(v.composed);
            let filter = (blur > 0.0).then(|| {
                vello_common::filter_effects::Filter::from_function(
                    vello_common::filter_effects::FilterFunction::Blur {
                        radius: blur as f32,
                    },
                )
            });
            self.scene.push_layer(
                None,
                (blend != engine_core::Blend::Normal).then(|| blend_mode(blend)),
                (opacity < 1.0).then_some(opacity as f32),
                None,
                filter,
            );
        }
        // 0.5.6 (#164): a mask clips the node, its backdrop blur and its
        // subtree, inside the node's opacity.
        if let Some(mask) = mask {
            self.scene.set_transform(v.composed);
            self.scene
                .push_layer(Some(&mask_path(mask, v.w, v.h)), None, None, None, None);
        }
        // 0.5.1 (#69): an effect node whose shader ran is its result: the
        // texture in place of the node and its subtree.
        let shader = if is_root {
            None
        } else {
            self.shaders.texture_of(v.id)
        };
        // 0.5.4 (#110): frosted glass, under the node's own paint.
        if draw_self && !is_root && self.effect_root.is_none() && self.depth < 2 {
            let sigma = node.paint.backdrop_blur.current;
            if sigma > 0.0 {
                self.paint_backdrop(v, sigma);
            }
        }
        if let Some((size, true)) = shader {
            if draw_self {
                paint_shader_texture(
                    node,
                    v.id,
                    v.w,
                    v.h,
                    v.composed,
                    size,
                    false,
                    self.scene,
                    self.geometry,
                );
            }
            if mask.is_some() {
                self.scene.pop_layer();
            }
            if draw_self {
                self.paint_outline(v);
            }
            if layered {
                self.scene.pop_layer();
            }
            return false;
        }
        if draw_self {
            if let Some((size, false)) = shader {
                paint_shader_texture(
                    node,
                    v.id,
                    v.w,
                    v.h,
                    v.composed,
                    size,
                    true,
                    self.scene,
                    self.geometry,
                );
            }
            draw_own(
                self.tree,
                v.id,
                node,
                v.w,
                v.h,
                v.composed,
                self.scene,
                self.resources,
                self.text,
                self.geometry,
                self.rects,
            );
            // 0.6.11 (P13): the state layer, over the node's own paint and under its children.
            draw_state_layer(node, v.id, v.w, v.h, v.composed, self.scene, self.geometry);
        }

        // M8 Phase 2 (§11.7): a node that clips its children paints them
        // inside a clip layer of its rounded box (the walk narrows their
        // visible rect to match).
        // M32 Phase 3 (§5, §7, §11.7/§11.8): any `NodeKind` takes this
        // branch when `PaintProperties.clip_children` is genuinely set.
        // No scroll-offset translation for the general case, the
        // identical real v1 limit `clip_children`'s own doc comment
        // states: clipping only, not a new scroll mechanism.
        //
        // M36 Phase 1 (§5, §7, §11.7): `ScrollView` always takes this
        // branch (its own real anatomy always clips, not an opt-in) --
        // and needs no scroll-offset translation here either: `Tree::sync_scroll_
        // view_layouts` already bakes its one real child's own current
        // scroll-shifted position into `layout_style` every frame, the
        // identical bug-avoiding "paint and hit-test read the same real
        // position, by construction" design this phase's own
        // investigation found `VirtualList` did *not* actually have.
        //
        // M37 (§5, §7, §11.7): `VirtualList` now joins this same
        // branch too, closing that real gap directly -- `Tree::sync_
        // virtual_list_layouts` bakes every real materialized item's
        // own current scroll-adjusted position into `layout_style`
        // every frame, the identical fix, so the separate paint-time-
        // only `Affine::translate` this branch used to need for
        // `VirtualList` alone is gone: `composed` alone is now already
        // correct for it too, exactly like `ScrollView`.
        let clipped = node.clips_children();
        if clipped {
            let clip_radius = node.paint.corner_radius.current;
            let clip = self.geometry.rounded_rect_fill(v.id, v.w, v.h, clip_radius);
            self.scene.push_layer(Some(clip), None, None, None, None);
        }
        self.open
            .push((layered, mask.is_some(), clipped, draw_self));
        true
    }

    fn leave(&mut self, v: &walk::Visit<'t>) {
        let (layered, masked, clipped, drew) =
            self.open.pop().expect("every node left was entered");
        // A terminal's history bar and a text input's own (0.6.13) are painted over the node,
        // which may not clip.
        let own_bar = match &v.node.kind {
            NodeKind::Terminal(_) => true,
            NodeKind::TextField(state) => state.bar_on(),
            _ => false,
        };
        if clipped || own_bar {
            if clipped {
                self.scene.pop_layer();
            }
            // M38 Phase 6 (§5, §7, §11.7): a real `ScrollView`'s own real
            // scrollbar thumb -- painted here, *after* every real child
            // (mirrors pyCopper's own real `paint_foreground`, which runs
            // after children for exactly this reason: the thumb sits over
            // the scrolled content, not under it). `scene`'s own ambient
            // transform is whatever the last painted child left it at, not
            // necessarily `composed` any more -- reset it explicitly first,
            // the same real discipline every other paint call in this
            // function already follows.
            if let Some(scroller) = v.node.kind.scroller()
                && drew
            {
                paint_scrollbars(self.tree, v.id, scroller, v.composed, self.scene);
            }
        }
        if masked {
            self.scene.pop_layer();
        }
        // 0.6.11 (UXREQ-008): the outline ring, above the node's paint and its children, outside
        // its own clip and mask, inside its opacity.
        if drew && self.effect_root != Some(v.id) {
            self.paint_outline(v);
        }
        if layered {
            self.scene.pop_layer();
        }
    }
}

/// 0.5.6 (#164): the outline of a node's mask, in the node's own coordinates,
/// for a box of `w` by `h`.
fn mask_path(mask: &engine_core::Mask, w: f64, h: f64) -> BezPath {
    use engine_core::Mask;
    use peniko::kurbo::RoundedRectRadii;
    match mask {
        Mask::Circle => Circle::new((w / 2.0, h / 2.0), w.min(h) / 2.0).to_path(0.1),
        Mask::Rounded(radii) => {
            let [top_left, top_right, bottom_right, bottom_left] = radii.0;
            RoundedRect::new(
                0.0,
                0.0,
                w,
                h,
                RoundedRectRadii::new(top_left, top_right, bottom_right, bottom_left),
            )
            .to_path(0.1)
        }
        Mask::Path { data, view_box } => {
            let mut path = data.0.clone();
            path.apply_affine(engine_core::fit_transform(Some(*view_box), w, h));
            path
        }
    }
}

/// 0.5.1 (#67, #69): a node's shader texture -- a fill shader's, drawn behind
/// the node's own paint, or an effect's result, drawn in the node's place --
/// as an external texture over its box -- clipped to the rounded corners, as an image is -- before the node's
/// own paint, which draws over it. `size` is the shader texture's size,
/// which the box's rounds up to.
#[allow(clippy::too_many_arguments)]
fn paint_shader_texture(
    node: &engine_core::Node,
    id: NodeId,
    w: f64,
    h: f64,
    composed: Affine,
    size: (u32, u32),
    clip_rounded: bool,
    scene: &mut Scene,
    geometry: &mut GeometryCache,
) {
    scene.set_transform(composed);
    let rounded = clip_rounded
        && (node.paint.corner_radius.current > 0.0 || node.paint.corner_radii_override.is_some());
    if rounded {
        scene.push_layer(
            Some(box_path(node, id, w, h, geometry)),
            None,
            None,
            None,
            None,
        );
    }
    let transform = Affine::scale_non_uniform(w / f64::from(size.0), h / f64::from(size.1));
    scene.set_paint(vello_common::paint::Image {
        image: vello_common::paint::ImageSource::external_texture(
            shader_pass::texture_id_for(id),
            vello_common::paint::TextureRegion::Full,
            true,
        ),
        sampler: image_sampler(engine_core::ImageSampling::Linear),
    });
    scene.set_paint_transform(transform);
    scene.fill_rect(&Rect::new(0.0, 0.0, w, h));
    scene.reset_paint_transform();
    if rounded {
        scene.pop_layer();
    }
}

/// A node's own background: its `fill`, over the box rounded by its
/// `corner_radius` (or per-corner radii). Every kind with a box paints it
/// the way a box does (0.5.1, #45); before, only a box did, and `set` on
/// any other kind was accepted and drew nothing.
///
/// `corner_radii_override` (`[top_left, top_right, bottom_right,
/// bottom_left]`) wins when set; `None` falls through to the uniform
/// scalar. The path comes from `geometry`, re-tessellated only when this
/// node's `w`/`h`/radius changed since its last paint (`GeometryCache`).
fn fill_box(
    node: &engine_core::Node,
    id: NodeId,
    w: f64,
    h: f64,
    geometry: &mut GeometryCache,
    scene: &mut Scene,
    own_alpha: f64,
) {
    // 0.5.4 (#109): a gradient replaces the flat color; its stops' own alpha
    // applies (`own_alpha` is 1 where it matters, as for every fill).
    let gradient = node.paint.gradient.as_ref().map(|g| &g.current);
    match gradient {
        Some(gradient) => {
            let (paint, transform) = gradient.resolve(w, h);
            scene.set_paint(paint);
            scene.set_paint_transform(transform);
        }
        None => scene.set_paint(with_opacity(node.paint.background.current, own_alpha)),
    }
    if gradient.is_none()
        && node.paint.corner_radii_override.is_none()
        && node.paint.corner_radius.current <= 0.0
    {
        scene.fill_rect(&Rect::new(0.0, 0.0, w, h));
        return;
    }
    scene.fill_path(box_path(node, id, w, h, geometry));
    if gradient.is_some() {
        // The paint transform is scene state: the next node must not inherit it.
        scene.reset_paint_transform();
    }
}

/// Sets the paint for a shape in `bounds` (0.5.4, #129): a gradient resolved
/// against the bounds, or the flat color at `own_alpha`. Returns whether a
/// paint transform was set, which the caller resets after drawing (it is
/// scene state, and the next shape must not inherit it).
fn set_shape_paint(
    scene: &mut Scene,
    color: Color,
    gradient: Option<&engine_core::Gradient>,
    bounds: Rect,
    own_alpha: f64,
) -> bool {
    match gradient {
        Some(gradient) => {
            let (paint, transform) = gradient.resolve(bounds.width(), bounds.height());
            scene.set_paint(paint);
            scene.set_paint_transform(Affine::translate((bounds.x0, bounds.y0)) * transform);
            true
        }
        None => {
            scene.set_paint(with_opacity(color, own_alpha));
            false
        }
    }
}

/// A box's four corner radii, top-left first: the per-corner override, else the uniform radius.
fn corner_radii(node: &engine_core::Node) -> [f64; 4] {
    match &node.paint.corner_radii_override {
        Some(radii) => radii.current.0,
        None => [node.paint.corner_radius.current; 4],
    }
}

/// The box's own rounded outline, for a fill or a clip.
fn box_path<'g>(
    node: &engine_core::Node,
    id: NodeId,
    w: f64,
    h: f64,
    geometry: &'g mut GeometryCache,
) -> &'g BezPath {
    if node.paint.corner_concave.contains(&true) {
        return geometry.concave_box(
            id,
            w,
            h,
            corner_radii(node),
            node.paint.corner_concave,
            0.0,
            false,
        );
    }
    match node
        .paint
        .corner_radii_override
        .as_ref()
        .map(|r| r.current.0)
    {
        Some(radii) => geometry.rounded_rect_fill_per_corner(id, w, h, radii),
        None => geometry.rounded_rect_fill(id, w, h, node.paint.corner_radius.current),
    }
}

/// Where a node's own content draws (0.5.1, #53): its box inset by its
/// computed `padding`, as children are laid out. A text input's text, a
/// terminal's cells, an image, a path, and a canvas's painter coordinates
/// all start at `(x, y)` and fit `w` by `h`; the node's own background and
/// border stay on its whole box. With no padding it is the whole box, so
/// nothing moves.
struct ContentBox {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
}

fn content_box(tree: &Tree, id: NodeId, w: f64, h: f64) -> ContentBox {
    let pad = tree.layout(id).padding;
    let (left, top) = (f64::from(pad.left), f64::from(pad.top));
    ContentBox {
        x: left,
        y: top,
        w: (w - left - f64::from(pad.right)).max(0.0),
        h: (h - top - f64::from(pad.bottom)).max(0.0),
    }
}

/// The widest border drawn as four rects. `Stroke::new` joins with round
/// joins, which round a border's outer corners by half its width: invisible
/// at 1px, a visible difference from square rects at 2px and up, so wider
/// borders keep the stroke and look as they always did.
const SQUARE_BORDER_MAX: f64 = 1.0;

/// A node's own border: `stroke_color` and `stroke_width`, drawn entirely
/// inside its bounds (inset by half the stroke width, since strokes are
/// centered on the path) and following the same rounded corners as the
/// fill. It never changes layout. Skipped at a width of `0.0`.
fn stroke_box(
    node: &engine_core::Node,
    id: NodeId,
    w: f64,
    h: f64,
    geometry: &mut GeometryCache,
    scene: &mut Scene,
    own_alpha: f64,
) {
    let border_width = node.paint.border_width.current;
    if border_width <= 0.0 {
        return;
    }
    let border_gradient = node.paint.border_gradient.as_deref();
    // 0.5.4 (#107): a square box's border is four rects, which vello fills far
    // more cheaply than it expands a stroke (~2.4 us -> see the scene cost
    // test), and covers exactly the pixels the stroke did.
    if node.paint.corner_radii_override.is_none()
        && node.paint.corner_radius.current <= 0.0
        && border_width <= SQUARE_BORDER_MAX
        && border_width * 2.0 < w.min(h)
    {
        let shaped = set_shape_paint(
            scene,
            node.paint.border_color.current,
            border_gradient,
            Rect::new(0.0, 0.0, w, h),
            own_alpha,
        );
        let b = border_width;
        for rect in [
            Rect::new(0.0, 0.0, w, b),
            Rect::new(0.0, h - b, w, h),
            Rect::new(0.0, b, b, h - b),
            Rect::new(w - b, b, w, h - b),
        ] {
            scene.fill_rect(&rect);
        }
        if shaped {
            scene.reset_paint_transform();
        }
        return;
    }
    let inset = border_width / 2.0;
    let concave = node.paint.corner_concave;
    let border_path: &BezPath = match node
        .paint
        .corner_radii_override
        .as_ref()
        .map(|r| r.current.0)
    {
        _ if concave.contains(&true) => {
            geometry.concave_box(id, w, h, corner_radii(node), concave, inset, true)
        }
        Some(radii) => geometry.rounded_rect_border_per_corner(id, w, h, radii, inset),
        None => {
            let radius = (node.paint.corner_radius.current - inset).max(0.0);
            geometry.rounded_rect_border(id, w, h, radius, inset)
        }
    };
    let shaped = set_shape_paint(
        scene,
        node.paint.border_color.current,
        border_gradient,
        Rect::new(0.0, 0.0, w, h),
        own_alpha,
    );
    scene.set_stroke(Stroke::new(border_width));
    scene.stroke_path(border_path);
    if shaped {
        scene.reset_paint_transform();
    }
}

/// 0.6.11 (P13): the node's state layer -- the color of the hover, pressed or focus layer in
/// force, at the opacity it has faded to -- over its own fill and border, inside its shape (the
/// rounded or concave corners of the box). Nothing is drawn while no layer shows.
fn draw_state_layer(
    node: &engine_core::Node,
    id: NodeId,
    w: f64,
    h: f64,
    composed: Affine,
    scene: &mut Scene,
    geometry: &mut GeometryCache,
) {
    let Some(color) = node
        .paint
        .state_layer
        .as_deref()
        .and_then(engine_core::StateLayer::visible)
    else {
        return;
    };
    scene.set_transform(composed);
    scene.set_paint(color);
    if node.paint.corner_radii_override.is_none()
        && node.paint.corner_radius.current <= 0.0
        && !node.paint.corner_concave.contains(&true)
    {
        scene.fill_rect(&Rect::new(0.0, 0.0, w, h));
        return;
    }
    scene.fill_path(box_path(node, id, w, h, geometry));
}

/// The parts of a node's box, each a top, a bottom, a left and a right in its own coordinates,
/// that a partial redraw's `damage` (rects in the scene's pixels, as `composed` maps to) can
/// change: what the scene would clip to anyway, so a line wholly outside all of them, or a run
/// of it beside all of them, need not be put in the scene. Parts that overlap in rows and in
/// columns are one (R1b: not their hull: a scroll damages a strip at one end and a scrollbar's
/// thumb in the middle, and the lines between are left out; R1d: a column strip at the left edge
/// and a bar at the right are two, not the whole width). The whole box (`0..h` by `0..w`, which
/// is what its clip shows) when there is no damage list (a full redraw) or the answer is in
/// doubt: a transform that turns, flips or skews, an empty or not finite list, or damage that
/// does not reach the box's rows; a transform that mirrors keeps the whole width. A couple of
/// pixels of slack stand for the rounding of the rects; the text painter adds a line's height on
/// each side for what overhangs a line box.
fn damaged_rows(
    damage: Option<&[Rect]>,
    composed: Affine,
    w: f64,
    h: f64,
) -> Vec<(f64, f64, f64, f64)> {
    let whole = vec![(0.0, h, 0.0, w)];
    let Some(rects) = damage.filter(|r| !r.is_empty()) else {
        return whole;
    };
    let [a, b, c, d, e, f] = composed.as_coeffs();
    if !(d > 0.0 && d.is_finite() && f.is_finite() && b == 0.0 && c == 0.0 && a.is_finite()) {
        return whole;
    }
    // Sideways only for a plain scale and offset: a mirrored node keeps whole rows.
    let sideways = a > 0.0 && e.is_finite();
    let mut spans: Vec<(f64, f64, f64, f64)> = Vec::with_capacity(rects.len());
    for rect in rects {
        if !(rect.y0.is_finite() && rect.y1.is_finite()) {
            return whole;
        }
        let (lo, hi) = (
            ((rect.y0 - f) / d - 2.0).max(0.0),
            ((rect.y1 - f) / d + 2.0).min(h),
        );
        let (left, right) = if sideways {
            (
                ((rect.x0 - e) / a - 2.0).max(0.0),
                ((rect.x1 - e) / a + 2.0).min(w),
            )
        } else {
            (0.0, w)
        };
        if lo < hi && left <= right {
            spans.push((lo, hi, left, right));
        }
    }
    let mut merged: Vec<(f64, f64, f64, f64)> = Vec::with_capacity(spans.len());
    for mut span in spans {
        // Joined with every part it overlaps (a union can reach another: repeat).
        while let Some(at) = merged
            .iter()
            .position(|m| span.0 <= m.1 && m.0 <= span.1 && span.2 <= m.3 && m.2 <= span.3)
        {
            let m = merged.swap_remove(at);
            span = (
                span.0.min(m.0),
                span.1.max(m.1),
                span.2.min(m.2),
                span.3.max(m.3),
            );
        }
        merged.push(span);
    }
    merged.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.2.total_cmp(&b.2)));
    if merged.is_empty() { whole } else { merged }
}

/// A node's own paint -- shadows, then what its kind draws -- in its own
/// coordinates under `composed`.
#[allow(clippy::too_many_arguments)]
fn draw_own(
    tree: &Tree,
    id: NodeId,
    node: &engine_core::Node,
    w: f64,
    h: f64,
    composed: Affine,
    scene: &mut Scene,
    resources: &mut Resources,
    text: &mut TextRenderer,
    geometry: &mut GeometryCache,
    damage: Option<&[Rect]>,
) {
    let own_alpha = 1.0;
    scene.set_transform(composed);

    // A path's geometry in node-local pixels, fitted into its content box; its shadows and its
    // own paint both use it, so it is built once.
    let path_geometry = match &node.kind {
        NodeKind::Path(state) => {
            // 0.5.1 (#53): the view box fits the content box, inside the padding.
            let content = content_box(tree, id, w, h);
            let (fill, stroke) = state.geometry(content.w, content.h);
            Some((content, fill, stroke))
        }
        _ => None,
    };

    // M95: the `shadows` list, CSS `box-shadow`'s model -- each is the
    // node's own rounded box, offset, grown by `spread` (its corners too),
    // and blurred; the first listed paints on top, so the list paints in
    // reverse. A node with differing corner radii shadows with their mean,
    // the blurred rounded rect taking one radius. 0.6.12: a path node shadows its path
    // instead of its box (`paint_path_shadow`).
    let shadows = &node.paint.shadows.current.0;
    if !shadows.is_empty() {
        let radius = match &node.paint.corner_radii_override {
            Some(radii) => radii.current.0.iter().sum::<f64>() / 4.0,
            None => node.paint.corner_radius.current,
        };
        for shadow in shadows.iter().rev() {
            if shadow.color.components[3] <= 0.0 {
                continue;
            }
            if let (Some((content, fill, stroke)), NodeKind::Path(state)) =
                (&path_geometry, &node.kind)
            {
                paint_path_shadow(
                    scene,
                    composed * Affine::translate((content.x, content.y)),
                    shadow,
                    PathSilhouette::of(node, &state.stroke_style, fill, stroke),
                    own_alpha,
                );
                continue;
            }
            let rect = Rect::new(
                shadow.offset_x - shadow.spread,
                shadow.offset_y - shadow.spread,
                w + shadow.offset_x + shadow.spread,
                h + shadow.offset_y + shadow.spread,
            );
            let shadow_radius = (radius + shadow.spread).max(0.0);
            scene.set_paint(with_opacity(shadow.color, own_alpha));
            if shadow.blur > 0.0 {
                scene.fill_blurred_rounded_rect(
                    &rect,
                    shadow_radius as f32,
                    blur_to_std_dev(shadow.blur as f32),
                );
            } else {
                scene.fill_path(&RoundedRect::from_rect(rect, shadow_radius).to_path(0.1));
            }
        }
    }

    match &node.kind {
        // 0.5.0 M5: a `Container` -- a window's root -- takes a box's paint
        // properties too; it painted nothing before, so a root's fill never
        // showed.
        NodeKind::Rect | NodeKind::Container => {
            fill_box(node, id, w, h, geometry, scene, own_alpha);
            stroke_box(node, id, w, h, geometry, scene, own_alpha);
        }
        NodeKind::Text(state) => {
            // 0.6.11: a text with no fill of its own paints in the scheme's `on_surface`, and
            // its selection in `primary` at 30%.
            let scheme = tree.scheme_colors();
            let (base, selection_fill) = if node.paint.scheme_fill {
                (
                    scheme.text(),
                    Some(with_opacity(scheme.selection(), own_alpha)),
                )
            } else {
                (node.paint.background.current, None)
            };
            let color = with_opacity(base, own_alpha);
            // 0.5.1 (#44): the node's padding insets its glyphs. taffy sizes
            // the node padding-included, so the text lays out in what's
            // left; before, it drew at the node's corner across its full
            // width, and the padding was reserved but never used.
            let padding = tree.layout(id).padding;
            // 0.5.4 (#129): a gradient `fill` paints the glyphs, across the text's own extent.
            let gradient = node.paint.gradient.as_ref().map(|g| &g.current);
            text.draw_painted(
                scene,
                resources,
                state,
                TextPlacement {
                    x: f64::from(padding.left),
                    y: f64::from(padding.top),
                    max_width: (w as f32 - padding.left - padding.right).max(0.0),
                    color,
                    box_height: Some((h as f32 - padding.top - padding.bottom).max(0.0)),
                },
                id,
                gradient,
                selection_fill,
            );
            // 0.5.1 (#45): a text node's `stroke_*` and `corner_radius`
            // paint a border around its box; its `fill` is the glyph color.
            stroke_box(node, id, w, h, geometry, scene, own_alpha);
        }
        // M15 Phase 1 (§5, §16.7): unlike `NodeKind::Text` (a plain
        // label with no visible box, `background` repurposed as the
        // glyph color), a real `TextField` is a genuinely boxed input
        // -- `background` paints its own real fill first (the same
        // `RoundedRect` fill every other boxed `NodeKind` uses), and
        // `draw_field` paints its content/caret/selection on top in
        // `state.text_tint` (below).
        NodeKind::TextField(state) => {
            let radius = node.paint.corner_radius.current;
            fill_box(node, id, w, h, geometry, scene, own_alpha);
            // M38 Phase 7 (§5, §8): a real, previously-uncached fill --
            // direct grep before this phase found this arm still built
            // a fresh `RoundedRect::to_path` every frame, despite M38
            // Phase 1's own completion note claiming otherwise (a real,
            // honest correction: that claim was wrong, caught here by
            // checking the actual current source rather than trusting
            // the prior write-up). Routed through `geometry` now, the
            // same real cache `Rect`/`Terminal` already use -- also
            // reused directly below for this same node's
            // own real clip layer, since both need the identical path.

            // M20 Phase 2 (§7.1, §7.3): the real resolved color comes
            // from `state.text_tint` -- plain dark by default
            // (byte-for-byte the old hardcoded literal), or whatever
            // the text input's `fill` sets.
            // 0.6.11: with no color of its own the field paints in its window's scheme.
            let scheme = tree.scheme_colors();
            let base = if state.tint_scheme {
                scheme.text()
            } else {
                state.text_tint.current
            };
            let text_color = with_opacity(base, own_alpha);
            // M38 Phase 7 (§5, §8): a real, genuinely overflowing
            // `multiline` field now clips its own painted content to
            // its own box and shifts it up by `scroll_offset` -- a
            // real, previously-existing gap (confirmed by direct read
            // before this phase: no clip layer existed here at all,
            // so overflowing text simply painted past the node's own
            // bounds). Single-line fields never set `scroll_offset`
            // (`Tree::scroll_text_field_caret_into_view`'s own real
            // multiline-only guard), so `y` stays `0.0` for them,
            // byte-for-byte unchanged. Clipping only when `multiline`
            // (not universally): a single-line field's own real
            // horizontal overflow behavior is unaffected, a real,
            // deliberate v1 scope match to this phase's own "Code
            // Editor" title, not a general text-overflow feature.
            // M39 Phase 1 (§5, §8): `horizontal_scroll_offset`'s own
            // real paint-time shift, the identical real mechanism
            // `scroll_offset`'s own `y` shift just above already
            // establishes -- `0.0` for every field that never sets it
            // (every single-line field, and every multiline field
            // whose own longest real line still fits the box).
            // 0.5.1 (#53): inside the node's padding.
            let content = content_box(tree, id, w, h);
            let text_at = TextPlacement {
                x: content.x - state.horizontal_scroll_offset.current,
                y: content.y - state.scroll_offset.current,
                max_width: content.w as f32,
                color: text_color,
                box_height: Some(content.h as f32),
            };
            let show_caret = tree.focused() == Some(id);
            let mut colors = if state.tint_scheme {
                FieldColors::from_scheme(state, scheme, own_alpha)
            } else {
                FieldColors::from_tint(state, text_color)
            };
            // Inline images are cut to the node's box, also in an input that does not clip.
            colors.images = InlineImagePaint {
                opacity: own_alpha as f32,
                clip: Some(Rect::new(0.0, 0.0, w, h)),
            };
            // 0.6.17: the fills behind the caret's line (while focused) and behind the lines the
            // app named, full width, under the selection and the text, clipped to the box. An
            // input with neither paints, and shapes, nothing here.
            let line_fills = text.field_line_fills(id, state, text_at, show_caret);
            if !line_fills.is_empty() {
                let clip = geometry.rounded_rect_fill(id, w, h, radius);
                scene.push_layer(Some(clip), None, None, None, None);
                for (y, height, fill) in line_fills {
                    scene.set_paint(with_opacity(fill, own_alpha));
                    scene.fill_rect(&Rect::new(0.0, y, w, y + height));
                }
                scene.pop_layer();
            }
            // #285: a single-line input that does not wrap is clipped to its box too.
            if state.clips() {
                let clip = geometry.rounded_rect_fill(id, w, h, radius);
                scene.push_layer(Some(clip), None, None, None, None);
                // The clip is the node's box, narrowed in a partial redraw to the rows the damage
                // reaches: lines wholly outside it are not painted.
                let rows = damaged_rows(damage, composed, w, h);
                text.draw_field_clipped(
                    scene,
                    resources,
                    state,
                    text_at,
                    show_caret,
                    id,
                    colors,
                    Some(&rows),
                );
                scene.pop_layer();
            } else {
                text.draw_field_with(scene, resources, state, text_at, show_caret, id, colors);
            }
            stroke_box(node, id, w, h, geometry, scene, own_alpha);
        }
        // M30 Phase 9 Step 4 (§5, §8, §10): a real terminal's own cell
        // grid -- `background` paints the real box fill first (the
        // same `RoundedRect` fill `TextField`'s own arm just above
        // already establishes), then `draw_terminal` paints every real
        // cell's own background/glyph on top, plus the caret, in a
        // fixed color (`engine-render` has no design system to resolve
        // one from, §4).
        NodeKind::Terminal(state) => {
            fill_box(node, id, w, h, geometry, scene, own_alpha);

            let scheme = tree.scheme_colors();
            let palette = state.palette.resolve(scheme);
            // 0.5.1 (#53): the cell grid starts inside the node's padding.
            let content = content_box(tree, id, w, h);
            text.draw_terminal_with(
                scene,
                resources,
                state,
                TextPlacement {
                    x: content.x,
                    y: content.y,
                    max_width: content.w as f32,
                    color: with_opacity(palette.foreground, own_alpha),
                    box_height: None,
                },
                tree.focused() == Some(id),
                id,
                &palette,
            );
            stroke_box(node, id, w, h, geometry, scene, own_alpha);
        }
        // A `VirtualList` container paints only its box -- it exists
        // purely to give `taffy` something to lay its (windowed) children
        // out against; the recursive walk
        // below already only ever sees `VirtualListState::materialized`'s
        // small real subset, never `item_count`, with zero changes
        // needed here (§14 step 15, §11.7).
        // M36 Phase 1 (§5, §7, §11.7): `ScrollView` paints no content of
        // its own, like `VirtualList` (just its box, 0.5.1) -- its one real
        // child's own absolute position is already baked into `layout_
        // style` by `Tree::sync_scroll_view_layouts`, so the ordinary
        // recursive walk below (composed transform only, no extra
        // paint-time offset) already paints it in the right place; the
        // unconditional clip below is this kind's only other real
        // paint-time behavior.
        NodeKind::VirtualList(_) | NodeKind::ScrollView(_) => {
            // 0.5.1 (#45): their own background and border, under the
            // children (which `enter` clips to the same rounded box).
            fill_box(node, id, w, h, geometry, scene, own_alpha);
            stroke_box(node, id, w, h, geometry, scene, own_alpha);
        }
        // M5 Phase 3 (§11.10, §11.11): replays `state.commands`, already
        // resolved ahead of time by `engine-py`'s `draw` callback
        // (`canvas.rs`'s own module doc comment) -- every coordinate is
        // node-local, drawn under the same `composed` transform as
        // every other `NodeKind`, with zero special-casing beyond this
        // one match arm.
        // M25 Phase 2 (§5, §6): every real `DrawCommand`'s own color
        // now compounds with `own_alpha` -- a real,
        // previously-missing gap (confirmed via direct read: this arm
        // painted every command's own raw color, the only real
        // `NodeKind` arm in this whole match that never touched the
        // node's own universal opacity at all).
        NodeKind::Canvas(state) => {
            fill_box(node, id, w, h, geometry, scene, own_alpha);
            // 0.5.1 (#53): painter coordinates start at the padding.
            let content = content_box(tree, id, w, h);
            scene.set_transform(composed * Affine::translate((content.x, content.y)));
            for command in &state.commands {
                match command {
                    DrawCommand::FillRect {
                        x,
                        y,
                        width,
                        height,
                        color,
                        gradient,
                    } => {
                        let rect = Rect::new(*x, *y, x + width, y + height);
                        let shaped =
                            set_shape_paint(scene, *color, gradient.as_ref(), rect, own_alpha);
                        scene.fill_path(&rect.to_path(0.1));
                        if shaped {
                            scene.reset_paint_transform();
                        }
                    }
                    DrawCommand::FillCircle {
                        cx,
                        cy,
                        radius,
                        color,
                        gradient,
                    } => {
                        let bounds = Rect::new(cx - radius, cy - radius, cx + radius, cy + radius);
                        let shaped =
                            set_shape_paint(scene, *color, gradient.as_ref(), bounds, own_alpha);
                        scene.fill_path(&Circle::new((*cx, *cy), *radius).to_path(0.1));
                        if shaped {
                            scene.reset_paint_transform();
                        }
                    }
                    DrawCommand::StrokePath {
                        path,
                        color,
                        width,
                        gradient,
                    } => {
                        let bounds = path.bounding_box();
                        let shaped =
                            set_shape_paint(scene, *color, gradient.as_ref(), bounds, own_alpha);
                        scene.set_stroke(Stroke::new(*width));
                        scene.stroke_path(path);
                        if shaped {
                            scene.reset_paint_transform();
                        }
                    }
                }
            }
            scene.set_transform(composed);
            stroke_box(node, id, w, h, geometry, scene, own_alpha);
        }
        // M22 Phase 1 (§5): an image is an externally owned GPU texture
        // (`image_cache` has why -- the renderer doesn't take CPU pixel
        // data), bound under `id`'s `TextureId` in the `TextureBindings`
        // `FrameRenderer::render`/`render_into` pass on;
        // `sync_image_textures`, run before rendering each frame,
        // guarantees the binding. 0.4.0 M2:
        // `vello_gpu` draws it as an `ImageSource::ExternalTexture` paint
        // over a filled rect -- `source_region` is the part of the image
        // shown (all of it, or `cover`'s crop), and `transform` maps its
        // texels onto the node box. The paint has no opacity of its own,
        // so an opacity layer wraps it, skipped when fully transparent.
        // 0.5.4 (#141): an SVG document, painted as one retained scene:
        // fitted into the content box (`xMidYMid meet`) and clipped to it,
        // under the box's own background and border like an image.
        NodeKind::Svg(state) => {
            fill_box(node, id, w, h, geometry, scene, own_alpha);
            let content = content_box(tree, id, w, h);
            let rounded = node.paint.corner_radius.current > 0.0
                || node.paint.corner_radii_override.is_some();
            if rounded {
                scene.push_layer(
                    Some(box_path(node, id, w, h, geometry)),
                    None,
                    None,
                    None,
                    None,
                );
            }
            if content.w > 0.0 && content.h > 0.0 && own_alpha > 0.0 {
                let clip = Rect::new(
                    content.x,
                    content.y,
                    content.x + content.w,
                    content.y + content.h,
                )
                .to_path(0.1);
                let opacity = (own_alpha < 1.0).then_some(own_alpha as f32);
                scene.push_layer(Some(&clip), None, opacity, None, None);
                let base = composed
                    * Affine::translate((content.x, content.y))
                    * state.document.fit(content.w, content.h);
                paint_svg_group(&state.document.root, base, scene);
                scene.pop_layer();
            }
            if rounded {
                scene.pop_layer();
            }
            scene.set_transform(composed);
            stroke_box(node, id, w, h, geometry, scene, own_alpha);
        }
        NodeKind::Image(state) => {
            // 0.5.1 (#45): a background behind the image (it shows through
            // transparent pixels and letterbox bars), the image clipped to
            // the rounded box, and a border on top.
            fill_box(node, id, w, h, geometry, scene, own_alpha);
            let rounded = node.paint.corner_radius.current > 0.0
                || node.paint.corner_radii_override.is_some();
            if rounded {
                scene.push_layer(
                    Some(box_path(node, id, w, h, geometry)),
                    None,
                    None,
                    None,
                    None,
                );
            }
            let img_width = state.image.width;
            let img_height = state.image.height;
            let node_opacity = own_alpha;
            // An image too large to upload has no texture to draw.
            let fits = img_width <= image_cache::MAX_IMAGE_DIMENSION
                && img_height <= image_cache::MAX_IMAGE_DIMENSION;
            if img_width > 0 && img_height > 0 && fits && node_opacity > 0.0 {
                // 0.5.1 (#53): fitted into the content box (inside the padding).
                let content = content_box(tree, id, w, h);
                let (source_region, transform) = image_sample_rect(
                    content.w,
                    content.h,
                    img_width,
                    img_height,
                    state.content_fit,
                );
                let transform = Affine::translate((content.x, content.y)) * transform;
                // The texture is an image paint: `transform` maps the
                // source region's texels to the node box, as the paint
                // transform, and the fill covers the region's image there.
                let region = peniko::kurbo::Rect::new(
                    0.0,
                    0.0,
                    f64::from(source_region.x1 - source_region.x0),
                    f64::from(source_region.y1 - source_region.y0),
                );
                scene.push_layer(None, None, Some(node_opacity as f32), None, None);
                scene.set_paint(vello_common::paint::Image {
                    image: vello_common::paint::ImageSource::external_texture(
                        image_cache::texture_id_for(id),
                        texture_region(source_region, img_width, img_height),
                        true,
                    ),
                    sampler: image_sampler(state.sampling),
                });
                scene.set_paint_transform(transform);
                scene.fill_rect(&transform.transform_rect_bbox(region));
                scene.reset_paint_transform();
                scene.pop_layer();
            }
            if rounded {
                scene.pop_layer();
            }
            stroke_box(node, id, w, h, geometry, scene, own_alpha);
        }
        // M95 (D4): any vector path, in node-local pixels once fitted
        // into the view box. The fill is the whole path; the stroke is
        // the trimmed outline, centered on the path as in SVG, with round
        // caps and joins unless `stroke_cap`, `stroke_join`, `stroke_miter_limit`
        // and `stroke_dash` say otherwise (0.6.12), and its width stays in
        // pixels however the view box scales the path.
        NodeKind::Path(state) => {
            let Some((content, fill, stroke)) = &path_geometry else {
                return;
            };
            scene.set_transform(composed * Affine::translate((content.x, content.y)));
            let fill_color = node.paint.background.current;
            let fill_gradient = node.paint.gradient.as_ref().map(|g| &g.current);
            if fill_gradient.is_some() || fill_color.components[3] > 0.0 {
                let shaped = set_shape_paint(
                    scene,
                    fill_color,
                    fill_gradient,
                    fill.bounding_box(),
                    own_alpha,
                );
                scene.fill_path(fill);
                if shaped {
                    scene.reset_paint_transform();
                }
            }
            let stroke_width = node.paint.border_width.current;
            if stroke_width > 0.0 && !stroke.elements().is_empty() {
                let shaped = set_shape_paint(
                    scene,
                    node.paint.border_color.current,
                    node.paint.border_gradient.as_deref(),
                    stroke.bounding_box(),
                    own_alpha,
                );
                scene.set_stroke(state.stroke_style.stroke(stroke_width));
                scene.stroke_path(stroke);
                if shaped {
                    scene.reset_paint_transform();
                }
            }
            scene.set_transform(composed);
        }
    }
}

/// What a path node's shadow is cast by: the shape it paints.
struct PathSilhouette<'a> {
    /// The filled path, when the node fills (a color with alpha, or a gradient).
    fill: Option<&'a BezPath>,
    /// The trimmed stroke outline and its width, when the node strokes.
    stroke: Option<(&'a BezPath, f64)>,
    /// The caps, joins and dashes the stroke is drawn with.
    style: &'a engine_core::StrokeStyle,
}

impl<'a> PathSilhouette<'a> {
    /// A node that paints neither fill nor stroke still casts the shadow of its filled path,
    /// as a box with no fill casts its box's.
    fn of(
        node: &engine_core::Node,
        style: &'a engine_core::StrokeStyle,
        fill: &'a BezPath,
        stroke: &'a BezPath,
    ) -> Self {
        let filled =
            node.paint.gradient.is_some() || node.paint.background.current.components[3] > 0.0;
        let width = node.paint.border_width.current;
        let stroked = width > 0.0 && !stroke.elements().is_empty();
        Self {
            fill: (filled || !stroked).then_some(fill),
            stroke: stroked.then_some((stroke, width)),
            style,
        }
    }
}

/// 0.6.12: one entry of a path node's `shadows`: the silhouette of what the node paints (the
/// filled path under the non-zero rule, so holes stay holes, and the trimmed stroke), offset by
/// `(dx, dy)`, grown by `spread` and blurred by the same standard deviation as a box's shadow
/// (`blur / 2`). `at` is the node-local origin of the path's pixels.
///
/// A positive `spread` adds a round-joined stroke of `2 * spread` to the filled outline and widens
/// the stroke part by as much; a negative one cuts the same band out of the fill (and narrows the
/// stroke part), so a hole grows and a solid shrinks. The whole is drawn in its own layer, which
/// the blur then filters; the layer's clip bounds the work to the silhouette and what the blur
/// reaches.
fn paint_path_shadow(
    scene: &mut Scene,
    at: Affine,
    shadow: &engine_core::Shadow,
    silhouette: PathSilhouette<'_>,
    own_alpha: f64,
) {
    let spread = shadow.spread;
    let std_dev = if shadow.blur > 0.0 {
        blur_to_std_dev(shadow.blur as f32)
    } else {
        0.0
    };
    let mut extent: Option<Rect> = None;
    let mut grow = |bounds: Rect, by: f64| {
        let bounds = bounds.inflate(by, by);
        extent = Some(extent.map_or(bounds, |e| e.union(bounds)));
    };
    let reach = f64::from(std_dev) * 3.0 + 1.0;
    if let Some(fill) = silhouette.fill {
        grow(fill.bounding_box(), spread.max(0.0) + reach);
    }
    if let Some((stroke, width)) = silhouette.stroke {
        grow(
            stroke.bounding_box(),
            (silhouette.style.reach(width) + spread).max(0.0) + reach,
        );
    }
    let Some(extent) = extent else { return };
    let clip = extent.to_path(0.1);
    let filter = (std_dev > 0.0).then(|| {
        vello_common::filter_effects::Filter::from_function(
            vello_common::filter_effects::FilterFunction::Blur { radius: std_dev },
        )
    });
    scene.set_transform(at * Affine::translate((shadow.offset_x, shadow.offset_y)));
    scene.push_layer(Some(&clip), None, None, None, filter);
    scene.set_paint(with_opacity(shadow.color, own_alpha));
    if let Some(fill) = silhouette.fill {
        scene.fill_path(fill);
        if spread != 0.0 {
            let band = Stroke::new(spread.abs() * 2.0)
                .with_caps(peniko::kurbo::Cap::Round)
                .with_join(peniko::kurbo::Join::Round);
            if spread > 0.0 {
                scene.set_stroke(band);
                scene.stroke_path(fill);
            } else {
                scene.push_layer(
                    None,
                    Some(peniko::BlendMode::new(
                        peniko::Mix::Normal,
                        peniko::Compose::DestOut,
                    )),
                    None,
                    None,
                    None,
                );
                scene.set_stroke(band);
                scene.stroke_path(fill);
                scene.pop_layer();
            }
        }
    }
    if let Some((stroke, width)) = silhouette.stroke {
        let width = width + spread * 2.0;
        if width > 0.0 {
            scene.set_stroke(silhouette.style.stroke(width));
            scene.stroke_path(stroke);
        }
    }
    scene.pop_layer();
    scene.set_transform(at);
}

/// How every image and texture is sampled: bilinear, extended by *reflecting*.
/// The renderer's bilinear sampler (`external_bilinear_sample`) takes its
/// coordinates after `Pad` has clamped them to the last texel's index, then
/// moves them half a texel back to find the texel centers, so the last
/// column and row always blend with their neighbors (a 4x1 red, green, blue,
/// white image ended in a 50/50 mix of white and blue). Reflecting leaves a
/// coordinate inside the image as it is, so the edge is exact; every image
/// is drawn only over its own rectangle, so no coordinate is ever outside it.
/// (#148; remove once vello fixes `Pad`.)
///
/// 0.6.12 (P9): an image node's `image_sampling` picks the quality (`Low` is the nearest texel,
/// `High` bicubic); everything else is drawn bilinear.
fn image_sampler(sampling: engine_core::ImageSampling) -> peniko::ImageSampler {
    peniko::ImageSampler {
        x_extend: peniko::Extend::Reflect,
        y_extend: peniko::Extend::Reflect,
        quality: match sampling {
            engine_core::ImageSampling::Linear => peniko::ImageQuality::Medium,
            engine_core::ImageSampling::Nearest => peniko::ImageQuality::Low,
            engine_core::ImageSampling::Cubic => peniko::ImageQuality::High,
        },
        ..Default::default()
    }
}

/// Paints an SVG group and everything under it. `parent` is the transform
/// the group's own transform composes onto.
fn paint_svg_group(group: &engine_core::SvgGroup, parent: Affine, scene: &mut Scene) {
    use engine_core::SvgNode;
    let here = parent * group.transform;
    scene.set_transform(here);
    // A clip inside a clip is one more layer; the outermost goes first.
    let mut clips = Vec::new();
    let mut next = group.clip.as_ref();
    while let Some(clip) = next {
        clips.push(clip);
        next = clip.parent.as_deref();
    }
    let opacity = (group.opacity < 1.0).then_some(group.opacity);
    let filter = group.blur.map(|radius| {
        vello_common::filter_effects::Filter::from_function(
            vello_common::filter_effects::FilterFunction::Blur { radius },
        )
    });
    let effect = opacity.is_some() || filter.is_some();
    let mut layers = 0;
    for (i, clip) in clips.iter().rev().enumerate() {
        scene.set_fill_rule(if clip.even_odd {
            peniko::Fill::EvenOdd
        } else {
            peniko::Fill::NonZero
        });
        // The opacity and the blur ride on the innermost layer.
        let last = i + 1 == clips.len();
        scene.push_layer(
            Some(&clip.path),
            None,
            if last { opacity } else { None },
            None,
            if last { filter.clone() } else { None },
        );
        layers += 1;
    }
    scene.set_fill_rule(peniko::Fill::NonZero);
    if clips.is_empty() && effect {
        scene.push_layer(None, None, opacity, None, filter);
        layers += 1;
    }
    if let Some(shadow) = &group.shadow {
        let at = here * Affine::translate((shadow.dx, shadow.dy));
        scene.set_transform(at);
        let blur = shadow.blur.map(|radius| {
            vello_common::filter_effects::Filter::from_function(
                vello_common::filter_effects::FilterFunction::Blur { radius },
            )
        });
        let blurred = blur.is_some();
        if blurred {
            scene.push_layer(None, None, None, None, blur);
        }
        paint_svg_group(&shadow.root, at, scene);
        if blurred {
            scene.pop_layer();
        }
        scene.set_transform(here);
    }
    for child in &group.children {
        match child {
            SvgNode::Group(g) => paint_svg_group(g, here, scene),
            SvgNode::Image(image) => {
                scene.set_transform(here);
                paint_svg_image(image, scene);
            }
            SvgNode::Path(p) => {
                scene.set_transform(here);
                let fill = |scene: &mut Scene| {
                    let Some(fill) = &p.fill else { return };
                    let rule = if fill.even_odd {
                        peniko::Fill::EvenOdd
                    } else {
                        peniko::Fill::NonZero
                    };
                    paint_svg_shape(&fill.paint, &p.path, rule, here, scene, |scene| {
                        scene.set_fill_rule(rule);
                        scene.fill_path(&p.path);
                        scene.set_fill_rule(peniko::Fill::NonZero);
                    });
                };
                let stroke = |scene: &mut Scene| {
                    let Some(stroke) = &p.stroke else { return };
                    // A pattern needs the stroke as an outline to clip to.
                    let outline =
                        matches!(stroke.paint, engine_core::SvgPaint::Pattern(_)).then(|| {
                            peniko::kurbo::stroke(
                                p.path.iter(),
                                &stroke.stroke,
                                &peniko::kurbo::StrokeOpts::default(),
                                0.25,
                            )
                        });
                    paint_svg_shape(
                        &stroke.paint,
                        outline.as_ref().unwrap_or(&p.path),
                        peniko::Fill::NonZero,
                        here,
                        scene,
                        |scene| {
                            scene.set_stroke(stroke.stroke.clone());
                            scene.stroke_path(&p.path);
                        },
                    );
                };
                if p.stroke_first {
                    stroke(scene);
                    fill(scene);
                } else {
                    fill(scene);
                    stroke(scene);
                }
            }
        }
    }
    if let Some(mask) = &group.mask {
        paint_svg_mask(mask, here, scene);
    }
    for _ in 0..layers {
        scene.pop_layer();
    }
    scene.set_transform(here);
}

/// A raster image the caller decoded, scaled into its box at the origin.
fn paint_svg_image(image: &engine_core::SvgImage, scene: &mut Scene) {
    let (bw, bh) = (image.bitmap.image.width, image.bitmap.image.height);
    // `MAX_IMAGE_DIMENSION` is below a `u16`; a larger one was never uploaded.
    if bw == 0
        || bh == 0
        || bw > image_cache::MAX_IMAGE_DIMENSION
        || bh > image_cache::MAX_IMAGE_DIMENSION
        || image.width <= 0.0
        || image.height <= 0.0
    {
        return;
    }
    let source = vello_common::paint::ImageSource::external_texture(
        image_cache::svg_texture_id(image.bitmap.id),
        vello_common::paint::TextureRegion::Full,
        true,
    );
    scene.set_paint(vello_common::paint::Image {
        image: source,
        sampler: image_sampler(engine_core::ImageSampling::Linear),
    });
    scene.set_paint_transform(Affine::scale_non_uniform(
        image.width / f64::from(bw),
        image.height / f64::from(bh),
    ));
    scene.fill_rect(&Rect::new(0.0, 0.0, image.width, image.height));
    scene.reset_paint_transform();
}

/// Masks what the current layer holds: the mask's shapes (whose alpha is the
/// mask) are drawn over it with `DestIn`, which keeps the layer only where
/// they are. Outside the mask's rectangle nothing is drawn, so nothing is
/// kept. The renderer has no mask layer, so this stands in for one.
fn paint_svg_mask(mask: &engine_core::SvgMask, here: Affine, scene: &mut Scene) {
    scene.set_transform(here);
    scene.push_layer(
        None,
        Some(peniko::BlendMode::new(
            peniko::Mix::Normal,
            peniko::Compose::DestIn,
        )),
        None,
        None,
        None,
    );
    let rect = mask.rect.to_path(0.1);
    scene.push_layer(Some(&rect), None, None, None, None);
    paint_svg_group(&mask.root, here, scene);
    if let Some(inner) = &mask.mask {
        paint_svg_mask(inner, here, scene);
    }
    scene.pop_layer();
    scene.pop_layer();
    scene.set_transform(here);
}

/// Paints one shape's fill or stroke with `paint`. A color or a gradient
/// is set as the scene's paint and `draw` fills or strokes with it; a
/// pattern is drawn in tiles, clipped to `region` (the fill, or the
/// stroke's outline).
fn paint_svg_shape(
    paint: &engine_core::SvgPaint,
    region: &BezPath,
    rule: peniko::Fill,
    here: Affine,
    scene: &mut Scene,
    draw: impl FnOnce(&mut Scene),
) {
    use engine_core::SvgPaint;
    // Past this many tiles a pattern is skipped: it would be a haze.
    const MAX_TILES: i64 = 2500;
    match paint {
        SvgPaint::Color(c) => {
            scene.set_paint(*c);
            draw(scene);
        }
        SvgPaint::Gradient(g, t) => {
            scene.set_paint(g.clone());
            scene.set_paint_transform(*t);
            draw(scene);
            scene.reset_paint_transform();
        }
        SvgPaint::Pattern(pattern) => {
            let (w, h) = (pattern.rect.width(), pattern.rect.height());
            if w <= 0.0 || h <= 0.0 {
                return;
            }
            // The region's box in the pattern's own space bounds the tiles.
            // `region` is in the shape's own space, which `pattern.transform` maps
            // the pattern's space into; `here` is applied by the scene.
            let to_pattern = pattern.transform.inverse();
            let bounds = to_pattern.transform_rect_bbox(region.bounding_box());
            let first_x = ((bounds.x0 - pattern.rect.x0) / w).floor() as i64;
            let last_x = ((bounds.x1 - pattern.rect.x0) / w).ceil() as i64;
            let first_y = ((bounds.y0 - pattern.rect.y0) / h).floor() as i64;
            let last_y = ((bounds.y1 - pattern.rect.y0) / h).ceil() as i64;
            if (last_x - first_x).saturating_mul(last_y - first_y) > MAX_TILES {
                return;
            }
            scene.set_fill_rule(rule);
            scene.push_layer(Some(region), None, None, None, None);
            scene.set_fill_rule(peniko::Fill::NonZero);
            let tile_clip = Rect::new(0.0, 0.0, w, h).to_path(0.1);
            for j in first_y..last_y {
                for i in first_x..last_x {
                    let tile = here
                        * pattern.transform
                        * Affine::translate((
                            pattern.rect.x0 + i as f64 * w,
                            pattern.rect.y0 + j as f64 * h,
                        ));
                    scene.set_transform(tile);
                    scene.push_layer(Some(&tile_clip), None, None, None, None);
                    paint_svg_group(&pattern.root, tile, scene);
                    scene.pop_layer();
                }
            }
            scene.pop_layer();
            scene.set_transform(here);
        }
    }
}

/// A scroll view's or a virtual list's scrollbars (M38 Phase 6, M47; 0.6.11:
/// one painter for both, `Scroller`): the track if `scrollbar_track_fill`
/// sets one, then the thumb of each axis whose bar shows
/// (`Tree::scroll_thumbs`, the geometry hit-testing, dragging and damage read
/// too, so paint and input can never drift), then the arrow buttons if
/// `scrollbar_arrows` asks for them. The thumb is painted in `scrollbar_fill`
/// (or `_hover`, `_drag`), else the default color, at the opacity its
/// emphasis has (rest, hover or drag, in between while it fades) and how
/// visible the bar is (`scrollbar_show` `auto_hide`). Uncached (no
/// `GeometryCache` entry): the thumb's own position changes on every real
/// scroll tick, and it is a genuinely small shape.
fn paint_scrollbars(
    tree: &Tree,
    view: NodeId,
    scroller: &dyn Scroller,
    composed: Affine,
    scene: &mut Scene,
) {
    let Some(thumbs) = tree.scroll_thumbs(view) else {
        return;
    };
    let (m, bar) = (scroller.metrics(), scroller.bar());
    // The spec's thumb is the role color (`on_surface_variant` of the window's scheme),
    // opaque, shown at its opacity; the legacy bar's default carries its own alpha.
    let role = tree.scheme_colors().scrollbar_thumb();
    let default = if scroller.defaults().is_spec() {
        role
    } else {
        role.multiply_alpha(ONE_AXIS_THUMB_ALPHA)
    };
    let track = bar.track_color(&m);
    for thumb in thumbs.iter().flatten() {
        if let Some(track) = track {
            fill_scrollbar_thumb(thumb.track_rect, track, m.radius, composed, scene);
        }
        let color = bar.thumb_color(&m, thumb.axis, default);
        if color.components[3] <= 0.0 {
            continue;
        }
        fill_scrollbar_thumb(thumb.thumb, color, m.radius, composed, scene);
        for (end, arrow) in thumb.arrows.iter().flatten().enumerate() {
            fill_scrollbar_arrow(arrow.rect, thumb.axis, end, color, composed, scene);
        }
    }
}

/// M95: a legacy (one-axis or list) bar's default thumb is the role color at 55%
/// (0x8C of 255).
const ONE_AXIS_THUMB_ALPHA: f32 = 140.0 / 255.0;

/// The geometry-to-pixels fill of the track and the thumb: a rounded rectangle
/// at `color` (radius `scrollbar_radius`).
fn fill_scrollbar_thumb(
    rect: peniko::kurbo::Rect,
    color: Color,
    radius: f64,
    composed: Affine,
    scene: &mut Scene,
) {
    scene.set_transform(composed);
    scene.set_paint(color);
    scene.fill_path(&RoundedRect::new(rect.x0, rect.y0, rect.x1, rect.y1, radius).to_path(0.1));
}

/// An arrow button's triangle in `rect`, pointing toward the lane's start
/// (`end` 0) or end (`end` 1) of `axis`: a quarter of the button is padding.
/// The buttons are minimal: a triangle in the thumb's color, with no hover
/// state or background of its own.
fn fill_scrollbar_arrow(
    rect: Rect,
    axis: ScrollAxis,
    end: usize,
    color: Color,
    composed: Affine,
    scene: &mut Scene,
) {
    let pad = rect.width().min(rect.height()) * 0.25;
    let (x0, y0, x1, y1) = (rect.x0 + pad, rect.y0 + pad, rect.x1 - pad, rect.y1 - pad);
    let (cx, cy) = (f64::midpoint(x0, x1), f64::midpoint(y0, y1));
    let points = match (axis, end) {
        (ScrollAxis::Vertical, 0) => [(cx, y0), (x1, y1), (x0, y1)],
        (ScrollAxis::Vertical, _) => [(x0, y0), (x1, y0), (cx, y1)],
        (ScrollAxis::Horizontal, 0) => [(x0, cy), (x1, y0), (x1, y1)],
        (ScrollAxis::Horizontal, _) => [(x0, y0), (x1, cy), (x0, y1)],
    };
    let mut path = BezPath::new();
    path.move_to(points[0]);
    path.line_to(points[1]);
    path.line_to(points[2]);
    path.close_path();
    scene.set_transform(composed);
    scene.set_paint(color);
    scene.fill_path(&path);
}

/// The `vello_gpu` renderer and its resources: its pipelines, the glyph and image atlases and the
/// gradient cache. A renderer belongs to a device and a target format, not to a window -- it
/// follows the size it is asked to render -- so windows on one device can use one (0.5.9, #235).
struct VelloCore {
    renderer: Renderer,
    resources: Resources,
}

/// A `vello_gpu` renderer that several windows draw with (0.5.9, #235).
///
/// Making one costs about 4 MiB of memory and 9 ms (its pipelines are compiled for the device
/// and live in the driver's memory in this process), and `vello_gpu` cannot share pipelines
/// between renderers, so a window that makes its own pays that again. Windows on one device with
/// one surface format take a clone of one handle instead; the core is freed with the last
/// holder. Draws are one after another on the loop's thread, each window encoding and
/// submitting its frame before the next starts, which is what makes the shared buffers safe: the
/// renderer writes them when work is submitted.
#[derive(Clone)]
pub struct SharedRenderer {
    core: Rc<RefCell<VelloCore>>,
}

impl SharedRenderer {
    /// A renderer for `config.format` on `device`. `config`'s size is only where it starts: it
    /// follows whatever size each frame asks for.
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue, config: &RenderTargetConfig) -> Self {
        let (renderer, resources) = Renderer::new(device, queue, config);
        Self {
            core: Rc::new(RefCell::new(VelloCore {
                renderer,
                resources,
            })),
        }
    }

    /// Like [`new`](Self::new) from plain values: a renderer for surfaces of `format`, starting at
    /// `width` x `height` (clamped to what the renderer takes).
    pub fn for_format(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        format: wgpu::TextureFormat,
        width: u32,
        height: u32,
    ) -> Self {
        let side = |pixels: u32| u16::try_from(pixels).unwrap_or(u16::MAX);
        Self::new(
            device,
            queue,
            &RenderTargetConfig {
                format,
                width: side(width),
                height: side(height),
            },
        )
    }

    /// How many ``FrameRenderer`s` draw with this one (itself included).
    pub fn holders(&self) -> usize {
        Rc::strong_count(&self.core)
    }

    /// A handle that does not keep the renderer alive, for a registry of the renderers windows
    /// can still take.
    pub fn downgrade(&self) -> WeakSharedRenderer {
        WeakSharedRenderer {
            core: Rc::downgrade(&self.core),
        }
    }
}

/// A [`SharedRenderer`] that is freed when the windows using it are.
#[derive(Clone)]
pub struct WeakSharedRenderer {
    core: std::rc::Weak<RefCell<VelloCore>>,
}

impl WeakSharedRenderer {
    /// The renderer, if some window still uses it.
    pub fn upgrade(&self) -> Option<SharedRenderer> {
        self.core.upgrade().map(|core| SharedRenderer { core })
    }
}

/// Thin wrapper around `vello_gpu::Renderer` -- it needs a mutable
/// `Resources` alongside it for every render call, which is easy to get
/// out of sync by hand; bundling them here means callers only ever see
/// one object. The renderer and its resources may be shared with other
/// windows' `FrameRenderer`s ([`SharedRenderer`]); the images and shader
/// passes below are always this window's own.
pub struct FrameRenderer {
    core: Rc<RefCell<VelloCore>>,
    // M22 Phase 1 (§5): every real `Image` node's own GPU texture,
    // plus the live `TextureBindings` `render` hands to `vello_gpu`
    // -- empty (byte-for-byte this struct's pre-M22 behavior) unless a
    // caller's own tree has real `Image` nodes and calls
    // `sync_image_textures`.
    images: image_cache::ImageTextureCache,
    // 0.5.1 (#67): the fill-shader passes and their textures.
    shaders: shader_pass::ShaderPasses,
    /// 0.6.11 (P5): the color a frame's pixels are cleared to before the scene paints over
    /// them (transparent by default); a window's `background`.
    backdrop: peniko::Color,
}

impl FrameRenderer {
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue, config: &RenderTargetConfig) -> Self {
        Self::sharing(&SharedRenderer::new(device, queue, config), config.format)
    }

    /// A `FrameRenderer` that draws with `shared`'s renderer and resources (0.5.9, #235), for
    /// a surface of `format` (the format `shared` was made for). Its image textures and shader
    /// passes are its own.
    pub fn sharing(shared: &SharedRenderer, format: wgpu::TextureFormat) -> Self {
        Self {
            core: shared.core.clone(),
            images: image_cache::ImageTextureCache::new(),
            shaders: shader_pass::ShaderPasses::new(format),
            backdrop: peniko::Color::TRANSPARENT,
        }
    }

    /// 0.6.11 (P5): the color the frame is cleared to before the scene paints (default
    /// transparent); returns whether it changed, in which case the whole frame is out of date.
    pub fn set_backdrop(&mut self, color: peniko::Color) -> bool {
        let changed = self.backdrop != color;
        self.backdrop = color;
        changed
    }

    /// Renders `scene` into `target` via `encoder`. Does not submit the
    /// encoder or present anything -- that's the caller's surface/queue
    /// to manage, per the crate-boundary rule.
    pub fn render(
        &mut self,
        scene: &Scene,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
    ) {
        self.render_into(scene, encoder, target, None);
    }

    /// 0.4.0 M5: `render`, clearing only `rects` (window pixels) and
    /// keeping the rest of `target` -- for a scene from
    /// `build_tree_scene_in` with the same rects. `None` clears it all, as
    /// `render` does.
    pub fn render_into(
        &mut self,
        scene: &Scene,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        rects: Option<&[Rect]>,
    ) {
        let clear_rects: Vec<vello_common::geometry::RectU16> = rects
            .unwrap_or_default()
            .iter()
            .map(|r| {
                // Whole pixels, rounded outward as the scene's clip is, so
                // a fractional edge's partly covered pixel is cleared too.
                let r = r.expand();
                let at = |v: f64| v.clamp(0.0, f64::from(u16::MAX)) as u16;
                vello_common::geometry::RectU16::new(at(r.x0), at(r.y0), at(r.x1), at(r.y1))
            })
            .collect();
        let clear = match rects {
            // The backdrop (transparent unless the window sets one), as the full clear is:
            // the scene's own background paints over it.
            Some(_) => vello_gpu::ClearSettings::Rects {
                color: self.backdrop,
                rects: &clear_rects,
            },
            None => vello_gpu::ClearSettings::Viewport {
                color: self.backdrop,
            },
        };
        let mut options = RenderOptions::default();
        options.target_init = vello_gpu::TargetInit::Clear(clear);
        let core = &mut *self.core.borrow_mut();
        core.renderer
            .render(
                scene,
                &mut core.resources,
                encoder,
                RenderTarget {
                    view: target,
                    depth_view: None,
                },
                self.images.bindings(),
                options,
            )
            .expect("vello_gpu render failed");
    }

    /// 0.4.1 M8: renders `scene` over `target`'s existing pixels
    /// (`TargetInit::SrcOver`), clearing nothing -- for drawing on top of a
    /// finished frame, as the redrawn-areas overlay does.
    pub fn render_over(
        &mut self,
        scene: &Scene,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
    ) {
        let mut options = RenderOptions::default();
        options.target_init = vello_gpu::TargetInit::SrcOver;
        let core = &mut *self.core.borrow_mut();
        core.renderer
            .render(
                scene,
                &mut core.resources,
                encoder,
                RenderTarget {
                    view: target,
                    depth_view: None,
                },
                self.images.bindings(),
                options,
            )
            .expect("vello_gpu render failed");
    }

    /// M22 Phase 1 (§5): ensures every real `Image` node in `tree` has
    /// a real, uploaded GPU texture bound before the next `render`
    /// call -- see `ImageTextureCache::sync`'s own doc comment for the
    /// full "why". A caller whose tree has no `Image` nodes never
    /// needs to call this at all; `render`'s own `TextureBindings`
    /// then stays empty, exactly this crate's pre-M22 behavior.
    pub fn sync_image_textures(&mut self, tree: &Tree, device: &wgpu::Device, queue: &wgpu::Queue) {
        self.images.sync(tree, device, queue);
    }

    /// 0.5.1 (#67, #69): runs this frame's shader passes and an effect's
    /// offscreen content renders, each submitted to `queue` in dependency
    /// order before the scene's render (an offscreen render can't share the
    /// frame's encoder: the renderer writes its buffers at submit), and
    /// returns which nodes' textures the scene may draw. `time` is the
    /// window's clock, in seconds.
    #[allow(clippy::too_many_arguments)]
    pub fn run_shader_passes(
        &mut self,
        tree: &Tree,
        root: NodeId,
        width: u16,
        height: u16,
        time: f32,
        scale: f64,
        origin: Option<(f64, f64)>,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        text: &mut TextRenderer,
        geometry: &mut GeometryCache,
    ) -> ShaderTextures {
        let core = &mut *self.core.borrow_mut();
        self.shaders.run(
            tree,
            root,
            width,
            height,
            time,
            scale,
            origin,
            device,
            queue,
            shader_pass::Gpu {
                renderer: &mut core.renderer,
                resources: &mut core.resources,
                images: &mut self.images,
                text,
                geometry,
            },
        )
    }

    /// A frame that draws nothing: no shader pass ran.
    pub fn skip_shader_passes(&mut self) {
        self.shaders.skipped();
    }

    /// Whether a shader drawn by the last `run_shader_passes` is animated.
    pub fn shaders_animated(&self) -> bool {
        self.shaders.animated()
    }

    /// How many shader passes the last `run_shader_passes` recorded.
    pub fn shader_pass_count(&self) -> usize {
        self.shaders.last_pass_count()
    }

    /// The same `Resources` `render` uses internally, exposed for
    /// `build_tree_scene` to pass to `Scene::glyph_run` (§14 step 4):
    /// glyph atlasing happens during scene *construction*, before
    /// `render` is ever called, so whoever builds a text-containing
    /// `Scene` needs the identical `Resources` instance `render` will
    /// later draw with -- not a second, disconnected one. This is a
    /// narrower hole in the "callers only see one object" bundling this
    /// struct's own doc comment promises than it looks: callers still
    /// only ever hold a `FrameRenderer`, they just borrow through it for
    /// this one call.
    /// The renderer's resources (glyph atlas and the rest), for building a scene. A guard, since
    /// windows that share a renderer share these: do not hold it across a render.
    pub fn resources_mut(&self) -> RefMut<'_, Resources> {
        RefMut::map(self.core.borrow_mut(), |core| &mut core.resources)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn damaged_rows_narrow_a_partial_redraw_and_keep_the_box_when_in_doubt() {
        let rects = [
            Rect::new(0.0, 130.0, 10.0, 140.0),
            Rect::new(0.0, 150.0, 10.0, 160.0),
        ];
        // A translate and a scale (2x): node rows are the scene's, less the offset, over the scale.
        let composed = Affine::new([2.0, 0.0, 0.0, 2.0, 5.0, 100.0]);
        // (130 - 100) / 2 - 2 .. (140 - 100) / 2 + 2 and (150 - 100) / 2 - 2 .. (160 - 100) / 2 + 2:
        // two parts, with what is between them left out.
        assert_eq!(
            damaged_rows(Some(&rects), composed, 500.0, 500.0),
            vec![(13.0, 22.0, 0.0, 4.5), (23.0, 32.0, 0.0, 4.5)]
        );
        // Parts that overlap are one.
        let touching = [
            Rect::new(0.0, 130.0, 10.0, 150.0),
            Rect::new(0.0, 140.0, 10.0, 160.0),
        ];
        assert_eq!(
            damaged_rows(Some(&touching), composed, 500.0, 500.0),
            vec![(13.0, 32.0, 0.0, 4.5)]
        );
        // Mirrored in x (right-to-left parent): the rows are narrowed, the columns are the box's.
        let mirrored = Affine::new([-2.0, 0.0, 0.0, 2.0, 5.0, 100.0]);
        assert_eq!(
            damaged_rows(Some(&rects), mirrored, 500.0, 500.0),
            vec![(13.0, 22.0, 0.0, 500.0), (23.0, 32.0, 0.0, 500.0)]
        );
        // R1d: a column strip at the left and a bar at the right are two parts, not one that
        // spans the width, and one under both is joined to both.
        let sides = [
            Rect::new(5.0, 100.0, 15.0, 300.0),
            Rect::new(405.0, 100.0, 425.0, 300.0),
        ];
        assert_eq!(
            damaged_rows(Some(&sides), composed, 500.0, 500.0),
            vec![(0.0, 102.0, 0.0, 7.0), (0.0, 102.0, 198.0, 212.0)]
        );
        let across = [sides[0], sides[1], Rect::new(5.0, 100.0, 425.0, 200.0)];
        assert_eq!(
            damaged_rows(Some(&across), composed, 500.0, 500.0),
            vec![(0.0, 102.0, 0.0, 212.0)]
        );
        // Clamped to the box (a part below it is none).
        assert_eq!(
            damaged_rows(Some(&rects), composed, 500.0, 20.0),
            vec![(13.0, 20.0, 0.0, 4.5)]
        );
        // A full redraw, an empty list: the box.
        assert_eq!(
            damaged_rows(None, composed, 500.0, 500.0),
            vec![(0.0, 500.0, 0.0, 500.0)]
        );
        assert_eq!(
            damaged_rows(Some(&[]), composed, 500.0, 500.0),
            vec![(0.0, 500.0, 0.0, 500.0)]
        );
        // Rotated, skewed, flipped upside down, not finite: the box.
        for odd in [
            Affine::new([0.0, 1.0, -1.0, 0.0, 0.0, 100.0]),
            Affine::new([1.0, 0.0, 0.5, 1.0, 0.0, 100.0]),
            Affine::new([1.0, 0.0, 0.0, -1.0, 0.0, 100.0]),
            Affine::new([1.0, 0.0, 0.0, f64::NAN, 0.0, 100.0]),
        ] {
            assert_eq!(
                damaged_rows(Some(&rects), odd, 500.0, 500.0),
                vec![(0.0, 500.0, 0.0, 500.0)]
            );
        }
        // Damage that does not reach the box's rows: the box (the caller's culling then decides).
        let above = [Rect::new(0.0, 0.0, 10.0, 10.0)];
        assert_eq!(
            damaged_rows(Some(&above), composed, 500.0, 500.0),
            vec![(0.0, 500.0, 0.0, 500.0)]
        );
    }

    #[test]
    fn a_layout_offset_snaps_to_the_device_grid_under_a_mirrored_parent_too() {
        let grid = 1.5;
        let at = |parent: Affine| snapped_offset(parent, (3.0, 3.0), grid).as_coeffs();
        // Plain scale: 3 logical px is 4.5 device px, rounded to 5 (half away from zero).
        let plain = at(Affine::new([grid, 0.0, 0.0, grid, 10.0, 20.0]));
        assert_eq!(plain, [grid, 0.0, 0.0, grid, 15.0, 25.0]);
        // Mirrored about a box 40 wide (60 device px): x runs the other way, and the offset is
        // 4.5 device px to the left, rounded to -5, so the edge still lands on a whole pixel.
        let flipped = at(Affine::new([-grid, 0.0, 0.0, grid, 70.0, 20.0]));
        assert_eq!(flipped, [-grid, 0.0, 0.0, grid, 65.0, 25.0]);
        // A parent scaled by anything else (a paint scale) stays exact.
        let scaled = at(Affine::new([2.0, 0.0, 0.0, 2.0, 0.0, 0.0]));
        assert_eq!(scaled, [2.0, 0.0, 0.0, 2.0, 6.0, 6.0]);
        let flipped_scaled = at(Affine::new([-2.0, 0.0, 0.0, 2.0, 0.0, 0.0]));
        assert_eq!(flipped_scaled, [-2.0, 0.0, 0.0, 2.0, -6.0, 6.0]);
    }

    /// Headless correctness check, not just "did it panic": render the
    /// one-rect scene to an offscreen texture, read the pixels back, and
    /// assert the rect's fill color actually landed where it should --
    /// the center -- and the background is untouched at a corner outside
    /// the rounded rect. This is the same render-to-texture-then-readback
    /// pattern the renderer's own `render_to_file` example uses, adapted
    /// to assert instead of write a PNG. Runs without a display or a real
    /// window, so it's safe under `cargo test` on any CI runner --
    /// TRE v1's own lesson (LESSONS_LEARNED.md §3/§4) about needing a
    /// headless-safe verification path from day one, not bolted on late.
    #[test]
    fn rect_scene_renders_expected_pixels() {
        pollster::block_on(async {
            let width: u16 = 200;
            let height: u16 = 200;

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
                    label: Some("engine-render test device"),
                    required_features: wgpu::Features::empty(),
                    ..Default::default()
                })
                .await
                .expect("failed to create wgpu device");

            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("engine-render test target"),
                size: wgpu::Extent3d {
                    width: u32::from(width),
                    height: u32::from(height),
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8Unorm,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
                view_formats: &[],
            });
            let view = texture.create_view(&wgpu::TextureViewDescriptor::default());

            let scene = build_rect_scene(width, height, INITIAL_COLOR, 1.0);
            let mut frame_renderer = FrameRenderer::new(
                &device,
                &queue,
                &RenderTargetConfig {
                    format: texture.format(),
                    width,
                    height,
                },
            );

            let mut encoder =
                device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
            frame_renderer.render(&scene, &mut encoder, &view);

            let bytes_per_row = (u32::from(width) * 4).next_multiple_of(256);
            let readback = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("readback"),
                size: u64::from(bytes_per_row) * u64::from(height),
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            });
            encoder.copy_texture_to_buffer(
                wgpu::TexelCopyTextureInfo {
                    texture: &texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                wgpu::TexelCopyBufferInfo {
                    buffer: &readback,
                    layout: wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(bytes_per_row),
                        rows_per_image: None,
                    },
                },
                wgpu::Extent3d {
                    width: u32::from(width),
                    height: u32::from(height),
                    depth_or_array_layers: 1,
                },
            );
            queue.submit([encoder.finish()]);

            let slice = readback.slice(..);
            slice.map_async(wgpu::MapMode::Read, |result| {
                result.expect("failed to map readback buffer");
            });
            device
                .poll(wgpu::PollType::wait_indefinitely())
                .expect("device poll failed");

            let data = slice.get_mapped_range().expect("the readback buffer maps");
            let pixel_at = |x: u32, y: u32| -> [u8; 4] {
                let row_start = (y * bytes_per_row) as usize;
                let px_start = row_start + (x * 4) as usize;
                [
                    data[px_start],
                    data[px_start + 1],
                    data[px_start + 2],
                    data[px_start + 3],
                ]
            };

            // Center of the rect: should be the fill color.
            let center = pixel_at(u32::from(width) / 2, u32::from(height) / 2);
            assert_eq!(
                center,
                [0x67, 0x50, 0xA4, 0xFF],
                "center pixel {center:?} does not match the expected fill color -- \
                 the renderer drew something, but not the rect this test asked for"
            );

            // A corner well outside the rounded rect (margin is 40px,
            // corner radius 24px -- (5, 5) is safely in the untouched
            // background on every side).
            let corner = pixel_at(5, 5);
            assert_eq!(
                corner,
                [0, 0, 0, 0],
                "corner pixel {corner:?} is not transparent background -- \
                 the fill leaked outside the rect's bounds"
            );
        });
    }
}
