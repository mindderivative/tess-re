//! Layout direction: which way inline content runs (`ltr` or `rtl`), and the logical
//! (`start`/`end`) padding, margin and inset that follow it.
//!
//! A node's `direction` is inherited down the tree (`Tree::set_direction`,
//! `Tree::resolved_direction`); `auto` takes it from the first strong character of the node's
//! text and inherits when there is none (`DirectionSetting`); taffy mirrors flex rows, the cross axis of flex columns and
//! grid columns from the `Style::direction` the tree gives it. Physical names (`left`,
//! `padding_right`, ...) never change meaning; the logical ones are stored here, apart from
//! the node's physical `layout_style`, and laid over a copy of it each time the style is
//! pushed to taffy, so a change of direction is a change of that overlay and nothing is
//! rewritten.

use std::borrow::Cow;

use taffy::geometry::Rect;
use taffy::prelude::{LengthPercentage, LengthPercentageAuto, Style};

/// The direction text and inline content run. `LeftToRight` is the default, and what a tree
/// has until a `direction` is set.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Direction {
    #[default]
    LeftToRight,
    RightToLeft,
}

impl Direction {
    /// The names the `direction` property takes, as `(name, direction)`.
    pub const ALL: [(&'static str, Direction); 2] = [
        ("ltr", Direction::LeftToRight),
        ("rtl", Direction::RightToLeft),
    ];

    /// The name the `direction` property reads back as.
    pub fn name(self) -> &'static str {
        match self {
            Direction::LeftToRight => "ltr",
            Direction::RightToLeft => "rtl",
        }
    }

    pub fn is_rtl(self) -> bool {
        self == Direction::RightToLeft
    }

    /// The direction taffy lays the node out in.
    pub(crate) fn taffy(self) -> taffy::style::Direction {
        match self {
            Direction::LeftToRight => taffy::style::Direction::Ltr,
            Direction::RightToLeft => taffy::style::Direction::Rtl,
        }
    }

    /// The logical slot (`0` start, `1` end) of physical side `side` (`0` left, `1` right),
    /// and the physical side of a logical slot: the same swap, so one function does both.
    fn swap(self, index: usize) -> usize {
        if self.is_rtl() { 1 - index } else { index }
    }
}

/// What a node's `direction` was set to: a fixed direction, or `Auto`, which takes it from the
/// first strong character of the node's text (see `first_strong_direction` and
/// `Tree::set_direction`). A node with no setting inherits its parent's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DirectionSetting {
    Fixed(Direction),
    Auto,
}

impl DirectionSetting {
    /// The names the `direction` property takes, as `(name, setting)`.
    pub const ALL: [(&'static str, DirectionSetting); 3] = [
        ("ltr", DirectionSetting::Fixed(Direction::LeftToRight)),
        ("rtl", DirectionSetting::Fixed(Direction::RightToLeft)),
        ("auto", DirectionSetting::Auto),
    ];

    /// The name the `direction` property reads back as.
    pub fn name(self) -> &'static str {
        match self {
            DirectionSetting::Fixed(direction) => direction.name(),
            DirectionSetting::Auto => "auto",
        }
    }
}

impl From<Direction> for DirectionSetting {
    fn from(direction: Direction) -> Self {
        DirectionSetting::Fixed(direction)
    }
}

/// How the paragraph direction of a text node or text input is chosen (`text_direction`): the
/// direction its text is laid out against, which decides which edge `Start` alignment means and
/// where an input's text begins. Inherited down the tree like `direction`; the root has `Auto`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TextDirection {
    /// The first strong character of the text decides; text with none takes the node's
    /// `direction`. What text always did.
    #[default]
    Auto,
    /// The node's resolved `direction`, whatever the text.
    Node,
    /// This direction, whatever the node's and the text's.
    Fixed(Direction),
}

impl TextDirection {
    /// The names the `text_direction` property takes, as `(name, setting)`.
    pub const ALL: [(&'static str, TextDirection); 4] = [
        ("auto", TextDirection::Auto),
        ("node", TextDirection::Node),
        ("ltr", TextDirection::Fixed(Direction::LeftToRight)),
        ("rtl", TextDirection::Fixed(Direction::RightToLeft)),
    ];

    /// The name the `text_direction` property reads back as.
    pub fn name(self) -> &'static str {
        match self {
            TextDirection::Auto => "auto",
            TextDirection::Node => "node",
            TextDirection::Fixed(direction) => direction.name(),
        }
    }

    /// The paragraph direction: for a node of `node` direction whose text's first strong
    /// character is `strong` (`None` when it has none).
    pub fn paragraph(self, node: Direction, strong: Option<Direction>) -> Direction {
        match self {
            TextDirection::Auto => strong.unwrap_or(node),
            TextDirection::Node => node,
            TextDirection::Fixed(direction) => direction,
        }
    }
}

/// The direction of the first strong character of `text` (bidirectional class L, R or AL; digits,
/// punctuation, spaces and marks are skipped): right to left for R and AL, left to right for L;
/// `None` when there is none. Stops at the first strong character, so a long text costs what
/// precedes it. The class `parley` takes a paragraph's base direction from.
pub fn first_strong_direction(text: &str) -> Option<Direction> {
    use icu_properties::props::BidiClass;
    let classes = icu_properties::CodePointMapData::<BidiClass>::new();
    text.chars().find_map(|c| match classes.get(c) {
        BidiClass::LeftToRight => Some(Direction::LeftToRight),
        BidiClass::RightToLeft | BidiClass::ArabicLetter => Some(Direction::RightToLeft),
        _ => None,
    })
}

/// The physical sides (`[left, right]`) a property write sets, per family: what a write of
/// `padding_left`, `inset` or `margin` takes over from a logical value set earlier.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PhysicalEdges {
    pub padding: [bool; 2],
    pub margin: [bool; 2],
    pub inset: [bool; 2],
}

impl PhysicalEdges {
    pub fn any(&self) -> bool {
        [self.padding, self.margin, self.inset]
            .iter()
            .flatten()
            .any(|written| *written)
    }
}

/// The `padding_start`/`padding_end`, `margin_start`/`margin_end` and
/// `inset_start`/`inset_end` a node was given (slot `0` start, `1` end; `None` unset). They
/// win over the node's physical value on the side they name in the node's direction, and a
/// physical write to that side after them (`PhysicalEdges`) takes the side back: the later
/// `set` wins, as `padding` against `padding_left` does.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LogicalEdges {
    pub padding: [Option<LengthPercentage>; 2],
    pub margin: [Option<LengthPercentageAuto>; 2],
    pub inset: [Option<LengthPercentageAuto>; 2],
}

fn put<T>(rect: &mut Rect<T>, left: bool, value: T) {
    if left {
        rect.left = value;
    } else {
        rect.right = value;
    }
}

impl LogicalEdges {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// Lays every set slot over `style`, on the physical side it names in `direction`.
    /// `inset_owned` leaves the insets alone: the tree writes them itself for that node
    /// (anchored, a scroll view's content, a list's row, a layer), and its own value wins.
    pub fn apply(&self, style: &mut Style, direction: Direction, inset_owned: bool) {
        for slot in 0..2 {
            let left = direction.swap(slot) == 0;
            if let Some(value) = self.padding[slot] {
                put(&mut style.padding, left, value);
            }
            if let Some(value) = self.margin[slot] {
                put(&mut style.margin, left, value);
            }
            if let Some(value) = self.inset[slot].filter(|_| !inset_owned) {
                put(&mut style.inset, left, value);
            }
        }
    }

    /// Drops the slots a physical write to `written` takes over, in `direction`.
    pub fn clear(&mut self, written: &PhysicalEdges, direction: Direction) {
        for side in 0..2 {
            let slot = direction.swap(side);
            if written.padding[side] {
                self.padding[slot] = None;
            }
            if written.margin[side] {
                self.margin[slot] = None;
            }
            if written.inset[side] {
                self.inset[slot] = None;
            }
        }
    }
}

/// The style taffy lays a node out with, less the whole-pixel rounding of a text width
/// (`laid_out_style`): `style` with `logical` laid over it in `direction` (see
/// `LogicalEdges::apply` for `inset_owned`).
pub(crate) fn with_logical<'a>(
    style: &'a Style,
    logical: Option<&LogicalEdges>,
    direction: Direction,
    inset_owned: bool,
) -> Cow<'a, Style> {
    match logical {
        Some(logical) => {
            let mut out = style.clone();
            logical.apply(&mut out, direction, inset_owned);
            Cow::Owned(out)
        }
        None => Cow::Borrowed(style),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use taffy::prelude::length;

    fn plain() -> Style {
        Style::default()
    }

    #[test]
    fn a_logical_slot_lands_on_the_side_its_direction_names() {
        let logical = LogicalEdges {
            padding: [Some(LengthPercentage::length(7.0)), None],
            inset: [None, Some(length(3.0))],
            ..Default::default()
        };
        let mut ltr = Style::default();
        logical.apply(&mut ltr, Direction::LeftToRight, false);
        assert_eq!(ltr.padding.left, LengthPercentage::length(7.0));
        assert_eq!(ltr.padding.right, plain().padding.right);
        assert_eq!(ltr.inset.right, length(3.0));
        let mut rtl = Style::default();
        logical.apply(&mut rtl, Direction::RightToLeft, false);
        assert_eq!(rtl.padding.right, LengthPercentage::length(7.0));
        assert_eq!(rtl.padding.left, plain().padding.left);
        assert_eq!(rtl.inset.left, length(3.0));
    }

    #[test]
    fn an_owned_inset_is_left_to_the_tree_and_the_rest_still_applies() {
        let logical = LogicalEdges {
            padding: [Some(LengthPercentage::length(7.0)), None],
            inset: [Some(length(3.0)), None],
            ..Default::default()
        };
        let mut style = Style::default();
        logical.apply(&mut style, Direction::LeftToRight, true);
        assert_eq!(style.padding.left, LengthPercentage::length(7.0));
        assert_eq!(style.inset.left, plain().inset.left);
    }

    #[test]
    fn a_physical_write_takes_over_only_the_slot_on_that_side() {
        let mut logical = LogicalEdges {
            padding: [
                Some(LengthPercentage::length(1.0)),
                Some(LengthPercentage::length(2.0)),
            ],
            ..Default::default()
        };
        let left = PhysicalEdges {
            padding: [true, false],
            ..Default::default()
        };
        // Left is the start slot in ltr and the end slot in rtl.
        let mut in_ltr = logical.clone();
        in_ltr.clear(&left, Direction::LeftToRight);
        assert_eq!(in_ltr.padding[0], None);
        assert!(in_ltr.padding[1].is_some());
        logical.clear(&left, Direction::RightToLeft);
        assert!(logical.padding[0].is_some());
        assert_eq!(logical.padding[1], None);
    }
}
