//! The window list a shell shows (TRE-4, `docs/design/toplevel-capture.md`), with no Wayland in
//! it: the types, and the state machine that turns what `ext_foreign_toplevel_list_v1` and
//! `zwlr_foreign_toplevel_manager_v1` say into [`ToplevelChange`]s. The thread that speaks the
//! protocols is `toplevel_host.rs` (Linux only).
//!
//! **Which list is the list.** The ext list is the primary one: its `identifier` is the only
//! stable key a window has. The wlr list is joined to it only for state and control, by
//! `(app_id, title)`, and only when that pair is unique on both sides: with two windows alike
//! the match is not made (`state: None`, `control: false`) rather than guessed, because a wrong
//! match would close the wrong window. A compositor with only the wlr list gets no windows from
//! here at all (there is no stable id to give them); that is the spec's "no previews, and no
//! list either" for this version.
//!
//! **Untrusted text.** Titles and application ids come from other programs. They are kept as
//! text, capped in length, and never parsed or logged here.

use std::collections::{HashMap, HashSet};

/// Windows the model tracks; the compositor's handles past it are ignored.
pub const MAX_WINDOWS: usize = 512;
/// The longest title or application id kept, in bytes (cut at a character boundary).
pub const MAX_TEXT_BYTES: usize = 4096;
/// The protocol's longest identifier is 32 printable ASCII bytes; a longer or unprintable one is
/// a compositor bug and the window is not listed.
pub const MAX_ID_BYTES: usize = 32;

/// The state the wlr protocol reports for a window.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct WindowState {
    pub maximized: bool,
    pub minimized: bool,
    pub activated: bool,
    pub fullscreen: bool,
}

impl WindowState {
    /// From the wlr `state` event's array (`u32` values: 0 maximized, 1 minimized, 2 activated,
    /// 3 fullscreen; an unknown value is ignored).
    pub fn from_wire(values: impl IntoIterator<Item = u32>) -> Self {
        let mut state = Self::default();
        for value in values {
            match value {
                0 => state.maximized = true,
                1 => state.minimized = true,
                2 => state.activated = true,
                3 => state.fullscreen = true,
                _ => {}
            }
        }
        state
    }

    /// The names the Python layer uses, in a fixed order.
    pub fn names(self) -> Vec<&'static str> {
        let mut out = Vec::new();
        for (on, name) in [
            (self.maximized, "maximized"),
            (self.minimized, "minimized"),
            (self.activated, "activated"),
            (self.fullscreen, "fullscreen"),
        ] {
            if on {
                out.push(name);
            }
        }
        out
    }
}

/// One window as the app sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Window {
    /// The ext identifier: up to 32 printable ASCII bytes, never reused.
    pub id: String,
    /// `""` when unset.
    pub title: String,
    /// `""` when unset.
    pub app_id: String,
    /// `None` when no wlr handle is joined to this window.
    pub state: Option<WindowState>,
    /// Whether activate, close and minimize can be asked of it (a wlr handle is joined).
    pub control: bool,
}

/// What the list reports to the app.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToplevelChange {
    /// A window appeared (its first `done`).
    Opened(Window),
    /// Its title, application id, state or control changed.
    Changed(Window),
    /// It was closed; the id is not used again.
    Closed(String),
}

/// Why starting the host failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToplevelError {
    /// No Wayland connection (no display, or a compositor that refused us).
    NoDisplay,
    /// The compositor has no `ext_foreign_toplevel_list_v1`.
    NoProtocol,
    /// The thread could not be started, or did not answer in time, or has ended.
    Thread,
}

fn clip(text: &str) -> String {
    if text.len() <= MAX_TEXT_BYTES {
        return text.to_string();
    }
    let mut end = MAX_TEXT_BYTES;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].to_string()
}

fn id_ok(id: &str) -> bool {
    !id.is_empty() && id.len() <= MAX_ID_BYTES && id.bytes().all(|b| (0x20..0x7f).contains(&b))
}

/// What a handle has said, applied at `done` (the protocols' double buffering).
#[derive(Default, Clone)]
struct Fields {
    title: String,
    app_id: String,
}

#[derive(Default)]
struct ExtEntry {
    id: Option<String>,
    pending: Fields,
    shown: Fields,
    /// Its first `done` has come.
    done: bool,
}

#[derive(Default)]
struct WlrEntry {
    pending: Fields,
    pending_state: WindowState,
    shown: Fields,
    state: WindowState,
    done: bool,
}

/// The two lists, and the windows published from them.
#[derive(Default)]
pub struct Model {
    /// Keys are the host's: any number unique among the live handles of one protocol.
    ext: HashMap<u64, ExtEntry>,
    /// Arrival order of the ext keys, for a stable order of `windows()`.
    order: Vec<u64>,
    wlr: HashMap<u64, WlrEntry>,
    published: HashMap<String, Window>,
    /// For each published id, the wlr key it is joined to.
    links: HashMap<String, u64>,
}

impl Model {
    pub fn new() -> Self {
        Self::default()
    }

    /// A new ext handle. `false` when the model is full (destroy the handle).
    pub fn ext_new(&mut self, key: u64) -> bool {
        if self.ext.len() >= MAX_WINDOWS && !self.ext.contains_key(&key) {
            return false;
        }
        if self.ext.insert(key, ExtEntry::default()).is_none() {
            self.order.push(key);
        }
        true
    }

    pub fn ext_identifier(&mut self, key: u64, id: &str) {
        if let Some(entry) = self.ext.get_mut(&key) {
            // Sent once, when the handle is made; a second one is ignored.
            if entry.id.is_none() && id_ok(id) {
                entry.id = Some(id.to_string());
            }
        }
    }

    pub fn ext_title(&mut self, key: u64, title: &str) {
        if let Some(entry) = self.ext.get_mut(&key) {
            entry.pending.title = clip(title);
        }
    }

    pub fn ext_app_id(&mut self, key: u64, app_id: &str) {
        if let Some(entry) = self.ext.get_mut(&key) {
            entry.pending.app_id = clip(app_id);
        }
    }

    pub fn ext_done(&mut self, key: u64) -> Vec<ToplevelChange> {
        if let Some(entry) = self.ext.get_mut(&key) {
            entry.shown = entry.pending.clone();
            entry.done = true;
        }
        self.publish()
    }

    /// The window is gone (`closed`). Events for the key after this are ignored.
    pub fn ext_closed(&mut self, key: u64) -> Vec<ToplevelChange> {
        self.ext.remove(&key);
        self.order.retain(|k| *k != key);
        self.publish()
    }

    pub fn wlr_new(&mut self, key: u64) -> bool {
        if self.wlr.len() >= MAX_WINDOWS && !self.wlr.contains_key(&key) {
            return false;
        }
        self.wlr.insert(key, WlrEntry::default());
        true
    }

    pub fn wlr_title(&mut self, key: u64, title: &str) {
        if let Some(entry) = self.wlr.get_mut(&key) {
            entry.pending.title = clip(title);
        }
    }

    pub fn wlr_app_id(&mut self, key: u64, app_id: &str) {
        if let Some(entry) = self.wlr.get_mut(&key) {
            entry.pending.app_id = clip(app_id);
        }
    }

    pub fn wlr_state(&mut self, key: u64, state: WindowState) {
        if let Some(entry) = self.wlr.get_mut(&key) {
            entry.pending_state = state;
        }
    }

    pub fn wlr_done(&mut self, key: u64) -> Vec<ToplevelChange> {
        if let Some(entry) = self.wlr.get_mut(&key) {
            entry.shown = entry.pending.clone();
            entry.state = entry.pending_state;
            entry.done = true;
        }
        self.publish()
    }

    pub fn wlr_closed(&mut self, key: u64) -> Vec<ToplevelChange> {
        self.wlr.remove(&key);
        self.publish()
    }

    /// The listed windows, in the order the compositor sent them.
    pub fn windows(&self) -> Vec<Window> {
        let mut seen = HashSet::new();
        self.order
            .iter()
            .filter_map(|key| self.ext.get(key))
            .filter_map(|entry| entry.id.as_ref())
            .filter(|id| seen.insert(id.as_str()))
            .filter_map(|id| self.published.get(id).cloned())
            .collect()
    }

    /// The ext handle (its key) of the listed window `id`, if it is listed.
    pub fn ext_key(&self, id: &str) -> Option<u64> {
        self.order.iter().copied().find(|key| {
            self.ext
                .get(key)
                .is_some_and(|e| e.done && e.id.as_deref() == Some(id))
        })
    }

    /// The wlr handle (its key) joined to window `id`, if any.
    pub fn wlr_key(&self, id: &str) -> Option<u64> {
        self.links.get(id).copied()
    }

    /// Makes what is published equal to what is known now, without reporting it: the start's
    /// windows are asked for with `windows()`, not announced.
    pub fn baseline(&mut self) {
        let _ = self.publish();
    }

    /// The window of each listed ext handle, joined to a wlr one where the pair is unique.
    fn view(&self) -> (Vec<Window>, HashMap<String, u64>) {
        // (title, app_id) -> how many handles of each list have it.
        let mut ext_count: HashMap<(&str, &str), usize> = HashMap::new();
        let mut wlr_count: HashMap<(&str, &str), usize> = HashMap::new();
        let mut wlr_by: HashMap<(&str, &str), u64> = HashMap::new();
        for entry in self.ext.values().filter(|e| e.done && e.id.is_some()) {
            *ext_count
                .entry((&entry.shown.title, &entry.shown.app_id))
                .or_default() += 1;
        }
        for (key, entry) in self.wlr.iter().filter(|(_, e)| e.done) {
            let pair = (entry.shown.title.as_str(), entry.shown.app_id.as_str());
            *wlr_count.entry(pair).or_default() += 1;
            wlr_by.insert(pair, *key);
        }
        let mut windows = Vec::new();
        let mut links = HashMap::new();
        let mut seen = HashSet::new();
        for key in &self.order {
            let Some(entry) = self.ext.get(key).filter(|e| e.done) else {
                continue;
            };
            let Some(id) = &entry.id else { continue };
            // A compositor must not repeat an identifier; if one does, the first wins.
            if !seen.insert(id.clone()) {
                continue;
            }
            let pair = (entry.shown.title.as_str(), entry.shown.app_id.as_str());
            let joined = (ext_count.get(&pair) == Some(&1) && wlr_count.get(&pair) == Some(&1))
                .then(|| wlr_by[&pair]);
            let state = joined.and_then(|k| self.wlr.get(&k)).map(|w| w.state);
            if let Some(k) = joined {
                links.insert(id.clone(), k);
            }
            windows.push(Window {
                id: id.clone(),
                title: entry.shown.title.clone(),
                app_id: entry.shown.app_id.clone(),
                state,
                control: joined.is_some(),
            });
        }
        (windows, links)
    }

    /// Recomputes the windows and returns what differs from the last time: the closed ones first,
    /// then opened and changed in list order.
    fn publish(&mut self) -> Vec<ToplevelChange> {
        let (windows, links) = self.view();
        let mut changes = Vec::new();
        let now: HashSet<&str> = windows.iter().map(|w| w.id.as_str()).collect();
        let mut gone: Vec<String> = self
            .published
            .keys()
            .filter(|id| !now.contains(id.as_str()))
            .cloned()
            .collect();
        gone.sort();
        for id in gone {
            self.published.remove(&id);
            changes.push(ToplevelChange::Closed(id));
        }
        for window in windows {
            match self.published.get(&window.id) {
                None => changes.push(ToplevelChange::Opened(window.clone())),
                Some(old) if *old != window => {
                    changes.push(ToplevelChange::Changed(window.clone()))
                }
                Some(_) => {}
            }
            self.published.insert(window.id.clone(), window);
        }
        self.links = links;
        changes
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ext(model: &mut Model, key: u64, id: &str, title: &str, app: &str) -> Vec<ToplevelChange> {
        assert!(model.ext_new(key));
        model.ext_identifier(key, id);
        model.ext_title(key, title);
        model.ext_app_id(key, app);
        model.ext_done(key)
    }

    fn wlr(
        model: &mut Model,
        key: u64,
        title: &str,
        app: &str,
        state: &[u32],
    ) -> Vec<ToplevelChange> {
        assert!(model.wlr_new(key));
        model.wlr_title(key, title);
        model.wlr_app_id(key, app);
        model.wlr_state(key, WindowState::from_wire(state.iter().copied()));
        model.wlr_done(key)
    }

    fn window(id: &str, title: &str, app: &str) -> Window {
        Window {
            id: id.into(),
            title: title.into(),
            app_id: app.into(),
            state: None,
            control: false,
        }
    }

    #[test]
    fn a_window_is_opened_at_its_first_done_and_not_before() {
        let mut m = Model::new();
        m.ext_new(1);
        m.ext_identifier(1, "a1");
        m.ext_title(1, "Term");
        assert!(m.windows().is_empty(), "nothing is listed before done");
        assert_eq!(
            m.ext_done(1),
            vec![ToplevelChange::Opened(window("a1", "Term", ""))]
        );
        assert_eq!(m.windows(), vec![window("a1", "Term", "")]);
    }

    #[test]
    fn title_changes_apply_at_done_and_report_one_change() {
        let mut m = Model::new();
        ext(&mut m, 1, "a1", "Term", "foot");
        m.ext_title(1, "Term: ls");
        assert_eq!(m.windows()[0].title, "Term", "not yet: no done");
        assert_eq!(
            m.ext_done(1),
            vec![ToplevelChange::Changed(window("a1", "Term: ls", "foot"))]
        );
        assert!(
            m.ext_done(1).is_empty(),
            "a done with nothing new reports nothing"
        );
    }

    #[test]
    fn closed_removes_the_window_and_late_events_are_ignored() {
        let mut m = Model::new();
        ext(&mut m, 1, "a1", "T", "x");
        assert_eq!(m.ext_closed(1), vec![ToplevelChange::Closed("a1".into())]);
        m.ext_title(1, "late");
        assert!(m.ext_done(1).is_empty());
        assert!(m.windows().is_empty());
    }

    #[test]
    fn windows_come_in_the_order_the_compositor_sent_them() {
        let mut m = Model::new();
        ext(&mut m, 5, "c", "C", "");
        ext(&mut m, 2, "a", "A", "");
        ext(&mut m, 9, "b", "B", "");
        let ids: Vec<_> = m.windows().into_iter().map(|w| w.id).collect();
        assert_eq!(ids, ["c", "a", "b"]);
    }

    #[test]
    fn a_unique_pair_joins_the_wlr_handle_for_state_and_control() {
        let mut m = Model::new();
        ext(&mut m, 1, "a1", "Term", "foot");
        let changes = wlr(&mut m, 10, "Term", "foot", &[2]);
        let joined = Window {
            state: Some(WindowState {
                activated: true,
                ..Default::default()
            }),
            control: true,
            ..window("a1", "Term", "foot")
        };
        assert_eq!(changes, vec![ToplevelChange::Changed(joined)]);
        assert_eq!(m.wlr_key("a1"), Some(10));
        // A state change is a change of the window.
        m.wlr_state(10, WindowState::from_wire([1]));
        let changes = m.wlr_done(10);
        assert!(matches!(&changes[..], [ToplevelChange::Changed(w)] if w.state.unwrap().minimized));
    }

    #[test]
    fn two_windows_alike_get_no_match_rather_than_a_guess() {
        let mut m = Model::new();
        ext(&mut m, 1, "a1", "Term", "foot");
        ext(&mut m, 2, "a2", "Term", "foot");
        wlr(&mut m, 10, "Term", "foot", &[]);
        wlr(&mut m, 11, "Term", "foot", &[]);
        assert!(m.windows().iter().all(|w| w.state.is_none() && !w.control));
        assert_eq!(m.wlr_key("a1"), None);
        // One wlr handle for two ext windows is no match either.
        let mut m = Model::new();
        ext(&mut m, 1, "a1", "Term", "foot");
        ext(&mut m, 2, "a2", "Term", "foot");
        wlr(&mut m, 10, "Term", "foot", &[]);
        assert!(m.windows().iter().all(|w| !w.control));
        // And one ext window for two wlr handles.
        let mut m = Model::new();
        ext(&mut m, 1, "a1", "Term", "foot");
        wlr(&mut m, 10, "Term", "foot", &[]);
        wlr(&mut m, 11, "Term", "foot", &[]);
        assert!(m.windows().iter().all(|w| !w.control));
    }

    #[test]
    fn the_match_is_lost_and_found_again_as_titles_change() {
        let mut m = Model::new();
        ext(&mut m, 1, "a1", "Term", "foot");
        wlr(&mut m, 10, "Term", "foot", &[]);
        assert!(m.windows()[0].control);
        m.ext_title(1, "Term: ls");
        let changes = m.ext_done(1);
        assert!(matches!(&changes[..], [ToplevelChange::Changed(w)] if !w.control));
        m.wlr_title(10, "Term: ls");
        let changes = m.wlr_done(10);
        assert!(matches!(&changes[..], [ToplevelChange::Changed(w)] if w.control));
    }

    #[test]
    fn the_ext_key_of_a_listed_window_is_found_until_it_closes() {
        let mut m = Model::new();
        ext(&mut m, 7, "a1", "T", "x");
        ext(&mut m, 9, "a2", "U", "x");
        assert_eq!(m.ext_key("a2"), Some(9));
        assert_eq!(m.ext_key("nope"), None);
        m.ext_closed(9);
        assert_eq!(m.ext_key("a2"), None);
        assert_eq!(m.ext_key("a1"), Some(7));
    }

    #[test]
    fn a_closed_wlr_handle_takes_the_state_away() {
        let mut m = Model::new();
        ext(&mut m, 1, "a1", "T", "x");
        wlr(&mut m, 10, "T", "x", &[0]);
        let changes = m.wlr_closed(10);
        assert!(matches!(&changes[..], [ToplevelChange::Changed(w)] if w.state.is_none()));
        assert_eq!(m.wlr_key("a1"), None);
    }

    #[test]
    fn bad_identifiers_are_not_listed_and_a_repeat_is_ignored() {
        let mut m = Model::new();
        for bad in ["", "a\u{7f}b", "caf\u{e9}", &"x".repeat(33)] {
            assert!(ext(&mut m, 1, bad, "T", "").is_empty(), "{bad:?}");
            m.ext_closed(1);
        }
        let mut m = Model::new();
        ext(&mut m, 1, "same", "One", "");
        // A second handle with an identifier already listed: the first stays.
        assert!(ext(&mut m, 2, "same", "Two", "").is_empty());
        assert_eq!(m.windows().len(), 1);
        assert_eq!(m.windows()[0].title, "One");
        // A repeat of the identifier on one handle is ignored.
        m.ext_identifier(1, "other");
        m.ext_title(1, "One!");
        assert_eq!(
            m.ext_done(1)[0],
            ToplevelChange::Changed(window("same", "One!", ""))
        );
    }

    #[test]
    fn text_is_cut_at_a_character_boundary_and_the_table_is_bounded() {
        let mut m = Model::new();
        let long = "\u{e9}".repeat(MAX_TEXT_BYTES);
        ext(&mut m, 1, "a", &long, "");
        let title = &m.windows()[0].title;
        assert!(title.len() <= MAX_TEXT_BYTES && title.chars().all(|c| c == '\u{e9}'));
        let mut m = Model::new();
        for key in 0..MAX_WINDOWS as u64 {
            assert!(m.ext_new(key));
        }
        assert!(!m.ext_new(MAX_WINDOWS as u64), "past the limit: refused");
        assert!(m.ext_new(0), "an existing key is not a new window");
    }

    #[test]
    fn the_baseline_reports_nothing_and_later_changes_are_relative_to_it() {
        let mut m = Model::new();
        m.ext_new(1);
        m.ext_identifier(1, "a");
        m.ext_title(1, "T");
        m.ext_done(1);
        m.baseline();
        m.ext_title(1, "U");
        assert_eq!(
            m.ext_done(1),
            vec![ToplevelChange::Changed(window("a", "U", ""))]
        );
    }

    #[test]
    fn state_names_follow_a_fixed_order_and_unknown_values_are_ignored() {
        let state = WindowState::from_wire([3, 0, 99]);
        assert_eq!(state.names(), ["maximized", "fullscreen"]);
    }
}
