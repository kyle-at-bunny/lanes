/// How wide a board column is drawn, from how many cards it holds, so more of the board fits without scrolling.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ColumnWidth {
    /// Empty: half the usual share of the width.
    Slim,
    Normal,
    /// More cards than fit its height: double width, with cards two across.
    Wide,
}

impl ColumnWidth {
    /// `fits` is how many cards fit the column's height in a single stack.
    pub fn for_cards(cards: usize, fits: usize) -> Self {
        match cards {
            0 => Self::Slim,
            n if n > fits.max(1) => Self::Wide,
            _ => Self::Normal,
        }
    }

    /// The column's share of the row's width, relative to a normal column.
    pub fn share(self) -> f32 {
        match self {
            Self::Slim => 0.5,
            Self::Normal => 1.0,
            Self::Wide => 2.0,
        }
    }

    /// How many cards sit side by side.
    pub fn cards_across(self) -> usize {
        if self == Self::Wide { 2 } else { 1 }
    }
}

/// How many cards of `card_height` (gap included) stack in `height`, never less than one.
pub fn cards_that_fit(height: f32, card_height: f32) -> usize {
    if card_height <= 0.0 { 1 } else { ((height / card_height).floor() as usize).max(1) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_columns_are_slim_overflowing_ones_wide_and_the_rest_normal() {
        assert_eq!(ColumnWidth::for_cards(0, 5), ColumnWidth::Slim);
        assert_eq!(ColumnWidth::for_cards(1, 5), ColumnWidth::Normal);
        assert_eq!(ColumnWidth::for_cards(5, 5), ColumnWidth::Normal);
        assert_eq!(ColumnWidth::for_cards(6, 5), ColumnWidth::Wide);
        assert_eq!(ColumnWidth::for_cards(2, 0), ColumnWidth::Wide);
        assert_eq!(ColumnWidth::Wide.share(), 2.0 * ColumnWidth::Normal.share());
        assert_eq!(ColumnWidth::Wide.cards_across(), 2);
    }

    #[test]
    fn at_least_one_card_fits() {
        assert_eq!(cards_that_fit(500.0, 96.0), 5);
        assert_eq!(cards_that_fit(50.0, 96.0), 1);
        assert_eq!(cards_that_fit(500.0, 0.0), 1);
    }
}
