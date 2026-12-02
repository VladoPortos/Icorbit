//! Collection persistence: atomic saves with a `.bak`, corruption recovery, export/import.

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::io::{self, Write};
use std::path::{Component, Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, bail};
use base64::Engine;
use base64::engine::general_purpose::STANDARD as B64;
use serde::{Deserialize, Serialize};
use tempfile::{Builder, NamedTempFile, TempPath};

use super::dedupe::dedupe_key;
use super::item::{Group, GroupId, Item, ItemId, NewItem, Target, Usage};
use super::settings::Settings;

pub const SCHEMA: u32 = 1;
const MAIN: &str = "orbit.json";
const BAK: &str = "orbit.json.bak";
const PRE_IMPORT: &str = "orbit.json.pre-import";
const SESSION_BAK: &str = "orbit.json.session.bak";
const TMP: &str = "orbit.json.tmp";
const LINKS: &str = "links";
const ICONS: &str = "icons";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Collection {
    pub schema: u32,
    pub items: Vec<Item>,
    pub groups: Vec<Group>,
    #[serde(default)]
    pub settings: Settings,
    #[serde(default)]
    pub frozen_order: Option<Vec<ItemId>>,
    pub next_id: u64,
}

impl Default for Collection {
    fn default() -> Self {
        let g = |id: &str, label: &str| Group {
            id: GroupId::new(id),
            label: label.into(),
            builtin: true,
        };
        Self {
            schema: SCHEMA,
            items: Vec::new(),
            groups: vec![
                g(GroupId::GAMES, "Games"),
                g(GroupId::APPS, "Apps"),
                g(GroupId::FILES, "Files"),
            ],
            settings: Settings::default(),
            frozen_order: None,
            next_id: 1,
        }
    }
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct AddReport {
    pub added: Vec<ItemId>,
    /// Names of items skipped because they are already present (or repeated in the batch).
    pub duplicates: Vec<String>,
    /// Items that could not be added, with the reason.
    pub failed: Vec<(String, String)>,
}

/// A removed entry kept in memory so the removal can be undone.
#[derive(Debug, Clone)]
pub struct Removed {
    pub item: Item,
    index: usize,
    frozen_index: Option<usize>,
    /// Orbit's managed files (shortcut copy, custom icon) as they were.
    files: Vec<(PathBuf, Vec<u8>)>,
}

#[derive(Serialize, Deserialize)]
struct ExportFile {
    orbit_export: u32,
    collection: Collection,
    files: BTreeMap<String, String>,
}

pub struct Store {
    pub dir: PathBuf,
    pub collection: Collection,
    /// Something the user should know about how the collection was loaded (recovered, repaired,
    /// unreadable); shown once at startup.
    pub notice: Option<String>,
    /// Why saving is refused, when the file on disk exists but could not be read.
    blocked: Option<String>,
}

fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

pub(super) fn is_safe_rel(p: &Path) -> bool {
    safe_rel(&p.to_string_lossy()).is_some()
}

/// Repairs a loaded or imported collection so it can never point Orbit's own file operations
/// outside its directory: managed paths must live under `links/` or `icons/`, ids are unique,
/// `next_id` is past every id and settings are within their ranges.
fn sanitize(c: &mut Collection) {
    let mut seen = HashSet::new();
    c.items.retain(|i| seen.insert(i.id));
    for it in &mut c.items {
        match &mut it.target {
            Target::Shortcut {
                managed_path,
                original_path,
                resolved,
                ..
            } if !is_safe_rel(managed_path) => {
                log::warn!(
                    "item {:?}: unsafe managed path, using its target directly",
                    it.id
                );
                let path = resolved.clone().unwrap_or_else(|| original_path.clone());
                it.target = Target::Path { path };
            }
            Target::Url { managed_path, .. }
                if managed_path.as_ref().is_some_and(|m| !is_safe_rel(m)) =>
            {
                *managed_path = None;
            }
            _ => {}
        }
        if it.custom_icon.as_ref().is_some_and(|p| !is_safe_rel(p)) {
            it.custom_icon = None;
        }
    }
    let max_id = c.items.iter().map(|i| i.id.0).max().unwrap_or(0);
    c.next_id = c.next_id.max(max_id + 1);
    let s = &mut c.settings;
    s.idle_secs = s.idle_secs.clamp(5, 120);
    s.frequent_limit = s.frequent_limit.clamp(3, 20);
    s.idle_opacity = s.idle_opacity.min(crate::model::settings::IDLE_OPACITY_MAX);
    migrate_groups(c);
    // Items may only reference groups that exist.
    let ids: HashSet<GroupId> = c.groups.iter().map(|g| g.id.clone()).collect();
    for it in &mut c.items {
        if it.group.as_ref().is_some_and(|g| !ids.contains(g)) {
            it.group = None;
        }
    }
}

/// The builtin "Create" group became "Apps" (every program that isn't a game). Collections that
/// still have it are converted once: the group is renamed (unless the user renamed it), and
/// unsorted items are classified again, so programs land in Apps.
fn migrate_groups(c: &mut Collection) {
    let has = |c: &Collection, id: &str| c.groups.iter().any(|g| g.id.0 == id);
    if !has(c, GroupId::LEGACY_CREATE) || has(c, GroupId::APPS) {
        return;
    }
    let legacy = GroupId::new(GroupId::LEGACY_CREATE);
    let apps = GroupId::new(GroupId::APPS);
    for g in c.groups.iter_mut().filter(|g| g.id == legacy) {
        g.id = apps.clone();
        if g.label == "Create" {
            g.label = "Apps".into();
        }
    }
    let files = GroupId::new(GroupId::FILES);
    for it in &mut c.items {
        let meta = meta_of(&it.target);
        if it.group.as_ref() == Some(&legacy) {
            it.group = Some(apps.clone());
        } else if it.group.is_none() || (it.group.as_ref() == Some(&files) && meta.app_link) {
            // Unsorted items, and Store apps the old rules filed under Files (their shortcuts
            // open explorer.exe).
            it.group = super::classify::classify(&meta);
        }
    }
}

/// Classification facts recoverable from a stored target (no file-version info).
fn meta_of(t: &Target) -> super::item::TargetMeta {
    use super::item::TargetMeta;
    match t {
        Target::Shortcut { resolved, args, .. } => {
            TargetMeta::for_shortcut(resolved.as_deref(), args)
        }
        Target::Path { path } => TargetMeta {
            is_dir: path.metadata().ok().map(|m| m.is_dir()),
            path: Some(path.clone()),
            ..TargetMeta::default()
        },
        Target::Url { url, .. } => TargetMeta {
            url: Some(url.clone()),
            ..TargetMeta::default()
        },
    }
}

/// Parses a stored collection. The second value counts entries (items, groups, settings) that
/// were invalid and had to be dropped or reset: one bad value must not cost the whole
/// collection.
fn parse_collection(bytes: &[u8]) -> anyhow::Result<(Collection, usize)> {
    // Editors such as Notepad may prepend a UTF-8 byte-order mark.
    let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    let v: serde_json::Value = serde_json::from_slice(bytes).context("invalid JSON")?;
    let schema = v.get("schema").and_then(|s| s.as_u64()).unwrap_or(0);
    if schema != u64::from(SCHEMA) {
        bail!("unsupported schema {schema}");
    }
    match serde_json::from_value::<Collection>(v.clone()) {
        Ok(c) => Ok((c, 0)),
        Err(e) => repair_collection(&v).with_context(|| format!("unusable collection ({e})")),
    }
}

/// Salvages what is valid from a collection that does not deserialise as a whole.
fn repair_collection(v: &serde_json::Value) -> anyhow::Result<(Collection, usize)> {
    use serde_json::{Value, from_value};
    let obj = v.as_object().context("not an object")?;
    let mut dropped = 0;
    let mut list = |key: &str| -> anyhow::Result<Vec<Value>> {
        match obj.get(key) {
            Some(Value::Array(a)) => Ok(a.clone()),
            Some(_) => bail!("{key} is not a list"),
            None => {
                dropped += 1;
                Ok(Vec::new())
            }
        }
    };
    let (raw_items, raw_groups) = (list("items")?, list("groups")?);
    let mut items: Vec<Item> = Vec::with_capacity(raw_items.len());
    for it in raw_items {
        match from_value(it) {
            Ok(i) => items.push(i),
            Err(_) => dropped += 1,
        }
    }
    let mut groups: Vec<Group> = Vec::with_capacity(raw_groups.len());
    for g in raw_groups {
        match from_value(g) {
            Ok(g) => groups.push(g),
            Err(_) => dropped += 1,
        }
    }
    if groups.is_empty() {
        groups = Collection::default().groups;
    }
    // Settings: keep every field that is valid on its own, default the rest.
    let settings = match obj.get("settings") {
        None => Settings::default(),
        Some(s) => from_value::<Settings>(s.clone()).unwrap_or_else(|_| {
            let mut good = serde_json::Map::new();
            for (k, val) in s.as_object().into_iter().flatten() {
                let mut trial = good.clone();
                trial.insert(k.clone(), val.clone());
                if from_value::<Settings>(Value::Object(trial.clone())).is_ok() {
                    good = trial;
                } else {
                    dropped += 1;
                }
            }
            from_value(Value::Object(good)).unwrap_or_default()
        }),
    };
    let frozen_order = obj
        .get("frozen_order")
        .and_then(|f| from_value(f.clone()).ok())
        .flatten();
    Ok((
        Collection {
            schema: SCHEMA,
            items,
            groups,
            settings,
            frozen_order,
            // `sanitize` moves this past every id in use.
            next_id: obj.get("next_id").and_then(Value::as_u64).unwrap_or(1),
        },
        dropped.max(1),
    ))
}

/// Reads a file that may be briefly locked by a virus scanner, backup or sync tool. `None` when
/// it does not exist.
fn read_patiently(path: &Path) -> std::io::Result<Option<Vec<u8>>> {
    let mut last = None;
    for attempt in 0..5 {
        if attempt > 0 {
            std::thread::sleep(std::time::Duration::from_millis(120));
        }
        match fs::read(path) {
            Ok(b) => return Ok(Some(b)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => last = Some(e),
        }
    }
    Err(last.unwrap_or_else(|| std::io::Error::other("unreadable")))
}

/// Only plain relative paths under `links/` or `icons/` are accepted from import files.
fn safe_rel(rel: &str) -> Option<PathBuf> {
    let p = PathBuf::from(rel);
    let mut comps = p.components();
    let first = comps.next()?;
    let ok_root = matches!(first, Component::Normal(c) if c == LINKS || c == ICONS);
    let Component::Normal(file) = comps.next()? else {
        return None;
    };
    let file = file.to_str()?;
    // Windows device names and NTFS streams can address something other than a plain file.
    let stem = file.split('.').next()?.trim_end().to_ascii_uppercase();
    let device = matches!(
        stem.as_str(),
        "CON" | "NUL" | "AUX" | "PRN" | "CONIN$" | "CONOUT$"
    ) || ["COM", "LPT"].iter().any(|prefix| {
        stem.strip_prefix(prefix).is_some_and(|n| {
            n.len() == 1 && n.as_bytes()[0].is_ascii_digit() || matches!(n, "¹" | "²" | "³")
        })
    });
    let rest_ok = comps.next().is_none()
        && !device
        && !file.ends_with([' ', '.'])
        && !file
            .chars()
            .any(|c| c.is_control() || "<>:\"|?*".contains(c));
    (ok_root && rest_ok).then_some(p)
}

/// Creates a new, normally attributed file. Existing assets can still belong to a backup or
/// an earlier snapshot. The path guard removes this file if any later operation fails.
fn stage_asset(dir: &Path, preferred: &Path, fresh_name: bool) -> anyhow::Result<NamedTempFile> {
    let dest = dir.join(preferred);
    let parent = dest.parent().context("missing asset directory")?;
    fs::create_dir_all(parent)?;
    if !fresh_name {
        match fs::File::create_new(&dest) {
            Ok(file) => {
                return Ok(NamedTempFile::from_parts(
                    file,
                    TempPath::try_from_path(dest)?,
                ));
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e.into()),
        }
    }
    let suffix = preferred
        .extension()
        .map(|ext| format!(".{}", ext.to_string_lossy()))
        .unwrap_or_default();
    Ok(Builder::new()
        .prefix("asset-")
        .suffix(&suffix)
        .make_in(parent, |p| fs::File::create_new(p))?)
}

#[cfg(windows)]
fn replace_atomic(main: &Path, tmp: &Path, bak: &Path) -> anyhow::Result<()> {
    use windows::Win32::Storage::FileSystem::{
        MOVEFILE_WRITE_THROUGH, MoveFileExW, REPLACE_FILE_FLAGS, ReplaceFileW,
    };
    use windows::core::HSTRING;
    let (m, t, b) = (HSTRING::from(main), HSTRING::from(tmp), HSTRING::from(bak));
    // SAFETY: plain Win32 calls with valid, NUL-terminated wide strings.
    unsafe {
        if main.try_exists()? {
            ReplaceFileW(&m, &t, &b, REPLACE_FILE_FLAGS(0), None, None).context("ReplaceFileW")?;
        } else {
            MoveFileExW(&t, &m, MOVEFILE_WRITE_THROUGH).context("MoveFileExW")?;
        }
    }
    Ok(())
}

impl Store {
    /// Opens the store in `dir`. Never fails: falls back to `.bak`, then to defaults. A corrupt
    /// or unsupported main file is renamed to `orbit.json.corrupt-<ts>`, never deleted.
    pub fn open(dir: &Path) -> Store {
        let _ = fs::create_dir_all(dir);
        let main = dir.join(MAIN);
        let (mut notice, mut blocked) = (None, None);
        let keep_copy = |rename: bool| {
            let kept = dir.join(format!("{MAIN}.corrupt-{}", now_secs()));
            let r = if rename {
                fs::rename(&main, &kept)
            } else {
                fs::copy(&main, &kept).map(|_| ())
            };
            if let Err(e) = r {
                log::error!("could not keep the damaged config aside: {e}");
            }
            kept
        };
        let mut damaged = false;
        let collection = match read_patiently(&main) {
            Ok(None) => None,
            Ok(Some(bytes)) => match parse_collection(&bytes) {
                Ok((c, 0)) => {
                    // `.bak` is replaced by every save, so it cannot undo a mistake made
                    // earlier in this session; this copy can.
                    if let Err(e) = fs::write(dir.join(SESSION_BAK), &bytes) {
                        log::warn!("session backup: {e}");
                    }
                    Some(c)
                }
                Ok((c, dropped)) => {
                    let kept = keep_copy(false);
                    log::warn!(
                        "{}: {dropped} invalid entries reset; original kept as {}",
                        main.display(),
                        kept.display()
                    );
                    notice = Some(format!(
                        "{dropped} invalid entr{} in orbit.json reset · original kept beside it",
                        if dropped == 1 { "y was" } else { "ies were" }
                    ));
                    Some(c)
                }
                Err(e) => {
                    log::warn!(
                        "{} unreadable ({e:#}); keeping it and trying backup",
                        main.display()
                    );
                    keep_copy(true);
                    damaged = true;
                    None
                }
            },
            Err(e) => {
                // Still there but unreadable (locked, no access): whatever is shown instead
                // must never be written over it.
                log::error!("{} could not be read: {e}", main.display());
                blocked = Some(format!("orbit.json could not be read ({e})"));
                notice = Some(
                    "Couldn't read your shortcuts file · changes won't be saved · restart Orbit"
                        .to_string(),
                );
                None
            }
        }
        .or_else(|| {
            [BAK, PRE_IMPORT].iter().find_map(|name| {
                let bak = fs::read(dir.join(name)).ok()?;
                match parse_collection(&bak) {
                    Ok((c, _)) => {
                        log::info!("restored collection from {name}");
                        if damaged {
                            notice = Some(
                                "Shortcuts file was damaged · restored the previous version"
                                    .to_string(),
                            );
                        }
                        Some(c)
                    }
                    Err(e) => {
                        log::warn!("{name} unreadable: {e:#}");
                        None
                    }
                }
            })
        });
        if collection.is_none() && damaged {
            notice = Some(
                "Shortcuts file was unusable · started empty · it is kept as orbit.json.corrupt"
                    .to_string(),
            );
        }
        let mut collection = collection.unwrap_or_default();
        sanitize(&mut collection);
        Store {
            dir: dir.to_path_buf(),
            collection,
            notice,
            blocked,
        }
    }

    /// The collection as it would be written. Fails while saving is blocked because the file
    /// on disk could not be read at startup.
    pub fn snapshot(&self) -> anyhow::Result<Vec<u8>> {
        self.ensure_writable()?;
        Ok(serde_json::to_vec_pretty(&self.collection)?)
    }

    /// Protects the config and its managed assets if startup could only read a fallback.
    pub fn ensure_writable(&self) -> anyhow::Result<()> {
        if let Some(why) = &self.blocked {
            bail!("{why}; not overwriting it");
        }
        Ok(())
    }

    /// Writes a snapshot atomically: temp file, flush to disk, then replace (old → `.bak`).
    pub fn write_snapshot(dir: &Path, bytes: &[u8]) -> anyhow::Result<()> {
        Self::write_snapshot_with_backup(dir, bytes, BAK)
    }

    fn write_snapshot_with_backup(dir: &Path, bytes: &[u8], backup: &str) -> anyhow::Result<()> {
        fs::create_dir_all(dir)?;
        let tmp = dir.join(TMP);
        {
            let mut f = fs::File::create(&tmp).context("create temp config")?;
            f.write_all(bytes)?;
            f.sync_all()?;
        }
        replace_atomic(&dir.join(MAIN), &tmp, &dir.join(backup))
    }

    /// Writes the collection atomically (see `write_snapshot`).
    pub fn save(&self) -> anyhow::Result<()> {
        Self::write_snapshot(&self.dir, &self.snapshot()?)
    }

    /// Absolute path of a store-relative path.
    pub fn abs(&self, rel: &Path) -> PathBuf {
        self.dir.join(rel)
    }

    pub fn item(&self, id: ItemId) -> Option<&Item> {
        self.collection.items.iter().find(|i| i.id == id)
    }

    pub fn item_mut(&mut self, id: ItemId) -> Option<&mut Item> {
        self.collection.items.iter_mut().find(|i| i.id == id)
    }

    /// Copies a dropped shortcut/url file into `links/<id>.<ext>`; the original is only read.
    fn managed_copy(
        &self,
        id: ItemId,
        original: &Path,
        bytes: Option<&[u8]>,
    ) -> anyhow::Result<PathBuf> {
        let ext = original
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("lnk")
            .to_lowercase();
        let rel = PathBuf::from(LINKS).join(format!("{}.{ext}", id.0));
        let mut staged = stage_asset(&self.dir, &rel, false)?;
        match bytes {
            Some(b) => staged.write_all(b).context("write managed copy")?,
            None => {
                io::copy(&mut fs::File::open(original)?, &mut staged)
                    .with_context(|| format!("copy {}", original.display()))?;
            }
        }
        let name = rel.with_file_name(staged.path().file_name().unwrap());
        staged.disable_cleanup(true);
        Ok(name)
    }

    pub fn add_batch(&mut self, batch: Vec<NewItem>) -> AddReport {
        let mut report = AddReport::default();
        if let Err(error) = self.ensure_writable() {
            report.failed = batch
                .into_iter()
                .map(|item| (item.name, error.to_string()))
                .collect();
            return report;
        }
        let mut keys: HashSet<String> = self
            .collection
            .items
            .iter()
            .map(|i| dedupe_key(&i.target))
            .collect();
        for new in batch {
            let key = dedupe_key(&new.target);
            if keys.contains(&key) {
                report.duplicates.push(new.name);
                continue;
            }
            let id = ItemId(self.collection.next_id);
            let origin = match &new.target {
                Target::Shortcut { original_path, .. } => Some(original_path.clone()),
                Target::Url { managed_path, .. } => managed_path.clone(),
                Target::Path { path } => Some(path.clone()),
            };
            // A group the user has deleted is no longer a valid destination.
            let group = new
                .group
                .filter(|g| self.collection.groups.iter().any(|x| &x.id == g));
            let target = match new.target {
                Target::Shortcut {
                    original_path,
                    resolved,
                    args,
                    workdir,
                    ..
                } => match self.managed_copy(id, &original_path, new.managed_bytes.as_deref()) {
                    Ok(managed_path) => Target::Shortcut {
                        managed_path,
                        original_path,
                        resolved,
                        args,
                        workdir,
                    },
                    Err(e) => {
                        report.failed.push((new.name, format!("{e:#}")));
                        continue;
                    }
                },
                Target::Url {
                    managed_path: Some(orig),
                    url,
                } => match self.managed_copy(id, &orig, new.managed_bytes.as_deref()) {
                    Ok(m) => Target::Url {
                        managed_path: Some(m),
                        url,
                    },
                    Err(e) => {
                        report.failed.push((new.name, format!("{e:#}")));
                        continue;
                    }
                },
                other => other,
            };
            self.collection.next_id += 1;
            keys.insert(key);
            self.collection.items.push(Item {
                id,
                name: new.name,
                target,
                icon: new.icon,
                custom_icon: None,
                group,
                pinned_slot: None,
                usage: Usage::default(),
                added_seq: id.0,
                origin,
                path_is_dir: new.meta.is_dir,
                missing: false,
            });
            report.added.push(id);
        }
        report
    }

    /// Store-managed files of an item (never the user's target or original shortcut).
    fn managed_files(item: &Item) -> impl Iterator<Item = &PathBuf> {
        let link = match &item.target {
            Target::Shortcut { managed_path, .. } => Some(managed_path),
            Target::Url { managed_path, .. } => managed_path.as_ref(),
            _ => None,
        };
        link.into_iter().chain(item.custom_icon.as_ref())
    }

    /// Removes an entry from Orbit. Deletes only Orbit's own managed copies.
    pub fn remove(&mut self, id: ItemId) -> Option<Item> {
        self.ensure_writable().ok()?;
        let idx = self.collection.items.iter().position(|i| i.id == id)?;
        let item = self.collection.items.remove(idx);
        for rel in Self::managed_files(&item) {
            self.remove_managed(rel);
        }
        if let Some(order) = &mut self.collection.frozen_order {
            order.retain(|&x| x != id);
        }
        Some(item)
    }

    /// Removes an entry but keeps what is needed to put it back exactly (see `restore`).
    pub fn remove_undoable(&mut self, id: ItemId) -> Option<Removed> {
        self.ensure_writable().ok()?;
        let index = self.collection.items.iter().position(|i| i.id == id)?;
        let frozen_index = self
            .collection
            .frozen_order
            .as_ref()
            .and_then(|o| o.iter().position(|&x| x == id));
        let files = self
            .item(id)
            .into_iter()
            .flat_map(Self::managed_files)
            .filter(|p| is_safe_rel(p))
            .filter_map(|rel| fs::read(self.abs(rel)).ok().map(|b| (rel.clone(), b)))
            .collect();
        let item = self.remove(id)?;
        Some(Removed {
            item,
            index,
            frozen_index,
            files,
        })
    }

    /// Puts back an entry removed with `remove_undoable` (same id, position, files, usage).
    pub fn restore(&mut self, r: Removed) -> anyhow::Result<()> {
        self.ensure_writable()?;
        if self.item(r.item.id).is_some() {
            bail!("{} is already in Orbit", r.item.name);
        }
        for (rel, bytes) in &r.files {
            // Only Orbit's own folders, as checked when the entry was removed.
            if is_safe_rel(rel) {
                if let Some(parent) = self.abs(rel).parent() {
                    fs::create_dir_all(parent)?;
                }
                fs::write(self.abs(rel), bytes)?;
            }
        }
        let id = r.item.id;
        let index = r.index.min(self.collection.items.len());
        let mut item = r.item;
        // Its group may have been deleted since it was removed.
        if let Some(g) = &item.group
            && !self.collection.groups.iter().any(|x| &x.id == g)
        {
            item.group = None;
        }
        self.collection.items.insert(index, item);
        if let (Some(order), Some(i)) = (&mut self.collection.frozen_order, r.frozen_index) {
            order.insert(i.min(order.len()), id);
        }
        Ok(())
    }

    /// Renames an entry; blank names are rejected.
    pub fn rename(&mut self, id: ItemId, name: &str) -> bool {
        let name = name.trim();
        match self.item_mut(id) {
            Some(it) if !name.is_empty() => {
                it.name = name.to_string();
                true
            }
            _ => false,
        }
    }

    /// Assigns a group (`None` = shown only in All shortcuts).
    pub fn set_group(&mut self, id: ItemId, group: Option<GroupId>) {
        let valid = group
            .as_ref()
            .is_none_or(|g| self.collection.groups.iter().any(|x| &x.id == g));
        if valid && let Some(it) = self.item_mut(id) {
            it.group = group;
        }
    }

    /// Creates a user group; `None` if the label is blank or already used.
    pub fn create_group(&mut self, label: &str) -> Option<GroupId> {
        let label = label.trim();
        if label.is_empty()
            || self
                .collection
                .groups
                .iter()
                .any(|g| g.label.eq_ignore_ascii_case(label))
        {
            return None;
        }
        let base: String = label
            .to_lowercase()
            .chars()
            .map(|c| if c.is_alphanumeric() { c } else { '-' })
            .collect();
        let mut id = format!("user-{base}");
        let mut n = 2;
        while self.collection.groups.iter().any(|g| g.id.0 == id) {
            id = format!("user-{base}-{n}");
            n += 1;
        }
        let gid = GroupId(id);
        self.collection.groups.push(Group {
            id: gid.clone(),
            label: label.to_string(),
            builtin: false,
        });
        Some(gid)
    }

    pub fn rename_group(&mut self, g: &GroupId, label: &str) -> bool {
        let label = label.trim();
        if label.is_empty()
            || self
                .collection
                .groups
                .iter()
                .any(|x| &x.id != g && x.label.eq_ignore_ascii_case(label))
        {
            return false;
        }
        match self.collection.groups.iter_mut().find(|x| &x.id == g) {
            Some(x) => {
                x.label = label.to_string();
                true
            }
            None => false,
        }
    }

    /// Deletes a group; its items fall back to "All shortcuts" only.
    pub fn delete_group(&mut self, g: &GroupId) -> bool {
        let before = self.collection.groups.len();
        self.collection.groups.retain(|x| &x.id != g);
        for it in &mut self.collection.items {
            if it.group.as_ref() == Some(g) {
                it.group = None;
            }
        }
        self.collection.groups.len() != before
    }

    /// Pins an item into the lowest free Frequent slot.
    pub fn pin(&mut self, id: ItemId) {
        if self.item(id).is_none_or(|i| i.pinned_slot.is_some()) {
            return;
        }
        let used: HashSet<u8> = self
            .collection
            .items
            .iter()
            .filter_map(|i| i.pinned_slot)
            .collect();
        let slot = (0..=u8::MAX).find(|s| !used.contains(s)).unwrap_or(u8::MAX);
        if let Some(it) = self.item_mut(id) {
            it.pinned_slot = Some(slot);
        }
    }

    pub fn unpin(&mut self, id: ItemId) {
        if let Some(it) = self.item_mut(id) {
            it.pinned_slot = None;
        }
    }

    /// Points a (missing) entry at a new file or folder, keeping its name, group and usage.
    pub fn relink(&mut self, id: ItemId, new_target: &Path) -> anyhow::Result<()> {
        self.ensure_writable()?;
        if !new_target.exists() {
            bail!("{} does not exist", new_target.display());
        }
        let item = self.item(id).context("no such item")?;
        let old_managed: Vec<PathBuf> = match &item.target {
            Target::Shortcut { managed_path, .. } => vec![managed_path.clone()],
            Target::Url {
                managed_path: Some(m),
                ..
            } => vec![m.clone()],
            _ => Vec::new(),
        };
        for rel in old_managed
            .iter()
            .filter(|p| safe_rel(&p.to_string_lossy()).is_some())
        {
            let _ = fs::remove_file(self.abs(rel));
        }
        let it = self.item_mut(id).context("no such item")?;
        it.path_is_dir = Some(new_target.is_dir());
        it.target = Target::Path {
            path: new_target.to_path_buf(),
        };
        if !matches!(it.icon, crate::model::item::IconSource::Location { .. }) {
            it.icon = crate::model::item::IconSource::Shell {
                path: new_target.to_path_buf(),
            };
        }
        it.missing = false;
        Ok(())
    }

    /// Copies `src` into `icons/<id>.<ext>` and uses it as the item's icon.
    pub fn set_custom_icon(&mut self, id: ItemId, src: &Path) -> anyhow::Result<()> {
        self.ensure_writable()?;
        let ext = src
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("png")
            .to_lowercase();
        let rel = PathBuf::from(ICONS).join(format!("{}.{ext}", id.0));
        let old = self.item(id).context("no such item")?.custom_icon.clone();
        let mut staged = stage_asset(&self.dir, &rel, false)?;
        io::copy(&mut fs::File::open(src)?, &mut staged)
            .with_context(|| format!("copy {}", src.display()))?;
        let rel = rel.with_file_name(staged.path().file_name().unwrap());
        staged.disable_cleanup(true);
        if let Some(old) = old {
            self.remove_managed(&old);
        }
        self.item_mut(id).context("no such item")?.custom_icon = Some(rel);
        Ok(())
    }

    pub fn clear_custom_icon(&mut self, id: ItemId) {
        if self.ensure_writable().is_err() {
            return;
        }
        if let Some(rel) = self.item_mut(id).and_then(|i| i.custom_icon.take()) {
            self.remove_managed(&rel);
        }
    }

    /// Deletes a store-managed file; anything outside `links/` or `icons/` is never touched.
    fn remove_managed(&self, rel: &Path) {
        if safe_rel(&rel.to_string_lossy()).is_some() {
            let _ = fs::remove_file(self.abs(rel));
        }
    }

    /// Writes a single-file backup containing the collection and all managed files.
    pub fn export(&self, path: &Path) -> anyhow::Result<()> {
        let mut files = BTreeMap::new();
        for item in &self.collection.items {
            for rel in Self::managed_files(item) {
                if !is_safe_rel(rel) {
                    bail!("unsafe managed path: {}", rel.display());
                }
                let bytes = fs::read(self.abs(rel)).with_context(|| {
                    format!("could not read {} for {}", rel.display(), item.name)
                })?;
                files.insert(rel.to_string_lossy().replace('\\', "/"), B64.encode(bytes));
            }
        }
        let out = ExportFile {
            orbit_export: 1,
            collection: self.collection.clone(),
            files,
        };
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let mut staged = NamedTempFile::new_in(parent).context("create temporary export")?;
        serde_json::to_writer_pretty(staged.as_file_mut(), &out).context("write export")?;
        staged.as_file().sync_all().context("flush export")?;
        staged.persist(path).context("replace export")?;
        Ok(())
    }

    /// Replaces the current collection with a backup. The current config is kept as
    /// `orbit.json.pre-import`.
    pub fn import(&mut self, path: &Path) -> anyhow::Result<()> {
        self.ensure_writable()?;
        let mut data: ExportFile = serde_json::from_slice(&fs::read(path).context("read backup")?)
            .context("not an Orbit backup")?;
        if data.orbit_export != 1 || data.collection.schema != SCHEMA {
            bail!("unsupported backup version");
        }
        let mut decoded = BTreeMap::new();
        for (rel, b64) in data.files {
            let rel = safe_rel(&rel).with_context(|| format!("unsafe path in backup: {rel}"))?;
            if decoded
                .insert(rel, B64.decode(b64).context("bad file data in backup")?)
                .is_some()
            {
                bail!("duplicate file in backup");
            }
        }
        let required: HashSet<_> = data
            .collection
            .items
            .iter()
            .flat_map(Self::managed_files)
            .collect();
        for rel in &required {
            if !decoded.contains_key(*rel) {
                bail!("backup is missing managed file {}", rel.display());
            }
        }
        if required.len() != decoded.len() {
            bail!("backup contains unreferenced managed files");
        }
        if data.collection.items.iter().any(|it| it.id.0 == u64::MAX)
            || data.collection.next_id == u64::MAX
        {
            bail!("backup has exhausted item IDs");
        }
        sanitize(&mut data.collection);

        // Fresh names keep the live, backup and pre-import snapshots usable at every point,
        // including a process exit between asset writes and replacing the config.
        let fresh_names = !self.collection.items.is_empty() || self.dir.join(MAIN).try_exists()?;
        let mut staged = Vec::new();
        let mut names = BTreeMap::new();
        for (rel, bytes) in decoded {
            let mut asset = stage_asset(&self.dir, &rel, fresh_names)
                .with_context(|| format!("stage {}", rel.display()))?;
            asset.write_all(&bytes)?;
            asset.as_file().sync_all()?;
            let name = rel.with_file_name(asset.path().file_name().unwrap());
            names.insert(rel, name);
            staged.push(asset.into_temp_path());
        }
        for it in &mut data.collection.items {
            let link = match &mut it.target {
                Target::Shortcut { managed_path, .. } => Some(managed_path),
                Target::Url { managed_path, .. } => managed_path.as_mut(),
                _ => None,
            };
            for rel in link.into_iter().chain(it.custom_icon.as_mut()) {
                *rel = names[rel].clone();
            }
        }
        Self::write_snapshot_with_backup(
            &self.dir,
            &serde_json::to_vec_pretty(&data.collection)?,
            PRE_IMPORT,
        )?;
        for mut asset in staged {
            asset.disable_cleanup(true);
        }
        self.collection = data.collection;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::safe_rel;

    #[test]
    fn safe_rel_rejects_traversal_and_absolute() {
        assert!(safe_rel("links/3.lnk").is_some());
        assert!(safe_rel("icons/3.png").is_some());
        assert!(safe_rel("../x").is_none());
        assert!(safe_rel("links/../../x").is_none());
        assert!(safe_rel("C:/Windows/x").is_none());
        assert!(safe_rel("links/a/b").is_none());
        assert!(safe_rel("other/x").is_none());
    }
}
