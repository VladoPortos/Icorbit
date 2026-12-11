//! Win32 application glue: owns the store, renderer, host window and scene, and routes window
//! messages into the scene. Single UI thread; the icon worker posts results back here.

use std::cell::RefCell;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
use windows::Win32::System::DataExchange::COPYDATASTRUCT;

use anyhow::Context;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD,
};
use windows::Win32::System::Ole::{IDropTarget, OleInitialize, RegisterDragDrop, RevokeDragDrop};
use windows::Win32::System::Threading::INFINITE;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, ReleaseCapture, SetCapture, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent,
    VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT,
};
use windows::Win32::UI::Shell::ABN_FULLSCREENAPP;
use windows::Win32::UI::WindowsAndMessaging::{
    CREATESTRUCTW, DefWindowProcW, DestroyWindow, DispatchMessageW, GWLP_USERDATA, GetCursorPos,
    GetWindowLongPtrW, HWND_BOTTOM, KillTimer, MSG, MWMO_INPUTAVAILABLE,
    MsgWaitForMultipleObjectsEx, PM_REMOVE, PeekMessageW, PostMessageW, PostQuitMessage,
    QS_ALLINPUT, SW_HIDE, SW_RESTORE, SW_SHOW, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOZORDER,
    SetForegroundWindow, SetTimer, SetWindowLongPtrW, SetWindowPos, ShowWindow, TranslateMessage,
    WINDOWPOS, WM_ACTIVATE, WM_APP, WM_CAPTURECHANGED, WM_CHAR, WM_CLOSE, WM_CONTEXTMENU,
    WM_COPYDATA, WM_DESTROY, WM_DISPLAYCHANGE, WM_DPICHANGED, WM_HOTKEY, WM_KEYDOWN,
    WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NCCREATE, WM_QUIT, WM_RBUTTONUP,
    WM_SETTINGCHANGE, WM_SIZE, WM_SYSKEYDOWN, WM_TIMER, WM_WINDOWPOSCHANGING,
};

use crate::actions;
use crate::anim::Motion;
use crate::layout::placement::{MonitorInfo, NodePlacement, resolve};
use crate::layout::{PointF, RectF};
use crate::model::classify;
use crate::model::health::{self, Finding, Problem};
use crate::model::item::NewItem;
use crate::model::item::{IconSource, ItemId, Target};
use crate::model::ranking;
use crate::model::settings::MotionPref;
use crate::model::store::{AddReport, Store};
use crate::platform::accessibility::{Accessibility, Request as AccessibilityRequest};
use crate::platform::desktop::{self, Desktops};
use crate::platform::dragdrop::{DragEvent, DropTarget};
use crate::platform::gfx::Gfx;
use crate::platform::icons::{IconCache, WorkerResult};
use crate::platform::inbox::Inbox;
use crate::platform::saver::Saver;
use crate::platform::tray::{self, MenuItem, Tray};
use crate::platform::window::{HostWindow, is_gfx_loss};
use crate::platform::{launch, shortcut, system};
use crate::ui::draw;
use crate::ui::scene::{
    AppCommand, Command, GroupCommand, Key, Mods, NodeMenuState, Phase, RevealInput, Scene,
    SceneAction, SceneEnv, reveal_check,
};
use crate::ui::settings_draw;
use crate::ui::settings_view::{self, EditKey, SettingsAction, SettingsView};

pub const WM_APP_WORKER: u32 = WM_APP + 1;
pub const WM_APP_SHOW: u32 = WM_APP + 2;
pub const WM_APP_DRAG: u32 = WM_APP + 3;
pub const WM_APP_TRAY: u32 = WM_APP + 4;
pub const WM_APP_SETTINGS: u32 = WM_APP + 5;
pub const WM_APP_APPBAR: u32 = WM_APP + 6;
/// `WM_COPYDATA` tag of paths forwarded by `orbit --add` to the running instance.
pub const COPYDATA_ADD: usize = 0x4F52_4231;
/// Largest `--add` payload accepted (bytes).
const COPYDATA_MAX: usize = 1 << 20;

/// Paths for the running instance as NUL-separated UTF-16 (little endian).
pub fn encode_add_paths(paths: &[PathBuf]) -> Vec<u8> {
    use std::os::windows::ffi::OsStrExt;
    paths
        .iter()
        .flat_map(|p| p.as_os_str().encode_wide().chain(std::iter::once(0)))
        .flat_map(u16::to_le_bytes)
        .collect()
}

/// Inverse of `encode_add_paths`; empty entries are skipped.
pub fn decode_add_paths(bytes: &[u8]) -> Vec<PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    let units: Vec<u16> = bytes
        .chunks_exact(2)
        .map(|b| u16::from_le_bytes([b[0], b[1]]))
        .collect();
    units
        .split(|&u| u == 0)
        .filter(|s| !s.is_empty())
        .map(|s| PathBuf::from(std::ffi::OsString::from_wide(s)))
        .collect()
}
const TIMER_REVEAL: usize = 2;
/// How often the resting launcher checks for drags / a nearby pointer (cheap queries).
const REVEAL_POLL_MS: u32 = 250;
const TIMER_FULLSCREEN: usize = 3;
const REVEAL_RADIUS_DIP: f32 = 120.0;
const RECOVERY_INTERVAL_MS: f64 = 2000.0;
const AUTOSTART_NAME: &str = "Orbit";

struct SettingsWin {
    win: HostWindow,
    view: SettingsView,
    scan: Option<Inbox<Vec<Finding>>>,
    dpi: u32,
}

impl SettingsWin {
    fn shortcut_report(&mut self, summary: &str, rows: Vec<settings_view::Row>) {
        self.view.show_shortcut_check(summary, rows);
        self.view
            .clamp_scroll(self.win.size().1 as f32 * 96.0 / self.dpi as f32);
    }
}

const DRAG_THRESHOLD_DIP: f32 = 4.0;
/// The backdrop picture is taken at 1/N of the screen resolution (it is only shown blurred).
const BACKDROP_SHRINK: i32 = 4;
/// Blur radius (standard deviation) of the backdrop, in DIPs on screen.
const BACKDROP_BLUR_DIP: f32 = 22.0;
/// How far from the node (DIP, each way) the backdrop picture reaches.
const BACKDROP_REACH_DIP: f32 = 800.0;

struct Drag {
    start: POINT,
    start_node: PointF,
    moved: bool,
}

pub struct App {
    store: Store,
    gfx: Gfx,
    win: HostWindow,
    accessibility: Accessibility,
    worker: IconCache,
    scene: Scene,
    mons: Vec<MonitorInfo>,
    mon: usize,
    node_px: PointF,
    clock: Instant,
    drag: Option<Drag>,
    requested: HashSet<ItemId>,
    /// Pixel size the icons in `requested` were asked for.
    requested_px: u32,
    /// Icons that could not be loaded; asked for again the next time the launcher opens.
    icon_failed: HashSet<ItemId>,
    checked: HashSet<ItemId>,
    /// Launches handed to a worker thread and not answered yet.
    launching: HashSet<ItemId>,
    launch_inbox: Inbox<(ItemId, Result<(), launch::LaunchError>)>,
    saver: Saver,
    save_errors: Inbox<String>,
    /// The previous frame was part of an animation: one more is drawn so its end state shows.
    was_animating: bool,
    /// A target-existence result arrived; labels are refreshed once per batch.
    labels_stale: bool,
    dirty: bool,
    tracking: bool,
    last_phase: Phase,
    high_surrogate: Option<u16>,
    _drop_target: Option<IDropTarget>,
    modal: bool,
    tray: Option<Tray>,
    settings: Option<SettingsWin>,
    settings_dirty: bool,
    hotkey_ok: bool,
    icons_hidden_by_us: bool,
    /// A drag-and-drop is in progress: the node is raised as a drop target.
    drag_raise: bool,
    /// The last removed item, until its Undo toast is gone or used.
    undo: Option<crate::model::store::Removed>,
    fullscreen_hidden: bool,
    reveal_timer: bool,
    reveal_press: Option<PointF>,
    perf: FramePerf,
    worker_inbox: Inbox<WorkerResult>,
    drag_inbox: Inbox<DragEvent>,
    drop_inbox: Inbox<DropBatch>,
    device_lost: bool,
    last_recovery: f64,
    last_render_error_log: f64,
}

/// Opt-in (ORBIT_PERF=1) frame pacing log: one line per animation with frame intervals.
#[derive(Default)]
struct FramePerf {
    enabled: bool,
    opening: Option<Instant>,
    last: Option<f64>,
    frames: u32,
    sum: f64,
    max: f64,
}

impl FramePerf {
    fn sample(&mut self, now: f64, animating: bool) {
        if let Some(prev) = self.last {
            let dt = now - prev;
            self.frames += 1;
            self.sum += dt;
            self.max = self.max.max(dt);
        }
        self.last = animating.then_some(now);
        if !animating && self.frames > 0 {
            log::info!(
                "perf: animation {} frames, avg {:.2} ms, worst {:.2} ms",
                self.frames,
                self.sum / f64::from(self.frames),
                self.max
            );
            *self = FramePerf {
                enabled: true,
                ..FramePerf::default()
            };
        }
    }
}

/// `%APPDATA%\Orbit`, or `ORBIT_CONFIG_DIR` when set (testing / portable use).
pub fn config_dir() -> PathBuf {
    if let Some(d) = std::env::var_os("ORBIT_CONFIG_DIR") {
        return PathBuf::from(d);
    }
    dirs::config_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("Orbit")
}

/// Reads, classifies and adds dropped paths / URLs. Requires COM on the calling thread.
/// Items read from a drop, ready to be committed to the store on the UI thread.
#[derive(Debug, Default)]
pub struct DropBatch {
    pub items: Vec<NewItem>,
    pub failed: Vec<(String, String)>,
}

/// Reads, classifies and preloads dropped paths / URLs. Touches only the dropped files (read
/// only), so it can run on a worker thread. Requires COM on the calling thread.
pub fn prepare_drop(paths: &[PathBuf], urls: &[String]) -> DropBatch {
    let mut batch = DropBatch::default();
    for p in paths {
        match shortcut::read_dropped(p) {
            Ok(mut it) => {
                it.group = classify::classify(&it.meta);
                let managed_src = match &it.target {
                    Target::Shortcut { original_path, .. } => Some(original_path.clone()),
                    Target::Url {
                        managed_path: Some(m),
                        ..
                    } => Some(m.clone()),
                    _ => None,
                };
                if let Some(src) = managed_src {
                    match std::fs::read(&src) {
                        Ok(bytes) => it.managed_bytes = Some(bytes),
                        Err(e) => {
                            batch
                                .failed
                                .push((it.name.clone(), format!("read {}: {e}", src.display())));
                            continue;
                        }
                    }
                }
                batch.items.push(it);
            }
            Err(e) => {
                let name = p.file_name().map_or_else(
                    || p.display().to_string(),
                    |n| n.to_string_lossy().into_owned(),
                );
                batch.failed.push((name, format!("{e:#}")));
            }
        }
    }
    for u in urls {
        let mut it = shortcut::url_item(u);
        it.group = classify::classify(&it.meta);
        batch.items.push(it);
    }
    batch
}

/// Adds a prepared drop to the store (duplicates reported). The caller saves.
pub fn commit_drop(store: &mut Store, batch: DropBatch) -> AddReport {
    let mut report = store.add_batch(batch.items);
    report.failed.extend(batch.failed);
    report
}

pub fn cache_dir() -> PathBuf {
    dirs::data_local_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("Orbit")
        .join("icon-cache")
}

fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn lparam_point(l: LPARAM) -> (i32, i32) {
    (
        (l.0 & 0xFFFF) as i16 as i32,
        ((l.0 >> 16) & 0xFFFF) as i16 as i32,
    )
}

fn key_down(vk: windows::Win32::UI::Input::KeyboardAndMouse::VIRTUAL_KEY) -> bool {
    // SAFETY: trivial state query.
    unsafe { GetKeyState(i32::from(vk.0)) < 0 }
}

fn map_key(vk: u32, mods: Mods) -> Option<Key> {
    Some(match vk {
        0x1B => Key::Escape,
        0x0D => Key::Enter,
        0x25 => Key::Left,
        0x26 => Key::Up,
        0x27 => Key::Right,
        0x28 => Key::Down,
        0x09 => Key::Tab,
        0x21 => Key::PageUp,
        0x22 => Key::PageDown,
        0x24 => Key::Home,
        0x23 => Key::End,
        0x08 => Key::Backspace,
        0x2E => Key::Delete,
        0x5D => Key::Menu,
        0x79 if mods.shift => Key::Menu,
        0x30..=0x39 => Key::Digit((vk - 0x30) as u8),
        0x41..=0x5A if mods.ctrl => Key::Letter(char::from_u32(vk)?),
        _ => return None,
    })
}

fn icon_worker(hwnd_bits: isize) -> (IconCache, Inbox<WorkerResult>) {
    let inbox = Inbox::default();
    let producer = inbox.clone();
    let worker = IconCache::spawn(cache_dir(), move |r| {
        producer.push_and_wake(r, hwnd_bits, WM_APP_WORKER)
    });
    (worker, inbox)
}

impl App {
    pub fn new(
        dir: &Path,
        host_class: &windows::core::HSTRING,
    ) -> anyhow::Result<Rc<RefCell<App>>> {
        let store = Store::open(dir);
        let gfx = Gfx::new().context("graphics")?;
        // The window needs a stable pointer to the RefCell before it exists; create it with a
        // null parameter and attach the pointer right after.
        let win = HostWindow::create(&gfx, host_class, Some(wndproc), std::ptr::null())?;
        let accessibility = Accessibility::new(win.hwnd, WM_APP_WORKER);
        let hwnd_bits = win.hwnd.0 as isize;
        let (worker, worker_inbox) = icon_worker(hwnd_bits);
        let save_errors: Inbox<String> = Inbox::default();
        let failed = save_errors.clone();
        let saver = Saver::spawn(store.dir.clone(), move |e| {
            failed.push_and_wake(e, hwnd_bits, WM_APP_WORKER)
        });
        let mons = system::monitors();
        let (mon, node_px) = resolve(store.collection.settings.placement.as_ref(), &mons);
        let env = SceneEnv {
            work_area: RectF::default(),
            node: PointF::default(),
            motion: Motion::Full,
            measure: None,
        };
        let app = App {
            store,
            gfx,
            win,
            accessibility,
            worker,
            scene: Scene::new(env),
            mons,
            mon,
            node_px,
            clock: Instant::now(),
            drag: None,
            requested: HashSet::new(),
            requested_px: 0,
            icon_failed: HashSet::new(),
            checked: HashSet::new(),
            launching: HashSet::new(),
            launch_inbox: Inbox::default(),
            saver,
            save_errors,
            was_animating: false,
            labels_stale: false,
            dirty: true,
            tracking: false,
            last_phase: Phase::Resting,
            high_surrogate: None,
            _drop_target: None,
            modal: false,
            tray: None,
            settings: None,
            settings_dirty: false,
            hotkey_ok: false,
            icons_hidden_by_us: false,
            undo: None,
            drag_raise: false,
            fullscreen_hidden: false,
            reveal_timer: false,
            reveal_press: None,
            worker_inbox,
            drag_inbox: Inbox::default(),
            drop_inbox: Inbox::default(),
            device_lost: false,
            last_recovery: f64::MIN,
            last_render_error_log: f64::MIN,
            perf: FramePerf {
                enabled: std::env::var_os("ORBIT_PERF").is_some(),
                ..FramePerf::default()
            },
        };
        let app = Rc::new(RefCell::new(app));
        {
            let mut a = app.borrow_mut();
            // SAFETY: the Rc outlives the window (the message loop owns it until WM_QUIT).
            unsafe { SetWindowLongPtrW(a.win.hwnd, GWLP_USERDATA, Rc::as_ptr(&app) as isize) };
            a.apply_env();
            a.update_bounds();
            let target = DropTarget::new_target(a.win.hwnd, WM_APP_DRAG, a.drag_inbox.clone());
            // SAFETY: OLE init for this (UI) thread, then registering our window as a drop target.
            match unsafe { OleInitialize(None).and_then(|_| RegisterDragDrop(a.win.hwnd, &target)) }
            {
                Ok(()) => a._drop_target = Some(target),
                Err(e) => log::error!("drag and drop unavailable: {e}"),
            }
            a.tray = Some(Tray::new(a.win.hwnd, WM_APP_TRAY));
            system::register_fullscreen_notifications(a.win.hwnd, WM_APP_APPBAR);
            a.register_hotkey();
            if a.store.collection.settings.autostart {
                a.apply_autostart();
            }
            a.apply_system_settings();
            // How the collection was loaded matters more than anything shown so far.
            if let Some(text) = a.store.notice.take() {
                let now = a.now();
                a.scene.show_toast(text, Vec::new(), now);
                a.update_bounds();
            }
        }
        Ok(app)
    }

    fn now(&self) -> f64 {
        self.clock.elapsed().as_secs_f64() * 1000.0
    }

    fn monitor(&self) -> MonitorInfo {
        self.mons.get(self.mon).cloned().unwrap_or(MonitorInfo {
            id: String::new(),
            work: RectF::new(0.0, 0.0, 1920.0, 1040.0),
            dpi: 96,
            primary: true,
        })
    }

    fn scale(&self) -> f32 {
        self.monitor().scale()
    }

    fn dip_from_px(&self, x: f32, y: f32) -> PointF {
        let m = self.monitor();
        PointF::new((x - m.work.x) / m.scale(), (y - m.work.y) / m.scale())
    }

    fn motion(&self) -> Motion {
        match self.store.collection.settings.reduced_motion {
            MotionPref::Reduced => Motion::Reduced,
            MotionPref::Full => Motion::Full,
            MotionPref::System if system::reduced_motion() => Motion::Reduced,
            MotionPref::System => Motion::Full,
        }
    }

    /// Pushes monitor, node position, motion preference and text measurement into the scene.
    fn apply_env(&mut self) {
        let m = self.monitor();
        let s = m.scale();
        let gfx_ptr: *const Gfx = &self.gfx;
        let measure: crate::ui::scene::Measure = Rc::new(move |text: &str, bold: bool| {
            // SAFETY: the closure lives inside the scene, which is owned by the same App as the
            // Gfx; both are dropped together and only used on the UI thread.
            let g = unsafe { &*gfx_ptr };
            g.measure(
                text,
                draw::TAB_FONT,
                if bold {
                    DWRITE_FONT_WEIGHT_SEMI_BOLD
                } else {
                    DWRITE_FONT_WEIGHT_NORMAL
                },
            )
        });
        let env = SceneEnv {
            work_area: RectF::new(0.0, 0.0, m.work.w / s, m.work.h / s),
            node: self.dip_from_px(self.node_px.x, self.node_px.y),
            motion: self.motion(),
            measure: Some(measure),
        };
        let now = self.now();
        let s = &self.store.collection.settings;
        self.scene.set_fan_direction(s.fan_direction, now);
        self.scene.set_env(env);
        self.scene.set_idle_ms(f64::from(s.idle_secs) * 1000.0);
        self.scene
            .set_idle_alpha(f32::from(s.idle_opacity) / 100.0, now);
        self.win.invalidate_target();
        self.dirty = true;
    }

    /// Resizes the window to what the scene may draw (node only while resting).
    fn update_bounds(&mut self) {
        let m = self.monitor();
        let s = m.scale();
        let b = self.scene.bounds();
        let r = RECT {
            left: (m.work.x + b.x * s).floor() as i32,
            top: (m.work.y + b.y * s).floor() as i32,
            right: (m.work.x + b.right() * s).ceil() as i32,
            bottom: (m.work.y + b.bottom() * s).ceil() as i32,
        };
        // Raise before growing (so an opening fan is never drawn under other windows); the
        // window drops back to desktop level once the launcher is at rest again.
        self.update_z();
        // A lost device can't resize its swapchain; recover_device applies the bounds again.
        if r != self.win.rect && !self.device_lost {
            if let Err(e) = self.win.set_bounds(&self.gfx, r, !self.fullscreen_hidden) {
                self.on_gfx_error("window bounds", e);
            }
            self.dirty = true;
        }
    }

    fn refresh_monitors(&mut self) {
        let mons = system::monitors();
        let (mon, node) = resolve(self.store.collection.settings.placement.as_ref(), &mons);
        // Setting broadcasts arrive for all sorts of unrelated changes (theme, time zone,
        // environment); an open fan only has to close when the screen layout really moved.
        let moved = mons != self.mons || mon != self.mon || node.dist(self.node_px) > 0.5;
        self.mons = mons;
        self.mon = mon;
        self.node_px = node;
        if moved && self.scene.is_open() {
            let now = self.now();
            self.scene.close(now);
        }
        self.apply_env();
        self.update_bounds();
        // A changed scale needs icons at another resolution.
        self.request_icons();
    }

    // ---- frames --------------------------------------------------------------------------

    /// Renders if needed; returns true while animation continues.
    pub fn frame(&mut self) -> bool {
        self.drain_inboxes();
        let now = self.now();
        let animating = self.scene.tick(now);
        self.update_bounds();
        let origin = self.dip_from_px(self.win.rect.left as f32, self.win.rect.top as f32);
        let scale = self.scale();
        self.accessibility
            .update(&self.scene, origin, scale, self.dirty);
        let phase = self.scene.phase();
        if phase != self.last_phase {
            if phase == Phase::Resting {
                self.update_bounds();
                // The screen behind will have changed by the next time the launcher opens.
                self.gfx.clear_backdrop();
            }
            self.last_phase = phase;
        }
        if self.device_lost {
            // Retry at most every RECOVERY_INTERVAL_MS (see next_wakeup); render nothing meanwhile.
            if now - self.last_recovery >= RECOVERY_INTERVAL_MS {
                self.recover_device();
            }
            if self.device_lost {
                return false;
            }
        }
        if std::mem::take(&mut self.settings_dirty) {
            self.render_settings();
        }
        self.update_reveal_timer();
        // The resting node's pulse is redrawn on the scene's own slow wake-ups.
        if self.scene.breathing(now) {
            self.dirty = true;
        }
        // An animation's last tick reports "done" without its end state having been drawn.
        if animating || self.dirty || self.was_animating {
            self.dirty = false;
            let s = self.scale();
            let origin = self.dip_from_px(self.win.rect.left as f32, self.win.rect.top as f32);
            let mut f = self.scene.frame(now);
            f.origin = origin;
            // Glass while the launcher is in use; its backdrop was captured when it opened.
            f.glass = if self.scene.phase() == Phase::Resting {
                0.0
            } else {
                1.0
            };
            if let Err(e) = self
                .win
                .render(&self.gfx, 96.0 * s, |g| draw::draw_frame(g, &f))
            {
                self.on_gfx_error("render", e);
            } else if let Some(started) = self.perf.opening.take() {
                log::info!(
                    "perf: open to first present {:.2} ms at scale {s}",
                    started.elapsed().as_secs_f64() * 1000.0
                );
            }
        }
        self.was_animating = animating;
        if self.perf.enabled {
            self.perf.sample(self.now(), animating);
        }
        animating
    }

    /// A failed graphics call (`what`): device loss → rebuild graphics; anything else is logged
    /// (rate-limited) and skipped.
    fn on_gfx_error(&mut self, what: &str, e: anyhow::Error) {
        let code = e.downcast_ref::<windows::core::Error>().map(|w| w.code().0);
        if is_gfx_loss(code, self.gfx.device_removed()) {
            if !self.device_lost {
                log::warn!("graphics device lost in {what} ({e:#}); recovering");
                self.device_lost = true;
            }
            if self.now() - self.last_recovery >= RECOVERY_INTERVAL_MS {
                self.recover_device();
            }
        } else if self.now() - self.last_render_error_log >= RECOVERY_INTERVAL_MS {
            self.last_render_error_log = self.now();
            log::error!("{what} failed: {e:#}");
        }
    }

    /// Recreates the graphics device and rebuilds the swapchains of the existing windows, so the
    /// hotkey, tray icon, drop target, appbar, timers and icon worker (all bound to the HWND)
    /// keep working.
    fn recover_device(&mut self) {
        self.last_recovery = self.now();
        let result = Gfx::new().and_then(|g| {
            self.win.rebuild(&g)?;
            if let Some(s) = &mut self.settings {
                s.win.rebuild(&g)?;
            }
            Ok(g)
        });
        match result {
            Ok(g) => {
                self.gfx = g;
                self.device_lost = false;
                self.requested.clear();
                self.apply_env();
                // Bounds changes were skipped while the device was lost.
                self.update_bounds();
                self.dirty = true;
                self.settings_dirty = true;
                self.request_icons();
                log::info!("graphics device recovered");
            }
            Err(e) => {
                self.device_lost = true;
                log::error!(
                    "graphics recovery failed (retrying in {} s): {e:#}",
                    RECOVERY_INTERVAL_MS / 1000.0
                );
            }
        }
    }

    // ---- icons / missing targets ---------------------------------------------------------

    fn icon_px(&self) -> u32 {
        let need = 120.0 * self.scale();
        [96, 128, 192, 256]
            .into_iter()
            .find(|&p| p as f32 >= need)
            .unwrap_or(256)
    }

    fn icon_source(&self, id: ItemId) -> Option<IconSource> {
        let it = self.store.item(id)?;
        Some(match &it.custom_icon {
            Some(rel) => IconSource::Shell {
                path: self.store.abs(rel),
            },
            None => it.icon.clone(),
        })
    }

    fn request_icons(&mut self) {
        let ids = self.scene.icon_ids();
        self.request_icons_for(ids);
    }

    /// Asks the worker for icons (and existence checks) of `ids` not requested before.
    fn request_icons_for(&mut self, ids: Vec<ItemId>) {
        let px = self.icon_px();
        if px != self.requested_px {
            // Another monitor scale: everything loaded so far is the wrong resolution.
            self.requested.clear();
            self.requested_px = px;
        }
        for id in ids {
            if self.requested.insert(id)
                && let Some(src) = self.icon_source(id)
            {
                self.worker.request_icon(id, src, px);
            }
            if self.checked.insert(id)
                && let Some(it) = self.store.item(id)
            {
                let path = match &it.target {
                    Target::Shortcut {
                        resolved,
                        managed_path,
                        ..
                    } => resolved
                        .clone()
                        .or_else(|| Some(self.store.abs(managed_path))),
                    Target::Path { path } => Some(path.clone()),
                    Target::Url { .. } => None,
                };
                self.worker.check_exists(id, path);
            }
        }
    }

    fn on_worker(&mut self, r: WorkerResult) {
        match r {
            WorkerResult::Icon(i) => {
                if let Err(e) = self.gfx.upload_icon(i.id, i.width, i.height, &i.bgra) {
                    log::warn!("icon upload: {e:#}");
                }
                // The usage leaderboard shows icons too.
                self.settings_dirty |= self.settings.is_some();
            }
            WorkerResult::IconFailed { id, error } => {
                log::info!("no icon for {id:?}: {error}");
                self.icon_failed.insert(id);
            }
            WorkerResult::Exists { id, exists } => {
                if let Some(it) = self.store.item_mut(id) {
                    it.missing = !exists;
                }
                self.labels_stale = true;
            }
        }
        self.dirty = true;
    }

    // ---- actions -------------------------------------------------------------------------

    pub fn open(&mut self, focus_search: bool) {
        // An explicit request (hotkey, tray, second launch) ends a full-screen yield; otherwise
        // a hidden window would take focus with nothing visible.
        self.leave_fullscreen();
        let now = self.now();
        if self.scene.is_open() {
            return;
        }
        self.perf.opening = self.perf.enabled.then(Instant::now);
        self.checked.clear();
        // A drive that was not mounted yet may be there now.
        for id in self.icon_failed.drain() {
            self.requested.remove(&id);
        }
        self.apply_env();
        self.capture_backdrop();
        self.scene.open(&self.store.collection, now, focus_search);
        self.update_bounds();
        // SAFETY: activating our own window so it receives keyboard input.
        unsafe {
            let _ = SetForegroundWindow(self.win.hwnd);
        }
        self.request_icons();
    }

    /// Starts `id` on a worker thread: resolving the target and asking the shell to open it
    /// can both wait on a slow or unreachable drive. The answer comes back through
    /// `launch_inbox`.
    fn launch(&mut self, id: ItemId) {
        if self.launching.contains(&id) {
            return;
        }
        let target = match actions::launch_target(&self.store, id) {
            Ok(t) => t,
            Err(e) => return self.on_launched(id, Err(e)),
        };
        let dir = self.store.dir.clone();
        let inbox = self.launch_inbox.clone();
        let hwnd_bits = self.win.hwnd.0 as isize;
        let work = target.clone();
        let spawned = std::thread::Builder::new()
            .name("orbit-launch".into())
            .spawn(move || {
                // SAFETY: COM for this short-lived thread; the shell may need it to launch.
                let com = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok();
                let r = launch::launch(&launch::LaunchSpec::for_target(&work, &dir));
                inbox.push_and_wake((id, r), hwnd_bits, WM_APP_WORKER);
                if com {
                    // SAFETY: balances the successful CoInitializeEx above.
                    unsafe { CoUninitialize() };
                }
            });
        match spawned {
            Ok(_) => {
                self.launching.insert(id);
            }
            Err(e) => {
                log::error!("launch worker failed to start ({e}); launching directly");
                let spec = launch::LaunchSpec::for_target(&target, &self.store.dir);
                self.on_launched(id, launch::launch(&spec));
            }
        }
    }

    /// Windows answered a launch: count it and close, or say why it failed.
    fn on_launched(&mut self, id: ItemId, result: Result<(), launch::LaunchError>) {
        let now = self.now();
        self.launching.remove(&id);
        match result {
            Ok(()) => {
                actions::record_launch(&mut self.store, id, now_secs());
                self.save();
                self.scene.close(now);
                // Keep an open Usage leaderboard current.
                if let Some(s) = &mut self.settings {
                    s.view.refresh(&self.store.collection);
                    self.settings_dirty = true;
                }
            }
            Err(e) => {
                log::warn!("launch of {id:?} failed: {} ({})", e.message, e.code);
                let name = self
                    .store
                    .item(id)
                    .map_or_else(String::new, |i| i.name.clone());
                self.scene.show_toast(
                    format!("Couldn't open {name}: {}", e.message),
                    vec![id],
                    now,
                );
            }
        }
        self.update_bounds();
        self.dirty = true;
    }

    /// Takes the picture that the launcher's glass surfaces show blurred behind them: what is
    /// on the node's monitor right now, before the fan covers it. Only from rest, so the
    /// launcher's own tiles are never part of it (the small node is, and blurs away).
    fn capture_backdrop(&mut self) {
        if self.scene.phase() != Phase::Resting {
            return;
        }
        let m = self.monitor();
        let s = m.scale();
        // Only the part of the monitor the launcher can cover from where the node is: the fan
        // in any direction, its captions, the All-shortcuts panel and menus.
        let work = RectF::new(0.0, 0.0, m.work.w / s, m.work.h / s);
        let area = RectF::centered(
            self.scene.env().node,
            2.0 * BACKDROP_REACH_DIP,
            2.0 * BACKDROP_REACH_DIP,
        )
        .intersect(&work);
        let shot = system::capture_screen(
            (m.work.x + area.x * s).round() as i32,
            (m.work.y + area.y * s).round() as i32,
            (area.w * s).round() as i32,
            (area.h * s).round() as i32,
            BACKDROP_SHRINK,
        );
        let ok = shot.is_some_and(|(w, h, bgra)| {
            // Layout DIPs covered by one pixel of the shrunken picture.
            let dips_per_px = BACKDROP_SHRINK as f32 / s;
            match self.gfx.set_backdrop(
                w,
                h,
                &bgra,
                dips_per_px,
                (area.x, area.y),
                BACKDROP_BLUR_DIP,
            ) {
                Ok(()) => true,
                Err(e) => {
                    log::warn!("backdrop: {e:#}");
                    false
                }
            }
        });
        if !ok {
            self.gfx.clear_backdrop();
        }
    }

    fn handle(&mut self, action: SceneAction) {
        let now = self.now();
        match action {
            SceneAction::None => {}
            SceneAction::Close => self.scene.close(now),
            SceneAction::Launch(id) => self.launch(id),
            SceneAction::Paste => {
                if let Some(t) = system::clipboard_text() {
                    self.scene.paste(&t, now, &self.store.collection);
                }
            }
            SceneAction::ShowAll => {
                self.scene.show_grid(now, &self.store.collection);
                self.update_bounds();
            }
            SceneAction::ContextMenu(id, at) => {
                self.scene.open_menu(id, at, &self.store.collection)
            }
            SceneAction::Command(id, cmd) => self.command(id, cmd),
            SceneAction::NodeMenu(at) => {
                let s = &self.store.collection.settings;
                let st = NodeMenuState {
                    fan_direction: s.fan_direction,
                    autostart: s.autostart,
                    hide_desktop_icons: s.hide_desktop_icons,
                    reveal_area: s.activation_area,
                };
                self.scene.open_node_menu(at, st);
                // Keyboard navigation, and closing when the user clicks elsewhere.
                // SAFETY: activating our own window.
                unsafe {
                    let _ = SetForegroundWindow(self.win.hwnd);
                }
            }
            SceneAction::App(cmd) => self.app_command(cmd),
            SceneAction::Group(cmd) => self.group_command(cmd),
            SceneAction::ToastAction => {
                if let Some(r) = self.undo.take() {
                    let (id, name) = (r.item.id, r.item.name.clone());
                    match self.store.restore(r) {
                        Ok(()) => {
                            self.save();
                            self.scene.restore_item(id, now, &self.store.collection);
                            self.scene
                                .show_toast(format!("Restored {name}"), vec![id], now);
                        }
                        Err(e) => self.scene.show_toast(
                            format!("Couldn't restore {name}: {e:#}"),
                            Vec::new(),
                            now,
                        ),
                    }
                }
            }
        }
        self.update_bounds();
        self.request_icons();
        self.dirty = true;
    }

    /// Group management from the All-shortcuts chips.
    fn group_command(&mut self, cmd: GroupCommand) {
        let now = self.now();
        let (ok, text) = match &cmd {
            GroupCommand::Create(label) => match self.store.create_group(label) {
                Some(_) => (
                    true,
                    format!("Created {} · drag icons onto it", label.trim()),
                ),
                None => (
                    false,
                    format!("A group named {} already exists", label.trim()),
                ),
            },
            GroupCommand::Rename(g, label) => {
                if self.store.rename_group(g, label) {
                    (true, format!("Renamed to {}", label.trim()))
                } else {
                    (
                        false,
                        format!("A group named {} already exists", label.trim()),
                    )
                }
            }
            GroupCommand::Delete(g) => {
                let label = self
                    .store
                    .collection
                    .groups
                    .iter()
                    .find(|x| &x.id == g)
                    .map(|x| x.label.clone())
                    .unwrap_or_default();
                let ok = self.store.delete_group(g);
                (
                    ok,
                    format!("Deleted {label} · its shortcuts are still in All shortcuts"),
                )
            }
        };
        if ok {
            self.save();
            self.scene.groups_changed(now, &self.store.collection);
            if let Some(s) = &mut self.settings {
                s.view.refresh(&self.store.collection);
                self.settings_dirty = true;
            }
        }
        self.scene.show_toast(text, Vec::new(), now);
    }

    /// Puts items back on the desktop (never overwriting) and reports the outcome in a toast.
    fn restore_to_desktop(&mut self, ids: &[ItemId]) {
        let now = self.now();
        let Some(d) = Desktops::current() else {
            self.scene
                .show_toast("Couldn't find the desktop folder".into(), Vec::new(), now);
            return;
        };
        let (mut made, mut already, mut failed) = (Vec::new(), 0, Vec::new());
        for &id in ids {
            let Some(item) = self.store.item(id) else {
                continue;
            };
            match desktop::plan(item, &self.store.dir, &d) {
                desktop::Plan::Already(_) => already += 1,
                desktop::Plan::Impossible(why) => failed.push(why),
                plan => match desktop::execute(&plan, &d) {
                    Ok(p) => {
                        log::info!("restored {:?} to {}", id, p.display());
                        made.push(id);
                    }
                    Err(e) => failed.push(format!("{}: {e:#}", item.name)),
                },
            }
        }
        let text = match (made.len(), already, failed.first()) {
            (0, 0, Some(why)) => format!("Couldn't restore: {why}"),
            (0, 0, None) => "Nothing to restore · everything is still on the desktop".into(),
            (0, 1, None) => "Already on the desktop".into(),
            (0, n, None) => format!("All {n} are already on the desktop"),
            (m, n, f) => {
                let mut s = format!(
                    "Restored {m} shortcut{} to the desktop",
                    if m == 1 { "" } else { "s" }
                );
                if n > 0 {
                    s += &format!(" · {n} already there");
                }
                if f.is_some() {
                    s += &format!(" · {} couldn't be restored", failed.len());
                }
                s
            }
        };
        for why in &failed {
            log::warn!("restore to desktop: {why}");
        }
        self.scene.show_toast(text, made, now);
    }

    /// Launcher-wide commands from the node menu and the direction button.
    fn app_command(&mut self, cmd: AppCommand) {
        let now = self.now();
        let s = &mut self.store.collection.settings;
        match cmd {
            AppCommand::SetFanDirection(d) => {
                s.fan_direction = d;
                self.scene.set_fan_direction(d, now);
                self.request_icons();
            }
            AppCommand::ToggleAutostart => {
                s.autostart = !s.autostart;
                self.apply_autostart();
            }
            AppCommand::ToggleHideDesktopIcons => {
                s.hide_desktop_icons = !s.hide_desktop_icons;
                self.apply_system_settings();
            }
            AppCommand::ToggleRevealArea => {
                s.activation_area = !s.activation_area;
                self.apply_system_settings();
            }
            AppCommand::OpenSettings => {
                self.open_settings();
                return;
            }
            AppCommand::Quit => {
                // SAFETY: posted (not sent) so WM_DESTROY runs outside this borrow.
                unsafe {
                    let _ = PostMessageW(Some(self.win.hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
                }
                return;
            }
        }
        self.save();
        if let Some(sw) = &mut self.settings {
            sw.view.refresh(&self.store.collection);
            self.settings_dirty = true;
        }
    }

    /// Queues the collection for the background writer; a failure there arrives through
    /// `save_errors`.
    fn save(&mut self) {
        if let Err(e) = self
            .store
            .snapshot()
            .and_then(|bytes| self.saver.save(bytes))
        {
            log::error!("save failed: {e:#}");
            let now = self.now();
            self.scene
                .show_toast(format!("Couldn't save changes: {e}"), Vec::new(), now);
        }
    }

    /// Runs a modal dialog without the fan closing on deactivation.
    fn modal<T>(&mut self, f: impl FnOnce(HWND) -> T) -> T {
        self.modal = true;
        let r = f(self.win.hwnd);
        self.modal = false;
        // SAFETY: bring Orbit back to the foreground after the dialog.
        unsafe {
            let _ = SetForegroundWindow(self.win.hwnd);
        }
        r
    }

    fn target_path(&self, id: ItemId) -> Option<PathBuf> {
        match &self.store.item(id)?.target {
            Target::Shortcut {
                resolved,
                original_path,
                ..
            } => resolved.clone().or_else(|| Some(original_path.clone())),
            Target::Path { path } => Some(path.clone()),
            Target::Url { .. } => None,
        }
    }

    fn reload_icon(&mut self, id: ItemId) {
        self.gfx.forget_icon(id);
        self.requested.remove(&id);
        self.checked.remove(&id);
    }

    fn command(&mut self, id: ItemId, cmd: Command) {
        let now = self.now();
        let name = self
            .store
            .item(id)
            .map_or_else(String::new, |i| i.name.clone());
        match cmd {
            Command::Open => self.handle(SceneAction::Launch(id)),
            Command::OpenLocation => {
                let Some(p) = self.target_path(id) else {
                    return;
                };
                let spec = launch::LaunchSpec {
                    file: system::explorer_path().to_string_lossy().into_owned(),
                    params: Some(format!("/select,\"{}\"", p.display())),
                    dir: None,
                };
                if let Err(e) = launch::launch(&spec) {
                    self.scene.show_toast(
                        format!("Couldn't open the location: {}", e.message),
                        vec![id],
                        now,
                    );
                }
            }
            Command::Rename(n) => {
                if self.store.rename(id, &n) {
                    self.save();
                    self.scene.refresh_from(&self.store.collection);
                }
            }
            Command::ChangeIcon => {
                let filters = [
                    (
                        "Icons and images",
                        "*.ico;*.png;*.jpg;*.jpeg;*.bmp;*.exe;*.dll",
                    ),
                    ("All files", "*.*"),
                ];
                if let Some(p) = self.modal(|h| {
                    system::file_dialog(h, system::Pick::File, "Choose an icon", &filters, None)
                }) {
                    match self.store.set_custom_icon(id, &p) {
                        Ok(()) => {
                            self.reload_icon(id);
                            self.save();
                        }
                        Err(e) => self.scene.show_toast(
                            format!("Couldn't use that icon: {e}"),
                            vec![id],
                            now,
                        ),
                    }
                }
            }
            Command::ResetIcon => {
                self.store.clear_custom_icon(id);
                self.reload_icon(id);
                self.save();
            }
            Command::SetGroup(g) => {
                let label = g
                    .as_ref()
                    .and_then(|g| self.store.collection.groups.iter().find(|x| &x.id == g))
                    .map(|x| x.label.clone());
                self.store.set_group(id, g);
                self.save();
                let text = label.map_or_else(
                    || format!("{name} now appears only in All shortcuts"),
                    |l| format!("Moved {name} to {l}"),
                );
                self.scene.show_toast(text, vec![id], now);
                self.scene.groups_changed(now, &self.store.collection);
            }
            Command::RestoreToDesktop => self.restore_to_desktop(&[id]),
            Command::NewGroup(label) => {
                let gid = self.store.create_group(&label).or_else(|| {
                    self.store
                        .collection
                        .groups
                        .iter()
                        .find(|g| g.label.eq_ignore_ascii_case(label.trim()))
                        .map(|g| g.id.clone())
                });
                if let Some(g) = gid {
                    self.store.set_group(id, Some(g));
                    self.save();
                    self.scene.show_toast(
                        format!("Moved {name} to {}", label.trim()),
                        vec![id],
                        now,
                    );
                    self.scene.groups_changed(now, &self.store.collection);
                }
            }
            Command::Pin | Command::Unpin => {
                if cmd == Command::Pin {
                    self.store.pin(id)
                } else {
                    self.store.unpin(id)
                }
                self.save();
                let verb = if cmd == Command::Pin {
                    "Pinned"
                } else {
                    "Unpinned"
                };
                self.scene.show_toast(
                    format!("{verb} {name} · takes effect next time Orbit opens"),
                    vec![id],
                    now,
                );
            }
            Command::Remove => {
                if let Some(removed) = self.store.remove_undoable(id) {
                    self.undo = Some(removed);
                    self.save();
                    self.scene.remove_item(id, now);
                    self.scene.refresh_from(&self.store.collection);
                    self.scene.show_toast_action(
                        format!("Removed {name} · the app itself is untouched"),
                        "Undo",
                        now,
                    );
                }
            }
            Command::Locate => match self.locate_target(id, self.win.hwnd) {
                Ok(true) => self
                    .scene
                    .show_toast(format!("Fixed {name}"), vec![id], now),
                Ok(false) => {}
                Err(e) => self
                    .scene
                    .show_toast(format!("Locate failed: {e}"), vec![id], now),
            },
        }
    }

    fn locate_target(&mut self, id: ItemId, owner: HWND) -> anyhow::Result<bool> {
        self.store.ensure_writable()?;
        let Some(it) = self.store.item(id) else {
            return Ok(false);
        };
        let title = format!("Locate {}", it.name);
        let kind = match it.path_is_dir {
            Some(true) => system::Pick::Folder,
            Some(false) => system::Pick::File,
            None => match tray::popup_menu(
                owner,
                &[
                    MenuItem::Item {
                        id: 1,
                        label: "Locate file...",
                        enabled: true,
                    },
                    MenuItem::Item {
                        id: 2,
                        label: "Locate folder...",
                        enabled: true,
                    },
                ],
            ) {
                Some(1) => system::Pick::File,
                Some(2) => system::Pick::Folder,
                _ => return Ok(false),
            },
        };
        self.modal = true;
        let picked = system::file_dialog(owner, kind, &title, &[("All files", "*.*")], None);
        self.modal = false;
        let Some(path) = picked else { return Ok(false) };
        self.store.relink(id, &path)?;
        self.reload_icon(id);
        self.save();
        self.scene.refresh_from(&self.store.collection);
        Ok(true)
    }

    fn mods() -> Mods {
        Mods {
            ctrl: key_down(VK_CONTROL),
            shift: key_down(VK_SHIFT),
            alt: key_down(VK_MENU),
        }
    }

    fn client_dip(&self, l: LPARAM) -> PointF {
        let (x, y) = lparam_point(l);
        self.dip_from_px(
            (self.win.rect.left + x) as f32,
            (self.win.rect.top + y) as f32,
        )
    }

    fn on_message(&mut self, hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
        let now = self.now();
        if self.settings.as_ref().is_some_and(|s| s.win.hwnd == hwnd) {
            return self.on_settings_message(msg, wp, lp);
        }
        if matches!(
            msg,
            WM_MOUSEMOVE
                | WM_LBUTTONDOWN
                | WM_LBUTTONUP
                | WM_RBUTTONUP
                | WM_MOUSEWHEEL
                | WM_KEYDOWN
                | WM_SYSKEYDOWN
                | WM_CHAR
                | WM_HOTKEY
                | WM_APP_SHOW
                | WM_APP_DRAG
        ) {
            self.scene.activity(now);
        }
        match msg {
            WM_MOUSEMOVE => {
                if !self.tracking {
                    let mut t = TRACKMOUSEEVENT {
                        cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: hwnd,
                        dwHoverTime: 0,
                    };
                    // SAFETY: valid TRACKMOUSEEVENT for our window.
                    self.tracking = unsafe { TrackMouseEvent(&mut t) }.is_ok();
                }
                if self.drag.is_some() {
                    self.drag_move();
                } else {
                    let p = self.client_dip(lp);
                    self.scene.on_mouse_move(p, now);
                }
                self.dirty = true;
            }
            WM_MOUSELEAVE => {
                self.tracking = false;
                self.scene.on_mouse_leave(now);
                self.dirty = true;
            }
            WM_LBUTTONDOWN => {
                // SAFETY: capture for drag/click tracking.
                unsafe { SetCapture(hwnd) };
                let p = self.client_dip(lp);
                if !self.scene.is_open()
                    && !self.scene.menu_open()
                    && !self.scene.toast_action_hit(p, now)
                {
                    if p.dist(self.scene.env().node) <= 30.0 {
                        let mut pt = POINT::default();
                        // SAFETY: trivial query.
                        let _ = unsafe { GetCursorPos(&mut pt) };
                        self.drag = Some(Drag {
                            start: pt,
                            start_node: self.node_px,
                            moved: false,
                        });
                    }
                } else {
                    let a = self.scene.on_mouse_down(p, now);
                    self.handle(a);
                }
            }
            WM_LBUTTONUP => {
                // SAFETY: releasing our own capture.
                let _ = unsafe { ReleaseCapture() };
                if let Some(d) = self.drag.take() {
                    if d.moved {
                        self.finish_drag()
                    } else {
                        self.open(false)
                    }
                } else {
                    let p = self.client_dip(lp);
                    let a = self.scene.on_mouse_up(p, now, &self.store.collection);
                    self.handle(a);
                }
            }
            WM_CAPTURECHANGED => {
                // Capture taken away mid-drag (Alt+Tab, lock screen, a system dialog): no
                // button-up will follow, so stop here rather than let the node trail the pointer.
                if let Some(d) = self.drag.take()
                    && d.moved
                {
                    self.finish_drag();
                }
            }
            WM_RBUTTONUP | WM_CONTEXTMENU => {
                let p = self.client_dip(lp);
                let a = self.scene.on_context(p, now);
                self.handle(a);
            }
            WM_MOUSEWHEEL => {
                let delta = ((wp.0 >> 16) & 0xFFFF) as i16 as f32 / 120.0;
                self.scene.on_wheel(delta, now);
                self.request_icons();
                self.dirty = true;
            }
            WM_KEYDOWN | WM_SYSKEYDOWN => {
                let mods = Self::mods();
                if wp.0 == 0x0D && !self.scene.is_open() && !self.scene.menu_open() {
                    self.open(true);
                    return Some(LRESULT(0));
                }
                if let Some(k) = map_key(wp.0 as u32, mods) {
                    let a = self.scene.on_key(k, mods, now, &self.store.collection);
                    self.handle(a);
                    if msg == WM_SYSKEYDOWN && k == Key::Menu {
                        return Some(LRESULT(0));
                    }
                }
            }
            WM_CHAR => {
                let unit = wp.0 as u16;
                let ch = if (0xD800..0xDC00).contains(&unit) {
                    self.high_surrogate = Some(unit);
                    None
                } else if (0xDC00..0xE000).contains(&unit) {
                    self.high_surrogate
                        .take()
                        .and_then(|h| char::decode_utf16([h, unit]).next()?.ok())
                } else {
                    char::from_u32(u32::from(unit))
                };
                if let Some(c) = ch {
                    self.scene.on_char(c, now, &self.store.collection);
                    self.request_icons();
                    self.dirty = true;
                }
            }
            WM_WINDOWPOSCHANGING if !self.win.raised() => {
                // At rest, stay at desktop level even when Windows would bring us forward
                // (e.g. a click on the node activates it).
                // SAFETY: lParam is the WINDOWPOS being applied, valid for this message.
                let pos = unsafe { &mut *(lp.0 as *mut WINDOWPOS) };
                if pos.flags.0 & SWP_NOZORDER.0 == 0 {
                    pos.hwndInsertAfter = HWND_BOTTOM;
                }
                return None;
            }
            WM_ACTIVATE => {
                if (wp.0 & 0xFFFF) == 0 && !self.modal {
                    if self.scene.is_open() {
                        self.scene.close(now);
                    }
                    self.scene.dismiss_menu();
                    self.update_bounds();
                    self.dirty = true;
                }
            }
            WM_DISPLAYCHANGE | WM_DPICHANGED => self.refresh_monitors(),
            WM_SETTINGCHANGE => {
                self.refresh_monitors();
            }
            WM_COPYDATA => {
                // SAFETY: lParam points to the sender's COPYDATASTRUCT, valid for this message.
                let cds = unsafe { &*(lp.0 as *const COPYDATASTRUCT) };
                let len = cds.cbData as usize;
                if cds.dwData != COPYDATA_ADD
                    || cds.lpData.is_null()
                    || !len.is_multiple_of(2)
                    || len > COPYDATA_MAX
                {
                    return None;
                }
                // SAFETY: the system guarantees `cbData` readable bytes at `lpData`.
                let bytes = unsafe { std::slice::from_raw_parts(cds.lpData as *const u8, len) };
                let paths = decode_add_paths(bytes);
                log::info!("--add from another launch: {} paths", paths.len());
                self.spawn_drop(paths, Vec::new());
                return Some(LRESULT(1));
            }
            WM_APP_WORKER | WM_APP_DRAG => self.drain_inboxes(),
            WM_APP_SHOW => self.open(true),
            WM_APP_SETTINGS => self.open_settings(),
            WM_TIMER if wp.0 == TIMER_REVEAL => self.check_reveal(),
            WM_TIMER if wp.0 == TIMER_FULLSCREEN => {
                // SAFETY: one-shot timer of our own window.
                unsafe {
                    let _ = KillTimer(Some(self.win.hwnd), TIMER_FULLSCREEN);
                }
                self.check_fullscreen();
            }
            WM_APP_APPBAR if wp.0 as u32 == ABN_FULLSCREENAPP => {
                if lp.0 != 0 {
                    // Give the full-screen window a moment to become foreground before checking.
                    // SAFETY: timer on our own window.
                    unsafe {
                        SetTimer(Some(self.win.hwnd), TIMER_FULLSCREEN, 300, None);
                    }
                } else {
                    self.leave_fullscreen();
                }
            }
            WM_HOTKEY => {
                if self.scene.is_open() {
                    self.scene.close(now);
                } else {
                    self.open(true);
                }
                self.dirty = true;
            }
            WM_APP_TRAY => match (lp.0 & 0xFFFF) as u32 {
                WM_LBUTTONUP => self.open(true),
                WM_RBUTTONUP | WM_CONTEXTMENU => self.tray_menu(),
                _ => {}
            },
            WM_DESTROY if hwnd == self.win.hwnd => {
                self.shutdown();
                // SAFETY: ends the message loop.
                unsafe { PostQuitMessage(0) };
            }
            m if self.tray.as_ref().is_some_and(|t| t.taskbar_created == m) => {
                if let Some(t) = &self.tray {
                    t.add();
                }
                // Explorer restarted: it shows the desktop icons again and forgot our appbar.
                self.icons_hidden_by_us = false;
                system::register_fullscreen_notifications(self.win.hwnd, WM_APP_APPBAR);
                self.apply_system_settings();
                return None;
            }
            _ => return None,
        }
        Some(LRESULT(0))
    }

    // ---- tray, hotkey, settings ----------------------------------------------------------

    fn register_hotkey(&mut self) -> bool {
        let hk = self.store.collection.settings.hotkey;
        let result = tray::register_hotkey(self.win.hwnd, hk);
        self.hotkey_ok = result.is_ok();
        match result {
            Ok(()) => true,
            Err(e) => {
                log::warn!("hotkey {hk} unavailable: {e}");
                let now = self.now();
                self.scene.show_toast(
                    format!("Shortcut {hk} is used by another app · choose one in Settings"),
                    Vec::new(),
                    now,
                );
                false
            }
        }
    }

    fn autostart_command() -> Option<String> {
        let exe = std::env::current_exe().ok()?;
        Some(format!("\"{}\" --autostart", exe.display()))
    }

    fn apply_autostart(&mut self) {
        let on = self.store.collection.settings.autostart;
        let r = if on {
            Self::autostart_command()
                .map_or(Ok(()), |c| system::set_autostart(AUTOSTART_NAME, Some(&c)))
        } else {
            system::set_autostart(AUTOSTART_NAME, None)
        };
        if let Err(e) = r {
            log::error!("autostart: {e:#}");
        }
    }

    fn tray_menu(&mut self) {
        let Some(t) = &self.tray else { return };
        let items = [
            MenuItem::Item {
                id: 1,
                label: "Show Orbit",
                enabled: true,
            },
            MenuItem::Item {
                id: 2,
                label: "Settings…",
                enabled: true,
            },
            MenuItem::Item {
                id: 3,
                label: "Restore desktop icons",
                enabled: self.icons_hidden_by_us,
            },
            MenuItem::Separator,
            MenuItem::Item {
                id: 9,
                label: "Quit Orbit",
                enabled: true,
            },
        ];
        match t.menu(&items) {
            Some(1) => self.open(true),
            Some(2) => self.open_settings(),
            Some(3) => {
                self.store.collection.settings.hide_desktop_icons = false;
                self.apply_system_settings();
                self.save();
                if let Some(s) = &mut self.settings {
                    s.view.refresh(&self.store.collection);
                    self.settings_dirty = true;
                }
            }
            Some(9) => {
                // SAFETY: posted (not sent) so WM_DESTROY runs outside this borrow and ends the app.
                unsafe {
                    let _ = PostMessageW(Some(self.win.hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
                }
            }
            _ => {}
        }
    }

    /// Releases system resources before exit.
    fn shutdown(&mut self) {
        if let Some(t) = self.tray.take() {
            t.remove();
        }
        tray::unregister_hotkey(self.win.hwnd);
        system::unregister_fullscreen_notifications(self.win.hwnd);
        if self.icons_hidden_by_us {
            system::set_desktop_icons_visible(true);
            self.icons_hidden_by_us = false;
        }
        if let Some(s) = self.settings.take() {
            // SAFETY: destroying our own settings window.
            unsafe {
                let _ = DestroyWindow(s.win.hwnd);
            }
        }
        // SAFETY: undo RegisterDragDrop for our window.
        unsafe {
            let _ = RevokeDragDrop(self.win.hwnd);
        }
        // Everything queued is on disk before the process ends.
        self.saver.flush();
    }

    fn settings_client_px(&self) -> (i32, i32) {
        let m = self.monitor();
        let s = m.scale();
        let view_h = SettingsView::new(&self.store.collection).max_content_height();
        // Tall pages (the usage leaderboard) scroll rather than making a huge window.
        let h = view_h
            .min(settings_view::MAX_HEIGHT)
            .min(m.work.h / s - 80.0)
            .max(320.0);
        (
            (settings_view::WIDTH * s).min(m.work.w - 32.0).round() as i32,
            (h * s).round() as i32,
        )
    }

    pub fn open_settings(&mut self) {
        if let Some(s) = &self.settings {
            // SAFETY: bring the existing settings window forward.
            unsafe {
                let _ = ShowWindow(s.win.hwnd, SW_RESTORE);
                let _ = SetForegroundWindow(s.win.hwnd);
            }
            return;
        }
        let m = self.monitor();
        let client = self.settings_client_px();
        let center = (
            (m.work.x + m.work.w / 2.0) as i32,
            (m.work.y + m.work.h / 2.0) as i32,
        );
        match HostWindow::create_settings(&self.gfx, Some(wndproc), client, center, m.dpi) {
            Ok(win) => {
                // SAFETY: share the App pointer with the settings window, then show it.
                unsafe {
                    let ptr = GetWindowLongPtrW(self.win.hwnd, GWLP_USERDATA);
                    SetWindowLongPtrW(win.hwnd, GWLP_USERDATA, ptr);
                    let _ = ShowWindow(win.hwnd, SW_SHOW);
                    let _ = SetForegroundWindow(win.hwnd);
                }
                let mut view = SettingsView::new(&self.store.collection);
                view.width = client.0 as f32 / m.scale();
                if !self.hotkey_ok {
                    view.hotkey_error = Some("In use by another app · click it to change".into());
                }
                self.settings = Some(SettingsWin {
                    win,
                    view,
                    dpi: m.dpi,
                    scan: None,
                });
                self.settings_dirty = true;
            }
            Err(e) => log::error!("settings window: {e:#}"),
        }
    }

    fn close_settings(&mut self) {
        if let Some(s) = self.settings.take() {
            // SAFETY: destroying our own settings window.
            unsafe {
                let _ = DestroyWindow(s.win.hwnd);
            }
        }
    }

    fn render_settings(&mut self) {
        let leaders: Vec<ItemId> = self
            .settings
            .as_ref()
            .map(|s| s.view.usage.leaders.iter().map(|l| l.id).collect())
            .unwrap_or_default();
        self.request_icons_for(leaders);
        let Some(s) = &mut self.settings else { return };
        let k = s.dpi as f32 / 96.0;
        let (w, h) = s.win.size();
        let size = (w as f32 / k, h as f32 / k);
        s.view.width = size.0;
        s.view.clamp_scroll(size.1);
        let settings = &self.store.collection.settings;
        let view = &s.view;
        if let Err(e) = s.win.render(&self.gfx, s.dpi as f32, |g| {
            settings_draw::draw_settings(g, view, settings, size)
        }) {
            self.on_gfx_error("settings render", e);
        }
    }

    fn settings_point(&self, lp: LPARAM) -> PointF {
        let (x, y) = lparam_point(lp);
        let k = self.settings.as_ref().map_or(1.0, |s| s.dpi as f32 / 96.0);
        PointF::new(x as f32 / k, y as f32 / k)
    }

    fn hotkey_mods() -> u32 {
        use crate::model::settings::{MOD_ALT, MOD_CONTROL, MOD_SHIFT, MOD_WIN};
        let mut m = 0;
        if key_down(VK_CONTROL) {
            m |= MOD_CONTROL;
        }
        if key_down(VK_MENU) {
            m |= MOD_ALT;
        }
        if key_down(VK_SHIFT) {
            m |= MOD_SHIFT;
        }
        if key_down(VK_LWIN) || key_down(VK_RWIN) {
            m |= MOD_WIN;
        }
        m
    }

    fn on_settings_message(&mut self, msg: u32, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
        let view_h = self
            .settings
            .as_ref()
            .map_or(0.0, |s| s.win.size().1 as f32 / (s.dpi as f32 / 96.0));
        let action = match msg {
            WM_SIZE => {
                let (w, h) = ((lp.0 & 0xFFFF) as u32, ((lp.0 >> 16) & 0xFFFF) as u32);
                if let Some(s) = &mut self.settings
                    && w > 0
                    && h > 0
                    && let Err(e) = s.win.resize(&self.gfx, w, h)
                {
                    self.on_gfx_error("settings resize", e);
                }
                SettingsAction::None
            }
            WM_DPICHANGED => {
                let dpi = (wp.0 & 0xFFFF) as u32;
                // SAFETY: lParam is the suggested RECT for the new DPI.
                let r = unsafe { *(lp.0 as *const RECT) };
                if let Some(s) = &mut self.settings {
                    s.dpi = dpi;
                    s.win.invalidate_target();
                    // SAFETY: applying the suggested window rect.
                    unsafe {
                        let _ = SetWindowPos(
                            s.win.hwnd,
                            None,
                            r.left,
                            r.top,
                            r.right - r.left,
                            r.bottom - r.top,
                            SWP_NOZORDER | SWP_NOACTIVATE,
                        );
                    }
                }
                SettingsAction::None
            }
            WM_MOUSEMOVE => {
                let p = self.settings_point(lp);
                if let Some(s) = &mut self.settings {
                    s.view.hover = s.view.hit(p);
                    s.view.hover_tab = s.view.tab_rects().iter().position(|r| r.contains(p));
                }
                SettingsAction::None
            }
            WM_LBUTTONDOWN => {
                let p = self.settings_point(lp);
                let settings = &mut self.store.collection.settings;
                self.settings
                    .as_mut()
                    .map_or(SettingsAction::None, |s| s.view.click(p, settings))
            }
            WM_MOUSEWHEEL => {
                let delta = ((wp.0 >> 16) & 0xFFFF) as i16 as f32 / 120.0;
                if let Some(s) = &mut self.settings {
                    s.view.scroll -= delta * 60.0;
                    s.view.clamp_scroll(view_h);
                }
                SettingsAction::None
            }
            WM_KEYDOWN | WM_SYSKEYDOWN => {
                let vk = wp.0 as u32;
                let shift = key_down(VK_SHIFT);
                let mods = Self::hotkey_mods();
                let settings = &mut self.store.collection.settings;
                let Some(s) = &mut self.settings else {
                    return None;
                };
                if s.view.capturing() {
                    s.view.capture_key(vk, mods, settings)
                } else if s.view.editing_group() {
                    let k = match vk {
                        0x08 => Some(EditKey::Backspace),
                        0x2E => Some(EditKey::Delete),
                        0x25 => Some(EditKey::Left),
                        0x27 => Some(EditKey::Right),
                        0x24 => Some(EditKey::Home),
                        0x23 => Some(EditKey::End),
                        0x0D => Some(EditKey::Enter),
                        0x1B => Some(EditKey::Escape),
                        _ => None,
                    };
                    k.map_or(SettingsAction::None, |k| s.view.edit_key(k))
                } else if key_down(VK_CONTROL) && matches!(vk, 0x09 | 0x21 | 0x22) {
                    // Ctrl+Tab / Ctrl+PageDown: next tab; with Shift / PageUp: previous.
                    s.view.next_tab(if shift || vk == 0x21 { -1 } else { 1 });
                    SettingsAction::None
                } else {
                    match vk {
                        0x1B => SettingsAction::Close,
                        0x09 if shift => {
                            s.view.focus_prev();
                            SettingsAction::None
                        }
                        0x09 | 0x28 => {
                            s.view.focus_next();
                            SettingsAction::None
                        }
                        0x26 => {
                            s.view.focus_prev();
                            SettingsAction::None
                        }
                        0x20 | 0x0D => s.view.activate(settings),
                        0x25 => s.view.adjust(-1, settings),
                        0x27 => s.view.adjust(1, settings),
                        _ => {
                            return if msg == WM_SYSKEYDOWN {
                                None
                            } else {
                                Some(LRESULT(0))
                            };
                        }
                    }
                }
            }
            WM_CHAR => {
                if let (Some(s), Some(c)) = (&mut self.settings, char::from_u32(wp.0 as u32)) {
                    s.view.edit_char(c);
                }
                SettingsAction::None
            }
            WM_CLOSE => SettingsAction::Close,
            _ => return None,
        };
        if let Some(s) = &mut self.settings
            && matches!(msg, WM_KEYDOWN | WM_SYSKEYDOWN)
        {
            s.view.scroll_into_view(view_h);
        }
        self.apply_settings_action(action);
        self.settings_dirty = true;
        Some(LRESULT(0))
    }

    fn apply_settings_action(&mut self, action: SettingsAction) {
        let now = self.now();
        match action {
            SettingsAction::None => return,
            SettingsAction::Close => {
                self.close_settings();
                return;
            }
            SettingsAction::Changed => {
                let freeze = self.store.collection.settings.freeze;
                if freeze != self.store.collection.frozen_order.is_some() {
                    ranking::set_freeze(&mut self.store.collection, freeze);
                }
                if system::autostart_command(AUTOSTART_NAME).is_some()
                    != self.store.collection.settings.autostart
                {
                    self.apply_autostart();
                }
                self.apply_env();
                self.apply_system_settings();
            }
            SettingsAction::HotkeyChanged => {
                let ok = self.register_hotkey();
                if let Some(s) = &mut self.settings {
                    s.view.hotkey_error =
                        (!ok).then(|| "In use by another app · try another".to_string());
                }
            }
            SettingsAction::RestoreAllToDesktop => {
                let ids: Vec<ItemId> = Desktops::current()
                    .map(|d| {
                        desktop::missing_from_desktop(&self.store.collection.items, &d)
                            .iter()
                            .map(|i| i.id)
                            .collect()
                    })
                    .unwrap_or_default();
                if ids.is_empty() {
                    self.scene.show_toast(
                        "Nothing to restore · every icon added from the desktop is still there"
                            .into(),
                        Vec::new(),
                        now,
                    );
                } else {
                    self.restore_to_desktop(&ids);
                }
                self.dirty = true;
                return;
            }
            SettingsAction::CheckShortcuts => {
                self.check_shortcuts();
                return;
            }
            SettingsAction::RestoreCopy(id) | SettingsAction::LocateTarget(id) => {
                let Some(owner) = self.settings.as_ref().map(|s| s.win.hwnd) else {
                    return;
                };
                let result = if matches!(action, SettingsAction::RestoreCopy(_)) {
                    health::restore_copy(&self.store, id).map(|_| true)
                } else {
                    self.locate_target(id, owner)
                };
                match result {
                    Ok(true) => {
                        self.reload_icon(id);
                        self.request_icons();
                        self.check_shortcuts();
                    }
                    Ok(false) => {}
                    Err(e) => {
                        if let Some(s) = &mut self.settings {
                            s.shortcut_report(&format!("Repair failed: {e}"), Vec::new());
                        }
                    }
                }
                return;
            }
            SettingsAction::ResetUsage => {
                ranking::reset_usage(&mut self.store.collection);
                self.scene
                    .show_toast("Usage history cleared".into(), Vec::new(), now);
                if let Some(s) = &mut self.settings {
                    s.view.refresh(&self.store.collection);
                }
            }
            SettingsAction::CreateGroup(label) => {
                self.group_command(GroupCommand::Create(label));
                return;
            }
            SettingsAction::OpenDataFolder => {
                let spec = launch::LaunchSpec {
                    file: system::explorer_path().to_string_lossy().into_owned(),
                    params: Some(format!("\"{}\"", self.store.dir.display())),
                    dir: None,
                };
                if let Err(e) = launch::launch(&spec) {
                    self.scene.show_toast(
                        format!("Couldn't open the folder: {}", e.message),
                        Vec::new(),
                        now,
                    );
                }
                return;
            }
            SettingsAction::Export => {
                let owner = self.settings.as_ref().map_or(self.win.hwnd, |s| s.win.hwnd);
                let path = system::file_dialog(
                    owner,
                    system::Pick::Save,
                    "Export Orbit backup",
                    &[("Orbit backup", "*.json")],
                    Some("orbit-backup.json"),
                );
                if let Some(p) = path {
                    match self.store.export(&p) {
                        Ok(()) => self.scene.show_toast(
                            format!("Backup saved to {}", p.display()),
                            Vec::new(),
                            now,
                        ),
                        Err(e) => {
                            self.scene
                                .show_toast(format!("Export failed: {e}"), Vec::new(), now)
                        }
                    }
                }
                return;
            }
            SettingsAction::Import => {
                let owner = self.settings.as_ref().map_or(self.win.hwnd, |s| s.win.hwnd);
                let path = system::file_dialog(
                    owner,
                    system::Pick::File,
                    "Import Orbit backup",
                    &[("Orbit backup", "*.json")],
                    None,
                );
                let Some(p) = path else { return };
                match self.saver.import(&mut self.store, &p) {
                    Ok(()) => {
                        // Imported IDs can identify different targets. Discard completions
                        // and transient UI state from the collection they belonged to.
                        self.undo = None;
                        self.launch_inbox = Inbox::default();
                        self.drop_inbox = Inbox::default();
                        self.launching.clear();
                        (self.worker, self.worker_inbox) = icon_worker(self.win.hwnd.0 as isize);
                        self.icon_failed.clear();
                        self.scene = Scene::new(self.scene.env().clone());
                        self.gfx.clear_backdrop();
                        self.gfx.clear_icons();
                        self.requested.clear();
                        self.checked.clear();
                        self.register_hotkey();
                        self.apply_autostart();
                        self.refresh_monitors();
                        self.apply_system_settings();
                        if let Some(s) = &mut self.settings {
                            s.scan = None;
                            s.view.refresh(&self.store.collection);
                        }
                        self.scene
                            .show_toast("Backup restored".into(), Vec::new(), now);
                    }
                    Err(e) => {
                        self.scene
                            .show_toast(format!("Import failed: {e:#}"), Vec::new(), now)
                    }
                }
                return;
            }
            SettingsAction::DeleteGroup(g) => {
                self.store.delete_group(&g);
                if let Some(s) = &mut self.settings {
                    s.view.refresh(&self.store.collection);
                }
                self.scene.groups_changed(now, &self.store.collection);
            }
            SettingsAction::RenameGroup(g, label) => {
                if !self.store.rename_group(&g, &label) {
                    self.scene.show_toast(
                        format!("A group named {label} already exists"),
                        Vec::new(),
                        now,
                    );
                }
                if let Some(s) = &mut self.settings {
                    s.view.refresh(&self.store.collection);
                }
            }
        }
        self.save();
        self.dirty = true;
    }

    /// Applies desktop-integration settings (full-screen yield, desktop icons, idle delay).
    fn apply_system_settings(&mut self) {
        let s = self.store.collection.settings.clone();
        self.scene.set_idle_ms(f64::from(s.idle_secs) * 1000.0);
        let now = self.now();
        self.scene
            .set_idle_alpha(f32::from(s.idle_opacity) / 100.0, now);
        if s.hide_desktop_icons && !self.icons_hidden_by_us {
            // Only hide what is visible, so turning the option off restores the user's own state.
            if system::desktop_icons_visible() == Some(true)
                && system::set_desktop_icons_visible(false)
            {
                self.icons_hidden_by_us = true;
            }
        } else if !s.hide_desktop_icons && self.icons_hidden_by_us {
            system::set_desktop_icons_visible(true);
            self.icons_hidden_by_us = false;
        }
        if !s.yield_fullscreen && self.fullscreen_hidden {
            self.leave_fullscreen();
        }
        self.update_reveal_timer();
    }

    fn update_reveal_timer(&mut self) {
        // While the launcher rests at desktop level, watch for drags (so the node can come up as
        // a drop target) and, when it is hidden, for the pointer coming close.
        let want = !self.fullscreen_hidden && !self.win.raised() || self.drag_raise;
        let want = want || self.scene.is_hidden() && !self.fullscreen_hidden;
        if want == self.reveal_timer {
            return;
        }
        self.reveal_press = None;
        // SAFETY: low-rate timer on our own window, only while the launcher is at rest.
        unsafe {
            if want {
                SetTimer(Some(self.win.hwnd), TIMER_REVEAL, REVEAL_POLL_MS, None);
            } else {
                let _ = KillTimer(Some(self.win.hwnd), TIMER_REVEAL);
            }
        }
        self.reveal_timer = want;
    }

    /// At rest the launcher sits at desktop level, beneath every window. It comes to the front
    /// while it is in use: open (or closing), a menu/popover/toast is up, the node is being
    /// moved, or a drag-and-drop is in progress (so it can be a drop target).
    fn update_z(&mut self) {
        let in_use = self.scene.phase() != Phase::Resting
            || self.scene.menu_open()
            || self.scene.toast_rect().is_some()
            || self.drag.is_some()
            || self.drag_raise;
        let want = in_use && !self.fullscreen_hidden;
        if want != self.win.raised() {
            log::debug!(
                "z: raised={want} phase={:?} menu={} toast={} drag={} ole={}",
                self.scene.phase(),
                self.scene.menu_open(),
                self.scene.toast_rect().is_some(),
                self.drag.is_some(),
                self.drag_raise
            );
        }
        self.win.set_raised(want);
    }

    fn check_reveal(&mut self) {
        let mut pt = POINT::default();
        // SAFETY: trivial query of the cursor position; nothing is recorded.
        let _ = unsafe { GetCursorPos(&mut pt) };
        // Drags are detected precisely below (OLE drag-and-drop only), so the generic
        // "button held and moved" heuristic is not used: moving a window or selecting text must
        // not pull the node up.
        let button = false;
        let s = self.scale();
        let input = RevealInput {
            node: self.node_px,
            radius: REVEAL_RADIUS_DIP * s,
            drag_threshold: 24.0 * s,
            area_enabled: self.store.collection.settings.activation_area,
        };
        let (reveal, press) = reveal_check(
            &input,
            PointF::new(pt.x as f32, pt.y as f32),
            button,
            self.reveal_press,
        );
        self.reveal_press = press;
        let dragging = system::ole_drag_in_progress();
        if dragging != self.drag_raise {
            self.drag_raise = dragging;
            self.update_z();
        }
        if (reveal || dragging) && self.scene.is_hidden() {
            let now = self.now();
            self.scene.activity(now);
            self.dirty = true;
        }
    }

    fn check_fullscreen(&mut self) {
        if !self.store.collection.settings.yield_fullscreen || self.fullscreen_hidden {
            return;
        }
        if system::fullscreen_app_on_monitor(self.node_px.x as i32, self.node_px.y as i32) {
            let now = self.now();
            self.scene.hide_now(now);
            self.fullscreen_hidden = true;
            // SAFETY: hiding our own window.
            unsafe {
                let _ = ShowWindow(self.win.hwnd, SW_HIDE);
            }
            log::info!("full-screen app detected; Orbit steps aside");
        }
    }

    fn leave_fullscreen(&mut self) {
        if !self.fullscreen_hidden {
            return;
        }
        self.fullscreen_hidden = false;
        // SAFETY: re-showing our own window without activating it.
        unsafe {
            let _ = ShowWindow(self.win.hwnd, SW_SHOWNOACTIVATE);
        }
        let now = self.now();
        self.scene.activity(now);
        self.dirty = true;
    }

    fn on_drag(&mut self, e: DragEvent) {
        let now = self.now();
        match e {
            DragEvent::Enter { compatible: true } => self.scene.drag_enter(now),
            DragEvent::Enter { compatible: false } => {}
            DragEvent::Leave => self.scene.drag_leave(now),
            DragEvent::Drop { paths, urls, .. } => self.spawn_drop(paths, urls),
        }
        self.update_bounds();
    }

    /// Reads dropped (or `--add`ed) paths and links on a worker; the result arrives through
    /// `drop_inbox`.
    fn spawn_drop(&self, paths: Vec<PathBuf>, urls: Vec<String>) {
        let inbox = self.drop_inbox.clone();
        let hwnd_bits = self.win.hwnd.0 as isize;
        let spawned = std::thread::Builder::new()
            .name("orbit-drop".into())
            .spawn(move || {
                // SAFETY: COM for this short-lived worker thread (shell link parsing).
                let com = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok();
                let batch = prepare_drop(&paths, &urls);
                inbox.push_and_wake(batch, hwnd_bits, WM_APP_WORKER);
                if com {
                    // SAFETY: balances the successful CoInitializeEx above.
                    unsafe { CoUninitialize() };
                }
            });
        if let Err(e) = spawned {
            log::error!("drop worker failed to start: {e}");
        }
    }

    /// Handles everything queued by the icon worker, the drop target and drop workers.
    fn check_shortcuts(&mut self) {
        let Some(s) = &mut self.settings else { return };
        if s.scan.is_some() {
            return;
        }
        let items = self.store.collection.items.clone();
        let dir = self.store.dir.clone();
        let hwnd = self.win.hwnd.0 as isize;
        let scan = Inbox::default();
        let sender = scan.clone();
        match std::thread::Builder::new()
            .name("orbit-check".into())
            .spawn(move || {
                sender.push_and_wake(health::scan(&dir, &items), hwnd, WM_APP_WORKER);
            }) {
            Ok(_) => {
                s.scan = Some(scan);
                s.shortcut_report("Checking shortcuts...", Vec::new());
            }
            Err(e) => s.shortcut_report(&format!("Could not start check: {e}"), Vec::new()),
        }
        self.settings_dirty = true;
    }

    fn finish_shortcut_check(&mut self) {
        use settings_view::{Kind, Row};
        let Some(s) = self.settings.as_mut() else {
            return;
        };
        let Some(results) = s.scan.as_ref().and_then(|q| q.drain().pop()) else {
            return;
        };
        s.scan = None;
        let mut rows = Vec::new();
        for result in results {
            let Some(it) = self.store.item(result.id) else {
                continue;
            };
            if it.target != result.target || it.origin != result.origin {
                continue;
            }
            let (hint, kind) = match result.problem {
                Problem::MissingCopy { can_restore: true } => {
                    ("Orbit copy missing".into(), Kind::RestoreCopy(it.id))
                }
                Problem::MissingCopy { can_restore: false } => (
                    "Orbit copy missing; original unavailable".into(),
                    Kind::Note,
                ),
                Problem::MissingTarget => ("Destination missing".into(), Kind::LocateTarget(it.id)),
                Problem::Unavailable(error) => (error, Kind::Note),
            };
            let row = if kind == Kind::Note {
                Row {
                    label: format!("{} - {hint}", it.name),
                    hint: None,
                    kind,
                }
            } else {
                Row {
                    label: it.name.clone(),
                    hint: Some(hint),
                    kind,
                }
            };
            rows.push(row);
        }
        let status = match rows.len() {
            0 => "No missing copies or destinations found".into(),
            1 => "1 issue found".into(),
            n => format!("{n} issues found"),
        };
        s.shortcut_report(&status, rows);
        self.settings_dirty = true;
    }

    fn drain_inboxes(&mut self) {
        for request in self.accessibility.requests.drain() {
            self.accessibility_action(request);
        }
        self.finish_shortcut_check();
        for r in self.worker_inbox.drain() {
            self.on_worker(r);
        }
        if std::mem::take(&mut self.labels_stale) {
            self.scene.refresh_from(&self.store.collection);
        }
        for (id, r) in self.launch_inbox.drain() {
            self.on_launched(id, r);
        }
        for e in self.save_errors.drain() {
            let now = self.now();
            self.scene
                .show_toast(format!("Couldn't save changes: {e}"), Vec::new(), now);
            self.update_bounds();
        }
        for e in self.drag_inbox.drain() {
            self.on_drag(e);
        }
        for batch in self.drop_inbox.drain() {
            self.on_drop_ready(batch);
        }
    }

    fn accessibility_action(&mut self, request: AccessibilityRequest) {
        let now = self.now();
        self.scene.activity(now);
        match request {
            AccessibilityRequest::Open if !self.scene.menu_open() => self.open(true),
            AccessibilityRequest::FocusLauncher if !self.scene.is_open() => unsafe {
                let _ = SetForegroundWindow(self.win.hwnd);
            },
            _ if !self.scene.search_available() => return,
            AccessibilityRequest::FocusSearch => {
                unsafe {
                    let _ = SetForegroundWindow(self.win.hwnd);
                }
                self.scene.focus_search();
            }
            AccessibilityRequest::SetSearch(value) => {
                self.scene
                    .replace_search(&value, now, &self.store.collection)
            }
            AccessibilityRequest::SelectText(anchor, caret) => {
                self.scene.focus_search();
                self.scene.search_field_mut().set_selection(anchor, caret);
            }
            AccessibilityRequest::Result(id, action) if self.scene.focus_result(id, now) => {
                if action == accesskit::Action::Click {
                    self.handle(SceneAction::Launch(id));
                } else {
                    unsafe {
                        let _ = SetForegroundWindow(self.win.hwnd);
                    }
                }
            }
            _ => return,
        }
        self.request_icons();
        self.dirty = true;
    }

    /// A drop worker finished reading: add the items, confirm, and animate them in.
    fn on_drop_ready(&mut self, batch: DropBatch) {
        let now = self.now();
        let report = commit_drop(&mut self.store, batch);
        if !report.added.is_empty() {
            self.save();
        }
        log::info!(
            "drop: {} added, {} duplicates, {} failed",
            report.added.len(),
            report.duplicates.len(),
            report.failed.len()
        );
        for (n, why) in &report.failed {
            log::warn!("could not add {n}: {why}");
        }
        self.scene.refresh_from(&self.store.collection);
        let px = self.icon_px();
        for id in &report.added {
            if self.requested.insert(*id)
                && let Some(src) = self.icon_source(*id)
            {
                self.worker.request_icon(*id, src, px);
            }
        }
        self.scene.fly_in(&report.added, now);
        self.scene
            .show_toast(actions::drop_message(&report), report.added.clone(), now);
        self.update_bounds();
    }

    /// Milliseconds until the scene needs attention without input (toast fade).
    pub fn next_wakeup(&self) -> Option<f64> {
        let scene = self.scene.next_wakeup(self.now());
        if !self.device_lost {
            return scene;
        }
        let retry = (self.last_recovery + RECOVERY_INTERVAL_MS - self.now()).max(1.0);
        Some(scene.map_or(retry, |s| s.min(retry)))
    }

    fn drag_move(&mut self) {
        let Some(d) = &mut self.drag else { return };
        let mut pt = POINT::default();
        // SAFETY: trivial query.
        let _ = unsafe { GetCursorPos(&mut pt) };
        let (dx, dy) = ((pt.x - d.start.x) as f32, (pt.y - d.start.y) as f32);
        let s = self.mons.get(self.mon).map_or(1.0, MonitorInfo::scale);
        if !d.moved && (dx * dx + dy * dy).sqrt() < DRAG_THRESHOLD_DIP * s {
            return;
        }
        d.moved = true;
        let raw = PointF::new(d.start_node.x + dx, d.start_node.y + dy);
        let mut changed = false;
        if let Some(m) = system::monitor_at(raw.x as i32, raw.y as i32) {
            // Monitors are only enumerated again when the node crosses onto another one (or
            // its work area changed), not on every mouse move.
            if self.mons.get(self.mon) != Some(&m) {
                self.mons = system::monitors();
                self.mon = self.mons.iter().position(|x| x.id == m.id).unwrap_or(0);
                changed = true;
            }
            let p = NodePlacement::from_point(&m, raw);
            let (_, c) = resolve(Some(&p), &self.mons);
            self.node_px = c;
        }
        if changed {
            self.apply_env();
        } else {
            let node = self.dip_from_px(self.node_px.x, self.node_px.y);
            self.scene.set_node(node);
            self.dirty = true;
        }
        self.update_bounds();
    }

    fn finish_drag(&mut self) {
        let m = self.monitor();
        self.store.collection.settings.placement =
            Some(NodePlacement::from_point(&m, self.node_px));
        self.save();
        // The drag only moved the node; bring the rest of the environment (and icons, if the
        // new monitor has another scale) up to date once.
        self.apply_env();
        self.request_icons();
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg == WM_NCCREATE {
        // SAFETY: lp points to the CREATESTRUCTW for this window.
        let cs = unsafe { &*(lp.0 as *const CREATESTRUCTW) };
        if !cs.lpCreateParams.is_null() {
            // SAFETY: storing the creation parameter as user data.
            unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, cs.lpCreateParams as isize) };
        }
    }
    // SAFETY: GWLP_USERDATA holds a pointer to the RefCell<App> owned by `run` (or 0).
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *const RefCell<App>;
    if !ptr.is_null() {
        // SAFETY: the RefCell outlives the window; re-entrant calls fall through to the default.
        let cell = unsafe { &*ptr };
        if let Ok(mut app) = cell.try_borrow_mut()
            && let Some(r) = app.on_message(hwnd, msg, wp, lp)
        {
            return r;
        }
    }
    // SAFETY: default handling.
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}

/// Runs the message loop until quit. Frames are rendered only while something animates.
pub fn run(app: Rc<RefCell<App>>) {
    let mut msg = MSG::default();
    loop {
        // SAFETY: standard message pump.
        unsafe {
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                if msg.message == WM_QUIT {
                    return;
                }
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        let (more, wake) = app
            .try_borrow_mut()
            .map(|mut a| (a.frame(), a.next_wakeup()))
            .unwrap_or((false, None));
        if !more {
            let timeout = wake.map_or(INFINITE, |ms| ms.ceil().clamp(1.0, 3_600_000.0) as u32);
            // SAFETY: blocks until input or the timeout (no CPU while idle).
            unsafe {
                MsgWaitForMultipleObjectsEx(None, timeout, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn add_paths_survive_the_trip_to_the_running_instance() {
        let paths = vec![
            PathBuf::from(r"C:\Users\me\Desktop\Blender.lnk"),
            PathBuf::from(r"D:\Games\Spiel - Aerger\start.exe"),
        ];
        let bytes = encode_add_paths(&paths);
        assert_eq!(bytes.len() % 2, 0);
        assert_eq!(decode_add_paths(&bytes), paths);
        assert!(decode_add_paths(&[]).is_empty());
        // A stray odd byte or doubled separators never produce empty paths.
        assert_eq!(decode_add_paths(&[0, 0, 0, 0, 65, 0, 0, 0, 7]).len(), 1);
    }
}
