/// How wide a board column is drawn, from how many cards it holds, so more of the board fits without scrolling.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ColumnWidth {
    /// Empty: half the usual share of the width.
    Slim,
    Normal,
    /// More cards than fit its height: double width, with cards two across.
    Wide,
}

/// A wide column only narrows again once its cards would fit in one stack with this much height to spare,
/// since cards get shorter when wider and it would otherwise flip back and forth.
const NARROW_AGAIN_BELOW: f32 = 0.85;

impl ColumnWidth {
    /// `stacked_height` is the cards' height as one stack and `available` the height they have, both from the last
    /// layout; `available` is zero before the column was first laid out.
    pub fn for_layout(cards: usize, stacked_height: f32, available: f32, was_wide: bool) -> Self {
        let wide = match () {
            _ if available <= 0.0 => was_wide,
            _ if was_wide => stacked_height > available * NARROW_AGAIN_BELOW,
            _ => stacked_height > available,
        };
        match cards {
            0 => Self::Slim,
            _ if wide => Self::Wide,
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

/// The height of stacks of cards laid end to end as one stack, with `gap` between them.
pub fn stacked_height(stack_heights: &[f32], gap: f32) -> f32 {
    stack_heights.iter().sum::<f32>() + gap * stack_heights.len().saturating_sub(1) as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_columns_are_slim_overflowing_ones_wide_and_the_rest_normal() {
        assert_eq!(ColumnWidth::for_layout(0, 900.0, 500.0, false), ColumnWidth::Slim);
        assert_eq!(ColumnWidth::for_layout(3, 400.0, 500.0, false), ColumnWidth::Normal);
        assert_eq!(ColumnWidth::for_layout(6, 700.0, 500.0, false), ColumnWidth::Wide);
        assert_eq!(ColumnWidth::Wide.share(), 2.0 * ColumnWidth::Normal.share());
        assert_eq!(ColumnWidth::Wide.cards_across(), 2);
    }

    #[test]
    fn a_wide_column_narrows_only_with_room_to_spare_and_keeps_its_width_before_layout() {
        assert_eq!(ColumnWidth::for_layout(6, 450.0, 500.0, true), ColumnWidth::Wide);
        assert_eq!(ColumnWidth::for_layout(6, 400.0, 500.0, true), ColumnWidth::Normal);
        assert_eq!(ColumnWidth::for_layout(6, 0.0, 0.0, true), ColumnWidth::Wide);
        assert_eq!(ColumnWidth::for_layout(6, 0.0, 0.0, false), ColumnWidth::Normal);
    }

    #[test]
    fn stacks_add_up_with_the_gaps_between_them() {
        assert_eq!(stacked_height(&[300.0, 200.0], 8.0), 508.0);
        assert_eq!(stacked_height(&[300.0], 8.0), 300.0);
        assert_eq!(stacked_height(&[], 8.0), 0.0);
    }
}
