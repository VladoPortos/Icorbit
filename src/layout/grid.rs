//! "All shortcuts" grid panel geometry.

use super::{PointF, RectF};

pub const CELL: f32 = 76.0;
pub const CELL_GAP: f32 = 14.0;
pub const PAD: f32 = 20.0;
/// Search field + one row of group chips above the grid.
pub const HEADER: f32 = 112.0;
/// Each extra (wrapped) chip row adds this much header height: chip height + row gap.
pub const CHIP_ROW: f32 = 38.0;
const MAX_COLUMNS: usize = 6;
const MAX_PANEL_H: f32 = 600.0;
const EDGE_MARGIN: f32 = 8.0;

#[derive(Debug, Clone, PartialEq)]
pub struct GridLayout {
    /// Cell rects (row-major, already offset by `scroll`); may lie outside `viewport`.
    pub cells: Vec<RectF>,
    pub panel: RectF,
    /// Area of the panel where cells are visible (clip rect).
    pub viewport: RectF,
    pub columns: usize,
    pub scroll: f32,
    pub max_scroll: f32,
}

impl GridLayout {
    /// `anchor` is the preferred panel centre; the panel is clamped into `work_area`.
    pub fn compute(anchor: PointF, work_area: RectF, count: usize, scroll: f32) -> GridLayout {
        Self::compute_fixed(anchor, work_area, count, count, scroll)
    }

    /// Like `compute`, but the panel is sized for `panel_count` items so filtering the list
    /// (`count` cells) does not resize or move the panel.
    pub fn compute_fixed(
        anchor: PointF,
        work_area: RectF,
        panel_count: usize,
        count: usize,
        scroll: f32,
    ) -> GridLayout {
        Self::compute_with(
            anchor,
            work_area,
            panel_count,
            count,
            scroll,
            f32::INFINITY,
            1,
        )
    }

    /// Header height for `chip_rows` rows of group chips (at least one).
    pub fn header_h(chip_rows: usize) -> f32 {
        HEADER + chip_rows.saturating_sub(1) as f32 * CHIP_ROW
    }

    fn columns_for(work_area: RectF) -> usize {
        let safe = work_area.inflate(-EDGE_MARGIN);
        let pitch = CELL + CELL_GAP;
        let fit_cols = ((safe.w - 2.0 * PAD + CELL_GAP) / pitch).floor().max(1.0) as usize;
        fit_cols.min(MAX_COLUMNS)
    }

    /// Panel width in `work_area` (independent of item count, anchor and header).
    pub fn panel_width(work_area: RectF) -> f32 {
        Self::columns_for(work_area) as f32 * (CELL + CELL_GAP) - CELL_GAP + 2.0 * PAD
    }

    /// Like `compute_fixed`, with the panel no taller than `max_h` (it scrolls instead) and a
    /// header tall enough for `chip_rows` rows of group chips.
    pub fn compute_with(
        anchor: PointF,
        work_area: RectF,
        panel_count: usize,
        count: usize,
        scroll: f32,
        max_h: f32,
        chip_rows: usize,
    ) -> GridLayout {
        let safe = work_area.inflate(-EDGE_MARGIN);
        let pitch = CELL + CELL_GAP;
        let header = Self::header_h(chip_rows);
        let columns = Self::columns_for(work_area);
        let rows_for = |n: usize| n.div_ceil(columns).max(1);
        let panel_content_h = rows_for(panel_count) as f32 * pitch - CELL_GAP;
        let content_h = rows_for(count) as f32 * pitch - CELL_GAP;
        let max_view_h = (safe.h.min(MAX_PANEL_H).min(max_h) - header - PAD).max(pitch - CELL_GAP);
        let view_h = panel_content_h.max(pitch - CELL_GAP).min(max_view_h);
        let w = Self::panel_width(work_area);
        let h = header + view_h + PAD;
        let panel = RectF::centered(anchor, w, h).clamp_into(&safe);
        let viewport = RectF::new(panel.x + PAD, panel.y + header, w - 2.0 * PAD, view_h);
        let max_scroll = (content_h - view_h).max(0.0);
        let scroll = scroll.clamp(0.0, max_scroll);
        let cells = (0..count)
            .map(|i| {
                let (r, c) = (i / columns, i % columns);
                RectF::new(
                    viewport.x + c as f32 * pitch,
                    viewport.y + r as f32 * pitch - scroll,
                    CELL,
                    CELL,
                )
            })
            .collect();
        GridLayout {
            cells,
            panel,
            viewport,
            columns,
            scroll,
            max_scroll,
        }
    }

    /// Where to put the panel so it sits next to the node (never over it) and fully on screen.
    /// Returns `(anchor, max_h)` for `compute_with`. Sides are tried starting with the one
    /// nearest `pref_deg` (the fan direction); if the full panel fits nowhere, the side with
    /// the most room is used and the panel gets shorter and scrolls.
    pub fn place_beside(
        node: PointF,
        clear: f32,
        pref_deg: f32,
        work_area: RectF,
        panel_count: usize,
        chip_rows: usize,
    ) -> (PointF, f32) {
        let safe = work_area.inflate(-EDGE_MARGIN);
        let full = Self::compute_with(
            node,
            work_area,
            panel_count,
            0,
            0.0,
            f32::INFINITY,
            chip_rows,
        )
        .panel;
        let (w, h) = (full.w, full.h);
        // (unit direction, room on that side)
        let sides = [
            ((0.0, -1.0), node.y - clear - safe.y),
            ((1.0, 0.0), safe.right() - node.x - clear),
            ((0.0, 1.0), safe.bottom() - node.y - clear),
            ((-1.0, 0.0), node.x - clear - safe.x),
        ];
        let pref = (pref_deg.to_radians().cos(), pref_deg.to_radians().sin());
        let mut order: Vec<usize> = (0..4).collect();
        order.sort_by(|&a, &b| {
            let dot = |i: usize| sides[i].0.0 * pref.0 + sides[i].0.1 * pref.1;
            dot(b).total_cmp(&dot(a))
        });
        let anchor_for = |i: usize, h: f32| -> PointF {
            let ((dx, dy), _) = sides[i];
            let off_x = clear + w / 2.0;
            let off_y = clear + h / 2.0;
            let p = PointF::new(node.x + dx * off_x, node.y + dy * off_y);
            // Slide along the side so the panel stays on screen.
            RectF::centered(p, w, h).clamp_into(&safe).center()
        };
        let need = |i: usize| if sides[i].0.0 == 0.0 { h } else { w };
        if let Some(&i) = order.iter().find(|&&i| sides[i].1 >= need(i)) {
            return (anchor_for(i, h), f32::INFINITY);
        }
        // Nothing fits whole: above/below with a shorter, scrolling panel (widths can't shrink).
        let i = [0usize, 2]
            .into_iter()
            .max_by(|&a, &b| sides[a].1.total_cmp(&sides[b].1))
            .unwrap_or(0);
        let max_h = sides[i].1.max(Self::header_h(chip_rows) + CELL + PAD);
        let h = h.min(max_h);
        (anchor_for(i, h), max_h)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grid_panel_clamped_and_6_columns() {
        let wa = RectF::new(0.0, 0.0, 1920.0, 1040.0);
        let g = GridLayout::compute(PointF::new(960.0, 1000.0), wa, 68, 0.0);
        assert_eq!(g.columns, 6);
        assert!(wa.contains_rect(&g.panel));
        assert_eq!(g.cells.len(), 68);
        // row-major
        assert_eq!(g.cells[1].y, g.cells[0].y);
        assert!(g.cells[6].y > g.cells[0].y);
        assert!(g.cells.iter().take(6).all(|c| g.viewport.contains_rect(c)));
        assert!(g.max_scroll > 0.0);

        let narrow = RectF::new(0.0, 0.0, 420.0, 600.0);
        let g = GridLayout::compute(PointF::new(210.0, 300.0), narrow, 20, 0.0);
        assert!(g.columns < 6 && g.columns >= 1);
        assert!(narrow.contains_rect(&g.panel));
    }

    fn placed(node: PointF, pref: f32, wa: RectF, n: usize) -> GridLayout {
        let (anchor, max_h) = GridLayout::place_beside(node, 40.0, pref, wa, n, 1);
        GridLayout::compute_with(anchor, wa, n, n, 0.0, max_h, 1)
    }

    /// The panel opens next to the node, never on top of it, and stays on screen.
    #[test]
    fn panel_sits_beside_the_node_and_inside_the_screen() {
        let wa = RectF::new(0.0, 0.0, 2560.0, 1385.0);
        for (x, y) in [
            (1280.0, 1300.0),
            (60.0, 700.0),
            (2500.0, 700.0),
            (1280.0, 60.0),
            (60.0, 60.0),
            (2500.0, 1330.0),
            (600.0, 820.0),
        ] {
            let node = PointF::new(x, y);
            let g = placed(node, -90.0, wa, 40);
            assert!(
                wa.contains_rect(&g.panel),
                "node ({x},{y}) panel {:?}",
                g.panel
            );
            let node_rect = RectF::centered(node, 52.0, 52.0);
            assert!(!g.panel.intersects(&node_rect), "node ({x},{y}) covered");
        }
        // Room above: it goes above, centred on the node.
        let g = placed(PointF::new(1280.0, 1300.0), -90.0, wa, 40);
        assert!(g.panel.bottom() <= 1300.0 - 40.0 + 0.01);
        assert!((g.panel.center().x - 1280.0).abs() < 0.01);
    }

    #[test]
    fn panel_shrinks_and_scrolls_when_no_side_has_room() {
        let wa = RectF::new(0.0, 0.0, 600.0, 700.0);
        let node = PointF::new(300.0, 350.0);
        let g = placed(node, -90.0, wa, 60);
        assert!(wa.contains_rect(&g.panel));
        assert!(!g.panel.intersects(&RectF::centered(node, 52.0, 52.0)));
        assert!(g.max_scroll > 0.0);
    }

    #[test]
    fn extra_chip_rows_push_the_grid_down_and_keep_the_width() {
        let wa = RectF::new(0.0, 0.0, 1920.0, 1040.0);
        let at = PointF::new(960.0, 500.0);
        let one = GridLayout::compute_with(at, wa, 20, 20, 0.0, f32::INFINITY, 1);
        let three = GridLayout::compute_with(at, wa, 20, 20, 0.0, f32::INFINITY, 3);
        assert_eq!(one.viewport.y - one.panel.y, HEADER);
        assert_eq!(three.viewport.y - three.panel.y, HEADER + 2.0 * CHIP_ROW);
        assert_eq!(three.panel.w, one.panel.w);
        assert_eq!(one.panel.w, GridLayout::panel_width(wa));
        assert_eq!(GridLayout::header_h(0), HEADER);
    }
    #[test]
    fn grid_scroll_is_clamped() {
        let wa = RectF::new(0.0, 0.0, 1920.0, 1040.0);
        let top = GridLayout::compute(PointF::new(960.0, 500.0), wa, 68, 0.0);
        let way = GridLayout::compute(PointF::new(960.0, 500.0), wa, 68, 1e6);
        assert_eq!(way.scroll, way.max_scroll);
        assert!(way.cells[0].y < top.cells[0].y);
        let few = GridLayout::compute(PointF::new(960.0, 500.0), wa, 3, 50.0);
        assert_eq!(few.max_scroll, 0.0);
        assert_eq!(few.scroll, 0.0);
    }
}
