# Orbit

**One holder. Every shortcut.** Orbit is a small launcher for Windows that keeps your shortcuts
off the desktop and in one round button. Click it and your most-used apps fan out in an arc. Drop
new shortcuts onto it to add them. When you're idle it dims out of the way.

![Orbit fan](docs/screenshots/fan.jpg)

Orbit is written in Rust and draws itself with Direct2D and DirectComposition. It is a single
~2 MB executable that needs no administrator rights. Use the installer or just run the `.exe`.

**[Download the latest release](https://github.com/VladoPortos/Icorbit/releases/latest)**

---

## What it does

- **Fan of favourites.** The 10 most-used shortcuts (you can change the number) open in an arc
  around the node, with the most-used ones in the middle and slightly larger. More than 12 items
  page along the arc.
- **Adapts to where it sits.** It opens upwards when there is room, otherwise down, sideways or
  rotated into a corner. Every tile stays on screen at any position and DPI. You can lock the
  direction if you prefer.
- **Drag and drop to add.** Drop shortcuts, programs, files, folders or URLs onto the node. Orbit
  keeps its own copy of each shortcut and never moves or changes your originals. Dropping the same
  thing twice is detected, including a second shortcut to the same program.
- **Groups.** Games, Apps and Files are created automatically (Store apps included), and you can
  add your own. The fan has a tab per group.
- **All shortcuts panel.** A scrolling grid with two-line labels, search and group filters. "Unsorted" lists what
  still needs a group. **Organize** (or a long press) makes the icons jiggle so you can drag them
  onto a group.
- **Search everything.** Type a name or initials such as `vsc` for Visual Studio Code. Orbit searches across groups and prioritizes exact names.
  Press Enter to launch the selected match.
- **Recent.** Reopen a shortcut by last launch time with Ctrl+R. The tab appears after your first launch through Orbit. Resetting usage clears Recent too.
- **Per-item actions.** Rename, change icon, move to a group, pin to Frequent, open file location,
  **restore to desktop**, and remove (with **Undo**).
- **Shortcut repair.** Settings → Data → Check shortcuts lists missing destinations and
  missing copies. Restore copy recovers the original shortcut with its arguments and working
  directory. Locate lets you choose a replacement file or folder.
- **Stays out of the way.**
  - Fades to a dim node after inactivity (the opacity is configurable; 0 % hides it completely).
  - Steps aside for full-screen apps.
  - Can hide the Windows desktop icons, and restores them when you turn this off or quit.
  - Uses no CPU while idle.
- **Usage stats.** The Usage tab shows a leaderboard of what you launch, with a per-group split.
- **Reliable storage.** Changes are saved atomically with a `.bak` fallback, and a corrupt file is
  set aside for recovery. Export checks that every managed shortcut and custom icon is readable.
  Import keeps the previous collection in `orbit.json.pre-import` and preserves its asset files.

## Screenshots

| | |
|---|---|
| ![Search](docs/screenshots/search.jpg) **Search** covers every shortcut | ![All shortcuts](docs/screenshots/all-shortcuts.jpg) **All shortcuts** with group chips |
| ![Organize](docs/screenshots/organize.jpg) **Organize** lets you drag icons onto a group | ![Drop toast](docs/screenshots/drop-toast.jpg) **Drop** shortcuts on the node to add them |
| ![Item menu](docs/screenshots/item-menu.jpg) **Right-click a tile** | ![Node menu](docs/screenshots/node-menu.jpg) **Right-click the node** |
| ![Settings](docs/screenshots/settings-general.jpg) **Settings** | ![Usage](docs/screenshots/settings-usage.jpg) **Usage** leaderboard |

![Corner of a 1366×768 screen](docs/screenshots/corner.jpg)
*Near an edge or a corner the fan rotates to stay fully on screen.*

## Getting started

Orbit runs on Windows 10 and 11 (x64).

### Install

Download from the [latest release](https://github.com/VladoPortos/Icorbit/releases/latest):

- **`orbit-<version>-setup.exe`**: installs for the current user into
  `%LOCALAPPDATA%\Programs\Orbit` and adds Start menu entries. It doesn't need administrator
  rights. Upgrading closes a running Orbit for you, and you can uninstall it from
  *Settings → Apps*.
- **`orbit-<version>-portable.zip`**: unzip it anywhere and run `orbit.exe`. When upgrading, quit
  the old Orbit from its tray menu first.

`SHA256SUMS.txt` lists the checksums of both files. The builds aren't code-signed, so Windows
SmartScreen may say *"Windows protected your PC"* on first run; choose **More info → Run anyway**.

Both install types keep your shortcuts and settings in `%APPDATA%\Orbit`, so switching between
them keeps your collection.

### Build from source

You need [Rust](https://rustup.rs) 1.90 or newer with the MSVC toolchain
(`stable-x86_64-pc-windows-msvc`).

```powershell
git clone https://github.com/VladoPortos/Icorbit.git
cd Icorbit
cargo build --release
.\target\release\orbit.exe
```

When upgrading, quit the previous Orbit from its tray menu before starting the new build.

The node appears at the bottom centre of your primary screen. Drag it anywhere; it remembers the
spot per monitor. Turn on **Settings → Desktop → Launch at sign-in** to start Orbit with Windows.

### Using it

| Action | How |
|---|---|
| Open / close | Click the node, or press the global shortcut (default **Ctrl+Alt+Space**) |
| Add shortcuts | Drag them from the desktop or Explorer onto the node |
| Launch | Click a tile, or type and press **Enter** |
| Select the search query | **Ctrl+K** |
| Browse by last launch | **Ctrl+R** in the fan |
| Choose a search match | **Up** / **Down**, then **Enter** |
| Switch group | Click a tab, **Tab** / **Shift+Tab**, or **Ctrl+1…9** |
| More items | Click the page arrows, scroll, or use **PageUp/PageDown** |
| Item options | Right-click a tile (or the **Menu** key) |
| Launcher options | Right-click the node |
| Sort into groups | **All shortcuts → Organize**, then drag icons onto a chip |
| Close | **Esc**, or click anywhere else |

If another program already owns Ctrl+Alt+Space, Orbit says so; choose a different shortcut in
**Settings → General**.

### Where things are stored

| What | Where |
|---|---|
| Collection, groups, settings | `%APPDATA%\Orbit\orbit.json` (+ `orbit.json.bak`) |
| Orbit's copies of your shortcuts, custom icons | `%APPDATA%\Orbit\links\`, `%APPDATA%\Orbit\icons\` |
| Icon cache | `%LOCALAPPDATA%\Orbit\icon-cache\` |
| Log | `%LOCALAPPDATA%\Orbit\orbit.log` (capped at 1 MB) |

**Settings → Data → Open folder** opens the data folder.

To uninstall the installed version, use *Settings → Apps*. It removes the program and the
*Launch at sign-in* entry but keeps your collection. To remove the portable version, quit Orbit,
turn off *Launch at sign-in* (or delete the `Orbit` value under
`HKCU\Software\Microsoft\Windows\CurrentVersion\Run`), and delete `orbit.exe`. In both cases,
delete the folders above to remove your data too.

### Command line

```text
orbit.exe                      start (or bring the running instance forward)
orbit.exe --settings           open Settings (in the running instance if there is one)
orbit.exe --add <paths...>     add items the same way as a drop
orbit.exe --preview out.png [--count N] [--view VIEW] [--size WxH] [--scale S]
          [--node-rel x,y] [--dir up|down|left|right] [--bg image.png]
```

`VIEW` is one of `fan` (default), `recent`, `grid`, `edit`, `search=<text>`, `menu`, `rename`, `category`,
`nodemenu`, `toast`, `idle`, or `settings=<general|desktop|groups|usage|data>[:focus]`.

`--preview` renders a screen to a PNG without touching the desktop. It is how the screenshots
above were made, and the fastest way to check a visual change.

Environment variables:

- `ORBIT_CONFIG_DIR=<dir>` uses a separate collection (and a separate single-instance lock), which
  is handy for experiments.
- `ORBIT_PERF=1` logs animation frame timings and the time from opening to the first presented frame.

---

## How it is built

```text
src/
  main.rs          entry point: logging, single instance, --add/--settings/--preview
  app.rs           Win32 glue: message loop, window, tray, hotkey, settings window, wiring
  actions.rs       launch + usage counting
  anim.rs          easing curves and animation timings
  model/           pure data + rules (no Win32), fully unit-tested
    item.rs          Item, Target (shortcut / URL / path), groups
    store.rs         load/save (atomic, .bak), add/dedupe, groups, undo, import/export, migration
    ranking.rs       Frequent and Recent, pinning, freeze
    classify.rs      automatic Games / Apps / Files assignment
    search.rs        exact names, word initials and fuzzy search
    dedupe.rs        "is this the same target?" key
    health.rs        Check shortcuts: missing copies and destinations, restore and locate
    settings.rs      all preferences and their defaults
  layout/          pure geometry
    fan.rs           the arc solver (direction, tile count, size, rotation)
    grid.rs          All-shortcuts panel and its placement next to the node
    placement.rs     node position per monitor, DPI changes
  ui/              what you see, still Win32-free
    scene.rs         the launcher state machine: open/close, paging, menus, grid, edit mode, idle
    draw.rs          Direct2D painting of the launcher
    settings_view.rs settings tabs, rows, hit-testing, usage stats
    settings_draw.rs settings painting
    preview.rs       the --preview renderer
  platform/        everything that talks to Windows
    gfx.rs           D3D11/D2D/DirectWrite device, text, bitmaps
    window.rs        layered DirectComposition host window
    icons.rs         background icon extraction + PNG cache
    shortcut.rs      reading .lnk / .url files
    dragdrop.rs      OLE drop target (always LINK/COPY, never MOVE)
    desktop.rs       restore-to-desktop
    saver.rs         background writer, so a slow disk never stalls the UI
    accessibility.rs UI Automation for the node, search field and results (AccessKit)
    tray.rs, system.rs, launch.rs, inbox.rs
tests/             integration tests (store I/O, shortcuts, drag & drop, launching, device loss,
                   backdrop, accessibility)
installer/
  orbit.iss        Inno Setup script for the per-user installer
.github/workflows/
  build.yml        CI build and test; a version tag publishes a release
docs/
  spec.md          the original product spec
  verification.md  how each requirement was verified, plus known limitations
  reference.png    the visual reference the design follows
```

Two design rules make Orbit easy to change safely:

1. **The model, layout and scene are pure Rust.** They take plain data plus a millisecond clock
   and return what to draw, so almost all behaviour is covered by fast unit tests. Win32 code
   lives only in `platform/` and `app.rs`.
2. **Nothing re-renders unless something moves.** The app renders frames only while an
   animation runs, then sleeps in `MsgWaitForMultipleObjectsEx`.

## Modifying Orbit

Build, test and lint:

```powershell
cargo test                                  # ~195 unit + integration tests
cargo clippy --all-targets -- -D warnings   # must be clean
cargo fmt
```

To check a visual change, render it with `--preview` instead of restarting Orbit:

```powershell
cargo build --release
.\target\release\orbit.exe --preview out.png --view grid
```

GitHub Actions runs the formatter, Clippy, the unit tests and the tests that don't need a
desktop (`store_io`, `shortcut_parse`). The other integration tests drive real windows, drag and
drop and launching, so run the full `cargo test` locally before pushing.

### Making a release

1. Bump `version` in `Cargo.toml`, then run `cargo build` so `Cargo.lock` follows, and commit.
2. Tag and push: `git tag v0.2.0 && git push origin main v0.2.0`.
3. The `Build` workflow checks that the tag matches `Cargo.toml`, builds the installer and the
   portable zip, and publishes them as a GitHub release with generated notes.

To build the installer locally, install [Inno Setup 6](https://jrsoftware.org/isinfo.php) and
run `ISCC.exe /DAppVersion=0.1.0 installer\orbit.iss` after `cargo build --release`. The setup
file lands in `target\installer\`.

### Common tweaks

| I want to change… | Look at |
|---|---|
| Colours (accent, tiles, text) | constants at the top of `src/ui/draw.rs` (`ACCENT`, `TILE_TOP`, …) and `src/ui/settings_draw.rs` |
| Tile size, number of tiles, emphasis of the centre | `src/layout/fan.rs`: `MAX_TILES`, `EMPHASIS`, `PREFERRED_REACH`; base/min tile size in `FanInput::default()` |
| Which way the fan prefers to open | `auto_directions()` and `ACCEPT_SHARE` in `src/layout/fan.rs` |
| Animation speed | `OPEN_MS`, `CLOSE_MS`, `HOVER_MS`, … in `src/anim.rs` |
| Long-press time, toast timings | `LONG_PRESS_MS`, `TOAST_*` in `src/ui/scene.rs` |
| Default settings (hotkey, idle delay, opacity…) | `impl Default for Settings` in `src/model/settings.rs` |
| Default groups | `impl Default for Collection` in `src/model/store.rs` |
| What counts as a game / app / file | the lists and `classify()` in `src/model/classify.rs` |
| All-shortcuts grid size | `CELL`, `MAX_COLUMNS`, `MAX_PANEL_H` in `src/layout/grid.rs` |

### Adding a setting

1. Add the field and its default to `Settings` in `src/model/settings.rs` (it is `#[serde(default)]`,
   so old config files keep loading). Clamp it in `sanitize()` in `store.rs` if it has a range.
2. Add a row to the right tab in `pages()` in `src/ui/settings_view.rs`, using `Kind::Toggle`,
   `Kind::Stepper` or `Kind::Choice` with a new `Field`. Then handle the field in `toggle()`,
   `step()` or `cycle()`, and in `value_text()` / `toggle_value()`.
3. Apply it in `app.rs`, usually in `apply_env()` or `apply_system_settings()`, which run after
   every settings change.
4. Add a test next to the existing ones in `settings_view.rs`.

### Adding an item action (right-click menu)

1. Add a variant to `Command` in `src/ui/scene.rs` and an entry in `open_menu()`.
2. Handle it in `App::command()` in `src/app.rs`.
3. Cover the menu entry with a scene test (see `item_menu_offers_restore_to_desktop`).

### Ground rules the code follows

- Orbit never modifies or deletes the user's original files. It only works on its own copies under
  `%APPDATA%\Orbit`, and paths read from config or backups are sanitised before use.
- No administrator rights and no HKLM writes.
- Every visible change comes with a test or a `--preview` render.

## Known limitations

- The launcher exposes its button, search field and visible results to Windows UI Automation.
  Custom menus and Settings still lack screen-reader support.
- Long names are shortened on tiles. The full name, group and launch count show on hover.
- In tight corners the fan becomes a rotated column rather than a dedicated quarter-arc layout.
- Windows has no public "drag started" event, so a hidden node is revealed during a drag by a
  1-second check. A very quick drag may not reveal it.
- More in [`docs/verification.md`](docs/verification.md).

## License

[MIT](LICENSE) © Vladimir Strycek
