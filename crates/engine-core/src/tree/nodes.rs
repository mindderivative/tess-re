//! 0.5.4 (#125): the tree's nodes, with every mutable access recorded.
//!
//! Change tracking for the damage walk must not depend on every write path
//! remembering to say it wrote. So the slot map is private to this wrapper,
//! and the only ways to reach a node mutably (`get_mut`, `IndexMut`,
//! `iter_mut`, `values_mut`) note the node as touched: a write that skips the
//! note cannot compile. Noting is conservative: asking for `&mut` counts as a
//! touch even if nothing is written, which costs only a needless re-check of
//! that one node.

use std::cell::{Cell, RefCell};
use std::ops::{Index, IndexMut};

use slotmap::SlotMap;

use crate::node::{Node, NodeId};

/// Past this many touches between two drains, the list is dropped and
/// "everything" is recorded instead, so a tree nobody drains cannot grow it
/// without bound.
const MAX_TOUCHED: usize = 8192;

/// The nodes touched since the last `take_touched`.
#[derive(Debug, Default)]
pub struct Touched {
    /// Every node may have changed (a pass over all nodes was made, or too
    /// many were touched to list).
    pub all: bool,
    /// The touched nodes, possibly repeated and possibly since removed.
    pub ids: Vec<NodeId>,
}

pub(super) struct Nodes {
    map: SlotMap<NodeId, Node>,
    // Interior mutability only so the damage tracker can drain these from a
    // shared reference to the tree; every write to them is through `&mut self`.
    touched: RefCell<Vec<NodeId>>,
    all_touched: Cell<bool>,
    // 0.5.4 (review): the nodes reached mutably since the last
    // `take_animation_candidates`. An animation can only be started through a
    // mutable access, so these are the only nodes `tick_all` need look at
    // when one has started. Kept apart from `touched`: the damage walk drains
    // that one on its own schedule.
    candidates: Vec<NodeId>,
    candidates_all: bool,
    // Counts every change that may alter a node (any mutable access, insertion, removal), so a
    // result computed from the nodes (a hit test) is known to be current while it is unchanged.
    revision: u64,
    // The nodes reached mutably since `take_direction_touched`, kept only while a node has an
    // `auto` direction (`watch_directions`): a text that changes under one may change which way
    // it runs, and every write to a text reaches the node through here. A tree with no `auto`
    // direction records nothing.
    direction_watch: bool,
    direction_touched: Vec<NodeId>,
    direction_all: bool,
    // What each text node or input last gave its `auto` ancestors (its own first strong
    // direction), so a touch that left the text's direction alone walks nothing. Dropped
    // whenever an `auto` node resolves outside `settle_directions`, which could leave an
    // ancestor on a value this does not know about.
    direction_seen: std::collections::HashMap<NodeId, Option<crate::direction::Direction>>,
    direction_settling: bool,
    /// Test only: how many text nodes `settle_directions` looked at.
    #[cfg(test)]
    pub(super) direction_scans: usize,
}

impl Nodes {
    pub(super) fn new() -> Self {
        Self {
            map: SlotMap::with_key(),
            touched: RefCell::new(Vec::new()),
            all_touched: Cell::new(false),
            // A new tree has never been scanned for animations.
            candidates: Vec::new(),
            candidates_all: true,
            revision: 0,
            direction_watch: false,
            direction_touched: Vec::new(),
            direction_all: false,
            direction_seen: std::collections::HashMap::new(),
            direction_settling: false,
            #[cfg(test)]
            direction_scans: 0,
        }
    }

    /// Records `own` as what text node `id` gives its `auto` ancestors; whether that is not what
    /// was recorded before (or nothing was).
    pub(super) fn direction_seen_changed(
        &mut self,
        id: NodeId,
        own: Option<crate::direction::Direction>,
    ) -> bool {
        self.direction_seen.insert(id, own) != Some(own)
    }

    pub(super) fn forget_directions_seen(&mut self) {
        self.direction_seen.clear();
    }

    /// Whether `settle_directions` is running (its resolutions keep `direction_seen`).
    pub(super) fn direction_settling(&self) -> bool {
        self.direction_settling
    }

    pub(super) fn set_direction_settling(&mut self, on: bool) {
        self.direction_settling = on;
    }

    /// Starts recording the nodes reached mutably for `take_direction_touched`.
    pub(super) fn watch_directions(&mut self) {
        self.direction_watch = true;
    }

    /// Whether `watch_directions` was called: some node has an `auto` direction.
    pub(super) fn directions_watched(&self) -> bool {
        self.direction_watch
    }

    /// Hands over the nodes reached mutably since the last call: `(true, _)` when that was
    /// every node (or too many to list), else the list.
    pub(super) fn take_direction_touched(&mut self) -> (bool, Vec<NodeId>) {
        (
            std::mem::take(&mut self.direction_all),
            std::mem::take(&mut self.direction_touched),
        )
    }

    fn note_direction(&mut self, id: NodeId) {
        if self.direction_all {
            return;
        }
        if self.direction_touched.len() >= MAX_TOUCHED {
            self.direction_touched.clear();
            self.direction_all = true;
        } else {
            self.direction_touched.push(id);
        }
    }

    /// How many times a node was reached mutably, inserted or removed. While it is unchanged,
    /// no node has changed.
    pub(super) fn revision(&self) -> u64 {
        self.revision
    }

    fn note_candidate(&mut self, id: NodeId) {
        if self.candidates_all {
            return;
        }
        if self.candidates.len() >= MAX_TOUCHED {
            self.candidates.clear();
            self.candidates_all = true;
        } else {
            self.candidates.push(id);
        }
    }

    /// Hands over the nodes reached mutably since the last call: `(true, _)`
    /// when that was every node (or too many to list), else the list.
    pub(super) fn take_animation_candidates(&mut self) -> (bool, Vec<NodeId>) {
        let all = std::mem::replace(&mut self.candidates_all, false);
        (all, std::mem::take(&mut self.candidates))
    }

    fn note(&mut self, id: NodeId) {
        self.revision += 1;
        self.note_candidate(id);
        if self.direction_watch {
            self.note_direction(id);
        }
        if *self.all_touched.get_mut() {
            return;
        }
        let touched = self.touched.get_mut();
        if touched.len() >= MAX_TOUCHED {
            touched.clear();
            *self.all_touched.get_mut() = true;
        } else {
            touched.push(id);
        }
    }

    fn note_all(&mut self) {
        self.revision += 1;
        if self.direction_watch {
            self.direction_touched.clear();
            self.direction_all = true;
        }
        self.candidates.clear();
        self.candidates_all = true;
        self.touched.get_mut().clear();
        *self.all_touched.get_mut() = true;
    }

    /// Hands over what was touched since the last call, and starts again.
    pub(super) fn take_touched(&self) -> Touched {
        Touched {
            all: self.all_touched.take(),
            ids: self.touched.take(),
        }
    }

    pub(super) fn insert_with_key(&mut self, f: impl FnOnce(NodeId) -> Node) -> NodeId {
        self.revision += 1;
        let id = self.map.insert_with_key(f);
        self.note_candidate(id);
        id
    }

    pub(super) fn remove(&mut self, id: NodeId) -> Option<Node> {
        self.revision += 1;
        if self.direction_watch {
            self.direction_seen.remove(&id);
        }
        self.map.remove(id)
    }

    pub(super) fn get(&self, id: NodeId) -> Option<&Node> {
        self.map.get(id)
    }

    pub(super) fn get_mut(&mut self, id: NodeId) -> Option<&mut Node> {
        if self.map.contains_key(id) {
            self.note(id);
        }
        self.map.get_mut(id)
    }

    pub(super) fn contains_key(&self, id: NodeId) -> bool {
        self.map.contains_key(id)
    }

    pub(super) fn len(&self) -> usize {
        self.map.len()
    }

    pub(super) fn iter(&self) -> slotmap::basic::Iter<'_, NodeId, Node> {
        self.map.iter()
    }

    pub(super) fn values(&self) -> slotmap::basic::Values<'_, NodeId, Node> {
        self.map.values()
    }

    pub(super) fn iter_mut(&mut self) -> slotmap::basic::IterMut<'_, NodeId, Node> {
        self.note_all();
        self.map.iter_mut()
    }

    pub(super) fn values_mut(&mut self) -> slotmap::basic::ValuesMut<'_, NodeId, Node> {
        self.note_all();
        self.map.values_mut()
    }

    /// Notes every node as written to, for a change that alters how all of them paint.
    pub(super) fn touch_all(&mut self) {
        self.note_all();
    }
}

impl Index<NodeId> for Nodes {
    type Output = Node;

    fn index(&self, id: NodeId) -> &Node {
        &self.map[id]
    }
}

impl IndexMut<NodeId> for Nodes {
    fn index_mut(&mut self, id: NodeId) -> &mut Node {
        self.note(id);
        &mut self.map[id]
    }
}

impl<'a> IntoIterator for &'a mut Nodes {
    type Item = (NodeId, &'a mut Node);
    type IntoIter = slotmap::basic::IterMut<'a, NodeId, Node>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter_mut()
    }
}

impl<'a> IntoIterator for &'a Nodes {
    type Item = (NodeId, &'a Node);
    type IntoIter = slotmap::basic::Iter<'a, NodeId, Node>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}
