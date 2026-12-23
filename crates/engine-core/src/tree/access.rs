//! The accessibility tree (§10) built from the node tree.

use super::*;

/// TRE-REQ-021, TRE-REQ-027: the messages `Window.announce` has raised and the update has not carried yet.
///
/// AccessKit has no announce call: a screen reader hears a live node when its name changes or
/// when it enters the tree. So each message becomes a node of its own, a live group child of the
/// root with no bounds and no place in the layout, present in exactly one update and gone from
/// the next. A fresh node for every message is what makes a repeated text announce again, and it
/// hangs off the root, not off a module, so a hidden module can still be heard.
///
/// **One message per update** (TRE-REQ-027): AccessKit keeps the nodes one update adds in a hash
/// set, so several in one update are announced in hash order, not call order. Each update carries
/// the oldest waiting message, and the window keeps drawing frames until the queue is empty, so
/// calls are heard in the order they were made (six messages take six frames).
#[derive(Default)]
pub(super) struct Announcements {
    next: u64,
    pending: Vec<Announcement>,
}

struct Announcement {
    id: u64,
    text: String,
    live: accesskit::Live,
    /// Carried by an update already: removed by the next one.
    sent: bool,
}

/// Bit 62 marks the id of an announcement node: a real node's slot version never gets that large,
/// and bit 63 is the text parts'.
const ANNOUNCEMENT: u64 = 1 << 62;
/// A reader that never connects must not make the queue grow without bound.
const MAX_PENDING: usize = 16;

impl Tree {
    /// TRE-REQ-021: raises one live announcement through the accessibility tree, with no node of
    /// the caller's. Assertive interrupts; polite waits its turn. The next update carries it.
    pub fn announce(&mut self, text: &str, assertive: bool) {
        {
            let mut queue = self.announcements.borrow_mut();
            queue.next += 1;
            let id = queue.next;
            let live = if assertive {
                accesskit::Live::Assertive
            } else {
                accesskit::Live::Polite
            };
            queue.pending.push(Announcement {
                id,
                text: text.to_string(),
                live,
                sent: false,
            });
            let excess = queue.pending.len().saturating_sub(MAX_PENDING);
            queue.pending.drain(..excess);
        }
        // An update follows a drawn frame, so one must be drawn.
        self.dirty = true;
    }

    /// Whether an announcement is waiting for an update (so the window wakes to send it).
    pub fn has_pending_announcements(&self) -> bool {
        self.announcements.borrow().pending.iter().any(|a| !a.sent)
    }

    /// The text of each announcement not yet carried by an update, oldest first, and whether it
    /// is assertive.
    #[cfg(test)]
    pub(super) fn pending_announcements(&self) -> Vec<(String, bool)> {
        self.announcements
            .borrow()
            .pending
            .iter()
            .filter(|a| !a.sent)
            .map(|a| (a.text.clone(), a.live == accesskit::Live::Assertive))
            .collect()
    }

    /// Builds a fresh `accesskit::TreeUpdate` from the current `Node`
    /// tree (§10: "built fresh... every frame, not maintained as a
    /// separate parallel structure that can drift out of sync"). `root`
    /// must already have a computed layout (`compute_layout`) -- bounds
    /// come from the same taffy `Layout` `engine-render` paints from,
    /// accumulated the same way `build_tree_scene`'s own walk does, so
    /// the accessible tree's geometry can never disagree with what's
    /// actually on screen.
    pub fn build_access_update(&self, root: NodeId) -> accesskit::TreeUpdate {
        let mut nodes = Vec::new();
        self.collect_access_nodes(root, 0.0, 0.0, None, &mut nodes);
        let root_id = to_access_id(root);
        self.add_announcements(root_id, &mut nodes);
        let focus = self.focused.map(to_access_id).unwrap_or(root_id);
        accesskit::TreeUpdate {
            nodes,
            tree: Some(accesskit::TreeInfo::new(root_id)),
            tree_id: accesskit::TreeId::ROOT,
            focus,
        }
    }

    /// TRE-REQ-021: adds this update's announcement nodes under the root. Those an earlier update
    /// carried are dropped first, so they leave the tree.
    fn add_announcements(
        &self,
        root_id: accesskit::NodeId,
        nodes: &mut Vec<(accesskit::NodeId, accesskit::Node)>,
    ) {
        let mut queue = self.announcements.borrow_mut();
        queue.pending.retain(|a| !a.sent);
        if queue.pending.is_empty() {
            return;
        }
        let mut made = Vec::new();
        // Only the oldest unsent one: see `Announcements`.
        if let Some(a) = queue.pending.first_mut() {
            // A group, whose name is its label: a label's comes from its value, and would be empty.
            let mut node = accesskit::Node::new(accesskit::Role::Group);
            node.set_label(a.text.clone());
            node.set_live(a.live);
            made.push((accesskit::NodeId(ANNOUNCEMENT | a.id), node));
            a.sent = true;
        }
        let Some((_, root)) = nodes.iter_mut().find(|(id, _)| *id == root_id) else {
            return;
        };
        let mut children = root.children().to_vec();
        children.extend(made.iter().map(|(id, _)| *id));
        root.set_children(children);
        nodes.extend(made);
    }

    /// `build_access_update_scaled`, with the root made what a screen reader needs of a surface.
    ///
    /// `title` names the root when the app gave it no label (an app that set one keeps it; an
    /// empty `title` changes nothing). A surface whose root is `a11y_hidden` (a click catcher) is
    /// still a window node on the AT-SPI bus, and an unnamed one is something a reader may
    /// announce or navigate to.
    ///
    /// `top_level` is true for a normal window (not a layer surface or a popup). Its root then
    /// has the role [`accesskit::Role::Window`] (AT-SPI `frame`, UIA window) unless the app chose
    /// one for it. AT-SPI announces a window to a screen reader (`window:create`, then
    /// `window:activate` and the `active` state when it gains the OS focus) only for such a root;
    /// a root of `Unknown` is a node no reader treats as the active window, so a reader never
    /// followed the focus inside. Layer surfaces and popups keep the role the app gave their root.
    pub fn build_access_update_titled(
        &self,
        root: NodeId,
        scale: f64,
        title: &str,
        top_level: bool,
    ) -> accesskit::TreeUpdate {
        let mut update = self.build_access_update_scaled(root, scale);
        let root_id = to_access_id(root);
        if let Some((_, node)) = update.nodes.iter_mut().find(|(id, _)| *id == root_id) {
            if top_level && node.role() == accesskit::Role::Unknown {
                node.set_role(accesskit::Role::Window);
            }
            if !title.is_empty() && node.label().is_none() {
                node.set_label(title);
            }
        }
        update
    }

    /// 0.5.4 (#102): [`build_access_update`](Self::build_access_update) with
    /// every node's bounds multiplied by `scale`: layout is in logical
    /// pixels, and assistive technology wants the window's physical ones.
    pub fn build_access_update_scaled(&self, root: NodeId, scale: f64) -> accesskit::TreeUpdate {
        let mut update = self.build_access_update(root);
        if scale != 1.0 {
            for (_, node) in &mut update.nodes {
                if let Some(b) = node.bounds() {
                    node.set_bounds(accesskit::Rect {
                        x0: b.x0 * scale,
                        y0: b.y0 * scale,
                        x1: b.x1 * scale,
                        y1: b.y1 * scale,
                    });
                }
            }
        }
        update
    }

    /// 0.5.6 (#160): whether `id` is a node of this tree that an access update
    /// reaches: it and every ancestor are alive and visible.
    pub(super) fn in_access_tree(&self, id: NodeId) -> bool {
        let mut at = Some(id);
        while let Some(current) = at {
            let Some(node) = self.nodes.get(current) else {
                return false;
            };
            if !node.visible {
                return false;
            }
            at = node.parent;
        }
        true
    }

    /// 0.6.11 (UXREQ-003): the index of a materialized row of a `virtual_list`; the rows the list
    /// has not built are still part of its `item_count`.
    fn virtual_row_index(&self, id: NodeId) -> Option<usize> {
        let parent = self.nodes.get(self.nodes.get(id)?.parent?)?;
        let NodeKind::VirtualList(list) = &parent.kind else {
            return None;
        };
        list.materialized
            .iter()
            .find(|&(_, &row)| row == id)
            .map(|(&index, _)| index)
    }

    /// The `selected` of the built row `index`, if `id`'s list chooses its rows (0.6.13).
    fn virtual_row_selected(&self, id: NodeId, index: usize) -> Option<bool> {
        let NodeKind::VirtualList(list) = &self.nodes.get(self.nodes.get(id)?.parent?)?.kind else {
            return None;
        };
        (list.selection.mode != crate::selection::SelectionMode::None)
            .then(|| list.selection.is_selected(index))
    }

    /// `id` and everything under it. `chosen` is whether `id` is chosen, when it is a child of a
    /// container that chooses its children (0.6.13): it overrides the node's own `selected`.
    pub(super) fn collect_access_nodes(
        &self,
        id: NodeId,
        offset_x: f64,
        offset_y: f64,
        chosen: Option<bool>,
        out: &mut Vec<(accesskit::NodeId, accesskit::Node)>,
    ) {
        let node = self
            .nodes
            .get(id)
            .expect("build_access_update: NodeId not found in this Tree");
        let layout = self.layout(id);
        let (sx, sy) = self.scroll_shift(id);
        let x = offset_x + f64::from(layout.location.x) + sx;
        let y = offset_y + f64::from(layout.location.y) + sy;
        let w = f64::from(layout.size.width);
        let h = f64::from(layout.size.height);

        // An obscured (password) field is a password input to assistive technology, whatever
        // text-input role the app gave it, and never says its content (below).
        let obscured_field = match &node.kind {
            NodeKind::TextField(state) if state.password() => Some(state),
            _ => None,
        };
        let role = match node.access.role {
            accesskit::Role::TextInput
            | accesskit::Role::MultilineTextInput
            | accesskit::Role::SearchInput
                if obscured_field.is_some() =>
            {
                accesskit::Role::PasswordInput
            }
            other => other,
        };
        let mut access_node = accesskit::Node::new(role);
        if let Some(label) = &node.access.label {
            access_node.set_label(label.clone());
        }
        // TRE-7: a text input too long to expose by character says so; its value still holds all
        // of it. An app's own description comes first.
        let cut = matches!(node.kind, NodeKind::TextField(_)) && self.text_lines_cut.contains(&id);
        match (&node.access.description, cut) {
            (Some(description), false) => access_node.set_description(description.clone()),
            (Some(description), true) => {
                access_node.set_description(format!("{description}. {LONG_TEXT_NOTE}"));
            }
            (None, true) => access_node.set_description(LONG_TEXT_NOTE),
            (None, false) => {}
        }
        for action in node.access.offered_actions() {
            access_node.add_action(action);
        }
        if node.access.states.disabled {
            access_node.set_disabled();
        }
        // M15 Phase 1 (§5, §16.7): the same real, automatic derivation
        // -- `content` is the one real source of truth, never mirrored
        // into a second copy here.
        if let NodeKind::TextField(state) = &node.kind
            && !state.password()
        {
            access_node.set_value(state.content.clone());
        }
        // M94: what a framework set explicitly -- applied last, so it
        // wins over anything derived from a built-in kind above.
        let access = &node.access;
        match &access.value {
            Some(crate::access::AccessValue::Text(text)) => access_node.set_value(text.clone()),
            Some(crate::access::AccessValue::Number(n)) => access_node.set_numeric_value(*n),
            None => {}
        }
        if let Some(min) = access.value_min {
            access_node.set_min_numeric_value(min);
        }
        if let Some(max) = access.value_max {
            access_node.set_max_numeric_value(max);
        }
        if let Some(step) = access.value_step {
            access_node.set_numeric_value_step(step);
        }
        if let Some(checked) = access.checked {
            access_node.set_toggled(checked);
        }
        // 0.5.6 (#160): `pressed` wins over `checked` for the same slot.
        if let Some(pressed) = access.pressed {
            access_node.set_toggled(pressed);
        }
        if access.invalid {
            access_node.set_invalid(accesskit::Invalid::True);
        }
        if access.busy {
            access_node.set_busy();
        }
        if let Some(popup) = access.has_popup {
            access_node.set_has_popup(popup);
        }
        if let Some(current) = access.current {
            access_node.set_aria_current(current);
        }
        if let Some(text) = access.extra.as_ref().and_then(|x| x.value_text.as_ref()) {
            access_node.set_value(text.clone());
        }
        // An obscured field has NO value at all: neither its text nor one bullet per character
        // (that would give an assistive-technology client the password's length), and nothing an
        // app set as its `value` or `value_text` can put the text back.
        if obscured_field.is_some() {
            access_node.clear_value();
        }
        // A relation points only at a node that is in the update: this tree's,
        // alive, and not left out as invisible.
        let related = |ids: &[crate::NodeId]| -> Vec<accesskit::NodeId> {
            ids.iter()
                .copied()
                .filter(|&target| target != id && self.in_access_tree(target))
                .map(to_access_id)
                .collect()
        };
        // TRE-REQ-023: only a target the update reaches (this tree's, alive, visible).
        if let Some(target) = access.extra.as_ref().and_then(|x| x.active_descendant)
            && target != id
            && self.in_access_tree(target)
        {
            access_node.set_active_descendant(to_access_id(target));
        }
        let described_by = related(access.extra.as_ref().map_or(&[], |x| &x.described_by));
        if !described_by.is_empty() {
            access_node.set_described_by(described_by);
        }
        let controls = related(access.extra.as_ref().map_or(&[], |x| &x.controls));
        if !controls.is_empty() {
            access_node.set_controls(controls);
        }
        // 0.6.13: the items of a list or container that chooses them are selected as the set
        // says, however the app set `selected`; a node of one that does not choose keeps its own.
        let row_index = self.virtual_row_index(id);
        let derived = chosen.or_else(|| row_index.and_then(|i| self.virtual_row_selected(id, i)));
        if let Some(selected) = derived.or(access.selected) {
            access_node.set_selected(selected);
        }
        let multiple = |mode| mode == crate::selection::SelectionMode::Multiple;
        let multiselectable = match &node.kind {
            NodeKind::VirtualList(list) => multiple(list.selection.mode),
            _ => self
                .container_selection(id)
                .is_some_and(|s| multiple(s.mode)),
        };
        if multiselectable {
            access_node.set_multiselectable();
        }
        if let Some(expanded) = access.expanded {
            access_node.set_expanded(expanded);
        }
        if let Some(level) = access.level {
            // AccessKit's level is zero-based (the patched AT-SPI adapter adds one); `level` is the
            // app's one-based aria-level.
            access_node.set_level(level.saturating_sub(1));
        }
        // A status is a polite live region and an alert an assertive one, unless the app says
        // otherwise (AccessKit and AT-SPI derive no politeness from the role).
        match (access.live, access.role) {
            (Some(live), _) => access_node.set_live(live),
            (None, accesskit::Role::Status) => access_node.set_live(accesskit::Live::Polite),
            (None, accesskit::Role::Alert) => access_node.set_live(accesskit::Live::Assertive),
            (None, _) => {}
        }
        // 0.6.11 (UXREQ-003): an explicit value wins; a virtual list says its `item_count` and
        // its built rows their index. AccessKit keeps the size on the container (a reader takes
        // it from the nearest ancestor that has one) and the position on the item, zero-based.
        let derived_size = match &node.kind {
            NodeKind::VirtualList(list) => Some(list.item_count),
            _ => None,
        };
        if let Some(size) = access.set_size.or(derived_size) {
            access_node.set_size_of_set(size);
        }
        let position = match access.pos_in_set {
            Some(pos) => Some(pos - 1),
            None => row_index,
        };
        if let Some(position) = position {
            access_node.set_position_in_set(position);
        }
        if let Some(orientation) = access.orientation {
            access_node.set_orientation(orientation);
        }
        if access.modal {
            access_node.set_modal();
        }
        if access.hidden {
            access_node.set_hidden();
        }
        access_node.set_bounds(accesskit::Rect {
            x0: x,
            y0: y,
            x1: x + w,
            y1: y + h,
        });
        let visible_children = || {
            node.children
                .iter()
                .copied()
                .filter(|&child| self.nodes.get(child).is_some_and(|c| c.visible))
        };
        let mut children: Vec<accesskit::NodeId> = visible_children().map(to_access_id).collect();
        // New: the images of a text input's inline nodes, each a child beside the text.
        let mut images = if node.access.hidden {
            Vec::new()
        } else {
            self.inline_image_access(id, (x, y, w, h))
        }
        .into_iter()
        .peekable();
        // 0.5.4 (#151): text with a selection or links is a text container.
        let mut text_nodes = Vec::new();
        if !node.access.hidden
            && let Some(source) = self.text_source(id)
        {
            let parts =
                self.text_access(id, &source, (x, y, w, h), &mut access_node, &mut text_nodes);
            // In the order of the text: an image follows the run (or link) its character is in.
            children = Vec::with_capacity(parts.len());
            for (end, part) in parts {
                children.push(part);
                while let Some((_, image_id, image)) = images.next_if(|(at, ..)| *at < end) {
                    children.push(image_id);
                    text_nodes.push((image_id, image));
                }
            }
            // TRE-7: a text input has its value and its runs; a role that says it is text needs no
            // more.
        }
        // Those with no run to follow: an input too long for runs has its images still.
        for (_, image_id, image) in images {
            children.push(image_id);
            text_nodes.push((image_id, image));
        }
        access_node.set_children(children);

        out.push((to_access_id(id), access_node));
        out.append(&mut text_nodes);

        // The children of a container that chooses them (the content of a scroll view that
        // does) are told whether they are chosen.
        let choosing = self
            .item_host(id)
            .and_then(|host| self.container_selection(host));
        for (index, &child) in node.children.iter().enumerate() {
            if self.nodes.get(child).is_some_and(|c| c.visible) {
                let chosen = choosing.map(|s| s.is_selected(index));
                self.collect_access_nodes(child, x, y, chosen, out);
            }
        }
    }
}

/// One shaped line of a text node, for its accessibility runs (0.5.4, #153).
/// The text renderer makes these; the tree has no text layout of its own.
#[derive(Clone, Debug, PartialEq)]
pub struct AccessLine {
    /// The bytes of the node's content on this line.
    pub start: usize,
    pub end: usize,
    /// The line's box in the node's own coordinates.
    pub x0: f64,
    pub y0: f64,
    pub x1: f64,
    pub y1: f64,
    /// For each character of `content[start..end]`: its left edge, measured
    /// from the line's `x0`, and its advance.
    pub chars: Vec<(f32, f32)>,
    /// New: the stretches of `start..end` (byte ranges, in order, not touching) that run right to
    /// left; the rest of the line runs left to right. Empty for a line with none, which is what
    /// text with no right-to-left character always gives.
    pub rtl: Vec<std::ops::Range<usize>>,
}

/// Bit 63 marks the ids of the accessibility nodes a text node makes for
/// itself (its runs and links): a real node's id has a slot version there,
/// which never gets that large.
pub(super) const TEXT_PART: u64 = 1 << 63;
const OWNER_MASK: u64 = 0x7FFF_FFFF_FFFF;

/// The id of part `part` of text node `owner`'s accessibility subtree.
fn text_part_id(owner: NodeId, part: usize) -> accesskit::NodeId {
    accesskit::NodeId(
        TEXT_PART | ((to_access_id(owner).0 & OWNER_MASK) << 16) | (part as u64 & 0xFFFF),
    )
}

/// Parts from here on are the images of a text input's inline nodes, apart from runs and links.
const IMAGE_PART: usize = 0x8000;

/// Whether a text node needs the text-container treatment: something to
/// select, or links to follow.
fn exposes_text(state: &crate::TextState) -> bool {
    state.options.selectable
        || state.options.selection.is_some()
        || state.options.spans.iter().any(|s| s.link.is_some())
}

/// What a reader is told about a text input too long to be read by character (US English, like every
/// string the engine makes; an app that translates sets its own `description`, which comes first).
pub const LONG_TEXT_NOTE: &str = "Long text: it can be read whole, not character by character";

/// What a text container's runs are made from: a `text` node's own text, or a text input's (TRE-7).
struct TextSource<'a> {
    content: &'a str,
    /// The spans (only those with a `link` matter).
    spans: std::borrow::Cow<'a, [crate::node::TextSpan]>,
    /// (anchor, focus) as byte offsets: a text node's selection, or a text input's caret and
    /// anchor (a caret is an empty selection).
    selection: Option<(usize, usize)>,
    selectable: bool,
    /// A text input: an empty one still has one (empty) run, so that a reader has a place for
    /// its caret.
    field: bool,
}

impl Tree {
    /// The text of `id` as a container of runs, if it is one: a `text` node that is selectable,
    /// has a selection or has links; a visible text input that is not a password field and that
    /// the renderer gave lines for (`set_text_access_lines`: it gives none for a field of more
    /// than `FIELD_ACCESS_LINE_CAP` shaped rows, nor when there is no renderer).
    fn text_source(&self, id: NodeId) -> Option<TextSource<'_>> {
        let node = self.nodes.get(id)?;
        match &node.kind {
            NodeKind::Text(state) if exposes_text(state) => Some(TextSource {
                content: &state.content,
                spans: std::borrow::Cow::Borrowed(&state.options.spans[..]),
                selection: state.options.selection,
                selectable: state.options.selectable,
                field: false,
            }),
            NodeKind::TextField(state)
                if !state.password() && self.text_lines.contains_key(&id) =>
            {
                Some(TextSource {
                    content: &state.content,
                    // A link of the input's `style_spans`, as the runs and links of a `text`.
                    spans: std::borrow::Cow::Owned(
                        state
                            .style_spans()
                            .iter()
                            .filter(|s| s.link.is_some())
                            .map(|s| crate::node::TextSpan {
                                start: s.range.start,
                                end: s.range.end,
                                link: s.link.clone(),
                                ..crate::node::TextSpan::default()
                            })
                            .collect(),
                    ),
                    selection: Some((
                        state
                            .selection_anchor
                            .unwrap_or(state.cursor)
                            .min(state.content.len()),
                        state.cursor.min(state.content.len()),
                    )),
                    selectable: true,
                    field: true,
                })
            }
            _ => None,
        }
    }
}

/// A text node's content cut at link boundaries: `(start, end, link)` byte
/// ranges that cover it, each either wholly inside one link or outside any.
fn text_segments<'a>(state: &'a TextSource<'a>) -> Vec<(usize, usize, Option<&'a str>)> {
    let content = state.content;
    let snap = |offset: usize| Tree::char_boundary(content, offset);
    let mut cuts = vec![0, content.len()];
    for span in state.spans.iter().filter(|s| s.link.is_some()) {
        cuts.push(snap(span.start));
        cuts.push(snap(span.end));
    }
    cuts.sort_unstable();
    cuts.dedup();
    let link_at = |offset: usize| {
        state
            .spans
            .iter()
            .rev()
            .find(|s| s.link.is_some() && snap(s.start) <= offset && offset < snap(s.end))
            .and_then(|s| s.link.as_deref())
    };
    let mut out: Vec<(usize, usize, Option<&str>)> = Vec::new();
    for pair in cuts.windows(2) {
        let (start, end) = (pair[0], pair[1]);
        let link = link_at(start);
        match out.last_mut() {
            Some(last) if last.2 == link => last.1 = end,
            _ => out.push((start, end, link)),
        }
    }
    out
}

/// A stretch of text that is one accessibility run: inside one link (or none)
/// and on one line.
struct Piece<'a> {
    start: usize,
    end: usize,
    /// Index of the link-boundary segment it came from.
    segment: usize,
    link: Option<&'a str>,
    /// The shaped line it is on, with the lines' own indices.
    line: Option<&'a AccessLine>,
    /// New: whether it runs right to left (a piece is cut at every change of direction).
    rtl: bool,
}

/// Cuts a text node into runs: each link-boundary segment further cut at the
/// shaped lines, when there are any that fit the content.
fn text_pieces<'a>(state: &'a TextSource<'a>, lines: Option<&'a [AccessLine]>) -> Vec<Piece<'a>> {
    let usable = lines.filter(|lines| {
        !lines.is_empty()
            && lines.iter().all(|l| {
                l.start < l.end
                    && l.end <= state.content.len()
                    && state.content.is_char_boundary(l.start)
                    && state.content.is_char_boundary(l.end)
                    && l.chars.len() == state.content[l.start..l.end].chars().count()
            })
    });
    let mut out = Vec::new();
    for (segment, (start, end, link)) in text_segments(state).into_iter().enumerate() {
        match usable {
            None => out.push(Piece {
                start,
                end,
                segment,
                link,
                line: None,
                rtl: false,
            }),
            Some(lines) => {
                for line in lines {
                    let (a, b) = (start.max(line.start), end.min(line.end));
                    if a < b {
                        push_by_direction(&mut out, a, b, segment, link, line);
                    }
                }
            }
        }
    }
    if out.is_empty() && state.field {
        // An empty text input: one empty run, where a reader puts its caret.
        out.push(Piece {
            start: 0,
            end: 0,
            segment: 0,
            link: None,
            line: None,
            rtl: false,
        });
    }
    out
}

/// Pushes bytes `start..end` of `line` as pieces, cut where the line's direction changes: an
/// accessibility run has one text direction.
fn push_by_direction<'a>(
    out: &mut Vec<Piece<'a>>,
    start: usize,
    end: usize,
    segment: usize,
    link: Option<&'a str>,
    line: &'a AccessLine,
) {
    let mut at = start;
    let mut push = |from: usize, to: usize, rtl: bool| {
        if from < to {
            out.push(Piece {
                start: from,
                end: to,
                segment,
                link,
                line: Some(line),
                rtl,
            });
        }
    };
    for run in &line.rtl {
        let (a, b) = (run.start.max(start), run.end.min(end));
        if a < b {
            push(at, a, false);
            push(a, b, true);
            at = b;
        }
    }
    push(at, end, false);
}

/// What a synthetic accessibility id of a text node stands for.
#[derive(Clone, Debug, PartialEq)]
pub enum TextPart {
    /// A run of text: bytes `start..end` of the node's content.
    Run {
        owner: NodeId,
        start: usize,
        end: usize,
    },
    /// A link: its `href` and bytes.
    Link {
        owner: NodeId,
        href: String,
        start: usize,
        end: usize,
    },
}

impl Tree {
    /// The `Image` node of each inline node of text input `id`, with its byte offset, in text
    /// order; none for other nodes and password inputs. `alt` is its label. Its bounds are where
    /// the renderer paints it (`set_inline_access_rects`), cut to the input's box `(x, y, w, h)`,
    /// empty at the edge when it is scrolled out. A node with no rectangle is one a fold hides,
    /// and is left out; with no rectangles at all (no renderer) each has the input's box.
    fn inline_image_access(
        &self,
        id: NodeId,
        (x, y, w, h): (f64, f64, f64, f64),
    ) -> Vec<(usize, accesskit::NodeId, accesskit::Node)> {
        let Some(NodeKind::TextField(state)) = self.nodes.get(id).map(|n| &n.kind) else {
            return Vec::new();
        };
        if state.password() {
            return Vec::new();
        }
        let rects = self.inline_access_rects.get(&id);
        state
            .inline_nodes()
            .iter()
            .enumerate()
            .filter_map(|(index, inline)| {
                let (x0, y0, x1, y1) = match rects {
                    Some(rects) => {
                        let (_, rect) = rects.iter().find(|(at, _)| *at == inline.offset)?;
                        (
                            (x + rect.x0).clamp(x, x + w),
                            (y + rect.y0).clamp(y, y + h),
                            (x + rect.x1).clamp(x, x + w),
                            (y + rect.y1).clamp(y, y + h),
                        )
                    }
                    None => (x, y, x + w, y + h),
                };
                let mut image = accesskit::Node::new(accesskit::Role::Image);
                if !inline.alt.is_empty() {
                    image.set_label(inline.alt.clone());
                }
                image.set_bounds(accesskit::Rect { x0, y0, x1, y1 });
                Some((inline.offset, text_part_id(id, IMAGE_PART + index), image))
            })
            .collect()
    }

    /// Hands the tree where the renderer paints each text input's inline nodes, as `(byte offset,
    /// rectangle in the input's own coordinates)`, for their `Image` children. Replaces any it
    /// had, so call it with `set_text_access_lines`.
    pub fn set_inline_access_rects(
        &mut self,
        rects: std::collections::HashMap<NodeId, Vec<(usize, peniko::kurbo::Rect)>>,
    ) {
        self.inline_access_rects = rects;
    }

    /// Builds the container's own properties and its run and link nodes.
    fn text_access(
        &self,
        id: NodeId,
        state: &TextSource<'_>,
        (x, y, w, h): (f64, f64, f64, f64),
        container: &mut accesskit::Node,
        out: &mut Vec<(accesskit::NodeId, accesskit::Node)>,
    ) -> Vec<(usize, accesskit::NodeId)> {
        if container.role() == accesskit::Role::Unknown {
            container.set_role(accesskit::Role::Label);
        }
        let bounds = accesskit::Rect {
            x0: x,
            y0: y,
            x1: x + w,
            y1: y + h,
        };
        let lines = self.text_lines.get(&id).map(Vec::as_slice);
        let pieces = text_pieces(state, lines);
        // (byte range, run id) per run, to place the selection.
        let mut runs: Vec<(usize, usize, accesskit::NodeId)> = Vec::new();
        let mut top = Vec::new();
        // A link's runs, until its last piece.
        let mut link_runs: Vec<(accesskit::NodeId, accesskit::Rect)> = Vec::new();
        for (index, piece) in pieces.iter().enumerate() {
            let run_id = text_part_id(id, index * 2);
            let text = &state.content[piece.start..piece.end];
            let mut run = accesskit::Node::new(accesskit::Role::TextRun);
            run.set_value(text);
            run.set_character_lengths(
                text.chars()
                    .map(|c| c.len_utf8() as u8)
                    .collect::<Vec<u8>>(),
            );
            run.set_text_direction(if piece.rtl {
                accesskit::TextDirection::RightToLeft
            } else {
                accesskit::TextDirection::LeftToRight
            });
            let run_bounds = match piece.line {
                Some(line) => {
                    let skip = state.content[line.start..piece.start].chars().count();
                    let chars = &line.chars[skip..skip + text.chars().count()];
                    // A run's positions are measured from its start edge, in its own direction:
                    // the left edge for left-to-right text, the right edge for right-to-left.
                    let (base, width, positions): (f32, f32, Vec<f32>) = if piece.rtl
                        && let Some(first) = chars.first()
                    {
                        // A character with no width is one no cluster placed (a line break, put
                        // at the line's end): it does not stretch the run.
                        let placed = || chars.iter().filter(|c| c.1 > 0.0);
                        let seed = placed().next().unwrap_or(first);
                        let left = placed().map(|c| c.0).fold(seed.0, f32::min);
                        let right = placed().map(|c| c.0 + c.1).fold(seed.0 + seed.1, f32::max);
                        (
                            left,
                            right - left,
                            chars
                                .iter()
                                .map(|c| (right - (c.0 + c.1)).clamp(0.0, right - left))
                                .collect(),
                        )
                    } else {
                        let base = chars.first().map_or(0.0, |c| c.0);
                        let width = chars.last().map_or(0.0, |c| c.0 + c.1 - base);
                        (base, width, chars.iter().map(|c| c.0 - base).collect())
                    };
                    run.set_character_positions(positions);
                    run.set_character_widths(chars.iter().map(|c| c.1).collect::<Vec<f32>>());
                    accesskit::Rect {
                        x0: x + line.x0 + f64::from(base),
                        y0: y + line.y0,
                        x1: x + line.x0 + f64::from(base) + f64::from(width),
                        y1: y + line.y1,
                    }
                }
                None => bounds,
            };
            run.set_bounds(run_bounds);
            let before = state.content[..piece.start].chars().next_back();
            let starts: Vec<usize> = text
                .char_indices()
                .scan(before, |prev, (i, c)| {
                    let start = !c.is_whitespace() && prev.is_some_and(char::is_whitespace);
                    *prev = Some(c);
                    Some(start.then_some(text[..i].chars().count()))
                })
                .flatten()
                .collect();
            if !starts.is_empty() {
                // u8 indices: a word further in than 255 characters is left out
                // rather than reported at a wrapped (wrong) place.
                run.set_word_starts(
                    starts
                        .into_iter()
                        .filter_map(|i| u8::try_from(i).ok())
                        .collect::<Vec<u8>>(),
                );
            }
            runs.push((piece.start, piece.end, run_id));
            out.push((run_id, run));
            match piece.link {
                Some(_) => link_runs.push((run_id, run_bounds)),
                None => top.push((piece.end, run_id)),
            }
            // A link node closes after the last piece of its segment.
            let last_of_segment = pieces
                .get(index + 1)
                .is_none_or(|n| n.segment != piece.segment);
            if let (Some(href), true) = (piece.link, last_of_segment) {
                let link_id = text_part_id(id, piece.segment * 2 + 1);
                let (first, last) = (link_runs[0].1, link_runs[link_runs.len() - 1].1);
                let mut node = accesskit::Node::new(accesskit::Role::Link);
                let label_start = pieces
                    .iter()
                    .find(|p| p.segment == piece.segment)
                    .map_or(0, |p| p.start);
                node.set_label(&state.content[label_start..piece.end]);
                node.set_url(href);
                node.add_action(accesskit::Action::Click);
                node.set_bounds(accesskit::Rect {
                    x0: first.x0.min(last.x0),
                    y0: first.y0,
                    x1: first.x1.max(last.x1),
                    y1: last.y1,
                });
                node.set_children(link_runs.iter().map(|r| r.0).collect::<Vec<_>>());
                out.push((link_id, node));
                top.push((piece.end, link_id));
                link_runs.clear();
            }
        }
        if let Some((a, b)) = state.selection {
            let position = |offset: usize| {
                let offset = Tree::char_boundary(state.content, offset);
                let (start, _, run) = runs
                    .iter()
                    .find(|(s, e, _)| *s <= offset && offset < *e)
                    .or_else(|| runs.last())?;
                Some(accesskit::TextPosition {
                    node: *run,
                    character_index: state.content[*start..offset.max(*start)].chars().count(),
                })
            };
            if let (Some(anchor), Some(focus)) = (position(a), position(b)) {
                container.set_text_selection(accesskit::TextSelection { anchor, focus });
            }
        }
        if state.selectable {
            container.add_action(accesskit::Action::SetTextSelection);
        }
        top
    }

    /// Hands the tree the shaped lines of its text nodes, for their runs'
    /// bounds and character positions (the text renderer makes them; see
    /// [`AccessLine`]). Replaces any it had, so call it just before
    /// [`build_access_update`](Self::build_access_update); text it has no lines
    /// for gets one run per link segment, over the node's box.
    pub fn set_text_access_lines(
        &mut self,
        lines: std::collections::HashMap<NodeId, Vec<AccessLine>>,
    ) {
        self.text_lines = lines;
    }

    /// TRE-7: the text inputs the renderer made no lines for because they are too long
    /// (`FIELD_ACCESS_LINE_CAP` shaped rows): each is exposed by its value alone, and its
    /// description says the text is not available by character. Replaces any it had.
    pub fn set_text_access_cut(&mut self, cut: std::collections::HashSet<NodeId>) {
        self.text_lines_cut = cut;
    }

    /// The text nodes that are exposed as text containers, which are the ones
    /// [`set_text_access_lines`](Self::set_text_access_lines) wants lines for.
    pub fn text_nodes_needing_access_lines(&self) -> Vec<NodeId> {
        self.nodes
            .iter()
            .filter(|(_, n)| {
                n.visible
                    && !n.access.hidden
                    && match &n.kind {
                        NodeKind::Text(s) => exposes_text(s),
                        // TRE-7: a text input that is not a password field.
                        NodeKind::TextField(s) => !s.password(),
                        _ => false,
                    }
            })
            .map(|(id, _)| id)
            .collect()
    }

    /// What the synthetic accessibility id `id` stands for, if it is the run
    /// or link of one of this tree's text nodes (0.5.4, #151).
    pub fn resolve_text_part(&self, id: accesskit::NodeId) -> Option<TextPart> {
        if id.0 & TEXT_PART == 0 {
            return None;
        }
        let key = (id.0 >> 16) & OWNER_MASK;
        let part = (id.0 & 0xFFFF) as usize;
        let (owner, _) = self.nodes.iter().find(|(nid, _)| {
            to_access_id(*nid).0 & OWNER_MASK == key && self.text_source(*nid).is_some()
        })?;
        let state = self.text_source(owner)?;
        let state = &state;
        // An inline node's image is neither a run nor a link.
        if part >= IMAGE_PART
            && let Some(NodeKind::TextField(field)) = self.nodes.get(owner).map(|n| &n.kind)
            && part - IMAGE_PART < field.inline_nodes().len()
        {
            return None;
        }
        let lines = self.text_lines.get(&owner).map(Vec::as_slice);
        if part.is_multiple_of(2) {
            let piece = text_pieces(state, lines).into_iter().nth(part / 2)?;
            return Some(TextPart::Run {
                owner,
                start: piece.start,
                end: piece.end,
            });
        }
        let (start, end, link) = *text_segments(state).get(part / 2)?;
        Some(TextPart::Link {
            owner,
            href: link?.to_owned(),
            start,
            end,
        })
    }

    /// A screen reader's `SetTextSelection`: selects the range it names in
    /// the one text node both ends are in. `false` if it names anything else.
    pub fn set_text_selection_from_access(&mut self, selection: &accesskit::TextSelection) -> bool {
        let locate = |tree: &Tree, position: &accesskit::TextPosition| {
            let TextPart::Run { owner, start, end } = tree.resolve_text_part(position.node)? else {
                return None;
            };
            let source = tree.text_source(owner)?;
            let text = &source.content[start..end];
            let offset = text
                .char_indices()
                .nth(position.character_index)
                .map_or(text.len(), |(i, _)| i);
            Some((owner, start + offset))
        };
        let (Some((a_owner, anchor)), Some((f_owner, focus))) = (
            locate(self, &selection.anchor),
            locate(self, &selection.focus),
        ) else {
            return false;
        };
        // A text input's selection is its own caret and anchor, set as a click would.
        if a_owner == f_owner
            && matches!(
                self.nodes.get(a_owner).map(|n| &n.kind),
                Some(NodeKind::TextField(_))
            )
        {
            return self.set_text_field_selection(a_owner, anchor, focus);
        }
        self.select_across((a_owner, anchor), (f_owner, focus))
    }
}
