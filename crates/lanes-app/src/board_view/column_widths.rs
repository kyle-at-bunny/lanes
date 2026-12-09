use gpui_kit::*;
use lanes_core::column_width::{ColumnWidth, stacked_height};

use super::LanesApp;

/// Space between cards, and between the stacks of a wide column.
pub(super) const CARD_GAP: f32 = 8.;

/// A column's card area as last laid out, kept between frames to decide its width from the real card heights.
#[derive(Default)]
pub(super) struct ColumnLayout {
    scroll: ScrollHandle,
    wide: bool,
}

impl LanesApp {
    /// Widens columns whose cards overflowed in the last frame and narrows ones that have room again.
    pub(super) fn measure_columns(&mut self) {
        for column in &self.board.config.columns {
            let cards = self.tickets.iter().filter(|t| t.column == column.id).count();
            let layout = self.column_layouts.entry(column.id.clone()).or_default();
            let (stacked, available) = measured_heights(&layout.scroll);
            layout.wide = ColumnWidth::for_layout(cards, stacked, available, layout.wide) == ColumnWidth::Wide;
        }
    }

    /// The scroll handle to track the column's cards with, and how wide to draw it.
    pub(super) fn column_layout(&self, column_id: &str, cards: usize) -> (ScrollHandle, ColumnWidth) {
        let layout = self.column_layouts.get(column_id);
        let width = match cards {
            0 => ColumnWidth::Slim,
            _ if layout.is_some_and(|l| l.wide) => ColumnWidth::Wide,
            _ => ColumnWidth::Normal,
        };
        (layout.map(|l| l.scroll.clone()).unwrap_or_default(), width)
    }
}

/// The cards' height as one stack and the height the card area had, from the last layout.
fn measured_heights(scroll: &ScrollHandle) -> (f32, f32) {
    let stacks: Vec<f32> = (0..scroll.children_count()).filter_map(|ix| scroll.bounds_for_item(ix)).map(|b| f32::from(b.size.height)).collect();
    (stacked_height(&stacks, CARD_GAP), f32::from(scroll.bounds().size.height))
}
