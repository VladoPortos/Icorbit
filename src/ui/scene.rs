//! Launcher state machine: open/close/paging/hover/keyboard. Pure (no Win32), driven by the app
//! with DIP coordinates in work-area space and a millisecond clock.
//!
//! The list of items is captured when the fan opens and never reordered while it is open; ranking
//! changes apply on the next open.

use std::collections::HashMap;
use std::rc::Rc;

use crate::anim::{Anim, FOLDED_SCALE, HOVER_MS, Motion, TileAnim, ease_out_back, ease_out_cubic};
use crate::layout::fan::{FanInput, FanLayout, HOVER_SCALE, TileSlot};
use crate::layout::grid::{CELL, CELL_GAP, GridLayout};
use crate::layout::{PointF, RectF};
use crate::model::item::{GroupId, ItemId};
use crate::model::ranking;
use crate::model::search;
use crate::model::settings::FanDirection;
use crate::model::store::Collection;
use crate::ui::draw::{
    ArcVisual, CaptionVisual, ControlsVisual, Frame, GridCellVisual, GridVisual, MenuRow,
    MenuVisual, PopoverVisual, TileVisual, ToastVisual,
};
use crate::ui::parts;
use crate::ui::textfield::TextField;

/// Text width measurement `(text, bold) -> DIPs`; `None` uses an approximation (tests).
pub type Measure = Rc<dyn Fn(&str, bool) -> f32>;

#[derive(Clone)]
pub struct SceneEnv {
    pub work_area: RectF,
    pub node: PointF,
    pub motion: Motion,
    pub measure: Option<Measure>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Resting,
    Opening,
    Open,
    Closing,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TabKind {
    Frequent,
    Recent,
    Group(GroupId),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Focus {
    None,
    Search,
    Tiles,
    Tabs,
    All,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Hot {
    Tile(usize),
    Tab(usize),
    TabPage(usize),
    Page(usize),
    Settings,
    ClearSearch,
    GridBack,
    Search,
    All,
    Node,
    Controls,
    GridCell(usize),
    Chip(usize),
    GridSearch,
    Panel,
    Menu,
    /// The + chip (new group).
    ChipAdd,
    /// "Done" chip that leaves edit mode.
    ChipDone,
    /// The action ("Undo") on the current toast.
    ToastAction,
}

/// "All shortcuts" panel state. `all` is captured when shown; `ids` is the filtered view.
struct Grid {
    all: Vec<ItemId>,
    ids: Vec<ItemId>,
    chips: Vec<(Chip, String)>,
    chip: usize,
    selected: Option<usize>,
    scroll: Anim,
    alpha: Anim,
    anchor: PointF,
    max_h: f32,
    /// Rows the group chips wrap onto (the header grows to fit them).
    chip_rows: usize,
    /// "Jiggle" mode: icons can be dragged onto group chips. Value = when it started.
    edit_since: Option<f64>,
    /// Button held on a cell: (cell, where, when) — becomes edit mode after a long press.
    press: Option<(usize, PointF, f64)>,
    drag: Option<CellDrag>,
}

/// Filter chips of the All-shortcuts panel.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Chip {
    All,
    /// Items without a group.
    Unsorted,
    Group(GroupId),
}

impl Chip {
    /// Group an icon dropped on this chip moves to (`None` = no group).
    fn drop_group(&self) -> Option<GroupId> {
        match self {
            Chip::Group(g) => Some(g.clone()),
            Chip::All | Chip::Unsorted => None,
        }
    }
}

/// An icon picked up in edit mode.
#[derive(Debug, Clone, Copy)]
struct CellDrag {
    id: ItemId,
    from: PointF,
    pos: PointF,
    moving: bool,
}

/// Hold this long on an icon in All shortcuts to enter edit mode.
pub const LONG_PRESS_MS: f64 = 450.0;
/// Pointer travel that turns a press into a drag (or cancels a pending long press).
const DRAG_SLOP: f32 = 6.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    Escape,
    Enter,
    Left,
    Right,
    Up,
    Down,
    Tab,
    PageUp,
    PageDown,
    Home,
    End,
    Backspace,
    Delete,
    Menu,
    /// `A`.. for Ctrl shortcuts
    Letter(char),
    Digit(u8),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Mods {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum SceneAction {
    None,
    Launch(ItemId),
    Close,
    ShowAll,
    ContextMenu(ItemId, PointF),
    Paste,
    Command(ItemId, Command),
    /// Right click on the node: the app answers with `open_node_menu`.
    NodeMenu(PointF),
    App(AppCommand),
    Group(GroupCommand),
    /// The toast's action button ("Undo") was clicked.
    ToastAction,
}

/// Launcher-wide actions from the node menu and the direction button, executed by the app.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppCommand {
    SetFanDirection(FanDirection),
    ToggleAutostart,
    ToggleHideDesktopIcons,
    ToggleRevealArea,
    OpenSettings,
    Quit,
}

/// Current values shown as check marks in the node menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NodeMenuState {
    pub fan_direction: FanDirection,
    pub autostart: bool,
    pub hide_desktop_icons: bool,
    pub reveal_area: bool,
}

/// Item operations chosen from the context menu, executed by the app.
#[derive(Debug, Clone, PartialEq)]
pub enum Command {
    Open,
    OpenLocation,
    Rename(String),
    ChangeIcon,
    ResetIcon,
    SetGroup(Option<GroupId>),
    NewGroup(String),
    Pin,
    Unpin,
    Remove,
    Locate,
    RestoreToDesktop,
}

/// Group management from the All-shortcuts chips, executed by the app.
#[derive(Debug, Clone, PartialEq)]
pub enum GroupCommand {
    Create(String),
    Rename(GroupId, String),
    Delete(GroupId),
}

#[derive(Debug, Clone, PartialEq)]
enum MenuEntry {
    Cmd(Command),
    RenamePrompt,
    Category,
    NewGroupPrompt,
    App(AppCommand),
    Direction,
    RenameGroupPrompt,
    DeleteGroup,
}

impl MenuEntry {
    fn glyph(&self) -> u16 {
        match self {
            Self::Cmd(Command::Open) => 0xE8A7,
            Self::Cmd(Command::Locate | Command::OpenLocation) => 0xE838,
            Self::Cmd(Command::Rename(_)) | Self::RenamePrompt | Self::RenameGroupPrompt => 0xE70F,
            Self::Cmd(Command::ChangeIcon | Command::ResetIcon) => 0xEB9F,
            Self::Cmd(Command::Pin) => 0xE718,
            Self::Cmd(Command::Unpin) => 0xE77A,
            Self::Cmd(Command::Remove) | Self::DeleteGroup => 0xE74D,
            Self::Cmd(Command::RestoreToDesktop)
            | Self::App(AppCommand::ToggleHideDesktopIcons) => 0xE7F4,
            Self::Cmd(Command::SetGroup(_)) | Self::Category => 0xE8B7,
            Self::NewGroupPrompt | Self::Cmd(Command::NewGroup(_)) => 0xE710,
            Self::App(AppCommand::OpenSettings) => 0xE713,
            Self::App(AppCommand::Quit) => 0xE7E8,
            Self::App(AppCommand::ToggleAutostart) => 0xE768,
            Self::App(AppCommand::ToggleRevealArea) => 0xE7B3,
            Self::App(AppCommand::SetFanDirection(_)) | Self::Direction => 0xE7C1,
        }
    }

    fn is_submenu(&self) -> bool {
        matches!(self, MenuEntry::Category | MenuEntry::Direction)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MenuLevel {
    Main,
    Category,
    Repair,
    Node,
    Direction,
    Group,
}

struct Menu {
    /// `None` for the node (launcher) menu.
    item: Option<ItemId>,
    fan_direction: FanDirection,
    at: PointF,
    level: MenuLevel,
    /// (entry, label, checked)
    entries: Vec<(MenuEntry, String, bool)>,
    hover: Option<usize>,
    groups: Vec<(GroupId, String)>,
    current_group: Option<GroupId>,
    main: Vec<(MenuEntry, String, bool)>,
    /// The group of a chip menu.
    group: Option<(GroupId, String)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PopKind {
    Rename,
    /// New group for `item`, which moves into it.
    NewGroup,
    /// New empty group (the + chip).
    AddGroup,
    RenameGroup,
}

struct Popover {
    /// The item for item popovers; unused for group popovers.
    item: ItemId,
    /// The group being renamed.
    group: Option<GroupId>,
    kind: PopKind,
    field: TextField,
    at: PointF,
}

pub const MENU_W: f32 = 266.0;
pub const MENU_ROW: f32 = 34.0;
pub const MENU_PAD: f32 = 6.0;
pub const MENU_TITLE: f32 = 30.0;
pub const POPOVER_W: f32 = 320.0;
pub const POPOVER_H: f32 = 126.0;

/// Inputs for deciding whether a hidden node should reappear (pixels).
#[derive(Debug, Clone, Copy)]
pub struct RevealInput {
    pub node: PointF,
    pub radius: f32,
    pub drag_threshold: f32,
    pub area_enabled: bool,
}

/// Sampled ~1 Hz while hidden. Reveals when the pointer is near the node (if the reveal area is
/// enabled) or while a drag is in progress anywhere (left button held and moved), so the node is
/// available as a drop target. Returns (reveal, press point to remember).
pub fn reveal_check(
    s: &RevealInput,
    cursor: PointF,
    button_down: bool,
    press: Option<PointF>,
) -> (bool, Option<PointF>) {
    if s.area_enabled && cursor.dist(s.node) <= s.radius {
        return (true, press.filter(|_| button_down));
    }
    if !button_down {
        return (false, None);
    }
    match press {
        None => (false, Some(cursor)),
        Some(p) => (cursor.dist(p) > s.drag_threshold, Some(p)),
    }
}

/// Menu panel and row rects near `at`, flipped/clamped to stay inside `wa`.
pub fn menu_geometry(at: PointF, rows: usize, title: bool, wa: RectF) -> (RectF, Vec<RectF>) {
    let top_pad = if title { MENU_TITLE } else { MENU_PAD };
    let h = top_pad + rows as f32 * MENU_ROW + MENU_PAD;
    let mut x = at.x + 4.0;
    let mut y = at.y + 4.0;
    if x + MENU_W > wa.right() - 8.0 {
        x = at.x - MENU_W - 4.0;
    }
    if y + h > wa.bottom() - 8.0 {
        y = at.y - h - 4.0;
    }
    let panel = RectF::new(x, y, MENU_W, h).clamp_into(&wa.inflate(-8.0));
    let rows = (0..rows)
        .map(|i| {
            RectF::new(
                panel.x + MENU_PAD,
                panel.y + top_pad + i as f32 * MENU_ROW,
                MENU_W - 2.0 * MENU_PAD,
                MENU_ROW,
            )
        })
        .collect();
    (panel, rows)
}

#[derive(Clone, Copy)]
enum Transition {
    Unfold,
    Swap,
    Slide(i32),
}

/// Where a removed item sat, so Undo can put it back in the same place.
struct LastRemoved {
    id: ItemId,
    list_index: Option<usize>,
    base_index: Option<usize>,
    /// The view the positions refer to.
    tab: Option<TabKind>,
    searching: bool,
}

struct Tile {
    id: ItemId,
    slot: TileSlot,
    anim: TileAnim,
    hover: Anim,
    /// Hover emphasis for the size only: springs slightly past its target on the way in.
    pop: Anim,
    /// Offset (DIP) away from a hovered neighbour, making room for its growth.
    nx: Anim,
    ny: Anim,
}

pub struct Scene {
    env: SceneEnv,
    phase: Phase,
    tabs: Vec<(TabKind, String)>,
    tab: usize,
    base_list: Vec<ItemId>,
    list: Vec<ItemId>,
    labels: HashMap<ItemId, (String, bool)>,
    details: HashMap<ItemId, String>,
    /// Last removed icon and its positions in `list`/`base_list`, for undo.
    last_removed: Option<LastRemoved>,
    layout: FanLayout,
    page: usize,
    tiles: Vec<Tile>,
    leaving: Vec<Tile>,
    focus: Focus,
    selected: Option<usize>,
    hot: Option<Hot>,
    pressed: Option<Hot>,
    search: TextField,
    controls_alpha: Anim,
    shading: Anim,
    pub node_alpha: Anim,
    pub node_scale: Anim,
    node_hover: Anim,
    pub node_drop: Anim,
    all_count: usize,
    grid: Option<Grid>,
    toast: Option<Toast>,
    flyers: Vec<Flyer>,
    menu: Option<Menu>,
    popover: Option<Popover>,
    /// Swallow the mouse-up that follows a click which only dismissed a menu.
    swallow_up: bool,
    idle_ms: f64,
    last_activity: f64,
    hidden: bool,
    /// Node opacity while idle-hidden (0..1).
    idle_alpha: f32,
    /// Hidden outright (full-screen yield) rather than dimmed for inactivity.
    hard_hidden: bool,
    /// User-locked fan direction, or automatic.
    fan_dir: FanDirection,
}
/// Gap between the node centre and the All-shortcuts panel edge.
const GRID_NODE_CLEAR: f32 = 44.0;
/// How far a hover caption may extend beyond the All-shortcuts panel (DIP).
const CAPTION_SPILL: f32 = 140.0;
/// Margin around a caption for its drop shadow.
const CAPTION_SHADOW: f32 = 18.0;

pub const NODE_FADE_MS: f64 = 400.0;
pub const TOAST_IN_MS: f64 = 160.0;
pub const TOAST_HOLD_MS: f64 = 2400.0;
pub const TOAST_ACTION_HOLD_MS: f64 = 6000.0;
pub const TOAST_OUT_MS: f64 = 220.0;
const FLY_POP_MS: f64 = 140.0;
const FLY_MS: f64 = 320.0;
const FLY_STAGGER_MS: f64 = 50.0;
const FLY_SIZE: f32 = 56.0;

struct Toast {
    text: String,
    icons: Vec<ItemId>,
    start: f64,
    /// How long it stays fully visible.
    hold: f64,
    /// Label of a clickable action at the right end ("Undo").
    action: Option<String>,
}

impl Toast {
    fn end(&self) -> f64 {
        self.start + TOAST_IN_MS + self.hold + TOAST_OUT_MS
    }
}

/// A newly added item popping up above the node and dropping into it.
struct Flyer {
    id: ItemId,
    from: PointF,
    start: f64,
    delay: f64,
}

impl Flyer {
    fn end(&self) -> f64 {
        self.start + self.delay + FLY_POP_MS + FLY_MS
    }
}

const SWAP_MS: f64 = 160.0;
/// Hover growth with its small overshoot.
const POP_MS: f64 = 230.0;
/// How far (DIP) and how fast neighbours move aside for a hovered tile.
const NUDGE: f32 = 5.0;
const NUDGE_MS: f64 = 180.0;
/// Fan tiles smaller than this show no label.
pub const LABEL_MIN_TILE: f32 = 80.0;
/// One breath of the resting node, and how often it is redrawn meanwhile.
const BREATH_PERIOD_MS: f64 = 3600.0;
const BREATH_FRAME_MS: f64 = 50.0;
const SLIDE_DIST: f32 = 90.0;

fn approx_measure(s: &str, bold: bool) -> f32 {
    s.chars().count() as f32 * if bold { 8.9 } else { 8.4 }
}

impl Scene {
    pub fn new(env: SceneEnv) -> Scene {
        let layout = FanLayout::compute(&FanInput {
            node_center: env.node,
            work_area: env.work_area,
            ..FanInput::default()
        });
        Scene {
            env,
            phase: Phase::Resting,
            tabs: Vec::new(),
            tab: 0,
            base_list: Vec::new(),
            list: Vec::new(),
            labels: HashMap::new(),
            details: HashMap::new(),
            last_removed: None,
            layout,
            page: 0,
            tiles: Vec::new(),
            leaving: Vec::new(),
            focus: Focus::None,
            selected: None,
            hot: None,
            pressed: None,
            search: TextField::default(),
            controls_alpha: Anim::new(0.0),
            shading: Anim::new(0.0),
            node_alpha: Anim::new(1.0),
            node_scale: Anim::new(1.0),
            node_hover: Anim::new(0.0),
            node_drop: Anim::new(0.0),
            all_count: 0,
            grid: None,
            toast: None,
            flyers: Vec::new(),
            menu: None,
            popover: None,
            swallow_up: false,
            idle_ms: 0.0,
            last_activity: 0.0,
            hidden: false,
            idle_alpha: 0.0,
            hard_hidden: false,
            fan_dir: FanDirection::Auto,
        }
    }

    // ---- queries -------------------------------------------------------------------------

    pub fn phase(&self) -> Phase {
        self.phase
    }
    pub fn is_open(&self) -> bool {
        matches!(self.phase, Phase::Opening | Phase::Open)
    }
    pub fn env(&self) -> &SceneEnv {
        &self.env
    }
    pub fn layout(&self) -> &FanLayout {
        &self.layout
    }
    pub fn visible_ids(&self) -> Vec<ItemId> {
        self.tiles.iter().map(|t| t.id).collect()
    }
    pub fn capacity(&self) -> usize {
        self.layout.capacity
    }
    pub fn page(&self) -> usize {
        self.page
    }
    pub fn pages(&self) -> usize {
        self.list.len().div_ceil(self.layout.capacity.max(1)).max(1)
    }
    pub fn focus(&self) -> Focus {
        self.focus
    }
    pub fn selected_id(&self) -> Option<ItemId> {
        self.selected.and_then(|i| self.tiles.get(i)).map(|t| t.id)
    }

    pub fn search_available(&self) -> bool {
        self.is_open() && self.menu.is_none() && self.popover.is_none()
    }

    pub fn focus_search(&mut self) {
        self.focus = Focus::Search;
    }

    pub fn replace_search(&mut self, text: &str, now: f64, c: &Collection) {
        self.focus_search();
        self.search.set(text);
        self.search_changed(now, c);
    }

    /// Search field and browsable result buttons in logical layout coordinates.
    pub fn accessible_results(&self) -> (RectF, Vec<(ItemId, RectF)>, usize) {
        if let Some(g) = &self.grid {
            let layout = self.grid_layout(g, g.scroll.target());
            let visible = layout.visible(0.0).map(|(i, r)| (g.ids[i], r)).collect();
            (
                parts::grid_header(layout.panel, layout.compact).0,
                visible,
                g.ids.len(),
            )
        } else {
            let visible = self
                .tiles
                .iter()
                .map(|t| (t.id, t.slot.hover_bounds()))
                .collect();
            (
                parts::controls_parts(self.layout.controls).search,
                visible,
                self.list.len(),
            )
        }
    }

    pub fn focus_result(&mut self, id: ItemId, now: f64) -> bool {
        if let Some(g) = &self.grid {
            let Some(index) = g.ids.iter().position(|&item| item == id) else {
                return false;
            };
            self.grid_select(index, now);
        } else {
            let Some(index) = self.tiles.iter().position(|tile| tile.id == id) else {
                return false;
            };
            self.selected = Some(index);
            self.apply_selection(now);
        }
        self.focus = Focus::Tiles;
        true
    }

    /// Highlighted shortcut and its zero-based rank across all pages of results.
    pub fn active_result(&self) -> Option<(ItemId, usize)> {
        if let Some(g) = &self.grid {
            let index = g.selected?;
            Some((*g.ids.get(index)?, index))
        } else {
            Some((
                self.selected_id()?,
                self.page * self.capacity() + self.selected?,
            ))
        }
    }

    pub fn result_name(&self, id: ItemId) -> Option<&str> {
        self.labels.get(&id).map(|(label, _)| label.as_str())
    }
    pub fn tab_label(&self) -> &str {
        self.tabs.get(self.tab).map_or("", |t| t.1.as_str())
    }
    pub fn search_text(&self) -> String {
        self.search.text()
    }
    pub fn search_field(&self) -> &TextField {
        &self.search
    }
    pub fn search_field_mut(&mut self) -> &mut TextField {
        &mut self.search
    }
    pub fn tile_center(&self, id: ItemId, now: f64) -> Option<PointF> {
        self.tiles
            .iter()
            .find(|t| t.id == id)
            .map(|t| t.anim.pos(now))
    }
    pub fn tile_hover(&self, id: ItemId, now: f64) -> f32 {
        self.tiles
            .iter()
            .find(|t| t.id == id)
            .map_or(0.0, |t| t.hover.value(now))
    }
    /// Union of everything the scene may draw (layout DIPs).
    pub fn bounds(&self) -> RectF {
        let mut b = RectF::centered(self.env.node, 80.0, 80.0);
        if self.phase != Phase::Resting {
            b = b.union(&self.layout.bounds.inflate(24.0));
            if let Some(g) = &self.grid {
                // Room for the hover caption, which can be wider than a cell and hangs below it.
                let panel = self.grid_layout(g, 0.0).panel;
                let caption = RectF::new(
                    panel.x - CAPTION_SPILL,
                    panel.y,
                    panel.w + 2.0 * CAPTION_SPILL,
                    panel.h + 70.0,
                );
                b = b
                    .union(&panel.inflate(30.0))
                    .union(&caption.intersect(&self.env.work_area));
            } else {
                // Room for the largest caption each tile can show, outside the arc.
                let out = self.dir();
                let (w, h) = (parts::CAPTION_MAX_W, parts::CAPTION_H);
                for s in &self.layout.slots {
                    let a =
                        parts::caption_anchor(s.center, s.size * HOVER_SCALE, s.rotation_deg, out);
                    let c = parts::caption_center(a, out, s.rotation_deg, w, h);
                    let r = parts::rotated_bounds(c, w, h, s.rotation_deg).inflate(CAPTION_SHADOW);
                    b = b.union(&r.intersect(&self.env.work_area));
                }
            }
        }
        if let Some(t) = self.toast_rect() {
            b = b.union(&t.inflate(16.0));
        }
        for f in &self.flyers {
            b = b.union(&RectF::centered(f.from, FLY_SIZE + 40.0, FLY_SIZE + 40.0));
        }
        if let Some(m) = &self.menu {
            b = b.union(&self.menu_geom(m).0.inflate(20.0));
        }
        if let Some(p) = &self.popover {
            b = b.union(&self.popover_rect(p).inflate(20.0));
        }
        b
    }

    // ---- context menu / popover ----------------------------------------------------------

    /// Fades a removed item's tile out where it is; neighbours keep their places.
    pub fn remove_item(&mut self, id: ItemId, now: f64) {
        for t in self.tiles.iter_mut().filter(|t| t.id == id) {
            let p = t.anim.pos(now);
            t.anim.slide_to(p, 0.8, 0.0, now, self.env.motion);
        }
        self.last_removed = Some(LastRemoved {
            id,
            list_index: self.list.iter().position(|&x| x == id),
            base_index: self.base_list.iter().position(|&x| x == id),
            tab: self.tabs.get(self.tab).map(|t| t.0.clone()),
            searching: !self.search.is_empty(),
        });
        self.list.retain(|&x| x != id);
        self.base_list.retain(|&x| x != id);
        if self.is_open() && self.grid.is_none() {
            // Keyboard selection must not stay on the tile that is fading away.
            if self.selected_id() == Some(id) {
                self.selected = None;
                self.apply_selection(now);
            }
            // The last item of the last page is gone: step back instead of showing nothing.
            if self.page > 0 && self.page >= self.pages() {
                self.page = self.pages() - 1;
                self.show_page(now, Transition::Swap);
            }
        }
        if let Some(g) = &mut self.grid {
            g.all.retain(|&x| x != id);
            g.ids.retain(|&x| x != id);
            g.selected = g
                .selected
                .map(|s| s.min(g.ids.len().saturating_sub(1)))
                .filter(|_| !g.ids.is_empty());
        }
        self.all_count = self.all_count.saturating_sub(1);
    }

    /// Undo of `remove_item`: the icon returns to where it was (the store already has it back).
    pub fn restore_item(&mut self, id: ItemId, now: f64, c: &Collection) {
        self.refresh_from(c);
        if let Some(r) = self.last_removed.take()
            && r.id == id
        {
            let same_view = r.tab == self.tabs.get(self.tab).map(|t| t.0.clone())
                && r.searching != self.search.is_empty();
            if same_view {
                if let Some(i) = r.list_index {
                    self.list.insert(i.min(self.list.len()), id);
                }
                if let Some(i) = r.base_index {
                    self.base_list.insert(i.min(self.base_list.len()), id);
                }
            } else if self.phase != Phase::Resting {
                // The tab or search changed since the removal, so the remembered positions
                // belong to another list: rebuild what is showing now instead.
                self.base_list = self.list_for_tab(c);
                self.list = if self.search.is_empty() {
                    self.base_list.clone()
                } else {
                    search::search(&c.items, &self.search.text())
                };
            }
            if self.is_open() && self.grid.is_none() {
                self.show_page(now, Transition::Swap);
            }
        }
        if let Some(g) = &mut self.grid {
            g.all = ranking::all_items(c);
        }
        self.groups_changed(now, c);
    }

    pub fn menu_open(&self) -> bool {
        self.menu.is_some()
    }

    pub fn menu_labels(&self) -> Vec<String> {
        self.menu
            .as_ref()
            .map(|m| m.entries.iter().map(|e| e.1.clone()).collect())
            .unwrap_or_default()
    }

    pub fn popover_text(&self) -> Option<String> {
        self.popover.as_ref().map(|p| p.field.text())
    }

    /// Opens the item menu (or the repair menu for a missing target) at `at`.
    pub fn open_menu(&mut self, id: ItemId, at: PointF, c: &Collection) {
        let Some(item) = c.items.iter().find(|i| i.id == id) else {
            return;
        };
        let missing = self.labels.get(&id).is_some_and(|l| l.1) || item.missing;
        let cmd = |cmd: Command, label: &str| (MenuEntry::Cmd(cmd), label.to_string(), false);
        let (level, main) = if missing {
            (
                MenuLevel::Repair,
                vec![
                    cmd(Command::Locate, "Locate…"),
                    cmd(Command::Remove, "Remove from Orbit"),
                ],
            )
        } else {
            let mut v = vec![cmd(Command::Open, "Open")];
            if !matches!(item.target, crate::model::item::Target::Url { .. }) {
                v.push(cmd(Command::OpenLocation, "Open file location"));
            }
            v.push((MenuEntry::RenamePrompt, "Rename…".into(), false));
            v.push(cmd(Command::ChangeIcon, "Change icon…"));
            if item.custom_icon.is_some() {
                v.push(cmd(Command::ResetIcon, "Reset icon"));
            }
            v.push((MenuEntry::Category, "Category".into(), false));
            if item.pinned_slot.is_some() {
                v.push(cmd(Command::Unpin, "Unpin from Frequent"));
            } else {
                v.push(cmd(Command::Pin, "Pin to Frequent"));
            }
            v.push(cmd(Command::RestoreToDesktop, "Restore to desktop"));
            v.push(cmd(Command::Remove, "Remove from Orbit"));
            (MenuLevel::Main, v)
        };
        self.popover = None;
        self.menu = Some(Menu {
            item: Some(id),
            fan_direction: FanDirection::Auto,
            at,
            level,
            entries: main.clone(),
            hover: None,
            groups: c
                .groups
                .iter()
                .map(|g| (g.id.clone(), g.label.clone()))
                .collect(),
            current_group: item.group.clone(),
            main,
            group: None,
        });
    }

    /// Opens the launcher menu (right click on the node), open or resting.
    pub fn open_node_menu(&mut self, at: PointF, st: NodeMenuState) {
        let app = |cmd: AppCommand, label: &str, checked: bool| {
            (MenuEntry::App(cmd), label.to_string(), checked)
        };
        let main = vec![
            (
                MenuEntry::Direction,
                format!("Fan direction · {}", st.fan_direction.label()),
                false,
            ),
            app(
                AppCommand::ToggleAutostart,
                "Launch at sign-in",
                st.autostart,
            ),
            app(
                AppCommand::ToggleHideDesktopIcons,
                "Hide desktop icons",
                st.hide_desktop_icons,
            ),
            app(
                AppCommand::ToggleRevealArea,
                "Reveal near the node",
                st.reveal_area,
            ),
            app(AppCommand::OpenSettings, "Settings…", false),
            app(AppCommand::Quit, "Quit Orbit", false),
        ];
        // Quit always sits at the end farthest from the node, so a slip never quits Orbit:
        // when the menu opens upwards (above the node) the order is reversed.
        let mut main = main;
        let (panel, _) = menu_geometry(at, main.len(), true, self.env.work_area);
        if panel.center().y < at.y {
            main.reverse();
        }
        self.popover = None;
        self.menu = Some(Menu {
            item: None,
            fan_direction: st.fan_direction,
            at,
            level: MenuLevel::Node,
            entries: main.clone(),
            hover: None,
            groups: Vec::new(),
            current_group: None,
            main,
            group: None,
        });
    }

    /// Menu for a group chip in All shortcuts: rename or delete the group.
    fn open_group_menu(&mut self, g: GroupId, label: String, at: PointF) {
        let main = vec![
            (MenuEntry::RenameGroupPrompt, "Rename…".to_string(), false),
            (MenuEntry::DeleteGroup, "Delete group".to_string(), false),
        ];
        self.popover = None;
        self.menu = Some(Menu {
            item: None,
            fan_direction: self.fan_dir,
            at,
            level: MenuLevel::Group,
            entries: main.clone(),
            hover: None,
            groups: Vec::new(),
            current_group: None,
            main,
            group: Some((g, label)),
        });
    }

    /// Closes any menu or popover (e.g. when Orbit loses focus).
    pub fn dismiss_menu(&mut self) {
        self.menu = None;
        self.popover = None;
    }

    fn close_menu(&mut self) {
        self.menu = None;
    }

    fn menu_title(m: &Menu) -> Option<&'static str> {
        match m.level {
            MenuLevel::Repair => Some("Target not found"),
            MenuLevel::Category => Some("Category"),
            MenuLevel::Node => Some("Orbit"),
            MenuLevel::Direction => Some("Fan direction"),
            MenuLevel::Group => Some("Group"),
            MenuLevel::Main => None,
        }
    }

    fn enter_direction(&mut self) {
        let Some(m) = &mut self.menu else { return };
        m.entries = FanDirection::ALL
            .iter()
            .map(|&d| {
                (
                    MenuEntry::App(AppCommand::SetFanDirection(d)),
                    d.label().to_string(),
                    m.fan_direction == d,
                )
            })
            .collect();
        m.level = MenuLevel::Direction;
        m.hover = Some(0);
    }

    fn menu_geom(&self, m: &Menu) -> (RectF, Vec<RectF>) {
        menu_geometry(
            m.at,
            m.entries.len(),
            Self::menu_title(m).is_some(),
            self.env.work_area,
        )
    }

    fn enter_category(&mut self) {
        let Some(m) = &mut self.menu else { return };
        let mut v: Vec<(MenuEntry, String, bool)> = m
            .groups
            .iter()
            .map(|(g, l)| {
                (
                    MenuEntry::Cmd(Command::SetGroup(Some(g.clone()))),
                    l.clone(),
                    m.current_group.as_ref() == Some(g),
                )
            })
            .collect();
        v.push((
            MenuEntry::Cmd(Command::SetGroup(None)),
            "None (All shortcuts only)".into(),
            m.current_group.is_none(),
        ));
        v.push((MenuEntry::NewGroupPrompt, "New group…".into(), false));
        m.entries = v;
        m.level = MenuLevel::Category;
        m.hover = Some(0);
    }

    fn menu_back(&mut self) -> bool {
        match &mut self.menu {
            Some(m) if matches!(m.level, MenuLevel::Category | MenuLevel::Direction) => {
                let (level, entry) = if m.level == MenuLevel::Category {
                    (MenuLevel::Main, MenuEntry::Category)
                } else {
                    (MenuLevel::Node, MenuEntry::Direction)
                };
                m.entries = m.main.clone();
                m.level = level;
                m.hover = m.entries.iter().position(|e| e.0 == entry);
                true
            }
            _ => false,
        }
    }

    fn activate_menu(&mut self, idx: usize, c: &Collection) -> SceneAction {
        let Some(m) = &self.menu else {
            return SceneAction::None;
        };
        let Some((entry, _, _)) = m.entries.get(idx).cloned() else {
            return SceneAction::None;
        };
        let (item, at) = (m.item, m.at);
        let group = m.group.clone();
        match entry {
            MenuEntry::App(cmd) => {
                self.close_menu();
                return SceneAction::App(cmd);
            }
            MenuEntry::Direction => {
                self.enter_direction();
                return SceneAction::None;
            }
            MenuEntry::RenameGroupPrompt => {
                self.close_menu();
                if let Some((g, label)) = group {
                    let mut field = TextField::default();
                    field.set(&label);
                    field.select_all();
                    self.popover = Some(Popover {
                        item: ItemId(0),
                        group: Some(g),
                        kind: PopKind::RenameGroup,
                        field,
                        at,
                    });
                }
                return SceneAction::None;
            }
            MenuEntry::DeleteGroup => {
                self.close_menu();
                return group.map_or(SceneAction::None, |(g, _)| {
                    SceneAction::Group(GroupCommand::Delete(g))
                });
            }
            _ => {}
        }
        let Some(item) = item else {
            return SceneAction::None;
        };
        match entry {
            MenuEntry::App(_)
            | MenuEntry::Direction
            | MenuEntry::RenameGroupPrompt
            | MenuEntry::DeleteGroup => SceneAction::None,
            MenuEntry::Cmd(cmd) => {
                self.close_menu();
                SceneAction::Command(item, cmd)
            }
            MenuEntry::Category => {
                self.enter_category();
                SceneAction::None
            }
            MenuEntry::RenamePrompt => {
                let mut field = TextField::default();
                field.set(
                    c.items
                        .iter()
                        .find(|i| i.id == item)
                        .map_or("", |i| i.name.as_str()),
                );
                field.select_all();
                self.close_menu();
                self.popover = Some(Popover {
                    item,
                    kind: PopKind::Rename,
                    group: None,
                    field,
                    at,
                });
                SceneAction::None
            }
            MenuEntry::NewGroupPrompt => {
                self.close_menu();
                self.popover = Some(Popover {
                    item,
                    kind: PopKind::NewGroup,
                    group: None,
                    field: TextField::default(),
                    at,
                });
                SceneAction::None
            }
        }
    }

    /// (Save, Cancel) buttons at the bottom right of the popover.
    fn popover_buttons(&self, p: &Popover) -> (RectF, RectF) {
        let r = self.popover_rect(p);
        let y = r.bottom() - 40.0;
        let save = RectF::new(r.right() - 16.0 - 76.0, y, 76.0, 28.0);
        let cancel = RectF::new(save.x - 8.0 - 76.0, y, 76.0, 28.0);
        (save, cancel)
    }

    fn popover_rect(&self, p: &Popover) -> RectF {
        RectF::new(
            p.at.x - POPOVER_W / 2.0,
            p.at.y - POPOVER_H - 12.0,
            POPOVER_W,
            POPOVER_H,
        )
        .clamp_into(&self.env.work_area.inflate(-8.0))
    }

    fn popover_key(&mut self, key: Key, mods: Mods) -> SceneAction {
        let Some(p) = &mut self.popover else {
            return SceneAction::None;
        };
        match key {
            Key::Escape => {
                self.popover = None;
                SceneAction::None
            }
            Key::Enter => {
                let text = p.field.text().trim().to_string();
                if text.is_empty() {
                    return SceneAction::None;
                }
                let item = p.item;
                let action = match (p.kind, p.group.clone()) {
                    (PopKind::Rename, _) => SceneAction::Command(item, Command::Rename(text)),
                    (PopKind::NewGroup, _) => SceneAction::Command(item, Command::NewGroup(text)),
                    (PopKind::AddGroup, _) => SceneAction::Group(GroupCommand::Create(text)),
                    (PopKind::RenameGroup, Some(g)) => {
                        SceneAction::Group(GroupCommand::Rename(g, text))
                    }
                    (PopKind::RenameGroup, None) => SceneAction::None,
                };
                self.popover = None;
                action
            }
            Key::Backspace if mods.ctrl => {
                p.field.delete_word_back();
                SceneAction::None
            }
            Key::Backspace => {
                p.field.backspace();
                SceneAction::None
            }
            Key::Delete => {
                p.field.delete();
                SceneAction::None
            }
            Key::Left => {
                p.field.left(mods.shift);
                SceneAction::None
            }
            Key::Right => {
                p.field.right(mods.shift);
                SceneAction::None
            }
            Key::Home => {
                p.field.home();
                SceneAction::None
            }
            Key::End => {
                p.field.end();
                SceneAction::None
            }
            Key::Letter('A') if mods.ctrl => {
                p.field.select_all();
                SceneAction::None
            }
            Key::Letter('V') if mods.ctrl => SceneAction::Paste,
            _ => SceneAction::None,
        }
    }

    fn menu_key(&mut self, key: Key, c: &Collection) -> SceneAction {
        let Some(m) = &mut self.menu else {
            return SceneAction::None;
        };
        let n = m.entries.len();
        match key {
            Key::Escape | Key::Left => {
                if !self.menu_back() && key == Key::Escape {
                    self.close_menu();
                }
                SceneAction::None
            }
            Key::Up => {
                m.hover = Some(m.hover.map_or(n - 1, |h| (h + n - 1) % n));
                SceneAction::None
            }
            Key::Down | Key::Tab => {
                m.hover = Some(m.hover.map_or(0, |h| (h + 1) % n));
                SceneAction::None
            }
            Key::Home => {
                m.hover = Some(0);
                SceneAction::None
            }
            Key::End => {
                m.hover = Some(n - 1);
                SceneAction::None
            }
            Key::Enter | Key::Right => match m.hover {
                Some(h) if key == Key::Enter || m.entries[h].0.is_submenu() => {
                    self.activate_menu(h, c)
                }
                _ => SceneAction::None,
            },
            _ => SceneAction::None,
        }
    }

    fn menu_row_at(&self, p: PointF) -> Option<usize> {
        let m = self.menu.as_ref()?;
        self.menu_geom(m).1.iter().position(|r| r.contains(p))
    }

    // ---- toasts, drops, fly-in -----------------------------------------------------------

    fn dir(&self) -> PointF {
        let d = self.layout.direction_deg.to_radians();
        PointF::new(d.cos(), d.sin())
    }

    /// Shows a brief message near the node (replaces any current one).
    pub fn show_toast(&mut self, text: String, icons: Vec<ItemId>, now: f64) {
        self.toast = Some(Toast {
            text,
            icons: icons.into_iter().take(3).collect(),
            start: now,
            hold: TOAST_HOLD_MS,
            action: None,
        });
    }

    /// A toast with a clickable action (e.g. "Undo"); it stays longer so there is time to act.
    pub fn show_toast_action(&mut self, text: String, action: &str, now: f64) {
        self.toast = Some(Toast {
            text,
            icons: Vec::new(),
            start: now,
            hold: TOAST_ACTION_HOLD_MS,
            action: Some(action.to_string()),
        });
    }

    /// The clickable action area of the current toast.
    fn toast_action_rect(&self) -> Option<RectF> {
        let t = self.toast.as_ref()?;
        let label = t.action.as_ref()?;
        let r = self.toast_rect()?;
        let w = self.measure(label, true) * 0.9 + 28.0;
        Some(RectF::new(r.right() - w - 6.0, r.y + 6.0, w, r.h - 12.0))
    }

    /// True if `p` is on the toast's action (lets clicks through while the fan is closed).
    pub fn toast_action_hit(&self, p: PointF, now: f64) -> bool {
        self.toast_alpha(now) > 0.5 && self.toast_action_rect().is_some_and(|r| r.contains(p))
    }

    pub fn toast_alpha(&self, now: f64) -> f32 {
        let Some(t) = &self.toast else { return 0.0 };
        let e = now - t.start;
        let hold_end = TOAST_IN_MS + t.hold;
        let a = if e < 0.0 {
            0.0
        } else if e < TOAST_IN_MS {
            e / TOAST_IN_MS
        } else if e < hold_end {
            1.0
        } else {
            1.0 - ((e - hold_end) / TOAST_OUT_MS).min(1.0)
        };
        ease_out_cubic(a as f32)
    }

    pub fn toast_rect(&self) -> Option<RectF> {
        let t = self.toast.as_ref()?;
        let action_w = t
            .action
            .as_ref()
            .map_or(0.0, |a| self.measure(a, true) * 0.9 + 40.0);
        // Measure at the tab font, leaving a small margin for rounding at fractional DPI.
        let w = (self.measure(&t.text, false) + 40.0 + t.icons.len() as f32 * 26.0 + action_w)
            .clamp(160.0, 680.0)
            .min((self.env.work_area.w - 16.0).max(0.0));
        let h = 40.0;
        let reach: f32 = 26.0 + 16.0 + h / 2.0;
        let safe = self.env.work_area.inflate(-8.0);
        let at = |d: PointF| {
            let c = PointF::new(
                self.env.node.x + d.x * reach.max(w / 2.0 * d.x.abs() + 30.0),
                self.env.node.y + d.y * reach,
            );
            RectF::centered(c, w, h).clamp_into(&safe)
        };
        let r = at(self.dir());
        // With the All-shortcuts panel open, keep the toast off the panel.
        match self.grid.as_ref().map(|g| self.grid_layout(g, 0.0).panel) {
            Some(panel) if r.intersects(&panel) => {
                let n = self.env.node;
                let away = PointF::new(n.x - panel.center().x, n.y - panel.center().y);
                let len = (away.x * away.x + away.y * away.y).sqrt().max(1.0);
                let alt = at(PointF::new(away.x / len, away.y / len));
                Some(if alt.intersects(&panel) { r } else { alt })
            }
            _ => Some(r),
        }
    }

    /// Time until the scene changes on its own (toast fade-out, idle hide). `None` = never.
    pub fn next_wakeup(&self, now: f64) -> Option<f64> {
        let toast = self
            .toast
            .as_ref()
            .map(|t| t.start + TOAST_IN_MS + t.hold)
            .filter(|&at| now < at)
            .map(|at| at - now);
        let idle = (!self.hidden && self.idle_ms > 0.0)
            .then(|| (self.last_activity + self.idle_ms - now).max(0.0));
        let long_press = self
            .grid
            .as_ref()
            .and_then(|g| g.press.filter(|_| g.edit_since.is_none()))
            .map(|(_, _, t)| (t + LONG_PRESS_MS - now).max(0.0));
        let breath = self.breathing(now).then_some(BREATH_FRAME_MS);
        [toast, idle, long_press, breath]
            .into_iter()
            .flatten()
            .min_by(f64::total_cmp)
    }

    /// The resting node pulses gently for as long as it counts as active (until the idle
    /// timer dims it), redrawn at a low rate. Never with reduced motion.
    pub fn breathing(&self, now: f64) -> bool {
        self.env.motion == Motion::Full
            && self.phase == Phase::Resting
            && !self.hidden
            && !self.hard_hidden
            && self.menu.is_none()
            && self.idle_ms > 0.0
            && now - self.last_activity < self.idle_ms
    }

    /// The orbit the tiles sit on: traced while the fan opens, then a faint track.
    fn arc_visual(&self, now: f64) -> Option<ArcVisual> {
        if self.grid.is_some() || self.layout.arc_radius <= 0.0 {
            return None;
        }
        let progress = self.shading.value(now).clamp(0.0, 1.0);
        if progress <= 0.0 {
            return None;
        }
        let c = self.layout.arc_center;
        let axis = self.layout.direction_deg;
        // Angular extent of the tiles around the fan's axis, plus half a tile each side.
        let (mut lo, mut hi) = (f32::MAX, f32::MIN);
        for s in &self.layout.slots {
            let a = (s.center.y - c.y).atan2(s.center.x - c.x).to_degrees();
            let rel = (a - axis + 540.0).rem_euclid(360.0) - 180.0;
            let pad = (s.size * 0.75 / self.layout.arc_radius).to_degrees();
            lo = lo.min(rel - pad);
            hi = hi.max(rel + pad);
        }
        (lo < hi).then_some(ArcVisual {
            center: c,
            radius: self.layout.arc_radius,
            from_deg: axis + lo,
            to_deg: axis + hi,
            progress,
        })
    }

    // ---- idle ----------------------------------------------------------------------------

    /// Inactivity delay before the fan collapses and the node fades out; 0 disables it.
    pub fn set_idle_ms(&mut self, ms: f64) {
        self.idle_ms = ms;
    }

    pub fn is_hidden(&self) -> bool {
        self.hidden
    }

    /// Any interaction with Orbit: restarts the idle timer and reveals a hidden node.
    pub fn activity(&mut self, now: f64) {
        self.last_activity = now;
        if self.hidden {
            self.hidden = false;
            self.hard_hidden = false;
            self.node_alpha
                .animate(1.0, now, 0.0, 200.0, ease_out_cubic);
        }
    }

    /// Node opacity while idle (0..1); 0 fades it out completely.
    pub fn set_idle_alpha(&mut self, alpha: f32, now: f64) {
        self.idle_alpha = alpha.clamp(0.0, 1.0);
        if self.hidden && !self.hard_hidden {
            self.node_alpha
                .animate(self.idle_alpha, now, 0.0, 0.0, ease_out_cubic);
        }
    }

    pub fn fan_direction(&self) -> FanDirection {
        self.fan_dir
    }

    /// Locks the fan direction or returns to automatic; an open fan re-arranges.
    pub fn set_fan_direction(&mut self, dir: FanDirection, now: f64) {
        if self.fan_dir == dir {
            return;
        }
        self.fan_dir = dir;
        if self.is_open() && self.grid.is_none() {
            self.relayout();
            self.page = 0;
            self.selected = None;
            self.show_page(now, Transition::Swap);
        } else if self.phase == Phase::Resting {
            self.relayout();
        }
    }

    /// Hides immediately (e.g. while a full-screen app runs); `activity` reveals again.
    pub fn hide_now(&mut self, now: f64) {
        self.close(now);
        self.hidden = true;
        self.hard_hidden = true;
        self.node_alpha.animate(0.0, now, 0.0, 0.0, ease_out_cubic);
    }

    fn check_idle(&mut self, now: f64) {
        if self.hidden || self.idle_ms <= 0.0 || now - self.last_activity < self.idle_ms {
            return;
        }
        match self.phase {
            Phase::Open | Phase::Opening => self.close(now),
            Phase::Resting => {
                self.hidden = true;
                self.menu = None;
                self.popover = None;
                let dur = if self.env.motion == Motion::Full {
                    NODE_FADE_MS
                } else {
                    crate::anim::REDUCED_FADE_MS
                };
                self.node_alpha
                    .animate(self.idle_alpha, now, 0.0, dur, ease_out_cubic);
            }
            Phase::Closing => {}
        }
    }

    pub fn drag_enter(&mut self, now: f64) {
        self.activity(now);
        self.node_drop.animate(1.0, now, 0.0, 160.0, ease_out_cubic);
        self.node_scale
            .animate(1.12, now, 0.0, 160.0, ease_out_cubic);
        self.node_alpha
            .animate(1.0, now, 0.0, 160.0, ease_out_cubic);
    }

    pub fn drag_leave(&mut self, now: f64) {
        self.node_drop.animate(0.0, now, 0.0, 180.0, ease_out_cubic);
        self.node_scale
            .animate(1.0, now, 0.0, 180.0, ease_out_cubic);
    }

    /// Newly added items pop up above the node and drop into it.
    pub fn fly_in(&mut self, ids: &[ItemId], now: f64) {
        let d = self.dir();
        let n = ids.len().min(6);
        for (i, id) in ids.iter().take(n).enumerate() {
            let spread = (i as f32 - (n as f32 - 1.0) / 2.0) * (FLY_SIZE + 10.0);
            let from = PointF::new(
                self.env.node.x + d.x * 96.0 - d.y * spread,
                self.env.node.y + d.y * 96.0 + d.x * spread,
            );
            let delay = if self.env.motion == Motion::Full {
                i as f64 * FLY_STAGGER_MS
            } else {
                0.0
            };
            self.flyers.push(Flyer {
                id: *id,
                from,
                start: now,
                delay,
            });
        }
    }

    fn flyer_visual(&self, f: &Flyer, now: f64) -> Option<TileVisual<'_>> {
        let e = now - f.start - f.delay;
        if e < 0.0 || now >= f.end() {
            return None;
        }
        let reduced = self.env.motion == Motion::Reduced;
        let (pos, scale, opacity) = if e < FLY_POP_MS {
            let t = ease_out_cubic((e / FLY_POP_MS) as f32);
            (f.from, if reduced { 1.0 } else { 0.6 + 0.4 * t }, t)
        } else {
            let t = crate::anim::ease_in_cubic(((e - FLY_POP_MS) / FLY_MS).min(1.0) as f32);
            let n = self.env.node;
            let p = if reduced {
                f.from
            } else {
                PointF::new(
                    f.from.x + (n.x - f.from.x) * t,
                    f.from.y + (n.y - f.from.y) * t,
                )
            };
            (p, if reduced { 1.0 } else { 1.0 - 0.7 * t }, 1.0 - t)
        };
        let (name, missing) = self
            .labels
            .get(&f.id)
            .map_or(("", false), |(n, m)| (n.as_str(), *m));
        Some(TileVisual {
            id: f.id,
            center: pos,
            size: FLY_SIZE,
            rotation_deg: 0.0,
            scale,
            opacity,
            hover: 0.0,
            pop: 0.0,
            label: name,
            show_label: false,
            missing,
        })
    }

    // ---- All-shortcuts grid --------------------------------------------------------------

    pub fn in_grid(&self) -> bool {
        self.grid.is_some()
    }

    fn grid_layout(&self, g: &Grid, scroll: f32) -> GridLayout {
        GridLayout::compute_with(
            g.anchor,
            self.env.work_area,
            g.all.len(),
            g.ids.len(),
            scroll,
            g.max_h,
            g.chip_rows,
        )
    }

    fn grid_target_layout(&self) -> Option<GridLayout> {
        let g = self.grid.as_ref()?;
        Some(self.grid_layout(g, g.scroll.target()))
    }

    /// Items whose icons are (about to be) on screen: fan tiles, or grid cells near the viewport.
    pub fn icon_ids(&self) -> Vec<ItemId> {
        let Some(g) = &self.grid else {
            return self.visible_ids();
        };
        let l = self.grid_layout(g, g.scroll.target());
        l.visible(CELL + CELL_GAP).map(|(i, _)| g.ids[i]).collect()
    }

    pub fn grid_ids(&self) -> Vec<ItemId> {
        self.grid
            .as_ref()
            .map(|g| g.ids.clone())
            .unwrap_or_default()
    }
    pub fn grid_selected(&self) -> Option<ItemId> {
        let g = self.grid.as_ref()?;
        g.selected.and_then(|i| g.ids.get(i).copied())
    }
    pub fn grid_columns(&self) -> usize {
        self.grid_target_layout().map_or(0, |l| l.columns)
    }
    pub fn grid_viewport(&self) -> RectF {
        self.grid_target_layout()
            .map_or_else(RectF::default, |l| l.viewport)
    }
    /// Cell rect of `id` at the scroll position being animated to.
    pub fn grid_cell_rect(&self, id: ItemId) -> Option<RectF> {
        let g = self.grid.as_ref()?;
        let i = g.ids.iter().position(|&x| x == id)?;
        Some(self.grid_target_layout()?.cell(i))
    }
    pub fn grid_chip_rects(&self) -> Vec<RectF> {
        self.grid_chip_layout().0
    }

    /// Actions stay in the header, leaving the full width for the filter chips.
    fn grid_chip_layout(&self) -> (Vec<RectF>, RectF, Option<RectF>) {
        let Some(g) = &self.grid else {
            return (Vec::new(), RectF::default(), None);
        };
        let l = self.grid_layout(g, 0.0);
        let (_, row) = parts::grid_header(l.panel, l.compact);
        let done = RectF::new(
            row.right() - 104.0,
            parts::grid_back(l.panel).y,
            104.0,
            34.0,
        );
        // Name the group action when there is room. In compact mode the
        // search field shares this row and needs the extra width.
        let w = if !l.compact && l.panel.w >= 520.0 {
            118.0
        } else {
            done.h
        };
        let plus = RectF::new(done.x - w - 8.0, done.y, w, done.h);
        (
            parts::chip_rects(row, &self.chip_widths(&g.chips)),
            plus,
            Some(done),
        )
    }

    /// Chip text widths, measured bold for every chip so selecting one never reflows the rows.
    fn chip_widths(&self, chips: &[(Chip, String)]) -> Vec<f32> {
        chips
            .iter()
            .map(|c| self.measure(&c.1, true) * 0.9)
            .collect()
    }

    /// Rows `chips` wrap onto in a panel on the current work area.
    fn chip_rows_for(&self, chips: &[(Chip, String)]) -> usize {
        let panel_w = GridLayout::panel_width(self.env.work_area);
        let (_, row) = parts::grid_header(RectF::new(0.0, 0.0, panel_w, 0.0), false);
        parts::chip_row_count(row, &self.chip_widths(chips))
    }

    fn grid_chips(c: &Collection) -> Vec<(Chip, String)> {
        // Every group is listed (even empty ones) so icons can be dragged into it, and
        // "Unsorted" shows what still needs a group (with a count that drops while sorting).
        let unsorted = c.items.iter().filter(|i| i.group.is_none()).count();
        [
            (Chip::All, "All".to_string()),
            (Chip::Unsorted, format!("Unsorted · {unsorted}")),
        ]
        .into_iter()
        .chain(
            c.groups
                .iter()
                .map(|g| (Chip::Group(g.id.clone()), g.label.clone())),
        )
        .collect()
    }

    /// Groups were created, renamed, deleted or an item moved: refresh chips and the filter,
    /// keeping the selected chip (when it still exists) and the scroll position.
    pub fn groups_changed(&mut self, now: f64, c: &Collection) {
        self.refresh_from(c);
        self.rebuild_tabs(now, c);
        let Some(g) = &mut self.grid else { return };
        let current = g.chips.get(g.chip).map(|ch| ch.0.clone());
        let scroll = g.scroll.target();
        let chips = Self::grid_chips(c);
        let rows = self.chip_rows_for(&chips);
        let Some(g) = &mut self.grid else { return };
        g.chips = chips;
        g.chip_rows = rows;
        g.chip = g
            .chips
            .iter()
            .position(|ch| Some(&ch.0) == current.as_ref())
            .unwrap_or(0);
        self.grid_refilter(now, c);
        if let Some(g) = &mut self.grid {
            g.scroll.animate(scroll, now, 0.0, 0.0, ease_out_cubic);
        }
    }

    pub fn grid_editing(&self) -> bool {
        self.grid.as_ref().is_some_and(|g| g.edit_since.is_some())
    }

    /// Enters edit mode (icons jiggle and can be dragged onto groups) with a one-line hint.
    fn start_edit(&mut self, now: f64) {
        let Some(g) = &mut self.grid else { return };
        if g.edit_since.is_some() {
            return;
        }
        g.edit_since = Some(now);
        g.selected = None;
        self.show_toast(
            "Drag icons onto a group · Done or Esc when finished".into(),
            Vec::new(),
            now,
        );
    }

    fn end_edit(&mut self) {
        if let Some(g) = &mut self.grid {
            g.edit_since = None;
            g.drag = None;
            g.press = None;
        }
    }

    /// Chip under `p` while dragging: `Some(Some(i))` a group chip, `Some(None)` the + chip.
    fn drop_target(&self, p: PointF) -> Option<Option<usize>> {
        let (chips, plus, _) = self.grid_chip_layout();
        let kinds = self.grid.as_ref().map(|g| &g.chips);
        // "All" is a view, not a destination; only "Unsorted" takes an icon out of its group.
        if let Some(i) = chips.iter().position(|r| r.inflate(4.0).contains(p))
            && kinds
                .and_then(|k| k.get(i))
                .is_some_and(|ch| ch.0 != Chip::All)
        {
            return Some(Some(i));
        }
        plus.inflate(4.0).contains(p).then_some(None)
    }

    pub fn show_grid(&mut self, now: f64, c: &Collection) {
        if !self.is_open() {
            return;
        }
        let all = ranking::all_items(c);
        let chips = Self::grid_chips(c);
        let chip_rows = self.chip_rows_for(&chips);
        // Beside the node (never over it), on the fan's side when there is room.
        let (anchor, max_h) = GridLayout::place_beside(
            self.env.node,
            GRID_NODE_CLEAR,
            self.layout.direction_deg,
            self.env.work_area,
            all.len(),
            chip_rows,
        );
        let mut alpha = Anim::new(0.0);
        alpha.animate(1.0, now, 60.0, 220.0, ease_out_cubic);
        self.grid = Some(Grid {
            ids: all.clone(),
            all,
            chips,
            chip: 0,
            selected: None,
            scroll: Anim::new(0.0),
            alpha,
            anchor,
            max_h,
            chip_rows,
            edit_since: None,
            press: None,
            drag: None,
        });
        self.grid_refilter(now, c);
        for mut t in std::mem::take(&mut self.tiles) {
            let s = t.anim.scale.value(now) * 0.85;
            t.anim
                .slide_to(t.anim.pos(now), s, 0.0, now, self.env.motion);
            self.leaving.push(t);
        }
        self.controls_alpha
            .animate(0.0, now, 0.0, 120.0, ease_out_cubic);
        self.focus = Focus::Search;
        self.hot = None;
    }

    fn hide_grid(&mut self, now: f64, c: &Collection) {
        if self.grid.take().is_none() {
            return;
        }
        self.search.clear();
        self.list = self.base_list.clone();
        self.relayout();
        self.page = 0;
        self.selected = None;
        self.show_page(now, Transition::Swap);
        self.controls_alpha
            .animate(1.0, now, 0.0, 180.0, ease_out_cubic);
        let _ = c;
    }

    fn grid_refilter(&mut self, now: f64, c: &Collection) {
        let q = self.search.text();
        let Some(g) = &mut self.grid else { return };
        let filter = g.chips.get(g.chip).map_or(Chip::All, |ch| ch.0.clone());
        g.ids = if q.trim().is_empty() {
            g.all.clone()
        } else {
            search::search(&c.items, &q)
        };
        // Build membership once. Looking up every result by scanning the
        // collection made a group change quadratic on large libraries.
        if filter != Chip::All {
            let group = filter.drop_group();
            let members: std::collections::HashSet<_> = c
                .items
                .iter()
                .filter(|item| item.group == group)
                .map(|item| item.id)
                .collect();
            g.ids.retain(|id| members.contains(id));
        }
        // Nothing is highlighted until the user types (Enter then opens the best match) or
        // navigates with the keyboard.
        g.selected = (!g.ids.is_empty() && !q.trim().is_empty()).then_some(0);
        g.scroll.animate(0.0, now, 0.0, 0.0, ease_out_cubic);
    }

    fn grid_scroll_to(&mut self, target: f32, now: f64) {
        let Some(l) = self.grid_target_layout() else {
            return;
        };
        let t = target.clamp(0.0, l.max_scroll);
        if let Some(g) = &mut self.grid {
            let dur = if self.env.motion == Motion::Full {
                140.0
            } else {
                0.0
            };
            g.scroll.animate(t, now, 0.0, dur, ease_out_cubic);
        }
    }

    fn grid_select(&mut self, idx: usize, now: f64) {
        let Some(g) = &mut self.grid else { return };
        if g.ids.is_empty() {
            return;
        }
        let idx = idx.min(g.ids.len() - 1);
        g.selected = Some(idx);
        let Some(l) = self.grid_target_layout() else {
            return;
        };
        let cell = l.cell(idx);
        let scroll = l.scroll;
        if cell.y < l.viewport.y {
            self.grid_scroll_to(scroll - (l.viewport.y - cell.y), now);
        } else if cell.bottom() > l.viewport.bottom() {
            self.grid_scroll_to(scroll + (cell.bottom() - l.viewport.bottom()), now);
        }
    }

    fn grid_key(&mut self, key: Key, mods: Mods, now: f64, c: &Collection) -> SceneAction {
        let cols = self.grid_columns().max(1);
        let (sel, n) = self
            .grid
            .as_ref()
            .map_or((0, 0), |g| (g.selected.unwrap_or(0), g.ids.len()));
        let page_rows = self.grid_target_layout().map_or(1, |l| {
            ((l.viewport.h / (CELL + CELL_GAP)).floor() as usize).max(1)
        });
        let unselected = self.grid.as_ref().is_some_and(|g| g.selected.is_none());
        let nav = matches!(
            key,
            Key::Left | Key::Right | Key::Up | Key::Down | Key::PageUp | Key::PageDown
        );
        if unselected && nav && n > 0 {
            // The first arrow press highlights the first icon.
            self.grid_select(0, now);
            return SceneAction::None;
        }
        match key {
            Key::Escape if self.grid_editing() => {
                self.end_edit();
                SceneAction::None
            }
            Key::Escape => {
                if self.search.is_empty() {
                    self.hide_grid(now, c);
                } else {
                    self.search.clear();
                    self.grid_refilter(now, c);
                }
                SceneAction::None
            }
            Key::Enter if self.grid_editing() => SceneAction::None,
            Key::Enter => self
                .grid_selected()
                .map_or(SceneAction::None, SceneAction::Launch),
            Key::Left => {
                self.grid_select(sel.saturating_sub(1), now);
                SceneAction::None
            }
            Key::Right if n > 0 => {
                self.grid_select((sel + 1).min(n - 1), now);
                SceneAction::None
            }
            Key::Up => {
                self.grid_select(sel.saturating_sub(cols), now);
                SceneAction::None
            }
            Key::Down if n > 0 && sel + cols < n => {
                self.grid_select(sel + cols, now);
                SceneAction::None
            }
            Key::PageUp => {
                self.grid_select(sel.saturating_sub(cols * page_rows), now);
                SceneAction::None
            }
            Key::PageDown if n > 0 => {
                self.grid_select((sel + cols * page_rows).min(n - 1), now);
                SceneAction::None
            }
            Key::Tab => {
                if let Some(g) = &mut self.grid {
                    let k = g.chips.len();
                    g.chip = if mods.shift {
                        (g.chip + k - 1) % k
                    } else {
                        (g.chip + 1) % k
                    };
                }
                self.grid_refilter(now, c);
                SceneAction::None
            }
            Key::Backspace | Key::Delete => {
                match (key, mods.ctrl) {
                    (Key::Backspace, true) => self.search.delete_word_back(),
                    (Key::Backspace, false) => self.search.backspace(),
                    _ => self.search.delete(),
                }
                self.grid_refilter(now, c);
                SceneAction::None
            }
            Key::Home => {
                self.grid_select(0, now);
                SceneAction::None
            }
            Key::End if n > 0 => {
                self.grid_select(n - 1, now);
                SceneAction::None
            }
            Key::Letter('V') if mods.ctrl => SceneAction::Paste,
            Key::Letter('A') if mods.ctrl => {
                self.search.select_all();
                SceneAction::None
            }
            Key::Menu => match (
                self.grid_selected(),
                self.grid_selected().and_then(|id| self.grid_cell_rect(id)),
            ) {
                (Some(id), Some(r)) => SceneAction::ContextMenu(id, r.center()),
                _ => SceneAction::None,
            },
            _ => SceneAction::None,
        }
    }

    fn grid_hit(&self, g: &Grid, p: PointF, now: f64) -> Option<Hot> {
        let l = self.grid_layout(g, g.scroll.value(now));
        if !l.panel.contains(p) {
            return None;
        }
        let (search_r, _) = parts::grid_header(l.panel, l.compact);
        if parts::grid_back(l.panel).contains(p) {
            return Some(Hot::GridBack);
        }
        if !self.search.is_empty() && parts::clear_button(search_r).contains(p) {
            return Some(Hot::ClearSearch);
        }
        if search_r.contains(p) {
            return Some(Hot::GridSearch);
        }
        let (chips, plus, done) = self.grid_chip_layout();
        if let Some(i) = chips.iter().position(|r| r.contains(p)) {
            return Some(Hot::Chip(i));
        }
        if plus.contains(p) {
            return Some(Hot::ChipAdd);
        }
        if done.is_some_and(|d| d.contains(p)) {
            return Some(Hot::ChipDone);
        }
        if l.viewport.contains(p)
            && let Some((i, _)) = l.visible(0.0).find(|(_, r)| r.contains(p))
        {
            return Some(Hot::GridCell(i));
        }
        Some(Hot::Panel)
    }

    // ---- environment ---------------------------------------------------------------------

    pub fn set_env(&mut self, env: SceneEnv) {
        self.env = env;
        // The panel width (and so how the chips wrap) follows the work area.
        if let Some(chips) = self.grid.as_ref().map(|g| g.chips.clone()) {
            let rows = self.chip_rows_for(&chips);
            if let Some(g) = &mut self.grid {
                g.chip_rows = rows;
            }
        }
        if self.phase == Phase::Resting {
            self.layout = FanLayout::compute(&FanInput {
                node_center: self.env.node,
                work_area: self.env.work_area,
                locked_deg: self.fan_dir.degrees(),
                ..FanInput::default()
            });
        }
    }

    pub fn set_node(&mut self, node: PointF) {
        self.env.node = node;
    }

    fn measure(&self, s: &str, bold: bool) -> f32 {
        match &self.env.measure {
            Some(m) => m(s, bold),
            None => approx_measure(s, bold),
        }
    }

    // ---- open / close --------------------------------------------------------------------

    /// Groups that have at least one item; empty categories get no tab or chip.
    fn used_groups(c: &Collection) -> impl Iterator<Item = &crate::model::item::Group> {
        c.groups
            .iter()
            .filter(|g| c.items.iter().any(|i| i.group.as_ref() == Some(&g.id)))
    }

    fn tabs_for(c: &Collection) -> Vec<(TabKind, String)> {
        std::iter::once((TabKind::Frequent, "Frequent".to_string()))
            .chain(Self::used_groups(c).map(|g| (TabKind::Group(g.id.clone()), g.label.clone())))
            // Append so Ctrl+2..9 keeps the same group assignments.
            .chain(
                c.items
                    .iter()
                    .any(|i| i.usage.last_used.is_some() && i.usage.count > 0)
                    .then(|| (TabKind::Recent, "Recent".to_string())),
            )
            .collect()
    }

    fn capture(&mut self, c: &Collection) {
        self.tabs = Self::tabs_for(c);
        self.tab = self.tab.min(self.tabs.len() - 1);
        self.refresh_from(c);
    }

    /// Groups were created, renamed, deleted, filled or emptied while the launcher is open:
    /// the tab bar follows. A tab whose group is gone falls back to Frequent.
    fn rebuild_tabs(&mut self, now: f64, c: &Collection) {
        if self.phase == Phase::Resting {
            return;
        }
        let tabs = Self::tabs_for(c);
        if tabs == self.tabs {
            return;
        }
        let current = self.tabs.get(self.tab).map(|t| t.0.clone());
        self.tabs = tabs;
        if let Some(i) = self
            .tabs
            .iter()
            .position(|t| Some(&t.0) == current.as_ref())
        {
            self.tab = i;
            return;
        }
        self.tab = 0;
        self.base_list = self.list_for_tab(c);
        // Behind All shortcuts or a search the fan shows something else; it picks the new
        // list up when it returns.
        if self.grid.is_none() && self.search.is_empty() {
            self.list = self.base_list.clone();
            self.relayout();
            self.page = 0;
            self.selected = None;
            self.show_page(now, Transition::Swap);
        }
    }

    fn list_for_tab(&self, c: &Collection) -> Vec<ItemId> {
        match &self.tabs[self.tab].0 {
            TabKind::Frequent => ranking::frequent(c, usize::from(c.settings.frequent_limit)),
            TabKind::Group(g) => ranking::category_items(c, g),
            TabKind::Recent => ranking::recent(c),
        }
    }

    /// Updates labels/missing flags and the total count without changing the visible order.
    pub fn refresh_from(&mut self, c: &Collection) {
        self.labels = c
            .items
            .iter()
            .map(|i| (i.id, (i.name.clone(), i.missing)))
            .collect();
        // Second line of the hover caption: group and launch count.
        self.details = c
            .items
            .iter()
            .map(|i| {
                let group = i
                    .group
                    .as_ref()
                    .and_then(|g| c.groups.iter().find(|x| &x.id == g))
                    .map_or("Unsorted", |g| g.label.as_str());
                let uses = match i.usage.count {
                    0 => "not opened yet".to_string(),
                    1 => "opened once".to_string(),
                    n => format!("opened {n}×"),
                };
                let text = if i.missing {
                    "target not found · click to repair".to_string()
                } else {
                    format!("{group} · {uses}")
                };
                (i.id, text)
            })
            .collect();
        self.all_count = c.items.len();
    }

    /// Full name (and details) of the hovered or selected icon, shown under it.
    fn caption(&self, now: f64) -> Option<CaptionVisual> {
        if self.menu.is_some() || self.popover.is_some() {
            return None;
        }
        let detail = |id: &ItemId| self.details.get(id).cloned().unwrap_or_default();
        let name = |id: &ItemId| self.labels.get(id).map(|l| l.0.clone());
        if let Some(g) = &self.grid {
            if g.drag.is_some_and(|d| d.moving) {
                return None;
            }
            if self.hot == Some(Hot::ChipAdd) {
                let r = self.grid_chip_layout().1;
                if r.w > r.h {
                    return None;
                }
                return Some(CaptionVisual {
                    name: "New group".into(),
                    detail: String::new(),
                    anchor: PointF::new(r.center().x, r.bottom() + 6.0),
                    out: PointF::new(0.0, 1.0),
                    rotation_deg: 0.0,
                    id: None,
                    alpha: 1.0,
                });
            }
            let i = match self.hot {
                Some(Hot::GridCell(i)) => Some(i),
                _ => g.selected,
            }?;
            let id = g.ids.get(i)?;
            let l = self.grid_layout(g, g.scroll.value(now));
            let cell = l.cell(i);
            if !l.viewport.intersects(&cell) {
                return None;
            }
            return Some(CaptionVisual {
                name: name(id)?,
                detail: detail(id),
                anchor: PointF::new(cell.center().x, cell.bottom() + 6.0),
                out: PointF::new(0.0, 1.0),
                rotation_deg: 0.0,
                id: Some(*id),
                alpha: g.alpha.value(now).clamp(0.0, 1.0),
            });
        }
        let t = self.tiles.get(self.selected?)?;
        let hover = t.hover.value(now).clamp(0.0, 1.0);
        if hover < 0.05 || self.phase == Phase::Closing {
            return None;
        }
        // If a caption would be pushed over the icon by the top or bottom
        // edge, flip it into the gap between the fan and the controls.
        let mut out = self.dir();
        let side = t.slot.size * t.anim.scale.value(now) * HOVER_SCALE;
        let mut rotation_deg = t.slot.rotation_deg;
        let center = t.anim.pos(now);
        let mut anchor = parts::caption_anchor(center, side, rotation_deg, out);
        let room = if out.y < 0.0 {
            anchor.y - self.env.work_area.y
        } else {
            self.env.work_area.bottom() - anchor.y
        };
        if out.y.abs() > 0.99 && room < parts::CAPTION_H + 6.0 {
            let inward = PointF::new(0.0, -out.y);
            let edge = parts::rotated_bounds(center, side, side, rotation_deg).h / 2.0;
            let alt = PointF::new(center.x, center.y + inward.y * (edge + parts::CAPTION_GAP));
            let bounds = RectF::centered(
                PointF::new(alt.x, alt.y + inward.y * parts::CAPTION_H / 2.0),
                parts::CAPTION_MAX_W,
                parts::CAPTION_H,
            );
            if !bounds.intersects(&self.layout.controls)
                && self.env.work_area.contains_rect(&bounds)
            {
                anchor = alt;
                out = inward;
                rotation_deg = 0.0;
            }
        }
        Some(CaptionVisual {
            name: name(&t.id)?,
            detail: detail(&t.id),
            anchor,
            out,
            rotation_deg,
            id: Some(t.id),
            alpha: hover,
        })
    }

    fn relayout(&mut self) {
        let inp = FanInput {
            node_center: self.env.node,
            work_area: self.env.work_area,
            tile_count: self.list.len(),
            locked_deg: self.fan_dir.degrees(),
            ..FanInput::default()
        };
        self.layout = FanLayout::compute(&inp);
    }

    pub fn open(&mut self, c: &Collection, now: f64, focus_search: bool) {
        self.activity(now);
        let motion = self.env.motion;
        match self.phase {
            Phase::Open | Phase::Opening => {}
            Phase::Closing => {
                let n = self.tiles.len();
                for (i, t) in self.tiles.iter_mut().enumerate() {
                    t.anim.open_to(t.slot.center, 1.0, i, n, now, motion);
                }
                // All shortcuts was fading out with the fan: bring it back instead of
                // leaving an invisible panel that still takes the input.
                if let Some(g) = &mut self.grid {
                    g.alpha.animate(1.0, now, 0.0, 180.0, ease_out_cubic);
                    self.shading.animate(1.0, now, 0.0, 280.0, ease_out_cubic);
                    self.focus = Focus::Search;
                    self.phase = Phase::Opening;
                    return;
                }
            }
            Phase::Resting => {
                self.tab = 0;
                self.capture(c);
                self.search.clear();
                self.base_list = self.list_for_tab(c);
                self.list = self.base_list.clone();
                self.relayout();
                self.page = 0;
                self.selected = None;
                self.hot = None;
                self.pressed = None;
                self.leaving.clear();
                self.grid = None;
                self.show_page(now, Transition::Unfold);
            }
        }
        self.focus = if focus_search {
            Focus::Search
        } else {
            Focus::None
        };
        self.controls_alpha.animate(
            1.0,
            now,
            if motion == Motion::Full { 60.0 } else { 0.0 },
            200.0,
            ease_out_cubic,
        );
        self.shading.animate(1.0, now, 0.0, 280.0, ease_out_cubic);
        self.phase = Phase::Opening;
    }

    pub fn close(&mut self, now: f64) {
        if !self.is_open() {
            return;
        }
        let motion = self.env.motion;
        let n = self.tiles.len();
        for (i, t) in self.tiles.iter_mut().enumerate() {
            t.anim.close_to(self.env.node, i, n, now, motion);
            t.hover.animate(0.0, now, 0.0, HOVER_MS, ease_out_cubic);
            t.pop.animate(0.0, now, 0.0, HOVER_MS, ease_out_cubic);
            t.nx.animate(0.0, now, 0.0, HOVER_MS, ease_out_cubic);
            t.ny.animate(0.0, now, 0.0, HOVER_MS, ease_out_cubic);
        }
        for t in &mut self.leaving {
            t.anim.opacity.animate(0.0, now, 0.0, 80.0, ease_out_cubic);
        }
        self.controls_alpha
            .animate(0.0, now, 0.0, 120.0, ease_out_cubic);
        self.shading.animate(0.0, now, 0.0, 180.0, ease_out_cubic);
        if let Some(g) = &mut self.grid {
            g.alpha.animate(0.0, now, 0.0, 140.0, ease_out_cubic);
        }
        self.phase = Phase::Closing;
        self.menu = None;
        self.popover = None;
        self.hot = None;
        self.pressed = None;
    }

    /// Advances phase transitions; returns true while anything is still animating.
    pub fn tick(&mut self, now: f64) -> bool {
        self.leaving.retain(|t| !t.anim.done(now));
        let tiles_done = self.tiles.iter().all(|t| {
            t.anim.done(now)
                && t.hover.done(now)
                && t.pop.done(now)
                && t.nx.done(now)
                && t.ny.done(now)
        });
        let ui_done = self.controls_alpha.done(now)
            && self.shading.done(now)
            && self
                .grid
                .as_ref()
                .is_none_or(|g| g.alpha.done(now) && g.scroll.done(now));
        match self.phase {
            Phase::Opening if tiles_done && ui_done => self.phase = Phase::Open,
            Phase::Closing if tiles_done && ui_done => {
                self.phase = Phase::Resting;
                self.tiles.clear();
                self.grid = None;
            }
            _ => {}
        }
        self.check_idle(now);
        // Long press on an icon: enter edit mode with that icon picked up.
        if let Some(g) = &mut self.grid
            && g.edit_since.is_none()
            && let Some((cell, at, t)) = g.press
            && now - t >= LONG_PRESS_MS
            && let Some(&id) = g.ids.get(cell)
        {
            g.press = None;
            g.drag = Some(CellDrag {
                id,
                from: at,
                pos: at,
                moving: false,
            });
            self.pressed = None;
            self.start_edit(now);
        }
        let editing = self.grid_editing();
        let node_done = self.node_alpha.done(now)
            && self.node_scale.done(now)
            && self.node_hover.done(now)
            && self.node_drop.done(now);
        let toast_anim = self.toast.as_ref().is_some_and(|t| {
            let e = now - t.start;
            !(TOAST_IN_MS..TOAST_IN_MS + t.hold).contains(&e)
        });
        if self.toast.as_ref().is_some_and(|t| now >= t.end()) {
            self.toast = None;
        }
        self.flyers.retain(|f| now < f.end());
        // Edit mode animates continuously (jiggling icons) until it ends.
        editing
            || !(tiles_done
                && ui_done
                && node_done
                && self.leaving.is_empty()
                && !toast_anim
                && self.flyers.is_empty())
    }

    // ---- page / list transitions ---------------------------------------------------------

    fn page_ids(&self) -> Vec<ItemId> {
        let cap = self.layout.capacity.max(1);
        self.list
            .iter()
            .copied()
            .skip(self.page * cap)
            .take(cap)
            .collect()
    }

    fn perp(&self) -> PointF {
        let d = self.layout.direction_deg.to_radians();
        PointF::new(-d.sin(), d.cos())
    }

    fn show_page(&mut self, now: f64, tr: Transition) {
        let motion = self.env.motion;
        let ids = self.page_ids();
        let n = ids.len();
        let perp = self.perp();
        let mut old = std::mem::take(&mut self.tiles);
        match tr {
            Transition::Unfold => old.clear(),
            Transition::Swap => {
                for t in &mut old {
                    let s = t.anim.scale.value(now) * 0.9;
                    t.anim.slide_to(t.anim.pos(now), s, 0.0, now, motion);
                }
            }
            Transition::Slide(dir) => {
                for t in &mut old {
                    let p = t.anim.pos(now);
                    let k = -dir as f32 * SLIDE_DIST;
                    t.anim.slide_to(
                        PointF::new(p.x + perp.x * k, p.y + perp.y * k),
                        0.8,
                        0.0,
                        now,
                        motion,
                    );
                }
            }
        }
        self.leaving.extend(old);
        self.tiles = ids
            .into_iter()
            .zip(self.layout.slots.iter().copied())
            .enumerate()
            .map(|(i, (id, slot))| {
                let mut anim = match tr {
                    Transition::Unfold => TileAnim::at(self.env.node, FOLDED_SCALE, 0.0),
                    Transition::Swap => TileAnim::at(slot.center, 0.9, 0.0),
                    Transition::Slide(dir) => {
                        let k = dir as f32 * SLIDE_DIST;
                        TileAnim::at(
                            PointF::new(slot.center.x + perp.x * k, slot.center.y + perp.y * k),
                            0.8,
                            0.0,
                        )
                    }
                };
                match tr {
                    Transition::Unfold => anim.open_to(slot.center, 1.0, i, n, now, motion),
                    Transition::Swap => {
                        let d = if motion == Motion::Full {
                            (i as f64 * 12.0).min(80.0)
                        } else {
                            0.0
                        };
                        anim.x.animate(slot.center.x, now, 0.0, 0.0, ease_out_cubic);
                        anim.y.animate(slot.center.y, now, 0.0, 0.0, ease_out_cubic);
                        let dur = if motion == Motion::Full { SWAP_MS } else { 0.0 };
                        anim.scale.animate(1.0, now, d, dur, ease_out_cubic);
                        anim.opacity.animate(1.0, now, d, SWAP_MS, ease_out_cubic);
                    }
                    Transition::Slide(_) => anim.slide_to(slot.center, 1.0, 1.0, now, motion),
                }
                Tile {
                    id,
                    slot,
                    anim,
                    hover: Anim::new(0.0),
                    pop: Anim::new(0.0),
                    nx: Anim::new(0.0),
                    ny: Anim::new(0.0),
                }
            })
            .collect();
        self.hot = None;
        if let Some(sel) = self.selected {
            self.selected = (!self.tiles.is_empty()).then(|| sel.min(self.tiles.len() - 1));
            self.apply_selection(now);
        }
    }

    fn set_page(&mut self, page: usize, now: f64) -> bool {
        if page >= self.pages() || page == self.page {
            return false;
        }
        let dir = if page > self.page { 1 } else { -1 };
        self.page = page;
        self.show_page(now, Transition::Slide(dir));
        true
    }

    fn switch_tab(&mut self, tab: usize, now: f64, c: &Collection) {
        if tab >= self.tabs.len() || (tab == self.tab && self.search.is_empty()) {
            return;
        }
        self.tab = tab;
        self.search.clear();
        self.base_list = self.list_for_tab(c);
        self.list = self.base_list.clone();
        self.relayout();
        self.page = 0;
        self.show_page(now, Transition::Swap);
    }

    fn update_search(&mut self, now: f64, c: &Collection) {
        self.list = if self.search.is_empty() {
            self.base_list.clone()
        } else {
            search::search(&c.items, &self.search.text())
        };
        self.relayout();
        self.page = 0;
        self.selected = (!self.search.is_empty() && !self.list.is_empty()).then_some(0);
        self.show_page(now, Transition::Swap);
    }

    // ---- selection / hover ---------------------------------------------------------------

    fn apply_selection(&mut self, now: f64) {
        let hot_tile = match self.hot {
            Some(Hot::Tile(i)) => Some(i),
            _ => None,
        };
        let full = self.env.motion == Motion::Full;
        // The emphasised tile (pointer first, else keyboard) pushes its neighbours aside a
        // little, so its growth does not close the gaps.
        let lead = hot_tile
            .or(self.selected)
            .and_then(|i| self.tiles.get(i))
            .map(|t| (t.id, t.slot.center, t.slot.size));
        for (i, t) in self.tiles.iter_mut().enumerate() {
            let on = Some(i) == self.selected || Some(i) == hot_tile;
            let target = if on { 1.0 } else { 0.0 };
            if t.hover.target() != target {
                t.hover.animate(target, now, 0.0, HOVER_MS, ease_out_cubic);
                if on && full {
                    t.pop.animate(1.0, now, 0.0, POP_MS, ease_out_back);
                } else {
                    t.pop.animate(target, now, 0.0, HOVER_MS, ease_out_cubic);
                }
            }
            let (nx, ny) = match lead {
                Some((id, c, size)) if full && id != t.id => {
                    let (dx, dy) = (t.slot.center.x - c.x, t.slot.center.y - c.y);
                    let d = (dx * dx + dy * dy).sqrt().max(1.0);
                    // Full push for the direct neighbours, fading out over two tile widths.
                    let k = NUDGE * (1.0 - (d - size) / (size * 1.6)).clamp(0.0, 1.0);
                    (dx / d * k, dy / d * k)
                }
                _ => (0.0, 0.0),
            };
            if t.nx.target() != nx || t.ny.target() != ny {
                t.nx.animate(nx, now, 0.0, NUDGE_MS, ease_out_cubic);
                t.ny.animate(ny, now, 0.0, NUDGE_MS, ease_out_cubic);
            }
        }
    }

    /// Tile indices sorted left-to-right (top-to-bottom for a fan that opens sideways).
    fn visual_order(&self) -> Vec<usize> {
        let perp = self.perp();
        let across = perp.x.abs() >= perp.y.abs();
        let mut v: Vec<usize> = (0..self.tiles.len()).collect();
        let key = |i: usize| {
            let c = self.tiles[i].slot.center;
            if across { c.x } else { c.y }
        };
        v.sort_by(|a, b| key(*a).total_cmp(&key(*b)));
        v
    }

    fn move_selection(&mut self, step: i32, now: f64) {
        if self.tiles.is_empty() {
            return;
        }
        let order = self.visual_order();
        let Some(cur) = self
            .selected
            .and_then(|s| order.iter().position(|&i| i == s))
        else {
            self.selected = Some(0);
            self.apply_selection(now);
            return;
        };
        let next = cur as i32 + step;
        if next < 0 {
            if self.set_page(self.page.wrapping_sub(1), now) {
                self.selected = self.visual_order().last().copied();
            }
        } else if next as usize >= order.len() {
            if self.set_page(self.page + 1, now) {
                self.selected = self.visual_order().first().copied();
            }
        } else {
            self.selected = Some(order[next as usize]);
        }
        self.apply_selection(now);
    }

    // ---- hit testing ---------------------------------------------------------------------

    fn tile_at(&self, p: PointF, now: f64) -> Option<usize> {
        let mut best: Option<(usize, f32)> = None;
        for (i, t) in self.tiles.iter().enumerate() {
            if t.anim.opacity.value(now) < 0.3 {
                continue;
            }
            let c = t.anim.pos(now);
            let r = t.slot.rotation_deg.to_radians();
            let (dx, dy) = (p.x - c.x, p.y - c.y);
            let lx = dx * r.cos() + dy * r.sin();
            let ly = -dx * r.sin() + dy * r.cos();
            let half =
                t.slot.size * t.anim.scale.value(now) * (1.0 + 0.08 * t.hover.value(now)) / 2.0;
            if lx.abs() <= half && ly.abs() <= half && best.is_none_or(|(_, s)| t.slot.size > s) {
                best = Some((i, t.slot.size));
            }
        }
        best.map(|b| b.0)
    }

    fn hit(&self, p: PointF, now: f64) -> Option<Hot> {
        if self.toast_action_hit(p, now) {
            return Some(Hot::ToastAction);
        }
        if let Some(m) = &self.menu
            && self.menu_geom(m).0.contains(p)
        {
            return Some(Hot::Menu);
        }
        if RectF::centered(self.env.node, 56.0, 56.0).contains(p) && p.dist(self.env.node) <= 28.0 {
            return Some(Hot::Node);
        }
        if !self.is_open() {
            return None;
        }
        if let Some(g) = &self.grid {
            return self.grid_hit(g, p, now);
        }
        if let Some(i) = self.tile_at(p, now) {
            return Some(Hot::Tile(i));
        }
        let parts = parts::controls_parts(self.layout.controls);
        if self.search.is_empty() && self.all_count > 0 {
            let layout = parts::tab_layout(parts.tabs_row, self.tabs.len(), self.tab);
            if let Some((i, _)) = layout.tabs.iter().find(|(_, r)| r.contains(p)) {
                return Some(Hot::Tab(*i));
            }
            if let Some(arrows) = layout.arrows
                && let Some(i) = arrows.iter().position(|r| r.contains(p))
            {
                return Some(Hot::TabPage(i));
            }
        }
        if self.pages() > 1
            && let Some(i) = parts.page_buttons().iter().position(|r| r.contains(p))
        {
            return Some(Hot::Page(i));
        }
        if parts.settings.contains(p) {
            return Some(Hot::Settings);
        }
        if !self.search.is_empty() && parts::clear_button(parts.search).contains(p) {
            return Some(Hot::ClearSearch);
        }
        if parts.search.contains(p) {
            return Some(Hot::Search);
        }
        if parts.all_button.contains(p) {
            return Some(Hot::All);
        }
        self.layout.controls.contains(p).then_some(Hot::Controls)
    }

    /// True if the point hits something interactive (used for the window's hit-test).
    pub fn is_interactive(&self, p: PointF, now: f64) -> bool {
        self.hit(p, now).is_some()
    }

    // ---- input ---------------------------------------------------------------------------

    pub fn on_mouse_move(&mut self, p: PointF, now: f64) {
        if self.menu.is_some() {
            let row = self.menu_row_at(p);
            if let Some(m) = &mut self.menu
                && row.is_some()
            {
                m.hover = row;
            }
            return;
        }
        if let Some(g) = &mut self.grid {
            // Moving away cancels a pending long press; in edit mode it drags the icon.
            if g.press.is_some_and(|(_, at, _)| at.dist(p) > DRAG_SLOP) {
                g.press = None;
            }
            if let Some(d) = &mut g.drag {
                d.moving |= d.from.dist(p) > DRAG_SLOP;
                d.pos = p;
            }
        }
        let hot = self.hit(p, now);
        if hot == self.hot {
            return;
        }
        self.hot = hot;
        if let Some(Hot::Tile(i)) = hot {
            self.selected = Some(i);
            if self.focus == Focus::None {
                self.focus = Focus::Tiles;
            }
        } else if self.search.is_empty()
            && (self.focus != Focus::Tiles
                || matches!(
                    hot,
                    Some(Hot::Tab(_) | Hot::Search | Hot::All | Hot::Settings)
                ))
        {
            self.selected = self
                .selected
                .filter(|_| self.focus == Focus::Tiles && hot.is_none());
        }
        let node_hot = if hot == Some(Hot::Node) { 1.0 } else { 0.0 };
        self.node_hover
            .animate(node_hot, now, 0.0, HOVER_MS, ease_out_cubic);
        self.apply_selection(now);
    }

    pub fn on_mouse_leave(&mut self, now: f64) {
        self.hot = None;
        self.node_hover
            .animate(0.0, now, 0.0, HOVER_MS, ease_out_cubic);
        self.apply_selection(now);
    }

    pub fn on_mouse_down(&mut self, p: PointF, now: f64) -> SceneAction {
        if !self.is_open() && self.menu.is_none() && !self.toast_action_hit(p, now) {
            return SceneAction::None;
        }
        if let Some(pop) = &self.popover {
            let (save, cancel) = self.popover_buttons(pop);
            if save.contains(p) {
                self.swallow_up = true;
                return self.popover_key(Key::Enter, Mods::default());
            }
            if cancel.contains(p) {
                self.swallow_up = true;
                self.popover = None;
                return SceneAction::None;
            }
            if !self.popover_rect(pop).contains(p) {
                self.popover = None;
                self.swallow_up = true;
            }
            return SceneAction::None;
        }
        if let Some(m) = &self.menu {
            if !self.menu_geom(m).0.contains(p) {
                self.close_menu();
                self.swallow_up = true;
            }
            return SceneAction::None;
        }
        let hot = self.hit(p, now);
        self.pressed = hot;
        if let Some(Hot::GridCell(i)) = hot
            && let Some(g) = &mut self.grid
        {
            if g.edit_since.is_some() {
                // Already editing: pick the icon up straight away.
                g.drag = g.ids.get(i).map(|&id| CellDrag {
                    id,
                    from: p,
                    pos: p,
                    moving: false,
                });
            } else {
                g.press = Some((i, p, now));
            }
        }
        match hot {
            Some(Hot::Node) => SceneAction::Close,
            Some(Hot::Search) => {
                self.focus = Focus::Search;
                SceneAction::None
            }
            Some(Hot::GridSearch) => {
                self.focus = Focus::Search;
                SceneAction::None
            }
            Some(
                Hot::Tile(_)
                | Hot::Tab(_)
                | Hot::TabPage(_)
                | Hot::Page(_)
                | Hot::Settings
                | Hot::ClearSearch
                | Hot::GridBack
                | Hot::All
                | Hot::Controls
                | Hot::GridCell(_)
                | Hot::Chip(_)
                | Hot::ChipAdd
                | Hot::ChipDone
                | Hot::ToastAction
                | Hot::Panel
                | Hot::Menu,
            ) => SceneAction::None,
            None => SceneAction::Close,
        }
    }

    pub fn on_mouse_up(&mut self, p: PointF, now: f64, c: &Collection) -> SceneAction {
        if std::mem::take(&mut self.swallow_up) || self.popover.is_some() {
            self.pressed = None;
            return SceneAction::None;
        }
        if self.menu.is_some() {
            self.pressed = None;
            return match self.menu_row_at(p) {
                Some(row) => self.activate_menu(row, c),
                None => SceneAction::None,
            };
        }
        // Edit mode: dropping a picked-up icon on a chip moves it into that group.
        let drag = self.grid.as_mut().and_then(|g| {
            g.press = None;
            g.drag.take()
        });
        if let Some(d) = drag {
            self.pressed = None;
            if !d.moving {
                return SceneAction::None;
            }
            return match self.drop_target(p) {
                Some(Some(i)) => {
                    let group = self
                        .grid
                        .as_ref()
                        .and_then(|g| g.chips.get(i))
                        .and_then(|ch| ch.0.drop_group());
                    SceneAction::Command(d.id, Command::SetGroup(group))
                }
                Some(None) => {
                    self.popover = Some(Popover {
                        item: d.id,
                        group: None,
                        kind: PopKind::NewGroup,
                        field: TextField::default(),
                        at: p,
                    });
                    SceneAction::None
                }
                None => SceneAction::None,
            };
        }
        let pressed = self.pressed.take();
        if pressed == Some(Hot::ToastAction) && self.hit(p, now) == pressed {
            self.toast = None;
            return SceneAction::ToastAction;
        }
        if !self.is_open() || pressed != self.hit(p, now) {
            return SceneAction::None;
        }
        let editing = self.grid_editing();
        match pressed {
            Some(Hot::Tile(i)) => {
                let Some(t) = self.tiles.get(i) else {
                    return SceneAction::None;
                };
                let id = t.id;
                if self.labels.get(&id).is_some_and(|l| l.1) {
                    self.open_menu(id, p, c);
                    SceneAction::None
                } else {
                    SceneAction::Launch(id)
                }
            }
            Some(Hot::Tab(i)) => {
                self.switch_tab(i, now, c);
                SceneAction::None
            }
            Some(Hot::Page(i)) => {
                let step = if i == 0 { self.pages() - 1 } else { 1 };
                self.set_page((self.page + step) % self.pages(), now);
                SceneAction::None
            }
            Some(Hot::TabPage(dir)) => {
                let n = parts::VISIBLE_TABS;
                let pages = self.tabs.len().div_ceil(n);
                let next = if dir == 0 { pages - 1 } else { 1 };
                self.switch_tab(((self.tab / n + next) % pages) * n, now, c);
                SceneAction::None
            }
            Some(Hot::Settings) => SceneAction::App(AppCommand::OpenSettings),
            Some(Hot::ClearSearch) => {
                self.search.clear();
                self.focus = Focus::Search;
                self.hot = None;
                self.search_changed(now, c);
                SceneAction::None
            }
            Some(Hot::GridBack) => {
                self.hide_grid(now, c);
                SceneAction::None
            }
            Some(Hot::All) => SceneAction::ShowAll,
            // In edit mode a click never launches.
            Some(Hot::GridCell(_)) if editing => SceneAction::None,
            Some(Hot::GridCell(i)) => self
                .grid
                .as_ref()
                .and_then(|g| g.ids.get(i).copied())
                .map_or(SceneAction::None, SceneAction::Launch),
            Some(Hot::ChipDone | Hot::Panel) if editing => {
                self.end_edit();
                SceneAction::None
            }
            Some(Hot::ChipDone) => {
                self.start_edit(now);
                SceneAction::None
            }
            Some(Hot::ChipAdd) => {
                let at = self.grid_chip_layout().1.center();
                self.popover = Some(Popover {
                    item: ItemId(0),
                    group: None,
                    kind: PopKind::AddGroup,
                    field: TextField::default(),
                    at,
                });
                SceneAction::None
            }
            Some(Hot::Chip(i)) => {
                if let Some(g) = &mut self.grid {
                    g.chip = i;
                }
                self.grid_refilter(now, c);
                SceneAction::None
            }
            _ => SceneAction::None,
        }
    }

    /// Right click: item menu for a tile, launcher menu for the node or direction button.
    pub fn on_context(&mut self, p: PointF, now: f64) -> SceneAction {
        if self.popover.is_some() {
            return SceneAction::None;
        }
        match self.hit(p, now) {
            Some(Hot::Node) => SceneAction::NodeMenu(p),
            Some(Hot::Tile(i)) => SceneAction::ContextMenu(self.tiles[i].id, p),
            Some(Hot::GridCell(i)) => self
                .grid
                .as_ref()
                .and_then(|g| g.ids.get(i))
                .map_or(SceneAction::None, |&id| SceneAction::ContextMenu(id, p)),
            Some(Hot::Chip(i)) => {
                let chip = self.grid.as_ref().and_then(|g| g.chips.get(i)).cloned();
                if let Some((Chip::Group(g), label)) = chip {
                    self.open_group_menu(g, label, p);
                }
                SceneAction::None
            }
            _ => SceneAction::None,
        }
    }

    pub fn on_wheel(&mut self, delta: f32, now: f64) {
        if !self.is_open() || self.menu.is_some() || self.popover.is_some() {
            return;
        }
        if let Some(g) = &self.grid {
            let target = g.scroll.target() - delta * (CELL + CELL_GAP) * 1.5;
            self.grid_scroll_to(target, now);
            return;
        }
        if delta < 0.0 {
            self.set_page(self.page + 1, now);
        } else if delta > 0.0 && self.page > 0 {
            self.set_page(self.page - 1, now);
        }
    }

    pub fn on_char(&mut self, ch: char, now: f64, c: &Collection) {
        if !self.is_open() || ch.is_control() {
            return;
        }
        if let Some(p) = &mut self.popover {
            p.field.insert(ch);
            return;
        }
        if self.menu.is_some() {
            return;
        }
        self.focus = Focus::Search;
        self.search.insert(ch);
        self.search_changed(now, c);
    }

    pub fn paste(&mut self, text: &str, now: f64, c: &Collection) {
        if let Some(p) = &mut self.popover {
            p.field.insert_str(text);
            return;
        }
        self.focus = Focus::Search;
        self.search.insert_str(text);
        self.search_changed(now, c);
    }

    fn search_changed(&mut self, now: f64, c: &Collection) {
        if self.grid.is_some() {
            self.grid_refilter(now, c)
        } else {
            self.update_search(now, c)
        }
    }

    pub fn on_key(&mut self, key: Key, mods: Mods, now: f64, c: &Collection) -> SceneAction {
        if self.menu.is_some() {
            return self.menu_key(key, c);
        }
        if !self.is_open() {
            return SceneAction::None;
        }
        if self.popover.is_some() {
            return self.popover_key(key, mods);
        }
        if mods.ctrl && !mods.alt {
            match key {
                Key::Letter('K') => {
                    self.focus = Focus::Search;
                    self.search.select_all();
                    return SceneAction::None;
                }
                Key::Letter('R') if self.grid.is_none() => {
                    if let Some(i) = self.tabs.iter().position(|t| t.0 == TabKind::Recent) {
                        self.switch_tab(i, now, c);
                    }
                    return SceneAction::None;
                }
                _ => {}
            }
        }
        // Keep the caret in the edit field while browsing matches in search rank order.
        if self.focus == Focus::Search
            && !self.search.is_empty()
            && matches!(key, Key::Up | Key::Down)
        {
            let (current, count) = if let Some(g) = &self.grid {
                (g.selected.unwrap_or(0), g.ids.len())
            } else {
                (
                    self.page * self.capacity() + self.selected.unwrap_or(0),
                    self.list.len(),
                )
            };
            if count > 0 {
                let next = if key == Key::Up {
                    current.saturating_sub(1)
                } else {
                    (current + 1).min(count - 1)
                };
                if self.grid.is_some() {
                    self.grid_select(next, now);
                } else {
                    let capacity = self.capacity().max(1);
                    self.set_page(next / capacity, now);
                    self.selected = Some(next % capacity);
                    self.apply_selection(now);
                }
            }
            return SceneAction::None;
        }
        if self.grid.is_some() {
            return self.grid_key(key, mods, now, c);
        }
        let editing = self.focus == Focus::Search;
        match key {
            Key::Escape => {
                if !self.search.is_empty() {
                    self.search.clear();
                    self.update_search(now, c);
                    SceneAction::None
                } else {
                    SceneAction::Close
                }
            }
            Key::Enter => match (self.focus, self.selected_id()) {
                (Focus::All, _) => SceneAction::ShowAll,
                (Focus::Tabs, _) => SceneAction::None,
                (_, Some(id)) => SceneAction::Launch(id),
                _ if !self.search.is_empty() => self
                    .list
                    .first()
                    .map_or(SceneAction::None, |&id| SceneAction::Launch(id)),
                _ => SceneAction::None,
            },
            Key::Left | Key::Right if editing && !self.search.is_empty() => {
                if key == Key::Left {
                    self.search.left(mods.shift)
                } else {
                    self.search.right(mods.shift)
                }
                SceneAction::None
            }
            Key::Left | Key::Right if self.focus == Focus::Tabs => {
                let n = self.tabs.len();
                let t = if key == Key::Left {
                    (self.tab + n - 1) % n
                } else {
                    (self.tab + 1) % n
                };
                self.switch_tab(t, now, c);
                SceneAction::None
            }
            Key::Left | Key::Right => {
                if self.focus != Focus::Tiles {
                    self.focus = Focus::Tiles;
                    if self.selected.is_none() {
                        self.selected = (!self.tiles.is_empty()).then_some(0);
                        self.apply_selection(now);
                        return SceneAction::None;
                    }
                }
                self.move_selection(if key == Key::Left { -1 } else { 1 }, now);
                SceneAction::None
            }
            Key::Up => {
                match self.focus {
                    Focus::All => self.focus = Focus::Search,
                    Focus::Search => self.focus = Focus::Tabs,
                    _ => {
                        self.focus = Focus::Tiles;
                        if self.selected.is_none() {
                            self.selected = (!self.tiles.is_empty()).then_some(0);
                        }
                    }
                }
                self.apply_selection(now);
                SceneAction::None
            }
            Key::Down => {
                self.focus = match self.focus {
                    Focus::Tiles | Focus::None => Focus::Tabs,
                    Focus::Tabs => Focus::Search,
                    _ => Focus::All,
                };
                if self.focus != Focus::Tiles && self.search.is_empty() {
                    self.selected = None;
                }
                self.apply_selection(now);
                SceneAction::None
            }
            Key::Tab => {
                let n = self.tabs.len();
                let t = if mods.shift {
                    (self.tab + n - 1) % n
                } else {
                    (self.tab + 1) % n
                };
                self.switch_tab(t, now, c);
                SceneAction::None
            }
            Key::Digit(d) if mods.ctrl && d >= 1 => {
                self.switch_tab(usize::from(d - 1), now, c);
                SceneAction::None
            }
            Key::PageDown => {
                self.set_page(self.page + 1, now);
                SceneAction::None
            }
            Key::PageUp => {
                if self.page > 0 {
                    self.set_page(self.page - 1, now);
                }
                SceneAction::None
            }
            Key::Home | Key::End if editing => {
                if key == Key::Home {
                    self.search.home()
                } else {
                    self.search.end()
                }
                SceneAction::None
            }
            Key::Backspace | Key::Delete => {
                self.focus = Focus::Search;
                let before = self.search.text();
                match (key, mods.ctrl) {
                    (Key::Backspace, true) => self.search.delete_word_back(),
                    (Key::Backspace, false) => self.search.backspace(),
                    _ => self.search.delete(),
                }
                if self.search.text() != before {
                    self.update_search(now, c);
                }
                SceneAction::None
            }
            Key::Letter('A') if mods.ctrl && editing => {
                self.search.select_all();
                SceneAction::None
            }
            Key::Letter('V') if mods.ctrl => SceneAction::Paste,
            Key::Menu => match self.selected.and_then(|i| self.tiles.get(i)) {
                Some(t) => SceneAction::ContextMenu(t.id, t.slot.center),
                None => SceneAction::None,
            },
            _ => SceneAction::None,
        }
    }

    // ---- drawing -------------------------------------------------------------------------

    pub fn frame(&self, now: f64) -> Frame<'_> {
        let label = |id: ItemId| {
            self.labels
                .get(&id)
                .map_or(("", false), |(n, m)| (n.as_str(), *m))
        };
        let visual = |t: &Tile| {
            let (name, missing) = label(t.id);
            let at = t.anim.pos(now);
            TileVisual {
                id: t.id,
                center: PointF::new(at.x + t.nx.value(now), at.y + t.ny.value(now)),
                size: t.slot.size,
                rotation_deg: t.slot.rotation_deg,
                scale: t.anim.scale.value(now),
                opacity: t.anim.opacity.value(now).clamp(0.0, 1.0),
                hover: t.hover.value(now).clamp(0.0, 1.0),
                pop: t.pop.value(now),
                label: name,
                // Small tiles show the icon alone (larger); the name is in the hover caption.
                show_label: t.slot.size >= LABEL_MIN_TILE
                    || (!self.search.is_empty() && t.slot.size >= 68.0),
                missing,
            }
        };
        let mut tiles: Vec<TileVisual> = self
            .leaving
            .iter()
            .chain(self.tiles.iter())
            .map(visual)
            .collect();
        tiles.extend(self.flyers.iter().filter_map(|f| self.flyer_visual(f, now)));
        let ca = self.controls_alpha.value(now).clamp(0.0, 1.0);
        let controls = (ca > 0.0).then(|| ControlsVisual {
            block: self.layout.controls,
            tabs: self.tabs.iter().map(|t| t.1.as_str()).collect(),
            active_tab: if self.search.is_empty() {
                self.tab
            } else {
                usize::MAX
            },
            page: self.page,
            pages: self.pages(),
            arrow_hover: match self.hot {
                Some(Hot::Page(i)) => Some(i),
                _ => None,
            },
            page_hover: match self.hot {
                Some(Hot::TabPage(i)) => Some(i),
                _ => None,
            },
            settings_hover: self.hot == Some(Hot::Settings),
            clear_hover: self.hot == Some(Hot::ClearSearch),
            selection: self.search.selection(),
            hover_tab: match self.hot {
                Some(Hot::Tab(i)) => Some(i),
                _ => None,
            },
            focus_tab: (self.focus == Focus::Tabs).then_some(self.tab),
            search_text: self.search.text(),
            search_focused: self.focus == Focus::Search,
            caret: (self.focus == Focus::Search).then_some(self.search.caret()),
            all_count: self.all_count,
            all_hover: self.hot == Some(Hot::All),
            all_focused: self.focus == Focus::All,
            search_results: (!self.search.is_empty()).then_some(self.list.len()),
            alpha: ca,
        });
        let reach = self
            .layout
            .slots
            .first()
            .map_or(400.0, |s| s.center.dist(self.env.node));
        Frame {
            caption: self.caption(now),
            bounds: self.env.work_area,
            origin: PointF::default(),
            node: self.env.node,
            node_alpha: self.node_alpha.value(now).clamp(0.0, 1.0),
            node_scale: self.node_scale.value(now),
            node_hover: self.node_hover.value(now).clamp(0.0, 1.0),
            node_drop: self.node_drop.value(now).clamp(0.0, 1.0),
            shading: self.shading.value(now).clamp(0.0, 1.0),
            direction_deg: self.layout.direction_deg,
            reach,
            // Set by whoever has a backdrop to put behind the surfaces.
            glass: 0.0,
            node_breath: self.breathing(now).then(|| {
                0.5 - 0.5 * ((now / BREATH_PERIOD_MS) * std::f64::consts::TAU).cos() as f32
            }),
            arc: self.arc_visual(now),
            tiles,
            controls,
            grid: self.grid.as_ref().map(|g| self.grid_visual(g, now)),
            menu: self.menu.as_ref().map(|m| {
                let (panel, rows) = self.menu_geom(m);
                MenuVisual {
                    panel,
                    title: Self::menu_title(m).map(str::to_string),
                    rows: m
                        .entries
                        .iter()
                        .zip(rows)
                        .enumerate()
                        .map(|(i, ((e, label, checked), r))| MenuRow {
                            rect: r,
                            label: label.clone(),
                            glyph: e.glyph(),
                            checked: *checked,
                            hover: m.hover == Some(i),
                            danger: matches!(
                                e,
                                MenuEntry::Cmd(Command::Remove)
                                    | MenuEntry::App(AppCommand::Quit)
                                    | MenuEntry::DeleteGroup
                            ),
                            submenu: e.is_submenu(),
                        })
                        .collect(),
                }
            }),
            popover: self.popover.as_ref().map(|p| PopoverVisual {
                rect: self.popover_rect(p),
                buttons: self.popover_buttons(p),
                title: match p.kind {
                    PopKind::Rename => "Rename".into(),
                    PopKind::NewGroup | PopKind::AddGroup => "New group".into(),
                    PopKind::RenameGroup => "Rename group".into(),
                },
                text: p.field.text(),
                caret: p.field.caret(),
                selection: p.field.selection(),
            }),
            toast: self.toast.as_ref().and_then(|t| {
                let alpha = self.toast_alpha(now);
                (alpha > 0.0).then(|| ToastVisual {
                    rect: self.toast_rect().unwrap_or_default(),
                    text: t.text.clone(),
                    icons: t.icons.clone(),
                    alpha,
                    action: t.action.clone().zip(self.toast_action_rect()),
                    action_hover: self.hot == Some(Hot::ToastAction),
                })
            }),
        }
    }

    fn grid_visual<'s>(&'s self, g: &'s Grid, now: f64) -> GridVisual<'s> {
        let layout = self.grid_layout(g, g.scroll.value(now));
        let hover = match self.hot {
            Some(Hot::GridCell(i)) => Some(i),
            _ => None,
        };
        let cells = layout
            .visible(3.0)
            .map(|(i, rect)| {
                let id = &g.ids[i];
                let (name, missing) = self
                    .labels
                    .get(id)
                    .map_or(("", false), |(n, m)| (n.as_str(), *m));
                let editing = g.edit_since.is_some();
                let on = !editing && (g.selected == Some(i) || hover == Some(i));
                let dragged = g.drag.is_some_and(|d| d.moving && d.id == *id);
                // Each icon wobbles slightly out of phase, like a home screen in edit mode.
                let rotation_deg = match g.edit_since {
                    Some(t0) if self.env.motion == Motion::Full && !dragged => {
                        let s = (now - t0) / 1000.0;
                        (s * std::f64::consts::TAU * 3.2 + i as f64 * 1.7).sin() as f32 * 2.2
                    }
                    _ => 0.0,
                };
                GridCellVisual {
                    rect,
                    id: *id,
                    label: name,
                    missing,
                    highlight: if on { 1.0 } else { 0.0 },
                    rotation_deg,
                    opacity: if dragged { 0.3 } else { 1.0 },
                }
            })
            .collect();
        let (chip_rects, plus_rect, done_rect) = self.grid_chip_layout();
        let moving = g.drag.filter(|d| d.moving);
        let target = moving.and_then(|d| self.drop_target(d.pos));
        GridVisual {
            layout,
            cells,
            chips: g.chips.iter().map(|c| c.1.as_str()).collect(),
            chip_rects,
            plus_rect,
            plus_hover: self.hot == Some(Hot::ChipAdd),
            done_rect,
            done_hover: self.hot == Some(Hot::ChipDone),
            editing: g.edit_since.is_some(),
            drop_chip: target.flatten(),
            drop_plus: target == Some(None),
            drop_label: target.map(|t| match t.and_then(|i| g.chips.get(i)) {
                Some((Chip::Group(_), label)) => format!("Move to {label}"),
                Some(_) => "Remove from group".to_string(),
                None => "New group…".to_string(),
            }),
            drag: moving.map(|d| {
                let (name, missing) = self
                    .labels
                    .get(&d.id)
                    .map_or(("", false), |(n, m)| (n.as_str(), *m));
                (d.id, name, missing, d.pos)
            }),
            active_chip: g.chip,
            hover_chip: match self.hot {
                Some(Hot::Chip(i)) => Some(i),
                _ => None,
            },
            search_text: self.search.text(),
            search_focused: self.focus == Focus::Search,
            caret: self.search.caret(),
            selection: self.search.selection(),
            back_hover: self.hot == Some(Hot::GridBack),
            clear_hover: self.hot == Some(Hot::ClearSearch),
            total: g.all.len(),
            alpha: g.alpha.value(now).clamp(0.0, 1.0),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::anim::{CLOSE_MS, OPEN_MS};
    use crate::model::item::{GroupId, IconSource, Item, Target, Usage};
    use crate::model::store::Collection;
    use std::path::PathBuf;

    fn item(id: u64, name: &str, count: u64, group: Option<&str>) -> Item {
        Item {
            id: ItemId(id),
            name: name.into(),
            target: Target::Path {
                path: PathBuf::from(format!("C:/{id}")),
            },
            icon: IconSource::None,
            custom_icon: None,
            group: group.map(GroupId::new),
            pinned_slot: None,
            usage: Usage {
                count,
                last_used: Some(count as i64),
            },
            added_seq: id,
            origin: None,
            path_is_dir: None,
            missing: false,
        }
    }

    fn coll(n: u64) -> Collection {
        let items = (1..=n)
            .map(|i| item(i, &format!("App {i}"), 100 - i, None))
            .collect();
        Collection {
            items,
            ..Collection::default()
        }
    }

    fn env() -> SceneEnv {
        SceneEnv {
            work_area: RectF::new(0.0, 0.0, 1920.0, 1032.0),
            node: PointF::new(960.0, 958.0),
            motion: Motion::Full,
            measure: None,
        }
    }

    fn opened(c: &Collection) -> Scene {
        let mut s = Scene::new(env());
        s.open(c, 0.0, false);
        s.tick(OPEN_MS + 1.0);
        s
    }

    const DONE: f64 = OPEN_MS + 1.0;

    fn click_at(scene: &mut Scene, c: &Collection, p: PointF, now: f64) -> SceneAction {
        scene.on_mouse_move(p, now);
        assert_eq!(scene.on_mouse_down(p, now), SceneAction::None);
        scene.on_mouse_up(p, now, c)
    }

    #[test]
    fn search_shortcut_selects_all_and_clear_keeps_the_current_view() {
        let c = coll(40);
        let mut s = opened(&c);
        let ctrl = Mods {
            ctrl: true,
            ..Default::default()
        };
        let settings = parts::controls_parts(s.layout.controls).settings.center();
        assert_eq!(
            click_at(&mut s, &c, settings, DONE),
            SceneAction::App(AppCommand::OpenSettings)
        );
        for grid in [false, true] {
            if grid {
                s.show_grid(DONE, &c);
                s.tick(DONE + 500.0);
            }
            let t = DONE + 1000.0;
            s.replace_search("App 23", t, &c);
            s.on_key(Key::Letter('K'), ctrl, t, &c);
            assert_eq!(s.search.selection(), Some((0, 6)));
            s.on_char('3', t, &c);
            assert_eq!(s.search_text(), "3");
            let field = s.accessible_results().0;
            assert_eq!(
                click_at(&mut s, &c, parts::clear_button(field).center(), t),
                SceneAction::None
            );
            assert!(s.search.is_empty());
            assert_eq!(s.focus, Focus::Search);
            assert_eq!(s.in_grid(), grid);
        }
        let back = parts::grid_back(s.grid_target_layout().unwrap().panel);
        click_at(&mut s, &c, back.center(), DONE + 1400.0);
        assert!(!s.in_grid());
        assert_eq!(s.tab_label(), "Frequent");
    }

    #[test]
    fn search_tiles_keep_distinguishing_labels_for_similar_icons() {
        let mut c = coll(6);
        for it in &mut c.items {
            it.name = format!("Computer shortcut {}", it.id.0);
        }
        let mut s = opened(&c);
        s.replace_search("co", DONE, &c);
        s.tick(DONE + 500.0);
        let frame = s.frame(DONE + 500.0);
        assert_eq!(frame.tiles.len(), 6);
        assert!(frame.tiles.iter().all(|tile| tile.show_label));
    }

    #[test]
    fn recent_has_real_launches_and_clickable_pages() {
        let mut c = coll(31);
        c.items[30].usage.last_used = Some(500);
        let mut s = opened(&c);
        s.on_key(
            Key::Letter('R'),
            Mods {
                ctrl: true,
                ..Default::default()
            },
            DONE,
            &c,
        );
        assert_eq!(s.tab_label(), "Recent");
        assert_eq!(s.visible_ids()[0], ItemId(31));
        let arrows = parts::controls_parts(s.layout.controls).page_buttons();
        click_at(&mut s, &c, arrows[1].center(), DONE + 400.0);
        assert_eq!(s.page, 1);
        click_at(&mut s, &c, arrows[0].center(), DONE + 800.0);
        assert_eq!(s.page, 0);
        ranking::reset_usage(&mut c);
        assert!(!Scene::tabs_for(&c).iter().any(|t| t.0 == TabKind::Recent));
    }

    #[test]
    fn compact_fan_places_the_caption_between_icon_and_controls() {
        let mut e = env();
        e.work_area = RectF::new(0.0, 0.0, 1366.0 / 1.5, 464.0);
        e.node = PointF::new(e.work_area.center().x, 390.0);
        let mut s = Scene::new(e);
        s.open(&coll(10), 0.0, false);
        s.tick(DONE);
        let first = s.layout.slots[0];
        s.on_mouse_move(first.center, DONE);
        let cap = s.frame(DONE + 1000.0).caption.unwrap();
        assert!(cap.anchor.y > first.hover_bounds().bottom());
        assert!(cap.anchor.y + parts::CAPTION_H < s.layout.controls.y);
    }

    #[test]
    fn many_groups_can_be_reached_by_pointer_without_expanding_the_console() {
        let mut c = coll(12);
        for (i, item) in c.items.iter_mut().enumerate() {
            let id = GroupId::new(&format!("user-{i}"));
            item.group = Some(id.clone());
            c.groups.push(crate::model::item::Group {
                id,
                label: format!("Very long group name {i}"),
                builtin: false,
            });
        }
        let mut s = opened(&c);
        let row = parts::controls_parts(s.layout.controls).tabs_row;
        let arrows = parts::tab_layout(row, s.tabs.len(), 0).arrows.unwrap();
        click_at(&mut s, &c, arrows[1].center(), DONE + 500.0);
        assert_eq!(s.tab, parts::VISIBLE_TABS);
        let arrows = parts::tab_layout(
            parts::controls_parts(s.layout.controls).tabs_row,
            s.tabs.len(),
            s.tab,
        )
        .arrows
        .unwrap();
        click_at(&mut s, &c, arrows[0].center(), DONE + 1000.0);
        assert_eq!(s.tab, 0);
    }

    #[test]
    fn open_shows_frequent_top_ten_in_rank_order() {
        let c = coll(15);
        let s = opened(&c);
        assert_eq!(s.phase(), Phase::Open);
        let ids: Vec<u64> = s.visible_ids().iter().map(|i| i.0).collect();
        assert_eq!(ids, (1..=10).collect::<Vec<_>>());
        let first = s.tile_center(ItemId(1), DONE).unwrap();
        assert!((first.x - 960.0).abs() < 0.5, "rank 0 on the axis");
    }

    #[test]
    fn snapshot_taken_on_open_is_not_changed_by_usage_during_open() {
        let mut c = coll(12);
        let mut s = opened(&c);
        let before = s.visible_ids();
        let pos_before = s.tile_center(ItemId(10), DONE).unwrap();
        c.items[9].usage.count = 10_000;
        s.refresh_from(&c);
        assert_eq!(s.visible_ids(), before);
        assert_eq!(s.tile_center(ItemId(10), DONE).unwrap(), pos_before);
        s.close(DONE);
        s.tick(DONE + CLOSE_MS + 1.0);
        assert_eq!(s.phase(), Phase::Resting);
        s.open(&c, 2000.0, false);
        assert_eq!(
            s.visible_ids()[0],
            ItemId(10),
            "new ranking applies on next open"
        );
    }

    #[test]
    fn open_then_close_midway_reverses_from_current_positions() {
        let c = coll(5);
        let mut s = Scene::new(env());
        s.open(&c, 0.0, false);
        let mid = s.tile_center(ItemId(1), 150.0).unwrap();
        s.close(150.0);
        let after = s.tile_center(ItemId(1), 150.0).unwrap();
        assert!(mid.dist(after) < 1e-3);
        assert_eq!(s.phase(), Phase::Closing);
        // and reopening midway through closing is smooth as well
        let mid2 = s.tile_center(ItemId(1), 200.0).unwrap();
        s.open(&c, 200.0, false);
        assert!(mid2.dist(s.tile_center(ItemId(1), 200.0).unwrap()) < 1e-3);
        assert_eq!(s.phase(), Phase::Opening);
    }

    #[test]
    fn hover_scales_only_hovered_tile() {
        let c = coll(10);
        let mut s = opened(&c);
        let centers: Vec<PointF> = s
            .visible_ids()
            .iter()
            .map(|id| s.tile_center(*id, DONE).unwrap())
            .collect();
        let target = s.visible_ids()[3];
        let p = s.tile_center(target, DONE).unwrap();
        s.on_mouse_move(p, DONE);
        let later = DONE + 500.0;
        s.tick(later);
        for (i, id) in s.visible_ids().iter().enumerate() {
            assert_eq!(
                s.tile_center(*id, later).unwrap(),
                centers[i],
                "tiles never move on hover"
            );
            let h = s.tile_hover(*id, later);
            if *id == target {
                assert!(h > 0.99)
            } else {
                assert!(h < 0.01)
            }
        }
    }

    #[test]
    fn click_tile_launches_and_click_outside_closes() {
        let c = coll(10);
        let mut s = opened(&c);
        let p = s.tile_center(ItemId(4), DONE).unwrap();
        assert_eq!(s.on_mouse_down(p, DONE), SceneAction::None);
        assert_eq!(s.on_mouse_up(p, DONE, &c), SceneAction::Launch(ItemId(4)));
        let far = PointF::new(50.0, 50.0);
        assert_eq!(s.on_mouse_down(far, DONE), SceneAction::Close);
    }

    #[test]
    fn escape_clears_search_then_closes() {
        let c = coll(10);
        let mut s = opened(&c);
        s.on_char('a', DONE, &c);
        assert_eq!(s.search_text(), "a");
        assert_eq!(
            s.on_key(Key::Escape, Mods::default(), DONE, &c),
            SceneAction::None
        );
        assert_eq!(s.search_text(), "");
        assert_eq!(
            s.on_key(Key::Escape, Mods::default(), DONE, &c),
            SceneAction::Close
        );
    }

    #[test]
    fn typing_searches_all_items_and_enter_launches_best_match() {
        let mut c = coll(40);
        c.items[34].name = "Zebra Paint".into();
        let mut s = opened(&c);
        for ch in "zeb".chars() {
            s.on_char(ch, DONE, &c);
        }
        assert_eq!(s.visible_ids(), vec![ItemId(35)]);
        assert_eq!(
            s.on_key(Key::Enter, Mods::default(), DONE, &c),
            SceneAction::Launch(ItemId(35))
        );
    }

    #[test]
    fn arrow_navigation_pages_past_end() {
        let items = (1..=30)
            .map(|i| item(i, &format!("Game {i}"), 0, Some("games")))
            .collect();
        let c = Collection {
            items,
            ..Collection::default()
        };
        let mut s = opened(&c);
        // Switch to the Games tab (Frequent, Games: empty categories get no tab)
        s.on_key(Key::Tab, Mods::default(), DONE, &c);
        assert_eq!(s.tab_label(), "Games");
        let cap = s.capacity();
        assert!((10..30).contains(&cap));
        assert_eq!(s.visible_ids().len(), cap);
        // Focus tiles and walk right past the visual end
        s.on_key(Key::Up, Mods::default(), DONE, &c);
        for _ in 0..cap {
            s.on_key(Key::Right, Mods::default(), DONE, &c);
        }
        assert_eq!(s.page(), 1);
        assert!(s.selected_id().is_some());
        assert_eq!(s.visible_ids()[0], ItemId(cap as u64 + 1));
        s.on_key(Key::PageUp, Mods::default(), DONE, &c);
        assert_eq!(s.page(), 0);
    }

    #[test]
    fn wheel_pages_without_reordering() {
        let items = (1..=30)
            .map(|i| item(i, &format!("Game {i}"), 0, Some("games")))
            .collect();
        let c = Collection {
            items,
            ..Collection::default()
        };
        let mut s = opened(&c);
        s.on_key(
            Key::Digit(2),
            Mods {
                ctrl: true,
                ..Mods::default()
            },
            DONE,
            &c,
        );
        assert_eq!(s.tab_label(), "Games");
        let page0 = s.visible_ids();
        s.on_wheel(-1.0, DONE);
        assert_eq!(s.page(), 1);
        s.on_wheel(1.0, DONE);
        assert_eq!(s.visible_ids(), page0);
    }

    #[test]
    fn reduced_motion_tiles_are_in_place_immediately() {
        let c = coll(5);
        let mut s = Scene::new(SceneEnv {
            motion: Motion::Reduced,
            ..env()
        });
        s.open(&c, 0.0, false);
        let at0 = s.tile_center(ItemId(1), 0.0).unwrap();
        let fin = s.tile_center(ItemId(1), 1000.0).unwrap();
        assert_eq!(at0, fin);
    }

    #[test]
    fn grid_arrow_keys_move_2d_and_scroll_into_view() {
        let c = coll(68);
        let mut s = opened(&c);
        s.show_grid(DONE, &c);
        assert!(s.in_grid());
        assert_eq!(
            s.grid_selected(),
            None,
            "nothing highlighted until the keyboard is used"
        );
        let cols = s.grid_columns();
        assert_eq!(cols, 6);
        let m = Mods::default();
        s.on_key(Key::Down, m, DONE, &c);
        assert_eq!(
            s.grid_selected(),
            Some(ItemId(1)),
            "first arrow selects the first icon"
        );
        for _ in 0..10 {
            s.on_key(Key::Down, m, DONE, &c);
        }
        assert_eq!(s.grid_selected(), Some(ItemId(61)));
        let vp = s.grid_viewport();
        let cell = s.grid_cell_rect(ItemId(61)).unwrap();
        assert!(
            vp.contains_rect(&cell),
            "selected cell scrolled into view: {cell:?} in {vp:?}"
        );
        s.on_key(Key::Right, m, DONE, &c);
        assert_eq!(s.grid_selected(), Some(ItemId(62)));
        s.on_key(Key::Up, m, DONE, &c);
        assert_eq!(s.grid_selected(), Some(ItemId(56)));
        assert_eq!(
            s.on_key(Key::Enter, m, DONE, &c),
            SceneAction::Launch(ItemId(56))
        );
        // typing filters the grid across all items
        for ch in "app 4".chars() {
            s.on_char(ch, DONE, &c);
        }
        assert_eq!(s.grid_ids()[0], ItemId(4));
        assert_eq!(
            s.on_key(Key::Escape, m, DONE, &c),
            SceneAction::None,
            "clears search"
        );
        assert_eq!(s.grid_ids().len(), 68);
        assert_eq!(
            s.on_key(Key::Escape, m, DONE, &c),
            SceneAction::None,
            "back to the fan"
        );
        assert!(!s.in_grid() && s.is_open());
        assert_eq!(s.on_key(Key::Escape, m, DONE, &c), SceneAction::Close);
    }

    #[test]
    fn grid_click_launches_and_chip_filters() {
        let mut c = coll(20);
        c.items[2].group = Some(GroupId::new("games"));
        c.items[7].group = Some(GroupId::new("games"));
        let mut s = opened(&c);
        s.show_grid(DONE, &c);
        let later = DONE + 1000.0;
        s.tick(later);
        let r = s.grid_cell_rect(ItemId(5)).unwrap();
        assert_eq!(s.on_mouse_down(r.center(), later), SceneAction::None);
        assert_eq!(
            s.on_mouse_up(r.center(), later, &c),
            SceneAction::Launch(ItemId(5))
        );
        let games_chip = s.grid_chip_rects()[2]; // All, Unsorted, Games, Apps, Files
        s.on_mouse_down(games_chip.center(), later);
        s.on_mouse_up(games_chip.center(), later, &c);
        assert_eq!(s.grid_ids(), vec![ItemId(3), ItemId(8)]);
        s.on_wheel(-1.0, later);
    }

    #[test]
    fn drop_toast_reserves_space_for_the_message_and_all_three_icons() {
        let mut s = Scene::new(env());
        let message = "Added 3 shortcuts · Already in Orbit: Steam";
        s.show_toast(message.into(), vec![ItemId(1), ItemId(2), ItemId(3)], 0.0);
        let width = s.toast_rect().unwrap().w;
        assert!(width - 38.0 - 3.0 * 26.0 >= s.measure(message, false));
        s.env.work_area.w = 360.0;
        assert!(s.toast_rect().unwrap().w <= 344.0);
    }

    #[test]
    fn toast_fades_in_holds_without_frames_then_fades_out() {
        let mut s = Scene::new(env());
        s.show_toast("Added 2 shortcuts".into(), vec![ItemId(1)], 0.0);
        assert!(s.toast_alpha(0.0) < 0.01);
        assert!(s.tick(50.0), "fading in needs frames");
        assert!(s.toast_alpha(TOAST_IN_MS + 1.0) > 0.99);
        assert!(!s.tick(1000.0), "holding needs no frames");
        let wake = s.next_wakeup(1000.0).unwrap();
        assert!((wake - (TOAST_IN_MS + TOAST_HOLD_MS - 1000.0)).abs() < 1.0);
        let end = TOAST_IN_MS + TOAST_HOLD_MS + TOAST_OUT_MS + 1.0;
        assert!(s.tick(TOAST_IN_MS + TOAST_HOLD_MS + 10.0));
        assert!(s.toast_alpha(end) < 0.01);
        s.tick(end);
        assert!(s.next_wakeup(end).is_none());
        assert!(!s.bounds().contains(PointF::new(960.0, 958.0 - 200.0)));
    }

    #[test]
    fn toast_extends_window_bounds_while_visible() {
        let mut s = Scene::new(env());
        let before = s.bounds();
        s.show_toast("Already in Orbit: Blender".into(), vec![], 0.0);
        let r = s.toast_rect().unwrap();
        assert!(s.bounds().contains_rect(&r));
        assert!(s.bounds().w > before.w);
        assert!(
            !r.intersects(&RectF::centered(s.env().node, 52.0, 52.0)),
            "toast never covers the node"
        );
    }

    #[test]
    fn drag_highlight_on_enter_and_off_on_leave() {
        let mut s = Scene::new(env());
        s.drag_enter(0.0);
        s.tick(500.0);
        assert!(s.node_drop.value(500.0) > 0.99 && s.node_scale.value(500.0) > 1.1);
        s.drag_leave(500.0);
        s.tick(1000.0);
        assert!(
            s.node_drop.value(1000.0) < 0.01 && (s.node_scale.value(1000.0) - 1.0).abs() < 0.01
        );
    }

    #[test]
    fn fly_in_sprites_end_in_node_and_expire() {
        let mut s = Scene::new(env());
        s.fly_in(&[ItemId(1), ItemId(2)], 0.0);
        assert_eq!(s.frame(10.0).tiles.len(), 1, "second flyer is staggered");
        assert_eq!(s.frame(60.0).tiles.len(), 2);
        assert!(s.tick(100.0));
        let late = 2000.0;
        s.tick(late);
        assert!(s.frame(late).tiles.is_empty());
    }

    fn menu_select(s: &mut Scene, c: &Collection, label: &str) -> SceneAction {
        let idx = s
            .menu_labels()
            .iter()
            .position(|l| l == label)
            .unwrap_or_else(|| panic!("{label} not in {:?}", s.menu_labels()));
        let m = Mods::default();
        s.on_key(Key::Home, m, DONE, c);
        for _ in 0..idx {
            s.on_key(Key::Down, m, DONE, c);
        }
        s.on_key(Key::Enter, m, DONE, c)
    }

    #[test]
    fn context_menu_rename_flow() {
        let c = coll(10);
        let mut s = opened(&c);
        let p = s.tile_center(ItemId(3), DONE).unwrap();
        let a = s.on_context(p, DONE);
        assert_eq!(a, SceneAction::ContextMenu(ItemId(3), p));
        s.open_menu(ItemId(3), p, &c);
        assert!(s.menu_open());
        let labels = s.menu_labels();
        for want in [
            "Open",
            "Open file location",
            "Rename…",
            "Change icon…",
            "Category",
            "Pin to Frequent",
            "Remove from Orbit",
        ] {
            assert!(
                labels.iter().any(|l| l == want),
                "{want} missing from {labels:?}"
            );
        }
        assert_eq!(menu_select(&mut s, &c, "Rename…"), SceneAction::None);
        assert_eq!(s.popover_text().as_deref(), Some("App 3"));
        s.on_char('X', DONE, &c);
        assert_eq!(
            s.popover_text().as_deref(),
            Some("X"),
            "initial text is selected, typing replaces it"
        );
        assert_eq!(
            s.on_key(Key::Enter, Mods::default(), DONE, &c),
            SceneAction::Command(ItemId(3), Command::Rename("X".into()))
        );
        assert!(!s.menu_open() && s.popover_text().is_none());
        assert_eq!(
            s.search_text(),
            "",
            "typing in the popover never reaches search"
        );
    }

    #[test]
    fn category_submenu_sets_group_and_new_group() {
        let c = coll(10);
        let mut s = opened(&c);
        s.open_menu(ItemId(2), PointF::new(900.0, 600.0), &c);
        menu_select(&mut s, &c, "Category");
        let labels = s.menu_labels();
        assert!(
            labels.contains(&"Games".to_string())
                && labels.contains(&"None (All shortcuts only)".to_string())
        );
        assert_eq!(
            menu_select(&mut s, &c, "Games"),
            SceneAction::Command(ItemId(2), Command::SetGroup(Some(GroupId::new("games"))))
        );
        s.open_menu(ItemId(2), PointF::new(900.0, 600.0), &c);
        menu_select(&mut s, &c, "Category");
        menu_select(&mut s, &c, "New group…");
        for ch in "Work".chars() {
            s.on_char(ch, DONE, &c);
        }
        assert_eq!(
            s.on_key(Key::Enter, Mods::default(), DONE, &c),
            SceneAction::Command(ItemId(2), Command::NewGroup("Work".into()))
        );
    }

    #[test]
    fn escape_closes_menu_before_fan() {
        let c = coll(10);
        let mut s = opened(&c);
        s.open_menu(ItemId(1), PointF::new(900.0, 600.0), &c);
        assert_eq!(
            s.on_key(Key::Escape, Mods::default(), DONE, &c),
            SceneAction::None
        );
        assert!(!s.menu_open() && s.is_open());
        // clicking outside an open menu closes only the menu
        s.open_menu(ItemId(1), PointF::new(900.0, 600.0), &c);
        assert_eq!(
            s.on_mouse_down(PointF::new(20.0, 20.0), DONE),
            SceneAction::None
        );
        assert!(!s.menu_open() && s.is_open());
    }

    #[test]
    fn missing_tile_click_opens_repair_menu() {
        let mut c = coll(10);
        c.items[4].missing = true;
        let mut s = opened(&c);
        let p = s.tile_center(ItemId(5), DONE).unwrap();
        s.on_mouse_down(p, DONE);
        assert_eq!(
            s.on_mouse_up(p, DONE, &c),
            SceneAction::None,
            "a missing target is not launched"
        );
        assert!(s.menu_open());
        assert_eq!(
            s.menu_labels(),
            vec!["Locate…".to_string(), "Remove from Orbit".to_string()]
        );
        assert_eq!(
            menu_select(&mut s, &c, "Locate…"),
            SceneAction::Command(ItemId(5), Command::Locate)
        );
    }

    #[test]
    fn idle_timer_collapses_then_fades_node_to_zero() {
        let c = coll(5);
        let mut s = Scene::new(env());
        s.set_idle_ms(15_000.0);
        s.open(&c, 0.0, false);
        s.activity(0.0);
        s.tick(OPEN_MS + 1.0);
        assert!(!s.is_hidden());
        let wake = s.next_wakeup(1000.0).unwrap();
        assert!(
            (wake - 14_000.0).abs() < 1.0,
            "wakes exactly at the idle deadline: {wake}"
        );
        s.tick(15_000.0);
        assert_eq!(s.phase(), Phase::Closing, "fan collapses first");
        let later = 15_000.0 + CLOSE_MS + NODE_FADE_MS + 10.0;
        s.tick(15_000.0 + CLOSE_MS + 1.0);
        s.tick(later);
        assert!(s.is_hidden());
        assert!(s.node_alpha.value(later) < 0.001, "node fully transparent");
    }

    #[test]
    fn any_input_resets_idle() {
        let mut s = Scene::new(env());
        s.set_idle_ms(15_000.0);
        s.activity(0.0);
        s.activity(10_000.0);
        s.tick(20_000.0);
        assert!(!s.is_hidden());
        s.tick(25_001.0);
        s.tick(26_000.0);
        assert!(s.is_hidden());
        s.activity(30_000.0);
        assert!(!s.is_hidden());
        s.tick(30_500.0);
        assert!(s.node_alpha.value(30_500.0) > 0.99, "revealed again");
    }

    #[test]
    fn hidden_state_requests_no_frames() {
        let mut s = Scene::new(env());
        s.set_idle_ms(5_000.0);
        s.activity(0.0);
        s.tick(5_001.0);
        s.tick(5_001.0 + NODE_FADE_MS + 10.0);
        assert!(s.is_hidden());
        assert!(!s.tick(20_000.0), "nothing animates while hidden");
        assert_eq!(s.next_wakeup(20_000.0), None, "no timers while hidden");
        let f = s.frame(20_000.0);
        assert!(f.node_alpha < 0.001 && f.tiles.is_empty() && f.controls.is_none());
    }

    #[test]
    fn drag_enter_reveals_hidden_node() {
        let mut s = Scene::new(env());
        s.set_idle_ms(5_000.0);
        s.activity(0.0);
        s.tick(5_001.0);
        s.tick(6_000.0);
        assert!(s.is_hidden());
        s.drag_enter(6_000.0);
        assert!(!s.is_hidden());
        s.tick(6_500.0);
        assert!(s.node_alpha.value(6_500.0) > 0.99);
    }

    #[test]
    fn hidden_reveal_on_nearby_pointer_or_drag_in_progress() {
        let node = PointF::new(500.0, 500.0);
        let s = RevealInput {
            node,
            radius: 120.0,
            drag_threshold: 24.0,
            area_enabled: false,
        };
        // pointer nearby only counts when the reveal area is enabled
        assert_eq!(
            reveal_check(&s, PointF::new(560.0, 500.0), false, None),
            (false, None)
        );
        let on = RevealInput {
            area_enabled: true,
            ..s
        };
        assert_eq!(
            reveal_check(&on, PointF::new(560.0, 500.0), false, None),
            (true, None)
        );
        // left button held: first sample remembers the press point
        let p0 = PointF::new(100.0, 100.0);
        assert_eq!(reveal_check(&s, p0, true, None), (false, Some(p0)));
        // small jitter is not a drag
        assert_eq!(
            reveal_check(&s, PointF::new(110.0, 100.0), true, Some(p0)),
            (false, Some(p0))
        );
        // moved far while held: a drag is in progress, reveal the drop target
        assert!(reveal_check(&s, PointF::new(300.0, 100.0), true, Some(p0)).0);
        // released: forget the press
        assert_eq!(
            reveal_check(&s, PointF::new(300.0, 100.0), false, Some(p0)),
            (false, None)
        );
    }

    #[test]
    fn idle_frame_requests_stop() {
        let c = coll(5);
        let mut s = opened(&c);
        assert!(
            !s.tick(DONE + 1000.0),
            "an open, untouched fan renders nothing new"
        );
        s.close(DONE + 1000.0);
        assert!(s.tick(DONE + 1001.0));
        assert!(!s.tick(DONE + 1000.0 + CLOSE_MS + 5.0));
    }

    #[test]
    fn idle_node_dims_to_configured_opacity_and_full_screen_hides_it() {
        let c = coll(3);
        let mut s = Scene::new(env());
        s.set_idle_ms(1000.0);
        s.set_idle_alpha(0.5, 0.0);
        s.tick(1000.0);
        let later = 1000.0 + NODE_FADE_MS + 10.0;
        assert!(!s.tick(later), "no frames while idle");
        assert!(s.is_hidden());
        assert!((s.node_alpha.value(later) - 0.5).abs() < 0.001);
        s.set_idle_alpha(0.3, later);
        assert!((s.node_alpha.value(later + 1.0) - 0.3).abs() < 0.001);
        s.hide_now(later);
        s.set_idle_alpha(0.6, later);
        assert!(
            s.node_alpha.value(later + 1.0) < 0.001,
            "full-screen yield stays invisible"
        );
        s.activity(later);
        s.open(&c, later, false);
        assert!(!s.is_hidden());
    }

    #[test]
    fn right_click_on_resting_node_opens_launcher_menu() {
        let c = coll(3);
        let mut s = Scene::new(env());
        let node = env().node;
        assert_eq!(s.on_context(node, 0.0), SceneAction::NodeMenu(node));
        let st = NodeMenuState {
            fan_direction: FanDirection::Auto,
            autostart: true,
            hide_desktop_icons: false,
            reveal_area: false,
        };
        s.open_node_menu(node, st);
        let labels = s.menu_labels();
        assert!(labels.iter().any(|l| l == "Launch at sign-in"));
        // The node is at the bottom, so the menu opens upwards and Quit is the top entry,
        // farthest from the node.
        assert_eq!(labels[0], "Quit Orbit");
        // Works while the fan is closed: keyboard into the direction submenu and pick Up.
        let m = Mods::default();
        let dir = labels
            .iter()
            .position(|l| l.starts_with("Fan direction"))
            .unwrap();
        s.on_key(Key::Home, m, 0.0, &c);
        for _ in 0..dir {
            s.on_key(Key::Down, m, 0.0, &c);
        }
        assert_eq!(s.on_key(Key::Right, m, 0.0, &c), SceneAction::None);
        assert_eq!(s.menu_labels()[1], "Up");
        s.on_key(Key::Down, m, 0.0, &c);
        assert_eq!(
            s.on_key(Key::Enter, m, 0.0, &c),
            SceneAction::App(AppCommand::SetFanDirection(FanDirection::Up))
        );
        assert!(!s.menu_open());
        // Clicking a toggle row reports the command.
        s.open_node_menu(node, st);
        let row = s
            .menu_labels()
            .iter()
            .position(|l| l == "Launch at sign-in")
            .unwrap();
        let (_, rows) = menu_geometry(node, s.menu_labels().len(), true, env().work_area);
        let p = rows[row].center();
        assert_eq!(s.on_mouse_down(p, 0.0), SceneAction::None);
        assert_eq!(
            s.on_mouse_up(p, 0.0, &c),
            SceneAction::App(AppCommand::ToggleAutostart)
        );
    }

    #[test]
    fn locked_direction_rearranges_open_fan() {
        let c = coll(12);
        let mut s = opened(&c);
        s.set_fan_direction(FanDirection::Left, DONE);
        assert!((s.layout().direction_deg - 180.0).abs() < 0.01);
        assert!(s.is_open());
    }

    #[test]
    fn empty_categories_get_no_tab() {
        let mut c = coll(4);
        c.items[0].group = Some(GroupId::new(GroupId::GAMES));
        let s = opened(&c);
        let tabs: Vec<&str> = s.tabs.iter().map(|t| t.1.as_str()).collect();
        assert_eq!(tabs, ["Frequent", "Games", "Recent"]);
    }

    #[test]
    fn all_shortcuts_panel_opens_beside_the_node() {
        let c = coll(40);
        let mut s = opened(&c);
        s.show_grid(DONE, &c);
        let panel = s.grid_target_layout().unwrap().panel;
        let node = RectF::centered(env().node, 52.0, 52.0);
        assert!(!panel.intersects(&node), "panel {panel:?} covers the node");
        assert!(env().work_area.contains_rect(&panel));
    }

    fn grid_open(c: &Collection) -> (Scene, f64) {
        let mut s = opened(c);
        s.show_grid(DONE, c);
        let t = DONE + 1000.0;
        s.tick(t);
        (s, t)
    }

    #[test]
    fn grid_lists_every_group_even_empty_ones() {
        let c = coll(5);
        let (s, _) = grid_open(&c);
        let chips: Vec<String> = s
            .grid
            .as_ref()
            .unwrap()
            .chips
            .iter()
            .map(|c| c.1.clone())
            .collect();
        assert_eq!(chips, ["All", "Unsorted · 5", "Games", "Apps", "Files"]);
    }

    /// Hold an icon → edit mode; drag it onto a chip → it moves into that group, no launch.
    #[test]
    fn long_press_enters_edit_mode_and_drag_onto_chip_sets_group() {
        let c = coll(10);
        let (mut s, t) = grid_open(&c);
        let id = ItemId(4);
        let cell = s.grid_cell_rect(id).unwrap().center();
        s.on_mouse_down(cell, t);
        assert!(
            (s.next_wakeup(t).unwrap() - LONG_PRESS_MS).abs() < 1.0,
            "wakes up when the long press completes"
        );
        s.tick(t + LONG_PRESS_MS - 10.0);
        assert!(!s.grid_editing());
        s.tick(t + LONG_PRESS_MS + 1.0);
        assert!(s.grid_editing());
        assert!(s.tick(t + 2000.0), "jiggling needs frames");
        let games = s.grid_chip_rects()[2].center(); // All, Unsorted, Games, Apps, Files
        s.on_mouse_move(PointF::new(cell.x, cell.y - 30.0), t + 2000.0);
        s.on_mouse_move(games, t + 2010.0);
        assert_eq!(
            s.on_mouse_up(games, t + 2020.0, &c),
            SceneAction::Command(id, Command::SetGroup(Some(GroupId::new("games"))))
        );
        assert!(s.grid_editing(), "stays in edit mode for more moves");
        // A click on an icon while editing never launches.
        let other = s.grid_cell_rect(ItemId(2)).unwrap().center();
        s.on_mouse_down(other, t + 2100.0);
        assert_eq!(s.on_mouse_up(other, t + 2110.0, &c), SceneAction::None);
        // Escape leaves edit mode (and keeps the panel open).
        s.on_key(Key::Escape, Mods::default(), t + 2200.0, &c);
        assert!(!s.grid_editing() && s.in_grid());
        // Once the edit hint toast has faded, nothing animates any more.
        s.tick(t + 5000.0);
        assert!(!s.tick(t + 5001.0));
    }

    #[test]
    fn short_click_still_launches_and_moving_cancels_the_long_press() {
        let c = coll(10);
        let (mut s, t) = grid_open(&c);
        let cell = s.grid_cell_rect(ItemId(3)).unwrap().center();
        s.on_mouse_down(cell, t);
        assert_eq!(
            s.on_mouse_up(cell, t + 100.0, &c),
            SceneAction::Launch(ItemId(3))
        );
        s.on_mouse_down(cell, t + 200.0);
        s.on_mouse_move(PointF::new(cell.x + 20.0, cell.y), t + 250.0);
        s.tick(t + 200.0 + LONG_PRESS_MS + 50.0);
        assert!(!s.grid_editing());
    }

    #[test]
    fn plus_chip_creates_group_and_chip_menu_renames_or_deletes() {
        let c = coll(5);
        let (mut s, t) = grid_open(&c);
        let plus = s.grid_chip_layout().1.center();
        s.on_mouse_down(plus, t);
        s.on_mouse_up(plus, t, &c);
        assert_eq!(s.popover_text().as_deref(), Some(""));
        s.paste("Work", t, &c);
        assert_eq!(
            s.on_key(Key::Enter, Mods::default(), t, &c),
            SceneAction::Group(GroupCommand::Create("Work".into()))
        );
        let games = s.grid_chip_rects()[2].center();
        assert_eq!(s.on_context(games, t), SceneAction::None);
        assert_eq!(s.menu_labels(), ["Rename…", "Delete group"]);
        assert_eq!(
            menu_select(&mut s, &c, "Delete group"),
            SceneAction::Group(GroupCommand::Delete(GroupId::new("games")))
        );
        s.on_context(games, t);
        menu_select(&mut s, &c, "Rename…");
        assert_eq!(s.popover_text().as_deref(), Some("Games"));
        s.on_key(Key::End, Mods::default(), t, &c);
        s.paste(" & fun", t, &c);
        assert_eq!(
            s.on_key(Key::Enter, Mods::default(), t, &c),
            SceneAction::Group(GroupCommand::Rename(
                GroupId::new("games"),
                "Games & fun".into()
            ))
        );
        // The "All" chip has no menu.
        let all = s.grid_chip_rects()[0].center();
        s.on_context(all, t);
        assert!(!s.menu_open());
    }

    #[test]
    fn item_menu_offers_restore_to_desktop() {
        let c = coll(3);
        let mut s = opened(&c);
        s.open_menu(ItemId(1), env().node, &c);
        assert_eq!(
            menu_select(&mut s, &c, "Restore to desktop"),
            SceneAction::Command(ItemId(1), Command::RestoreToDesktop)
        );
    }

    /// Sorting flow: show Unsorted, drag one onto a group, it leaves the view and the count drops.
    #[test]
    fn unsorted_chip_lists_ungrouped_items_and_sorted_ones_disappear() {
        let mut c = coll(6);
        c.items[0].group = Some(GroupId::new("games"));
        let (mut s, t) = grid_open(&c);
        let unsorted = s.grid_chip_rects()[1].center();
        s.on_mouse_down(unsorted, t);
        s.on_mouse_up(unsorted, t, &c);
        assert_eq!(s.grid_ids().len(), 5);
        assert!(!s.grid_ids().contains(&ItemId(1)));
        // Long-press item 2 and drop it on Games.
        let cell = s.grid_cell_rect(ItemId(2)).unwrap().center();
        s.on_mouse_down(cell, t);
        s.tick(t + LONG_PRESS_MS + 1.0);
        let games = s.grid_chip_rects()[2].center();
        s.on_mouse_move(games, t + 600.0);
        let a = s.on_mouse_up(games, t + 610.0, &c);
        assert_eq!(
            a,
            SceneAction::Command(ItemId(2), Command::SetGroup(Some(GroupId::new("games"))))
        );
        // The app applies it and reports the change.
        c.items[1].group = Some(GroupId::new("games"));
        s.groups_changed(t + 620.0, &c);
        assert!(!s.grid_ids().contains(&ItemId(2)));
        assert_eq!(s.grid_ids().len(), 4);
        let label = s.grid.as_ref().unwrap().chips[1].1.clone();
        assert_eq!(label, "Unsorted · 4");
        assert!(s.grid_editing(), "still sorting");
    }

    #[test]
    fn dropping_on_all_does_nothing_and_drop_label_names_the_target() {
        let mut c = coll(4);
        c.items[0].group = Some(GroupId::new("games"));
        let (mut s, t) = grid_open(&c);
        let cell = s.grid_cell_rect(ItemId(1)).unwrap().center();
        s.on_mouse_down(cell, t);
        s.tick(t + LONG_PRESS_MS + 1.0);
        let all = s.grid_chip_rects()[0].center();
        s.on_mouse_move(all, t + 600.0);
        assert_eq!(s.frame(t + 600.0).grid.unwrap().drop_label, None);
        let apps = s.grid_chip_rects()[3].center(); // All, Unsorted, Games, Apps, Files
        s.on_mouse_move(apps, t + 610.0);
        assert_eq!(
            s.frame(t + 610.0).grid.unwrap().drop_label.as_deref(),
            Some("Move to Apps")
        );
        s.on_mouse_move(all, t + 620.0);
        assert_eq!(s.on_mouse_up(all, t + 630.0, &c), SceneAction::None);
    }

    /// More groups than fit on one chip row: the chips wrap (none is dropped), the header grows
    /// so the grid starts below them, and an icon can be dropped on the last group.
    #[test]
    fn chips_wrap_onto_more_rows_and_every_group_takes_drops() {
        let mut c = coll(6);
        for i in 0..8 {
            c.groups.push(crate::model::item::Group {
                id: GroupId::new(&format!("extra{i}")),
                label: format!("Extra group {i}"),
                builtin: false,
            });
        }
        let (mut s, t) = grid_open(&c);
        let n = s.grid.as_ref().unwrap().chips.len();
        let rects = s.grid_chip_rects();
        assert_eq!(rects.len(), n, "every chip is laid out");
        let last = *rects.last().unwrap();
        assert!(last.y > rects[0].y, "chips wrapped onto another row");
        let l = s.grid_target_layout().unwrap();
        assert!(
            l.panel.contains_rect(&last),
            "wrapped chips stay inside the panel"
        );
        assert!(
            last.bottom() < l.viewport.y,
            "grid starts below the last chip row"
        );
        // Drag an icon onto the last (wrapped) group.
        let cell = s.grid_cell_rect(ItemId(1)).unwrap().center();
        s.on_mouse_down(cell, t);
        s.tick(t + LONG_PRESS_MS + 1.0);
        s.on_mouse_move(last.center(), t + 600.0);
        assert_eq!(
            s.on_mouse_up(last.center(), t + 610.0, &c),
            SceneAction::Command(ItemId(1), Command::SetGroup(Some(GroupId::new("extra7"))))
        );
    }
    #[test]
    fn organize_button_toggles_edit_mode_with_a_hint() {
        let c = coll(4);
        let (mut s, t) = grid_open(&c);
        let b = s.grid_chip_layout().2.unwrap().center();
        s.on_mouse_down(b, t);
        s.on_mouse_up(b, t, &c);
        assert!(s.grid_editing());
        assert!(s.toast_rect().is_some(), "explains what to do");
        s.on_mouse_down(b, t + 100.0);
        s.on_mouse_up(b, t + 100.0, &c);
        assert!(!s.grid_editing());
    }

    #[test]
    fn hovered_icon_shows_full_name_and_details() {
        let c = coll(4);
        let (mut s, t) = grid_open(&c);
        let cell = s.grid_cell_rect(ItemId(2)).unwrap();
        s.on_mouse_move(cell.center(), t);
        let cap = s.frame(t).caption.expect("caption");
        assert_eq!(cap.name, "App 2");
        assert!(cap.detail.contains("Unsorted") && cap.detail.contains("opened 98×"));
        assert!(cap.anchor.y >= cell.bottom());
    }

    #[test]
    fn fan_caption_tilts_with_its_tile_and_fits_in_the_window() {
        let c = coll(11);
        let mut s = opened(&c);
        let bounds = s.bounds();
        let node = s.env().node;
        for id in s.visible_ids() {
            let centre = s.tile_center(id, DONE).unwrap();
            s.on_mouse_move(centre, DONE);
            let t = DONE + HOVER_MS + 1.0;
            s.tick(t);
            let slot = *s
                .tiles
                .iter()
                .find(|x| x.id == id)
                .map(|x| &x.slot)
                .unwrap();
            let cap = s.frame(t).caption.expect("caption");
            assert!((cap.rotation_deg - slot.rotation_deg).abs() < 0.01);
            // Beyond the tile, on the far side from the node.
            assert!(cap.anchor.dist(node) > centre.dist(node) + slot.size / 2.0);
            // The widest caption this tile can show lies inside the window.
            let (w, h) = (parts::CAPTION_MAX_W, parts::CAPTION_H);
            let mid = parts::caption_center(cap.anchor, cap.out, cap.rotation_deg, w, h);
            let hull = parts::rotated_bounds(mid, w, h, cap.rotation_deg);
            assert!(
                bounds.contains_rect(&hull),
                "{id:?}: {hull:?} in {bounds:?}"
            );
        }
    }

    #[test]
    fn tabs_follow_group_changes_while_open() {
        let mut c = Collection {
            items: vec![item(1, "A", 5, Some("games")), item(2, "B", 4, None)],
            ..Collection::default()
        };
        let mut s = opened(&c);
        s.on_key(Key::Tab, Mods::default(), DONE, &c);
        assert_eq!(s.tab_label(), "Games");
        // The group loses its only item: its tab goes and the fan falls back to Frequent.
        c.items[0].group = None;
        s.groups_changed(DONE, &c);
        assert_eq!(s.tabs.len(), 2);
        assert_eq!(s.tabs[1].0, TabKind::Recent);
        assert_eq!(s.tab_label(), "Frequent");
        assert_eq!(s.visible_ids().len(), 2);
        // A group that gets its first item appears without reopening.
        c.items[1].group = Some(GroupId::new("apps"));
        s.groups_changed(DONE, &c);
        assert_eq!(s.tabs.len(), 3);
        assert_eq!(s.tabs[2].0, TabKind::Recent);
        assert_eq!(s.tab_label(), "Frequent");
    }

    #[test]
    fn undo_after_switching_tab_stays_out_of_the_other_list() {
        let mut c = Collection {
            items: vec![
                item(1, "A", 9, None),
                item(2, "B", 8, None),
                item(3, "G1", 7, Some("games")),
                item(4, "G2", 6, Some("games")),
            ],
            ..Collection::default()
        };
        let mut s = opened(&c);
        let removed = c.items.remove(0);
        s.remove_item(ItemId(1), DONE);
        s.on_key(Key::Tab, Mods::default(), DONE, &c);
        assert_eq!(s.tab_label(), "Games");
        c.items.insert(0, removed);
        s.restore_item(ItemId(1), DONE + 10.0, &c);
        assert_eq!(s.list, vec![ItemId(3), ItemId(4)], "Games is unchanged");
    }

    #[test]
    fn removing_the_only_item_of_the_last_page_steps_back() {
        let games = |n: u64| Collection {
            items: (1..=n)
                .map(|i| item(i, &format!("Game {i}"), 0, Some("games")))
                .collect(),
            ..Collection::default()
        };
        let c = games(30);
        let mut s = opened(&c);
        s.on_key(Key::Tab, Mods::default(), DONE, &c);
        let last_page = s.pages() - 1;
        assert!(last_page >= 1);
        for _ in 0..last_page {
            s.on_key(Key::PageDown, Mods::default(), DONE, &c);
        }
        assert_eq!(s.page(), last_page);
        // Empty the last page one item at a time.
        let on_page = s.visible_ids();
        for (i, id) in on_page.iter().enumerate() {
            assert_eq!(s.page(), last_page, "still there after {i} removals");
            s.remove_item(*id, DONE);
        }
        assert_eq!(s.page(), last_page - 1, "stepped back to a page with items");
        assert_eq!(s.visible_ids().len(), s.capacity());
    }

    #[test]
    fn right_arrow_selects_the_tile_to_the_right() {
        let c = coll(7);
        let mut s = opened(&c);
        let m = Mods::default();
        let x = |s: &Scene| s.tile_center(s.selected_id().unwrap(), DONE).unwrap().x;
        s.on_key(Key::Up, m, DONE, &c);
        let start = x(&s);
        s.on_key(Key::Right, m, DONE, &c);
        assert!(x(&s) > start, "Right moved from {start} to {}", x(&s));
        s.on_key(Key::Left, m, DONE, &c);
        s.on_key(Key::Left, m, DONE, &c);
        assert!(x(&s) < start, "Left moved from {start} to {}", x(&s));
    }

    #[test]
    fn reopening_while_all_shortcuts_closes_brings_the_panel_back() {
        let c = coll(6);
        let (mut s, t) = grid_open(&c);
        s.close(t);
        s.open(&c, t + 20.0, false);
        s.tick(t + 2000.0);
        let f = s.frame(t + 2000.0);
        assert!(
            f.grid.is_some_and(|g| g.alpha > 0.99),
            "panel visible again"
        );
        assert!(f.controls.is_none(), "fan controls stay hidden behind it");
    }

    #[test]
    fn undo_toast_action_is_clickable_even_with_the_fan_closed() {
        let c = coll(3);
        let mut s = Scene::new(env());
        s.show_toast_action("Removed App 1".into(), "Undo", 0.0);
        s.tick(500.0);
        let r = s.toast_action_rect().unwrap();
        assert!(s.toast_action_hit(r.center(), 500.0));
        assert_eq!(s.on_mouse_down(r.center(), 500.0), SceneAction::None);
        assert_eq!(
            s.on_mouse_up(r.center(), 510.0, &c),
            SceneAction::ToastAction
        );
        assert!(s.toast_rect().is_none(), "dismissed after use");
        // Action toasts stay longer than plain ones.
        s.show_toast_action("Removed".into(), "Undo", 0.0);
        assert!(s.toast_alpha(TOAST_IN_MS + TOAST_HOLD_MS + 500.0) > 0.99);
    }

    #[test]
    fn removed_icon_returns_to_its_place_on_undo() {
        let c = coll(5);
        let mut s = opened(&c);
        let before = s.visible_ids();
        s.remove_item(ItemId(3), DONE);
        assert!(!s.list.contains(&ItemId(3)));
        s.restore_item(ItemId(3), DONE + 10.0, &c);
        s.tick(DONE + 2000.0);
        assert_eq!(s.visible_ids(), before);
    }
}
