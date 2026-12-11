//! `orbit.exe --preview out.png [--bg image] [--count N] [--view ..]`: renders the open launcher with real
//! local shortcuts over the desktop wallpaper, for visual comparison with the reference.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::Context;
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::Direct2D::D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC;
use windows::Win32::UI::WindowsAndMessaging::{
    SPI_GETDESKWALLPAPER, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SystemParametersInfoW,
};

use std::rc::Rc;

use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD,
};

use crate::anim::Motion;
use crate::layout::placement::{MonitorInfo, resolve};
use crate::layout::{PointF, RectF};
use crate::model::classify;
use crate::model::item::{Item, ItemId, Usage};
use crate::model::settings::FanDirection;
use crate::model::store::Collection;
use crate::platform::gfx::{Color, Gfx};
use crate::platform::{icons, shortcut};
use crate::ui::draw::{self, Painter};
use crate::ui::scene::{Measure, Scene, SceneEnv};

pub struct PreviewArgs {
    pub out: PathBuf,
    pub bg: Option<PathBuf>,
    pub count: usize,
    /// `fan` (default), `grid`, or `search=<text>`.
    pub view: Option<String>,
    /// Output size in pixels.
    pub size: (u32, u32),
    /// Display scale (1.0 = 96 DPI).
    pub scale: f32,
    /// Node position relative to the work area (0..1), default bottom-centre.
    pub node_rel: Option<(f32, f32)>,
    /// Locked fan direction (`up`, `down`, `left`, `right`); automatic when absent.
    pub dir: Option<String>,
}

impl PreviewArgs {
    /// Parses `--preview <out> [--bg <img>] [--count N] [--view fan|grid|search=<q>]`.
    pub fn parse(args: &[String]) -> Option<PreviewArgs> {
        let pos = args.iter().position(|a| a == "--preview")?;
        let out = PathBuf::from(args.get(pos + 1)?);
        let value = |flag: &str| {
            args.iter()
                .position(|a| a == flag)
                .and_then(|i| args.get(i + 1))
        };
        Some(PreviewArgs {
            out,
            bg: value("--bg").map(PathBuf::from),
            count: value("--count").and_then(|c| c.parse().ok()).unwrap_or(10),
            view: value("--view").cloned(),
            size: value("--size")
                .and_then(|v| v.split_once('x'))
                .and_then(|(a, b)| Some((a.parse().ok()?, b.parse().ok()?)))
                .unwrap_or((1920, 1080)),
            scale: value("--scale").and_then(|v| v.parse().ok()).unwrap_or(1.0),
            node_rel: value("--node-rel")
                .and_then(|v| v.split_once(','))
                .and_then(|(a, b)| Some((a.parse().ok()?, b.parse().ok()?))),
            dir: value("--dir").cloned(),
        })
    }
}

const PREFERRED: &[&str] = &[
    "blender",
    "codex",
    "unity hub",
    "obsidian",
    "claude",
    "obs studio",
    "kicad",
    "krita",
    "audacity",
    "steam",
    "visual studio code",
    "gimp",
    "firefox",
    "chrome",
];
const SKIP: &[&str] = &[
    "uninstall",
    "help",
    "readme",
    "documentation",
    "website",
    "manual",
    "release notes",
    "license",
    "safe mode",
    "debug",
];

fn start_menu_links() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if let Ok(pd) = std::env::var("ProgramData") {
        roots.push(PathBuf::from(pd).join(r"Microsoft\Windows\Start Menu\Programs"));
    }
    if let Some(ad) = dirs::config_dir() {
        roots.push(ad.join(r"Microsoft\Windows\Start Menu\Programs"));
    }
    let mut out = Vec::new();
    let mut stack = roots;
    while let Some(dir) = stack.pop() {
        let Ok(rd) = fs::read_dir(&dir) else { continue };
        for e in rd.filter_map(Result::ok) {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("lnk")) {
                let stem = p
                    .file_stem()
                    .map(|s| s.to_string_lossy().to_lowercase())
                    .unwrap_or_default();
                if !SKIP.iter().any(|s| stem.contains(s)) {
                    out.push(p);
                }
            }
        }
    }
    out.sort();
    out
}

/// Real local shortcuts, preferring apps that appear in the reference image.
fn demo_links(n: usize) -> Vec<PathBuf> {
    let all = start_menu_links();
    let stem = |p: &Path| {
        p.file_stem()
            .map(|s| s.to_string_lossy().to_lowercase())
            .unwrap_or_default()
    };
    let alive = |p: &Path| match shortcut::read_dropped(p).map(|i| i.target) {
        Ok(crate::model::item::Target::Shortcut {
            resolved: Some(t), ..
        }) => t.exists(),
        _ => false,
    };
    let all: Vec<PathBuf> = all.into_iter().filter(|p| alive(p)).collect();
    let mut picked: Vec<PathBuf> = Vec::new();
    for want in PREFERRED {
        let best = all
            .iter()
            .filter(|p| stem(p).starts_with(want) && !picked.contains(p))
            .min_by_key(|p| stem(p).len());
        if let Some(p) = best {
            picked.push(p.clone());
        }
    }
    for p in &all {
        if picked.len() >= n {
            break;
        }
        let s = stem(p);
        if !picked.contains(p) && !picked.iter().any(|q| stem(q) == s) {
            picked.push(p.clone());
        }
    }
    picked.truncate(n);
    picked
}

fn wallpaper() -> Option<PathBuf> {
    let mut buf = [0u16; 520];
    // SAFETY: SPI_GETDESKWALLPAPER writes at most buf.len() chars.
    unsafe {
        SystemParametersInfoW(
            SPI_GETDESKWALLPAPER,
            buf.len() as u32,
            Some(buf.as_mut_ptr().cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
        .ok()?;
    }
    let end = buf.iter().position(|&c| c == 0).unwrap_or(0);
    let p = PathBuf::from(String::from_utf16_lossy(&buf[..end]));
    p.exists().then_some(p)
}

fn preview_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

/// `--view settings=<tab>`: the settings window on one tab (general, desktop, groups, usage,
/// data), sized like the real window.
fn settings_png(
    gfx: &mut Gfx,
    coll: &Collection,
    tab: &str,
    k: f32,
    out: &std::path::Path,
) -> anyhow::Result<()> {
    use crate::ui::settings_view::{SettingsView, Tab, WIDTH};
    let mut view = SettingsView::new(coll);
    // `settings=<tab>:focus` shows the keyboard focus ring on the first row.
    let (tab, focus) = match tab.strip_suffix(":focus") {
        Some(t) => (t, true),
        None => (tab, false),
    };
    view.keyboard = focus;
    if let Some(i) = Tab::ALL
        .iter()
        .position(|t| t.label().eq_ignore_ascii_case(tab))
    {
        view.set_tab(i);
    }
    let h = view
        .max_content_height()
        .min(crate::ui::settings_view::MAX_HEIGHT);
    let size = (WIDTH, h);
    let settings = coll.settings.clone();
    gfx.render_to_png((WIDTH * k) as u32, (h * k) as u32, 96.0 * k, out, |g| {
        crate::ui::settings_draw::draw_settings(g, &view, &settings, size)
    })
}

pub fn run(args: &PreviewArgs) -> anyhow::Result<()> {
    let (w, h) = args.size;
    let k = args.scale.max(0.5);
    let mut gfx = Gfx::new().context("graphics init")?;
    let links = demo_links(args.count);
    let mut coll = Collection::default();
    for (i, lnk) in links.iter().enumerate() {
        let id = ItemId(i as u64 + 1);
        match shortcut::read_dropped(lnk) {
            Ok(it) => {
                if let Ok((iw, ih, px)) = icons::extract(&it.icon, 256) {
                    let _ = gfx.upload_icon(id, iw, ih, &px);
                }
                coll.items.push(Item {
                    id,
                    name: it.name,
                    group: classify::classify(&it.meta),
                    target: it.target,
                    icon: it.icon,
                    custom_icon: None,
                    pinned_slot: None,
                    usage: Usage {
                        // A plausible spread for the usage leaderboard.
                        count: (60 / (i + 1) + 3) as u64,
                        last_used: Some(preview_now() - (i as i64 * 7 + 1) * 3600),
                    },
                    added_seq: id.0,
                    origin: None,
                    path_is_dir: None,
                    missing: false,
                });
            }
            Err(e) => log::warn!("preview: {}: {e:#}", lnk.display()),
        }
    }
    if let Some(tab) = args
        .view
        .as_deref()
        .and_then(|v| v.strip_prefix("settings"))
    {
        return settings_png(&mut gfx, &coll, tab.trim_start_matches('='), k, &args.out);
    }
    // Layout space is DIPs: the work area excludes a 48 DIP taskbar.
    let work = RectF::new(0.0, 0.0, w as f32 / k, h as f32 / k - 48.0);
    let mon = MonitorInfo {
        id: "preview".into(),
        work,
        dpi: 96,
        primary: true,
    };
    let placement = args
        .node_rel
        .map(|rel| crate::layout::placement::NodePlacement {
            monitor_id: "preview".into(),
            rel,
        });
    let (_, node) = resolve(placement.as_ref(), &[mon]);
    let gref: &Gfx = &gfx;
    let gptr: *const Gfx = gref;
    let measure: Measure = Rc::new(move |t: &str, bold: bool| {
        // SAFETY: `gfx` outlives the scene within this function; single thread.
        let g = unsafe { &*gptr };
        g.measure(
            t,
            draw::TAB_FONT,
            if bold {
                DWRITE_FONT_WEIGHT_SEMI_BOLD
            } else {
                DWRITE_FONT_WEIGHT_NORMAL
            },
        )
    });
    let mut scene = Scene::new(SceneEnv {
        work_area: work,
        node,
        motion: Motion::Full,
        measure: Some(measure),
    });
    scene.refresh_from(&coll);
    let t = 5000.0;
    let dir = match args.dir.as_deref() {
        Some("up") => FanDirection::Up,
        Some("down") => FanDirection::Down,
        Some("left") => FanDirection::Left,
        Some("right") => FanDirection::Right,
        _ => FanDirection::Auto,
    };
    scene.set_fan_direction(dir, 0.0);
    if !matches!(args.view.as_deref(), Some("toast" | "idle")) {
        scene.open(&coll, 0.0, false);
        scene.tick(t);
    }
    match args.view.as_deref() {
        Some("toast") => {
            let ids: Vec<ItemId> = coll.items.iter().take(3).map(|i| i.id).collect();
            scene.drag_enter(t);
            scene.show_toast("Added 3 shortcuts · Already in Orbit: Steam".into(), ids, t);
            scene.tick(t + 1000.0);
        }
        Some("idle") => {
            scene.set_idle_ms(1000.0);
            scene.set_idle_alpha(0.5, 0.0);
            scene.tick(2000.0);
            scene.tick(t + 1000.0);
        }
        Some("nodemenu") => {
            scene.on_mouse_move(node, t);
            scene.open_node_menu(
                node,
                crate::ui::scene::NodeMenuState {
                    fan_direction: dir,
                    autostart: true,
                    hide_desktop_icons: false,
                    reveal_area: false,
                },
            );
            scene.tick(t + 1000.0);
        }
        Some("edit") => {
            // All shortcuts in edit mode with the third icon dragged onto the second chip.
            scene.show_grid(t, &coll);
            scene.tick(t + 1000.0);
            let t2 = t + 1000.0;
            if let Some(&id) = scene.grid_ids().get(2)
                && let Some(r) = scene.grid_cell_rect(id)
            {
                scene.on_mouse_down(r.center(), t2);
                scene.tick(t2 + crate::ui::scene::LONG_PRESS_MS + 1.0);
                if let Some(chip) = scene.grid_chip_rects().get(2) {
                    let to = PointF::new(chip.center().x + 6.0, chip.center().y + 10.0);
                    scene.on_mouse_move(to, t2 + 600.0);
                }
            }
            scene.tick(t + 1000.0);
        }
        Some("recent") => {
            scene.on_key(
                crate::ui::scene::Key::Letter('R'),
                crate::ui::scene::Mods {
                    ctrl: true,
                    ..Default::default()
                },
                t,
                &coll,
            );
            scene.tick(t + 1000.0);
        }
        Some("grid") => {
            scene.show_grid(t, &coll);
            scene.tick(t + 1000.0);
        }
        Some(v @ ("menu" | "rename" | "category")) => {
            let ids = scene.visible_ids();
            let id = *ids
                .get(1)
                .or_else(|| ids.first())
                .context("menu preview requires a shortcut")?;
            let at = scene.tile_center(id, t).unwrap_or(node);
            scene.open_menu(id, at, &coll);
            let m = crate::ui::scene::Mods::default();
            let key = |s: &mut Scene, k| {
                s.on_key(k, m, t, &coll);
            };
            match v {
                "rename" => {
                    key(&mut scene, crate::ui::scene::Key::Home);
                    for _ in 0..2 {
                        key(&mut scene, crate::ui::scene::Key::Down);
                    }
                    key(&mut scene, crate::ui::scene::Key::Enter);
                }
                "category" => {
                    key(&mut scene, crate::ui::scene::Key::Home);
                    for _ in 0..4 {
                        key(&mut scene, crate::ui::scene::Key::Down);
                    }
                    key(&mut scene, crate::ui::scene::Key::Right);
                }
                _ => key(&mut scene, crate::ui::scene::Key::Down),
            }
            scene.tick(t + 1000.0);
        }
        Some(v) if v.starts_with("search=") => {
            for ch in v["search=".len()..].chars() {
                scene.on_char(ch, t, &coll);
            }
            scene.tick(t + 1000.0);
        }
        Some("opening") => {
            // Part-way through unfolding: tiles in flight, the orbit line being traced.
            scene.close(t);
            scene.tick(t + 600.0);
            scene.open(&coll, t + 850.0, false);
        }
        Some("pulse") => {
            // The resting node while it still counts as active.
            scene.close(t);
            scene.tick(t + 600.0);
            scene.set_idle_ms(60_000.0);
            scene.activity(t + 700.0);
        }
        Some(v) if v.starts_with("hover=") => {
            // Pointer over the n-th tile (by rank), to check the tilted caption.
            let n: usize = v["hover=".len()..].parse().unwrap_or(0);
            if let Some(&id) = scene.visible_ids().get(n)
                && let Some(c) = scene.tile_center(id, t)
            {
                scene.on_mouse_move(c, t);
            }
            scene.tick(t + 1000.0);
        }
        _ => {
            if let Some(&first) = scene.visible_ids().first()
                && let Some(c) = scene.tile_center(first, t)
            {
                scene.on_mouse_move(c, t);
            }
            scene.tick(t + 1000.0);
        }
    }
    let mut frame = scene.frame(t + 1000.0);
    let bg = args
        .bg
        .clone()
        .or_else(wallpaper)
        .and_then(|p| match gfx.load_image(&p) {
            Ok(b) => Some(b),
            Err(e) => {
                log::warn!("preview background {}: {e:#}", p.display());
                None
            }
        });
    // Drawing happens in DIPs at 96·k DPI.
    let (vw, vh) = (w as f32 / k, h as f32 / k);
    // The wallpaper, cover-fit.
    let fitted = bg.as_ref().map(|b| {
        // SAFETY: size query of a bitmap we loaded.
        let sz = unsafe { b.GetSize() };
        let fit = (vw / sz.width).max(vh / sz.height);
        let (dw, dh) = (sz.width * fit, sz.height * fit);
        let dst = D2D_RECT_F {
            left: (vw - dw) / 2.0,
            top: (vh - dh) / 2.0,
            right: (vw + dw) / 2.0,
            bottom: (vh + dh) / 2.0,
        };
        (b, dst)
    });
    // The glass surfaces show the same picture blurred, as the screen capture does in the app.
    frame.glass = 0.0;
    if let Some((b, dst)) = &fitted {
        let r = gfx.backdrop_from(vw, vh, 4.0, 22.0, |dc| {
            // SAFETY: drawing a bitmap created on this device.
            unsafe {
                dc.DrawBitmap(
                    *b,
                    Some(dst),
                    1.0,
                    D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC,
                    None,
                    None,
                )
            };
        });
        match r {
            Ok(()) => frame.glass = 1.0,
            Err(e) => log::warn!("preview backdrop: {e:#}"),
        }
    }
    gfx.render_to_png(w, h, 96.0 * k, &args.out, |g| {
        let p = Painter::new(g, PointF::default());
        match &fitted {
            // SAFETY: drawing a bitmap created on this device context.
            Some((b, dst)) => unsafe {
                g.dc.DrawBitmap(
                    *b,
                    Some(dst),
                    1.0,
                    D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC,
                    None,
                    None,
                );
            },
            None => p.fill_rrect(
                &RectF::new(0.0, 0.0, vw, vh),
                0.0,
                Color::hex(0x0B0F1A, 1.0),
            ),
        }
        draw::draw_frame(g, &frame);
    })
}
