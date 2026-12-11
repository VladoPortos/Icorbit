//! Fan geometry: tiles on an arc whose centre sits behind the node, rank 0 on the axis.
//!
//! The solver searches (tile count, direction, controls side, tile scale, arc distance) for the
//! first arrangement where every tile — at hover scale — stays inside the work area and clear of
//! the node and the controls block.

use super::{PointF, RectF};

pub const NODE_SIZE: f32 = 52.0;
pub const HOVER_SCALE: f32 = 1.08;
pub const MAX_TILES: usize = 12;
/// Most-used tiles are drawn larger (rank 0..5); everything else uses the base size.
pub const EMPHASIS: [f32; 5] = [1.5, 1.3, 1.3, 1.1, 1.1];
/// Preferred distance from node centre to the arc (DIP), matching the reference proportions.
const PREFERRED_REACH: f32 = 400.0;
/// Arc radius as a multiple of the reach: the arc centre sits 0.65·reach behind the node.
const ARC_RATIO: f32 = 1.65;
const MAX_WIDTH: f32 = 950.0;
const MAX_HALF_SPAN: f32 = 75.0_f32.to_radians();
/// Tiles never tilt beyond this, so labels stay readable.
const MAX_TILT: f32 = 85.0_f32.to_radians();
/// Rotations of the whole arc tried when the symmetric arrangement hits a screen edge.
const ARC_OFFSETS_DEG: [f32; 13] = [
    0.0, 12.0, -12.0, 24.0, -24.0, 36.0, -36.0, 48.0, -48.0, 60.0, -60.0, 72.0, -72.0,
];
const TILE_GAP: f32 = 6.0;
const EDGE_MARGIN: f32 = 8.0;
const NODE_CLEAR: f32 = 18.0;
/// Preferred gap between the controls block and the central tile.
const CONTROLS_GAP: f32 = 84.0;

#[derive(Debug, Clone)]
pub struct FanInput {
    pub node_center: PointF,
    pub work_area: RectF,
    pub tile_count: usize,
    pub emphasis: [f32; 5],
    pub base_tile: f32,
    pub min_tile: f32,
    /// Tabs + search + "All shortcuts" block (w, h).
    pub controls_size: (f32, f32),
    /// Direction chosen by the user (degrees); used unless almost nothing fits that way.
    pub locked_deg: Option<f32>,
}

impl Default for FanInput {
    fn default() -> Self {
        Self {
            node_center: PointF::default(),
            work_area: RectF::new(0.0, 0.0, 1920.0, 1040.0),
            tile_count: 0,
            emphasis: EMPHASIS,
            base_tile: 76.0,
            min_tile: 56.0,
            controls_size: (440.0, 150.0),
            locked_deg: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TileSlot {
    pub center: PointF,
    pub size: f32,
    pub rotation_deg: f32,
    pub rank_index: usize,
}

impl TileSlot {
    /// Axis-aligned bounds of the rotated tile at hover scale.
    pub fn hover_bounds(&self) -> RectF {
        let r = self.rotation_deg.to_radians();
        let side = self.size * HOVER_SCALE * (r.cos().abs() + r.sin().abs());
        RectF::centered(self.center, side, side)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct FanLayout {
    /// Indexed by rank: `slots[i].rank_index == i`.
    pub slots: Vec<TileSlot>,
    /// How many tiles fit on one page.
    pub capacity: usize,
    pub direction_deg: f32,
    pub controls: RectF,
    pub tiles_bounds: RectF,
    /// Everything: node, controls and tiles at hover scale.
    pub bounds: RectF,
    /// The circle the tile centres lie on (radius 0 without tiles).
    pub arc_center: PointF,
    pub arc_radius: f32,
}

#[derive(Clone, Copy, PartialEq)]
enum Side {
    Between,
    Opposite,
}

fn unit(deg: f32) -> PointF {
    let r = deg.to_radians();
    PointF::new(r.cos(), r.sin())
}

/// Room needed above/below the node for an upright fan at the preferred reach.
const VERTICAL_ROOM: f32 = PREFERRED_REACH + 76.0 * 1.5 * HOVER_SCALE / 2.0 + EDGE_MARGIN;
/// A direction later in the preference order must place this share of the tiles the best
/// direction could, or the earlier (preferred) direction wins.
const ACCEPT_SHARE: f32 = 0.75;
/// Arc rotations up to this still read as the chosen direction.
const GENTLE_OFFSET: f32 = 24.0;

/// Directions to try, best first. Upright fans (up, else down) read best, then sideways
/// towards the side with more room, then diagonals.
fn auto_directions(node: PointF, wa: &RectF) -> Vec<f32> {
    let up = node.y - wa.y;
    let down = wa.bottom() - node.y;
    let toward_right = wa.right() - node.x >= node.x - wa.x;
    let v = if up >= VERTICAL_ROOM || up >= down {
        -90.0
    } else {
        90.0
    };
    let (h_near, h_far) = if toward_right {
        (0.0, 180.0)
    } else {
        (180.0, 0.0)
    };
    // Diagonal halfway between a vertical and a horizontal direction.
    let diag = |v: f32, h: f32| {
        v.to_radians()
            .sin()
            .atan2(h.to_radians().cos())
            .to_degrees()
    };
    // Straight directions read better than diagonals (whose labels tilt steeply), so a node
    // hugging a side edge opens sideways rather than diagonally.
    vec![
        v,
        -v,
        h_near,
        diag(v, h_near),
        diag(-v, h_near),
        h_far,
        diag(v, h_far),
        diag(-v, h_far),
    ]
}

/// Rank indices in visual order along the arc: rank 0 in the middle, alternating outwards.
fn visual_order(n: usize) -> Vec<usize> {
    let left = (1..n).step_by(2).rev();
    let right = (2..n).step_by(2);
    left.chain((n > 0).then_some(0)).chain(right).collect()
}

struct Attempt<'a> {
    inp: &'a FanInput,
    n: usize,
    dir_deg: f32,
    side: Side,
    scale: f32,
    reach: f32,
    offset_deg: f32,
}

impl Attempt<'_> {
    fn sizes(&self) -> Vec<f32> {
        (0..self.n)
            .map(|i| {
                let e = self.inp.emphasis.get(i).copied().unwrap_or(1.0);
                (self.inp.base_tile * self.scale * e).max(self.inp.min_tile)
            })
            .collect()
    }

    fn controls_rect(&self, s0: f32) -> RectF {
        let (w, h) = self.inp.controls_size;
        let d = unit(self.dir_deg);
        let extent = d.x.abs() * w + d.y.abs() * h;
        let min_far = NODE_SIZE / 2.0 + NODE_CLEAR + extent;
        let along = match self.side {
            Side::Between => (self.reach - s0 / 2.0 - CONTROLS_GAP).max(min_far) - extent / 2.0,
            Side::Opposite => -(NODE_SIZE / 2.0 + NODE_CLEAR + extent / 2.0),
        };
        let c = self.inp.node_center;
        RectF::centered(PointF::new(c.x + d.x * along, c.y + d.y * along), w, h)
            .clamp_into(&self.inp.work_area.inflate(-EDGE_MARGIN))
    }

    fn run(&self) -> Option<FanLayout> {
        let inp = self.inp;
        let sizes = self.sizes();
        let s0 = sizes.first().copied().unwrap_or(inp.base_tile);
        let d = unit(self.dir_deg);
        let perp = PointF::new(-d.y, d.x);
        let radius = self.reach * ARC_RATIO;
        let c = inp.node_center;
        let arc_c = PointF::new(
            c.x - d.x * (radius - self.reach),
            c.y - d.y * (radius - self.reach),
        );

        // Angular positions along the arc, keeping the highest-ranked tile on the axis.
        let vis = visual_order(self.n);
        let mut theta = vec![0.0f32; self.n];
        let mut acc = 0.0;
        for j in 1..vis.len() {
            let (a, b) = (sizes[vis[j - 1]], sizes[vis[j]]);
            acc += ((a + b) / 2.0 * HOVER_SCALE + TILE_GAP) / radius;
            theta[vis[j]] = acc;
        }
        let zero = theta.first().copied().unwrap_or(0.0);
        theta.iter_mut().for_each(|t| *t -= zero);
        if theta.iter().any(|t| t.abs() > MAX_HALF_SPAN) {
            return None;
        }

        let safe = inp.work_area.inflate(-EDGE_MARGIN);
        let controls = self.controls_rect(s0);
        let node_rect = RectF::centered(c, NODE_SIZE, NODE_SIZE).inflate(NODE_CLEAR / 2.0);
        if controls.intersects(&node_rect) || !safe.contains_rect(&controls) {
            return None;
        }
        let base_angle = d.y.atan2(d.x);
        // Symmetric first; near edges the whole arc may swing towards free space.
        let place = |offset: f32| -> Option<(Vec<TileSlot>, Option<RectF>)> {
            let mut slots = Vec::with_capacity(self.n);
            let (mut pmin, mut pmax) = (f32::MAX, f32::MIN);
            let mut tiles_bounds: Option<RectF> = None;
            for (i, &t) in theta.iter().enumerate() {
                let t = t + offset;
                if t.abs() > MAX_TILT {
                    return None;
                }
                let a = base_angle + t;
                let slot = TileSlot {
                    center: PointF::new(arc_c.x + radius * a.cos(), arc_c.y + radius * a.sin()),
                    size: sizes[i],
                    rotation_deg: t.to_degrees(),
                    rank_index: i,
                };
                let hb = slot.hover_bounds();
                if !safe.contains_rect(&hb) || hb.intersects(&controls) || hb.intersects(&node_rect)
                {
                    return None;
                }
                let p = (slot.center.x - c.x) * perp.x + (slot.center.y - c.y) * perp.y;
                let half = hb.w / 2.0;
                pmin = pmin.min(p - half);
                pmax = pmax.max(p + half);
                let tb = RectF::centered(slot.center, slot.size, slot.size);
                tiles_bounds = Some(tiles_bounds.map_or(tb, |b| b.union(&tb)));
                slots.push(slot);
            }
            (self.n == 0 || pmax - pmin <= MAX_WIDTH).then_some((slots, tiles_bounds))
        };
        let (slots, tiles_bounds) = place(self.offset_deg.to_radians())?;
        let tiles_bounds = tiles_bounds.unwrap_or(RectF::centered(c, 0.0, 0.0));
        let mut bounds = controls.union(&RectF::centered(c, NODE_SIZE, NODE_SIZE));
        for s in &slots {
            bounds = bounds.union(&s.hover_bounds());
        }
        Some(FanLayout {
            capacity: self.n,
            slots,
            direction_deg: self.dir_deg,
            controls,
            tiles_bounds,
            bounds,
            arc_center: arc_c,
            arc_radius: if self.n == 0 { 0.0 } else { radius },
        })
    }
}

/// Search parameters shared by every direction.
struct Search<'a> {
    inp: &'a FanInput,
    scales: Vec<f32>,
    reach_order: Vec<f32>,
}

impl Search<'_> {
    /// The arrangement with the most tiles (at least `floor`) that fits in direction `dir_deg`,
    /// rotating the arc by at most `max_offset` degrees.
    fn best_for(&self, dir_deg: f32, floor: usize, max_offset: f32) -> Option<FanLayout> {
        let max_n = self.inp.tile_count.min(MAX_TILES);
        for n in (floor.max(1)..=max_n).rev() {
            for side in [Side::Between, Side::Opposite] {
                for &offset_deg in ARC_OFFSETS_DEG.iter().filter(|o| o.abs() <= max_offset) {
                    for &reach in &self.reach_order {
                        for &scale in &self.scales {
                            let at = Attempt {
                                inp: self.inp,
                                n,
                                dir_deg,
                                side,
                                scale,
                                reach,
                                offset_deg,
                            };
                            if let Some(l) = at.run() {
                                return Some(l);
                            }
                        }
                    }
                }
            }
        }
        None
    }
}

impl FanLayout {
    pub fn compute(inp: &FanInput) -> FanLayout {
        let mut dirs = auto_directions(inp.node_center, &inp.work_area);
        let pref = dirs[0];
        let min_scale = inp.min_tile / inp.base_tile;
        let scales: Vec<f32> = (0..)
            .map(|i| 1.0 - 0.04 * i as f32)
            .take_while(|s| *s > min_scale - 0.04)
            .map(|s| s.max(min_scale))
            .collect();
        let reaches: Vec<f32> = (0..20)
            .map(|i| PREFERRED_REACH + 240.0 - 30.0 * i as f32)
            .collect();
        let reach_order: Vec<f32> = {
            // Preferred reach first, then progressively closer, then further (sideways fans).
            let mut r: Vec<f32> = reaches
                .iter()
                .copied()
                .filter(|r| *r <= PREFERRED_REACH && *r > 60.0)
                .collect();
            r.extend(
                reaches
                    .iter()
                    .copied()
                    .filter(|r| *r > PREFERRED_REACH)
                    .rev(),
            );
            r
        };
        let search = Search {
            inp,
            scales,
            reach_order,
        };
        let max_n = inp.tile_count.min(MAX_TILES);
        if max_n > 0 {
            // A locked direction is honoured while it still shows a useful number of tiles.
            if let Some(locked) = inp.locked_deg {
                for max_offset in [GENTLE_OFFSET, f32::MAX] {
                    if let Some(l) = search.best_for(locked, 1, max_offset)
                        && l.capacity >= max_n.min(3)
                    {
                        return l;
                    }
                }
            }
            // Nearly symmetric arcs in every direction first; a strongly swung arc (which looks
            // diagonal, with steeply tilted labels) only when nothing else shows enough tiles.
            let accept = ((max_n as f32 * ACCEPT_SHARE).ceil() as usize).max(1);
            let mut best: Option<FanLayout> = None;
            for max_offset in [GENTLE_OFFSET, f32::MAX] {
                for &dir_deg in &dirs {
                    let floor = best.as_ref().map_or(1, |b| b.capacity + 1);
                    if floor > max_n {
                        break;
                    }
                    if let Some(l) = search.best_for(dir_deg, floor, max_offset) {
                        if l.capacity >= accept {
                            return l;
                        }
                        best = Some(l);
                    }
                }
            }
            if let Some(b) = best {
                return b;
            }
        }
        if let Some(locked) = inp.locked_deg {
            dirs.insert(0, locked);
        }
        // No tiles (or nothing fits): controls only, so search and "All shortcuts" still work.
        for &dir_deg in &dirs {
            for side in [Side::Between, Side::Opposite] {
                let at = Attempt {
                    inp,
                    n: 0,
                    dir_deg,
                    side,
                    scale: 1.0,
                    reach: PREFERRED_REACH,
                    offset_deg: 0.0,
                };
                if let Some(l) = at.run() {
                    return l;
                }
            }
        }
        let at = Attempt {
            inp,
            n: 0,
            dir_deg: pref,
            side: Side::Opposite,
            scale: 1.0,
            reach: PREFERRED_REACH,
            offset_deg: 0.0,
        };
        let controls = at.controls_rect(inp.base_tile);
        FanLayout {
            slots: Vec::new(),
            capacity: 0,
            direction_deg: pref,
            controls,
            tiles_bounds: RectF::centered(inp.node_center, 0.0, 0.0),
            bounds: controls.union(&RectF::centered(inp.node_center, NODE_SIZE, NODE_SIZE)),
            arc_center: inp.node_center,
            arc_radius: 0.0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn input(node: PointF, wa: RectF, n: usize) -> FanInput {
        FanInput {
            node_center: node,
            work_area: wa,
            tile_count: n,
            ..FanInput::default()
        }
    }

    const FHD: RectF = RectF::new(0.0, 0.0, 1920.0, 1040.0);

    #[test]
    fn centered_node_fan_width_in_spec_range() {
        let l = FanLayout::compute(&input(PointF::new(960.0, 960.0), FHD, 11));
        assert_eq!(l.slots.len(), 11);
        let w = l.tiles_bounds.w;
        assert!((750.0..=950.0).contains(&w), "fan width {w}");
        assert!(
            (l.direction_deg + 90.0).abs() < 0.01,
            "direction {}",
            l.direction_deg
        );
        let s0 = &l.slots[0];
        assert!(l.slots.iter().all(|s| s.size <= s0.size));
        let axis_dist = |s: &TileSlot| (s.center.x - 960.0).abs();
        assert!(l.slots.iter().all(|s| axis_dist(s0) <= axis_dist(s)));
        assert!(s0.rotation_deg.abs() < 0.01);
    }

    #[test]
    fn rank_sizes_emphasis() {
        let inp = input(PointF::new(960.0, 960.0), FHD, 10);
        let l = FanLayout::compute(&inp);
        let base = l.slots[9].size;
        assert!(l.slots[0].size > l.slots[1].size && l.slots[1].size > base);
        assert!(l.slots[2].size > base);
        assert!(l.slots.iter().all(|s| s.size >= inp.min_tile));
        assert!(l.slots.iter().enumerate().all(|(i, s)| s.rank_index == i));
    }

    #[test]
    fn tiles_do_not_overlap_at_hover_scale() {
        let l = FanLayout::compute(&input(PointF::new(960.0, 960.0), FHD, 12));
        let mut vis: Vec<&TileSlot> = l.slots.iter().collect();
        vis.sort_by(|a, b| a.center.x.total_cmp(&b.center.x));
        for w in vis.windows(2) {
            let need = (w[0].size + w[1].size) / 2.0 * HOVER_SCALE + 4.0;
            assert!(
                w[0].center.dist(w[1].center) >= need,
                "{:?} vs {:?}",
                w[0],
                w[1]
            );
        }
    }

    #[test]
    fn tiles_tilt_tangentially_outward() {
        let l = FanLayout::compute(&input(PointF::new(960.0, 960.0), FHD, 10));
        for s in &l.slots {
            if s.center.x > 965.0 {
                assert!(s.rotation_deg > 0.0);
            } else if s.center.x < 955.0 {
                assert!(s.rotation_deg < 0.0);
            }
        }
    }

    #[test]
    fn left_edge_node_opens_straight_not_diagonal() {
        let l = FanLayout::compute(&input(PointF::new(40.0, 520.0), FHD, 10));
        let d = l.direction_deg.rem_euclid(90.0);
        assert!(d.abs() < 0.01, "direction {}", l.direction_deg);
        // Rank 0 sits at the arc's rotation: no strong swing that would read as diagonal.
        assert!(
            l.slots[0].rotation_deg.abs() <= GENTLE_OFFSET + 0.01,
            "arc swung {}°",
            l.slots[0].rotation_deg
        );
        assert!(l.slots.len() >= 8, "{} tiles", l.slots.len());
        assert!(l.slots.iter().all(|s| FHD.contains_rect(&s.hover_bounds())));
    }

    #[test]
    fn top_edge_node_opens_downward() {
        let l = FanLayout::compute(&input(PointF::new(960.0, 40.0), FHD, 10));
        assert!(
            (l.direction_deg - 90.0).abs() < 0.01,
            "direction {}",
            l.direction_deg
        );
        assert!(l.slots.iter().all(|s| s.center.y > 40.0));
        assert!(l.controls.y > 40.0);
    }

    #[test]
    fn controls_between_node_and_arc_and_clear_of_tiles() {
        let node = PointF::new(960.0, 960.0);
        let l = FanLayout::compute(&input(node, FHD, 10));
        assert!(l.controls.bottom() < node.y - NODE_SIZE / 2.0);
        for s in &l.slots {
            assert!(!s.hover_bounds().intersects(&l.controls), "{s:?}");
        }
        assert!(l.bounds.contains_rect(&l.controls) && l.bounds.contains_rect(&l.tiles_bounds));
    }

    #[test]
    fn corner_nodes_on_small_screens_keep_a_useful_fan() {
        // 1366x768 at 150% = 911x464 DIP work area (48 DIP taskbar)
        let wa = RectF::new(0.0, 0.0, 911.0, 464.0);
        for &(x, y) in &[
            (32.0, 32.0),
            (879.0, 32.0),
            (32.0, 432.0),
            (879.0, 432.0),
            (32.0, 232.0),
        ] {
            let l = FanLayout::compute(&input(PointF::new(x, y), wa, 12));
            assert!(
                l.capacity >= 5,
                "node ({x},{y}): only {} tiles fit",
                l.capacity
            );
            for s in &l.slots {
                assert!(wa.contains_rect(&s.hover_bounds()));
                assert!(s.rotation_deg.abs() <= 90.0, "labels stay readable");
            }
        }
    }

    #[test]
    fn zero_tiles_yields_controls_only() {
        let l = FanLayout::compute(&input(PointF::new(960.0, 960.0), FHD, 0));
        assert_eq!(l.capacity, 0);
        assert!(l.slots.is_empty());
        assert!(FHD.contains_rect(&l.controls));
        assert!(l.controls.bottom() < 960.0);
    }

    #[test]
    fn large_counts_are_capped_and_paged() {
        let l = FanLayout::compute(&input(PointF::new(960.0, 960.0), FHD, 40));
        assert!(l.capacity <= MAX_TILES && l.capacity >= 10);
        assert_eq!(l.slots.len(), l.capacity);
    }

    #[test]
    fn tiny_high_dpi_screen_still_fits() {
        // 1366x768 at 150% = 911x512 DIP
        let wa = RectF::new(0.0, 0.0, 911.0, 512.0);
        for &(x, y) in &[
            (455.0, 256.0),
            (30.0, 30.0),
            (880.0, 480.0),
            (455.0, 480.0),
            (30.0, 256.0),
        ] {
            let l = FanLayout::compute(&input(PointF::new(x, y), wa, 10));
            assert!(l.capacity >= 1, "node ({x},{y})");
            for s in &l.slots {
                assert!(
                    wa.contains_rect(&s.hover_bounds()),
                    "node ({x},{y}) slot {s:?}"
                );
            }
            assert!(wa.contains_rect(&l.controls), "controls {:?}", l.controls);
        }
    }

    /// Off-centre nodes with room above open upwards, not sideways (user report).
    #[test]
    fn off_centre_node_with_room_above_opens_up() {
        let wa = RectF::new(0.0, 0.0, 2560.0, 1385.0);
        for (x, y) in [(600.0, 820.0), (1900.0, 760.0), (400.0, 1200.0)] {
            let l = FanLayout::compute(&input(PointF::new(x, y), wa, 12));
            assert_eq!(l.capacity, 12, "node ({x},{y})");
            assert!(
                (l.direction_deg + 90.0).abs() < 0.01,
                "node ({x},{y}) opened towards {}",
                l.direction_deg
            );
        }
        // Near the top edge there is no room above, so it opens downwards.
        let l = FanLayout::compute(&input(PointF::new(1280.0, 120.0), wa, 12));
        assert!((l.direction_deg - 90.0).abs() < 0.01, "{}", l.direction_deg);
    }

    #[test]
    fn locked_direction_is_used_when_it_fits_and_ignored_when_it_cannot() {
        let wa = RectF::new(0.0, 0.0, 2560.0, 1385.0);
        let mut inp = input(PointF::new(700.0, 700.0), wa, 12);
        for deg in [-90.0, 0.0, 90.0, 180.0] {
            inp.locked_deg = Some(deg);
            let l = FanLayout::compute(&inp);
            assert!((l.direction_deg - deg).abs() < 0.01, "locked {deg}");
            assert!(l.capacity >= 3);
        }
        // Locked up while hugging the top edge: falls back to a direction that works.
        inp.node_center = PointF::new(700.0, 40.0);
        inp.locked_deg = Some(-90.0);
        let l = FanLayout::compute(&inp);
        assert!(l.capacity >= 3, "capacity {}", l.capacity);
        assert!(l.slots.iter().all(|s| wa.contains_rect(&s.hover_bounds())));
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(2000))]
        #[test]
        fn corner_node_keeps_all_tiles_inside_work_area(
            x in 26.0f32..1340.0, y in 26.0f32..742.0, n in 1usize..60
        ) {
            let wa = RectF::new(0.0, 0.0, 1366.0, 768.0);
            let inp = input(PointF::new(x, y), wa, n);
            let l = FanLayout::compute(&inp);
            prop_assert!(l.capacity >= 1);
            prop_assert_eq!(l.slots.len(), n.min(l.capacity));
            for s in &l.slots {
                prop_assert!(wa.contains_rect(&s.hover_bounds()), "slot {:?}", s);
                prop_assert!(s.size >= inp.min_tile - 0.01);
            }
            prop_assert!(wa.contains_rect(&l.controls));
        }
    }
}
