//! Paints the settings window (opaque) using the shared Orbit style.

use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD,
};

use crate::layout::{PointF, RectF};
use crate::model::settings::Settings;
use crate::platform::gfx::{Align, Color, Gfx};
use crate::ui::draw::{ACCENT, INK, Painter, TEXT, TEXT_DIM, draw_node, edit_text};
use crate::ui::settings_view::{Kind, Part, SettingsView, TITLE_H, Tab, toggle_value, value_text};

const BG: Color = Color::hex(0x111823, 1.0);
const RAIL: Color = Color::hex(0x0B111C, 1.0);
const FIELD: Color = Color::hex(0x0B111C, 1.0);
const FIELD_BORDER: Color = Color::hex(0xFFFFFF, 0.16);
const AMBER: Color = Color::hex(0xF5A524, 1.0);

fn button(p: &Painter, rect: RectF, label: &str, hover: bool, accent: bool) {
    let fill = if accent {
        ACCENT.alpha(if hover { 1.0 } else { 0.88 })
    } else {
        Color::hex(if hover { 0x303E52 } else { 0x202B3C }, 1.0)
    };
    p.fill_rrect(&rect, 9.0, fill);
    if !accent {
        p.stroke_rrect(&rect.inflate(-0.5), 9.0, FIELD_BORDER, 1.0);
    }
    let color = if accent {
        INK
    } else if label == "Delete" {
        Color::hex(0xFFACA8, 1.0)
    } else {
        TEXT
    };
    p.text(
        label,
        &rect,
        13.5,
        DWRITE_FONT_WEIGHT_SEMI_BOLD,
        color,
        Align::Center,
    );
}

fn draw_settings_key(p: &Painter, r: RectF, shortcut: &str) {
    let keys: Vec<_> = shortcut
        .split('+')
        .map(|s| (s, p.g.measure(s, 13.0, DWRITE_FONT_WEIGHT_SEMI_BOLD) + 16.0))
        .collect();
    let w = keys.iter().map(|(_, w)| w + 6.0).sum::<f32>() - 6.0;
    if w > r.w {
        p.text(
            shortcut,
            &r,
            13.0,
            DWRITE_FONT_WEIGHT_SEMI_BOLD,
            TEXT,
            Align::Center,
        );
        return;
    }
    let mut x = r.right() - w;
    for (key, width) in keys {
        let cap = RectF::new(x, r.y + 2.0, width, r.h - 4.0);
        p.fill_rrect(&cap, 7.0, Color::hex(0x222F40, 1.0));
        p.stroke_rrect(&cap.inflate(-0.5), 7.0, FIELD_BORDER, 1.0);
        p.text(
            key,
            &cap,
            13.0,
            DWRITE_FONT_WEIGHT_SEMI_BOLD,
            TEXT,
            Align::Center,
        );
        x += width + 6.0;
    }
}

fn draw_control(p: &Painter, view: &SettingsView, s: &Settings, i: usize, hovered: bool) {
    let kind = &view.rows()[i].kind;
    let hot = |part: Part| view.hover == Some((i, part));
    match kind {
        Kind::Toggle(_) => {
            let Some(t) = view.part_rect(i, Part::Main) else {
                return;
            };
            let on = toggle_value(kind, s);
            p.fill_rrect(
                &t,
                t.h / 2.0,
                if on {
                    ACCENT
                } else {
                    Color::hex(0x2A2F39, 1.0)
                },
            );
            if !on {
                p.stroke_rrect(&t.inflate(-0.5), t.h / 2.0, Color::hex(0xFFFFFF, 0.18), 1.0);
            }
            let kx = if on {
                t.right() - t.h / 2.0
            } else {
                t.x + t.h / 2.0
            };
            p.fill_circle(
                PointF::new(kx, t.center().y),
                t.h / 2.0 - 4.0,
                if on { INK } else { TEXT_DIM },
            );
        }
        Kind::Stepper(_) => {
            let (Some(f), Some(m), Some(pl)) = (
                view.part_rect(i, Part::Main),
                view.part_rect(i, Part::Minus),
                view.part_rect(i, Part::Plus),
            ) else {
                return;
            };
            p.fill_rrect(&f, 10.0, FIELD);
            p.stroke_rrect(&f.inflate(-0.5), 10.0, FIELD_BORDER, 1.0);
            for (b, sign, h) in [(m, "−", hot(Part::Minus)), (pl, "+", hot(Part::Plus))] {
                if h {
                    p.fill_rrect(&b.inflate(-3.0), 8.0, Color::hex(0xFFFFFF, 0.08));
                }
                p.text(
                    sign,
                    &b,
                    17.0,
                    DWRITE_FONT_WEIGHT_NORMAL,
                    TEXT,
                    Align::Center,
                );
            }
            let vr = RectF::new(m.right(), f.y, pl.x - m.right(), f.h);
            p.text(
                &value_text(kind, s),
                &vr,
                14.0,
                DWRITE_FONT_WEIGHT_SEMI_BOLD,
                TEXT,
                Align::Center,
            );
        }
        Kind::Choice(_) => {
            // ‹ value › selector: reads as a set of options, not a one-off button.
            let (Some(f), Some(m), Some(pl)) = (
                view.part_rect(i, Part::Main),
                view.part_rect(i, Part::Minus),
                view.part_rect(i, Part::Plus),
            ) else {
                return;
            };
            p.fill_rrect(&f, 9.0, FIELD);
            p.stroke_rrect(
                &f.inflate(-0.5),
                9.0,
                Color::hex(0xFFFFFF, if hovered { 0.24 } else { 0.16 }),
                1.0,
            );
            for (b, dir, h) in [(m, -1.0f32, hot(Part::Minus)), (pl, 1.0, hot(Part::Plus))] {
                if h {
                    p.fill_rrect(&b.inflate(-3.0), b.h / 2.0, Color::hex(0xFFFFFF, 0.08));
                }
                let c = b.center();
                let col = Color::hex(0xFFFFFF, if h { 0.95 } else { 0.7 });
                p.line(
                    PointF::new(c.x - 2.5 * dir, c.y - 5.0),
                    PointF::new(c.x + 2.5 * dir, c.y),
                    col,
                    1.6,
                );
                p.line(
                    PointF::new(c.x + 2.5 * dir, c.y),
                    PointF::new(c.x - 2.5 * dir, c.y + 5.0),
                    col,
                    1.6,
                );
            }
            let vr = RectF::new(m.right(), f.y, pl.x - m.right(), f.h);
            p.text(
                &value_text(kind, s),
                &vr,
                13.5,
                DWRITE_FONT_WEIGHT_NORMAL,
                TEXT,
                Align::Center,
            );
        }
        Kind::Hotkey => {
            let Some(c) = view.part_rect(i, Part::Main) else {
                return;
            };
            let capturing = view.capturing();
            if !capturing && view.hotkey_error.is_none() {
                draw_settings_key(p, c, &value_text(kind, s));
                return;
            }
            p.fill_rrect(&c, 10.0, FIELD);
            p.stroke_rrect(
                &c.inflate(-0.5),
                10.0,
                if capturing {
                    ACCENT.alpha(0.85)
                } else if view.hotkey_error.is_some() {
                    AMBER.alpha(0.8)
                } else {
                    FIELD_BORDER
                },
                1.0,
            );
            let text = if capturing {
                "Press a shortcut…".to_string()
            } else {
                value_text(kind, s)
            };
            p.text(
                &text,
                &c,
                14.0,
                DWRITE_FONT_WEIGHT_SEMI_BOLD,
                if capturing { TEXT_DIM } else { TEXT },
                Align::Center,
            );
        }
        Kind::ResetUsage => {
            if let Some(c) = view.part_rect(i, Part::Main) {
                let label = view.button_label(&view.rows()[i].label).unwrap_or_default();
                let confirming = label != "Reset";
                button(p, c, &label, hot(Part::Main), confirming);
            }
        }
        Kind::RestoreDesktop => {
            if let Some(c) = view.part_rect(i, Part::Main) {
                button(p, c, "Restore all", hot(Part::Main), false);
            }
        }
        Kind::Backup => {
            if let (Some(a), Some(b)) = (
                view.part_rect(i, Part::Minus),
                view.part_rect(i, Part::Plus),
            ) {
                button(p, a, "Export…", hot(Part::Minus), false);
                button(p, b, "Import…", hot(Part::Plus), false);
            }
        }
        Kind::Group(_) => {
            if let (Some(a), Some(b)) = (
                view.part_rect(i, Part::Minus),
                view.part_rect(i, Part::Plus),
            ) {
                button(p, a, "Rename", hot(Part::Minus), false);
                button(p, b, "Delete", hot(Part::Plus), false);
            }
        }
        Kind::OpenDataFolder
        | Kind::CheckShortcuts
        | Kind::RestoreCopy(_)
        | Kind::LocateTarget(_) => {
            let label = match kind {
                Kind::CheckShortcuts => "Check shortcuts",
                Kind::RestoreCopy(_) => "Restore copy",
                Kind::LocateTarget(_) => "Locate\u{2026}",
                _ => "Open folder",
            };
            if let Some(c) = view.part_rect(i, Part::Main) {
                button(p, c, label, hot(Part::Main), false);
            }
        }
        Kind::AddGroup if !view.adding_group() => {
            if let Some(c) = view.part_rect(i, Part::Main) {
                button(p, c, "+  New group", hot(Part::Main), true);
            }
        }
        Kind::AddGroup
        | Kind::Header
        | Kind::UsageSummary
        | Kind::Leader(_)
        | Kind::GroupShare
        | Kind::Note => {}
    }
}

/// Colours for groups in the usage chart.
const PALETTE: [Color; 6] = [
    ACCENT,
    Color::hex(0x8B7CF6, 1.0),
    Color::hex(0xFFB974, 1.0),
    Color::hex(0xF5A524, 1.0),
    Color::hex(0xEF6F8E, 1.0),
    Color::hex(0x7FB2FF, 1.0),
];
fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

/// A shared baseline makes the usage bars directly comparable across apps.
fn draw_usage(p: &Painter, view: &SettingsView, i: usize, r: RectF) {
    let u = &view.usage;
    let cy = r.center().y;
    match view.rows()[i].kind {
        Kind::UsageSummary => {
            let count = if u.total == 1 {
                "1 launch".to_owned()
            } else {
                format!("{} launches", u.total)
            };
            p.text(
                &count,
                &r,
                24.0,
                DWRITE_FONT_WEIGHT_SEMI_BOLD,
                ACCENT,
                Align::Leading,
            );
            p.text(
                &format!("{} of {} shortcuts used", u.used, u.items),
                &r,
                14.0,
                DWRITE_FONT_WEIGHT_NORMAL,
                TEXT,
                Align::Trailing,
            );
        }
        Kind::GroupShare => {
            let total = u.total.max(1) as f32;
            // Each legend row reserves three equal columns. Draw the distribution only once.
            let first = (i - 1) * 3;
            if first == 0 {
                let mut x = r.x;
                for (k, (_, n)) in u.groups.iter().enumerate() {
                    let w = r.w * (*n as f32 / total);
                    p.fill_rrect(
                        &RectF::new(x, r.y, w.min((w - 2.0).max(1.0)), 10.0),
                        3.0,
                        PALETTE[k % PALETTE.len()],
                    );
                    x += w;
                }
            }
            let col = r.w / 3.0;
            let y = r.y + if first == 0 { 31.0 } else { 17.0 };
            for (j, (name, n)) in u.groups.iter().skip(first).take(3).enumerate() {
                let x = r.x + j as f32 * col;
                p.fill_circle(
                    PointF::new(x + 5.0, y),
                    4.0,
                    PALETTE[(first + j) % PALETTE.len()],
                );
                let text = format!("{name}  {n} · {:.0}%", *n as f32 * 100.0 / total);
                p.text(
                    &text,
                    &RectF::new(x + 16.0, y - 10.0, col - 21.0, 20.0),
                    12.5,
                    DWRITE_FONT_WEIGHT_NORMAL,
                    TEXT_DIM,
                    Align::Leading,
                );
            }
        }
        Kind::Leader(k) => {
            let Some(l) = u.leaders.get(k) else {
                return;
            };
            let max = u.leaders[0].count.max(1);
            let rank = RectF::new(r.x, r.y, 20.0, r.h);
            p.text(
                &(k + 1).to_string(),
                &rank,
                12.5,
                DWRITE_FONT_WEIGHT_NORMAL,
                TEXT_DIM,
                Align::Center,
            );
            let icon = RectF::new(r.x + 30.0, cy - 13.0, 26.0, 26.0);
            if !p.bitmap(l.id, &icon, 1.0) {
                p.glyph(0xE71D, icon.center(), 16.0, TEXT_DIM);
            }
            let w = (r.w * 0.36).min(205.0);
            p.text(
                &l.name,
                &RectF::new(r.x + 68.0, r.y, w - 8.0, r.h),
                13.5,
                DWRITE_FONT_WEIGHT_NORMAL,
                TEXT,
                Align::Leading,
            );
            let track = RectF::new(r.x + 68.0 + w, cy - 3.5, (r.w - w - 193.0).max(0.0), 7.0);
            p.fill_rrect(&track, 3.5, Color::hex(0x263344, 1.0));
            let fill = RectF {
                w: track.w * l.count as f32 / max as f32,
                ..track
            };
            p.fill_rrect(&fill, 3.5, ACCENT.alpha(if k == 0 { 1.0 } else { 0.7 }));
            p.text(
                &l.count.to_string(),
                &RectF::new(track.right() + 4.0, r.y, 39.0, r.h),
                14.0,
                DWRITE_FONT_WEIGHT_SEMI_BOLD,
                TEXT,
                Align::Trailing,
            );
            if let Some(t) = l.last_used {
                p.text(
                    &crate::ui::settings_view::ago(now_secs(), t),
                    &RectF::new(r.right() - 80.0, r.y, 80.0, r.h),
                    12.0,
                    DWRITE_FONT_WEIGHT_NORMAL,
                    TEXT_DIM,
                    Align::Trailing,
                );
            }
        }
        Kind::Note => {
            p.text(
                &view.rows()[i].label,
                &r,
                13.0,
                DWRITE_FONT_WEIGHT_NORMAL,
                TEXT_DIM,
                Align::Leading,
            );
        }
        _ => {}
    }
}

fn draw_label(p: &Painter, view: &SettingsView, i: usize, r: RectF) {
    let row = &view.rows()[i];
    let label_w = view.label_width(i);
    let editing_this = match &row.kind {
        Kind::Group(gid) => view.editing_id() == Some(gid),
        Kind::AddGroup => view.adding_group(),
        _ => false,
    };
    if editing_this {
        if let (Some(fr), Some((text, caret))) =
            (view.part_rect(i, Part::Main), view.editing_text())
        {
            p.fill_rrect(&fr, 8.0, FIELD);
            p.stroke_rrect(&fr.inflate(-0.5), 8.0, ACCENT.alpha(0.75), 1.0);
            let tr = RectF::new(fr.x + 10.0, fr.y, fr.w - 20.0, fr.h);
            edit_text(
                p,
                tr,
                &text,
                Some(caret),
                view.editing_selection(),
                14.5,
                1.0,
            );
        }
    } else if let Some(h) = &row.hint {
        p.text(
            &row.label,
            &RectF::new(r.x + 14.0, r.y + 11.0, label_w, 22.0),
            14.5,
            DWRITE_FONT_WEIGHT_SEMI_BOLD,
            TEXT,
            Align::Leading,
        );
        // A shortcut conflict replaces the hint, in amber, instead of crowding the row.
        let (hint, col) = match (&row.kind, &view.hotkey_error) {
            (Kind::Hotkey, Some(err)) => (err, AMBER),
            _ => (h, TEXT_DIM),
        };
        p.text(
            hint,
            &RectF::new(r.x + 14.0, r.y + 33.0, label_w, 19.0),
            12.5,
            DWRITE_FONT_WEIGHT_NORMAL,
            col,
            Align::Leading,
        );
    } else {
        p.text(
            &row.label,
            &RectF::new(r.x + 14.0, r.y, label_w, r.h),
            14.5,
            DWRITE_FONT_WEIGHT_SEMI_BOLD,
            TEXT,
            Align::Leading,
        );
    }
}

/// The same orbital motif as the launcher button, drawn at display DPI.
/// The diagram stays below the navigation and disappears on short displays.
fn orbital_detail(p: &Painter, sidebar: f32, h: f32) {
    if h < 485.0 || sidebar < 90.0 {
        return;
    }
    let c = PointF::new(21.0, h + 25.0);
    let at = |r: f32, angle: f32| {
        let (s, k) = angle.to_radians().sin_cos();
        PointF::new(c.x + k * r, c.y - s * r)
    };
    p.clip(&RectF::new(0.0, 320.0, sidebar, h - 320.0), || {
        p.glow(c, 226.0, 222.0, ACCENT.alpha(0.17));
        for (r, angle, size, col) in [
            (78.0, 44.0, 4.0, ACCENT),
            (113.0, 83.0, 3.0, TEXT),
            (152.0, 29.0, 5.0, ACCENT),
            (208.0, 66.0, 3.0, TEXT_DIM),
        ] {
            p.stroke_circle(c, r, ACCENT.alpha(0.19), 1.0);
            let dot = at(r, angle);
            p.glow(dot, size * 4.0, size * 4.0, col.alpha(0.18));
            p.fill_circle(dot, size, col);
        }
        p.fill_circle(c, 51.0, ACCENT.alpha(0.12));
        p.stroke_circle(c, 51.0, ACCENT.alpha(0.54), 1.0);
    });
}

fn navigation(p: &Painter, view: &SettingsView, size: (f32, f32)) {
    let w = view.sidebar();
    let compact = w < 90.0;
    p.fill_rrect(&RectF::new(0.0, 0.0, w, size.1), 0.0, RAIL);
    orbital_detail(p, w, size.1);
    draw_node(
        p,
        PointF::new(if compact { w / 2.0 } else { 40.0 }, 43.0),
        0.69,
        1.0,
        0.0,
        0.0,
        None,
    );
    if !compact {
        p.text(
            "Orbit",
            &RectF::new(70.0, 24.0, w - 74.0, 36.0),
            24.0,
            DWRITE_FONT_WEIGHT_SEMI_BOLD,
            TEXT,
            Align::Leading,
        );
    }
    for (i, (tab, r)) in Tab::ALL.iter().zip(view.tab_rects()).enumerate() {
        let active = *tab == view.tab();
        let symbol = match tab {
            Tab::General => 0xE713,
            Tab::Desktop => 0xE7F4,
            Tab::Groups => 0xE8B7,
            Tab::Usage => 0xE9D2,
            Tab::Data => 0xE74E,
        };
        if active {
            p.fill_rrect(&r, 10.0, ACCENT.alpha(0.135));
        } else if view.hover_tab == Some(i) {
            p.fill_rrect(&r, 10.0, TEXT.alpha(0.065));
        }
        let color = if active { ACCENT } else { TEXT_DIM };
        let icon = PointF::new(
            if compact { r.center().x } else { r.x + 24.0 },
            r.center().y,
        );
        p.glyph(symbol, icon, 17.0, color);
        if !compact {
            p.text(
                tab.label(),
                &RectF::new(r.x + 46.0, r.y, r.w - 52.0, r.h),
                14.5,
                DWRITE_FONT_WEIGHT_SEMI_BOLD,
                color,
                Align::Leading,
            );
        }
    }
    let title = RectF::new(
        w + super::settings_view::PAD,
        20.0,
        size.0 - w - 2.0 * super::settings_view::PAD,
        36.0,
    );
    p.fill_rrect(&RectF::new(w, 0.0, size.0 - w, TITLE_H), 0.0, BG);
    p.text(
        view.tab().label(),
        &title,
        26.0,
        DWRITE_FONT_WEIGHT_SEMI_BOLD,
        TEXT,
        Align::Leading,
    );
    let description = match view.tab() {
        Tab::General => "Choose how Orbit opens, arranges shortcuts and fades away.",
        Tab::Desktop => "Control when Orbit and your desktop icons are visible.",
        Tab::Groups => "Organize shortcuts into tabs that appear in the fan.",
        Tab::Usage => "Launches through Orbit, stored only on this device.",
        Tab::Data => "Back up your collection and repair missing shortcuts.",
    };
    p.text(
        description,
        &RectF::new(title.x, 57.0, title.w, 21.0),
        13.5,
        DWRITE_FONT_WEIGHT_NORMAL,
        TEXT_DIM,
        Align::Leading,
    );
}

/// Paints the whole settings client area (size in DIPs).
pub fn draw_settings(g: &Gfx, view: &SettingsView, s: &Settings, size: (f32, f32)) {
    let p = Painter::new(g, PointF::default());
    p.fill_rrect(&RectF::new(0.0, 0.0, size.0, size.1), 0.0, BG);
    let rects = view.row_rects();
    let w = view.sidebar();
    p.clip(
        &RectF::new(w, TITLE_H, size.0 - w, size.1 - TITLE_H),
        || {
            for (i, (row, r)) in view.rows().iter().zip(&rects).enumerate() {
                if r.bottom() < TITLE_H || r.y > size.1 {
                    continue;
                }
                if row.kind == Kind::Header {
                    p.text(
                        &row.label,
                        r,
                        14.0,
                        DWRITE_FONT_WEIGHT_SEMI_BOLD,
                        ACCENT,
                        Align::Leading,
                    );
                    if view.tab() == Tab::Usage {
                        p.text(
                            "Last used",
                            r,
                            12.0,
                            DWRITE_FONT_WEIGHT_NORMAL,
                            TEXT_DIM,
                            Align::Trailing,
                        );
                    }
                    continue;
                }
                if matches!(
                    row.kind,
                    Kind::UsageSummary | Kind::Leader(_) | Kind::GroupShare | Kind::Note
                ) {
                    draw_usage(&p, view, i, *r);
                    continue;
                }
                let focused = view.keyboard && view.focused() == i;
                let hovered = view.hover.is_some_and(|(h, _)| h == i);
                if focused || hovered {
                    p.fill_rrect(
                        &r.inflate(-1.0),
                        10.0,
                        TEXT.alpha(if focused { 0.06 } else { 0.04 }),
                    );
                }
                if focused {
                    p.stroke_rrect(&r.inflate(-1.5), 10.0, ACCENT.alpha(0.9), 1.25);
                }
                if i > 0 && view.rows()[i - 1].kind != Kind::Header {
                    p.line(
                        PointF::new(r.x + 14.0, r.y),
                        PointF::new(r.right() - 12.0, r.y),
                        TEXT.alpha(0.085),
                        1.0,
                    );
                }
                draw_label(&p, view, i, *r);
                draw_control(&p, view, s, i, hovered);
            }
        },
    );
    navigation(&p, view, size);
    let content = view.content_height();
    if content > size.1 {
        let vh = size.1 - TITLE_H;
        let th = (vh * vh / (content - TITLE_H)).max(30.0);
        let ty = TITLE_H + (vh - th) * (view.scroll / (content - size.1)).clamp(0.0, 1.0);
        p.fill_rrect(
            &RectF::new(size.0 - 7.0, ty, 3.0, th),
            1.5,
            Color::hex(0xFFFFFF, 0.25),
        );
    }
}
