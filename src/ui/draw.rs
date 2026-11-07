//! Drawing of the launcher: node, tiles, controls, page dots, faint shading.
//! All coordinates are layout DIPs; `Frame::origin` is the window's top-left in that space.

use windows::Win32::Graphics::Direct2D::Common::{D2D_RECT_F, D2D1_GRADIENT_STOP};
use windows::Win32::Graphics::Direct2D::{
    D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_DRAW_TEXT_OPTIONS_CLIP,
    D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT, D2D1_ELLIPSE, D2D1_EXTEND_MODE_CLAMP, D2D1_GAMMA_2_2,
    D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC, D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES,
    D2D1_ROUNDED_RECT, ID2D1Brush, ID2D1RenderTarget,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FONT_WEIGHT, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD,
    DWRITE_MEASURING_MODE_NATURAL,
};
use windows::core::Interface;
use windows_numerics::{Matrix3x2, Vector2};

use crate::layout::{PointF, RectF};
use crate::model::item::ItemId;
use crate::platform::gfx::{Align, Color, Gfx};
use crate::ui::parts::{self, ControlsParts};

pub const ACCENT: Color = Color::hex(0x3D8BFF, 1.0);
const TILE_TOP: Color = Color::hex(0x262A33, 0.84);
const TILE_BOTTOM: Color = Color::hex(0x15171D, 0.80);
const TILE_HOVER_TOP: Color = Color::hex(0x2C3240, 0.88);
const TILE_BORDER: Color = Color::hex(0xFFFFFF, 0.10);
const TEXT: Color = Color::hex(0xFFFFFF, 0.92);
const TEXT_DIM: Color = Color::hex(0xFFFFFF, 0.60);
const FIELD: Color = Color::hex(0x0E1015, 0.58);
const FIELD_BORDER: Color = Color::hex(0xFFFFFF, 0.18);
const SHADOW: Color = Color::hex(0x000000, 1.0);
const AMBER: Color = Color::hex(0xF5A524, 1.0);
pub const TAB_FONT: f32 = 16.0;
pub const SEARCH_FONT: f32 = 15.5;
const ALL_FONT: f32 = 15.0;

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
    pub label: &'a str,
    pub missing: bool,
}

#[derive(Debug, Clone, Default)]
pub struct ControlsVisual<'a> {
    pub block: RectF,
    pub tabs: Vec<&'a str>,
    pub active_tab: usize,
    pub hover_tab: Option<usize>,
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
    pub tiles: Vec<TileVisual<'a>>,
    pub controls: Option<ControlsVisual<'a>>,
    /// (page, pages, centre)
    pub page: Option<(usize, usize, PointF)>,
    pub grid: Option<GridVisual<'a>>,
    pub toast: Option<ToastVisual>,
    pub menu: Option<MenuVisual>,
    pub popover: Option<PopoverVisual>,
    /// Full name + details of the hovered or selected icon.
    pub caption: Option<CaptionVisual>,
    /// Work area (layout DIPs); captions are kept inside it.
    pub bounds: RectF,
}

#[derive(Debug, Clone, Default)]
pub struct CaptionVisual {
    pub name: String,
    pub detail: String,
    /// Top-centre of the caption pill (bottom-centre when `above`).
    pub anchor: PointF,
    pub above: bool,
    pub alpha: f32,
}

#[derive(Debug, Clone, Default)]
pub struct MenuRow {
    pub rect: RectF,
    pub label: String,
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
}

impl<'g> Painter<'g> {
    pub fn new(g: &'g Gfx, origin: PointF) -> Self {
        let base = Matrix3x2::translation(-origin.x, -origin.y);
        // SAFETY: setting a transform on our device context.
        unsafe { g.dc.SetTransform(&base) };
        Self { g, base }
    }

    pub fn set_local(&self, m: Matrix3x2) {
        // SAFETY: as above.
        unsafe { self.g.dc.SetTransform(&(m * self.base)) };
    }

    pub fn reset(&self) {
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

    /// Soft drop shadow made of a few expanding translucent layers (cheap, no effects).
    pub fn shadow(&self, r: &RectF, radius: f32, strength: f32) {
        for (grow, a) in [(1.0, 0.16), (3.5, 0.09), (7.0, 0.045), (11.0, 0.02)] {
            let s = RectF::new(
                r.x - grow,
                r.y - grow + 5.0,
                r.w + 2.0 * grow,
                r.h + 2.0 * grow,
            );
            self.fill_rrect(&s, radius + grow, SHADOW.alpha(a * strength));
        }
    }

    fn radial(&self, c: PointF, rx: f32, ry: f32, inner: Color) -> Option<ID2D1Brush> {
        let stops = [
            D2D1_GRADIENT_STOP {
                position: 0.0,
                color: inner.d2d(),
            },
            D2D1_GRADIENT_STOP {
                position: 1.0,
                color: inner.alpha(0.0).d2d(),
            },
        ];
        // SAFETY: brush creation on our device context.
        unsafe {
            let rt: &ID2D1RenderTarget = &self.g.dc;
            let coll = rt
                .CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)
                .ok()?;
            let props = D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES {
                center: v2(c.x, c.y),
                gradientOriginOffset: v2(0.0, 0.0),
                radiusX: rx,
                radiusY: ry,
            };
            self.g
                .dc
                .CreateRadialGradientBrush(&props, None, &coll)
                .ok()
                .and_then(|b| b.cast().ok())
        }
    }
}

pub fn draw_frame(g: &Gfx, f: &Frame) {
    let p = Painter::new(g, f.origin);
    if f.shading > 0.0 {
        draw_shading(&p, f);
    }
    if let Some(c) = &f.controls {
        draw_controls(&p, c);
    }
    if let Some((page, pages, at)) = f.page
        && pages > 1
    {
        draw_page_dots(
            &p,
            at,
            page,
            pages,
            f.controls.as_ref().map_or(1.0, |c| c.alpha),
        );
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

/// Size of a caption pill (for drawing and for sizing the window).
pub fn caption_rect(g: &Gfx, c: &CaptionVisual, bounds: &RectF) -> RectF {
    let nw = g.measure(&c.name, 13.0, DWRITE_FONT_WEIGHT_SEMI_BOLD);
    let dw = if c.detail.is_empty() {
        0.0
    } else {
        g.measure(&c.detail, 11.5, DWRITE_FONT_WEIGHT_NORMAL)
    };
    // At most 300 wide so it stays within the window margin reserved for it.
    let w = (nw.max(dw) + 26.0).min(300.0);
    let h = if c.detail.is_empty() { 28.0 } else { 44.0 };
    let y = if c.above { c.anchor.y - h } else { c.anchor.y };
    RectF::new(c.anchor.x - w / 2.0, y, w, h).clamp_into(&bounds.inflate(-6.0))
}

/// Hover caption: full name on top, group and launches below.
pub fn draw_caption(p: &Painter, c: &CaptionVisual, bounds: &RectF) {
    let a = c.alpha;
    if a <= 0.01 {
        return;
    }
    let r = caption_rect(p.g, c, bounds);
    p.shadow(&r, 10.0, 0.8 * a);
    p.fill_rrect(&r, 10.0, Color::hex(0x1A1D24, 0.97 * a));
    p.stroke_rrect(&r.inflate(-0.5), 10.0, Color::hex(0xFFFFFF, 0.12 * a), 1.0);
    let name_r = if c.detail.is_empty() {
        r
    } else {
        RectF::new(r.x, r.y + 4.0, r.w, 20.0)
    };
    p.text(
        &c.name,
        &RectF::new(name_r.x + 12.0, name_r.y, name_r.w - 24.0, name_r.h),
        13.0,
        DWRITE_FONT_WEIGHT_SEMI_BOLD,
        TEXT.alpha(a),
        Align::Center,
    );
    if !c.detail.is_empty() {
        p.text(
            &c.detail,
            &RectF::new(r.x + 12.0, r.y + 22.0, r.w - 24.0, 18.0),
            11.5,
            DWRITE_FONT_WEIGHT_NORMAL,
            TEXT_DIM.alpha(a),
            Align::Center,
        );
    }
}

/// Extremely faint light behind the fan (alpha ≤ 0.06). Static, never animated on its own.
fn draw_shading(p: &Painter, f: &Frame) {
    let d = f.direction_deg.to_radians();
    let c = PointF::new(
        f.node.x + d.cos() * f.reach * 0.55,
        f.node.y + d.sin() * f.reach * 0.55,
    );
    let r = f.reach * 0.95;
    if let Some(b) = p.radial(
        c,
        r * 1.15,
        r * 0.8,
        Color::hex(0x8DB8FF, 0.055 * f.shading),
    ) {
        p.fill_rrect_with(&RectF::centered(c, r * 2.4, r * 1.7), 0.0, &b);
    }
}

pub fn draw_node(p: &Painter, c: PointF, scale: f32, alpha: f32, hover: f32, drop: f32) {
    if alpha <= 0.003 {
        return;
    }
    let r = 26.0 * scale;
    // The halo fades more slowly than the node, so a dimmed (idle) node still has a dark edge
    // that separates it from bright wallpaper.
    let halo = alpha.sqrt();
    for (grow, a) in [(2.0, 0.22), (5.0, 0.12), (9.0, 0.05)] {
        p.fill_circle(
            PointF::new(c.x, c.y + 3.0),
            r + grow,
            SHADOW.alpha(a * halo),
        );
    }
    p.stroke_circle(c, r + 1.0, SHADOW.alpha(0.35 * halo), 1.5);
    p.fill_circle(c, r, Color::hex(0x23262C, 0.94 * alpha));
    if let Some(b) = p.radial(
        PointF::new(c.x, c.y - r * 0.45),
        r * 1.1,
        r * 0.8,
        Color::hex(0xFFFFFF, 0.07 * alpha),
    ) {
        // SAFETY: drawing with a freshly created brush.
        unsafe {
            let e = D2D1_ELLIPSE {
                point: v2(c.x, c.y),
                radiusX: r,
                radiusY: r,
            };
            p.g.dc.FillEllipse(&e, &b);
        }
    }
    p.stroke_circle(
        c,
        r - 0.5,
        Color::hex(0xFFFFFF, (0.13 + 0.12 * hover) * alpha),
        1.0,
    );
    let pitch = 4.6 * scale;
    for (dx, dy) in [(-1.0, -1.0), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)] {
        p.fill_circle(
            PointF::new(c.x + dx * pitch, c.y + dy * pitch),
            2.3 * scale,
            Color::hex(0xFFFFFF, 0.95 * alpha),
        );
    }
    if drop > 0.0 {
        p.stroke_circle(c, r + 5.0, ACCENT.alpha(0.95 * drop * alpha), 2.0);
        p.stroke_circle(c, r + 9.0, ACCENT.alpha(0.25 * drop * alpha), 3.0);
    }
}

pub fn tile_radius(size: f32) -> f32 {
    size * 0.17
}

pub fn draw_tile(p: &Painter, t: &TileVisual) {
    if t.opacity <= 0.004 {
        return;
    }
    let k = t.scale * (1.0 + 0.08 * t.hover);
    let c = v2(t.center.x, t.center.y);
    p.set_local(Matrix3x2::scale_around(k, k, c) * Matrix3x2::rotation_around(t.rotation_deg, c));
    let s = t.size;
    let r = RectF::centered(t.center, s, s);
    let radius = tile_radius(s);
    let o = t.opacity;
    p.shadow(&r, radius, o);
    if t.hover > 0.0 {
        for (grow, a, w) in [(1.5, 0.30, 2.0), (4.5, 0.13, 3.0), (8.5, 0.05, 4.0)] {
            p.stroke_rrect(
                &r.inflate(grow),
                radius + grow,
                ACCENT.alpha(a * t.hover * o),
                w,
            );
        }
    }
    let top = lerp_color(TILE_TOP, TILE_HOVER_TOP, t.hover);
    p.fill_rrect(&r, radius, top.alpha(o));
    // Darker lower half for a subtle vertical gradient without allocating a brush per tile.
    p.clip(
        &RectF::new(r.x - 1.0, r.y + s * 0.45, s + 2.0, s * 0.56),
        || {
            p.fill_rrect(&r, radius, TILE_BOTTOM.alpha(0.55 * o));
        },
    );
    let border = lerp_color(TILE_BORDER, ACCENT.alpha(0.95), t.hover);
    p.stroke_rrect(
        &r.inflate(-0.5),
        radius,
        border.alpha(o),
        1.0 + 0.5 * t.hover,
    );

    let icon = s * 0.54;
    let icon_r = RectF::new(t.center.x - icon / 2.0, r.y + s * 0.13, icon, icon);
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
    let font = (s * 0.155).clamp(11.0, 17.0);
    let label_r = RectF::new(
        r.x + 5.0,
        icon_r.bottom() + s * 0.02,
        s - 10.0,
        r.bottom() - icon_r.bottom() - s * 0.06,
    );
    p.text(
        t.label,
        &label_r,
        font,
        DWRITE_FONT_WEIGHT_SEMI_BOLD,
        TEXT.alpha(o),
        Align::Center,
    );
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

fn lerp_color(a: Color, b: Color, t: f32) -> Color {
    let l = |x: f32, y: f32| x + (y - x) * t;
    Color {
        r: l(a.r, b.r),
        g: l(a.g, b.g),
        b: l(a.b, b.b),
        a: l(a.a, b.a),
    }
}

/// Tab rects for the given labels (measured with the fonts used to draw them).
pub fn tab_layout(g: &Gfx, parts: &ControlsParts, tabs: &[&str], active: usize) -> Vec<RectF> {
    let widths: Vec<f32> = tabs
        .iter()
        .enumerate()
        .map(|(i, t)| {
            g.measure(
                t,
                TAB_FONT,
                if i == active {
                    DWRITE_FONT_WEIGHT_SEMI_BOLD
                } else {
                    DWRITE_FONT_WEIGHT_NORMAL
                },
            )
        })
        .collect();
    parts::tab_rects(parts.tabs_row, &widths)
}

pub fn draw_controls(p: &Painter, c: &ControlsVisual) {
    let a = c.alpha;
    if a <= 0.004 {
        return;
    }
    let parts = parts::controls_parts(c.block);
    // While searching, the tabs give way to the result count: search covers every shortcut.
    let tabs = if let Some(n) = c.search_results {
        let text = match n {
            0 => "No matches in all shortcuts".to_string(),
            1 => "1 result in all shortcuts".to_string(),
            n => format!("{n} results in all shortcuts"),
        };
        p.text(
            &text,
            &parts.tabs_row,
            TAB_FONT * 0.9,
            DWRITE_FONT_WEIGHT_NORMAL,
            TEXT_DIM.alpha(a),
            Align::Center,
        );
        Vec::new()
    } else {
        tab_layout(p.g, &parts, &c.tabs, c.active_tab)
    };
    for (i, (label, r)) in c.tabs.iter().zip(&tabs).enumerate() {
        let active = i == c.active_tab;
        let hot = c.hover_tab == Some(i) || c.focus_tab == Some(i);
        if active {
            p.fill_rrect(r, r.h / 2.0, Color::hex(0x10305F, 0.45 * a));
            p.stroke_rrect(&r.inflate(-0.6), r.h / 2.0, ACCENT.alpha(0.8 * a), 1.2);
        } else if hot {
            p.fill_rrect(r, r.h / 2.0, Color::hex(0xFFFFFF, 0.06 * a));
        }
        if c.focus_tab == Some(i) && !active {
            p.stroke_rrect(&r.inflate(-0.6), r.h / 2.0, ACCENT.alpha(0.6 * a), 1.0);
        }
        let weight = if active {
            DWRITE_FONT_WEIGHT_SEMI_BOLD
        } else {
            DWRITE_FONT_WEIGHT_NORMAL
        };
        let col = if active || hot {
            TEXT
        } else {
            Color::hex(0xFFFFFF, 0.80)
        };
        p.text(label, r, TAB_FONT, weight, col.alpha(a), Align::Center);
        if let Some(next) = tabs.get(i + 1) {
            let x = (r.right() + next.x) / 2.0;
            let cy = r.center().y;
            p.line(
                PointF::new(x, cy - 9.0),
                PointF::new(x, cy + 9.0),
                Color::hex(0xFFFFFF, 0.26 * a),
                1.0,
            );
        }
    }

    draw_search_field(
        p,
        &parts.search,
        &c.search_text,
        c.search_focused,
        c.caret,
        a,
    );

    // "All shortcuts · N" button
    let b = parts.all_button;
    let hot = c.all_hover || c.all_focused;
    p.fill_rrect(
        &b,
        b.h / 2.0,
        if hot {
            Color::hex(0x1A1E27, 0.75 * a)
        } else {
            FIELD.alpha(a)
        },
    );
    let border = if c.all_focused {
        ACCENT.alpha(0.75)
    } else if c.all_hover {
        Color::hex(0xFFFFFF, 0.3)
    } else {
        FIELD_BORDER
    };
    p.stroke_rrect(&b.inflate(-0.5), b.h / 2.0, border.alpha(a), 1.0);
    let label = format!("All shortcuts · {}", c.all_count);
    let tw = p.g.measure(&label, ALL_FONT, DWRITE_FONT_WEIGHT_NORMAL);
    let content = 14.0 + 12.0 + tw + 14.0 + 7.0;
    let x0 = b.center().x - content / 2.0;
    let gc = PointF::new(x0 + 7.0, b.center().y);
    for (dx, dy) in [(-1.0, -1.0), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)] {
        p.fill_circle(
            PointF::new(gc.x + dx * 3.6, gc.y + dy * 3.6),
            2.1,
            TEXT.alpha(a),
        );
    }
    let tr = RectF::new(x0 + 26.0, b.y, tw + 2.0, b.h);
    p.text(
        &label,
        &tr,
        ALL_FONT,
        DWRITE_FONT_WEIGHT_NORMAL,
        TEXT.alpha(a),
        Align::Leading,
    );
    let ch = PointF::new(tr.right() + 14.0, b.center().y);
    let col = Color::hex(0xFFFFFF, 0.85 * a);
    p.line(
        PointF::new(ch.x - 2.5, ch.y - 5.0),
        PointF::new(ch.x + 2.5, ch.y),
        col,
        1.6,
    );
    p.line(
        PointF::new(ch.x + 2.5, ch.y),
        PointF::new(ch.x - 2.5, ch.y + 5.0),
        col,
        1.6,
    );
}

/// Rounded search field with magnifier, placeholder/text and a solid (non-blinking) caret.
pub fn draw_search_field(
    p: &Painter,
    s: &RectF,
    text: &str,
    focused: bool,
    caret: Option<usize>,
    a: f32,
) {
    p.fill_rrect(s, s.h / 2.0, FIELD.alpha(a));
    let border = if focused {
        ACCENT.alpha(0.75)
    } else {
        FIELD_BORDER
    };
    p.stroke_rrect(&s.inflate(-0.5), s.h / 2.0, border.alpha(a), 1.0);
    let icon = Color::hex(0xFFFFFF, 0.85 * a);
    let mc = PointF::new(s.x + s.h * 0.56, s.center().y - 1.5);
    p.stroke_circle(mc, 7.0, icon, 1.7);
    p.line(
        PointF::new(mc.x + 5.2, mc.y + 5.2),
        PointF::new(mc.x + 10.0, mc.y + 10.0),
        icon,
        1.9,
    );
    let text_r = RectF::new(s.x + s.h * 1.04, s.y, s.w - s.h * 1.04 - 16.0, s.h);
    if text.is_empty() {
        p.text(
            "Search shortcuts…",
            &text_r,
            SEARCH_FONT,
            DWRITE_FONT_WEIGHT_NORMAL,
            TEXT_DIM.alpha(a),
            Align::Leading,
        );
    } else {
        p.text(
            text,
            &text_r,
            SEARCH_FONT,
            DWRITE_FONT_WEIGHT_NORMAL,
            TEXT.alpha(a),
            Align::Leading,
        );
    }
    if focused && let Some(pos) = caret {
        let before: String = text.chars().take(pos).collect();
        let x = (text_r.x + p.g.measure(&before, SEARCH_FONT, DWRITE_FONT_WEIGHT_NORMAL))
            .min(text_r.right());
        let cy = s.center().y;
        p.line(
            PointF::new(x + 0.5, cy - 10.0),
            PointF::new(x + 0.5, cy + 10.0),
            TEXT.alpha(a),
            1.2,
        );
    }
}

#[derive(Debug, Clone)]
pub struct GridVisual<'a> {
    pub layout: crate::layout::grid::GridLayout,
    /// Aligned with `layout.cells`.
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
    pub alpha: f32,
}

#[derive(Debug, Clone)]
pub struct GridCellVisual<'a> {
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
    p.fill_rrect(r, 22.0, Color::hex(0x171A21, 0.90 * a));
    p.stroke_rrect(&r.inflate(-0.5), 22.0, Color::hex(0xFFFFFF, 0.10 * a), 1.0);
}

/// Menus and popovers: nearly opaque so the fan behind never shows through their text.
pub fn menu_surface(p: &Painter, r: &RectF) {
    p.shadow(r, 16.0, 1.6);
    p.fill_rrect(r, 16.0, Color::hex(0x1A1D24, 0.985));
    p.stroke_rrect(&r.inflate(-0.5), 16.0, Color::hex(0xFFFFFF, 0.12), 1.0);
}

pub fn draw_grid(p: &Painter, g: &GridVisual) {
    let a = g.alpha;
    if a <= 0.004 {
        return;
    }
    let l = &g.layout;
    // Slight settle-in scale while appearing.
    let k = 0.97 + 0.03 * a;
    let c = l.panel.center();
    p.set_local(Matrix3x2::scale_around(k, k, v2(c.x, c.y)));
    panel_surface(p, &l.panel, a);
    let (search_r, _) = parts::grid_header(l.panel);
    draw_search_field(
        p,
        &search_r,
        &g.search_text,
        g.search_focused,
        Some(g.caret),
        a,
    );
    for (i, (label, r)) in g.chips.iter().zip(&g.chip_rects).enumerate() {
        let active = i == g.active_chip;
        if g.drop_chip == Some(i) {
            // Drop target: solid accent so it reads clearly while an icon is held over it.
            p.fill_rrect(&r.inflate(2.0), r.h / 2.0 + 2.0, ACCENT.alpha(0.9 * a));
        } else if active {
            p.fill_rrect(r, r.h / 2.0, Color::hex(0x10305F, 0.45 * a));
            p.stroke_rrect(&r.inflate(-0.6), r.h / 2.0, ACCENT.alpha(0.8 * a), 1.2);
        } else {
            let fill = if g.hover_chip == Some(i) { 0.10 } else { 0.05 };
            p.fill_rrect(r, r.h / 2.0, Color::hex(0xFFFFFF, fill * a));
        }
        let col = if active {
            TEXT
        } else {
            Color::hex(0xFFFFFF, 0.8)
        };
        p.text(
            label,
            r,
            TAB_FONT * 0.9,
            if active {
                DWRITE_FONT_WEIGHT_SEMI_BOLD
            } else {
                DWRITE_FONT_WEIGHT_NORMAL
            },
            col.alpha(a),
            Align::Center,
        );
    }
    // + chip: a round button with a plus sign.
    let pr = g.plus_rect;
    let fill = if g.plus_hover || g.drop_plus {
        0.14
    } else {
        0.06
    };
    p.fill_rrect(&pr, pr.h / 2.0, Color::hex(0xFFFFFF, fill * a));
    if g.drop_plus {
        p.stroke_rrect(&pr.inflate(2.0), pr.h / 2.0 + 2.0, ACCENT.alpha(a), 2.0);
    }
    let pc = pr.center();
    let plus_col = Color::hex(0xFFFFFF, 0.85 * a);
    p.line(
        PointF::new(pc.x - 6.0, pc.y),
        PointF::new(pc.x + 6.0, pc.y),
        plus_col,
        1.6,
    );
    p.line(
        PointF::new(pc.x, pc.y - 6.0),
        PointF::new(pc.x, pc.y + 6.0),
        plus_col,
        1.6,
    );
    if let Some(dr) = g.done_rect {
        if g.editing {
            let fa = if g.done_hover { 1.0 } else { 0.85 };
            p.fill_rrect(&dr, dr.h / 2.0, ACCENT.alpha(fa * a));
        } else {
            let fill = if g.done_hover { 0.14 } else { 0.06 };
            p.fill_rrect(&dr, dr.h / 2.0, Color::hex(0xFFFFFF, fill * a));
            p.stroke_rrect(
                &dr.inflate(-0.5),
                dr.h / 2.0,
                Color::hex(0xFFFFFF, 0.14 * a),
                1.0,
            );
        }
        p.text(
            if g.editing { "Done" } else { "Organize" },
            &dr,
            TAB_FONT * 0.9,
            DWRITE_FONT_WEIGHT_SEMI_BOLD,
            TEXT.alpha(a),
            Align::Center,
        );
    }
    let vp = l.viewport;
    p.clip(&vp.inflate(6.0), || {
        for (cell, r) in g.cells.iter().zip(&l.cells) {
            if r.bottom() < vp.y - 10.0 || r.y > vp.bottom() + 10.0 {
                continue;
            }
            let t = TileVisual {
                id: cell.id,
                center: r.center(),
                size: r.w,
                rotation_deg: cell.rotation_deg,
                scale: 1.0,
                opacity: a * cell.opacity,
                hover: cell.highlight,
                label: cell.label,
                missing: cell.missing,
            };
            draw_tile(p, &t);
            p.set_local(Matrix3x2::scale_around(k, k, v2(c.x, c.y)));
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
            label,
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
                TEXT.alpha(a),
                Align::Center,
            );
        }
    }
    if g.cells.is_empty() {
        p.text(
            "No shortcuts match",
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
        let tr = RectF::new(row.rect.x + 12.0, row.rect.y, row.rect.w - 40.0, row.rect.h);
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
    let x_at = |n: usize| {
        tr.x + p.g.measure(
            &v.text.chars().take(n).collect::<String>(),
            SEARCH_FONT,
            DWRITE_FONT_WEIGHT_NORMAL,
        )
    };
    if let Some((a, b)) = v.selection {
        let sel = RectF::new(x_at(a), f.y + 8.0, (x_at(b) - x_at(a)).max(1.0), f.h - 16.0);
        p.fill_rrect(&sel, 3.0, ACCENT.alpha(0.40));
    }
    p.text(
        &v.text,
        &tr,
        SEARCH_FONT,
        DWRITE_FONT_WEIGHT_NORMAL,
        TEXT,
        Align::Leading,
    );
    let cx = x_at(v.caret).min(tr.right());
    p.line(
        PointF::new(cx + 0.5, f.center().y - 10.0),
        PointF::new(cx + 0.5, f.center().y + 10.0),
        TEXT,
        1.2,
    );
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
        TEXT,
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
    p.fill_rrect(&r, r.h / 2.0, Color::hex(0x1A1D25, 0.94 * a));
    p.stroke_rrect(
        &r.inflate(-0.5),
        r.h / 2.0,
        Color::hex(0xFFFFFF, 0.12 * a),
        1.0,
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

/// Page indicator: the current page is a wider pill; with "1 / 2" text so more pages are obvious.
pub fn draw_page_dots(p: &Painter, at: PointF, page: usize, pages: usize, alpha: f32) {
    let pitch = 16.0;
    let x0 = at.x - pitch * (pages - 1) as f32 / 2.0;
    for i in 0..pages {
        let c = PointF::new(x0 + pitch * i as f32, at.y);
        if i == page {
            let pill = RectF::centered(c, 14.0, 7.0);
            p.fill_rrect(&pill, 3.5, Color::hex(0xFFFFFF, 0.9 * alpha));
        } else {
            p.fill_circle(c, 3.5, Color::hex(0xFFFFFF, 0.32 * alpha));
        }
    }
    let label = format!("{} / {}", page + 1, pages);
    let right = x0 + pitch * (pages - 1) as f32 + 14.0;
    p.text(
        &label,
        &RectF::new(right, at.y - 9.0, 60.0, 18.0),
        11.5,
        DWRITE_FONT_WEIGHT_NORMAL,
        TEXT_DIM.alpha(alpha),
        Align::Leading,
    );
}
