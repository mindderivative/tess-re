//! OpenType feature and variable-axis settings of a run of text: `font_features` (`tnum`,
//! `smcp`, `liga`, ...) and `font_variations` (`wght`, `wdth`, ...). Kept in one small value that
//! a text node, a text input and each of their styled ranges carries. The default (no features and
//! no variations) is two empty vectors: no allocation, and every cache key and fingerprint that
//! includes the value sees the same bytes as before the value existed.
//!
//! Settings are stored normalized (sorted by tag, one entry per tag, the last one given winning),
//! so two spellings of the same settings compare, hash and shape alike.

use std::hash::{Hash, Hasher};

/// An OpenType tag: four printable ASCII bytes.
pub type FontTag = [u8; 4];

/// The OpenType features and variation-axis values of a run of text.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FontSettings {
    /// Feature tag and value (`0` off, `1` on, more for alternates), sorted by tag, unique.
    pub features: Vec<(FontTag, u16)>,
    /// Axis tag and value, sorted by tag, unique, every value finite.
    pub variations: Vec<(FontTag, f32)>,
    /// A node's `tab_stops`, `None` for a list that is empty (tabs count `tab_width` columns). It
    /// is not a font setting; it is here because every layout key already holds these. Only a
    /// node's own settings set it, never a span's.
    pub tabs: Option<TabStops>,
}

/// Explicit tab stops: `stops` in logical pixels from the start of the line, strictly ascending,
/// and past the last one the node's `tab_width`.
#[derive(Clone, Debug, PartialEq)]
pub struct TabStops {
    pub stops: Vec<f32>,
    pub width: u32,
}

impl FontSettings {
    /// Whether this is the default: no feature and no variation.
    pub fn is_empty(&self) -> bool {
        self.features.is_empty() && self.variations.is_empty()
    }

    /// `features` normalized (see `normalize_features`) as the settings' features.
    pub fn set_features(&mut self, features: Vec<(FontTag, u16)>) {
        self.features = normalize_features(features);
    }

    /// `variations` normalized (see `normalize_variations`) as the settings' variations.
    pub fn set_variations(&mut self, variations: Vec<(FontTag, f32)>) {
        self.variations = normalize_variations(variations);
    }
}

// Every variation value is finite (`check_variation_value`, and nothing else builds one), so the
// derived `PartialEq` is reflexive and equal settings hash alike by the bits of their values.
impl Eq for FontSettings {}

impl Hash for FontSettings {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.features.hash(state);
        if let Some(tabs) = &self.tabs {
            tabs.width.hash(state);
            // Every stop is finite and above zero, so equal stops have equal bits.
            for stop in &tabs.stops {
                stop.to_bits().hash(state);
            }
        }
        self.variations.len().hash(state);
        for (tag, value) in &self.variations {
            tag.hash(state);
            // `-0.0 == 0.0` but their bits differ: fold them, so equal values hash alike.
            let value = if *value == 0.0 { 0.0 } else { *value };
            value.to_bits().hash(state);
        }
    }
}

/// Sorts by tag and keeps one entry per tag, the last given.
pub fn normalize_features(mut features: Vec<(FontTag, u16)>) -> Vec<(FontTag, u16)> {
    // A stable sort keeps the given order among equal tags, so the last of them is the one kept.
    features.sort_by_key(|(tag, _)| *tag);
    let mut out: Vec<(FontTag, u16)> = Vec::with_capacity(features.len());
    for entry in features {
        match out.last_mut() {
            Some(last) if last.0 == entry.0 => *last = entry,
            _ => out.push(entry),
        }
    }
    out
}

/// Sorts by tag and keeps one entry per tag, the last given.
pub fn normalize_variations(mut variations: Vec<(FontTag, f32)>) -> Vec<(FontTag, f32)> {
    variations.sort_by_key(|(tag, _)| *tag);
    let mut out: Vec<(FontTag, f32)> = Vec::with_capacity(variations.len());
    for entry in variations {
        match out.last_mut() {
            Some(last) if last.0 == entry.0 => *last = entry,
            _ => out.push(entry),
        }
    }
    out
}

/// `tag` as an OpenType tag: exactly four printable ASCII characters.
pub fn check_tag(tag: &str) -> Result<FontTag, String> {
    let bytes = tag.as_bytes();
    if bytes.len() != 4 || !bytes.iter().all(|b| (0x20..=0x7E).contains(b)) {
        return Err(format!(
            "tag {tag:?} must be exactly 4 printable ASCII characters"
        ));
    }
    Ok([bytes[0], bytes[1], bytes[2], bytes[3]])
}

/// `value` as a variation-axis value: finite.
pub fn check_variation_value(tag: &str, value: f64) -> Result<f32, String> {
    let narrowed = value as f32;
    if !value.is_finite() || !narrowed.is_finite() {
        return Err(format!("axis {tag:?} needs a finite number, got {value}"));
    }
    Ok(narrowed)
}

/// A feature value as an `u16`.
pub fn check_feature_value(tag: &str, value: i64) -> Result<u16, String> {
    u16::try_from(value).map_err(|_| format!("feature {tag:?} value {value} is outside 0 to 65535"))
}

/// One `tag value?` entry of a CSS-like list: the tag (optionally in single or double quotes) and
/// the rest of the entry, trimmed.
fn split_entry(entry: &str) -> Result<(String, &str), String> {
    let entry = entry.trim();
    if entry.is_empty() {
        return Err("an empty entry (a stray comma)".to_string());
    }
    let (tag, rest) = match entry.chars().next() {
        Some(quote @ ('\'' | '"')) => {
            let inner = &entry[1..];
            let close = inner
                .find(quote)
                .ok_or_else(|| format!("unterminated quote in {entry:?}"))?;
            (&inner[..close], &inner[close + 1..])
        }
        _ => match entry.find(char::is_whitespace) {
            Some(at) => (&entry[..at], &entry[at..]),
            None => (entry, ""),
        },
    };
    check_tag(tag)?;
    Ok((tag.to_string(), rest.trim()))
}

/// Parses a CSS-like feature list, `tnum, smcp, liga 0, "ss01" 2, calt off`: each entry a tag
/// (quotes optional) and an optional value (an integer, `on` or `off`; none is `1`). An empty
/// string is no features. The result is normalized.
pub fn parse_features(source: &str) -> Result<Vec<(FontTag, u16)>, String> {
    if source.trim().is_empty() {
        return Ok(Vec::new());
    }
    let mut out = Vec::new();
    for entry in source.split(',') {
        let (tag, rest) = split_entry(entry)?;
        let value = match rest {
            "" | "on" => 1,
            "off" => 0,
            number => {
                let parsed: i64 = number.parse().map_err(|_| {
                    format!("feature {tag:?} value {number:?} must be an integer, on or off")
                })?;
                i64::from(check_feature_value(&tag, parsed)?)
            }
        };
        out.push((check_tag(&tag)?, value as u16));
    }
    Ok(normalize_features(out))
}

/// Parses a CSS-like variation list, `'wght' 650, "wdth" 90.5`: each entry a tag (quotes
/// optional) and a finite number. An empty string is no variations. The result is normalized.
pub fn parse_variations(source: &str) -> Result<Vec<(FontTag, f32)>, String> {
    if source.trim().is_empty() {
        return Ok(Vec::new());
    }
    let mut out = Vec::new();
    for entry in source.split(',') {
        let (tag, rest) = split_entry(entry)?;
        if rest.is_empty() {
            return Err(format!("axis {tag:?} needs a value"));
        }
        let parsed: f64 = rest
            .parse()
            .map_err(|_| format!("axis {tag:?} value {rest:?} must be a number"))?;
        out.push((check_tag(&tag)?, check_variation_value(&tag, parsed)?));
    }
    Ok(normalize_variations(out))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hash_of(settings: &FontSettings) -> u64 {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        settings.hash(&mut h);
        h.finish()
    }

    #[test]
    fn features_parse_from_css_like_text() {
        let parsed = parse_features("tnum, smcp, liga 0, ss01 2, 'calt' off, \"kern\" on").unwrap();
        assert_eq!(
            parsed,
            vec![
                (*b"calt", 0),
                (*b"kern", 1),
                (*b"liga", 0),
                (*b"smcp", 1),
                (*b"ss01", 2),
                (*b"tnum", 1),
            ]
        );
        assert!(parse_features("").unwrap().is_empty());
        assert!(parse_features("  ").unwrap().is_empty());
    }

    #[test]
    fn features_reject_bad_input_naming_the_problem() {
        for (source, needle) in [
            ("tnu", "tnu"),
            ("tnum1", "tnum1"),
            ("tnum, ", "empty entry"),
            ("tnum,, smcp", "empty entry"),
            ("tnum 70000", "tnum"),
            ("tnum -1", "tnum"),
            ("tnum 1.5", "integer"),
            ("tnum maybe", "maybe"),
            ("'tnum", "quote"),
            ("tn\u{e9}m", "printable ASCII"),
        ] {
            let err = parse_features(source).expect_err(source);
            assert!(err.contains(needle), "{source:?}: {err}");
        }
    }

    #[test]
    fn variations_parse_from_css_like_text() {
        let parsed = parse_variations("'wght' 650, wdth 90.5").unwrap();
        assert_eq!(parsed, vec![(*b"wdth", 90.5), (*b"wght", 650.0)]);
        assert!(parse_variations("").unwrap().is_empty());
    }

    #[test]
    fn variations_reject_bad_input_naming_the_problem() {
        for (source, needle) in [
            ("wght", "needs a value"),
            ("wght abc", "wght"),
            ("wght nan", "finite"),
            ("wght inf", "finite"),
            ("wght 1e99", "finite"),
            ("wgh 400", "wgh"),
            ("wght 400,", "empty entry"),
        ] {
            let err = parse_variations(source).expect_err(source);
            assert!(err.contains(needle), "{source:?}: {err}");
        }
    }

    #[test]
    fn normalizing_sorts_and_keeps_the_last_of_a_tag() {
        assert_eq!(
            normalize_features(vec![(*b"tnum", 1), (*b"liga", 0), (*b"tnum", 0)]),
            vec![(*b"liga", 0), (*b"tnum", 0)]
        );
        assert_eq!(
            normalize_variations(vec![(*b"wght", 300.0), (*b"wdth", 80.0), (*b"wght", 700.0)]),
            vec![(*b"wdth", 80.0), (*b"wght", 700.0)]
        );
    }

    #[test]
    fn equal_settings_are_equal_and_hash_alike_whatever_the_spelling() {
        let mut a = FontSettings::default();
        a.set_features(parse_features("tnum, liga 0").unwrap());
        a.set_variations(parse_variations("wght 0, wdth 90").unwrap());
        let mut b = FontSettings::default();
        b.set_features(vec![(*b"liga", 0), (*b"tnum", 1)]);
        b.set_variations(vec![(*b"wdth", 90.0), (*b"wght", -0.0)]);
        assert_eq!(a, b);
        assert_eq!(hash_of(&a), hash_of(&b));
        let mut c = b.clone();
        c.set_features(vec![(*b"tnum", 2)]);
        assert_ne!(a, c);
        assert_ne!(hash_of(&a), hash_of(&c));
    }

    #[test]
    fn the_default_is_empty_and_allocates_nothing() {
        let d = FontSettings::default();
        assert!(d.is_empty());
        assert_eq!(d.features.capacity(), 0);
        assert_eq!(d.variations.capacity(), 0);
        assert_eq!(d.clone().features.capacity(), 0);
    }
}
