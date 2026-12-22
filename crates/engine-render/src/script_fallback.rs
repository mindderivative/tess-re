//! Which installed font stands in for a script the text's own family lacks.
//!
//! With system fonts on, `fontique` answers "which font covers Thai?" by asking fontconfig for the
//! one best match to a sample of the script's characters, and keeps that single family. When the
//! match is a font `skrifa` cannot read -- an X11 bitmap font (`7x13.pcf.gz`) ranks level with the
//! TrueType Thai fonts and can come first -- the list holds one family nobody can load, `parley`
//! finds no covering font, and every character of the run is drawn as the primary family's
//! `.notdef` box although a real Thai font is installed.
//!
//! `ScriptFallbacks::vet` checks that answer once per script, before the first text in the script
//! is shaped: when no family in the list has outlines for the script's sample characters, the
//! list is replaced by the families of a short per-script preference list that do. An answer that
//! works is left alone, and so is a script the table does not know.

use std::collections::HashSet;

use icu_properties::props::Script;
use icu_properties::{CodePointMapData, PropertyNamesShort};
use parley::FontContext;
use parley::fontique::{FallbackKey, FamilyId, Script as FontScript, ScriptExt};
use skrifa::{FontRef, MetadataProvider};

/// Installed families to try, in order, for a script whose system fallback is unusable. Noto
/// first (what the distributions ship), then the families Linux distributions commonly carry.
const PREFERRED: &[(&str, &[&str])] = &[
    (
        "Thai",
        &[
            "Noto Sans Thai",
            "Noto Serif Thai",
            "Noto Sans Thai Looped",
            "Loma",
            "Garuda",
            "Norasi",
            "Waree",
            "Kinnari",
            "Umpush",
            "Laksaman",
            "Sawasdee",
            "Tlwg Typo",
        ],
    ),
    (
        "Hebr",
        &["Noto Sans Hebrew", "Noto Serif Hebrew", "DejaVu Sans"],
    ),
    (
        "Arab",
        &["Noto Sans Arabic", "Noto Naskh Arabic", "DejaVu Sans"],
    ),
    (
        "Deva",
        &[
            "Noto Sans Devanagari",
            "Noto Serif Devanagari",
            "Lohit Devanagari",
        ],
    ),
    ("Beng", &["Noto Sans Bengali", "Noto Serif Bengali"]),
    ("Gujr", &["Noto Sans Gujarati", "Noto Serif Gujarati"]),
    ("Guru", &["Noto Sans Gurmukhi", "Noto Serif Gurmukhi"]),
    ("Knda", &["Noto Sans Kannada", "Noto Serif Kannada"]),
    ("Mlym", &["Noto Sans Malayalam", "Noto Serif Malayalam"]),
    ("Taml", &["Noto Sans Tamil", "Noto Serif Tamil"]),
    ("Telu", &["Noto Sans Telugu", "Noto Serif Telugu"]),
    ("Sinh", &["Noto Sans Sinhala", "Noto Serif Sinhala"]),
    ("Laoo", &["Noto Sans Lao", "Noto Serif Lao"]),
    ("Khmr", &["Noto Sans Khmer", "Noto Serif Khmer"]),
    ("Mymr", &["Noto Sans Myanmar", "Noto Serif Myanmar"]),
    ("Geor", &["Noto Sans Georgian", "Noto Serif Georgian"]),
    ("Armn", &["Noto Sans Armenian", "Noto Serif Armenian"]),
    ("Ethi", &["Noto Sans Ethiopic", "Noto Serif Ethiopic"]),
];

/// The scripts this renderer has already checked the fallback of (`vet`): checking happens once
/// per script and collection, never per frame.
#[derive(Default)]
pub(crate) struct ScriptFallbacks {
    vetted: HashSet<Script>,
}

impl ScriptFallbacks {
    /// Forgets what was checked: the collection it was checked on has been replaced.
    pub(crate) fn reset(&mut self) {
        self.vetted.clear();
    }

    /// Before `text` is shaped with system fonts: checks the system fallback of every script the
    /// text uses that has not been checked yet. Text with nothing outside ASCII costs one scan.
    pub(crate) fn vet(&mut self, cx: &mut FontContext, text: &str) {
        if text.is_ascii() {
            return;
        }
        let scripts = CodePointMapData::<Script>::new();
        let mut previous = None;
        for c in text.chars().filter(|c| !c.is_ascii()) {
            let script = scripts.get(c);
            if previous == Some(script) {
                continue;
            }
            previous = Some(script);
            if self.vetted.insert(script) {
                vet_script(cx, script);
            }
        }
    }
}

/// Replaces `script`'s fallback families with its usable preferred ones when none of the current
/// ones is usable (and some preferred one is).
fn vet_script(cx: &mut FontContext, script: Script) {
    let Some(tag) = PropertyNamesShort::<Script>::new().get(script) else {
        return;
    };
    let Some((_, preferred)) = PREFERRED.iter().find(|(known, _)| *known == tag) else {
        return;
    };
    let Ok(bytes) = <[u8; 4]>::try_from(tag.as_bytes()) else {
        return;
    };
    let script = FontScript::from_bytes(bytes);
    let Some(sample) = script.sample() else {
        return;
    };
    let key = FallbackKey::from(script);
    let current: Vec<FamilyId> = cx.collection.fallback_families(key).collect();
    if current.iter().any(|&id| has_outlines(cx, id, sample)) {
        return;
    }
    let usable: Vec<FamilyId> = preferred
        .iter()
        .filter_map(|name| {
            let id = cx.collection.family_id(name)?;
            has_outlines(cx, id, sample).then_some(id)
        })
        .collect();
    if !usable.is_empty() {
        cx.collection.set_fallbacks(key, usable.into_iter());
    }
}

/// Whether the family can be loaded and its default face has an outline for at least half of
/// `sample`: a bitmap font, a file `skrifa` cannot read and a family of another script all fail.
fn has_outlines(cx: &mut FontContext, id: FamilyId, sample: &str) -> bool {
    let Some(family) = cx.collection.family(id) else {
        return false;
    };
    let Some(font) = family.default_font() else {
        return false;
    };
    let Some(blob) = font.load(Some(&mut cx.source_cache)) else {
        return false;
    };
    let Ok(face) = FontRef::from_index(blob.data(), font.index()) else {
        return false;
    };
    let (charmap, outlines) = (face.charmap(), face.outline_glyphs());
    let covered = sample
        .chars()
        .filter(|&c| {
            charmap
                .map(c)
                .is_some_and(|glyph| outlines.get(glyph).is_some())
        })
        .count();
    covered * 2 >= sample.chars().count()
}

#[cfg(test)]
mod tests {
    use super::*;
    use parley::fontique::{Blob, CollectionOptions};
    use std::sync::Arc;

    const ARABIC: &[u8] = include_bytes!("../assets/fonts/NotoSansArabic-Regular.ttf");
    const ROBOTO: &[u8] = include_bytes!("../assets/fonts/Roboto-Regular.ttf");

    const ARABIC_TEXT: &str = "\u{643}\u{62A}\u{627}\u{628}";

    fn context(fonts: &[&'static [u8]]) -> FontContext {
        let mut collection = parley::fontique::Collection::new(CollectionOptions {
            shared: false,
            system_fonts: false,
        });
        for font in fonts {
            collection.register_fonts(Blob::new(Arc::new(*font)), None);
        }
        FontContext {
            collection,
            source_cache: Default::default(),
        }
    }

    fn arabic_key() -> FallbackKey {
        FallbackKey::from(FontScript::from_bytes(*b"Arab"))
    }

    fn arabic_fallbacks(cx: &mut FontContext) -> Vec<String> {
        let ids: Vec<FamilyId> = cx.collection.fallback_families(arabic_key()).collect();
        ids.into_iter()
            .filter_map(|id| cx.collection.family_name(id).map(str::to_owned))
            .collect()
    }

    #[test]
    fn an_empty_collection_is_left_alone() {
        let mut cx = context(&[]);
        let mut vetting = ScriptFallbacks::default();
        vetting.vet(&mut cx, ARABIC_TEXT);
        vetting.vet(
            &mut cx,
            "\u{E17}\u{E35}\u{E48} \u{5E9}\u{5DC}\u{5D5}\u{5DD}",
        );
        assert!(arabic_fallbacks(&mut cx).is_empty());
    }

    #[test]
    fn a_script_without_fallback_gets_the_preferred_family_that_covers_it() {
        let mut cx = context(&[ROBOTO, ARABIC]);
        assert!(arabic_fallbacks(&mut cx).is_empty());
        ScriptFallbacks::default().vet(&mut cx, ARABIC_TEXT);
        assert_eq!(arabic_fallbacks(&mut cx), ["Noto Sans Arabic"]);
    }

    #[test]
    fn an_unusable_fallback_is_replaced_by_a_covering_outline_font() {
        let mut cx = context(&[ROBOTO, ARABIC]);
        // What fontconfig's pick looks like to us: a family that cannot be loaded (a bitmap
        // font is not in the collection at all), and one that is a font but has no Arabic.
        let unreadable = FamilyId::new();
        let roboto = cx.collection.family_id("Roboto").expect("registered");
        cx.collection
            .set_fallbacks(arabic_key(), [unreadable, roboto].into_iter());
        ScriptFallbacks::default().vet(&mut cx, ARABIC_TEXT);
        assert_eq!(arabic_fallbacks(&mut cx), ["Noto Sans Arabic"]);
    }

    #[test]
    fn a_working_fallback_is_kept_as_it_is() {
        let mut cx = context(&[ROBOTO, ARABIC]);
        let roboto = cx.collection.family_id("Roboto").expect("registered");
        let arabic = cx
            .collection
            .family_id("Noto Sans Arabic")
            .expect("registered");
        // A usable family in the list, even behind an unusable one, is the system's answer to
        // keep: the order is not ours to change.
        cx.collection
            .set_fallbacks(arabic_key(), [roboto, arabic].into_iter());
        ScriptFallbacks::default().vet(&mut cx, ARABIC_TEXT);
        assert_eq!(arabic_fallbacks(&mut cx), ["Roboto", "Noto Sans Arabic"]);
    }

    #[test]
    fn a_script_is_checked_once() {
        let mut cx = context(&[ROBOTO, ARABIC]);
        let mut vetting = ScriptFallbacks::default();
        vetting.vet(&mut cx, ARABIC_TEXT);
        // A later change to the list is not undone: the script is not looked at again.
        let roboto = cx.collection.family_id("Roboto").expect("registered");
        cx.collection
            .set_fallbacks(arabic_key(), [roboto].into_iter());
        vetting.vet(&mut cx, ARABIC_TEXT);
        assert_eq!(arabic_fallbacks(&mut cx), ["Roboto"]);
        vetting.reset();
        vetting.vet(&mut cx, ARABIC_TEXT);
        assert_eq!(arabic_fallbacks(&mut cx), ["Noto Sans Arabic"]);
    }

    #[test]
    fn ascii_and_common_characters_check_nothing() {
        let mut cx = context(&[ROBOTO, ARABIC]);
        let mut vetting = ScriptFallbacks::default();
        vetting.vet(&mut cx, "plain ascii 123");
        // Punctuation and symbols belong to no script of the table.
        vetting.vet(&mut cx, "\u{2014} \u{20AC}");
        assert!(arabic_fallbacks(&mut cx).is_empty());
    }
}
