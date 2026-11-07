//! Remembered node position: monitor + position relative to its work area (pixels).

use serde::{Deserialize, Serialize};

use super::fan::NODE_SIZE;
use super::{PointF, RectF};

const EDGE_MARGIN_DIP: f32 = 6.0;
const DEFAULT_REL: (f32, f32) = (0.5, 1.0);
const DEFAULT_BOTTOM_GAP_DIP: f32 = 48.0;

#[derive(Debug, Clone, PartialEq)]
pub struct MonitorInfo {
    /// Device name, e.g. `\\.\DISPLAY1`.
    pub id: String,
    /// Work area in physical pixels (virtual-screen coordinates).
    pub work: RectF,
    pub dpi: u32,
    pub primary: bool,
}

impl MonitorInfo {
    pub fn scale(&self) -> f32 {
        self.dpi as f32 / 96.0
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NodePlacement {
    pub monitor_id: String,
    /// 0..1 within the work area.
    pub rel: (f32, f32),
}

impl NodePlacement {
    pub fn from_point(mon: &MonitorInfo, center_px: PointF) -> Self {
        let w = &mon.work;
        let rel = (
            (center_px.x - w.x) / w.w.max(1.0),
            (center_px.y - w.y) / w.h.max(1.0),
        );
        Self {
            monitor_id: mon.id.clone(),
            rel: (rel.0.clamp(0.0, 1.0), rel.1.clamp(0.0, 1.0)),
        }
    }
}

/// Monitor index and node centre (pixels). A missing monitor falls back to the primary one;
/// the node is always kept fully inside the work area.
pub fn resolve(p: Option<&NodePlacement>, mons: &[MonitorInfo]) -> (usize, PointF) {
    let primary = mons.iter().position(|m| m.primary).unwrap_or(0);
    let (idx, rel, default) = match p.and_then(|p| {
        mons.iter()
            .position(|m| m.id == p.monitor_id)
            .map(|i| (i, p.rel))
    }) {
        Some((i, rel)) => (i, rel, false),
        None => (primary, p.map_or(DEFAULT_REL, |p| p.rel), p.is_none()),
    };
    let Some(m) = mons.get(idx) else {
        return (0, PointF::new(NODE_SIZE, NODE_SIZE));
    };
    let s = m.scale();
    let w = &m.work;
    let margin = (NODE_SIZE / 2.0 + EDGE_MARGIN_DIP) * s;
    let mut c = PointF::new(w.x + rel.0 * w.w, w.y + rel.1 * w.h);
    if default {
        c.y = w.bottom() - (DEFAULT_BOTTOM_GAP_DIP + NODE_SIZE / 2.0) * s;
    }
    c.x =
        c.x.clamp(w.x + margin, (w.right() - margin).max(w.x + margin));
    c.y =
        c.y.clamp(w.y + margin, (w.bottom() - margin).max(w.y + margin));
    (idx, c)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mon(id: &str, x: f32, w: f32, h: f32, dpi: u32, primary: bool) -> MonitorInfo {
        MonitorInfo {
            id: id.into(),
            work: RectF::new(x, 0.0, w, h),
            dpi,
            primary,
        }
    }

    #[test]
    fn placement_roundtrips_on_same_monitor() {
        let mons = vec![
            mon("A", 0.0, 1920.0, 1040.0, 96, true),
            mon("B", 1920.0, 2560.0, 1400.0, 144, false),
        ];
        let p = NodePlacement::from_point(&mons[1], PointF::new(2500.0, 700.0));
        let (idx, c) = resolve(Some(&p), &mons);
        assert_eq!(idx, 1);
        assert!(c.dist(PointF::new(2500.0, 700.0)) < 0.5);
    }

    #[test]
    fn placement_falls_back_to_primary_when_monitor_missing() {
        let p = NodePlacement {
            monitor_id: "GONE".into(),
            rel: (0.25, 0.5),
        };
        let mons = vec![
            mon("B", -1280.0, 1280.0, 1000.0, 96, false),
            mon("A", 0.0, 1920.0, 1040.0, 96, true),
        ];
        let (idx, c) = resolve(Some(&p), &mons);
        assert_eq!(idx, 1);
        assert!((c.x - 480.0).abs() < 0.5 && (c.y - 520.0).abs() < 0.5);
    }

    #[test]
    fn placement_clamps_node_fully_inside_after_dpi_change() {
        let mons = vec![mon("A", 0.0, 1920.0, 1040.0, 144, true)];
        let p = NodePlacement {
            monitor_id: "A".into(),
            rel: (1.0, 1.0),
        };
        let (_, c) = resolve(Some(&p), &mons);
        let half = NODE_SIZE * 1.5 / 2.0;
        assert!(c.x + half <= 1920.0 && c.y + half <= 1040.0);
        let p = NodePlacement {
            monitor_id: "A".into(),
            rel: (-3.0, 0.0),
        };
        let (_, c) = resolve(Some(&p), &mons);
        assert!(c.x - half >= 0.0 && c.y - half >= 0.0);
    }

    #[test]
    fn default_is_bottom_centre_of_primary() {
        let mons = vec![
            mon("B", -1280.0, 1280.0, 1000.0, 96, false),
            mon("A", 0.0, 1920.0, 1040.0, 96, true),
        ];
        let (idx, c) = resolve(None, &mons);
        assert_eq!(idx, 1);
        assert!((c.x - 960.0).abs() < 0.5 && c.y > 900.0 && c.y < 1040.0 - NODE_SIZE / 2.0);
    }

    #[test]
    fn no_monitors_does_not_panic() {
        let (idx, _) = resolve(None, &[]);
        assert_eq!(idx, 0);
    }
}
