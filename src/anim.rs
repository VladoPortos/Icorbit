//! Interruptible tweens. Every retarget starts from the current value, so reversing an action
//! midway never jumps. Times are milliseconds (f64).

use crate::layout::PointF;

pub const OPEN_MS: f64 = 280.0;
pub const OPEN_TILE_MS: f64 = 200.0;
pub const CLOSE_MS: f64 = 200.0;
pub const CLOSE_TILE_MS: f64 = 170.0;
pub const HOVER_MS: f64 = 120.0;
pub const PAGE_MS: f64 = 220.0;
pub const REDUCED_FADE_MS: f64 = 120.0;
/// Scale of a tile folded into the node.
pub const FOLDED_SCALE: f32 = 0.35;

pub type Ease = fn(f32) -> f32;

pub fn linear(t: f32) -> f32 {
    t
}
pub fn ease_out_cubic(t: f32) -> f32 {
    1.0 - (1.0 - t).powi(3)
}
pub fn ease_in_cubic(t: f32) -> f32 {
    t * t * t
}
/// Ease-out with a barely perceptible settle (≤ 3 % overshoot).
pub fn ease_out_back_soft(t: f32) -> f32 {
    const S: f32 = 0.6;
    let u = t - 1.0;
    1.0 + (S + 1.0) * u * u * u + S * u * u
}

/// Springy arrival for tiles unfolding from the node: about 4.5 % past the target, then back.
pub fn ease_out_spring(t: f32) -> f32 {
    back(t, 1.1)
}
/// The classic "back" ease-out (about 10 % overshoot), for small hover growth.
pub fn ease_out_back(t: f32) -> f32 {
    back(t, 1.70158)
}
fn back(t: f32, s: f32) -> f32 {
    // Exact at the ends, so a waiting tile sits precisely on its start position.
    if t <= 0.0 {
        return 0.0;
    }
    if t >= 1.0 {
        return 1.0;
    }
    let u = t - 1.0;
    1.0 + (s + 1.0) * u * u * u + s * u * u
}

#[derive(Debug, Clone, Copy)]
pub struct Anim {
    from: f32,
    to: f32,
    start: f64,
    dur: f64,
    ease: Ease,
}

impl Anim {
    pub fn new(v: f32) -> Self {
        Self {
            from: v,
            to: v,
            start: 0.0,
            dur: 0.0,
            ease: linear,
        }
    }

    pub fn value(&self, now: f64) -> f32 {
        if self.dur <= 0.0 || now >= self.start + self.dur {
            return self.to;
        }
        let t = ((now - self.start) / self.dur).clamp(0.0, 1.0) as f32;
        self.from + (self.to - self.from) * (self.ease)(t)
    }

    pub fn target(&self) -> f32 {
        self.to
    }

    pub fn done(&self, now: f64) -> bool {
        now >= self.start + self.dur
    }

    /// Animates from the current value to `to`, starting after `delay`.
    pub fn animate(&mut self, to: f32, now: f64, delay: f64, dur: f64, ease: Ease) {
        self.from = self.value(now);
        self.to = to;
        self.start = now + delay;
        self.dur = dur;
        self.ease = ease;
    }

    pub fn set(&mut self, v: f32) {
        *self = Anim::new(v);
    }
}

/// Delay for tile `i` of `n` so the last tile finishes exactly at `total`.
pub fn stagger(i: usize, n: usize, total: f64, per_tile: f64) -> f64 {
    if n <= 1 {
        return 0.0;
    }
    (total - per_tile).max(0.0) * i as f64 / (n - 1) as f64
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Motion {
    Full,
    /// No movement or scaling, opacity fades only.
    Reduced,
}

#[derive(Debug, Clone, Copy)]
pub struct TileAnim {
    pub x: Anim,
    pub y: Anim,
    pub scale: Anim,
    pub opacity: Anim,
}

impl TileAnim {
    pub fn at(p: PointF, scale: f32, opacity: f32) -> Self {
        Self {
            x: Anim::new(p.x),
            y: Anim::new(p.y),
            scale: Anim::new(scale),
            opacity: Anim::new(opacity),
        }
    }

    pub fn pos(&self, now: f64) -> PointF {
        PointF::new(self.x.value(now), self.y.value(now))
    }

    pub fn done(&self, now: f64) -> bool {
        self.x.done(now) && self.y.done(now) && self.scale.done(now) && self.opacity.done(now)
    }

    fn move_to(&mut self, p: PointF, scale: f32, now: f64, delay: f64, dur: f64, ease: Ease) {
        self.x.animate(p.x, now, delay, dur, ease);
        self.y.animate(p.y, now, delay, dur, ease);
        self.scale.animate(scale, now, delay, dur, ease);
    }

    /// Unfold tile `i` (rank order) of `n` from wherever it is now into its slot.
    pub fn open_to(
        &mut self,
        dst: PointF,
        scale: f32,
        i: usize,
        n: usize,
        now: f64,
        motion: Motion,
    ) {
        match motion {
            Motion::Full => {
                let delay = stagger(i, n, OPEN_MS, OPEN_TILE_MS);
                self.move_to(dst, scale, now, delay, OPEN_TILE_MS, ease_out_spring);
                self.opacity
                    .animate(1.0, now, delay, OPEN_TILE_MS * 0.6, ease_out_cubic);
            }
            Motion::Reduced => {
                self.move_to(dst, scale, now, 0.0, 0.0, linear);
                self.opacity.animate(1.0, now, 0.0, REDUCED_FADE_MS, linear);
            }
        }
    }

    /// Fold tile `i` of `n` back into the node; outer tiles leave first.
    pub fn close_to(&mut self, node: PointF, i: usize, n: usize, now: f64, motion: Motion) {
        match motion {
            Motion::Full => {
                let delay = stagger(
                    n.saturating_sub(1).saturating_sub(i),
                    n,
                    CLOSE_MS,
                    CLOSE_TILE_MS,
                );
                self.move_to(node, FOLDED_SCALE, now, delay, CLOSE_TILE_MS, ease_in_cubic);
                self.opacity
                    .animate(0.0, now, delay, CLOSE_TILE_MS, ease_in_cubic);
            }
            Motion::Reduced => self.opacity.animate(0.0, now, 0.0, REDUCED_FADE_MS, linear),
        }
    }

    /// Slide to another slot (paging) or fade (when `opacity` changes).
    pub fn slide_to(&mut self, dst: PointF, scale: f32, opacity: f32, now: f64, motion: Motion) {
        let dur = if motion == Motion::Full { PAGE_MS } else { 0.0 };
        self.move_to(dst, scale, now, 0.0, dur, ease_out_cubic);
        let fade = if motion == Motion::Full {
            PAGE_MS
        } else {
            REDUCED_FADE_MS
        };
        self.opacity
            .animate(opacity, now, 0.0, fade, ease_out_cubic);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::PointF;

    #[test]
    fn easing_endpoints_and_soft_overshoot() {
        for f in [
            ease_out_cubic,
            ease_in_cubic,
            ease_out_back_soft,
            ease_out_spring,
            ease_out_back,
            linear,
        ] {
            assert!(f(0.0).abs() < 1e-6 && (f(1.0) - 1.0).abs() < 1e-6);
        }
        let peak = |f: Ease| (0..=1000).map(|i| f(i as f32 / 1000.0)).fold(0.0, f32::max);
        let spring = peak(ease_out_spring);
        assert!(spring > 1.03 && spring <= 1.06, "spring overshoot {spring}");
        let back = peak(ease_out_back);
        assert!(back > 1.08 && back <= 1.11, "back overshoot {back}");
        let peak = (0..=1000)
            .map(|i| ease_out_back_soft(i as f32 / 1000.0))
            .fold(0.0, f32::max);
        assert!(peak > 1.0 && peak <= 1.03, "overshoot {peak}");
    }

    #[test]
    fn retarget_midway_is_continuous() {
        let mut a = Anim::new(0.0);
        a.animate(1.0, 0.0, 0.0, 200.0, ease_out_cubic);
        let before = a.value(100.0);
        a.animate(0.0, 100.0, 0.0, 200.0, ease_in_cubic);
        assert!((a.value(100.0) - before).abs() < 1e-4);
        assert!(!a.done(150.0) && a.done(300.0));
        assert_eq!(a.value(300.0), 0.0);
    }

    #[test]
    fn delayed_anim_holds_start_value() {
        let mut a = Anim::new(5.0);
        a.animate(10.0, 0.0, 50.0, 100.0, linear);
        assert_eq!(a.value(30.0), 5.0);
        assert!((a.value(100.0) - 7.5).abs() < 1e-4);
    }

    #[test]
    fn stagger_fits_open_duration() {
        let n = 12;
        let max = (0..n)
            .map(|i| stagger(i, n, OPEN_MS, OPEN_TILE_MS))
            .fold(0.0, f64::max);
        assert!(max + OPEN_TILE_MS <= OPEN_MS + 1e-9);
        assert!(stagger(1, n, OPEN_MS, OPEN_TILE_MS) > 0.0);
        assert_eq!(stagger(0, 1, OPEN_MS, OPEN_TILE_MS), 0.0);
        assert!((250.0..=320.0).contains(&OPEN_MS) && (180.0..=240.0).contains(&CLOSE_MS));
    }

    #[test]
    fn reduced_motion_open_is_fade_only() {
        let node = PointF::new(0.0, 0.0);
        let dst = PointF::new(100.0, -400.0);
        let mut t = TileAnim::at(node, 0.35, 0.0);
        t.open_to(dst, 1.0, 0, 10, 0.0, Motion::Reduced);
        assert_eq!(t.pos(0.0), dst);
        assert_eq!(t.scale.value(0.0), 1.0);
        assert!(t.opacity.value(0.0) < 0.01);
        assert!(t.opacity.value(REDUCED_FADE_MS) > 0.99);
    }

    #[test]
    fn full_motion_open_starts_at_node_and_settles_within_open_ms() {
        let node = PointF::new(0.0, 0.0);
        let dst = PointF::new(100.0, -400.0);
        let mut t = TileAnim::at(node, 0.35, 0.0);
        t.open_to(dst, 1.0, 9, 10, 0.0, Motion::Full);
        assert_eq!(t.pos(0.0), node);
        assert!(!t.done(OPEN_MS - 10.0));
        assert!(t.done(OPEN_MS));
        assert_eq!(t.pos(OPEN_MS), dst);
    }

    #[test]
    fn close_midway_through_open_reverses_from_current() {
        let node = PointF::new(0.0, 0.0);
        let dst = PointF::new(100.0, -400.0);
        let mut t = TileAnim::at(node, 0.35, 0.0);
        t.open_to(dst, 1.0, 0, 1, 0.0, Motion::Full);
        let mid = t.pos(120.0);
        t.close_to(node, 0, 1, 120.0, Motion::Full);
        let after = t.pos(120.0);
        assert!(mid.dist(after) < 1e-3);
        assert!(t.done(120.0 + CLOSE_MS));
        assert_eq!(t.pos(120.0 + CLOSE_MS), node);
        assert!(t.opacity.value(120.0 + CLOSE_MS) < 1e-3);
    }
}
