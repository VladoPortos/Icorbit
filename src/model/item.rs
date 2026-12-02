use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// Stable identifier of an item; monotonic and never reused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct ItemId(pub u64);

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct GroupId(pub String);

impl GroupId {
    pub const APPS: &'static str = "apps";
    /// Id of the builtin group that became Apps; migrated when a collection is opened.
    pub const LEGACY_CREATE: &'static str = "create";
    pub const GAMES: &'static str = "games";
    pub const FILES: &'static str = "files";

    pub fn new(s: &str) -> Self {
        Self(s.to_string())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Group {
    pub id: GroupId,
    pub label: String,
    pub builtin: bool,
}

/// What an item opens. Managed paths are relative to the store directory.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Target {
    Shortcut {
        managed_path: PathBuf,
        original_path: PathBuf,
        resolved: Option<PathBuf>,
        args: String,
        workdir: Option<PathBuf>,
    },
    Url {
        managed_path: Option<PathBuf>,
        url: String,
    },
    Path {
        path: PathBuf,
    },
}

/// Where the icon for an item comes from.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum IconSource {
    /// Ask the shell for the icon of this file/folder/shortcut.
    Shell { path: PathBuf },
    /// Explicit icon location (`file,index`), e.g. from a .lnk or .url.
    Location { path: PathBuf, index: i32 },
    #[default]
    None,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Usage {
    pub count: u64,
    /// Unix seconds.
    pub last_used: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Item {
    pub id: ItemId,
    pub name: String,
    pub target: Target,
    #[serde(default)]
    pub icon: IconSource,
    /// Relative to the store directory.
    pub custom_icon: Option<PathBuf>,
    pub group: Option<GroupId>,
    pub pinned_slot: Option<u8>,
    #[serde(default)]
    pub usage: Usage,
    pub added_seq: u64,
    /// Where the item was dropped from (the original shortcut or file); used to put it back on
    /// the desktop. `None` for items added before this was recorded.
    #[serde(default)]
    pub origin: Option<PathBuf>,
    /// Type of the original file-system target, if known when the shortcut was added.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path_is_dir: Option<bool>,
    #[serde(skip)]
    pub missing: bool,
}

/// Facts about a target used for automatic classification.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TargetMeta {
    pub path: Option<PathBuf>,
    pub ext: Option<String>,
    /// None when the target type could not be determined (for example, an offline drive).
    pub is_dir: Option<bool>,
    pub url: Option<String>,
    pub company: Option<String>,
    pub product: Option<String>,
    /// A shortcut to an installed (Store/packaged) app: it opens `explorer.exe
    /// shell:AppsFolder\…` or has no file target at all.
    pub app_link: bool,
}

impl TargetMeta {
    /// Facts for a `.lnk` from its resolved target (if any) and arguments.
    pub fn for_shortcut(resolved: Option<&std::path::Path>, args: &str) -> TargetMeta {
        let resolved = resolved.filter(|p| !p.as_os_str().is_empty());
        let mut m = resolved.map_or_else(TargetMeta::default, |p| TargetMeta {
            ext: p.extension().map(|e| e.to_string_lossy().to_lowercase()),
            is_dir: p.metadata().ok().map(|m| m.is_dir()),
            path: Some(p.to_path_buf()),
            ..TargetMeta::default()
        });
        m.app_link = resolved.is_none() || args.to_ascii_lowercase().contains("shell:appsfolder");
        m
    }
}

/// An item about to be added (e.g. from a drop). Shortcut/URL files are referenced by their
/// original path; the store makes the managed copy.
#[derive(Debug, Clone)]
pub struct NewItem {
    pub name: String,
    pub target: Target,
    pub meta: TargetMeta,
    pub icon: IconSource,
    pub group: Option<GroupId>,
    /// Contents of a dropped `.lnk`/`.url`, read off the UI thread; written as the managed copy
    /// instead of copying the original again.
    pub managed_bytes: Option<Vec<u8>>,
}
