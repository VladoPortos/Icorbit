//! Settings window content: rows, geometry, hit-testing and keyboard handling. Pure; the app
//! renders it with `draw::draw_settings` and applies the returned actions.

use crate::layout::{PointF, RectF};
use crate::model::item::{GroupId, ItemId};
use crate::model::settings::{Hotkey, IDLE_OPACITY_MAX, MotionPref, Settings};
use crate::model::store::Collection;
use crate::ui::textfield::TextField;

/// Settings pages, shown in a fixed navigation rail.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    General,
    Desktop,
    Groups,
    Usage,
    Data,
}

impl Tab {
    pub const ALL: [Tab; 5] = [
        Tab::General,
        Tab::Desktop,
        Tab::Groups,
        Tab::Usage,
        Tab::Data,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Tab::General => "General",
            Tab::Desktop => "Desktop",
            Tab::Groups => "Groups",
            Tab::Usage => "Usage",
            Tab::Data => "Data",
        }
    }
}

/// One entry of the usage leaderboard.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Leader {
    pub id: ItemId,
    pub name: String,
    pub count: u64,
    pub last_used: Option<i64>,
}

/// Launch statistics shown on the Usage tab.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UsageStats {
    pub total: u64,
    /// Shortcuts launched at least once, out of `items`.
    pub used: usize,
    pub items: usize,
    /// Most launched first (count, then most recent, then name); at most `LEADERS`.
    pub leaders: Vec<Leader>,
    /// Launches per group (and "Unsorted"), largest first; groups without launches omitted.
    pub groups: Vec<(String, u64)>,
}

pub const LEADERS: usize = 10;

impl UsageStats {
    pub fn of(c: &Collection) -> UsageStats {
        let mut ranked: Vec<_> = c.items.iter().filter(|i| i.usage.count > 0).collect();
        ranked.sort_by(|a, b| {
            b.usage
                .count
                .cmp(&a.usage.count)
                .then(b.usage.last_used.cmp(&a.usage.last_used))
                .then(a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        });
        let mut groups: Vec<(String, u64)> = c
            .groups
            .iter()
            .map(|g| {
                let n = c
                    .items
                    .iter()
                    .filter(|i| i.group.as_ref() == Some(&g.id))
                    .map(|i| i.usage.count)
                    .sum();
                (g.label.clone(), n)
            })
            .collect();
        let unsorted: u64 = c
            .items
            .iter()
            .filter(|i| i.group.is_none())
            .map(|i| i.usage.count)
            .sum();
        groups.push(("Unsorted".into(), unsorted));
        groups.retain(|g| g.1 > 0);
        groups.sort_by(|a, b| b.1.cmp(&a.1));
        UsageStats {
            total: c.items.iter().map(|i| i.usage.count).sum(),
            used: ranked.len(),
            items: c.items.len(),
            leaders: ranked
                .iter()
                .take(LEADERS)
                .map(|i| Leader {
                    id: i.id,
                    name: i.name.clone(),
                    count: i.usage.count,
                    last_used: i.usage.last_used,
                })
                .collect(),
            groups,
        }
    }
}

/// "just now", "5 min ago", "3 h ago", "2 days ago" for a Unix time relative to `now`.
pub fn ago(now: i64, then: i64) -> String {
    let s = (now - then).max(0);
    match s {
        0..60 => "just now".into(),
        60..3600 => format!("{} min ago", s / 60),
        3600..86_400 => format!("{} h ago", s / 3600),
        86_400..172_800 => "yesterday".into(),
        _ => format!("{} days ago", s / 86_400),
    }
}

pub const IDLE_MIN: u32 = 5;
pub const IDLE_MAX: u32 = 120;
const IDLE_STEP: u32 = 5;
const OPACITY_STEP: u8 = 10;
pub const FREQ_MIN: u8 = 3;
pub const FREQ_MAX: u8 = 20;

pub const WIDTH: f32 = 748.0;
pub const SIDEBAR: f32 = 174.0;
pub const PAD: f32 = 26.0;
pub const TITLE_H: f32 = 86.0;
pub const MAX_HEIGHT: f32 = 650.0;

fn row_height(kind: &Kind) -> f32 {
    match kind {
        Kind::Header => 39.0,
        Kind::UsageSummary => 64.0,
        Kind::Leader(_) => 38.0,
        Kind::GroupShare => 54.0,
        Kind::Note => 42.0,
        _ => 64.0,
    }
}

/// Rows that can take focus and be clicked (others are labels and charts).
fn focusable(kind: &Kind) -> bool {
    !matches!(
        kind,
        Kind::Header | Kind::UsageSummary | Kind::Leader(_) | Kind::GroupShare | Kind::Note
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Field {
    IdleSecs,
    IdleOpacity,
    FanDirection,
    FrequentLimit,
    Freeze,
    ActivationArea,
    YieldFullscreen,
    HideDesktopIcons,
    Motion,
    Autostart,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kind {
    Header,
    Toggle(Field),
    Stepper(Field),
    Choice(Field),
    Hotkey,
    ResetUsage,
    RestoreDesktop,
    CheckShortcuts,
    RestoreCopy(ItemId),
    LocateTarget(ItemId),
    Backup,
    OpenDataFolder,
    Group(GroupId),
    /// "New group" button (and inline name field while typing).
    AddGroup,
    /// Usage tab: total launches / shortcuts used / top group cards.
    UsageSummary,
    /// Usage tab: leaderboard entry (index into `UsageStats::leaders`).
    Leader(usize),
    /// Usage tab: launches per group as one stacked bar with a legend.
    GroupShare,
    /// Explanatory text only (`label`).
    Note,
}

/// Sub-control of a row: `Main` is the single control; `Minus`/`Plus` are the left/right
/// buttons of steppers and two-button rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    Main,
    Minus,
    Plus,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SettingsAction {
    None,
    Changed,
    HotkeyChanged,
    ResetUsage,
    RestoreAllToDesktop,
    CheckShortcuts,
    RestoreCopy(ItemId),
    LocateTarget(ItemId),
    Export,
    Import,
    DeleteGroup(GroupId),
    RenameGroup(GroupId, String),
    CreateGroup(String),
    OpenDataFolder,
    Close,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditKey {
    Backspace,
    Delete,
    Left,
    Right,
    Home,
    End,
    Enter,
    Escape,
}

#[derive(Debug, Clone)]
pub struct Row {
    pub label: String,
    pub hint: Option<String>,
    pub kind: Kind,
}

pub struct SettingsView {
    /// Rows of every tab, indexed like `Tab::ALL`.
    pages: Vec<Vec<Row>>,
    tab: usize,
    focus: usize,
    capturing: bool,
    confirm_reset: bool,
    /// Group being renamed, or a new group (empty id) being named.
    editing: Option<(GroupId, TextField)>,
    pub hover: Option<(usize, Part)>,
    pub hover_tab: Option<usize>,
    /// The focus ring shows only once the keyboard is used (not after mouse clicks).
    pub keyboard: bool,
    pub scroll: f32,
    pub hotkey_error: Option<String>,
    pub usage: UsageStats,
    pub width: f32,
}

fn row(label: &str, hint: Option<&str>, kind: Kind) -> Row {
    Row {
        label: label.into(),
        hint: hint.map(Into::into),
        kind,
    }
}

fn pages(c: &Collection, usage: &UsageStats) -> Vec<Vec<Row>> {
    let general = vec![
        row("Activation", None, Kind::Header),
        row(
            "Global shortcut",
            Some("Open Orbit even when the button is hidden"),
            Kind::Hotkey,
        ),
        row(
            "Hide after inactivity",
            Some("Collapse the fan and dim the node"),
            Kind::Stepper(Field::IdleSecs),
        ),
        row(
            "Idle node opacity",
            Some("Set to 0% to hide the button completely"),
            Kind::Stepper(Field::IdleOpacity),
        ),
        row("Fan layout", None, Kind::Header),
        row(
            "Fan direction",
            Some("Automatic opens upward when space allows"),
            Kind::Choice(Field::FanDirection),
        ),
        row(
            "Frequent shows",
            Some("Number of most-used shortcuts"),
            Kind::Stepper(Field::FrequentLimit),
        ),
        row(
            "Freeze arrangement",
            Some("Keep the Frequent order exactly as it is now"),
            Kind::Toggle(Field::Freeze),
        ),
        row(
            "Motion",
            Some("Use system, reduced or full animation"),
            Kind::Choice(Field::Motion),
        ),
    ];
    let desktop = vec![
        row("Visibility", None, Kind::Header),
        row(
            "Reveal near the node",
            Some("Show the hidden node when the pointer comes close"),
            Kind::Toggle(Field::ActivationArea),
        ),
        row(
            "Step aside for full-screen apps",
            None,
            Kind::Toggle(Field::YieldFullscreen),
        ),
        row(
            "Hide desktop icons",
            Some("Restored when turned off or Orbit quits"),
            Kind::Toggle(Field::HideDesktopIcons),
        ),
        row("Launch at sign-in", None, Kind::Toggle(Field::Autostart)),
        row("Desktop shortcuts", None, Kind::Header),
        row(
            "Restore to desktop",
            Some("Recreate icons you removed from the desktop"),
            Kind::RestoreDesktop,
        ),
    ];
    let mut groups = vec![row("Shortcut groups", None, Kind::Header)];
    groups.extend(c.groups.iter().map(|g| {
        let count = c
            .items
            .iter()
            .filter(|item| item.group.as_ref() == Some(&g.id))
            .count();
        let hint = if count == 1 {
            "1 shortcut".to_owned()
        } else {
            format!("{count} shortcuts")
        };
        row(&g.label, Some(&hint), Kind::Group(g.id.clone()))
    }));
    groups.push(row(
        "New group",
        Some("You can also use + in All shortcuts"),
        Kind::AddGroup,
    ));
    let mut usage_rows = vec![row("Summary", None, Kind::UsageSummary)];
    if usage.leaders.is_empty() {
        usage_rows.push(row(
            "Open a shortcut through Orbit to see it here.",
            None,
            Kind::Note,
        ));
    } else {
        for _ in usage.groups.chunks(3) {
            usage_rows.push(row("Launches per group", None, Kind::GroupShare));
        }
        usage_rows.push(row("Most launched", None, Kind::Header));
        usage_rows.extend(
            usage
                .leaders
                .iter()
                .enumerate()
                .map(|(i, l)| row(&l.name, None, Kind::Leader(i))),
        );
    }
    let data = vec![
        row("Collection", None, Kind::Header),
        row(
            "Backup",
            Some("Shortcuts, groups and preferences"),
            Kind::Backup,
        ),
        row(
            "Usage history",
            Some("Counts behind Frequent and Usage"),
            Kind::ResetUsage,
        ),
        row(
            "Data folder",
            Some("Settings, shortcut copies and icon cache"),
            Kind::OpenDataFolder,
        ),
        row(
            "Shortcut health",
            Some("Check local copies and destinations"),
            Kind::CheckShortcuts,
        ),
    ];
    vec![general, desktop, groups, usage_rows, data]
}

impl SettingsView {
    pub fn new(c: &Collection) -> SettingsView {
        let usage = UsageStats::of(c);
        let mut v = SettingsView {
            pages: pages(c, &usage),
            tab: 0,
            focus: 0,
            capturing: false,
            confirm_reset: false,
            editing: None,
            hover: None,
            hover_tab: None,
            keyboard: false,
            scroll: 0.0,
            hotkey_error: None,
            usage,
            width: WIDTH,
        };
        v.focus = v.first_focusable();
        v
    }

    /// Rebuilds the rows after the collection changed, staying on the same tab and position.
    pub fn refresh(&mut self, c: &Collection) {
        self.usage = UsageStats::of(c);
        self.pages = pages(c, &self.usage);
        self.editing = None;
        self.confirm_reset = false;
        self.hover = None;
        if self.focus >= self.rows().len() || !focusable(&self.rows()[self.focus].kind) {
            self.focus = self.first_focusable();
        }
    }

    /// Replace the previous scan's rows while keeping keyboard focus on a valid control.
    pub fn show_shortcut_check(&mut self, status: &str, findings: Vec<Row>) {
        let page = &mut self.pages[Tab::Data as usize];
        let check = page
            .iter()
            .position(|r| r.kind == Kind::CheckShortcuts)
            .unwrap();
        page.truncate(check + 1);
        page[check].hint = Some(status.into());
        page.extend(findings);
        if self.tab() == Tab::Data
            && (self.focus >= self.rows().len() || !focusable(&self.rows()[self.focus].kind))
        {
            self.focus = check;
        }
        self.hover = None;
    }

    fn first_focusable(&self) -> usize {
        self.rows()
            .iter()
            .position(|r| focusable(&r.kind))
            .unwrap_or(0)
    }

    pub fn rows(&self) -> &[Row] {
        &self.pages[self.tab]
    }

    pub fn tab(&self) -> Tab {
        Tab::ALL[self.tab]
    }

    pub fn set_tab(&mut self, i: usize) {
        if i >= Tab::ALL.len() || i == self.tab {
            return;
        }
        self.tab = i;
        self.scroll = 0.0;
        self.hover = None;
        self.capturing = false;
        self.confirm_reset = false;
        self.editing = None;
        self.focus = self.first_focusable();
    }

    pub fn next_tab(&mut self, dir: i32) {
        let n = Tab::ALL.len() as i32;
        self.set_tab((self.tab as i32 + dir).rem_euclid(n) as usize);
    }

    /// Tab of the row with `label` (for tests and deep links).
    pub fn tab_of(&self, label: &str) -> Option<usize> {
        self.pages
            .iter()
            .position(|p| p.iter().any(|r| r.label == label))
    }

    /// Collapse the rail to icons on narrow high-DPI desktops.
    pub fn sidebar(&self) -> f32 {
        if self.width < 710.0 { 64.0 } else { SIDEBAR }
    }

    pub fn tab_rects(&self) -> Vec<RectF> {
        (0..Tab::ALL.len())
            .map(|i| RectF::new(12.0, 88.0 + i as f32 * 46.0, self.sidebar() - 24.0, 40.0))
            .collect()
    }

    /// Tallest page, for sizing the window.
    pub fn max_content_height(&self) -> f32 {
        (0..self.pages.len())
            .map(|i| Self::height_of(&self.pages[i]))
            .fold(0.0, f32::max)
    }

    fn height_of(rows: &[Row]) -> f32 {
        TITLE_H + rows.iter().map(|r| row_height(&r.kind)).sum::<f32>() + PAD
    }
    pub fn capturing(&self) -> bool {
        self.capturing
    }
    pub fn editing_group(&self) -> bool {
        self.editing.is_some()
    }
    pub fn editing_text(&self) -> Option<(String, usize)> {
        self.editing.as_ref().map(|(_, f)| (f.text(), f.caret()))
    }
    pub fn editing_selection(&self) -> Option<(usize, usize)> {
        self.editing
            .as_ref()
            .and_then(|(_, field)| field.selection())
    }
    pub fn editing_id(&self) -> Option<&GroupId> {
        self.editing.as_ref().map(|(g, _)| g)
    }
    pub fn focused(&self) -> usize {
        self.focus
    }
    pub fn focused_label(&self) -> &str {
        &self.rows()[self.focus].label
    }

    pub fn content_height(&self) -> f32 {
        Self::height_of(self.rows())
    }

    /// Row rects (window DIPs, already scrolled).
    pub fn row_rects(&self) -> Vec<RectF> {
        let mut y = TITLE_H - self.scroll;
        self.rows()
            .iter()
            .map(|r| {
                let h = row_height(&r.kind);
                let rect = RectF::new(
                    self.sidebar() + PAD,
                    y,
                    self.width - self.sidebar() - 2.0 * PAD,
                    h,
                );
                y += h;
                rect
            })
            .collect()
    }

    /// Rect of a row's control part.
    pub fn part_rect(&self, idx: usize, part: Part) -> Option<RectF> {
        let r = *self.row_rects().get(idx)?;
        let cy = r.center().y;
        // Controls sit inside the row so they never touch its hover/focus outline.
        let right = r.right() - 12.0;
        let at = |w: f32, h: f32, from_right: f32| {
            RectF::new(right - from_right - w, cy - h / 2.0, w, h)
        };
        match (&self.rows()[idx].kind, part) {
            (Kind::Toggle(_), Part::Main) => Some(at(46.0, 26.0, 0.0)),
            (Kind::Stepper(_), Part::Minus) => Some(at(34.0, 32.0, 98.0)),
            (Kind::Stepper(_), Part::Plus) => Some(at(34.0, 32.0, 0.0)),
            (Kind::Stepper(_), Part::Main) => Some(at(132.0, 32.0, 0.0)),
            // ‹ value › selector: the arrows step backwards and forwards.
            (Kind::Choice(_), Part::Main) => Some(at(170.0, 32.0, 0.0)),
            (Kind::Choice(_), Part::Minus) => Some(at(32.0, 32.0, 138.0)),
            (Kind::Choice(_), Part::Plus) => Some(at(32.0, 32.0, 0.0)),
            (Kind::Hotkey, Part::Main) => Some(at(190.0, 34.0, 0.0)),
            (Kind::ResetUsage, Part::Main) => Some(at(180.0, 34.0, 0.0)),
            (Kind::RestoreDesktop, Part::Main) => Some(at(180.0, 34.0, 0.0)),
            (Kind::Backup, Part::Minus) => Some(at(108.0, 34.0, 118.0)),
            (Kind::Backup, Part::Plus) => Some(at(108.0, 34.0, 0.0)),
            (Kind::Group(_), Part::Minus) => Some(at(84.0, 30.0, 94.0)),
            (Kind::Group(_), Part::Plus) => Some(at(84.0, 30.0, 0.0)),
            (Kind::Group(_), Part::Main) => {
                Some(RectF::new(r.x + 10.0, cy - 17.0, r.w - 218.0, 34.0))
            }
            (
                Kind::OpenDataFolder
                | Kind::CheckShortcuts
                | Kind::RestoreCopy(_)
                | Kind::LocateTarget(_),
                Part::Main,
            ) => Some(at(180.0, 34.0, 0.0)),
            // While naming a new group the row is a text field; otherwise a button.
            (Kind::AddGroup, Part::Main) if self.adding_group() => {
                Some(RectF::new(r.x + 10.0, cy - 17.0, r.w - 22.0, 34.0))
            }
            (Kind::AddGroup, Part::Main) => Some(at(140.0, 34.0, 0.0)),
            _ => None,
        }
    }

    /// Width available to a row's label and hint: everything left of its controls.
    pub fn label_width(&self, idx: usize) -> f32 {
        let Some(r) = self.row_rects().get(idx).copied() else {
            return 0.0;
        };
        let controls_x = [Part::Minus, Part::Main, Part::Plus]
            .iter()
            .filter_map(|&p| self.part_rect(idx, p))
            .filter(|c| c.x > r.x + 40.0)
            .map(|c| c.x)
            .fold(r.right(), f32::min);
        (controls_x - r.x - 14.0 - 16.0).max(80.0)
    }

    /// True while a new group's name is being typed.
    pub fn adding_group(&self) -> bool {
        self.editing.as_ref().is_some_and(|(g, _)| g.0.is_empty())
    }

    pub fn control_rect(&self, label: &str, part: Part) -> Option<RectF> {
        let idx = self.rows().iter().position(|r| r.label == label)?;
        self.part_rect(idx, part)
    }

    pub fn hit(&self, p: PointF) -> Option<(usize, Part)> {
        if p.y < TITLE_H || p.x < self.sidebar() {
            return None;
        }
        let rects = self.row_rects();
        let idx = rects.iter().position(|r| r.contains(p))?;
        for part in [Part::Minus, Part::Plus] {
            if self.part_rect(idx, part).is_some_and(|r| r.contains(p)) {
                return Some((idx, part));
            }
        }
        match self.rows()[idx].kind {
            ref k if !focusable(k) => None,
            // Toggles and choices react to the whole row.
            Kind::Toggle(_) | Kind::Choice(_) => Some((idx, Part::Main)),
            _ => self
                .part_rect(idx, Part::Main)
                .filter(|r| r.contains(p))
                .map(|_| (idx, Part::Main)),
        }
    }

    pub fn button_label(&self, label: &str) -> Option<String> {
        let r = self.rows().iter().find(|r| r.label == label)?;
        Some(match r.kind {
            Kind::ResetUsage if self.confirm_reset => "Click again to reset".into(),
            Kind::ResetUsage => "Reset".into(),
            Kind::RestoreDesktop => "Restore all".into(),
            Kind::OpenDataFolder => "Open folder".into(),
            Kind::AddGroup => "New group".into(),
            _ => return None,
        })
    }

    fn step(&mut self, field: Field, dir: i32, s: &mut Settings) -> SettingsAction {
        match field {
            Field::IdleSecs => {
                let v = s.idle_secs as i64 + i64::from(dir) * i64::from(IDLE_STEP);
                s.idle_secs = v.clamp(i64::from(IDLE_MIN), i64::from(IDLE_MAX)) as u32;
            }
            Field::IdleOpacity => {
                let v = i32::from(s.idle_opacity) + dir * i32::from(OPACITY_STEP);
                s.idle_opacity = v.clamp(0, i32::from(IDLE_OPACITY_MAX)) as u8;
            }
            Field::FrequentLimit => {
                let v = i32::from(s.frequent_limit) + dir;
                s.frequent_limit = v.clamp(i32::from(FREQ_MIN), i32::from(FREQ_MAX)) as u8;
            }
            _ => return SettingsAction::None,
        }
        SettingsAction::Changed
    }

    /// Steps a multiple-choice setting forwards (`dir` > 0) or backwards.
    fn cycle(field: Field, dir: i32, s: &mut Settings) -> SettingsAction {
        fn step<T: Copy + PartialEq>(all: &[T], cur: T, dir: i32) -> T {
            let i = all.iter().position(|x| *x == cur).unwrap_or(0) as i32;
            all[(i + dir.signum()).rem_euclid(all.len() as i32) as usize]
        }
        match field {
            Field::FanDirection => {
                s.fan_direction = step(
                    &crate::model::settings::FanDirection::ALL,
                    s.fan_direction,
                    dir,
                );
            }
            Field::Motion => {
                const ALL: [MotionPref; 3] =
                    [MotionPref::System, MotionPref::Reduced, MotionPref::Full];
                s.reduced_motion = step(&ALL, s.reduced_motion, dir);
            }
            _ => return SettingsAction::None,
        }
        SettingsAction::Changed
    }

    fn toggle(field: Field, s: &mut Settings) -> SettingsAction {
        let b = match field {
            Field::Freeze => &mut s.freeze,
            Field::ActivationArea => &mut s.activation_area,
            Field::YieldFullscreen => &mut s.yield_fullscreen,
            Field::HideDesktopIcons => &mut s.hide_desktop_icons,
            Field::Autostart => &mut s.autostart,
            _ => return SettingsAction::None,
        };
        *b = !*b;
        SettingsAction::Changed
    }

    fn act(&mut self, idx: usize, part: Part, s: &mut Settings) -> SettingsAction {
        self.focus = idx;
        let kind = self.rows()[idx].kind.clone();
        if kind != Kind::ResetUsage {
            self.confirm_reset = false;
        }
        match (kind, part) {
            (Kind::Toggle(f), _) => Self::toggle(f, s),
            (Kind::Choice(f), Part::Minus) => Self::cycle(f, -1, s),
            (Kind::Choice(f), _) => Self::cycle(f, 1, s),
            (Kind::Stepper(f), Part::Minus) => self.step(f, -1, s),
            (Kind::Stepper(f), Part::Plus) => self.step(f, 1, s),
            (Kind::Hotkey, _) => {
                self.capturing = true;
                SettingsAction::None
            }
            (Kind::ResetUsage, _) => {
                if self.confirm_reset {
                    self.confirm_reset = false;
                    SettingsAction::ResetUsage
                } else {
                    self.confirm_reset = true;
                    SettingsAction::None
                }
            }
            (Kind::RestoreDesktop, _) => SettingsAction::RestoreAllToDesktop,
            (Kind::Backup, Part::Minus) => SettingsAction::Export,
            (Kind::Backup, Part::Plus) => SettingsAction::Import,
            (Kind::Group(g), Part::Plus) => SettingsAction::DeleteGroup(g),
            (Kind::Group(g), Part::Minus) => {
                let mut f = TextField::default();
                f.set(&self.rows()[idx].label);
                f.select_all();
                self.editing = Some((g, f));
                SettingsAction::None
            }
            (Kind::CheckShortcuts, _) => SettingsAction::CheckShortcuts,
            (Kind::RestoreCopy(id), _) => SettingsAction::RestoreCopy(id),
            (Kind::LocateTarget(id), _) => SettingsAction::LocateTarget(id),
            (Kind::OpenDataFolder, _) => SettingsAction::OpenDataFolder,
            (Kind::AddGroup, _) if !self.adding_group() => {
                self.editing = Some((GroupId::new(""), TextField::default()));
                SettingsAction::None
            }
            _ => SettingsAction::None,
        }
    }

    pub fn click(&mut self, p: PointF, s: &mut Settings) -> SettingsAction {
        self.keyboard = false;
        if self.capturing {
            self.capturing = false;
        }
        if let Some(i) = self.tab_rects().iter().position(|r| r.contains(p)) {
            self.set_tab(i);
            return SettingsAction::None;
        }
        match self.hit(p) {
            Some((idx, part)) => self.act(idx, part, s),
            None => SettingsAction::None,
        }
    }

    /// Handles a key while capturing a shortcut. `mods` are `MOD_*` flags.
    pub fn capture_key(&mut self, vk: u32, mods: u32, s: &mut Settings) -> SettingsAction {
        const MODIFIER_KEYS: &[u32] = &[
            0x10, 0x11, 0x12, 0x5B, 0x5C, 0xA0, 0xA1, 0xA2, 0xA3, 0xA4, 0xA5,
        ];
        if vk == 0x1B {
            self.capturing = false;
            return SettingsAction::None;
        }
        if MODIFIER_KEYS.contains(&vk) || mods == 0 {
            return SettingsAction::None;
        }
        if !(Hotkey { mods, vk }).is_global_safe() {
            // Ctrl+C, Shift+A and the like would be taken away from every other app.
            self.hotkey_error = Some("Too common · hold two of Ctrl, Alt, Shift, Win".into());
            return SettingsAction::None;
        }
        s.hotkey = Hotkey { mods, vk };
        self.capturing = false;
        self.hotkey_error = None;
        SettingsAction::HotkeyChanged
    }

    pub fn edit_char(&mut self, ch: char) {
        if let Some((_, f)) = &mut self.editing {
            f.insert(ch);
        }
    }

    pub fn edit_key(&mut self, k: EditKey) -> SettingsAction {
        let Some((g, f)) = &mut self.editing else {
            return SettingsAction::None;
        };
        match k {
            EditKey::Backspace => f.backspace(),
            EditKey::Delete => f.delete(),
            EditKey::Left => f.left(false),
            EditKey::Right => f.right(false),
            EditKey::Home => f.home(),
            EditKey::End => f.end(),
            EditKey::Escape => self.editing = None,
            EditKey::Enter => {
                let text = f.text().trim().to_string();
                let g = g.clone();
                self.editing = None;
                if !text.is_empty() {
                    return if g.0.is_empty() {
                        SettingsAction::CreateGroup(text)
                    } else {
                        SettingsAction::RenameGroup(g, text)
                    };
                }
            }
        }
        SettingsAction::None
    }

    pub fn focus_next(&mut self) {
        self.keyboard = true;
        let n = self.rows().len();
        let mut i = self.focus;
        for _ in 0..n {
            i = (i + 1) % n;
            if focusable(&self.rows()[i].kind) {
                break;
            }
        }
        self.focus = i;
    }

    pub fn focus_prev(&mut self) {
        self.keyboard = true;
        let n = self.rows().len();
        let mut i = self.focus;
        for _ in 0..n {
            i = (i + n - 1) % n;
            if focusable(&self.rows()[i].kind) {
                break;
            }
        }
        self.focus = i;
    }

    /// Space/Enter on the focused row.
    pub fn activate(&mut self, s: &mut Settings) -> SettingsAction {
        self.keyboard = true;
        let part = match self.rows()[self.focus].kind {
            Kind::Backup | Kind::Group(_) => Part::Minus,
            _ => Part::Main,
        };
        self.act(self.focus, part, s)
    }

    /// Left/Right on the focused row (steppers and choices).
    pub fn adjust(&mut self, dir: i32, s: &mut Settings) -> SettingsAction {
        self.keyboard = true;
        match self.rows()[self.focus].kind {
            Kind::Stepper(f) => self.step(f, dir, s),
            Kind::Choice(f) => Self::cycle(f, dir, s),
            _ => SettingsAction::None,
        }
    }

    /// Keeps the focused row visible inside a viewport of height `view_h`.
    pub fn scroll_into_view(&mut self, view_h: f32) {
        let r = self.row_rects()[self.focus];
        if r.y < TITLE_H {
            self.scroll -= TITLE_H - r.y;
        } else if r.bottom() > view_h - 8.0 {
            self.scroll += r.bottom() - (view_h - 8.0);
        }
        self.clamp_scroll(view_h);
    }

    pub fn clamp_scroll(&mut self, view_h: f32) {
        self.scroll = self
            .scroll
            .clamp(0.0, (self.content_height() - view_h).max(0.0));
    }
}

/// Display value of a control for drawing.
pub fn value_text(kind: &Kind, s: &Settings) -> String {
    match kind {
        Kind::Stepper(Field::IdleSecs) => format!("{} s", s.idle_secs),
        Kind::Stepper(Field::IdleOpacity) => format!("{} %", s.idle_opacity),
        Kind::Stepper(Field::FrequentLimit) => s.frequent_limit.to_string(),
        Kind::Choice(Field::FanDirection) => s.fan_direction.label().into(),
        Kind::Choice(Field::Motion) => match s.reduced_motion {
            MotionPref::System => "Follow Windows",
            MotionPref::Reduced => "Reduced",
            MotionPref::Full => "Full",
        }
        .into(),
        Kind::Hotkey => s.hotkey.to_string(),
        _ => String::new(),
    }
}

pub fn toggle_value(kind: &Kind, s: &Settings) -> bool {
    match kind {
        Kind::Toggle(Field::Freeze) => s.freeze,
        Kind::Toggle(Field::ActivationArea) => s.activation_area,
        Kind::Toggle(Field::YieldFullscreen) => s.yield_fullscreen,
        Kind::Toggle(Field::HideDesktopIcons) => s.hide_desktop_icons,
        Kind::Toggle(Field::Autostart) => s.autostart,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::settings::{MOD_ALT, MOD_CONTROL, MOD_SHIFT};

    fn view() -> (SettingsView, Settings) {
        let mut c = Collection::default();
        c.groups.push(crate::model::item::Group {
            id: GroupId::new("user-work"),
            label: "Work".into(),
            builtin: false,
        });
        (SettingsView::new(&c), c.settings.clone())
    }

    fn click_row(
        v: &mut SettingsView,
        s: &mut Settings,
        label: &str,
        part: Part,
    ) -> SettingsAction {
        if let Some(t) = v.tab_of(label) {
            v.set_tab(t);
        }
        let r = v
            .control_rect(label, part)
            .unwrap_or_else(|| panic!("no control for {label}"));
        v.click(r.center(), s)
    }

    #[test]
    fn data_check_buttons_dispatch_the_selected_items_and_reset_focus_on_rescan() {
        let (mut v, mut s) = view();
        assert_eq!(
            click_row(&mut v, &mut s, "Shortcut health", Part::Main),
            SettingsAction::CheckShortcuts
        );
        v.show_shortcut_check(
            "2 issues found",
            vec![
                row("Editor", Some("Copy missing"), Kind::RestoreCopy(ItemId(7))),
                row(
                    "Notes",
                    Some("Destination missing"),
                    Kind::LocateTarget(ItemId(9)),
                ),
            ],
        );
        assert_eq!(
            click_row(&mut v, &mut s, "Editor", Part::Main),
            SettingsAction::RestoreCopy(ItemId(7))
        );
        assert_eq!(
            click_row(&mut v, &mut s, "Notes", Part::Main),
            SettingsAction::LocateTarget(ItemId(9))
        );
        v.show_shortcut_check("Checking...", Vec::new());
        assert_eq!(v.focused_label(), "Shortcut health");
    }

    #[test]
    fn toggles_and_steppers_change_settings_within_bounds() {
        let (mut v, mut s) = view();
        assert_eq!(
            click_row(&mut v, &mut s, "Launch at sign-in", Part::Main),
            SettingsAction::Changed
        );
        assert!(s.autostart);
        for _ in 0..50 {
            click_row(&mut v, &mut s, "Hide after inactivity", Part::Plus);
        }
        assert_eq!(s.idle_secs, IDLE_MAX);
        for _ in 0..50 {
            click_row(&mut v, &mut s, "Hide after inactivity", Part::Minus);
        }
        assert_eq!(s.idle_secs, IDLE_MIN);
        click_row(&mut v, &mut s, "Frequent shows", Part::Plus);
        assert_eq!(s.frequent_limit, 11);
        assert_eq!(
            click_row(&mut v, &mut s, "Motion", Part::Main),
            SettingsAction::Changed
        );
        assert_eq!(s.reduced_motion, MotionPref::Reduced);
    }

    #[test]
    fn hotkey_capture_requires_a_modifier_and_escape_cancels() {
        let (mut v, mut s) = view();
        click_row(&mut v, &mut s, "Global shortcut", Part::Main);
        assert!(v.capturing());
        assert_eq!(
            v.capture_key(0x4F, 0, &mut s),
            SettingsAction::None,
            "no modifier: ignored"
        );
        assert!(v.capturing());
        assert_eq!(
            v.capture_key(0x43, MOD_CONTROL, &mut s),
            SettingsAction::None,
            "Ctrl+C must stay with the other apps"
        );
        assert!(v.capturing() && v.hotkey_error.is_some());
        assert_eq!(
            v.capture_key(0x4F, MOD_CONTROL | MOD_SHIFT, &mut s),
            SettingsAction::HotkeyChanged
        );
        assert_eq!(
            s.hotkey,
            Hotkey {
                mods: MOD_CONTROL | MOD_SHIFT,
                vk: 0x4F
            }
        );
        assert!(!v.capturing());
        click_row(&mut v, &mut s, "Global shortcut", Part::Main);
        assert_eq!(v.capture_key(0x1B, 0, &mut s), SettingsAction::None);
        assert!(!v.capturing());
        assert_eq!(s.hotkey.vk, 0x4F, "escape keeps the old shortcut");
        let _ = MOD_ALT;
    }

    #[test]
    fn reset_usage_needs_confirmation() {
        let (mut v, mut s) = view();
        assert_eq!(
            click_row(&mut v, &mut s, "Usage history", Part::Main),
            SettingsAction::None
        );
        assert_eq!(
            v.button_label("Usage history").as_deref(),
            Some("Click again to reset")
        );
        assert_eq!(
            click_row(&mut v, &mut s, "Usage history", Part::Main),
            SettingsAction::ResetUsage
        );
        assert_eq!(v.button_label("Usage history").as_deref(), Some("Reset"));
    }

    #[test]
    fn export_import_and_group_actions() {
        let (mut v, mut s) = view();
        assert_eq!(
            click_row(&mut v, &mut s, "Backup", Part::Minus),
            SettingsAction::Export
        );
        assert_eq!(
            click_row(&mut v, &mut s, "Backup", Part::Plus),
            SettingsAction::Import
        );
        assert_eq!(
            click_row(&mut v, &mut s, "Work", Part::Plus),
            SettingsAction::DeleteGroup(GroupId::new("user-work"))
        );
        click_row(&mut v, &mut s, "Work", Part::Minus);
        assert!(v.editing_group());
        for _ in 0..4 {
            v.edit_key(EditKey::Backspace);
        }
        for ch in "Office".chars() {
            v.edit_char(ch);
        }
        assert_eq!(
            v.edit_key(EditKey::Enter),
            SettingsAction::RenameGroup(GroupId::new("user-work"), "Office".into())
        );
    }

    #[test]
    fn keyboard_moves_focus_and_activates() {
        let (mut v, mut s) = view();
        let first = v.focused_label().to_string();
        v.focus_next();
        assert_ne!(v.focused_label(), first);
        while v.focused_label() != "Freeze arrangement" {
            v.focus_next();
        }
        assert_eq!(v.activate(&mut s), SettingsAction::Changed);
        assert!(s.freeze);
    }

    #[test]
    fn tabs_split_the_settings_and_clicking_a_tab_switches() {
        let (mut v, mut s) = view();
        assert_eq!(v.tab(), Tab::General);
        assert!(v.rows().iter().any(|r| r.label == "Global shortcut"));
        assert!(!v.rows().iter().any(|r| r.label == "Backup"));
        let usage = v.tab_rects()[3].center();
        assert_eq!(v.click(usage, &mut s), SettingsAction::None);
        assert_eq!(v.tab(), Tab::Usage);
        v.next_tab(1);
        assert_eq!(v.tab(), Tab::Data);
        assert!(focusable(&v.rows()[v.focused()].kind));
        assert!(
            v.rows().iter().any(|r| r.kind == Kind::ResetUsage),
            "reset lives on Data"
        );
        v.next_tab(1);
        assert_eq!(v.tab(), Tab::General, "wraps around");
        // Every page fits under the title, and the window is sized for the tallest one.
        assert!(v.max_content_height() >= v.content_height());
    }

    #[test]
    fn refresh_keeps_the_current_tab() {
        let (mut v, _) = view();
        v.set_tab(2);
        let mut c = Collection::default();
        c.groups.retain(|g| g.label != "Files");
        v.refresh(&c);
        assert_eq!(v.tab(), Tab::Groups);
        assert!(!v.rows().iter().any(|r| r.label == "Files"));
    }

    #[test]
    fn new_group_row_names_and_creates_a_group() {
        let (mut v, mut s) = view();
        click_row(&mut v, &mut s, "New group", Part::Main);
        assert!(v.adding_group());
        for ch in "Tools".chars() {
            v.edit_char(ch);
        }
        assert_eq!(
            v.edit_key(EditKey::Enter),
            SettingsAction::CreateGroup("Tools".into())
        );
        assert!(!v.adding_group());
    }

    #[test]
    fn usage_stats_rank_launches_and_split_by_group() {
        use crate::model::item::{IconSource, Item, ItemId, Target, Usage};
        let mut c = Collection::default();
        let mk = |id: u64, count: u64, last: i64, group: Option<&str>| Item {
            id: ItemId(id),
            name: format!("App {id}"),
            target: Target::Path {
                path: format!("C:/{id}").into(),
            },
            icon: IconSource::None,
            custom_icon: None,
            group: group.map(GroupId::new),
            pinned_slot: None,
            usage: Usage {
                count,
                last_used: Some(last),
            },
            added_seq: id,
            origin: None,
            path_is_dir: None,
            missing: false,
        };
        c.items = vec![
            mk(1, 5, 10, Some("games")),
            mk(2, 9, 5, Some("apps")),
            mk(3, 5, 20, None),
            mk(4, 0, 0, Some("games")),
        ];
        let u = UsageStats::of(&c);
        assert_eq!((u.total, u.used, u.items), (19, 3, 4));
        let order: Vec<u64> = u.leaders.iter().map(|l| l.id.0).collect();
        assert_eq!(order, [2, 3, 1], "count, then most recent");
        assert_eq!(
            u.groups,
            [
                ("Apps".to_string(), 9),
                ("Games".to_string(), 5),
                ("Unsorted".to_string(), 5)
            ]
        );
        let v = SettingsView::new(&c);
        let leaders = v.pages[3]
            .iter()
            .filter(|r| matches!(r.kind, Kind::Leader(_)))
            .count();
        assert_eq!(leaders, 3);
    }

    #[test]
    fn ago_reads_naturally() {
        assert_eq!(ago(1000, 990), "just now");
        assert_eq!(ago(10_000, 10_000 - 300), "5 min ago");
        assert_eq!(ago(100_000, 100_000 - 7200), "2 h ago");
        assert_eq!(ago(200_000, 200_000 - 90_000), "yesterday");
        assert_eq!(ago(1_000_000, 1_000_000 - 3 * 86_400), "3 days ago");
    }

    #[test]
    fn choice_arrows_step_both_ways() {
        let (mut v, mut s) = view();
        use crate::model::settings::FanDirection;
        click_row(&mut v, &mut s, "Fan direction", Part::Plus);
        assert_eq!(s.fan_direction, FanDirection::Up);
        click_row(&mut v, &mut s, "Fan direction", Part::Minus);
        click_row(&mut v, &mut s, "Fan direction", Part::Minus);
        assert_eq!(s.fan_direction, FanDirection::Left, "wraps backwards");
        v.adjust(1, &mut s);
        assert_eq!(s.fan_direction, FanDirection::Auto);
    }

    #[test]
    fn scrolling_never_leaves_a_hidden_control_clickable_under_the_heading() {
        let (mut v, _) = view();
        v.width = 660.0;
        v.scroll = 100.0;
        let hidden = v.control_rect("Global shortcut", Part::Main).unwrap();
        assert!(hidden.center().y < TITLE_H);
        assert_eq!(v.hit(hidden.center()), None);
        assert!(v.tab_rects().iter().all(|r| r.right() <= v.sidebar()));
        assert!(
            v.row_rects()
                .iter()
                .all(|r| r.x >= v.sidebar() && r.right() <= v.width)
        );
    }

    #[test]
    fn hints_get_the_width_left_of_the_controls() {
        let (v, _) = view();
        let idx = |label: &str| v.rows().iter().position(|r| r.label == label).unwrap();
        let toggle_w = v.label_width(idx("Freeze arrangement"));
        let choice_w = v.label_width(idx("Motion"));
        assert!(toggle_w > choice_w + 100.0, "{toggle_w} vs {choice_w}");
        let r = v.row_rects()[idx("Motion")];
        let left = v.part_rect(idx("Motion"), Part::Minus).unwrap().x;
        assert!(
            r.x + 14.0 + choice_w <= left,
            "label stops before the controls"
        );
    }
}
