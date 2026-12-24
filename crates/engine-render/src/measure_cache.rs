//! A bounded memo of `TextRenderer::measure`: the `(width, height)` a text takes, kept by every
//! input of the measurement, so a layout pass that asks again for an unchanged text does not
//! shape and break it again.
//!
//! The key is exact, not a hash: the text and every styling input are stored and compared
//! (`memcmp` of the text; floats by their bits), and the hash only picks the bucket. A hit is
//! the answer a fresh measurement would give, for as long as the fonts are the same: the cache
//! is emptied when they change (`MeasureCache::sync`).
//!
//! One entry is one text with one styling (everything but the width). It holds the answers at the
//! last few widths it was measured at, and sometimes one more: the *natural* answer, the size at
//! every width from `n` up (see `MeasureCache::insert`), which is how a text measured at one
//! width that fits it is known at all the wider ones.

use std::collections::HashMap;
use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hash, Hasher};

use engine_core::FontSettings;
use engine_core::TextSpan;

/// The most entries kept (one per text and styling).
pub(crate) const MAX_ENTRIES: usize = 4096;

/// The most memory kept, by `Entry::bytes`' estimate.
pub(crate) const MAX_BYTES: usize = 2 << 20;

/// The widths one entry remembers answers for; a text measured at more of them (a window being
/// resized, with the text wrapping at each) forgets the oldest.
const WIDTHS_PER_ENTRY: usize = 8;

/// Everything but the width and the fonts that decides a measurement, borrowed from the caller.
#[derive(Clone, Copy)]
pub(crate) struct MeasureKey<'a> {
    pub content: &'a str,
    pub family: &'a str,
    pub weight: f32,
    pub size: f32,
    pub line_height: Option<f32>,
    pub italic: bool,
    pub letter_spacing: f32,
    pub font_settings: &'a FontSettings,
    pub wrap: bool,
    pub max_lines: Option<usize>,
    pub ellipsis: bool,
    pub spans: &'a [TextSpan],
}

impl MeasureKey<'_> {
    /// The bucket the key's entry is in. Not the identity: `Entry::matches` is.
    fn hash(&self, hasher: &RandomState) -> u64 {
        let mut state = hasher.build_hasher();
        self.content.hash(&mut state);
        self.family.hash(&mut state);
        self.weight.to_bits().hash(&mut state);
        self.size.to_bits().hash(&mut state);
        self.line_height.map(f32::to_bits).hash(&mut state);
        self.italic.hash(&mut state);
        self.letter_spacing.to_bits().hash(&mut state);
        self.font_settings.hash(&mut state);
        self.wrap.hash(&mut state);
        self.max_lines.hash(&mut state);
        self.ellipsis.hash(&mut state);
        self.spans.len().hash(&mut state);
        state.finish()
    }

    /// The memory an entry of this key takes, about (its owned copies, and the answers).
    fn bytes(&self) -> usize {
        let spans: usize = self
            .spans
            .iter()
            .map(|span| {
                std::mem::size_of::<TextSpan>()
                    + span.font_family.as_ref().map_or(0, String::len)
                    + settings_bytes(&span.font_settings)
                    + span.link.as_ref().map_or(0, String::len)
            })
            .sum();
        std::mem::size_of::<Entry>()
            + WIDTHS_PER_ENTRY * std::mem::size_of::<(u32, (f32, f32))>()
            + self.content.len()
            + self.family.len()
            + settings_bytes(self.font_settings)
            + spans
    }

    /// Whether the key can be compared with itself: a span with a NaN in it is never equal to
    /// anything, itself included, so an entry for it could never be found again.
    #[allow(clippy::eq_op)] // the self-comparison is the point: NaN != NaN
    fn comparable(&self) -> bool {
        self.spans.iter().all(|span| span == span)
    }
}

/// The heap an entry keeps for `settings`, about.
fn settings_bytes(settings: &FontSettings) -> usize {
    settings.features.len() * std::mem::size_of::<(engine_core::FontTag, u16)>()
        + settings.variations.len() * std::mem::size_of::<(engine_core::FontTag, f32)>()
}

struct Entry {
    content: Box<str>,
    family: Box<str>,
    weight: u32,
    size: u32,
    line_height: Option<u32>,
    italic: bool,
    letter_spacing: u32,
    font_settings: FontSettings,
    wrap: bool,
    max_lines: Option<usize>,
    ellipsis: bool,
    spans: Box<[TextSpan]>,
    bytes: usize,
    /// When the entry was last found or written, by the cache's `tick`.
    used: u64,
    /// `(n, size)`: at every width `>= n` the measured size is `size`.
    natural: Option<(f32, (f32, f32))>,
    /// `(width bits, size)`, at most `WIDTHS_PER_ENTRY`, the oldest first.
    sized: Vec<(u32, (f32, f32))>,
}

impl Entry {
    fn new(key: &MeasureKey<'_>) -> Self {
        Self {
            content: key.content.into(),
            family: key.family.into(),
            weight: key.weight.to_bits(),
            size: key.size.to_bits(),
            line_height: key.line_height.map(f32::to_bits),
            italic: key.italic,
            letter_spacing: key.letter_spacing.to_bits(),
            font_settings: key.font_settings.clone(),
            wrap: key.wrap,
            max_lines: key.max_lines,
            ellipsis: key.ellipsis,
            spans: key.spans.into(),
            bytes: key.bytes(),
            used: 0,
            natural: None,
            sized: Vec::with_capacity(WIDTHS_PER_ENTRY),
        }
    }

    fn matches(&self, key: &MeasureKey<'_>) -> bool {
        self.content.len() == key.content.len()
            && self.size == key.size.to_bits()
            && self.weight == key.weight.to_bits()
            && self.line_height == key.line_height.map(f32::to_bits)
            && self.letter_spacing == key.letter_spacing.to_bits()
            && self.font_settings == *key.font_settings
            && self.italic == key.italic
            && self.wrap == key.wrap
            && self.max_lines == key.max_lines
            && self.ellipsis == key.ellipsis
            && *self.family == *key.family
            && *self.spans == *key.spans
            && *self.content == *key.content
    }

    /// The size measured at `width`, if this entry knows it: it was measured at exactly that
    /// width, or the width is one the natural answer covers.
    fn answer(&self, width: f32) -> Option<(f32, f32)> {
        let bits = width.to_bits();
        if let Some(&(_, size)) = self.sized.iter().find(|(at, _)| *at == bits) {
            return Some(size);
        }
        self.natural
            .filter(|&(from, _)| width >= from)
            .map(|(_, size)| size)
    }
}

/// See the module's own text.
pub(crate) struct MeasureCache {
    hasher: RandomState,
    buckets: HashMap<u64, Vec<Entry>>,
    len: usize,
    bytes: usize,
    /// Counts every use of an entry, so the least recently used is the smallest.
    tick: u64,
    /// The fonts the entries were measured with: the process-wide registry's generation and the
    /// renderer's own.
    fonts: (u64, u64),
    max_entries: usize,
    max_bytes: usize,
}

impl MeasureCache {
    pub(crate) fn new() -> Self {
        Self::with_limits(MAX_ENTRIES, MAX_BYTES)
    }

    pub(crate) fn with_limits(max_entries: usize, max_bytes: usize) -> Self {
        Self {
            hasher: RandomState::new(),
            buckets: HashMap::new(),
            len: 0,
            bytes: 0,
            tick: 0,
            fonts: (0, 0),
            max_entries,
            max_bytes,
        }
    }

    /// Entries held.
    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.len
    }

    /// The memory the entries take, by estimate.
    #[cfg(test)]
    pub(crate) fn bytes(&self) -> usize {
        self.bytes
    }

    /// Forgets everything measured with other fonts than `fonts` (the registry's generation and
    /// the renderer's own, see `TextRenderer::measure`).
    pub(crate) fn sync(&mut self, fonts: (u64, u64)) {
        if self.fonts != fonts {
            self.fonts = fonts;
            self.buckets.clear();
            self.len = 0;
            self.bytes = 0;
        }
    }

    /// The bucket of `key`, to pass to `get` and `insert`.
    pub(crate) fn hash(&self, key: &MeasureKey<'_>) -> u64 {
        key.hash(&self.hasher)
    }

    /// The size measured for `key` at `width`, if the cache has it.
    pub(crate) fn get(
        &mut self,
        hash: u64,
        key: &MeasureKey<'_>,
        width: f32,
    ) -> Option<(f32, f32)> {
        let entry = self
            .buckets
            .get_mut(&hash)?
            .iter_mut()
            .find(|entry| entry.matches(key))?;
        let size = entry.answer(width)?;
        self.tick += 1;
        entry.used = self.tick;
        Some(size)
    }

    /// Records that `key` measured `size` at `width`. With `natural: Some(n)` it also records
    /// that the size is the same at every width from `n` up: the caller says so only when it
    /// proved it (`TextRenderer::measure`'s `fitting_advance`), and `n <= width`.
    pub(crate) fn insert(
        &mut self,
        hash: u64,
        key: &MeasureKey<'_>,
        width: f32,
        size: (f32, f32),
        natural: Option<f32>,
    ) {
        if !key.comparable() || key.bytes() > self.max_bytes / 16 {
            return;
        }
        self.tick += 1;
        let tick = self.tick;
        let bucket = self.buckets.entry(hash).or_default();
        let at = match bucket.iter().position(|entry| entry.matches(key)) {
            Some(at) => at,
            None => {
                let entry = Entry::new(key);
                self.len += 1;
                self.bytes += entry.bytes;
                bucket.push(entry);
                bucket.len() - 1
            }
        };
        let entry = &mut bucket[at];
        entry.used = tick;
        if let Some(from) = natural {
            // The entry then answers every width from `from` up: a smaller `from` covers more.
            if entry.natural.is_none_or(|(old, _)| from < old) {
                entry.natural = Some((from, size));
            }
        }
        // A width the natural size answers needs no answer of its own.
        if entry.natural.is_none_or(|(from, _)| width < from) {
            let bits = width.to_bits();
            if let Some(known) = entry.sized.iter_mut().find(|(at, _)| *at == bits) {
                known.1 = size;
            } else {
                if entry.sized.len() == WIDTHS_PER_ENTRY {
                    entry.sized.remove(0);
                }
                entry.sized.push((bits, size));
            }
        }
        self.evict();
    }

    /// While over a limit, drops the least recently used half of the entries.
    fn evict(&mut self) {
        while self.len > self.max_entries || self.bytes > self.max_bytes {
            // Every use has its own tick, so the median splits the entries in two exactly.
            let mut used: Vec<u64> = self
                .buckets
                .values()
                .flatten()
                .map(|entry| entry.used)
                .collect();
            let middle = used.len() / 2;
            let (_, &mut cutoff, _) = used.select_nth_unstable(middle);
            let mut len = 0;
            let mut bytes = 0;
            self.buckets.retain(|_, bucket| {
                bucket.retain(|entry| entry.used > cutoff);
                for entry in bucket.iter() {
                    len += 1;
                    bytes += entry.bytes;
                }
                !bucket.is_empty()
            });
            self.len = len;
            self.bytes = bytes;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    static NONE: FontSettings = FontSettings {
        features: Vec::new(),
        variations: Vec::new(),
        tabs: None,
    };

    fn key<'a>(content: &'a str, spans: &'a [TextSpan]) -> MeasureKey<'a> {
        MeasureKey {
            content,
            family: "Roboto",
            weight: 400.0,
            size: 14.0,
            line_height: None,
            italic: false,
            letter_spacing: 0.0,
            font_settings: &NONE,
            wrap: true,
            max_lines: None,
            ellipsis: false,
            spans,
        }
    }

    fn get(cache: &mut MeasureCache, key: &MeasureKey<'_>, width: f32) -> Option<(f32, f32)> {
        let hash = cache.hash(key);
        cache.get(hash, key, width)
    }

    fn put(
        cache: &mut MeasureCache,
        key: &MeasureKey<'_>,
        width: f32,
        size: (f32, f32),
        natural: Option<f32>,
    ) {
        let hash = cache.hash(key);
        cache.insert(hash, key, width, size, natural);
    }

    #[test]
    fn an_exact_width_is_found_and_another_is_not() {
        let mut cache = MeasureCache::new();
        let k = key("hello", &[]);
        assert_eq!(get(&mut cache, &k, 100.0), None);
        put(&mut cache, &k, 100.0, (40.0, 17.0), None);
        assert_eq!(get(&mut cache, &k, 100.0), Some((40.0, 17.0)));
        assert_eq!(get(&mut cache, &k, 101.0), None);
        assert_eq!(get(&mut cache, &k, f32::NAN), None);
    }

    #[test]
    fn every_input_of_the_key_separates_entries() {
        let mut cache = MeasureCache::new();
        let base = key("hello", &[]);
        put(&mut cache, &base, 100.0, (1.0, 1.0), None);
        let spans = [TextSpan {
            start: 0,
            end: 2,
            weight: Some(700.0),
            ..Default::default()
        }];
        let tnum = FontSettings {
            features: vec![(*b"tnum", 1)],
            variations: Vec::new(),
            tabs: None,
        };
        let wght = FontSettings {
            features: Vec::new(),
            variations: vec![(*b"wght", 650.0)],
            tabs: None,
        };
        let settings_spans = [TextSpan {
            start: 0,
            end: 2,
            font_settings: tnum.clone(),
            ..Default::default()
        }];
        let variants = [
            key("hellp", &[]),
            key("hello!", &[]),
            MeasureKey {
                family: "Hack",
                ..base
            },
            MeasureKey {
                weight: 500.0,
                ..base
            },
            MeasureKey { size: 15.0, ..base },
            MeasureKey {
                line_height: Some(1.5),
                ..base
            },
            MeasureKey {
                italic: true,
                ..base
            },
            MeasureKey {
                letter_spacing: 1.0,
                ..base
            },
            MeasureKey {
                wrap: false,
                ..base
            },
            MeasureKey {
                max_lines: Some(1),
                ..base
            },
            MeasureKey {
                ellipsis: true,
                ..base
            },
            key("hello", &spans),
            MeasureKey {
                font_settings: &tnum,
                ..base
            },
            MeasureKey {
                font_settings: &wght,
                ..base
            },
            key("hello", &settings_spans),
        ];
        for variant in &variants {
            assert_eq!(get(&mut cache, variant, 100.0), None);
        }
        assert_eq!(get(&mut cache, &base, 100.0), Some((1.0, 1.0)));
    }

    #[test]
    fn a_text_with_spans_is_found_by_equal_spans() {
        let mut cache = MeasureCache::new();
        let spans = [TextSpan {
            start: 1,
            end: 3,
            italic: Some(true),
            ..Default::default()
        }];
        put(&mut cache, &key("hello", &spans), 50.0, (3.0, 4.0), None);
        let same = spans.clone();
        assert_eq!(
            get(&mut cache, &key("hello", &same), 50.0),
            Some((3.0, 4.0))
        );
        let moved = [TextSpan {
            start: 1,
            end: 4,
            ..spans[0].clone()
        }];
        assert_eq!(get(&mut cache, &key("hello", &moved), 50.0), None);
    }

    #[test]
    fn a_natural_size_answers_every_width_from_its_start() {
        let mut cache = MeasureCache::new();
        let k = key("hello", &[]);
        put(&mut cache, &k, f32::MAX, (40.0, 17.0), Some(41.5));
        assert_eq!(get(&mut cache, &k, 41.5), Some((40.0, 17.0)));
        assert_eq!(get(&mut cache, &k, 1000.0), Some((40.0, 17.0)));
        assert_eq!(get(&mut cache, &k, f32::INFINITY), Some((40.0, 17.0)));
        assert_eq!(get(&mut cache, &k, 41.4), None);
        assert_eq!(get(&mut cache, &k, 0.0), None);
        assert_eq!(get(&mut cache, &k, f32::NAN), None);
        // The width it was measured at needs no entry of its own.
        assert!(cache.buckets.values().flatten().all(|e| e.sized.is_empty()));
    }

    #[test]
    fn a_smaller_natural_start_replaces_a_larger_one_and_not_the_other_way() {
        let mut cache = MeasureCache::new();
        let k = key("hello", &[]);
        put(&mut cache, &k, 100.0, (40.0, 17.0), Some(60.0));
        put(&mut cache, &k, 50.0, (40.0, 17.0), Some(45.0));
        assert_eq!(get(&mut cache, &k, 46.0), Some((40.0, 17.0)));
        put(&mut cache, &k, 200.0, (40.0, 17.0), Some(80.0));
        assert_eq!(get(&mut cache, &k, 46.0), Some((40.0, 17.0)));
    }

    #[test]
    fn an_entry_remembers_the_last_few_widths() {
        let mut cache = MeasureCache::new();
        let k = key("hello", &[]);
        let extra = 2;
        for width in 0..WIDTHS_PER_ENTRY + extra {
            put(&mut cache, &k, width as f32, (width as f32, 1.0), None);
        }
        assert_eq!(cache.len(), 1);
        for width in 0..extra {
            assert_eq!(get(&mut cache, &k, width as f32), None);
        }
        for width in extra..WIDTHS_PER_ENTRY + extra {
            assert_eq!(get(&mut cache, &k, width as f32), Some((width as f32, 1.0)));
        }
        // The same width again replaces its answer.
        let newest = (WIDTHS_PER_ENTRY + extra - 1) as f32;
        put(&mut cache, &k, newest, (9.0, 9.0), None);
        assert_eq!(get(&mut cache, &k, newest), Some((9.0, 9.0)));
        assert_eq!(get(&mut cache, &k, extra as f32), Some((extra as f32, 1.0)));
    }

    #[test]
    fn a_change_of_fonts_empties_the_cache() {
        let mut cache = MeasureCache::new();
        cache.sync((1, 1));
        let k = key("hello", &[]);
        put(&mut cache, &k, 100.0, (1.0, 1.0), None);
        cache.sync((1, 1));
        assert_eq!(get(&mut cache, &k, 100.0), Some((1.0, 1.0)));
        cache.sync((2, 1));
        assert_eq!(cache.len(), 0);
        assert_eq!(cache.bytes(), 0);
        assert_eq!(get(&mut cache, &k, 100.0), None);
        put(&mut cache, &k, 100.0, (2.0, 2.0), None);
        cache.sync((2, 2));
        assert_eq!(get(&mut cache, &k, 100.0), None);
    }

    #[test]
    fn the_cache_stays_within_its_limits_and_drops_the_least_recently_used() {
        let mut cache = MeasureCache::with_limits(100, usize::MAX);
        let texts: Vec<String> = (0..1000).map(|i| format!("text number {i}")).collect();
        for (i, text) in texts.iter().enumerate() {
            put(&mut cache, &key(text, &[]), 10.0, (i as f32, 1.0), None);
            assert!(cache.len() <= 100, "{} entries", cache.len());
            // The first text is used again and again: it is never the least recently used.
            if i % 10 == 0 {
                assert_eq!(
                    get(&mut cache, &key(&texts[0], &[]), 10.0),
                    Some((0.0, 1.0)),
                    "after {i} texts"
                );
            }
        }
        assert!(cache.len() >= 50, "{} entries", cache.len());
        assert_eq!(
            get(&mut cache, &key(&texts[999], &[]), 10.0),
            Some((999.0, 1.0))
        );
        assert_eq!(get(&mut cache, &key(&texts[1], &[]), 10.0), None);

        let mut small = MeasureCache::with_limits(usize::MAX, 16 << 10);
        for (i, text) in texts.iter().enumerate() {
            put(&mut small, &key(text, &[]), 10.0, (i as f32, 1.0), None);
            assert!(small.bytes() <= 16 << 10, "{} bytes", small.bytes());
        }
        assert!(small.len() > 10);
    }

    #[test]
    fn the_byte_estimate_follows_what_is_dropped() {
        let mut cache = MeasureCache::with_limits(10, usize::MAX);
        for i in 0..100 {
            put(
                &mut cache,
                &key(&format!("t{i}"), &[]),
                1.0,
                (1.0, 1.0),
                None,
            );
        }
        let held: usize = cache.buckets.values().flatten().map(|e| e.bytes).sum();
        assert_eq!(cache.bytes(), held);
        assert_eq!(
            cache.len(),
            cache.buckets.values().map(Vec::len).sum::<usize>()
        );
    }

    #[test]
    fn a_text_too_large_to_keep_is_not_kept() {
        // At most a sixteenth of the memory limit, 4 KiB, for one entry.
        let mut cache = MeasureCache::with_limits(100, 64 << 10);
        let huge = "x".repeat(8192);
        put(&mut cache, &key(&huge, &[]), 1.0, (1.0, 1.0), None);
        assert_eq!(cache.len(), 0);
        assert_eq!(get(&mut cache, &key(&huge, &[]), 1.0), None);
        let small = "x".repeat(100);
        put(&mut cache, &key(&small, &[]), 1.0, (1.0, 1.0), None);
        assert_eq!(get(&mut cache, &key(&small, &[]), 1.0), Some((1.0, 1.0)));
    }

    #[test]
    fn spans_that_are_never_equal_to_themselves_are_not_kept() {
        let mut cache = MeasureCache::new();
        let spans = [TextSpan {
            end: 1,
            weight: Some(f32::NAN),
            ..Default::default()
        }];
        for _ in 0..3 {
            put(&mut cache, &key("a", &spans), 1.0, (1.0, 1.0), None);
        }
        assert_eq!(cache.len(), 0);
    }
}
