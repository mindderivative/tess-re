//! The range-edit API of a text input (`node.edit(edits, selection, group)`): the pure part
//! checks a list of edits against the text and puts it in the order it is applied in; the
//! methods of `TextFieldState` at the end apply it as one edit transaction.
//!
//! Offsets are UTF-8 byte offsets into the text as it is when the call is made, the unit of
//! `selection`, `before_input` and the byte-range properties.

use std::time::Instant;

use crate::history::{EditKind, Sel};
use crate::node::TextFieldState;

/// One checked edit: bytes `start..end` of the current text become `text`. `index` is where the
/// edit was in the list the app gave, for messages.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Splice {
    pub start: usize,
    pub end: usize,
    pub text: String,
    pub index: usize,
}

/// Why a list of edits was refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EditError {
    /// `start` is after `end`.
    Inverted {
        index: usize,
        start: usize,
        end: usize,
    },
    /// An offset is past the end of the text.
    OutOfRange {
        index: usize,
        offset: usize,
        len: usize,
    },
    /// An offset is inside a character.
    NotBoundary { index: usize, offset: usize },
    /// The edit overlaps another one (`other` is that edit's index in the list).
    Overlap { index: usize, other: usize },
}

impl std::fmt::Display for EditError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Inverted { index, start, end } => {
                write!(f, "edit {index}: start {start} is after end {end}")
            }
            Self::OutOfRange { index, offset, len } => write!(
                f,
                "edit {index}: offset {offset} is past the end of the text ({len} bytes)"
            ),
            Self::NotBoundary { index, offset } => write!(
                f,
                "edit {index}: offset {offset} is inside a character (offsets are UTF-8 byte \
                 offsets on character boundaries)"
            ),
            Self::Overlap { index, other } => {
                write!(f, "edit {index} overlaps edit {other}")
            }
        }
    }
}

/// Checks `edits` (each `(start, end, text)`, offsets in `content`) and returns them as
/// non-overlapping splices in ascending order, ready to be applied from the last to the first so
/// each one's offsets are still those of the original text.
///
/// Every edit needs `start <= end <= content.len()` on character boundaries. Two edits overlap
/// when the second starts before the first ends; edits that touch (one ends where the next
/// starts) are fine, and so are insertions: several at one offset go in the order given, and an
/// insertion at the start of a replaced range goes before it. Nothing is applied here: the first
/// problem found (in list order for a bad edit, then in position order for an overlap) is the
/// error.
pub fn normalize(
    content: &str,
    edits: &[(usize, usize, String)],
) -> Result<Vec<Splice>, EditError> {
    let len = content.len();
    for (index, (start, end, _)) in edits.iter().enumerate() {
        if start > end {
            return Err(EditError::Inverted {
                index,
                start: *start,
                end: *end,
            });
        }
        for offset in [*start, *end] {
            if offset > len {
                return Err(EditError::OutOfRange { index, offset, len });
            }
            if !content.is_char_boundary(offset) {
                return Err(EditError::NotBoundary { index, offset });
            }
        }
    }
    let mut splices: Vec<Splice> = edits
        .iter()
        .enumerate()
        .map(|(index, (start, end, text))| Splice {
            start: *start,
            end: *end,
            text: text.clone(),
            index,
        })
        .collect();
    // Stable, so insertions at one offset keep the order they were given in.
    splices.sort_by_key(|s| (s.start, s.end));
    for pair in splices.windows(2) {
        if pair[1].start < pair[0].end {
            // Report the later edit of the two in the app's list.
            let (index, other) = if pair[1].index > pair[0].index {
                (pair[1].index, pair[0].index)
            } else {
                (pair[0].index, pair[1].index)
            };
            return Err(EditError::Overlap { index, other });
        }
    }
    Ok(splices)
}

/// Where byte `at` of the old text is after `splices` (from `normalize`) were applied: an offset
/// at or before an edit's start stays before its text, one at or after its end moves with the
/// edit, and one inside a replaced range goes after the new text.
pub fn map_offset(splices: &[Splice], at: usize) -> usize {
    let mut delta: isize = 0;
    for s in splices {
        if at <= s.start {
            break;
        }
        if at >= s.end {
            delta += s.text.len() as isize - (s.end - s.start) as isize;
        } else {
            return (s.start as isize + delta) as usize + s.text.len();
        }
    }
    (at as isize + delta) as usize
}

/// The text `splices` make of `content`.
pub fn apply_to(content: &str, splices: &[Splice]) -> String {
    let mut out = String::with_capacity(content.len());
    let mut at = 0;
    for s in splices {
        out.push_str(&content[at..s.start]);
        out.push_str(&s.text);
        at = s.end;
    }
    out.push_str(&content[at..]);
    out
}

/// Why `TextFieldState::edit` refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EditRefused {
    /// The edit list itself is wrong.
    Edits(EditError),
    /// `selection` is not in the text the edits make: `(start, end)`, with the new text's length.
    Selection {
        start: usize,
        end: usize,
        len: usize,
        boundary: bool,
    },
    /// The text input is read only.
    ReadOnly,
    /// The result is longer than `max_length` characters.
    TooLong { chars: usize, max: usize },
}

impl std::fmt::Display for EditRefused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Edits(e) => e.fmt(f),
            Self::Selection {
                start,
                end,
                boundary: false,
                ..
            } if start > end => write!(f, "selection ({start}, {end}): start is after end"),
            Self::Selection {
                start,
                end,
                len,
                boundary: false,
            } => write!(
                f,
                "selection ({start}, {end}) is past the end of the new text ({len} bytes)"
            ),
            Self::Selection { start, end, .. } => write!(
                f,
                "selection ({start}, {end}) is inside a character of the new text (offsets are \
                 UTF-8 byte offsets on character boundaries)"
            ),
            Self::ReadOnly => write!(f, "text_input is read_only"),
            Self::TooLong { chars, max } => write!(
                f,
                "the edit would make the text {chars} characters long, past max_length {max}"
            ),
        }
    }
}

impl TextFieldState {
    /// Applies `edits` (see `normalize`) as one edit: validated first, so a refusal leaves the
    /// text, the selection and the history as they were; then spliced from the last to the first
    /// through `splice`, so the folds and spans move exactly as for typing.
    ///
    /// The selection afterwards is `selection` (`(start, end)` in the new text) if given, else the
    /// old one mapped through the edits (`map_offset`), and never inside a fold. With a history
    /// on, the whole call is one `Programmatic` transaction recorded at `now`: always a new one,
    /// or, with `merge`, the newest if it is `Programmatic` too, still open and the selection is
    /// where it left it (see the `history` module). Returns whether the text changed.
    pub fn edit(
        &mut self,
        edits: &[(usize, usize, String)],
        selection: Option<(usize, usize)>,
        merge: bool,
        now: Instant,
    ) -> Result<bool, EditRefused> {
        if self.read_only {
            return Err(EditRefused::ReadOnly);
        }
        let splices: Vec<Splice> = normalize(&self.content, edits)
            .map_err(EditRefused::Edits)?
            .into_iter()
            // An empty insertion changes nothing and is not an edit.
            .filter(|s| s.start != s.end || !s.text.is_empty())
            .collect();
        let new_text = apply_to(&self.content, &splices);
        if let Some(max) = self.max_length {
            let chars = new_text.chars().count();
            if chars > max {
                return Err(EditRefused::TooLong { chars, max });
            }
        }
        let wanted = match selection {
            Some((start, end)) => {
                let len = new_text.len();
                let bad = |boundary| EditRefused::Selection {
                    start,
                    end,
                    len,
                    boundary,
                };
                if start > end {
                    return Err(bad(false));
                }
                if end > len {
                    return Err(bad(false));
                }
                if !new_text.is_char_boundary(start) || !new_text.is_char_boundary(end) {
                    return Err(bad(true));
                }
                Some(Sel {
                    anchor: start,
                    head: end,
                })
            }
            None => None,
        };
        let before = self.sel();
        let changed = new_text != self.content;
        if let Some(history) = self.history.as_deref_mut() {
            history.begin_merging(EditKind::Programmatic, now, before, merge);
        }
        for s in splices.iter().rev() {
            self.splice(s.start..s.end, &s.text);
        }
        let after = wanted.unwrap_or(Sel {
            anchor: map_offset(&splices, before.anchor),
            head: map_offset(&splices, before.head),
        });
        self.cursor = after.head;
        self.selection_anchor = (after.anchor != after.head).then_some(after.anchor);
        self.goal_column = None;
        self.goal_x = None;
        self.preedit = None;
        self.last_inserted = None;
        self.history_end();
        Ok(changed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn e(start: usize, end: usize, text: &str) -> (usize, usize, String) {
        (start, end, text.to_string())
    }

    fn run(content: &str, edits: &[(usize, usize, String)]) -> Result<String, EditError> {
        normalize(content, edits).map(|s| apply_to(content, &s))
    }

    #[test]
    fn a_single_edit_replaces_its_range() {
        assert_eq!(
            run("hello world", &[e(6, 11, "there")]).unwrap(),
            "hello there"
        );
        assert_eq!(run("abc", &[e(1, 1, "X")]).unwrap(), "aXbc", "an insertion");
        assert_eq!(run("abc", &[e(1, 2, "")]).unwrap(), "ac", "a deletion");
    }

    #[test]
    fn many_edits_use_offsets_of_the_current_text_in_any_order() {
        let edits = [e(8, 11, "C"), e(0, 1, "A"), e(4, 5, "BB")];
        let splices = normalize("a bc d ef gh", &edits).unwrap();
        assert_eq!(
            splices.iter().map(|s| s.start).collect::<Vec<_>>(),
            [0, 4, 8],
            "ascending"
        );
        assert_eq!(splices[0].index, 1, "and they remember where they were");
        assert_eq!(apply_to("a bc d ef gh", &splices), "A bcBBd eCh");
    }

    #[test]
    fn adjacent_edits_and_insertions_at_one_offset_are_fine() {
        assert_eq!(
            run("abcdef", &[e(0, 2, "X"), e(2, 4, "Y")]).unwrap(),
            "XYef"
        );
        // An insertion where a replaced range starts goes before it, whatever the list order.
        assert_eq!(
            run("abcdef", &[e(2, 4, "Y"), e(2, 2, "X")]).unwrap(),
            "abXYef"
        );
        // Insertions at one offset keep the order given.
        assert_eq!(run("ab", &[e(1, 1, "1"), e(1, 1, "2")]).unwrap(), "a12b");
        // An insertion where a replaced range ends.
        assert_eq!(
            run("abcdef", &[e(2, 4, "Y"), e(4, 4, "Z")]).unwrap(),
            "abYZef"
        );
    }

    #[test]
    fn overlapping_edits_are_refused_naming_the_later_one_in_the_list() {
        assert_eq!(
            run("abcdef", &[e(0, 3, "x"), e(2, 4, "y")]),
            Err(EditError::Overlap { index: 1, other: 0 })
        );
        assert_eq!(
            run("abcdef", &[e(2, 4, "y"), e(0, 3, "x")]),
            Err(EditError::Overlap { index: 1, other: 0 })
        );
        // An insertion inside a replaced range overlaps it.
        assert_eq!(
            run("abcdef", &[e(1, 5, ""), e(3, 3, "x")]),
            Err(EditError::Overlap { index: 1, other: 0 })
        );
        // The same range twice.
        assert!(run("abc", &[e(0, 1, "x"), e(0, 1, "y")]).is_err());
        assert_eq!(
            EditError::Overlap { index: 1, other: 0 }.to_string(),
            "edit 1 overlaps edit 0"
        );
    }

    #[test]
    fn out_of_range_and_inverted_edits_are_refused_by_index() {
        assert_eq!(
            run("abc", &[e(0, 1, "x"), e(2, 4, "y")]),
            Err(EditError::OutOfRange {
                index: 1,
                offset: 4,
                len: 3
            })
        );
        assert_eq!(
            run("abc", &[e(3, 3, "x")]).unwrap(),
            "abcx",
            "the end of the text is in range"
        );
        assert_eq!(
            run("abc", &[e(2, 1, "x")]),
            Err(EditError::Inverted {
                index: 0,
                start: 2,
                end: 1
            })
        );
        assert_eq!(
            EditError::OutOfRange {
                index: 1,
                offset: 4,
                len: 3
            }
            .to_string(),
            "edit 1: offset 4 is past the end of the text (3 bytes)"
        );
    }

    #[test]
    fn an_offset_inside_a_character_is_refused() {
        // "e" with an acute accent as one two-byte character, and an emoji of four bytes.
        let text = "\u{e9}\u{1f600}";
        assert_eq!(
            run(text, &[e(1, 2, "x")]),
            Err(EditError::NotBoundary {
                index: 0,
                offset: 1
            })
        );
        assert_eq!(
            run(text, &[e(0, 2, "x"), e(2, 4, "y")]),
            Err(EditError::NotBoundary {
                index: 1,
                offset: 4
            })
        );
        assert_eq!(run(text, &[e(0, 2, "x"), e(2, 6, "y")]).unwrap(), "xy");
    }

    #[test]
    fn inserting_into_an_empty_text_and_deleting_everything() {
        assert_eq!(run("", &[e(0, 0, "abc")]).unwrap(), "abc");
        assert_eq!(run("abc", &[e(0, 3, "")]).unwrap(), "");
        assert_eq!(run("", &[]).unwrap(), "");
        assert!(run("", &[e(0, 1, "")]).is_err());
        assert_eq!(run("abc", &[]).unwrap(), "abc", "no edits is no change");
    }

    #[test]
    fn offsets_map_through_the_edits_like_a_splice_does() {
        let splices =
            normalize("0123456789", &[e(2, 4, "ABCD"), e(6, 6, "-"), e(8, 10, "")]).unwrap();
        assert_eq!(apply_to("0123456789", &splices), "01ABCD45-67");
        let at = |p| map_offset(&splices, p);
        assert_eq!(at(0), 0);
        assert_eq!(at(2), 2, "at the start of a replaced range: stays before");
        assert_eq!(at(3), 6, "inside it: after the new text");
        assert_eq!(at(4), 6, "at its end: after the new text");
        assert_eq!(at(5), 7);
        assert_eq!(at(6), 8, "at an insertion: stays before it");
        assert_eq!(at(7), 10);
        assert_eq!(at(9), 11, "inside a deletion: where it was");
        assert_eq!(at(10), 11);
    }
}
