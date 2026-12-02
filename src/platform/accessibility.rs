//! UI Automation for the launcher’s composition-drawn controls.

use std::cell::Cell;
use std::rc::Rc;

use accesskit::{
    Action, ActionData, ActionHandler, ActionRequest, ActivationHandler, Live, Node, NodeId, Rect,
    Role, TextPosition, TextSelection, TreeId, TreeInfo, TreeUpdate,
};
use accesskit_windows::SubclassingAdapter;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

use crate::layout::fan::NODE_SIZE;
use crate::layout::{PointF, RectF};
use crate::model::item::ItemId;
use crate::platform::inbox::Inbox;
use crate::ui::scene::{Focus, Scene};

const ROOT: NodeId = NodeId(0);
const LAUNCHER: NodeId = NodeId(1);
const SEARCH: NodeId = NodeId(2);
const TEXT: NodeId = NodeId(3);
const STATUS: NodeId = NodeId(4);
const FIRST_RESULT: u64 = 5;

pub enum Request {
    Open,
    FocusLauncher,
    FocusSearch,
    SetSearch(Box<str>),
    SelectText(usize, usize),
    Result(ItemId, Action),
}

struct Activate {
    hwnd: HWND,
    wake: u32,
    pending: Rc<Cell<bool>>,
}

impl ActivationHandler for Activate {
    fn request_initial_tree(&mut self) -> Option<TreeUpdate> {
        // WM_GETOBJECT may be reentrant. Build from the scene on the next UI turn.
        self.pending.set(true);
        unsafe {
            let _ = PostMessageW(Some(self.hwnd), self.wake, WPARAM(0), LPARAM(0));
        }
        None
    }
}

struct Actions {
    hwnd: isize,
    wake: u32,
    requests: Inbox<Request>,
}

impl ActionHandler for Actions {
    fn do_action(&mut self, request: ActionRequest) {
        let request = match (request.target_node, request.action, request.data) {
            (LAUNCHER, Action::Click, _) => Request::Open,
            (LAUNCHER, Action::Focus, _) => Request::FocusLauncher,
            (SEARCH, Action::Focus, _) => Request::FocusSearch,
            (SEARCH, Action::SetValue, Some(ActionData::Value(text))) => Request::SetSearch(text),
            (SEARCH, Action::SetTextSelection, Some(ActionData::SetTextSelection(s)))
                if s.anchor.node == TEXT && s.focus.node == TEXT =>
            {
                Request::SelectText(s.anchor.character_index, s.focus.character_index)
            }
            (NodeId(n), action @ (Action::Focus | Action::Click), _) if n >= FIRST_RESULT => {
                Request::Result(ItemId(n - FIRST_RESULT), action)
            }
            _ => return,
        };
        self.requests.push_and_wake(request, self.hwnd, self.wake);
    }
}

pub struct Accessibility {
    adapter: SubclassingAdapter,
    pending: Rc<Cell<bool>>,
    pub requests: Inbox<Request>,
}

impl Accessibility {
    pub fn new(hwnd: HWND, wake: u32) -> Self {
        let requests = Inbox::default();
        let pending = Rc::new(Cell::new(false));
        let adapter = SubclassingAdapter::new(
            hwnd,
            Activate {
                hwnd,
                wake,
                pending: pending.clone(),
            },
            Actions {
                hwnd: hwnd.0 as isize,
                wake,
                requests: requests.clone(),
            },
        );
        Self {
            adapter,
            pending,
            requests,
        }
    }

    pub fn update(&mut self, scene: &Scene, origin: PointF, scale: f32, dirty: bool) {
        if (self.pending.replace(false) || dirty)
            && let Some(events) = self
                .adapter
                .update_if_active(|| launcher_tree(scene, origin, scale))
        {
            events.raise();
        }
    }
}

fn launcher_tree(scene: &Scene, origin: PointF, scale: f32) -> TreeUpdate {
    let bounds = |r: RectF| {
        Rect::new(
            f64::from((r.x - origin.x) * scale),
            f64::from((r.y - origin.y) * scale),
            f64::from((r.right() - origin.x) * scale),
            f64::from((r.bottom() - origin.y) * scale),
        )
    };
    let mut root = Node::new(Role::Window);
    root.set_label("Orbit");
    let mut nodes = Vec::new();
    let mut focus = ROOT;
    if !scene.is_open() && !scene.menu_open() {
        let mut button = Node::new(Role::Button);
        button.set_label("Open Orbit launcher");
        button.set_bounds(bounds(RectF::centered(
            scene.env().node,
            NODE_SIZE,
            NODE_SIZE,
        )));
        button.add_action(Action::Focus);
        button.add_action(Action::Click);
        nodes.push((LAUNCHER, button));
        root.push_child(LAUNCHER);
        focus = LAUNCHER;
    } else if scene.search_available() {
        let (search_rect, results, count) = scene.accessible_results();
        let field = scene.search_field();
        let value = field.text();
        let mut search = Node::new(Role::TextInput);
        search.set_label("Search shortcuts");
        search.set_description(
            "Type a name. Use Up and Down to choose a match, then Enter to launch.",
        );
        search.set_bounds(bounds(search_rect));
        search.add_action(Action::Focus);
        search.add_action(Action::SetValue);
        search.add_action(Action::SetTextSelection);
        let caret = field.caret();
        let anchor = field
            .selection()
            .map_or(caret, |(a, b)| if a == caret { b } else { a });
        let pos = |character_index| TextPosition {
            node: TEXT,
            character_index,
        };
        search.set_text_selection(TextSelection {
            anchor: pos(anchor),
            focus: pos(caret),
        });
        search.push_child(TEXT);
        let mut run = Node::new(Role::TextRun);
        run.set_bounds(bounds(search_rect));
        run.set_character_lengths(
            value
                .chars()
                .map(|c| c.len_utf8() as u8)
                .collect::<Vec<_>>(),
        );
        let mut previous_space = true;
        let starts = value
            .chars()
            .enumerate()
            .filter_map(|(i, c)| {
                let start = previous_space && !c.is_whitespace();
                previous_space = c.is_whitespace();
                // The single-line editor caps the query at 120 characters.
                start.then_some(i as u8)
            })
            .collect::<Vec<_>>();
        run.set_word_starts(starts);
        run.set_value(value);
        nodes.extend([(SEARCH, search), (TEXT, run)]);
        root.push_child(SEARCH);
        if scene.focus() == Focus::Search {
            focus = SEARCH;
        }
        let selected = scene.active_result();
        for (item, rect) in results {
            let Some(id) = item.0.checked_add(FIRST_RESULT).map(NodeId) else {
                continue;
            };
            let Some(name) = scene.result_name(item) else {
                continue;
            };
            let mut button = Node::new(Role::Button);
            button.set_label(name);
            button.set_bounds(bounds(rect));
            button.add_action(Action::Click);
            button.add_action(Action::Focus);
            if let Some((_, index)) = selected.filter(|(id, _)| *id == item) {
                button.set_description(format!("Selected result, {} of {count}", index + 1));
                if scene.focus() == Focus::Tiles {
                    focus = id;
                }
            }
            root.push_child(id);
            nodes.push((id, button));
        }
        // The keyboard caret stays in the edit while the highlighted match changes.
        // A live region lets Narrator announce the new match without moving that caret.
        let mut status = Node::new(Role::Status);
        status.set_live(Live::Polite);
        status.set_touch_transparent();
        let selected = selected.and_then(|(id, index)| Some((scene.result_name(id)?, index + 1)));
        let noun = if count == 1 { "result" } else { "results" };
        status.set_label(match (count, selected) {
            (0, _) => "No results".to_owned(),
            (_, Some((name, position))) => format!("{name} selected, {position} of {count}"),
            _ => format!("{count} {noun}"),
        });
        nodes.push((STATUS, status));
        root.push_child(STATUS);
    }
    nodes.push((ROOT, root));
    TreeUpdate {
        nodes,
        tree: Some(TreeInfo::new(ROOT)),
        tree_id: TreeId::ROOT,
        focus,
    }
}
