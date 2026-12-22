//! Shaping goldens for complex scripts and emoji, from the CPU path: real strings go through
//! `TextRenderer` (the layout the renderer paints from) and the assertions are about what stays
//! true on every machine, not about glyph ids or pixels, which depend on the installed fonts.
//!
//! What is read back, all through the public API and with no GPU:
//! - the lines and the place of every character (`access_lines`): line breaks, advances, and the
//!   order characters sit in on screen;
//! - the shaping clusters. `parley` splits the advance of a cluster that holds several characters
//!   (a letter and its combining marks, a ligature, a conjunct, a ZWJ emoji sequence) equally
//!   among them, so such a cluster reads back as a run of characters with the same advance
//!   (`Shaped::clusters`). That cannot tell two separate characters of the same width from one
//!   cluster, so a case that asserts a cluster is built from characters of different widths;
//! - the characters under points swept across a line (`text_offset_under`) and the caret
//!   positions a click resolves to (`hit_test_text`).
//!
//! Fonts: Arabic comes from the bundled Noto Sans Arabic (registered as a fallback below, so the
//! Arabic and mixed-direction cases give the same answer everywhere). Hebrew, Devanagari, Thai,
//! CJK and emoji come from the machine's fonts (`set_system_fonts`); each case names the
//! installed family that covers its characters (found by reading the font files), so it tests
//! shaping and not which font the system fallback happened to pick. A case whose script no
//! installed font covers prints `SKIPPED ...` with the package that would add coverage and
//! returns instead of failing. Run with `--nocapture` to see which cases ran.

use std::collections::BTreeSet;
use std::ops::Range;
use std::sync::{Mutex, Once, PoisonError};

use engine_core::{
    AccessLine, Direction, NodeId, NodeKind, PaintProperties, TextAlign, TextFieldState,
    TextOptions, TextState, Tree,
};
use engine_render::{FontSpec, TextPlacement, TextRenderer, register_font, set_system_fonts};
use parley::fontique::{Collection, CollectionOptions, SourceCache};
use peniko::Color;
use peniko::kurbo::Point;
use skrifa::{FontRef, MetadataProvider};
use taffy::prelude::Style;
use unicode_segmentation::UnicodeSegmentation;

const NOTO_SANS_ARABIC: &[u8] = include_bytes!("../assets/fonts/NotoSansArabic-Regular.ttf");

const FONT_SIZE: f32 = 20.0;
/// Wide enough that none of the one-line cases wraps.
const WIDE: f32 = 600.0;
/// How far apart, in pixels, the points probed across a line are: far finer than any glyph.
const STEP: f64 = 0.5;
/// Two advances closer than this are the same advance (f32 sums of the same glyphs).
const EPS: f32 = 0.01;

const LTR: Direction = Direction::LeftToRight;
const RTL: Direction = Direction::RightToLeft;

// ---------------------------------------------------------------------------------------------
// Machinery
// ---------------------------------------------------------------------------------------------

/// A renderer with the Arabic face registered behind the node's family (so a Latin node with
/// Arabic in it never depends on what the machine has) and system fonts on for the other scripts.
/// Both switches are process-wide, so they are set once, before the first renderer exists.
fn renderer() -> TextRenderer {
    static SETUP: Once = Once::new();
    SETUP.call_once(|| {
        register_font(NOTO_SANS_ARABIC.to_vec()).expect("the bundled Arabic face parses");
        set_system_fonts(true);
    });
    TextRenderer::new()
}

fn node_id() -> NodeId {
    Tree::new().insert(
        NodeKind::Container,
        Style::default(),
        PaintProperties::new(Color::WHITE, 0.0, 1.0),
    )
}

fn state(text: &str, family: &str, direction: Direction) -> TextState {
    TextState {
        content: text.to_string(),
        font_family: family.to_string(),
        font_weight: 400.0,
        font_size: FONT_SIZE,
        align: TextAlign::Start,
        line_height: None,
        options: TextOptions {
            direction,
            ..Default::default()
        },
    }
}

fn place(max_width: f32) -> TextPlacement {
    TextPlacement {
        x: 0.0,
        y: 0.0,
        max_width,
        color: Color::TRANSPARENT,
        box_height: None,
    }
}

fn graphemes(text: &str) -> Vec<Range<usize>> {
    text.grapheme_indices(true)
        .map(|(start, g)| start..start + g.len())
        .collect()
}

/// A text shaped and probed: its lines, the clusters that show on screen and the carets a click
/// can land on.
struct Shaped {
    text: String,
    lines: Vec<AccessLine>,
    /// Per line: the first byte of the character under each probed point, left to right, with
    /// consecutive repeats dropped.
    sweeps: Vec<Vec<usize>>,
    /// The clusters as byte ranges in logical order: a run of characters on one line with the
    /// same non-zero advance is one cluster (see the module comment), any other character is
    /// a cluster of its own.
    clusters: Vec<Range<usize>>,
    /// The byte offsets `hit_test_text` answered across and a little past each line.
    carets: BTreeSet<usize>,
}

struct Shaper {
    r: TextRenderer,
}

impl Shaper {
    fn new() -> Self {
        Self { r: renderer() }
    }

    /// The width of `text` on one line in `family`.
    fn width(&mut self, text: &str, family: &str) -> f32 {
        let options = TextOptions {
            wrap: false,
            ..Default::default()
        };
        self.r
            .measure(
                text,
                &FontSpec {
                    family,
                    weight: 400.0,
                    size: FONT_SIZE,
                    line_height: None,
                    options: &options,
                },
                None,
            )
            .0
    }

    fn shape(&mut self, text: &str, family: &str, max_width: f32, direction: Direction) -> Shaped {
        let node = node_id();
        let state = state(text, family, direction);
        let at = place(max_width);
        let lines = self.r.access_lines(node, &state, at);
        let mut sweeps = Vec::new();
        let mut carets = BTreeSet::new();
        for line in &lines {
            let y = (line.y0 + line.y1) / 2.0;
            let mut sweep: Vec<usize> = Vec::new();
            let mut x = line.x0 - 4.0;
            while x <= line.x1 + 4.0 {
                let point = Point::new(x, y);
                carets.insert(self.r.hit_test_text(node, &state, at, point));
                if let Some(under) = self.r.text_offset_under(node, &state, at, point)
                    && sweep.last() != Some(&under)
                {
                    sweep.push(under);
                }
                x += STEP;
            }
            sweeps.push(sweep);
        }
        let clusters = lines.iter().flat_map(|l| line_clusters(text, l)).collect();
        Shaped {
            text: text.to_string(),
            lines,
            sweeps,
            clusters,
            carets,
        }
    }
}

/// The clusters of one line, read from the advances of its characters.
fn line_clusters(text: &str, line: &AccessLine) -> Vec<Range<usize>> {
    let bytes: Vec<usize> = text[line.start..line.end]
        .char_indices()
        .map(|(i, _)| line.start + i)
        .collect();
    let mut out: Vec<Range<usize>> = Vec::new();
    let mut previous: Option<f32> = None;
    for (i, &start) in bytes.iter().enumerate() {
        let end = bytes.get(i + 1).copied().unwrap_or(line.end);
        let advance = line.chars[i].1;
        match out.last_mut() {
            Some(last) if advance > 0.0 && previous == Some(advance) => last.end = end,
            _ => out.push(start..end),
        }
        previous = Some(advance);
    }
    out
}

impl Shaped {
    fn is_rtl(&self, byte: usize) -> bool {
        self.lines
            .iter()
            .any(|l| l.rtl.iter().any(|r| r.contains(&byte)))
    }

    /// The bytes that are right-to-left, as one range: the start of the first run to the end of
    /// the last.
    fn rtl_span(&self) -> Option<Range<usize>> {
        let ranges: Vec<&Range<usize>> = self.lines.iter().flat_map(|l| &l.rtl).collect();
        Some(ranges.first()?.start..ranges.last()?.end)
    }

    /// The left edge of every character of the text, in logical order, one list per line.
    fn lefts(&self) -> Vec<Vec<(usize, f64, f32)>> {
        self.lines
            .iter()
            .map(|line| {
                let chars = self.text[line.start..line.end].char_indices();
                chars
                    .zip(&line.chars)
                    .map(|((i, _), (left, advance))| {
                        (line.start + i, line.x0 + f64::from(*left), *advance)
                    })
                    .collect()
            })
            .collect()
    }

    /// The left edge of the character at `byte`.
    fn left_of(&self, byte: usize) -> f64 {
        self.lefts()
            .into_iter()
            .flatten()
            .find(|(b, _, _)| *b == byte)
            .unwrap_or_else(|| panic!("no character at byte {byte}\n{}", self.describe()))
            .1
    }

    /// Text, clusters, carets, runs and lines, for a failure message.
    fn describe(&self) -> String {
        let codes: Vec<String> = self
            .text
            .chars()
            .map(|c| format!("{:04X}", c as u32))
            .collect();
        let mut out = format!("{:?} = [{}]\n", self.text, codes.join(" "));
        for (i, line) in self.lines.iter().enumerate() {
            out += &format!(
                "  line {i}: bytes {}..{}, x {:.2}..{:.2}, rtl {:?}\n",
                line.start, line.end, line.x0, line.x1, line.rtl
            );
            out += &format!("    probe order: {:?}\n", self.sweeps[i]);
        }
        let shown: Vec<String> = self
            .clusters
            .iter()
            .map(|r| format!("{}..{} {:?}", r.start, r.end, &self.text[r.clone()]))
            .collect();
        out += &format!("  clusters ({}): {}\n", shown.len(), shown.join(" | "));
        out += &format!("  carets: {:?}\n", self.carets);
        let lefts: Vec<String> = self
            .lefts()
            .iter()
            .flatten()
            .map(|(b, x, a)| format!("{b}@{x:.1}+{a:.1}"))
            .collect();
        out += &format!("  char lefts: {lefts:?}\n");
        out
    }

    /// No caret a click can resolve to falls strictly inside any of `clusters` (byte ranges of
    /// the text): it is at the start or end of one, or of a line.
    fn assert_carets_not_inside(&self, clusters: &[Range<usize>]) {
        let inside: Vec<usize> = self
            .carets
            .iter()
            .copied()
            .filter(|c| clusters.iter().any(|r| r.start < *c && *c < r.end))
            .collect();
        assert!(
            inside.is_empty(),
            "carets {inside:?} are inside a cluster of {clusters:?}\n{}",
            self.describe()
        );
        // A click left of or right of the whole line reaches both ends of the text.
        if self.lines.len() == 1 {
            assert!(
                self.carets.contains(&0) && self.carets.contains(&self.text.len()),
                "the carets do not reach both ends of the text\n{}",
                self.describe()
            );
        }
    }

    /// Going left to right across a line, the characters of a left-to-right run come in text
    /// order and those of a right-to-left run in reverse text order; and the same for the
    /// characters' own places.
    fn assert_visual_order(&self) {
        for sweep in &self.sweeps {
            for pair in sweep.windows(2) {
                let (a, b) = (pair[0], pair[1]);
                if self.is_rtl(a) != self.is_rtl(b) {
                    continue;
                }
                let ok = if self.is_rtl(a) { a > b } else { a < b };
                assert!(
                    ok,
                    "characters at {a} then {b} are in the wrong order for their direction\n{}",
                    self.describe()
                );
            }
        }
        for line in self.lefts() {
            for pair in line.windows(2) {
                let ((a, xa, _), (b, xb, _)) = (pair[0], pair[1]);
                if self.is_rtl(a) != self.is_rtl(b) {
                    continue;
                }
                let ok = if self.is_rtl(a) {
                    xa >= xb - f64::from(EPS)
                } else {
                    xa <= xb + f64::from(EPS)
                };
                assert!(
                    ok,
                    "characters at {a} ({xa:.2}) and {b} ({xb:.2}) sit in the wrong order\n{}",
                    self.describe()
                );
            }
        }
    }

    /// The clusters are exactly the grapheme clusters of the text (what a user counts as one
    /// character).
    fn assert_clusters_are_graphemes(&self) {
        assert_eq!(
            self.clusters,
            graphemes(&self.text),
            "clusters differ from graphemes\n{}",
            self.describe()
        );
    }

    /// The text, taken whole, is one cluster.
    fn assert_one_cluster(&self) {
        assert_eq!(
            self.clusters,
            one(0..self.text.len()),
            "expected one cluster\n{}",
            self.describe()
        );
    }
}

/// The installed families (system fonts, not the bundled ones) with a font that has a glyph for
/// every character of `text`, joiners and variation selectors aside: those of `preferred` first
/// in that order, then the rest alphabetically; at most `limit`.
fn covering_families(text: &str, preferred: &[&str], limit: usize) -> Vec<String> {
    static CACHE: Mutex<Vec<(String, Vec<String>)>> = Mutex::new(Vec::new());
    let wanted: Vec<char> = text
        .chars()
        .filter(|c| !matches!(*c, '\u{200C}' | '\u{200D}' | '\u{FE0E}' | '\u{FE0F}'))
        .collect();
    let key = format!("{wanted:?}|{preferred:?}|{limit}");
    let cached = CACHE
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
        .find(|(k, _)| *k == key)
        .map(|(_, found)| found.clone());
    if let Some(found) = cached {
        return found;
    }

    let mut collection = Collection::new(CollectionOptions {
        shared: false,
        system_fonts: true,
    });
    let mut sources = SourceCache::default();
    let mut names: Vec<String> = collection.family_names().map(str::to_string).collect();
    names.sort();
    names.sort_by_key(|n| {
        preferred
            .iter()
            .position(|p| *p == n.as_str())
            .unwrap_or(usize::MAX)
    });
    let mut found = Vec::new();
    for name in names {
        let Some(family) = collection.family_by_name(&name) else {
            continue;
        };
        let covers = family.fonts().iter().any(|font| {
            let Some(blob) = font.load(Some(&mut sources)) else {
                return false;
            };
            let Ok(face) = FontRef::from_index(blob.data(), font.index()) else {
                return false;
            };
            let charmap = face.charmap();
            wanted.iter().all(|c| charmap.map(*c).is_some())
        });
        if covers {
            found.push(name);
            if found.len() >= limit {
                break;
            }
        }
    }
    CACHE
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push((key, found.clone()));
    found
}

/// An installed family that covers `text`, or, when there is none, a printed reason (the case
/// is skipped) and `None`.
fn font_for(case: &str, text: &str, preferred: &[&str], package: &str) -> Option<String> {
    let family = covering_families(text, preferred, 1).into_iter().next();
    if family.is_none() {
        eprintln!(
            "SKIPPED {case}: no installed font has a glyph for every character of {text:?}; \
             installing {package} would add coverage"
        );
    }
    family
}

fn close(a: f32, b: f32) -> bool {
    (a - b).abs() <= EPS
}

const HEBREW_FONTS: &[&str] = &["Noto Sans Hebrew", "Noto Serif Hebrew", "DejaVu Sans"];
const HEBREW_PACKAGE: &str = "a Hebrew font (fonts-noto-core: Noto Sans Hebrew)";
const DEVANAGARI_FONTS: &[&str] = &[
    "Noto Sans Devanagari",
    "Noto Sans Devanagari UI",
    "Noto Serif Devanagari",
];
const DEVANAGARI_PACKAGE: &str = "a Devanagari font (fonts-noto-core: Noto Sans Devanagari)";
const THAI_FONTS: &[&str] = &["Noto Sans Thai", "Noto Serif Thai", "Noto Sans Thai Looped"];
const THAI_PACKAGE: &str = "a Thai font (fonts-noto-core: Noto Sans Thai)";
const CJK_FONTS: &[&str] = &[
    "Noto Sans CJK JP",
    "Noto Sans CJK SC",
    "Noto Sans CJK TC",
    "Noto Sans CJK KR",
    "Noto Serif CJK JP",
];
const CJK_PACKAGE: &str = "a CJK font (fonts-noto-cjk)";
const EMOJI_FONTS: &[&str] = &["Noto Color Emoji", "Noto Emoji"];
const EMOJI_PACKAGE: &str = "an emoji font (fonts-noto-color-emoji)";

// ---------------------------------------------------------------------------------------------
// Arabic (bundled font: the same on every machine)
// ---------------------------------------------------------------------------------------------

#[test]
fn arabic_word_is_one_cluster_per_letter_and_runs_right_to_left() {
    let mut s = Shaper::new();
    // "kitab" (book): kaf teh alef beh, none of which ligate.
    let text = "\u{643}\u{62A}\u{627}\u{628}";
    let word = s.shape(text, "Roboto", WIDE, LTR);
    word.assert_clusters_are_graphemes();
    assert_eq!(word.clusters.len(), 4, "{}", word.describe());
    assert_eq!(word.rtl_span(), Some(0..8), "{}", word.describe());
    word.assert_carets_not_inside(&graphemes(text));
    word.assert_visual_order();
    // The first letter is the rightmost.
    assert!(word.left_of(0) > word.left_of(6), "{}", word.describe());
}

#[test]
fn arabic_lam_alef_in_the_bundled_font_is_joined_by_forms_not_a_ligature_glyph() {
    let mut s = Shaper::new();
    let (lam, alef) = ("\u{644}", "\u{627}");
    let pair = s.shape(&format!("{lam}{alef}"), "Roboto", WIDE, LTR);
    // Noto Sans Arabic has no lam-alef ligature (its GSUB has contextual forms only), so lam
    // and alef are two clusters, run right to left.
    assert_eq!(pair.clusters, vec![0..2, 2..4], "{}", pair.describe());
    assert_eq!(pair.lines[0].rtl, one(0..4), "{}", pair.describe());
    pair.assert_carets_not_inside(&graphemes(&pair.text));
    pair.assert_visual_order();
    // Joined, the pair takes its initial and final forms; with a non-joiner between them they
    // take the forms of a word's edge, which are not the same width.
    let joined = s.width(&format!("{lam}{alef}"), "Roboto");
    let apart = s.width(&format!("{lam}\u{200C}{alef}"), "Roboto");
    assert!(
        (joined - apart).abs() > 0.5,
        "a non-joiner left the advances unchanged: {joined} vs {apart}"
    );
}

#[test]
fn arabic_lam_alef_in_an_installed_font_with_the_ligature_is_one_cluster() {
    let pair = "\u{644}\u{627}";
    let families = covering_families(pair, &["DejaVu Sans"], 16);
    let mut s = Shaper::new();
    let mut with_ligature = 0;
    for family in &families {
        let shaped = s.shape(pair, family, WIDE, LTR);
        // A font that ligates lam-alef draws one glyph: the pair is one cluster. One that does not
        // is not what this case is about.
        if shaped.clusters != one(0..pair.len()) {
            continue;
        }
        with_ligature += 1;
        assert_eq!(shaped.lines[0].rtl, one(0..4), "{family}");
        shaped.assert_visual_order();
    }
    if with_ligature == 0 {
        eprintln!(
            "SKIPPED arabic_lam_alef_ligature: none of the {} installed fonts that cover Arabic \
             ({families:?}) has a lam-alef ligature; installing fonts-dejavu-core or \
             fonts-noto-core (Noto Naskh Arabic) would add coverage",
            families.len()
        );
    }
}

#[test]
fn arabic_joining_changes_the_forms_and_so_the_advances() {
    let mut s = Shaper::new();
    let beh = "\u{628}";
    let joined = s.width(&format!("{beh}{beh}{beh}"), "Roboto");
    let apart = s.width(&format!("{beh}\u{200C}{beh}\u{200C}{beh}"), "Roboto");
    let isolated = s.width(beh, "Roboto");
    // Joined, a letter takes its initial, medial or final form: not three isolated letters.
    assert!(
        (joined - 3.0 * isolated).abs() > 0.5,
        "joined {joined}, three isolated {}",
        3.0 * isolated
    );
    // A non-joiner has no width of its own, and its neighbors then take the forms of a word's
    // edge, which differ from the joined ones.
    assert!(
        (joined - apart).abs() > 0.5,
        "a non-joiner left the advances unchanged: {joined} vs {apart}"
    );
}

#[test]
fn arabic_marks_join_their_letters_cluster_and_add_no_advance() {
    let mut s = Shaper::new();
    let plain = "\u{643}\u{62A}\u{628}";
    // Fatha on each letter.
    let marked = "\u{643}\u{64E}\u{62A}\u{64E}\u{628}\u{64E}";
    let (a, b) = (s.width(plain, "Roboto"), s.width(marked, "Roboto"));
    assert!(close(a, b), "plain {a}, marked {b}");
    let shaped = s.shape(marked, "Roboto", WIDE, LTR);
    shaped.assert_clusters_are_graphemes();
    assert_eq!(shaped.clusters.len(), 3, "{}", shaped.describe());
    shaped.assert_visual_order();
}

// ---------------------------------------------------------------------------------------------
// Hebrew, Devanagari, Thai (system fonts)
// ---------------------------------------------------------------------------------------------

#[test]
fn hebrew_niqqud_marks_share_their_letters_cluster() {
    // "shalom" pointed: shin + qamats + shin dot, lamed, vav + holam, final mem.
    let pointed = "\u{5E9}\u{5B8}\u{5C1}\u{5DC}\u{5D5}\u{5B9}\u{5DD}";
    let plain = "\u{5E9}\u{5DC}\u{5D5}\u{5DD}";
    let Some(family) = font_for("hebrew_niqqud", pointed, HEBREW_FONTS, HEBREW_PACKAGE) else {
        return;
    };
    let mut s = Shaper::new();
    let shaped = s.shape(pointed, &family, WIDE, LTR);
    // 7 characters, 4 letters: a mark belongs to its letter's cluster.
    assert_eq!(pointed.chars().count(), 7);
    shaped.assert_clusters_are_graphemes();
    assert_eq!(shaped.clusters.len(), 4, "{family}: {}", shaped.describe());
    assert_eq!(
        shaped.rtl_span(),
        Some(0..pointed.len()),
        "{family}: {}",
        shaped.describe()
    );
    shaped.assert_visual_order();
    // Points sit on or under their letters: they add no advance.
    let (with, without) = (s.width(pointed, &family), s.width(plain, &family));
    assert!(
        close(with, without),
        "{family}: pointed {with}, plain {without}"
    );
}

#[test]
fn devanagari_i_matra_and_conjuncts_stay_inside_their_syllable_cluster() {
    // ka + vowel sign i: the sign is drawn left of the ka but follows it in the text.
    let ki = "\u{915}\u{93F}";
    // ka + virama + ssa: the conjunct "ksha".
    let ksha = "\u{915}\u{94D}\u{937}";
    // "hindi": ha + i, then na + virama + da + ii.
    let hindi = "\u{939}\u{93F}\u{928}\u{94D}\u{926}\u{940}";
    let all = format!("{ki}{ksha}{hindi}");
    let Some(family) = font_for("devanagari", &all, DEVANAGARI_FONTS, DEVANAGARI_PACKAGE) else {
        return;
    };
    let mut s = Shaper::new();

    // The sign reorders before the consonant on screen, but is in the consonant's cluster.
    let shaped = s.shape(ki, &family, WIDE, LTR);
    shaped.assert_one_cluster();
    assert!(shaped.lines[0].rtl.is_empty(), "{family}");
    // Whatever x is probed, what is under it is the syllable, by its first character.
    assert_eq!(shaped.sweeps[0], vec![0], "{family}: {}", shaped.describe());

    // A font with the conjunct draws one glyph (one cluster); one without draws the half form
    // of ka and then ssa. Either way the virama never stands alone.
    let shaped = s.shape(ksha, &family, WIDE, LTR);
    assert!(
        shaped.clusters == one(0..9) || shaped.clusters == vec![0..6, 6..9],
        "{family}: {}",
        shaped.describe()
    );

    // No cluster of "hindi" begins with a vowel sign or a virama: the signs are inside the
    // cluster of their consonant.
    let shaped = s.shape(hindi, &family, WIDE, LTR);
    let signs = ['\u{93F}', '\u{940}', '\u{94D}'];
    for cluster in &shaped.clusters {
        let first = shaped.text[cluster.clone()].chars().next().unwrap();
        assert!(
            !signs.contains(&first),
            "{family}: a cluster begins with {first:?}\n{}",
            shaped.describe()
        );
    }
    assert!(
        shaped.clusters.len() <= 3,
        "{family}: {}",
        shaped.describe()
    );
    shaped.assert_visual_order();
}

#[test]
fn thai_tone_marks_and_vowels_stack_without_advance() {
    // tho thahan + sara ii + mai ek (a vowel above the consonant and a tone mark above that),
    // and kor kai + mai taikhu.
    let marked = ["\u{E17}\u{E35}\u{E48}", "\u{E01}\u{E47}"];
    let bases = ["\u{E17}", "\u{E01}"];
    let all: String = marked.concat();
    let Some(family) = font_for("thai_marks", &all, THAI_FONTS, THAI_PACKAGE) else {
        return;
    };
    let mut s = Shaper::new();
    for (text, base) in marked.iter().zip(bases) {
        let (with, without) = (s.width(text, &family), s.width(base, &family));
        assert!(
            close(with, without),
            "{family}: {text:?} is {with} wide, its base {without}"
        );
        let shaped = s.shape(text, &family, WIDE, LTR);
        shaped.assert_one_cluster();
    }
}

#[test]
fn system_fallback_finds_a_glyph_for_each_script() {
    // The same, through the family stack a node normally has: Roboto, then whatever the system
    // falls back to. A character no font drew is shown as Roboto's box.
    let mut s = Shaper::new();
    let box_width = s.width("\u{10FFFD}", "Roboto");
    let scripts = [
        (
            "hebrew",
            "\u{5E9}\u{5DC}\u{5D5}\u{5DD}",
            HEBREW_FONTS,
            HEBREW_PACKAGE,
        ),
        (
            "devanagari",
            "\u{939}\u{93F}\u{928}\u{94D}\u{926}\u{940}",
            DEVANAGARI_FONTS,
            DEVANAGARI_PACKAGE,
        ),
        ("cjk", "你好世界", CJK_FONTS, CJK_PACKAGE),
        ("emoji", "\u{1F600}\u{1F389}", EMOJI_FONTS, EMOJI_PACKAGE),
    ];
    for (name, sample, preferred, package) in scripts {
        if font_for(
            &format!("system_fallback_{name}"),
            sample,
            preferred,
            package,
        )
        .is_none()
        {
            continue;
        }
        let width = s.width(sample, "Roboto");
        let boxes = box_width * sample.chars().count() as f32;
        assert!(
            (width - boxes).abs() > 0.5,
            "{name}: {sample:?} is {width} wide, which is {} boxes: no font was found for it",
            sample.chars().count()
        );
    }
}

#[test]
#[ignore = "engine/fontique finding, seen on a machine with Noto Sans Thai AND the X11 misc bitmap \
            fonts (7x13.pcf.gz) installed: Thai with a Roboto family and system fonts on is shaped \
            as Roboto's .notdef box for every character (advance 8.8671875 each, so 'ที่' is 3 \
            boxes wide) although a TrueType Thai font is installed and works when named as the \
            family. Suspected cause: the fontconfig script match picks a font skrifa cannot read; \
            not confirmed"]
fn thai_falls_back_to_an_installed_thai_font() {
    let text = "\u{E17}\u{E35}\u{E48}";
    if font_for("thai_fallback", text, THAI_FONTS, THAI_PACKAGE).is_none() {
        return;
    }
    let mut s = Shaper::new();
    let box_width = s.width("\u{10FFFD}", "Roboto");
    let width = s.width(text, "Roboto");
    assert!(
        (width - 3.0 * box_width).abs() > 0.5,
        "Thai drew as {} boxes ({width} wide)",
        text.chars().count()
    );
}

// ---------------------------------------------------------------------------------------------
// CJK line breaking
// ---------------------------------------------------------------------------------------------

const CLOSING: &[char] = &[
    '，', '。', '、', '！', '？', '；', '：', '）', '」', '』', '》', '】',
];
const OPENING: &[char] = &['（', '「', '『', '《', '【'];

fn line_texts(s: &Shaped) -> Vec<&str> {
    s.lines.iter().map(|l| &s.text[l.start..l.end]).collect()
}

fn assert_lines_partition(s: &Shaped) {
    let mut next = 0;
    for line in &s.lines {
        assert_eq!(
            line.start,
            next,
            "lines are not contiguous\n{}",
            s.describe()
        );
        assert!(line.end > line.start);
        next = line.end;
    }
    assert_eq!(next, s.text.len(), "lines stop early\n{}", s.describe());
}

#[test]
fn cjk_breaks_between_ideographs_but_never_before_closing_punctuation() {
    let text = "你好世界，我们一起去公园玩耍。明天也要去！";
    let Some(family) = font_for("cjk_closing_punctuation", text, CJK_FONTS, CJK_PACKAGE) else {
        return;
    };
    let mut s = Shaper::new();
    // Room for four ideographs and a sliver: the comma after the fourth would be a fifth
    // character, and a comma may not start a line.
    let width = s.width("你好世界", &family) + 0.25 * s.width("，", &family);
    let shaped = s.shape(text, &family, width, LTR);
    let lines = line_texts(&shaped);
    assert!(
        lines.len() >= 4,
        "{family}: no spaces, yet the text must still wrap between ideographs: {lines:?}"
    );
    assert_lines_partition(&shaped);
    for (i, line) in shaped.lines.iter().enumerate() {
        assert!(
            line.x1 - line.x0 <= f64::from(width) + 0.01,
            "line {i} {:?} is wider than the box\n{}",
            lines[i],
            shaped.describe()
        );
        let first = lines[i].chars().next().unwrap();
        assert!(
            !CLOSING.contains(&first),
            "line {i} starts with closing punctuation {first:?}: {lines:?}"
        );
    }
    // The break before the comma is not allowed, so the line ends one ideograph earlier.
    assert_eq!(lines[0], "你好世", "{family}: {lines:?}");
    shaped.assert_carets_not_inside(&graphemes(text));
    shaped.assert_visual_order();
}

#[test]
fn cjk_never_ends_a_line_with_an_opening_bracket() {
    let text = "你好世界「我们一起」去公园";
    let Some(family) = font_for("cjk_opening_bracket", text, CJK_FONTS, CJK_PACKAGE) else {
        return;
    };
    let mut s = Shaper::new();
    // Room for four ideographs and a sliver: the bracket would be a fifth character, and an
    // opening bracket may not end a line.
    let width = s.width("你好世界", &family) + 0.25 * s.width("「", &family);
    let shaped = s.shape(text, &family, width, LTR);
    let lines = line_texts(&shaped);
    assert_lines_partition(&shaped);
    for line in &lines {
        let last = line.chars().last().unwrap();
        assert!(
            !OPENING.contains(&last),
            "{family}: a line ends with an opening bracket {last:?}: {lines:?}"
        );
    }
    assert_eq!(lines[0], "你好世界", "{family}: {lines:?}");
    assert!(lines[1].starts_with('「'), "{family}: {lines:?}");
}

#[test]
fn cjk_unbroken_text_with_no_spaces_fills_each_line_to_the_width() {
    let text = "今日はとても良い天気ですね";
    let Some(family) = font_for("cjk_kana_wrap", text, CJK_FONTS, CJK_PACKAGE) else {
        return;
    };
    let mut s = Shaper::new();
    let width = 4.5 * s.width("今", &family);
    let shaped = s.shape(text, &family, width, LTR);
    let lines = line_texts(&shaped);
    assert_lines_partition(&shaped);
    assert!(lines.len() >= 3, "{family}: {lines:?}");
    // Every line but the last is as full as the text lets it be: another character would not fit.
    for (i, line) in lines.iter().enumerate().take(lines.len() - 1) {
        let next = lines[i + 1].chars().next().unwrap();
        let wider = s.width(&format!("{line}{next}"), &family);
        assert!(
            wider > width || OPENING.contains(&next) || CLOSING.contains(&next),
            "{family}: line {i} {line:?} could have taken {next:?}: {wider} <= {width}"
        );
    }
    shaped.assert_carets_not_inside(&graphemes(text));
}

// ---------------------------------------------------------------------------------------------
// Emoji sequences
// ---------------------------------------------------------------------------------------------

#[test]
fn emoji_sequences_are_one_cluster() {
    let sequences = [
        ("skin tone", "\u{1F44D}\u{1F3FD}"),
        ("flag", "\u{1F1EF}\u{1F1F5}"),
        (
            "family",
            "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}\u{200D}\u{1F466}",
        ),
        ("heart with variation selector", "\u{2764}\u{FE0F}"),
        ("woman technologist", "\u{1F469}\u{200D}\u{1F4BB}"),
    ];
    let mut s = Shaper::new();
    for (name, seq) in sequences {
        let Some(family) = font_for("emoji_sequences", seq, EMOJI_FONTS, EMOJI_PACKAGE) else {
            continue;
        };
        let shaped = s.shape(seq, &family, WIDE, LTR);
        assert_eq!(
            shaped.clusters,
            one(0..seq.len()),
            "{name} {seq:?} in {family} is not one cluster\n{}",
            shaped.describe()
        );
    }
}

#[test]
fn emoji_sequences_next_to_each_other_stay_apart() {
    // Two sequences of different widths per character, so that their clusters read apart: a skin
    // tone pair (2 characters) and a family (7).
    let skin = "\u{1F44D}\u{1F3FD}";
    let family_seq = "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}\u{200D}\u{1F466}";
    let both = format!("{skin}{family_seq}");
    let Some(family) = font_for("emoji_neighbors", &both, EMOJI_FONTS, EMOJI_PACKAGE) else {
        return;
    };
    let mut s = Shaper::new();
    let shaped = s.shape(&both, &family, WIDE, LTR);
    assert_eq!(
        shaped.clusters,
        vec![0..skin.len(), skin.len()..both.len()],
        "{family}: {}",
        shaped.describe()
    );
    shaped.assert_visual_order();
    // The same pair the other way round.
    let both = format!("{family_seq}{skin}");
    let shaped = s.shape(&both, &family, WIDE, LTR);
    assert_eq!(
        shaped.clusters,
        vec![0..family_seq.len(), family_seq.len()..both.len()],
        "{family}: {}",
        shaped.describe()
    );
}

#[test]
fn emoji_sequence_is_not_wider_than_its_parts_taken_apart() {
    // A family drawn as one picture is about one emoji wide; drawn as four it is four.
    let seq = "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}\u{200D}\u{1F466}";
    let Some(family) = font_for("emoji_family_width", seq, EMOJI_FONTS, EMOJI_PACKAGE) else {
        return;
    };
    let mut s = Shaper::new();
    let whole = s.width(seq, &family);
    let parts = ["\u{1F468}", "\u{1F469}", "\u{1F467}", "\u{1F466}"];
    let apart: f32 = parts.iter().map(|p| s.width(p, &family)).sum();
    // A font with no glyph for the sequence draws the four people side by side (that width is
    // `apart`); a font with it draws one picture.
    if close(whole, apart) {
        eprintln!(
            "SKIPPED emoji_family_width: {family} has no glyph for the family sequence (whole \
             {whole}, apart {apart}); a current Noto Color Emoji has it"
        );
        return;
    }
    assert!(whole < apart, "{family}: whole {whole}, apart {apart}");
    let one = s.width(parts[0], &family);
    assert!(
        whole <= 1.6 * one,
        "{family}: the family is {whole} wide, one emoji {one}"
    );
}

// ---------------------------------------------------------------------------------------------
// Latin controls: marks that add no advance
// ---------------------------------------------------------------------------------------------

#[test]
fn latin_combining_marks_join_their_letters_cluster_and_add_no_advance() {
    let mut s = Shaper::new();
    for (marked, base) in [("e\u{301}", "e"), ("a\u{300}\u{323}", "a")] {
        let (with, without) = (s.width(marked, "Roboto"), s.width(base, "Roboto"));
        assert!(
            close(with, without),
            "{marked:?} is {with}, {base:?} {without}"
        );
        let shaped = s.shape(marked, "Roboto", WIDE, LTR);
        shaped.assert_one_cluster();
    }
    // Several accented letters in a row: one cluster per letter.
    let word = "e\u{301}cole\u{301}";
    let shaped = s.shape(word, "Roboto", WIDE, LTR);
    shaped.assert_clusters_are_graphemes();
    assert_eq!(shaped.clusters.len(), 5, "{}", shaped.describe());
    shaped.assert_visual_order();
}

// ---------------------------------------------------------------------------------------------
// Carets in merged clusters: what a click resolves to
// ---------------------------------------------------------------------------------------------

#[test]
fn clicks_never_land_between_a_letter_and_its_combining_mark() {
    let mut s = Shaper::new();
    for text in [
        "e\u{301}",
        "a\u{300}\u{323}",
        "\u{643}\u{64E}\u{62A}\u{64E}",
    ] {
        let shaped = s.shape(text, "Roboto", WIDE, LTR);
        shaped.assert_carets_not_inside(&graphemes(text));
    }
}

#[test]
fn clicks_never_land_inside_an_emoji_sequence_or_a_pointed_hebrew_letter() {
    let mut s = Shaper::new();
    let family_seq = "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}\u{200D}\u{1F466}";
    let skin = "\u{1F44D}\u{1F3FD}";
    if let Some(family) = font_for(
        "emoji_carets",
        &format!("{family_seq}{skin}"),
        EMOJI_FONTS,
        EMOJI_PACKAGE,
    ) {
        for text in [family_seq, skin] {
            let shaped = s.shape(text, &family, WIDE, LTR);
            shaped.assert_carets_not_inside(&graphemes(text));
        }
    }
    let pointed = "\u{5E9}\u{5B8}\u{5C1}\u{5DC}\u{5D5}\u{5B9}\u{5DD}";
    if let Some(family) = font_for("hebrew_carets", pointed, HEBREW_FONTS, HEBREW_PACKAGE) {
        let shaped = s.shape(pointed, &family, WIDE, LTR);
        shaped.assert_carets_not_inside(&graphemes(pointed));
    }
}

/// Every grapheme boundary of `text`, ends included.
fn boundaries(text: &str) -> BTreeSet<usize> {
    graphemes(text)
        .iter()
        .flat_map(|g| [g.start, g.end])
        .collect()
}

impl Shaped {
    /// A click lands on a grapheme boundary and every boundary can be reached.
    fn assert_carets_are_the_grapheme_boundaries(&self) {
        assert_eq!(self.carets, boundaries(&self.text), "{}", self.describe());
    }
}

#[test]
fn clicks_on_pointed_hebrew_right_to_left_reach_every_grapheme_boundary_and_none_inside() {
    // shin + qamats + shin dot, lamed, vav + holam, final mem.
    let pointed = "\u{5E9}\u{5B8}\u{5C1}\u{5DC}\u{5D5}\u{5B9}\u{5DD}";
    let Some(family) = font_for("hebrew_rtl_carets", pointed, HEBREW_FONTS, HEBREW_PACKAGE) else {
        return;
    };
    let mut s = Shaper::new();
    for direction in [RTL, LTR] {
        let shaped = s.shape(pointed, &family, WIDE, direction);
        shaped.assert_carets_are_the_grapheme_boundaries();
    }
}

#[test]
fn clicks_on_arabic_marks_and_a_marked_lam_alef_never_split_a_grapheme() {
    // kaf + fatha, teh + fatha; lam + fatha + alef (the pair is one cluster, or joined forms).
    for text in [
        "\u{643}\u{64E}\u{62A}\u{64E}",
        "\u{644}\u{64E}\u{627}",
        "\u{644}\u{627}\u{64B}",
    ] {
        let mut s = Shaper::new();
        for direction in [RTL, LTR] {
            let shaped = s.shape(text, "Roboto", WIDE, direction);
            shaped.assert_carets_are_the_grapheme_boundaries();
        }
    }
}

#[test]
fn clicks_in_a_devanagari_syllable_never_split_it() {
    let ki = "\u{915}\u{93F}";
    let ksha = "\u{915}\u{94D}\u{937}";
    let hindi = "\u{939}\u{93F}\u{928}\u{94D}\u{926}\u{940}";
    let all = format!("{ki}{ksha}{hindi}");
    let Some(family) = font_for(
        "devanagari_carets",
        &all,
        DEVANAGARI_FONTS,
        DEVANAGARI_PACKAGE,
    ) else {
        return;
    };
    let mut s = Shaper::new();
    for text in [ki, ksha, hindi, all.as_str()] {
        let shaped = s.shape(text, &family, WIDE, LTR);
        shaped.assert_carets_not_inside(&graphemes(text));
        // Past either end of the line, or in a grapheme, it is a boundary of the text.
        assert!(
            shaped.carets.is_subset(&boundaries(text)),
            "{}",
            shaped.describe()
        );
    }
}

#[test]
fn a_drag_ending_inside_a_sequence_ends_on_a_boundary_and_never_goes_backwards() {
    // A drag asks `hit_test_text` for its end at every pointer position along the way.
    let text = "x\u{65}\u{301}\u{41}\u{300}\u{323}y";
    let mut s = Shaper::new();
    let node = node_id();
    let state = state(text, "Roboto", LTR);
    let at = place(WIDE);
    let line = s.r.access_lines(node, &state, at)[0].clone();
    let y = (line.y0 + line.y1) / 2.0;
    let allowed = boundaries(text);
    let mut previous = 0;
    let mut x = line.x0 - 4.0;
    while x <= line.x1 + 4.0 {
        let end = s.r.hit_test_text(node, &state, at, Point::new(x, y));
        assert!(allowed.contains(&end), "x {x}: {end} is inside a grapheme");
        assert!(end >= previous, "x {x}: {end} after {previous}");
        previous = end;
        x += STEP;
    }
    assert_eq!(previous, text.len());
}

#[test]
fn a_click_in_a_text_input_never_lands_inside_a_grapheme() {
    let text = "ae\u{301}b\u{1F44D}\u{1F3FD}c";
    let mut s = Shaper::new();
    let state = TextFieldState::new(text, "Roboto", 400.0, FONT_SIZE);
    let allowed = boundaries(text);
    let mut seen = BTreeSet::new();
    let mut x = -4.0;
    while x < 200.0 {
        let offset =
            s.r.hit_test_position(&state, place(WIDE), Point::new(x, FONT_SIZE as f64 / 2.0));
        assert!(
            allowed.contains(&offset),
            "x {x}: {offset} is inside a grapheme"
        );
        seen.insert(offset);
        x += STEP;
    }
    assert!(seen.contains(&0) && seen.contains(&text.len()), "{seen:?}");
}

#[test]
fn clicks_on_plain_ascii_still_reach_every_offset_nearest_first() {
    let text = "hello world";
    let mut s = Shaper::new();
    let shaped = s.shape(text, "Roboto", WIDE, LTR);
    assert_eq!(shaped.carets, (0..=text.len()).collect::<BTreeSet<_>>());
    // Each character's own place decides: the left half is the offset before it, the right
    // half the offset after it.
    let node = node_id();
    let state = state(text, "Roboto", LTR);
    let at = place(WIDE);
    let line = s.r.access_lines(node, &state, at)[0].clone();
    let y = (line.y0 + line.y1) / 2.0;
    for (i, &(left_edge, advance)) in line.chars.iter().enumerate().take(text.len()) {
        let x0 = line.x0 + f64::from(left_edge);
        let quarter = f64::from(advance) / 4.0;
        let left =
            s.r.hit_test_text(node, &state, at, Point::new(x0 + quarter, y));
        let right = s.r.hit_test_text(
            node,
            &state,
            at,
            Point::new(x0 + f64::from(advance) - quarter, y),
        );
        assert_eq!((left, right), (i, i + 1), "character {i}");
    }
}

// ---------------------------------------------------------------------------------------------
// Mixed directions (Arabic is the bundled face: the same on every machine)
// ---------------------------------------------------------------------------------------------

#[test]
fn arabic_inside_left_to_right_text_is_one_reversed_run() {
    let mut s = Shaper::new();
    // "abc " + marhaba + " def"
    let arabic = "\u{645}\u{631}\u{62D}\u{628}\u{627}";
    let text = format!("abc {arabic} def");
    let shaped = s.shape(&text, "Roboto", WIDE, LTR);
    let run = 4..4 + arabic.len();
    assert_eq!(shaped.lines.len(), 1);
    assert_eq!(
        shaped.lines[0].rtl,
        vec![run.clone()],
        "{}",
        shaped.describe()
    );
    shaped.assert_visual_order();
    shaped.assert_carets_not_inside(&graphemes(&text));

    // Left to right on screen: "abc", the Arabic run, "def".
    let lefts = shaped.lefts().concat();
    let right_of = |range: Range<usize>| {
        lefts
            .iter()
            .filter(|(b, _, _)| range.contains(b))
            .map(|(_, x, a)| x + f64::from(*a))
            .fold(f64::MIN, f64::max)
    };
    let left_of = |range: Range<usize>| {
        lefts
            .iter()
            .filter(|(b, _, _)| range.contains(b))
            .map(|(_, x, _)| *x)
            .fold(f64::MAX, f64::min)
    };
    let end = text.len();
    assert!(
        right_of(0..4) <= left_of(run.clone()) + 0.01,
        "{}",
        shaped.describe()
    );
    assert!(
        right_of(run.clone()) <= left_of(run.end..end) + 0.01,
        "{}",
        shaped.describe()
    );
    // The run's first letter is its rightmost, its last letter the leftmost.
    assert!(
        shaped.left_of(run.start) > shaped.left_of(run.end - 2),
        "{}",
        shaped.describe()
    );
}

#[test]
fn left_to_right_runs_and_digits_inside_right_to_left_text_keep_their_order() {
    let mut s = Shaper::new();
    let first = "\u{645}\u{631}\u{62D}\u{628}\u{627}";
    let second = "\u{639}\u{627}\u{644}\u{645}";
    // Arabic, a Latin word with a number, Arabic again: the paragraph runs right to left.
    let text = format!("{first} abc 123 {second}");
    let shaped = s.shape(&text, "Roboto", WIDE, LTR);
    shaped.assert_visual_order();
    shaped.assert_carets_not_inside(&graphemes(&text));

    let abc = first.len() + 1;
    let digits = abc + 4;
    let second_at = digits + 4;
    let x_of = |byte: usize| shaped.left_of(byte);
    // The first Arabic word is the rightmost, the second the leftmost, the Latin run between,
    // and the Latin run reads left to right ("abc" before "123", digits in order).
    assert!(x_of(0) > x_of(abc), "{}", shaped.describe());
    assert!(x_of(abc) > x_of(second_at), "{}", shaped.describe());
    assert!(x_of(abc) < x_of(digits), "{}", shaped.describe());
    assert!(
        x_of(digits) < x_of(digits + 1) && x_of(digits + 1) < x_of(digits + 2),
        "{}",
        shaped.describe()
    );
    assert!(shaped.is_rtl(0), "{}", shaped.describe());
    assert!(!shaped.is_rtl(abc), "{}", shaped.describe());
    assert!(!shaped.is_rtl(digits), "{}", shaped.describe());
}

#[test]
fn hebrew_inside_left_to_right_text_is_one_reversed_run() {
    let hebrew = "\u{5E9}\u{5DC}\u{5D5}\u{5DD}";
    if font_for("hebrew_mixed", hebrew, HEBREW_FONTS, HEBREW_PACKAGE).is_none() {
        return;
    }
    let mut s = Shaper::new();
    let text = format!("abc {hebrew} def");
    let shaped = s.shape(&text, "Roboto", WIDE, LTR);
    assert_eq!(
        shaped.lines[0].rtl,
        one(4..4 + hebrew.len()),
        "{}",
        shaped.describe()
    );
    shaped.assert_visual_order();
    shaped.assert_carets_not_inside(&graphemes(&text));
}

#[test]
fn a_right_to_left_node_direction_does_not_reorder_text_that_has_a_strong_character() {
    // The node's direction only decides text with no strong character (see text_direction.rs);
    // Arabic text is right to left in either, so the run structure is the same.
    let mut s = Shaper::new();
    let text = "\u{643}\u{62A}\u{627}\u{628}";
    let ltr = s.shape(text, "Roboto", WIDE, LTR);
    let rtl = s.shape(text, "Roboto", WIDE, RTL);
    assert_eq!(ltr.clusters, rtl.clusters);
    assert_eq!(ltr.lines[0].rtl, rtl.lines[0].rtl);
}

// ---------------------------------------------------------------------------------------------
// Determinism
// ---------------------------------------------------------------------------------------------

type LineFingerprint = (usize, usize, Vec<(u32, u32)>, Vec<Range<usize>>);
type Fingerprint = (Vec<Range<usize>>, Vec<LineFingerprint>, BTreeSet<usize>);

/// What a shaping decided, as comparable plain data (bit-exact advances).
fn fingerprint(s: &Shaped) -> Fingerprint {
    let lines = s
        .lines
        .iter()
        .map(|l| {
            (
                l.start,
                l.end,
                l.chars
                    .iter()
                    .map(|(x, a)| (x.to_bits(), a.to_bits()))
                    .collect(),
                l.rtl.clone(),
            )
        })
        .collect();
    (s.clusters.clone(), lines, s.carets.clone())
}

#[test]
fn shaping_the_same_text_twice_gives_the_same_clusters_and_places() {
    // Latin, Arabic, a mark, digits: all from fonts this crate bundles.
    let text = "Offline \u{643}\u{644}\u{627}\u{645} e\u{301} 2024 \u{627}\u{644}\u{644}\u{647}";
    let mut one = Shaper::new();
    let first = one.shape(text, "Roboto", WIDE, LTR);
    // The same renderer again (its caches answer), and a new one with new font contexts.
    let again = one.shape(text, "Roboto", WIDE, LTR);
    let mut two = Shaper::new();
    let fresh = two.shape(text, "Roboto", WIDE, LTR);
    assert_eq!(
        fingerprint(&first),
        fingerprint(&again),
        "{}",
        first.describe()
    );
    assert_eq!(
        fingerprint(&first),
        fingerprint(&fresh),
        "{}",
        first.describe()
    );
    // And at a width that wraps, where the break must land on the same byte both times.
    let narrow = 120.0;
    let a = one.shape(text, "Roboto", narrow, LTR);
    let b = two.shape(text, "Roboto", narrow, LTR);
    assert!(a.lines.len() >= 2, "{}", a.describe());
    assert_eq!(fingerprint(&a), fingerprint(&b), "{}", a.describe());
}

/// A one-range list (`vec![a..b]` trips clippy's single_range_in_vec_init).
fn one(range: std::ops::Range<usize>) -> Vec<std::ops::Range<usize>> {
    vec![range]
}
