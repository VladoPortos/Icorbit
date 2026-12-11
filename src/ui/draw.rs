//! Drawing of the launcher: node, tiles, controls, page dots, faint shading.
//! All coordinates are layout DIPs; `Frame::origin` is the window's top-left in that space.

use windows::Win32::Graphics::Direct2D::Common::{
    D2D_RECT_F, D2D_SIZE_F, D2D1_FIGURE_BEGIN_HOLLOW, D2D1_FIGURE_END_OPEN,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_ARC_SEGMENT, D2D1_ARC_SIZE_LARGE, D2D1_ARC_SIZE_SMALL,
    D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT, D2D1_ELLIPSE,
    D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC, D2D1_INTERPOLATION_MODE_LINEAR, D2D1_ROUNDED_RECT,
    D2D1_SWEEP_DIRECTION_CLOCKWISE, ID2D1Brush, ID2D1LinearGradientBrush, ID2D1RadialGradientBrush,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FONT_WEIGHT, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD,
    DWRITE_MEASURING_MODE_NATURAL,
};
use windows_numerics::{Matrix3x2, Vector2};

use crate::layout::{PointF, RectF};
use crate::model::item::ItemId;
use crate::platform::gfx::{Align, Color, Gfx};
use crate::ui::parts;

pub const ACCENT: Color = Color::hex(0x75EAD3, 1.0);
pub const INK: Color = Color::hex(0x08231F, 1.0);
const TILE_TOP: Color = Color::hex(0x283244, 0.96);
const TILE_BOTTOM: Color = Color::hex(0x0B111D, 0.98);
const TILE_HOVER_TOP: Color = Color::hex(0x313D52, 0.96);
const TILE_HOVER_BOTTOM: Color = Color::hex(0x101727, 0.98);
/// Cool white used for light effects (rim light, orbit line, node pulse).
const LIGHT: Color = Color::hex(0x9DEDE5, 1.0);
const WHITE: Color = Color::hex(0xFFFFFF, 1.0);

// Keys of the cached gradient brushes (see `Gfx::linear_brush`).
const G_TILE: u32 = 1;
const G_TILE_HOVER: u32 = 2;
const G_RIM: u32 = 3;
const G_SURFACE: u32 = 4;
const G_NODE: u32 = 5;
/// Radial falloffs are keyed by colour above this bit.
const G_GLOW: u32 = 0x4000_0000;

/// Rim light of a raised surface: bright along the top edge, fading down the sides.
const RIM: [(f32, Color); 3] = [
    (0.0, Color::hex(0xFFFFFF, 0.28)),
    (0.45, Color::hex(0xFFFFFF, 0.08)),
    (1.0, Color::hex(0xFFFFFF, 0.05)),
];
pub const TEXT: Color = Color::hex(0xF5F8FF, 1.0);
pub const TEXT_DIM: Color = Color::hex(0xAAB9CD, 1.0);
const FIELD: Color = Color::hex(0x070E19, 0.78);
const FIELD_BORDER: Color = Color::hex(0xFFFFFF, 0.18);
const SHADOW: Color = Color::hex(0x000000, 1.0);
const AMBER: Color = Color::hex(0xF5A524, 1.0);
pub const TAB_FONT: f32 = 14.5;
pub const SEARCH_FONT: f32 = 15.5;

#[derive(Debug, Clone)]
pub struct TileVisual<'a> {
    pub id: ItemId,
    pub center: PointF,
    pub size: f32,
    pub rotation_deg: f32,
    pub scale: f32,
    pub opacity: f32,
    /// 0..1 hover/selection emphasis.
    pub hover: f32,
    /// Hover emphasis of the size; may briefly exceed 1 (spring).
    pub pop: f32,
    pub label: &'a str,
    /// False draws the icon alone, larger (small tiles; the caption carries the name).
    pub show_label: bool,
    pub missing: bool,
}

#[derive(Debug, Clone, Default)]
pub struct ControlsVisual<'a> {
    pub block: RectF,
    pub tabs: Vec<&'a str>,
    pub active_tab: usize,
    pub hover_tab: Option<usize>,
    pub page: usize,
    pub pages: usize,
    pub arrow_hover: Option<usize>,
    pub page_hover: Option<usize>,
    pub settings_hover: bool,
    pub clear_hover: bool,
    pub selection: Option<(usize, usize)>,
    pub focus_tab: Option<usize>,
    pub search_text: String,
    pub search_focused: bool,
    /// Caret position in chars, drawn when focused and visible.
    pub caret: Option<usize>,
    pub all_count: usize,
    pub all_hover: bool,
    pub all_focused: bool,
    /// Result count while a search is typed (tabs are hidden then).
    pub search_results: Option<usize>,
    pub alpha: f32,
}

#[derive(Debug, Clone, Default)]
pub struct Frame<'a> {
    pub origin: PointF,
    pub node: PointF,
    pub node_alpha: f32,
    pub node_scale: f32,
    pub node_hover: f32,
    pub node_drop: f32,
    /// 0..1, faint shading behind the open fan.
    pub shading: f32,
    pub direction_deg: f32,
    pub reach: f32,
    /// 0..1: how much of the glass look applies: surfaces are drawn more translucent over the
    /// blurred backdrop held by `Gfx` (see `Gfx::set_backdrop`). 0 without a backdrop.
    pub glass: f32,
    /// 0..1 phase of the resting node's pulse; `None` when it is still.
    pub node_breath: Option<f32>,
    /// The orbit the tiles sit on.
    pub arc: Option<ArcVisual>,
    pub tiles: Vec<TileVisual<'a>>,
    pub controls: Option<ControlsVisual<'a>>,
    pub grid: Option<GridVisual<'a>>,
    pub toast: Option<ToastVisual>,
    pub menu: Option<MenuVisual>,
    pub popover: Option<PopoverVisual>,
    /// Full name + details of the hovered or selected icon.
    pub caption: Option<CaptionVisual>,
    /// Work area (layout DIPs); captions are kept inside it.
    pub bounds: RectF,
}

/// Part of the circle through the tile centres (angles in degrees, y down).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct ArcVisual {
    pub center: PointF,
    pub radius: f32,
    pub from_deg: f32,
    pub to_deg: f32,
    /// 0..1 open progress: the line is traced outwards from the middle, then settles to a
    /// faint track.
    pub progress: f32,
}

#[derive(Debug, Clone, Default)]
pub struct CaptionVisual {
    pub name: String,
    pub detail: String,
    /// Where the pill touches the gap next to its icon: the middle of its near edge.
    pub anchor: PointF,
    /// Unit direction (in the pill's untilted frame) in which it extends from `anchor`.
    pub out: PointF,
    /// Tilt, matching the icon it describes.
    pub rotation_deg: f32,
    /// The icon it belongs to: a tick in that icon's colour joins the two.
    pub id: Option<ItemId>,
    pub alpha: f32,
}

#[derive(Debug, Clone, Default)]
pub struct MenuRow {
    pub rect: RectF,
    pub label: String,
    pub glyph: u16,
    pub checked: bool,
    pub hover: bool,
    pub danger: bool,
    pub submenu: bool,
}

#[derive(Debug, Clone, Default)]
pub struct MenuVisual {
    pub panel: RectF,
    pub title: Option<String>,
    pub rows: Vec<MenuRow>,
}

#[derive(Debug, Clone, Default)]
pub struct PopoverVisual {
    pub rect: RectF,
    pub title: String,
    pub text: String,
    pub caret: usize,
    pub selection: Option<(usize, usize)>,
    /// Save and Cancel buttons.
    pub buttons: (RectF, RectF),
}

#[derive(Debug, Clone, Default)]
pub struct ToastVisual {
    pub rect: RectF,
    pub text: String,
    pub icons: Vec<ItemId>,
    pub alpha: f32,
    /// Clickable action ("Undo") and its rect.
    pub action: Option<(String, RectF)>,
    pub action_hover: bool,
}

fn v2(x: f32, y: f32) -> Vector2 {
    Vector2 { X: x, Y: y }
}

fn rect(r: &RectF) -> D2D_RECT_F {
    D2D_RECT_F {
        left: r.x,
        top: r.y,
        right: r.right(),
        bottom: r.bottom(),
    }
}

fn rrect(r: &RectF, radius: f32) -> D2D1_ROUNDED_RECT {
    D2D1_ROUNDED_RECT {
        rect: rect(r),
        radiusX: radius,
        radiusY: radius,
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

/// Thin drawing helpers over the shared device context.
pub struct Painter<'g> {
    pub g: &'g Gfx,
    base: Matrix3x2,
    /// Current transform from local to layout coordinates (without `base`).
    local: std::cell::Cell<Matrix3x2>,
    /// See `Frame::glass`.
    glass: std::cell::Cell<f32>,
}

/// Inverse of an affine transform (identity if it cannot be inverted).
fn inverse(m: &Matrix3x2) -> Matrix3x2 {
    let det = m.M11 * m.M22 - m.M12 * m.M21;
    if det.abs() < 1e-9 {
        return Matrix3x2::identity();
    }
    let (a, b, c, d) = (m.M22 / det, -m.M12 / det, -m.M21 / det, m.M11 / det);
    Matrix3x2 {
        M11: a,
        M12: b,
        M21: c,
        M22: d,
        M31: -(m.M31 * a + m.M32 * c),
        M32: -(m.M31 * b + m.M32 * d),
    }
}

impl<'g> Painter<'g> {
    pub fn new(g: &'g Gfx, origin: PointF) -> Self {
        let base = Matrix3x2::translation(-origin.x, -origin.y);
        // SAFETY: setting a transform on our device context.
        unsafe { g.dc.SetTransform(&base) };
        Self {
            g,
            base,
            local: std::cell::Cell::new(Matrix3x2::identity()),
            glass: std::cell::Cell::new(0.0),
        }
    }

    /// The blurred backdrop inside the rounded rect `r` (given in the current local
    /// coordinates), under a glass surface of opacity `a`. The backdrop itself stays fixed on
    /// screen while the surface moves, turns or scales over it.
    fn backdrop(&self, r: &RectF, radius: f32, a: f32) {
        let amount = self.glass.get() * a;
        if amount <= 0.004 {
            return;
        }
        let Some(b) = self.g.backdrop() else {
            return;
        };
        let brush = &b.brush;
        // Brush space (bitmap pixels) → layout → the local space the shape is drawn in.
        let to_local = Matrix3x2::scale(b.dips_per_px, b.dips_per_px)
            * Matrix3x2::translation(b.origin.0, b.origin.1)
            * inverse(&self.local.get());
        // SAFETY: positioning and drawing with our own brush.
        unsafe {
            brush.SetTransform(&to_local);
            brush.SetOpacity(amount.min(1.0));
            self.g
                .dc
                .FillRoundedRectangle(&rrect(&r.inflate(-0.5), radius), brush);
        }
    }

    /// Opacity factor for a surface body that loses `amount` of its opacity as full glass.
    fn thin(&self, amount: f32) -> f32 {
        1.0 - amount * self.glass.get()
    }

    pub fn set_local(&self, m: Matrix3x2) {
        self.local.set(m);
        // SAFETY: as above.
        unsafe { self.g.dc.SetTransform(&(m * self.base)) };
    }

    pub fn reset(&self) {
        self.local.set(Matrix3x2::identity());
        // SAFETY: as above.
        unsafe { self.g.dc.SetTransform(&self.base) };
    }

    pub fn fill_rrect(&self, r: &RectF, radius: f32, c: Color) {
        // SAFETY: drawing with a valid brush.
        unsafe {
            self.g
                .dc
                .FillRoundedRectangle(&rrect(r, radius), self.g.brush(c))
        };
    }

    pub fn fill_rrect_with(&self, r: &RectF, radius: f32, brush: &ID2D1Brush) {
        // SAFETY: drawing with a valid brush.
        unsafe { self.g.dc.FillRoundedRectangle(&rrect(r, radius), brush) };
    }

    pub fn stroke_rrect(&self, r: &RectF, radius: f32, c: Color, width: f32) {
        // SAFETY: drawing with a valid brush.
        unsafe {
            self.g
                .dc
                .DrawRoundedRectangle(&rrect(r, radius), self.g.brush(c), width, None)
        };
    }

    pub fn fill_circle(&self, c: PointF, r: f32, col: Color) {
        let e = D2D1_ELLIPSE {
            point: v2(c.x, c.y),
            radiusX: r,
            radiusY: r,
        };
        // SAFETY: drawing with a valid brush.
        unsafe { self.g.dc.FillEllipse(&e, self.g.brush(col)) };
    }

    pub fn stroke_circle(&self, c: PointF, r: f32, col: Color, width: f32) {
        let e = D2D1_ELLIPSE {
            point: v2(c.x, c.y),
            radiusX: r,
            radiusY: r,
        };
        // SAFETY: drawing with a valid brush.
        unsafe { self.g.dc.DrawEllipse(&e, self.g.brush(col), width, None) };
    }

    pub fn line(&self, a: PointF, b: PointF, c: Color, width: f32) {
        // SAFETY: drawing with a valid brush.
        unsafe {
            self.g
                .dc
                .DrawLine(v2(a.x, a.y), v2(b.x, b.y), self.g.brush(c), width, None)
        };
    }

    pub fn text(
        &self,
        s: &str,
        r: &RectF,
        size: f32,
        weight: DWRITE_FONT_WEIGHT,
        c: Color,
        align: Align,
    ) {
        let Ok(f) = self.g.text_format(size, weight, align) else {
            return;
        };
        // SAFETY: text drawn from our own UTF-16 buffer.
        unsafe {
            self.g.dc.DrawText(
                &wide(s),
                &f,
                &rect(r),
                self.g.brush(c),
                D2D1_DRAW_TEXT_OPTIONS_CLIP | D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
                DWRITE_MEASURING_MODE_NATURAL,
            )
        };
    }

    /// Windows' built-in MDL2 symbols, centred within a square in DIPs.
    pub fn glyph(&self, symbol: u16, center: PointF, size: f32, color: Color) {
        let Ok(format) = self.g.symbol_format(size) else {
            return;
        };
        let area = RectF::centered(center, size + 8.0, size + 8.0);
        // SAFETY: single UTF-16 glyph, drawn with our DirectWrite format.
        unsafe {
            self.g.dc.DrawText(
                &[symbol],
                &format,
                &rect(&area),
                self.g.brush(color),
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }
    }

    pub fn bitmap(&self, id: ItemId, r: &RectF, opacity: f32) -> bool {
        let Some(b) = self.g.icon(id) else {
            return false;
        };
        // SAFETY: drawing a bitmap created on this device context.
        unsafe {
            self.g.dc.DrawBitmap(
                b,
                Some(&rect(r)),
                opacity,
                D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC,
                None,
                None,
            )
        };
        true
    }

    pub fn clip(&self, r: &RectF, f: impl FnOnce()) {
        // SAFETY: balanced push/pop of an axis-aligned clip.
        unsafe {
            self.g
                .dc
                .PushAxisAlignedClip(&rect(r), D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
            f();
            self.g.dc.PopAxisAlignedClip();
        }
    }

    pub fn stroke_rrect_with(&self, r: &RectF, radius: f32, brush: &ID2D1Brush, width: f32) {
        // SAFETY: drawing with a valid brush.
        unsafe {
            self.g
                .dc
                .DrawRoundedRectangle(&rrect(r, radius), brush, width, None)
        };
    }

    /// Soft drop shadow: a Gaussian-blurred bitmap, rendered once per shape and reused.
    pub fn shadow(&self, r: &RectF, radius: f32, strength: f32) {
        const SIGMA: f32 = 9.0;
        const DROP: f32 = 5.0;
        match self.g.shadow_bitmap(r.w, r.h, radius, SIGMA) {
            Some((bmp, pad)) => {
                let dst = RectF::new(
                    r.x - pad,
                    r.y - pad + DROP,
                    r.w + 2.0 * pad,
                    r.h + 2.0 * pad,
                );
                // SAFETY: drawing a bitmap created on this device.
                unsafe {
                    self.g.dc.DrawBitmap(
                        &bmp,
                        Some(&rect(&dst)),
                        (0.40 * strength).clamp(0.0, 1.0),
                        D2D1_INTERPOLATION_MODE_LINEAR,
                        None,
                        None,
                    )
                };
            }
            // No effects available: a few expanding translucent layers.
            None => {
                for (grow, a) in [(1.0, 0.16), (3.5, 0.09), (7.0, 0.045), (11.0, 0.02)] {
                    let s = RectF::new(
                        r.x - grow,
                        r.y - grow + DROP,
                        r.w + 2.0 * grow,
                        r.h + 2.0 * grow,
                    );
                    self.fill_rrect(&s, radius + grow, SHADOW.alpha(a * strength));
                }
            }
        }
    }

    /// Shadow of a square tile of side `r.w`. All tiles share one bitmap (their corner radius
    /// and softness scale with their size), drawn at each tile's scale.
    fn tile_shadow(&self, r: &RectF, strength: f32) {
        const REF: f32 = 128.0;
        let Some((bmp, pad)) = self
            .g
            .shadow_bitmap(REF, REF, tile_radius(REF), REF * 0.085)
        else {
            return self.shadow(r, tile_radius(r.w), strength);
        };
        let k = r.w / REF;
        let dst = RectF::new(
            r.x - pad * k,
            r.y - pad * k + r.w * 0.055,
            r.w + 2.0 * pad * k,
            r.h + 2.0 * pad * k,
        );
        // SAFETY: drawing a bitmap created on this device.
        unsafe {
            self.g.dc.DrawBitmap(
                &bmp,
                Some(&rect(&dst)),
                (0.46 * strength).clamp(0.0, 1.0),
                D2D1_INTERPOLATION_MODE_LINEAR,
                None,
                None,
            )
        };
    }

    /// A cached top-to-bottom gradient laid over `r`.
    fn vertical(
        &self,
        key: u32,
        stops: &[(f32, Color)],
        r: &RectF,
        opacity: f32,
    ) -> Option<ID2D1LinearGradientBrush> {
        let b = self.g.linear_brush(key, stops)?;
        // SAFETY: positioning our own brush.
        unsafe {
            b.SetStartPoint(v2(r.x, r.y));
            b.SetEndPoint(v2(r.x, r.bottom()));
            b.SetOpacity(opacity);
        }
        Some(b)
    }

    /// A cached radial falloff of `col` (its alpha at the centre, transparent at the radii).
    fn falloff(&self, c: PointF, rx: f32, ry: f32, col: Color) -> Option<ID2D1RadialGradientBrush> {
        let q = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u32;
        let key = G_GLOW | q(col.r) << 16 | q(col.g) << 8 | q(col.b);
        let solid = Color { a: 1.0, ..col };
        let b = self
            .g
            .radial_brush(key, &[(0.0, solid), (1.0, solid.alpha(0.0))])?;
        // SAFETY: positioning our own brush.
        unsafe {
            b.SetCenter(v2(c.x, c.y));
            b.SetRadiusX(rx);
            b.SetRadiusY(ry);
            b.SetOpacity(col.a);
        }
        Some(b)
    }

    /// A soft elliptical glow of `col` around `c`.
    pub fn glow(&self, c: PointF, rx: f32, ry: f32, col: Color) {
        if let Some(b) = self.falloff(c, rx, ry, col) {
            let e = D2D1_ELLIPSE {
                point: v2(c.x, c.y),
                radiusX: rx,
                radiusY: ry,
            };
            // SAFETY: drawing with a valid brush.
            unsafe { self.g.dc.FillEllipse(&e, &b) };
        }
    }

    /// The shared look of raised surfaces (caption, toast, menus): gradient body and rim light.
    fn surface(&self, r: &RectF, radius: f32, top: Color, bottom: Color, a: f32) {
        // The two colours differ per surface, so the gradient is keyed by them.
        let q = |c: Color| {
            ((c.r * 255.0) as u32) << 16 | ((c.g * 255.0) as u32) << 8 | (c.b * 255.0) as u32
        };
        let key = G_SURFACE | (q(top) ^ q(bottom).rotate_left(7)) << 4;
        self.backdrop(r, radius, a);
        let body = a * self.thin(0.10);
        match self.vertical(key, &[(0.0, top), (1.0, bottom)], r, body) {
            Some(b) => self.fill_rrect_with(r, radius, &b),
            None => self.fill_rrect(r, radius, top.alpha(body)),
        }
        match self.vertical(G_RIM, &RIM, r, a) {
            Some(b) => self.stroke_rrect_with(&r.inflate(-0.5), radius, &b, 1.0),
            None => self.stroke_rrect(&r.inflate(-0.5), radius, WHITE.alpha(0.12 * a), 1.0),
        }
    }
}

pub fn draw_frame(g: &Gfx, f: &Frame) {
    let p = Painter::new(g, f.origin);
    p.glass.set(if g.backdrop().is_some() {
        f.glass.clamp(0.0, 1.0)
    } else {
        0.0
    });
    if f.shading > 0.0 {
        draw_shading(&p, f);
    }
    if let Some(a) = &f.arc {
        draw_arc(&p, a);
    }
    if let Some(c) = &f.controls {
        draw_controls(&p, c);
    }
    // Draw from the outside in so emphasised centre tiles overlap their neighbours' shadows.
    let mut order: Vec<&TileVisual> = f.tiles.iter().collect();
    order.sort_by(|a, b| (a.size + a.hover * 50.0).total_cmp(&(b.size + b.hover * 50.0)));
    for t in order {
        draw_tile(&p, t);
    }
    if let Some(g) = &f.grid {
        draw_grid(&p, g);
    }
    p.reset();
    draw_node(
        &p,
        f.node,
        f.node_scale,
        f.node_alpha,
        f.node_hover,
        f.node_drop,
        f.node_breath,
    );
    if let Some(c) = &f.caption {
        draw_caption(&p, c, &f.bounds);
    }
    if let Some(t) = &f.toast {
        draw_toast(&p, t);
    }
    if let Some(m) = &f.menu {
        draw_menu(&p, m);
    }
    if let Some(pv) = &f.popover {
        draw_popover(&p, pv);
    }
}

/// The caption pill before its tilt is applied: it is drawn rotated by `c.rotation_deg` about
/// the returned rect's centre. Nudged so the tilted pill stays inside `bounds`; the flag tells
/// whether it still sits where its icon expects it.
fn caption_rect(g: &Gfx, c: &CaptionVisual, bounds: &RectF) -> (RectF, bool) {
    let nw = g.measure(&c.name, 15.0, DWRITE_FONT_WEIGHT_SEMI_BOLD);
    let dw = if c.detail.is_empty() {
        0.0
    } else {
        g.measure(&c.detail, 12.5, DWRITE_FONT_WEIGHT_NORMAL)
    };
    // Capped so it stays within the window margin reserved for it.
    let w = (nw.max(dw) + 32.0).min(parts::CAPTION_MAX_W);
    let h = if c.detail.is_empty() {
        parts::CAPTION_H_SINGLE
    } else {
        parts::CAPTION_H
    };
    let centre = parts::caption_center(c.anchor, c.out, c.rotation_deg, w, h);
    let hull = parts::rotated_bounds(centre, w, h, c.rotation_deg);
    let kept = hull.clamp_into(&bounds.inflate(-6.0));
    let (dx, dy) = (kept.x - hull.x, kept.y - hull.y);
    (
        RectF::centered(PointF::new(centre.x + dx, centre.y + dy), w, h),
        dx.abs() < 0.5 && dy.abs() < 0.5,
    )
}

/// Hover caption: full name on top, group and launches below. Tilted like its icon, it grows
/// out of it (`alpha` doubles as the progress) and is tied to it by a tick in the icon's colour.
pub fn draw_caption(p: &Painter, c: &CaptionVisual, bounds: &RectF) {
    let a = c.alpha;
    if a <= 0.01 {
        return;
    }
    let (r, in_place) = caption_rect(p.g, c, bounds);
    let mid = r.center();
    // Direction from the icon to the caption, on screen.
    let o = parts::rotate(c.out, c.rotation_deg);
    let slide = (1.0 - a) * 9.0;
    let k = 0.93 + 0.07 * a;
    if let Some(id) = c.id.filter(|_| in_place) {
        let col = p.g.accent(id).unwrap_or(ACCENT);
        let gap = parts::CAPTION_GAP;
        let from = PointF::new(
            c.anchor.x - o.x * (gap - 1.0),
            c.anchor.y - o.y * (gap - 1.0),
        );
        let to = PointF::new(c.anchor.x - o.x * slide, c.anchor.y - o.y * slide);
        p.line(from, to, col.alpha(0.9 * a), 1.5);
        p.fill_circle(from, 2.2, col.alpha(a));
    }
    p.set_local(
        Matrix3x2::rotation_around(c.rotation_deg, v2(mid.x, mid.y))
            * Matrix3x2::scale_around(k, k, v2(c.anchor.x, c.anchor.y))
            * Matrix3x2::translation(-o.x * slide, -o.y * slide),
    );
    p.shadow(&r, 10.0, 0.9 * a);
    p.surface(
        &r,
        10.0,
        Color::hex(0x232832, 0.97),
        Color::hex(0x15181E, 0.97),
        a,
    );
    let name_r = if c.detail.is_empty() {
        r
    } else {
        RectF::new(r.x, r.y + 5.0, r.w, 21.0)
    };
    p.text(
        &c.name,
        &RectF::new(name_r.x + 12.0, name_r.y, name_r.w - 24.0, name_r.h),
        15.0,
        DWRITE_FONT_WEIGHT_SEMI_BOLD,
        TEXT.alpha(a),
        Align::Center,
    );
    if !c.detail.is_empty() {
        p.text(
            &c.detail,
            &RectF::new(r.x + 12.0, r.y + 25.0, r.w - 24.0, 19.0),
            12.5,
            DWRITE_FONT_WEIGHT_NORMAL,
            TEXT_DIM.alpha(a),
            Align::Center,
        );
    }
    p.reset();
}

/// Extremely faint light behind the fan (alpha ≤ 0.06). Static, never animated on its own.
fn draw_shading(p: &Painter, f: &Frame) {
    let d = f.direction_deg.to_radians();
    let c = PointF::new(
        f.node.x + d.cos() * f.reach * 0.55,
        f.node.y + d.sin() * f.reach * 0.55,
    );
    let r = f.reach * 0.95;
    p.glow(
        c,
        r * 1.15,
        r * 0.8,
        Color::hex(0x8DB8FF, 0.055 * f.shading),
    );
}

/// The orbit line: traced from the middle outwards while the fan opens (and back while it
/// closes), leaving a faint track between the tiles once it is open.
fn draw_arc(p: &Painter, arc: &ArcVisual) {
    let t = arc.progress.clamp(0.0, 1.0);
    let alpha = 0.075 * t + 0.42 * (t * std::f32::consts::PI).sin();
    let grown = 1.0 - (1.0 - t).powi(3);
    let (mid, half) = (
        (arc.from_deg + arc.to_deg) / 2.0,
        (arc.to_deg - arc.from_deg) / 2.0 * grown,
    );
    if alpha <= 0.004 || half < 0.5 {
        return;
    }
    let at = |deg: f32| {
        let a = deg.to_radians();
        v2(
            arc.center.x + arc.radius * a.cos(),
            arc.center.y + arc.radius * a.sin(),
        )
    };
    // SAFETY: building and drawing a one-segment path on our factory and context.
    unsafe {
        let Ok(geo) = p.g.factory.CreatePathGeometry() else {
            return;
        };
        let Ok(sink) = geo.Open() else { return };
        sink.BeginFigure(at(mid - half), D2D1_FIGURE_BEGIN_HOLLOW);
        sink.AddArc(&D2D1_ARC_SEGMENT {
            point: at(mid + half),
            size: D2D_SIZE_F {
                width: arc.radius,
                height: arc.radius,
            },
            rotationAngle: 0.0,
            sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
            arcSize: if half * 2.0 > 180.0 {
                D2D1_ARC_SIZE_LARGE
            } else {
                D2D1_ARC_SIZE_SMALL
            },
        });
        sink.EndFigure(D2D1_FIGURE_END_OPEN);
        if sink.Close().is_err() {
            return;
        }
        p.g.dc
            .DrawGeometry(&geo, p.g.brush(LIGHT.alpha(alpha * 0.22)), 7.0, None);
        p.g.dc
            .DrawGeometry(&geo, p.g.brush(LIGHT.alpha(alpha)), 1.2, None);
    }
}

pub fn draw_node(
    p: &Painter,
    c: PointF,
    scale: f32,
    alpha: f32,
    hover: f32,
    drop: f32,
    breath: Option<f32>,
) {
    if alpha <= 0.003 {
        return;
    }
    let r = 26.0 * scale;
    // The halo fades more slowly than the node, so a dimmed (idle) node still has a dark edge
    // that separates it from bright wallpaper.
    let halo = alpha.sqrt();
    if let Some(b) = breath {
        // A slow pulse: a ring that swells and brightens, over a hint of light.
        p.glow(c, r * 1.5, r * 1.5, LIGHT.alpha(0.16 * b * alpha));
        p.stroke_circle(
            c,
            r + 3.5 + 3.0 * b,
            LIGHT.alpha((0.07 + 0.26 * b) * alpha),
            1.2,
        );
    }
    for (grow, a) in [(2.0, 0.22), (5.0, 0.12), (9.0, 0.05)] {
        p.fill_circle(
            PointF::new(c.x, c.y + 3.0),
            r + grow,
            SHADOW.alpha(a * halo),
        );
    }
    p.stroke_circle(c, r + 1.0, SHADOW.alpha(0.35 * halo), 1.5);
    let disc = RectF::centered(c, r * 2.0, r * 2.0);
    let ellipse = D2D1_ELLIPSE {
        point: v2(c.x, c.y),
        radiusX: r,
        radiusY: r,
    };
    let body = [
        (0.0, Color::hex(0x2E333D, 0.95)),
        (1.0, Color::hex(0x16181D, 0.95)),
    ];
    match p.vertical(G_NODE, &body, &disc, alpha) {
        // SAFETY: drawing with a valid brush.
        Some(b) => unsafe { p.g.dc.FillEllipse(&ellipse, &b) },
        None => p.fill_circle(c, r, Color::hex(0x23262C, 0.94 * alpha)),
    }
    if let Some(b) = p.falloff(
        PointF::new(c.x, c.y - r * 0.45),
        r * 1.1,
        r * 0.8,
        WHITE.alpha(0.08 * alpha),
    ) {
        // SAFETY: drawing with a valid brush.
        unsafe { p.g.dc.FillEllipse(&ellipse, &b) };
    }
    let rim_a = (1.0 + 0.9 * hover) * alpha;
    match p.vertical(G_RIM, &RIM, &disc, rim_a.min(1.0)) {
        Some(b) => {
            let e = D2D1_ELLIPSE {
                radiusX: r - 0.5,
                radiusY: r - 0.5,
                ..ellipse
            };
            // SAFETY: drawing with a valid brush.
            unsafe { p.g.dc.DrawEllipse(&e, &b, 1.0, None) };
        }
        None => p.stroke_circle(c, r - 0.5, WHITE.alpha((0.13 + 0.12 * hover) * alpha), 1.0),
    }
    let satellite = PointF::new(c.x + r * 0.67, c.y - r * 0.67);
    p.stroke_circle(
        c,
        r * 0.95,
        ACCENT.alpha((0.55 + hover * 0.4) * alpha),
        1.35 * scale,
    );
    p.fill_circle(satellite, 4.8 * scale, INK.alpha(alpha));
    p.fill_circle(satellite, 3.2 * scale, ACCENT.alpha(alpha));
    let pitch = 5.2 * scale;
    for (dx, dy) in [(-1.0, -1.0), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)] {
        p.fill_circle(
            PointF::new(c.x + dx * pitch, c.y + dy * pitch),
            3.1 * scale,
            if dx > 0.0 && dy < 0.0 {
                ACCENT.alpha(alpha)
            } else {
                TEXT.alpha(alpha)
            },
        );
    }
    if drop > 0.0 {
        p.stroke_circle(c, r + 5.0, ACCENT.alpha(0.95 * drop * alpha), 2.0);
        p.stroke_circle(c, r + 9.0, ACCENT.alpha(0.25 * drop * alpha), 3.0);
    }
}

pub fn tile_radius(size: f32) -> f32 {
    size * 0.245
}

pub fn draw_tile(p: &Painter, t: &TileVisual) {
    if t.opacity <= 0.004 {
        return;
    }
    let k = t.scale * (1.0 + 0.08 * t.pop);
    let c = v2(t.center.x, t.center.y);
    p.set_local(Matrix3x2::scale_around(k, k, c) * Matrix3x2::rotation_around(t.rotation_deg, c));
    let s = t.size;
    let r = RectF::centered(t.center, s, s);
    let radius = tile_radius(s);
    let o = t.opacity;
    let h = t.hover;
    // Emphasis takes the icon's own colour; grey icons keep the launcher's blue.
    let accent = p.g.accent(t.id).unwrap_or(ACCENT);
    p.tile_shadow(&r, o * (1.0 + 0.3 * h));
    if h > 0.0 {
        p.glow(t.center, s * 0.86, s * 0.86, accent.alpha(0.36 * h * o));
    }
    // Body: a real top-to-bottom gradient, lighter while emphasised.
    p.backdrop(&r, radius, o);
    let body = o * p.thin(0.12);
    match p.vertical(G_TILE, &[(0.0, TILE_TOP), (1.0, TILE_BOTTOM)], &r, body) {
        Some(b) => p.fill_rrect_with(&r, radius, &b),
        None => p.fill_rrect(&r, radius, TILE_TOP.alpha(body)),
    }
    if h > 0.0
        && let Some(b) = p.vertical(
            G_TILE_HOVER,
            &[(0.0, TILE_HOVER_TOP), (1.0, TILE_HOVER_BOTTOM)],
            &r,
            body * h,
        )
    {
        p.fill_rrect_with(&r, radius, &b);
    }
    // Inner glow: light falling in from the top edge.
    if let Some(b) = p.falloff(
        PointF::new(t.center.x, r.y + s * 0.24),
        s * 0.86,
        s * 0.82,
        accent.alpha((0.23 + h * 0.24) * o),
    ) {
        p.fill_rrect_with(&r, radius, &b);
    }
    // Rim light along the top edge.
    match p.vertical(G_RIM, &RIM, &r, o) {
        Some(b) => p.stroke_rrect_with(&r.inflate(-0.5), radius, &b, 1.0),
        None => p.stroke_rrect(&r.inflate(-0.5), radius, WHITE.alpha(0.10 * o), 1.0),
    }
    if h > 0.0 {
        p.stroke_rrect(
            &r.inflate(1.6),
            radius + 1.6,
            accent.alpha(0.26 * h * o),
            2.2,
        );
        p.stroke_rrect(
            &r.inflate(-0.5),
            radius,
            accent.alpha(0.95 * h * o),
            1.0 + 0.5 * h,
        );
    }

    // Large favorites and search hits get up to two lines. Keep their
    // names visible even when several shortcuts share the same shell icon.
    let mut font = (s * 0.14).clamp(11.0, 15.0);
    if t.show_label && p.g.measure(t.label, font, DWRITE_FONT_WEIGHT_SEMI_BOLD) > s - 10.0 {
        font = (s * 0.12).clamp(10.5, 13.0);
    }
    let (first, rest) = if t.show_label {
        label_lines(p.g, t.label, s - 8.0, font, DWRITE_FONT_WEIGHT_SEMI_BOLD)
    } else {
        ("", "")
    };
    let (icon, icon_top) = if !t.show_label {
        (s * 0.71, r.y + s * 0.145)
    } else if rest.is_empty() {
        (s * 0.59, r.y + s * 0.10)
    } else {
        (s * 0.49, r.y + s * 0.075)
    };
    let icon_r = RectF::new(t.center.x - icon / 2.0, icon_top, icon, icon);
    let icon_o = if t.missing { 0.4 * o } else { o };
    if !p.bitmap(t.id, &icon_r, icon_o) {
        p.fill_rrect(&icon_r, icon * 0.22, Color::hex(0x3A3F4B, 0.9 * icon_o));
        let letter: String = t
            .label
            .chars()
            .next()
            .map(|c| c.to_uppercase().collect())
            .unwrap_or_default();
        p.text(
            &letter,
            &icon_r,
            icon * 0.5,
            DWRITE_FONT_WEIGHT_SEMI_BOLD,
            TEXT.alpha(icon_o),
            Align::Center,
        );
    }
    if t.show_label {
        let line_h = font * 1.17;
        let y = if rest.is_empty() {
            r.y + s * 0.815
        } else {
            r.y + s * 0.76 - line_h * 0.5
        };
        for (i, text) in [first, rest].into_iter().enumerate() {
            if !text.is_empty() {
                let area = RectF::centered(
                    PointF::new(t.center.x, y + i as f32 * line_h),
                    s - 8.0,
                    line_h + 4.0,
                );
                p.text(
                    text,
                    &area,
                    font,
                    DWRITE_FONT_WEIGHT_SEMI_BOLD,
                    TEXT.alpha(o),
                    Align::Center,
                );
            }
        }
    }
    if t.missing {
        let b = PointF::new(r.right() - s * 0.14, r.y + s * 0.14);
        p.fill_circle(b, s * 0.09, AMBER.alpha(o));
        p.text(
            "!",
            &RectF::centered(b, s * 0.18, s * 0.18),
            s * 0.13,
            DWRITE_FONT_WEIGHT_SEMI_BOLD,
            Color::hex(0x1A1A1A, o),
            Align::Center,
        );
    }
    p.reset();
}

fn tab_icon(label: &str) -> u16 {
    match label {
        "Frequent" => 0xE735,
        "Recent" => 0xE81C,
        "Apps" => 0xE71D,
        "Games" => 0xE7FC,
        _ => 0xE8B7,
    }
}

/// Centre an icon and label as a unit. Omit the glyph before trimming a long label.
fn action_label(p: &Painter, r: RectF, glyph: u16, text: &str, color: Color, size: f32) {
    let width = p.g.measure(text, size, DWRITE_FONT_WEIGHT_SEMI_BOLD);
    let mut tr = RectF::new(r.x + 5.0, r.y, r.w - 10.0, r.h);
    if width + 33.0 <= r.w {
        let start = r.center().x - (width + 23.0) * 0.5;
        p.glyph(glyph, PointF::new(start + 7.5, r.center().y), 15.0, color);
        tr.x = start + 22.0;
        tr.w = width + 2.0;
    }
    p.text(
        text,
        &tr,
        size,
        DWRITE_FONT_WEIGHT_SEMI_BOLD,
        color,
        Align::Center,
    );
}

fn keycap(p: &Painter, r: RectF, text: &str, a: f32) {
    p.fill_rrect(&r, 5.0, WHITE.alpha(0.06 * a));
    p.stroke_rrect(&r.inflate(-0.5), 5.0, WHITE.alpha(0.13 * a), 1.0);
    p.text(
        text,
        &r,
        12.0,
        DWRITE_FONT_WEIGHT_SEMI_BOLD,
        TEXT_DIM.alpha(a),
        Align::Center,
    );
}

pub fn draw_controls(p: &Painter, c: &ControlsVisual) {
    let a = c.alpha;
    if a <= 0.004 {
        return;
    }
    let parts = parts::controls_parts(c.block);
    let row = parts.tabs_row;
    panel_surface(p, &c.block, a);
    if c.all_count == 0 {
        action_label(
            p,
            row,
            0xE896,
            "Drop shortcuts on the Orbit button to get started",
            ACCENT.alpha(a),
            14.0,
        );
    } else if let Some(n) = c.search_results {
        let text = match n {
            0 => "No matches".to_owned(),
            1 => "1 match".to_owned(),
            _ => format!("{n} matches"),
        };
        p.text(
            &text,
            &row.inflate(-8.0),
            16.0,
            DWRITE_FONT_WEIGHT_SEMI_BOLD,
            TEXT.alpha(a),
            Align::Leading,
        );
        if n > 0 {
            let enter = RectF::new(row.right() - 100.0, row.y + 6.0, 50.0, 24.0);
            keycap(p, enter, "Enter", a);
            p.text(
                "Open",
                &RectF::new(enter.right() + 7.0, row.y, 42.0, row.h),
                13.0,
                DWRITE_FONT_WEIGHT_NORMAL,
                TEXT_DIM.alpha(a),
                Align::Leading,
            );
            if n > 1 {
                for (i, symbol) in [0xE74A, 0xE74B].into_iter().enumerate() {
                    let center = PointF::new(enter.x - 119.0 + i as f32 * 28.0, row.center().y);
                    p.fill_rrect(
                        &RectF::centered(center, 24.0, 24.0),
                        5.0,
                        WHITE.alpha(0.08 * a),
                    );
                    p.glyph(symbol, center, 12.0, TEXT_DIM.alpha(a));
                }
                p.text(
                    "Select",
                    &RectF::new(enter.x - 71.0, row.y, 55.0, row.h),
                    13.0,
                    DWRITE_FONT_WEIGHT_NORMAL,
                    TEXT_DIM.alpha(a),
                    Align::Leading,
                );
            }
        } else {
            p.text(
                "Try a shorter name or initials",
                &row.inflate(-8.0),
                13.5,
                DWRITE_FONT_WEIGHT_NORMAL,
                TEXT_DIM.alpha(a),
                Align::Trailing,
            );
        }
    } else {
        let layout = parts::tab_layout(row, c.tabs.len(), c.active_tab);
        if let Some(arrows) = layout.arrows {
            for (i, r) in arrows.iter().enumerate() {
                if c.page_hover == Some(i) {
                    p.fill_rrect(r, 8.0, WHITE.alpha(0.09 * a));
                }
                p.glyph([0xE76B, 0xE76C][i], r.center(), 13.0, TEXT.alpha(a));
            }
        }
        for (i, r) in layout.tabs {
            let label = c.tabs[i];
            let active = i == c.active_tab;
            if active {
                p.fill_rrect(&r, 11.0, ACCENT.alpha(a));
            } else if c.hover_tab == Some(i) {
                p.fill_rrect(&r, 10.0, WHITE.alpha(0.09 * a));
            }
            if c.focus_tab == Some(i) {
                p.stroke_rrect(&r.inflate(2.0), 12.0, TEXT.alpha(0.9 * a), 1.0);
            }
            let col = if active { INK } else { TEXT };
            action_label(p, r, tab_icon(label), label, col.alpha(a), 14.0);
        }
    }
    draw_search_field(
        p,
        parts.search,
        &c.search_text,
        SearchState {
            caret: c.caret,
            focused: c.search_focused,
            selection: c.selection,
            clear_hover: c.clear_hover,
        },
        a,
    );

    let b = parts.all_button;
    if c.all_hover || c.all_focused {
        p.fill_rrect(&b, 9.0, WHITE.alpha(0.08 * a));
    }
    if c.all_focused {
        p.stroke_rrect(&b, 9.0, ACCENT.alpha(a), 1.2);
    }
    let y = b.center().y;
    p.glyph(0xECA5, PointF::new(b.x + 19.0, y), 16.0, ACCENT.alpha(a));
    p.text(
        "All shortcuts",
        &RectF::new(b.x + 36.0, b.y, 87.0, b.h),
        14.0,
        DWRITE_FONT_WEIGHT_SEMI_BOLD,
        TEXT.alpha(a),
        Align::Leading,
    );
    let count = c.all_count.to_string();
    let w = (p.g.measure(&count, 12.5, DWRITE_FONT_WEIGHT_SEMI_BOLD) + 14.0).clamp(26.0, 50.0);
    let number = RectF::new(b.x + 126.0, y - 10.0, w, 20.0);
    p.fill_rrect(&number, 6.0, WHITE.alpha(0.085 * a));
    p.text(
        &count,
        &number,
        12.5,
        DWRITE_FONT_WEIGHT_SEMI_BOLD,
        TEXT.alpha(a),
        Align::Center,
    );
    p.glyph(
        0xE76C,
        PointF::new(number.right() + 13.0, y),
        10.0,
        TEXT_DIM.alpha(a),
    );
    if c.pages > 1 {
        let arrows = parts.page_buttons();
        for (i, r) in arrows.iter().enumerate() {
            if c.arrow_hover == Some(i) {
                p.fill_rrect(r, 8.0, WHITE.alpha(0.09 * a));
            }
            p.glyph([0xE76B, 0xE76C][i], r.center(), 11.0, TEXT.alpha(a));
        }
        let count_rect = RectF::new(arrows[0].right(), b.y, arrows[1].x - arrows[0].right(), b.h);
        p.text(
            &format!("{}/{}", c.page + 1, c.pages),
            &count_rect,
            12.5,
            DWRITE_FONT_WEIGHT_SEMI_BOLD,
            TEXT_DIM.alpha(a),
            Align::Center,
        );
    }
    if c.settings_hover {
        p.fill_rrect(&parts.settings, 9.0, WHITE.alpha(0.085 * a));
    }
    action_label(
        p,
        parts.settings,
        0xE713,
        "Settings",
        if c.settings_hover { TEXT } else { TEXT_DIM }.alpha(a),
        13.5,
    );
}

/// Single-line editor shared by search and rename. Keep the caret visible
/// by moving the text, not by drawing it at the end of a trimmed string.
pub fn edit_text(
    p: &Painter,
    r: RectF,
    text: &str,
    caret: Option<usize>,
    selection: Option<(usize, usize)>,
    font: f32,
    a: f32,
) {
    let measure = |n: usize| {
        p.g.measure(
            &text.chars().take(n).collect::<String>(),
            font,
            DWRITE_FONT_WEIGHT_NORMAL,
        )
    };
    let cursor = caret.map_or(0.0, measure);
    let x = r.x - (cursor + 3.0 - r.w).max(0.0);
    let w = p.g.measure(text, font, DWRITE_FONT_WEIGHT_NORMAL).max(r.w) + 4.0;
    p.clip(&r, || {
        if caret.is_some()
            && let Some((start, end)) = selection
        {
            let left = measure(start);
            let area = RectF::new(x + left, r.center().y - 11.0, measure(end) - left, 22.0);
            p.fill_rrect(&area, 2.0, ACCENT.alpha(0.28 * a));
        }
        p.text(
            text,
            &RectF::new(x, r.y, w, r.h),
            font,
            DWRITE_FONT_WEIGHT_NORMAL,
            TEXT.alpha(a),
            Align::Leading,
        );
        if caret.is_some() {
            let cx = x + cursor + 1.0;
            p.line(
                PointF::new(cx, r.center().y - 10.0),
                PointF::new(cx, r.center().y + 10.0),
                ACCENT.alpha(a),
                1.5,
            );
        }
    });
}

struct SearchState {
    caret: Option<usize>,
    focused: bool,
    selection: Option<(usize, usize)>,
    clear_hover: bool,
}

fn draw_search_field(p: &Painter, s: RectF, text: &str, state: SearchState, a: f32) {
    p.fill_rrect(&s, 12.0, FIELD.alpha(a));
    let border = if state.focused {
        ACCENT.alpha(0.85)
    } else {
        FIELD_BORDER
    };
    p.stroke_rrect(&s.inflate(-0.6), 12.0, border.alpha(a), 1.2);
    p.glyph(
        0xE721,
        PointF::new(s.x + 22.0, s.center().y),
        17.0,
        if state.focused { ACCENT } else { TEXT_DIM }.alpha(a),
    );
    let tr = RectF::new(s.x + 42.0, s.y, s.w - 84.0, s.h);
    if text.is_empty() {
        p.text(
            "Search shortcuts",
            &RectF::new(tr.x + 3.0, tr.y, tr.w - 30.0, tr.h),
            SEARCH_FONT,
            DWRITE_FONT_WEIGHT_NORMAL,
            TEXT_DIM.alpha(a),
            Align::Leading,
        );
        if s.w > 285.0 {
            keycap(
                p,
                RectF::new(s.right() - 67.0, s.center().y - 12.0, 56.0, 24.0),
                "Ctrl K",
                a,
            );
        }
    } else {
        let clear = parts::clear_button(s);
        if state.clear_hover {
            p.fill_rrect(&clear.inflate(-3.0), 7.0, WHITE.alpha(0.12 * a));
        }
        p.glyph(0xE8BB, clear.center(), 12.0, TEXT.alpha(a));
    }
    edit_text(
        p,
        tr,
        text,
        state.caret.filter(|_| state.focused),
        state.selection,
        SEARCH_FONT,
        a,
    );
}

#[derive(Debug, Clone)]
pub struct GridVisual<'a> {
    pub layout: crate::layout::grid::GridLayout,
    /// Just the visible portion of the collection.
    pub cells: Vec<GridCellVisual<'a>>,
    pub chips: Vec<&'a str>,
    pub chip_rects: Vec<RectF>,
    pub active_chip: usize,
    pub hover_chip: Option<usize>,
    /// The + (new group) chip, and "Done" while editing.
    pub plus_rect: RectF,
    pub plus_hover: bool,
    pub done_rect: Option<RectF>,
    pub done_hover: bool,
    /// Edit mode: the button reads "Done" (accent) instead of "Organize".
    pub editing: bool,
    /// Chip (or the + chip) an icon would be dropped on.
    pub drop_chip: Option<usize>,
    pub drop_plus: bool,
    /// What dropping would do ("Move to Games"), shown under the dragged icon.
    pub drop_label: Option<String>,
    /// Icon being dragged in edit mode: (id, label, missing, pointer position).
    pub drag: Option<(ItemId, &'a str, bool, PointF)>,
    pub search_text: String,
    pub search_focused: bool,
    pub caret: usize,
    pub selection: Option<(usize, usize)>,
    pub back_hover: bool,
    pub clear_hover: bool,
    pub total: usize,
    pub alpha: f32,
}

#[derive(Debug, Clone)]
pub struct GridCellVisual<'a> {
    pub rect: RectF,
    pub id: ItemId,
    pub label: &'a str,
    pub missing: bool,
    pub highlight: f32,
    /// Edit-mode jiggle.
    pub rotation_deg: f32,
    pub opacity: f32,
}

pub fn panel_surface(p: &Painter, r: &RectF, a: f32) {
    p.shadow(r, 22.0, a * 1.4);
    p.surface(
        r,
        22.0,
        Color::hex(0x172233, 0.98),
        Color::hex(0x0B101C, 0.99),
        a,
    );
}

/// Menus and popovers: nearly opaque so the fan behind never shows through their text.
pub fn menu_surface(p: &Painter, r: &RectF) {
    p.shadow(r, 16.0, 1.6);
    p.surface(
        r,
        16.0,
        Color::hex(0x172233, 1.0),
        Color::hex(0x0B111C, 1.0),
        1.0,
    );
}

/// Split at the last word boundary that fits. DirectWrite handles any
/// remaining overflow on line two (including long uninterrupted names).
fn label_lines<'a>(
    g: &Gfx,
    label: &'a str,
    width: f32,
    font: f32,
    weight: DWRITE_FONT_WEIGHT,
) -> (&'a str, &'a str) {
    let fits = |text: &str| g.measure(text, font, weight) <= width - 2.0;
    if fits(label) {
        return (label, "");
    }
    let mut breaks = label.match_indices(char::is_whitespace);
    let Some((mut cut, _)) = breaks.next() else {
        return (label, "");
    };
    for (i, _) in breaks {
        if !fits(&label[..i]) {
            break;
        }
        cut = i;
    }
    (&label[..cut], label[cut..].trim_start())
}

fn grid_cell(p: &Painter, cell: &GridCellVisual, r: RectF, alpha: f32) {
    let a = alpha * cell.opacity;
    let c = r.center();
    if cell.highlight > 0.0 {
        p.fill_rrect(&r, 14.0, ACCENT.alpha(0.12 * a));
        p.stroke_rrect(&r.inflate(-0.75), 14.0, ACCENT.alpha(0.86 * a), 1.5);
    }
    let ic = PointF::new(c.x, r.y + 32.0);
    let icon = RectF::centered(ic, 48.0, 48.0);
    let col = p.g.accent(cell.id).unwrap_or(ACCENT);
    p.glow(ic, 46.0, 34.0, col.alpha(0.14 * a));
    if !p.bitmap(cell.id, &icon, if cell.missing { a * 0.4 } else { a }) {
        p.fill_rrect(&icon, 12.0, col.alpha(0.16 * a));
        p.text(
            &cell.label.chars().take(1).collect::<String>(),
            &icon,
            23.0,
            DWRITE_FONT_WEIGHT_SEMI_BOLD,
            TEXT.alpha(a),
            Align::Center,
        );
    }
    if cell.missing {
        p.glyph(
            0xE7BA,
            PointF::new(icon.right(), icon.y + 5.0),
            16.0,
            AMBER.alpha(a),
        );
    }
    let (first, rest) = label_lines(p.g, cell.label, r.w - 4.0, 13.0, DWRITE_FONT_WEIGHT_NORMAL);
    for (i, line) in [first, rest].into_iter().enumerate() {
        if !line.is_empty() {
            let tr = RectF::new(r.x + 2.0, r.y + 58.0 + i as f32 * 16.0, r.w - 4.0, 18.0);
            p.text(
                line,
                &tr,
                13.0,
                DWRITE_FONT_WEIGHT_NORMAL,
                TEXT.alpha(a),
                Align::Center,
            );
        }
    }
}

pub fn draw_grid(p: &Painter, g: &GridVisual) {
    let a = g.alpha;
    if a <= 0.004 {
        return;
    }
    let l = &g.layout;
    let k = 0.97 + 0.03 * a;
    let c = l.panel.center();
    let transform = Matrix3x2::scale_around(k, k, v2(c.x, c.y));
    p.set_local(transform);
    panel_surface(p, &l.panel, a);
    let back = parts::grid_back(l.panel);
    if g.back_hover {
        p.fill_rrect(&back, 9.0, WHITE.alpha(0.1 * a));
    }
    p.glyph(0xE72B, back.center(), 17.0, TEXT.alpha(a));
    if !l.compact {
        let title = if g.editing {
            "Organize shortcuts".to_owned()
        } else if !g.search_text.is_empty() {
            format!("Search results  ·  {}", l.count)
        } else {
            format!("All shortcuts  ·  {}", g.total)
        };
        let title_rect = RectF::new(
            back.right() + 10.0,
            back.y,
            g.plus_rect.x - back.right() - 16.0,
            back.h,
        );
        p.text(
            &title,
            &title_rect,
            19.0,
            DWRITE_FONT_WEIGHT_SEMI_BOLD,
            TEXT.alpha(a),
            Align::Leading,
        );
    }
    let (search_r, _) = parts::grid_header(l.panel, l.compact);
    draw_search_field(
        p,
        search_r,
        &g.search_text,
        SearchState {
            focused: g.search_focused,
            caret: Some(g.caret),
            selection: g.selection,
            clear_hover: g.clear_hover,
        },
        a,
    );
    for (i, (label, r)) in g.chips.iter().zip(&g.chip_rects).enumerate() {
        let active = i == g.active_chip;
        let drop = g.drop_chip == Some(i);
        if drop || (active && !g.editing) {
            p.fill_rrect(r, 9.0, ACCENT.alpha(a));
        } else {
            let fill = if g.hover_chip == Some(i) { 0.14 } else { 0.065 };
            p.fill_rrect(r, 9.0, WHITE.alpha(fill * a));
            if g.editing && i > 0 {
                p.stroke_rrect(&r.inflate(-0.5), 9.0, ACCENT.alpha(0.5 * a), 1.0);
            }
        }
        let col = if drop || (active && !g.editing) {
            INK
        } else {
            TEXT
        };
        p.text(
            label,
            &r.inflate(-4.0),
            TAB_FONT * 0.9,
            DWRITE_FONT_WEIGHT_SEMI_BOLD,
            col.alpha(a),
            Align::Center,
        );
    }
    let pr = g.plus_rect;
    let fill = if g.plus_hover || g.drop_plus {
        0.16
    } else {
        0.075
    };
    p.fill_rrect(&pr, 9.0, WHITE.alpha(fill * a));
    if g.drop_plus {
        p.stroke_rrect(&pr, 9.0, ACCENT.alpha(a), 2.0);
    }
    if pr.w > pr.h {
        action_label(p, pr, 0xE710, "New group", TEXT.alpha(a), 13.5);
    } else {
        p.glyph(0xE710, pr.center(), 15.0, TEXT.alpha(a));
    }
    if let Some(dr) = g.done_rect {
        let fill = if g.editing {
            ACCENT
        } else {
            WHITE.alpha(if g.done_hover { 0.16 } else { 0.075 })
        };
        p.fill_rrect(&dr, 9.0, fill.alpha(a));
        if g.editing {
            action_label(p, dr, 0xE73E, "Done", INK.alpha(a), 13.5);
        } else {
            action_label(p, dr, 0xE70F, "Organize", TEXT.alpha(a), 13.5);
        }
    }
    let vp = l.viewport;
    p.line(
        PointF::new(vp.x, vp.y - 11.0),
        PointF::new(vp.right(), vp.y - 11.0),
        WHITE.alpha(0.10 * a),
        1.0,
    );
    p.clip(&vp.inflate(3.0), || {
        for cell in &g.cells {
            let r = &cell.rect;
            if cell.rotation_deg != 0.0 {
                p.set_local(
                    Matrix3x2::rotation_around(cell.rotation_deg, v2(r.center().x, r.center().y))
                        * transform,
                );
            }
            grid_cell(p, cell, *r, a);
            if cell.rotation_deg != 0.0 {
                p.set_local(transform);
            }
        }
    });
    if let Some((id, label, missing, pos)) = g.drag {
        // Smaller and below-right of the pointer, so the chip under the pointer stays visible.
        let size = crate::layout::grid::CELL * 0.72;
        let center = PointF::new(pos.x + size / 2.0 + 6.0, pos.y + size / 2.0 + 6.0);
        let t = TileVisual {
            id,
            center,
            size,
            rotation_deg: 0.0,
            scale: 1.0,
            opacity: a * 0.95,
            hover: 1.0,
            pop: 1.0,
            label,
            show_label: true,
            missing,
        };
        draw_tile(p, &t);
        p.set_local(Matrix3x2::scale_around(k, k, v2(c.x, c.y)));
        if let Some(text) = &g.drop_label {
            let w = p.g.measure(text, 12.5, DWRITE_FONT_WEIGHT_SEMI_BOLD) + 24.0;
            let pill = RectF::new(center.x - w / 2.0, center.y + size / 2.0 + 8.0, w, 24.0);
            p.fill_rrect(&pill, 12.0, ACCENT.alpha(0.95 * a));
            p.text(
                text,
                &pill,
                12.5,
                DWRITE_FONT_WEIGHT_SEMI_BOLD,
                INK.alpha(a),
                Align::Center,
            );
        }
    }
    if l.count == 0 {
        p.text(
            if g.total == 0 {
                "Drop shortcuts on the Orbit button to add them"
            } else if !g.search_text.is_empty() {
                "No matches. Try a shorter name or another group."
            } else if g.active_chip == 1 {
                "Every shortcut has a group"
            } else {
                "No shortcuts here yet. Use Organize to move some in."
            },
            &vp,
            SEARCH_FONT,
            DWRITE_FONT_WEIGHT_NORMAL,
            TEXT_DIM.alpha(a),
            Align::Center,
        );
    }
    if l.max_scroll > 0.0 {
        let track = RectF::new(l.panel.right() - 9.0, vp.y, 3.0, vp.h);
        p.fill_rrect(&track, 1.5, Color::hex(0xFFFFFF, 0.06 * a));
        let content = vp.h + l.max_scroll;
        let th = (vp.h * vp.h / content).max(24.0);
        let ty = vp.y + (vp.h - th) * (l.scroll / l.max_scroll);
        p.fill_rrect(
            &RectF::new(track.x, ty, 3.0, th),
            1.5,
            Color::hex(0xFFFFFF, 0.32 * a),
        );
    }
    p.reset();
}

pub fn draw_menu(p: &Painter, m: &MenuVisual) {
    menu_surface(p, &m.panel);
    if let Some(t) = &m.title {
        let r = RectF::new(m.panel.x + 16.0, m.panel.y + 4.0, m.panel.w - 32.0, 26.0);
        p.text(
            t,
            &r,
            12.5,
            DWRITE_FONT_WEIGHT_SEMI_BOLD,
            TEXT_DIM,
            Align::Leading,
        );
    }
    for row in &m.rows {
        if row.hover {
            p.fill_rrect(&row.rect, 8.0, ACCENT.alpha(0.20));
        }
        let col = if row.danger {
            Color::hex(0xFF8A80, 0.95)
        } else {
            TEXT
        };
        let glyph_color = if row.danger {
            col
        } else if row.hover {
            ACCENT
        } else {
            TEXT_DIM
        };
        p.glyph(
            row.glyph,
            PointF::new(row.rect.x + 21.0, row.rect.center().y),
            15.0,
            glyph_color,
        );
        let tr = RectF::new(row.rect.x + 42.0, row.rect.y, row.rect.w - 69.0, row.rect.h);
        p.text(
            &row.label,
            &tr,
            14.0,
            DWRITE_FONT_WEIGHT_NORMAL,
            col,
            Align::Leading,
        );
        let right = PointF::new(row.rect.right() - 16.0, row.rect.center().y);
        if row.submenu {
            let c = Color::hex(0xFFFFFF, 0.7);
            p.line(
                PointF::new(right.x - 2.5, right.y - 4.5),
                PointF::new(right.x + 2.0, right.y),
                c,
                1.5,
            );
            p.line(
                PointF::new(right.x + 2.0, right.y),
                PointF::new(right.x - 2.5, right.y + 4.5),
                c,
                1.5,
            );
        }
        if row.checked {
            p.line(
                PointF::new(right.x - 6.0, right.y),
                PointF::new(right.x - 2.0, right.y + 4.0),
                ACCENT,
                1.8,
            );
            p.line(
                PointF::new(right.x - 2.0, right.y + 4.0),
                PointF::new(right.x + 5.0, right.y - 4.5),
                ACCENT,
                1.8,
            );
        }
    }
}

pub fn draw_popover(p: &Painter, v: &PopoverVisual) {
    let r = v.rect;
    menu_surface(p, &r);
    p.text(
        &v.title,
        &RectF::new(r.x + 18.0, r.y + 10.0, r.w - 36.0, 24.0),
        13.0,
        DWRITE_FONT_WEIGHT_SEMI_BOLD,
        TEXT_DIM,
        Align::Leading,
    );
    let f = RectF::new(r.x + 16.0, r.y + 40.0, r.w - 32.0, 38.0);
    p.fill_rrect(&f, 10.0, FIELD);
    p.stroke_rrect(&f.inflate(-0.5), 10.0, ACCENT.alpha(0.75), 1.0);
    let tr = RectF::new(f.x + 12.0, f.y, f.w - 24.0, f.h);
    edit_text(p, tr, &v.text, Some(v.caret), v.selection, SEARCH_FONT, 1.0);
    let (save, cancel) = v.buttons;
    p.text(
        "Enter · Esc",
        &RectF::new(r.x + 18.0, save.y, cancel.x - r.x - 26.0, save.h),
        11.5,
        DWRITE_FONT_WEIGHT_NORMAL,
        TEXT_DIM.alpha(0.7),
        Align::Leading,
    );
    p.fill_rrect(&cancel, cancel.h / 2.0, Color::hex(0x2A2F39, 1.0));
    p.stroke_rrect(
        &cancel.inflate(-0.5),
        cancel.h / 2.0,
        Color::hex(0xFFFFFF, 0.14),
        1.0,
    );
    p.text(
        "Cancel",
        &cancel,
        13.0,
        DWRITE_FONT_WEIGHT_NORMAL,
        TEXT,
        Align::Center,
    );
    p.fill_rrect(&save, save.h / 2.0, ACCENT);
    p.text(
        "Save",
        &save,
        13.0,
        DWRITE_FONT_WEIGHT_SEMI_BOLD,
        INK,
        Align::Center,
    );
}

/// Brief confirmation pill: up to three icons followed by one line of text.
pub fn draw_toast(p: &Painter, t: &ToastVisual) {
    let a = t.alpha;
    if a <= 0.004 {
        return;
    }
    let r = t.rect;
    p.shadow(&r, r.h / 2.0, a);
    p.surface(
        &r,
        r.h / 2.0,
        Color::hex(0x202C3D, 0.97),
        Color::hex(0x101724, 0.98),
        a,
    );
    let mut x = r.x + 16.0;
    for id in &t.icons {
        let ir = RectF::new(x, r.center().y - 11.0, 22.0, 22.0);
        if !p.bitmap(*id, &ir, a) {
            p.fill_rrect(&ir, 5.0, Color::hex(0x3A3F4B, 0.9 * a));
        }
        x += 26.0;
    }
    let right = t
        .action
        .as_ref()
        .map_or(r.right() - 18.0, |(_, ar)| ar.x - 10.0);
    let tr = RectF::new(x + 4.0, r.y, right - x - 4.0, r.h);
    p.text(
        &t.text,
        &tr,
        14.0,
        DWRITE_FONT_WEIGHT_NORMAL,
        TEXT.alpha(a),
        Align::Leading,
    );
    if let Some((label, ar)) = &t.action {
        let fill = if t.action_hover { 0.30 } else { 0.18 };
        p.fill_rrect(ar, ar.h / 2.0, ACCENT.alpha(fill * a));
        p.stroke_rrect(&ar.inflate(-0.5), ar.h / 2.0, ACCENT.alpha(0.8 * a), 1.0);
        p.text(
            label,
            ar,
            13.5,
            DWRITE_FONT_WEIGHT_SEMI_BOLD,
            TEXT.alpha(a),
            Align::Center,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inverse_undoes_a_tile_transform() {
        let c = v2(300.0, 200.0);
        let m = Matrix3x2::scale_around(1.08, 1.08, c) * Matrix3x2::rotation_around(-27.0, c);
        let round_trip = m * inverse(&m);
        let id = Matrix3x2::identity();
        for (a, b) in [
            (round_trip.M11, id.M11),
            (round_trip.M12, id.M12),
            (round_trip.M21, id.M21),
            (round_trip.M22, id.M22),
            (round_trip.M31, id.M31),
            (round_trip.M32, id.M32),
        ] {
            assert!((a - b).abs() < 1e-3, "{round_trip:?}");
        }
        // A degenerate transform falls back to identity instead of producing NaNs.
        let flat = Matrix3x2::scale(0.0, 0.0);
        assert_eq!(inverse(&flat).M11, 1.0);
    }
}
