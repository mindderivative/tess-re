//! What the idle watch needs on every platform: the timeout rules, the change type and the state
//! of the live watches ([`WatchSet`]). No Wayland in here; the thread that speaks
//! `ext_idle_notifier_v1` is `idle_host.rs` (Linux only).
//!
//! **Privacy.** Whether the user is idle is an activity signal. The protocol lets any client
//! observe it; nothing but a boolean per watch leaves this module.

use std::collections::HashMap;

/// Live watches an app may hold at once.
pub const MAX_WATCHES: usize = 8;
/// The longest timeout: 24 days, which fits the protocol's `u32` milliseconds.
pub const MAX_SECONDS: f64 = 24.0 * 24.0 * 3600.0;

/// Why a timeout was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TimeoutError {
    /// NaN, infinite, zero or negative.
    NotPositive,
    /// More than [`MAX_SECONDS`].
    TooLong,
}

/// `seconds` as the protocol's milliseconds, rounded up (a timeout never fires early, and never
/// becomes 0, which would mean "idle at once"). Refuses what is not a finite positive number of
/// at most [`MAX_SECONDS`].
pub fn timeout_ms(seconds: f64) -> Result<u32, TimeoutError> {
    if !seconds.is_finite() || seconds <= 0.0 {
        return Err(TimeoutError::NotPositive);
    }
    if seconds > MAX_SECONDS {
        return Err(TimeoutError::TooLong);
    }
    // At most 2_073_600_000, so the cast cannot lose anything.
    Ok(((seconds * 1000.0).ceil() as u32).max(1))
}

/// A watch changed state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IdleChange {
    /// The id the caller gave the watch.
    pub id: u64,
    /// `true`: the seat went idle; `false`: it resumed.
    pub idle: bool,
}

/// Why starting the thread or adding a watch failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IdleError {
    /// No Wayland connection (no display, or a compositor that refused us).
    NoDisplay,
    /// The compositor has no `ext_idle_notifier_v1`, or no seat.
    NoProtocol,
    /// The thread could not be started, or did not answer in time, or has ended.
    Thread,
    /// Already [`MAX_WATCHES`] live watches, or the id is in use.
    Refused,
}

/// The state of the live watches, with no Wayland in it: what the thread consults for each
/// protocol event, and what the tests drive.
#[derive(Default)]
pub struct WatchSet {
    idle: HashMap<u64, bool>,
}

impl WatchSet {
    /// Starts tracking `id` (not idle). `false` when [`MAX_WATCHES`] are live or `id` is.
    pub fn add(&mut self, id: u64) -> bool {
        if self.idle.len() >= MAX_WATCHES || self.idle.contains_key(&id) {
            return false;
        }
        self.idle.insert(id, false);
        true
    }

    /// Stops tracking `id`. `false` when it was not tracked (so closing twice is harmless).
    pub fn remove(&mut self, id: u64) -> bool {
        self.idle.remove(&id).is_some()
    }

    /// Records the compositor's word for `id`. Returns the change to report, or `None` for an
    /// unknown watch or a repeat of the state it already has.
    pub fn apply(&mut self, id: u64, idle: bool) -> Option<IdleChange> {
        let state = self.idle.get_mut(&id)?;
        if *state == idle {
            return None;
        }
        *state = idle;
        Some(IdleChange { id, idle })
    }

    pub fn len(&self) -> usize {
        self.idle.len()
    }

    pub fn is_empty(&self) -> bool {
        self.idle.is_empty()
    }
}

/// Changes waiting for the app's loop, one entry per watch: a newer state of a watch replaces
/// the older one in place, so the queue holds at most one entry per live watch and no watch's
/// last state can be lost. Entries come out in the order their watch first changed.
#[derive(Default)]
pub struct Coalesced {
    order: Vec<u64>,
    state: HashMap<u64, bool>,
}

impl Coalesced {
    pub fn push(&mut self, change: IdleChange) {
        if self.state.insert(change.id, change.idle).is_none() {
            self.order.push(change.id);
        }
    }

    /// Drops what is waiting for `id` (a closed watch).
    pub fn forget(&mut self, id: u64) {
        if self.state.remove(&id).is_some() {
            self.order.retain(|queued| *queued != id);
        }
    }

    /// Everything waiting, oldest first, leaving the queue empty.
    pub fn take(&mut self) -> Vec<IdleChange> {
        let state = std::mem::take(&mut self.state);
        std::mem::take(&mut self.order)
            .into_iter()
            .filter_map(|id| state.get(&id).map(|idle| IdleChange { id, idle: *idle }))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn idle_timeout_must_be_finite_positive_and_at_most_24_days() {
        assert_eq!(timeout_ms(1.0), Ok(1000));
        assert_eq!(timeout_ms(0.0004), Ok(1));
        assert_eq!(timeout_ms(1.0004), Ok(1001));
        assert_eq!(timeout_ms(MAX_SECONDS), Ok(2_073_600_000));
        for bad in [0.0, -1.0, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            assert_eq!(timeout_ms(bad), Err(TimeoutError::NotPositive), "{bad}");
        }
        assert_eq!(timeout_ms(MAX_SECONDS + 1.0), Err(TimeoutError::TooLong));
        assert_eq!(timeout_ms(1e300), Err(TimeoutError::TooLong));
    }

    #[test]
    fn idle_duplicate_events_are_ignored() {
        let mut set = WatchSet::default();
        assert!(set.add(1));
        // Resumed while not idle: nothing.
        assert_eq!(set.apply(1, false), None);
        assert_eq!(set.apply(1, true), Some(IdleChange { id: 1, idle: true }));
        assert_eq!(set.apply(1, true), None);
        assert_eq!(set.apply(1, false), Some(IdleChange { id: 1, idle: false }));
        assert_eq!(set.apply(1, false), None);
    }

    #[test]
    fn idle_unknown_and_removed_watches_report_nothing_and_remove_is_idempotent() {
        let mut set = WatchSet::default();
        assert_eq!(set.apply(9, true), None);
        assert!(set.add(9));
        assert!(set.remove(9));
        assert!(!set.remove(9));
        assert_eq!(set.apply(9, true), None);
        assert!(set.is_empty());
    }

    #[test]
    fn idle_watch_limit_and_id_reuse() {
        let mut set = WatchSet::default();
        for id in 0..MAX_WATCHES as u64 {
            assert!(set.add(id));
        }
        assert_eq!(set.len(), MAX_WATCHES);
        assert!(!set.add(100), "the ninth watch is refused");
        assert!(!set.add(0), "an id in use is refused");
        assert!(set.remove(3));
        assert!(set.add(100), "a closed watch frees its slot");
    }

    #[test]
    fn idle_each_watch_has_its_own_state() {
        let mut set = WatchSet::default();
        assert!(set.add(1));
        assert!(set.add(2));
        assert!(set.apply(1, true).is_some());
        assert_eq!(set.apply(2, false), None);
        assert!(set.apply(2, true).is_some());
    }

    #[test]
    fn idle_coalesced_keeps_the_latest_state_per_watch_in_first_change_order() {
        let mut queue = Coalesced::default();
        let change = |id, idle| IdleChange { id, idle };
        queue.push(change(2, true));
        queue.push(change(1, true));
        queue.push(change(2, false));
        queue.push(change(2, true));
        for _ in 0..1000 {
            queue.push(change(1, false));
            queue.push(change(1, true));
        }
        assert_eq!(queue.take(), [change(2, true), change(1, true)]);
        assert!(queue.take().is_empty());
        queue.push(change(3, false));
        queue.push(change(4, true));
        queue.forget(3);
        queue.forget(9);
        assert_eq!(queue.take(), [change(4, true)]);
    }
}
