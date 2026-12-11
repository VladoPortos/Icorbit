//! Sub-rects of the controls block (tabs, search, "All shortcuts"), shared by drawing and
//! hit-testing. Pure: text widths are passed in.

use crate::layout::{PointF, RectF};

pub const TABS_H: f32 = 36.0;
pub const SEARCH_H: f32 = 44.0;
pub const VISIBLE_TABS: usize = 5;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ControlsParts {
    pub tabs_row: RectF,
    pub search: RectF,
    pub all_button: RectF,
    pub settings: RectF,
}

impl ControlsParts {
    pub fn page_buttons(&self) -> [RectF; 2] {
        let cy = self.settings.center().y;
        [self.all_button.right() + 15.0, self.settings.x - 15.0]
            .map(|x| RectF::centered(PointF::new(x, cy), 28.0, 32.0))
    }
}

pub fn controls_parts(block: RectF) -> ControlsParts {
    let x = block.x + 12.0;
    let w = block.w - 24.0;
    let tabs_row = RectF::new(x, block.y + 12.0, w, TABS_H);
    let search = RectF::new(x, tabs_row.bottom() + 10.0, w, SEARCH_H);
    let y = search.bottom() + 5.0;
    let settings = RectF::new(search.right() - 108.0, y, 108.0, 36.0);
    let all_button = RectF::new(x, y, 196.0, settings.h);
    ControlsParts {
        tabs_row,
        search,
        all_button,
        settings,
    }
}

/// One page of groups. Keep button positions stable as the active label changes.
pub struct TabLayout {
    pub tabs: Vec<(usize, RectF)>,
    pub arrows: Option<[RectF; 2]>,
}

pub fn tab_layout(row: RectF, count: usize, active: usize) -> TabLayout {
    let arrows = (count > VISIBLE_TABS).then(|| {
        [
            RectF::new(row.x, row.y, 26.0, row.h),
            RectF::new(row.right() - 26.0, row.y, 26.0, row.h),
        ]
    });
    let inset = if arrows.is_some() { 30.0 } else { 0.0 };
    let first = active.min(count.saturating_sub(1)) / VISIBLE_TABS * VISIBLE_TABS;
    let n = (count - first).min(VISIBLE_TABS);
    let pitch = (row.w - 2.0 * inset + 4.0) / n.max(1) as f32;
    let tabs = (0..n)
        .map(|i| {
            (
                first + i,
                RectF::new(row.x + inset + pitch * i as f32, row.y, pitch - 4.0, row.h),
            )
        })
        .collect();
    TabLayout { tabs, arrows }
}

pub fn clear_button(search: RectF) -> RectF {
    RectF::centered(
        PointF::new(search.right() - 22.0, search.center().y),
        34.0,
        34.0,
    )
}

pub fn grid_back(panel: RectF) -> RectF {
    RectF::new(
        panel.x + crate::layout::grid::PAD,
        panel.y + 14.0,
        34.0,
        34.0,
    )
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
        let mut r = RectF::new(x, y, (w + 2.0 * CHIP_PAD).min(row.w), row.h);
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
pub fn grid_header(panel: RectF, compact: bool) -> (RectF, RectF) {
    use crate::layout::grid::{COMPACT_SAVING, PAD};
    let mut search = RectF::new(panel.x + PAD, panel.y + 60.0, panel.w - 2.0 * PAD, SEARCH_H);
    if compact {
        search.x += 44.0;
        search.w -= 200.0;
        search.y -= COMPACT_SAVING;
    }
    let chips = RectF::new(
        panel.x + PAD,
        search.bottom() + 12.0,
        panel.w - 2.0 * PAD,
        30.0,
    );
    (search, chips)
}

/// Widest a hover caption pill gets; longer names are ellipsised.
pub const CAPTION_MAX_W: f32 = 300.0;
/// Caption pill height with and without the detail line.
pub const CAPTION_H: f32 = 50.0;
pub const CAPTION_H_SINGLE: f32 = 28.0;
/// Gap between an icon's edge and its caption.
pub const CAPTION_GAP: f32 = 13.0;

/// `v` turned by `deg` degrees (clockwise on screen, y down).
pub fn rotate(v: PointF, deg: f32) -> PointF {
    let (s, c) = deg.to_radians().sin_cos();
    PointF::new(v.x * c - v.y * s, v.x * s + v.y * c)
}

/// Point just outside a tile (centre `c`, drawn side `side`, tilted by `rotation_deg`) on the
/// side its untilted frame calls `out` (unit vector): where the tile's caption attaches.
pub fn caption_anchor(c: PointF, side: f32, rotation_deg: f32, out: PointF) -> PointF {
    let reach = side / 2.0 * (out.x.abs() + out.y.abs()) + CAPTION_GAP;
    let o = rotate(out, rotation_deg);
    PointF::new(c.x + o.x * reach, c.y + o.y * reach)
}

/// Centre of a `w`×`h` caption pill tilted by `rotation_deg` whose near edge touches `anchor`
/// and which extends from there along `out` (unit vector in the pill's untilted frame).
pub fn caption_center(anchor: PointF, out: PointF, rotation_deg: f32, w: f32, h: f32) -> PointF {
    let reach = out.x.abs() * w / 2.0 + out.y.abs() * h / 2.0;
    let o = rotate(out, rotation_deg);
    PointF::new(anchor.x + o.x * reach, anchor.y + o.y * reach)
}

/// Axis-aligned bounds of a `w`×`h` rect centred on `c` and rotated by `rotation_deg`.
pub fn rotated_bounds(c: PointF, w: f32, h: f32, rotation_deg: f32) -> RectF {
    let (s, k) = rotation_deg.to_radians().sin_cos();
    RectF::centered(c, w * k.abs() + h * s.abs(), w * s.abs() + h * k.abs())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn caption_follows_the_tilt_of_its_tile() {
        let c = PointF::new(500.0, 500.0);
        let up = PointF::new(0.0, -1.0);
        // Upright tile, fan opening upwards: the caption sits centred straight above it.
        let a = caption_anchor(c, 100.0, 0.0, up);
        assert!((a.x - 500.0).abs() < 0.01 && (a.y - (450.0 - CAPTION_GAP)).abs() < 0.01);
        let m = caption_center(a, up, 0.0, 200.0, CAPTION_H);
        assert!((m.x - 500.0).abs() < 0.01);
        assert!((m.y - (a.y - CAPTION_H / 2.0)).abs() < 0.01);
        // Tilted clockwise: the caption swings to the right with the tile's own "up" and
        // keeps the same clearance from the tile centre.
        let a30 = caption_anchor(c, 100.0, 30.0, up);
        assert!(a30.x > 500.0 && a30.y < 500.0);
        assert!((a30.dist(c) - a.dist(c)).abs() < 0.01);
        let m30 = caption_center(a30, up, 30.0, 200.0, CAPTION_H);
        assert!((m30.dist(c) - m.dist(c)).abs() < 0.01);
        // Sideways fan: the pill extends by half its width instead of half its height.
        let right = PointF::new(1.0, 0.0);
        let ar = caption_anchor(c, 100.0, 0.0, right);
        let mr = caption_center(ar, right, 0.0, 200.0, CAPTION_H);
        assert!((mr.x - (550.0 + CAPTION_GAP + 100.0)).abs() < 0.01 && (mr.y - 500.0).abs() < 0.01);
    }

    #[test]
    fn rotated_bounds_cover_the_tilted_rect() {
        let c = PointF::new(0.0, 0.0);
        let b = rotated_bounds(c, 200.0, 40.0, 0.0);
        assert!((b.w - 200.0).abs() < 0.01 && (b.h - 40.0).abs() < 0.01);
        let b = rotated_bounds(c, 200.0, 40.0, 90.0);
        assert!((b.w - 40.0).abs() < 0.01 && (b.h - 200.0).abs() < 0.01);
        let b = rotated_bounds(c, 200.0, 40.0, -30.0);
        assert!(b.w < 200.0 + 40.0 && b.h > 40.0 && b.h < 200.0);
        assert!((b.center().x).abs() < 0.01);
    }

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
        let (s, c) = grid_header(panel, false);
        assert!(c.bottom() <= crate::layout::grid::HEADER);
        assert!(s.bottom() < c.y);
    }

    #[test]
    fn control_hit_targets_fit_and_do_not_overlap() {
        let block = RectF::new(740.0, 580.0, 440.0, 150.0);
        let p = controls_parts(block);
        let areas = [p.tabs_row, p.search, p.all_button, p.settings];
        for (i, r) in areas.iter().enumerate() {
            assert!(block.contains_rect(r));
            assert!(areas[..i].iter().all(|a| !a.intersects(r)));
        }
        assert!(p.search.contains_rect(&clear_button(p.search)));
    }

    #[test]
    fn long_tab_lists_page_with_the_selection() {
        let row = RectF::new(0.0, 0.0, 416.0, 36.0);
        for i in 0..17 {
            let layout = tab_layout(row, 17, i);
            let arrows = layout.arrows.unwrap();
            assert!(layout.tabs.iter().any(|(k, _)| *k == i));
            for (_, r) in layout.tabs {
                assert!(row.contains_rect(&r));
                assert!(arrows.iter().all(|a| !a.intersects(&r)));
            }
        }
    }
}
