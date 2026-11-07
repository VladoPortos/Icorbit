//! Collection persistence: atomic saves with a `.bak`, corruption recovery, export/import.

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, bail};
use base64::Engine;
use base64::engine::general_purpose::STANDARD as B64;
use serde::{Deserialize, Serialize};

use super::dedupe::dedupe_key;
use super::item::{Group, GroupId, Item, ItemId, NewItem, Target, Usage};
use super::settings::Settings;

pub const SCHEMA: u32 = 1;
const MAIN: &str = "orbit.json";
const BAK: &str = "orbit.json.bak";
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
}

fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn is_safe_rel(p: &Path) -> bool {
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
            is_dir: path.is_dir(),
            path: Some(path.clone()),
            ..TargetMeta::default()
        },
        Target::Url { url, .. } => TargetMeta {
            url: Some(url.clone()),
            ..TargetMeta::default()
        },
    }
}

fn parse_collection(bytes: &[u8]) -> anyhow::Result<Collection> {
    // Editors such as Notepad may prepend a UTF-8 byte-order mark.
    let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    let v: serde_json::Value = serde_json::from_slice(bytes).context("invalid JSON")?;
    let schema = v.get("schema").and_then(|s| s.as_u64()).unwrap_or(0);
    if schema != u64::from(SCHEMA) {
        bail!("unsupported schema {schema}");
    }
    Ok(serde_json::from_value(v)?)
}

/// Only plain relative paths under `links/` or `icons/` are accepted from import files.
fn safe_rel(rel: &str) -> Option<PathBuf> {
    let p = PathBuf::from(rel);
    let mut comps = p.components();
    let first = comps.next()?;
    let ok_root = matches!(first, Component::Normal(c) if c == LINKS || c == ICONS);
    let rest_ok = comps.clone().count() == 1 && comps.all(|c| matches!(c, Component::Normal(_)));
    (ok_root && rest_ok).then_some(p)
}

#[cfg(windows)]
fn replace_atomic(main: &Path, tmp: &Path, bak: &Path) -> anyhow::Result<()> {
    use windows::Win32::Storage::FileSystem::{
        MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW, REPLACE_FILE_FLAGS,
        ReplaceFileW,
    };
    use windows::core::HSTRING;
    let (m, t, b) = (HSTRING::from(main), HSTRING::from(tmp), HSTRING::from(bak));
    // SAFETY: plain Win32 calls with valid, NUL-terminated wide strings.
    unsafe {
        if main.exists() {
            ReplaceFileW(&m, &t, &b, REPLACE_FILE_FLAGS(0), None, None).context("ReplaceFileW")?;
        } else {
            MoveFileExW(&t, &m, MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH)
                .context("MoveFileExW")?;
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
        let collection = match fs::read(&main) {
            Ok(bytes) => match parse_collection(&bytes) {
                Ok(c) => Some(c),
                Err(e) => {
                    log::warn!(
                        "{} unreadable ({e:#}); keeping it and trying backup",
                        main.display()
                    );
                    let kept = dir.join(format!("{MAIN}.corrupt-{}", now_secs()));
                    if let Err(e) = fs::rename(&main, &kept) {
                        log::error!("could not move corrupt config aside: {e}");
                    }
                    None
                }
            },
            Err(_) => None,
        }
        .or_else(|| {
            let bak = fs::read(dir.join(BAK)).ok()?;
            match parse_collection(&bak) {
                Ok(c) => {
                    log::info!("restored collection from backup");
                    Some(c)
                }
                Err(e) => {
                    log::warn!("backup unreadable: {e:#}");
                    None
                }
            }
        })
        .unwrap_or_default();
        let mut collection = collection;
        sanitize(&mut collection);
        Store {
            dir: dir.to_path_buf(),
            collection,
        }
    }

    /// Writes the collection atomically: temp file, flush to disk, then replace (old → `.bak`).
    pub fn save(&self) -> anyhow::Result<()> {
        fs::create_dir_all(&self.dir)?;
        let tmp = self.dir.join(TMP);
        {
            let mut f = fs::File::create(&tmp).context("create temp config")?;
            f.write_all(&serde_json::to_vec_pretty(&self.collection)?)?;
            f.sync_all()?;
        }
        replace_atomic(&self.dir.join(MAIN), &tmp, &self.dir.join(BAK))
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
        fs::create_dir_all(self.dir.join(LINKS))?;
        match bytes {
            Some(b) => fs::write(self.abs(&rel), b).context("write managed copy")?,
            None => {
                fs::copy(original, self.abs(&rel))
                    .with_context(|| format!("copy {}", original.display()))?;
            }
        }
        Ok(rel)
    }

    pub fn add_batch(&mut self, batch: Vec<NewItem>) -> AddReport {
        let mut report = AddReport::default();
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
                missing: false,
            });
            report.added.push(id);
        }
        report
    }

    /// Store-managed files of an item (never the user's target or original shortcut).
    fn managed_files(item: &Item) -> Vec<PathBuf> {
        let mut v = Vec::new();
        match &item.target {
            Target::Shortcut { managed_path, .. } => v.push(managed_path.clone()),
            Target::Url {
                managed_path: Some(m),
                ..
            } => v.push(m.clone()),
            _ => {}
        }
        v.extend(item.custom_icon.clone());
        v.into_iter()
            .filter(|p| safe_rel(&p.to_string_lossy()).is_some())
            .collect()
    }

    /// Removes an entry from Orbit. Deletes only Orbit's own managed copies.
    pub fn remove(&mut self, id: ItemId) -> Option<Item> {
        let idx = self.collection.items.iter().position(|i| i.id == id)?;
        let item = self.collection.items.remove(idx);
        for rel in Self::managed_files(&item) {
            let _ = fs::remove_file(self.abs(&rel));
        }
        if let Some(order) = &mut self.collection.frozen_order {
            order.retain(|&x| x != id);
        }
        Some(item)
    }

    /// Removes an entry but keeps what is needed to put it back exactly (see `restore`).
    pub fn remove_undoable(&mut self, id: ItemId) -> Option<Removed> {
        let index = self.collection.items.iter().position(|i| i.id == id)?;
        let frozen_index = self
            .collection
            .frozen_order
            .as_ref()
            .and_then(|o| o.iter().position(|&x| x == id));
        let files = self
            .item(id)
            .map(Self::managed_files)
            .unwrap_or_default()
            .into_iter()
            .filter_map(|rel| fs::read(self.abs(&rel)).ok().map(|b| (rel, b)))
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
        self.collection.items.insert(index, r.item);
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
        let ext = src
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("png")
            .to_lowercase();
        let rel = PathBuf::from(ICONS).join(format!("{}.{ext}", id.0));
        fs::create_dir_all(self.dir.join(ICONS))?;
        let old = self.item(id).context("no such item")?.custom_icon.clone();
        if let Some(old) = old.filter(|o| *o != rel) {
            self.remove_managed(&old);
        }
        fs::copy(src, self.abs(&rel)).with_context(|| format!("copy {}", src.display()))?;
        self.item_mut(id).context("no such item")?.custom_icon = Some(rel);
        Ok(())
    }

    pub fn clear_custom_icon(&mut self, id: ItemId) {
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
                if let Ok(bytes) = fs::read(self.abs(&rel)) {
                    files.insert(rel.to_string_lossy().replace('\\', "/"), B64.encode(bytes));
                }
            }
        }
        let out = ExportFile {
            orbit_export: 1,
            collection: self.collection.clone(),
            files,
        };
        fs::write(path, serde_json::to_vec_pretty(&out)?).context("write export")?;
        Ok(())
    }

    /// Replaces the current collection with a backup. The current config is kept as
    /// `orbit.json.pre-import`.
    pub fn import(&mut self, path: &Path) -> anyhow::Result<()> {
        let data: ExportFile = serde_json::from_slice(&fs::read(path).context("read backup")?)
            .context("not an Orbit backup")?;
        if data.orbit_export != 1 || data.collection.schema != SCHEMA {
            bail!("unsupported backup version");
        }
        let mut decoded = Vec::new();
        for (rel, b64) in &data.files {
            let rel = safe_rel(rel).with_context(|| format!("unsafe path in backup: {rel}"))?;
            decoded.push((rel, B64.decode(b64).context("bad file data in backup")?));
        }
        let main = self.dir.join(MAIN);
        if main.exists() {
            fs::copy(&main, self.dir.join(format!("{MAIN}.pre-import")))?;
        }
        for (rel, bytes) in decoded {
            let abs = self.abs(&rel);
            if let Some(parent) = abs.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::write(abs, bytes)?;
        }
        self.collection = data.collection;
        sanitize(&mut self.collection);
        self.save()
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
