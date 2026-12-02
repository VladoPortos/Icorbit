//! Paints the settings window (opaque) using the shared Orbit style.

use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD,
};

use crate::layout::{PointF, RectF};
use crate::model::settings::Settings;
use crate::platform::gfx::{Align, Color, Gfx};
use crate::ui::draw::{ACCENT, Painter, draw_node};
use crate::ui::settings_view::{Kind, Part, SettingsView, TITLE_H, Tab, toggle_value, value_text};

const BG: Color = Color::hex(0x121619, 1.0);
const TEXT: Color = Color::hex(0xFFFFFF, 0.92);
const TEXT_DIM: Color = Color::hex(0xFFFFFF, 0.58);
const FIELD: Color = Color::hex(0x0E1015, 0.9);
const FIELD_BORDER: Color = Color::hex(0xFFFFFF, 0.16);
const AMBER: Color = Color::hex(0xF5A524, 1.0);

fn button(p: &Painter, rect: RectF, label: &str, hover: bool, accent: bool) {
    let fill = if accent {
        ACCENT.alpha(0.28)
    } else {
        Color::hex(0x252A34, if hover { 1.0 } else { 0.85 })
    };
    p.fill_rrect(&rect, rect.h / 2.0, fill);
    let border = if accent {
        ACCENT.alpha(0.8)
    } else {
        Color::hex(0xFFFFFF, if hover { 0.22 } else { 0.12 })
    };
    p.stroke_rrect(&rect.inflate(-0.5), rect.h / 2.0, border, 1.0);
    p.text(
        label,
        &rect,
        13.5,
        DWRITE_FONT_WEIGHT_NORMAL,
        TEXT,
        Align::Center,
    );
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
                Color::hex(0xFFFFFF, if on { 1.0 } else { 0.75 }),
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
            p.fill_rrect(&f, f.h / 2.0, FIELD);
            p.stroke_rrect(
                &f.inflate(-0.5),
                f.h / 2.0,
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
    Color::hex(0x3D8BFF, 1.0),
    Color::hex(0x8B7CF6, 1.0),
    Color::hex(0x34C3A0, 1.0),
    Color::hex(0xF5A524, 1.0),
    Color::hex(0xEF6F8E, 1.0),
    Color::hex(0x7FB2FF, 1.0),
];
/// Gold, silver, bronze for the top three.
const MEDALS: [Color; 3] = [
    Color::hex(0xF5C451, 1.0),
    Color::hex(0xC9D1DC, 1.0),
    Color::hex(0xD9905A, 1.0),
];

fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

fn card(p: &Painter, r: &RectF) {
    p.fill_rrect(r, 14.0, Color::hex(0x1B2028, 1.0));
    p.stroke_rrect(&r.inflate(-0.5), 14.0, Color::hex(0xFFFFFF, 0.08), 1.0);
}

/// Usage tab rows: summary cards, leaderboard entries, group share bar, notes.
fn draw_usage(p: &Painter, view: &SettingsView, i: usize, r: RectF) {
    let u = &view.usage;
    match &view.rows()[i].kind {
        Kind::UsageSummary => {
            let gap = 10.0;
            let w = (r.w - 2.0 * gap) / 3.0;
            let top_group = u.groups.first().map_or_else(
                || ("—".to_string(), String::from("no launches yet")),
                |(name, n)| {
                    let pct = (*n as f64 * 100.0 / u.total.max(1) as f64).round();
                    (name.clone(), format!("top group · {pct} %"))
                },
            );
            let cards = [
                (u.total.to_string(), "launches through Orbit".to_string()),
                (
                    format!("{} / {}", u.used, u.items),
                    "shortcuts used".to_string(),
                ),
                top_group,
            ];
            for (k, (big, small)) in cards.iter().enumerate() {
                let c = RectF::new(r.x + k as f32 * (w + gap), r.y + 6.0, w, r.h - 14.0);
                card(p, &c);
                p.text(
                    big,
                    &RectF::new(c.x + 16.0, c.y + 12.0, c.w - 24.0, 32.0),
                    24.0,
                    DWRITE_FONT_WEIGHT_SEMI_BOLD,
                    if k == 0 { ACCENT } else { TEXT },
                    Align::Leading,
                );
                p.text(
                    small,
                    &RectF::new(c.x + 16.0, c.y + 44.0, c.w - 24.0, 20.0),
                    12.0,
                    DWRITE_FONT_WEIGHT_NORMAL,
                    TEXT_DIM,
                    Align::Leading,
                );
            }
        }
        Kind::Leader(k) => {
            let Some(l) = u.leaders.get(*k) else { return };
            let max = u.leaders.first().map_or(1, |x| x.count).max(1);
            let cy = r.center().y;
            // Rank badge: medals for the podium, a plain number after that.
            let badge = PointF::new(r.x + 18.0, cy);
            match MEDALS.get(*k) {
                Some(m) => {
                    p.fill_circle(badge, 12.0, *m);
                    p.text(
                        &(k + 1).to_string(),
                        &RectF::centered(badge, 24.0, 24.0),
                        12.5,
                        DWRITE_FONT_WEIGHT_SEMI_BOLD,
                        Color::hex(0x1A1D22, 1.0),
                        Align::Center,
                    );
                }
                None => p.text(
                    &(k + 1).to_string(),
                    &RectF::centered(badge, 24.0, 24.0),
                    13.0,
                    DWRITE_FONT_WEIGHT_SEMI_BOLD,
                    TEXT_DIM,
                    Align::Center,
                ),
            }
            let icon = RectF::new(r.x + 40.0, cy - 15.0, 30.0, 30.0);
            if !p.bitmap(l.id, &icon, 1.0) {
                p.fill_rrect(&icon, 7.0, Color::hex(0x2A2F39, 1.0));
            }
            p.text(
                &l.name,
                &RectF::new(r.x + 80.0, cy - 11.0, 150.0, 22.0),
                14.0,
                DWRITE_FONT_WEIGHT_NORMAL,
                TEXT,
                Align::Leading,
            );
            let bar_x = r.x + 238.0;
            let bar_w = r.right() - 92.0 - bar_x;
            let track = RectF::new(bar_x, cy - 5.0, bar_w, 10.0);
            p.fill_rrect(&track, 5.0, Color::hex(0xFFFFFF, 0.05));
            let fw = (bar_w * l.count as f32 / max as f32).max(10.0);
            let col =
                MEDALS
                    .get(*k)
                    .copied()
                    .unwrap_or(ACCENT)
                    .alpha(if *k < 3 { 0.95 } else { 0.75 });
            p.fill_rrect(&RectF::new(bar_x, cy - 5.0, fw, 10.0), 5.0, col);
            let num = RectF::new(r.right() - 84.0, cy - 16.0, 84.0, 18.0);
            p.text(
                &l.count.to_string(),
                &num,
                14.5,
                DWRITE_FONT_WEIGHT_SEMI_BOLD,
                TEXT,
                Align::Trailing,
            );
            if let Some(t) = l.last_used {
                p.text(
                    &crate::ui::settings_view::ago(now_secs(), t),
                    &RectF::new(r.right() - 110.0, cy + 2.0, 110.0, 16.0),
                    11.0,
                    DWRITE_FONT_WEIGHT_NORMAL,
                    TEXT_DIM,
                    Align::Trailing,
                );
            }
        }
        Kind::GroupShare => {
            let bar = RectF::new(r.x, r.y + 10.0, r.w, 14.0);
            p.fill_rrect(&bar, 7.0, Color::hex(0xFFFFFF, 0.05));
            let total = u.total.max(1) as f32;
            p.clip(&bar, || {
                let mut x = bar.x;
                for (k, (_, n)) in u.groups.iter().enumerate() {
                    let w = bar.w * *n as f32 / total;
                    let seg = RectF::new(x, bar.y, (w - 2.0).max(1.0), bar.h);
                    p.fill_rrect(&seg, 3.0, PALETTE[k % PALETTE.len()]);
                    x += w;
                }
            });
            let mut x = r.x;
            let mut y = bar.bottom() + 14.0;
            for (k, (name, n)) in u.groups.iter().enumerate() {
                let pct = (*n as f32 * 100.0 / total).round();
                let label = format!("{name}  {n} · {pct} %");
                let w = label.chars().count() as f32 * 7.2 + 26.0;
                if x + w > r.right() {
                    x = r.x;
                    y += 22.0;
                }
                p.fill_circle(
                    PointF::new(x + 5.0, y + 9.0),
                    4.5,
                    PALETTE[k % PALETTE.len()],
                );
                p.text(
                    &label,
                    &RectF::new(x + 16.0, y, w, 18.0),
                    12.5,
                    DWRITE_FONT_WEIGHT_NORMAL,
                    TEXT_DIM,
                    Align::Leading,
                );
                x += w + 10.0;
            }
        }
        Kind::Note => {
            p.text(
                &view.rows()[i].label,
                &RectF::new(r.x + 14.0, r.y, r.w - 28.0, r.h),
                13.0,
                DWRITE_FONT_WEIGHT_NORMAL,
                TEXT_DIM,
                Align::Leading,
            );
        }
        _ => {}
    }
}

fn draw_label(p: &Painter, g: &Gfx, view: &SettingsView, i: usize, r: RectF) {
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
            p.text(
                &text,
                &tr,
                14.5,
                DWRITE_FONT_WEIGHT_NORMAL,
                TEXT,
                Align::Leading,
            );
            let before: String = text.chars().take(caret).collect();
            let cx = tr.x + g.measure(&before, 14.5, DWRITE_FONT_WEIGHT_NORMAL);
            p.line(
                PointF::new(cx, fr.center().y - 9.0),
                PointF::new(cx, fr.center().y + 9.0),
                TEXT,
                1.2,
            );
        }
    } else if let Some(h) = &row.hint {
        p.text(
            &row.label,
            &RectF::new(r.x + 14.0, r.y + 9.0, label_w, 22.0),
            14.5,
            DWRITE_FONT_WEIGHT_NORMAL,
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
            &RectF::new(r.x + 14.0, r.y + 30.0, label_w, 18.0),
            12.0,
            DWRITE_FONT_WEIGHT_NORMAL,
            col,
            Align::Leading,
        );
    } else {
        p.text(
            &row.label,
            &RectF::new(r.x + 14.0, r.y, label_w, r.h),
            14.5,
            DWRITE_FONT_WEIGHT_NORMAL,
            TEXT,
            Align::Leading,
        );
    }
}

/// Paints the whole settings client area (`size` in DIPs).
pub fn draw_settings(g: &Gfx, view: &SettingsView, s: &Settings, size: (f32, f32)) {
    let p = Painter::new(g, PointF::default());
    p.fill_rrect(&RectF::new(0.0, 0.0, size.0, size.1), 0.0, BG);
    let rects = view.row_rects();
    p.clip(
        &RectF::new(0.0, TITLE_H - 6.0, size.0, size.1 - TITLE_H + 6.0),
        || {
            for (i, (row, r)) in view.rows().iter().zip(&rects).enumerate() {
                if r.bottom() < TITLE_H - 6.0 || r.y > size.1 {
                    continue;
                }
                if row.kind == Kind::Header {
                    let hr = RectF::new(r.x + 2.0, r.y + 12.0, r.w, r.h - 12.0);
                    p.text(
                        &row.label.to_uppercase(),
                        &hr,
                        11.5,
                        DWRITE_FONT_WEIGHT_SEMI_BOLD,
                        Color::hex(0x8FA3C0, 0.9),
                        Align::Leading,
                    );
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
                        12.0,
                        Color::hex(0xFFFFFF, if focused { 0.05 } else { 0.03 }),
                    );
                }
                if focused {
                    p.stroke_rrect(&r.inflate(-1.5), 12.0, ACCENT.alpha(0.45), 1.0);
                }
                draw_label(&p, g, view, i, *r);
                draw_control(&p, view, s, i, hovered);
            }
        },
    );
    // Title band last so scrolled rows slide under it.
    p.fill_rrect(&RectF::new(0.0, 0.0, size.0, TITLE_H - 8.0), 0.0, BG);
    draw_node(&p, PointF::new(46.0, 36.0), 0.62, 1.0, 0.0, 0.0, None);
    p.text(
        "Orbit",
        &RectF::new(72.0, 14.0, 300.0, 26.0),
        20.0,
        DWRITE_FONT_WEIGHT_SEMI_BOLD,
        TEXT,
        Align::Leading,
    );
    p.text(
        "One holder. Every shortcut.",
        &RectF::new(72.0, 38.0, 300.0, 20.0),
        12.5,
        DWRITE_FONT_WEIGHT_NORMAL,
        TEXT_DIM,
        Align::Leading,
    );
    // Segmented tab strip.
    let tabs = view.tab_rects();
    if let (Some(first), Some(last)) = (tabs.first(), tabs.last()) {
        let strip = first.union(last);
        p.fill_rrect(&strip, strip.h / 2.0, Color::hex(0x1B2028, 1.0));
        p.stroke_rrect(
            &strip.inflate(-0.5),
            strip.h / 2.0,
            Color::hex(0xFFFFFF, 0.08),
            1.0,
        );
    }
    for (k, (t, r)) in Tab::ALL.iter().zip(&tabs).enumerate() {
        let active = view.tab() == *t;
        let seg = r.inflate(-3.0);
        if active {
            p.fill_rrect(&seg, seg.h / 2.0, ACCENT.alpha(0.22));
            p.stroke_rrect(&seg.inflate(-0.5), seg.h / 2.0, ACCENT.alpha(0.75), 1.0);
        } else if view.hover_tab == Some(k) {
            p.fill_rrect(&seg, seg.h / 2.0, Color::hex(0xFFFFFF, 0.06));
        }
        p.text(
            t.label(),
            r,
            13.5,
            if active {
                DWRITE_FONT_WEIGHT_SEMI_BOLD
            } else {
                DWRITE_FONT_WEIGHT_NORMAL
            },
            if active { TEXT } else { TEXT_DIM },
            Align::Center,
        );
    }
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
