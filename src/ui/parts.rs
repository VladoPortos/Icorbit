//! Sub-rects of the controls block (tabs, search, "All shortcuts"), shared by drawing and
//! hit-testing. Pure: text widths are passed in.

use crate::layout::RectF;

pub const TABS_H: f32 = 36.0;
pub const TAB_PAD: f32 = 20.0;
pub const TAB_SEP_GAP: f32 = 14.0;
pub const SEARCH_W: f32 = 434.0;
pub const SEARCH_H: f32 = 46.0;
pub const ALL_W: f32 = 236.0;
pub const ALL_H: f32 = 40.0;
const GAP_TABS_SEARCH: f32 = 16.0;
const GAP_SEARCH_ALL: f32 = 12.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ControlsParts {
    pub tabs_row: RectF,
    pub search: RectF,
    pub all_button: RectF,
}

pub fn controls_parts(block: RectF) -> ControlsParts {
    let cx = block.center().x;
    let tabs_row = RectF::new(block.x, block.y, block.w, TABS_H);
    let search = RectF::new(
        cx - SEARCH_W / 2.0,
        tabs_row.bottom() + GAP_TABS_SEARCH,
        SEARCH_W,
        SEARCH_H,
    );
    let all_button = RectF::new(
        cx - ALL_W / 2.0,
        search.bottom() + GAP_SEARCH_ALL,
        ALL_W,
        ALL_H,
    );
    ControlsParts {
        tabs_row,
        search,
        all_button,
    }
}

/// Tab pills for the given text widths, centred in `row`. Padding shrinks if the row is narrow.
pub fn tab_rects(row: RectF, text_widths: &[f32]) -> Vec<RectF> {
    let n = text_widths.len();
    if n == 0 {
        return Vec::new();
    }
    let text: f32 = text_widths.iter().sum();
    let gaps = TAB_SEP_GAP * (n - 1) as f32;
    let pad = ((row.w - text - gaps) / (2 * n) as f32).clamp(4.0, TAB_PAD);
    let total = text + gaps + 2.0 * pad * n as f32;
    let mut x = row.center().x - total / 2.0;
    text_widths
        .iter()
        .map(|w| {
            let r = RectF::new(x, row.y, w + 2.0 * pad, row.h);
            x += r.w + TAB_SEP_GAP;
            r
        })
        .collect()
}

pub const CHIP_PAD: f32 = 14.0;
pub const CHIP_GAP: f32 = 8.0;

/// Left-aligned filter chips starting in `row`; chips that do not fit wrap onto further rows
/// below it (`CHIP_ROW` apart), so every chip is always shown. A chip wider than the row gets
/// a row of its own.
pub fn chip_rects(row: RectF, text_widths: &[f32]) -> Vec<RectF> {
    let (mut x, mut y) = (row.x, row.y);
    let mut out: Vec<RectF> = Vec::with_capacity(text_widths.len());
    for w in text_widths {
        let mut r = RectF::new(x, y, w + 2.0 * CHIP_PAD, row.h);
        if r.right() > row.right() + 0.01 && x > row.x {
            y += crate::layout::grid::CHIP_ROW;
            r = RectF::new(row.x, y, r.w, row.h);
        }
        x = r.right() + CHIP_GAP;
        out.push(r);
    }
    out
}

/// Number of rows `chip_rects` uses for these chips (at least one).
pub fn chip_row_count(row: RectF, text_widths: &[f32]) -> usize {
    chip_rects(row, text_widths).last().map_or(1, |r| {
        ((r.y - row.y) / crate::layout::grid::CHIP_ROW).round() as usize + 1
    })
}

/// Header of the All-shortcuts panel: search field and chip row.
pub fn grid_header(panel: RectF) -> (RectF, RectF) {
    use crate::layout::grid::PAD;
    let search = RectF::new(panel.x + PAD, panel.y + PAD, panel.w - 2.0 * PAD, 40.0);
    let chips = RectF::new(
        panel.x + PAD,
        search.bottom() + 12.0,
        panel.w - 2.0 * PAD,
        30.0,
    );
    (search, chips)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chips_flow_left_and_wrap_overflow() {
        use crate::layout::grid::CHIP_ROW;
        let row = RectF::new(10.0, 0.0, 200.0, 30.0);
        let r = chip_rects(row, &[40.0, 40.0, 40.0]);
        assert_eq!(
            r.len(),
            3,
            "overflowing chips wrap instead of being dropped"
        );
        assert_eq!(r[0].x, 10.0);
        assert!((r[1].x - (r[0].right() + CHIP_GAP)).abs() < 0.01);
        assert_eq!(
            (r[2].x, r[2].y),
            (10.0, CHIP_ROW),
            "third chip starts the next row"
        );
        assert_eq!(chip_row_count(row, &[40.0, 40.0, 40.0]), 2);
        assert_eq!(chip_row_count(row, &[40.0]), 1);
        assert_eq!(chip_row_count(row, &[]), 1);
        // A chip wider than the row still gets placed, alone on its row.
        let r = chip_rects(row, &[40.0, 500.0, 40.0]);
        assert_eq!(r.len(), 3);
        assert_eq!((r[1].x, r[1].y), (10.0, CHIP_ROW));
        assert_eq!(r[2].y, 2.0 * CHIP_ROW);
    }

    #[test]
    fn grid_header_fits_in_header_band() {
        let panel = RectF::new(0.0, 0.0, 560.0, 500.0);
        let (s, c) = grid_header(panel);
        assert!(c.bottom() <= crate::layout::grid::HEADER);
        assert!(s.bottom() < c.y);
    }

    #[test]
    fn controls_parts_stack_inside_block_centered() {
        let block = RectF::new(740.0, 580.0, 440.0, 150.0);
        let p = controls_parts(block);
        for r in [p.tabs_row, p.search, p.all_button] {
            assert!(block.contains_rect(&r), "{r:?}");
            assert!((r.center().x - block.center().x).abs() < 0.01);
        }
        assert!(p.tabs_row.bottom() <= p.search.y && p.search.bottom() <= p.all_button.y);
        assert_eq!((p.search.w, p.search.h), (SEARCH_W, SEARCH_H));
    }

    #[test]
    fn tab_rects_centered_and_ordered() {
        let row = RectF::new(0.0, 0.0, 440.0, 36.0);
        let r = tab_rects(row, &[70.0, 50.0, 52.0, 36.0]);
        assert_eq!(r.len(), 4);
        for w in r.windows(2) {
            assert!(w[0].right() + TAB_SEP_GAP - 0.01 <= w[1].x);
        }
        let mid = (r[0].x + r[3].right()) / 2.0;
        assert!((mid - row.center().x).abs() < 0.01);
        assert!((r[0].w - (70.0 + 2.0 * TAB_PAD)).abs() < 0.01);
    }

    #[test]
    fn tab_rects_shrink_padding_when_too_wide() {
        let row = RectF::new(0.0, 0.0, 300.0, 36.0);
        let r = tab_rects(row, &[80.0, 80.0, 80.0]);
        assert!(r[0].x >= row.x - 0.01 && r[2].right() <= row.right() + 0.01);
    }
}
