# Orbit — first-release verification

Checked on 2026-11-07, Windows 11 Pro 26300, Rust 1.90.0 (MSVC). Displays: 5120×1440 desktop at ~120 Hz.
Automated suite: `cargo test` → 87 unit + 27 integration tests pass (1 perf test is `#[ignore]` and
run separately with `cargo test --release -- --ignored`). `cargo clippy --all-targets -- -D warnings`
and `cargo fmt --check` are clean.

| # | Completion criterion ([spec](spec.md)) | Evidence | Result |
|---|---|---|---|
| 1 | Expanded launcher closely matches the reference | `orbit.exe --preview` renders real local shortcuts (see [screenshots/fan.jpg](screenshots/fan.jpg); regenerate with `--preview`, also at 4K / 200 %). Arc, tangential tilt (±31°), centre emphasis, blue hover outline + glow, tabs, search field, "All shortcuts · N" pill, 52 DIP node all present. Live desktop screenshots confirmed per-pixel transparency over other windows. | Pass (subjective — see notes) |
| 2 | Dragging multiple shortcuts onto the node adds them without altering originals | `tests/dragdrop.rs` drives the OLE drop target with a real shell data object (two files incl. unicode): paths delivered, effect is LINK (never MOVE), sources untouched. `--add` of 40 Start-Menu shortcuts: SHA-256 of every original identical before/after; 40 managed copies in `links\`. Store tests: duplicates within a batch and against the collection reported once each. | Pass |
| 3 | Usage counts persist after restarting and correctly determine the top ten | `actions::launch_success_counts_and_persists` (count + last-used reloaded from disk), `ranking::frequent_*` tests (count → recency → insertion order, limit configurable, pinned slots), `launch_failure_does_not_increment_usage`. | Pass |
| 4 | Ranking never moves a target during interaction | `scene::snapshot_taken_on_open_is_not_changed_by_usage_during_open` (usage changes mid-open: identical order and positions; new order on next open), `hover_scales_only_hovered_tile`, Remove fades a tile in place, Pin/Group changes apply on next open. | Pass |
| 5 | Opening, hovering, closing stay smooth with a large collection | 500-item collection, `ORBIT_PERF=1`, release build: 14 animations (open, category switch, paging, search, close) averaged 7.8–8.4 ms/frame at ~120 Hz; worst single frame 16.6 ms (one missed vsync) in 3 of 14 animations. Icons load on a worker thread and are cached as PNG. `large_collection_is_fast`: ranking + search over 5 000 items < 5 ms. | Pass (one occasional missed frame) |
| 6 | Search and keyboard navigation reach items outside the top ten | `typing_searches_all_items_and_enter_launches_best_match` (item #35), `arrow_navigation_pages_past_end`, `grid_arrow_keys_move_2d_and_scroll_into_view` (68 items, item #61 scrolled into view), Tab/Ctrl+digit category switching. | Pass |
| 7 | Idle hiding leaves no visible Orbit content | Live: after the idle delay the node region was captured and compared with the same region after Orbit exited — 0 of 6 400 pixels differ. 15.6 ms CPU over 5 s while hidden (one scheduler tick). Scene tests: hidden state requests no frames and no timers. | Pass |
| 8 | Layout stays accessible across edges, monitor changes and scaling | Property test: node anywhere on 1366×768, 1–60 tiles → every tile (at hover scale) inside the work area, ≥ 56 DIP. `corner_nodes_on_small_screens_keep_a_useful_fan` (1366×768 @150 %: ≥ 5 tiles per page in every corner). Renders: [screenshots/corner.jpg](screenshots/corner.jpg); other edges via `--preview out.png --node-rel x,y`. `placement_falls_back_to_primary_when_monitor_missing`, `placement_clamps_node_fully_inside_after_dpi_change`; WM_DISPLAYCHANGE / WM_DPICHANGED re-resolve the placement. | Pass |

## Other spec items verified live

- Full-screen yield: a borderless full-screen window on the node's monitor hid Orbit; closing it restored Orbit.
- Hide desktop icons: icons hidden while Orbit runs, visible again after quit (user's persistent setting untouched).
- Launch at sign-in: settings toggle wrote `HKCU\…\Run\Orbit = "<exe>" --autostart` and removed it again.
- Single instance: a second launch exits and asks the running instance to show (or open settings with `--settings`).
- Tray Quit / WM_CLOSE: clean exit, tray icon removed, hotkey unregistered.
- No administrator rights: embedded manifest `asInvoker`, PerMonitorV2; all writes under `%APPDATA%\Orbit` / `%LOCALAPPDATA%\Orbit`, HKCU only.
- Drag-and-drop end to end: a real OLE drag (WinForms `DoDragDrop`, injected mouse) of two files onto the node → source saw the LINK effect, both items added (classified Files) via the background drop worker, originals byte-identical.
- Explicit open during full-screen yield (same path as hotkey/tray): Orbit becomes visible and foreground.
- Device loss: `tests/window_rebuild.rs` rebuilds swapchain + composition on a new device for the same HWND (hotkey, tray, drop target, appbar, timers keep working); recovery retries at most every 2 s.
- Release binary: `target\release\orbit.exe`, 1 081 856 bytes, unsigned.

## Notes and known limitations

- **Default hotkey conflict on this machine:** another application already owns `Ctrl+Alt+Space`.
  Orbit reports it (toast + settings row) and keeps running; pick another shortcut in Settings.
- Visual match is judged by eye against `docs/reference.png`; tiles are plain translucent charcoal (no
  blur), as agreed. Long names are truncated with an ellipsis instead of wrapping to two lines.
- "Show the node during compatible drag operations" uses a 1 Hz check while hidden (left button held
  and pointer moved) because Windows has no public system-wide drag-start notification; a drag that
  is shorter than ~1 s may not reveal the node unless it passes over the node's spot.
- The menus/settings are custom-drawn in Orbit's style, so they do not expose a native UI Automation tree.

## Changes after first hands-on feedback

- **Idle opacity** (new setting, default 50 %): after the idle delay the node dims instead of
  vanishing. `0 %` restores the spec's "fade completely" behaviour, which criterion 7 was verified
  against. Full-screen yield still hides the node completely. Verified live: node visible at 50 %
  after 5 s idle, no frames rendered while idle (scene test).
- **Fan direction**: automatic now prefers upright fans (up, else down), then sideways, then
  diagonals, and nearly symmetric arcs (≤ 24° swing) before strongly swung ones. A direction later
  in that order wins only if the earlier ones fit < 75 % of the tiles. The direction can be locked
  (Automatic / Up / Right / Down / Left) from the node menu or Settings. A locked direction falls
  back to automatic only when it can't show 3 tiles.
- **All shortcuts panel** opens beside the node (fan side first, never over the node) and fully
  on screen; if no side fits the whole panel it gets shorter and scrolls.
- **Node right-click menu**, which works with the fan open or closed: Fan direction, Launch at
  sign-in, Hide desktop icons, Reveal near the node, Settings…, Quit. Verified live on the resting
  node.
- **Empty categories** get no fan tab (they appear once something is in them).

## Groups, edit mode, restore to desktop

- **Default groups are Games, Apps, Files.** Any program that isn't recognised as a game goes to
  Apps, including Store apps (shortcuts opening `explorer.exe shell:AppsFolder\…` or with no file
  target). Older collections are migrated once on open: Create becomes Apps (a renamed label is
  kept), unsorted items are classified again, and Store apps that the old rules filed under Files
  move to Apps. Verified on a copy of the live config: tabs read Frequent · Apps · Games, and the
  real file was not modified.
- **All shortcuts lists every group** (even empty ones) as chips, plus a **+** chip that creates a
  group. Right-click a group chip to rename or delete it. Settings → Groups can rename or delete
  every group, built-in ones included. Deleting a group keeps its shortcuts in All shortcuts, and
  new items are never assigned to a deleted group.
- **Edit mode:** hold an icon for 0.45 s and the icons jiggle. Drag an icon onto a chip to move it
  into that group, or onto **+** to create a group with it. Clicks never launch while editing.
  Done, Escape, or a click on an empty part of the panel ends edit mode. Moving more than 6 DIP
  before the long press completes cancels it, so a normal click still launches. Covered by scene
  tests and checked in a preview render.
- **Restore to desktop** (item menu) puts back the original shortcut from Orbit's copy: at its
  original path if it came from a desktop folder, otherwise as `Desktop\<name>`. Plain files and
  folders get a new `.lnk`. Nothing is ever overwritten; the Public desktop falls back to the user
  desktop when it isn't writable. **Settings → Desktop shortcuts → Restore all** restores every icon
  that was added from the desktop and is no longer there. A file that lived on the desktop itself
  can't be restored once deleted (Orbit never kept the file). Covered by unit tests in temp folders
  and an integration test that creates a real `.lnk`. It was not run against the real desktop.
- **Dedupe** was already in place (key: resolved target + arguments, URL normalised); test added:
  the same icon dropped 5× in one drop or in 5 drops, plus a second shortcut to the same exe, gives
  one entry.
- The direction-lock arrow button next to the node was removed (the node menu covers it).

## Settings tabs, usage leaderboard, Unsorted filter

- **Settings tabs:** General · Desktop · Groups · Usage · Data, as a segmented strip under the title.
  Switch with a click, Ctrl+Tab / Ctrl+Shift+Tab, or Ctrl+PgUp/PgDn. The window is at most
  760 DIP tall; longer pages scroll. Changes made elsewhere (group edits, launches, usage reset)
  refresh the open page without leaving the tab. Groups has a "New group" row; Data has "Open
  folder" for the data directory.
- **Usage tab:** summary cards (launches through Orbit, shortcuts used x / y, top group with
  share), a top-10 leaderboard (gold/silver/bronze badges, icon, bar scaled to the leader, count,
  last used), and launches per group as a stacked bar with a legend. The ranking is count, then
  most recent, then name. Covered by unit tests; checked live on a copy of the real config.
- **All shortcuts → "Unsorted · N"** chip lists items without a group. In edit mode, dropping one
  onto a group removes it from the view and the count drops; scroll position and edit mode are
  kept. Dropping onto All or Unsorted removes an item from its group.

## UI critique follow-up (GPT-6 Astra + Opus 5.5 reviews)

- Menus and popovers are nearly opaque (0.985) so the fan never shows through their text.
- Dragging in edit mode: the icon follows the pointer at 72 % size, offset below-right; the target chip
  fills with the accent and a "Move to Games" / "Remove from group" / "New group…" label shows. "All"
  is no longer a drop target (only Unsorted removes a group).
- Hover/selection caption: full name plus "group · opened N×" under a grid icon, or outside the arc
  for a fan tile; "+" explains itself ("New group").
- "Organize" button in the All-shortcuts header enters edit mode (becomes "Done"); entering edit
  mode, by button or long press, shows a one-line hint toast, placed off the panel.
- Search shows "N results in all shortcuts" instead of the tabs (tabs aren't clickable while
  searching).
- Remove from Orbit can be undone: a 6 s toast with **Undo** restores the item with the same id,
  position, usage, group, shortcut copy and custom icon. It works with the fan closed too.
- Node menu: when it opens above the node, the order is reversed so Quit is farthest from the node.
- Settings: multiple-choice rows are ‹ value › selectors that step both ways; hints get all the
  width left of their controls (and some copy is shorter); Reset usage history moved to Data.
  Rename / new-group popovers have Save and Cancel buttons.
- Idle node keeps a darker halo and edge (halo fades with √opacity) so 50 % stays visible on bright
  wallpaper. Page indicator: a current-page pill, larger dots and "1 / 2".
- Not done (larger work): a dedicated corner/edge quarter-arc layout, two-line grid labels,
  screen-reader support for Settings and custom menus, multi-select.

## Storage, shortcut repair and accessibility checks (2026-11-17)

- Storage regressions exercise a locked primary file, incomplete exports, failed import staging,
  replacement failure, and an import with background saves pending. They check the on-disk
  collection and the bytes in the managed files.
- In a disposable release profile, Settings → Data → Check shortcuts identified a deleted
  managed Internet shortcut. Restore copy recreated it byte-for-byte from its original.
- Two simultaneous profiles each received their own added file. Opening Settings from a second
  process brought up Settings in the requested profile, including with an alternate path spelling.
- The interactive release test used Windows UI Automation to invoke Orbit, type a query,
  receive selected-result events, and launch the second match with Enter. Run it with
  `cargo test --release --locked --test accessibility -- --ignored` on an interactive desktop.
  Spoken Narrator output has not been evaluated manually.
- Five opens of the same small collection at 100% display scaling took 29.16 ms on the first
  open and 14.05–14.39 ms on subsequent opens, measured from the open request to the first
  completed present. This measures the local release build on one display.

## Developer notes

- `orbit.exe --preview out.png [--count N] [--view fan|grid|search=q|toast|menu|rename|category|nodemenu|idle|edit|settings=<tab>] [--dir up|down|left|right] [--size WxH] [--scale S] [--node-rel x,y] [--bg image]`
- `orbit.exe --add <paths…>` adds items through the same path as drag-and-drop.
- `orbit.exe --settings` opens settings (in the running instance if there is one).
- `ORBIT_CONFIG_DIR=<dir>` uses a separate config (and a separate single-instance lock); `ORBIT_PERF=1` logs frame pacing to `%LOCALAPPDATA%\Orbit\orbit.log`.
