//! On-demand checks of local shortcut files and their destinations.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, bail};

use super::item::{Item, ItemId, Target};
use super::store::Store;

#[derive(Debug, PartialEq, Eq)]
pub enum Problem {
    MissingCopy { can_restore: bool },
    MissingTarget,
    Unavailable(String),
}

pub struct Finding {
    pub id: ItemId,
    pub target: Target,
    pub origin: Option<PathBuf>,
    pub problem: Problem,
}

fn copies(item: &Item) -> Option<(&Path, Option<&Path>)> {
    match &item.target {
        Target::Shortcut {
            managed_path,
            original_path,
            ..
        } => Some((managed_path, Some(original_path))),
        Target::Url {
            managed_path: Some(path),
            ..
        } => Some((path, item.origin.as_deref())),
        _ => None,
    }
}

pub fn scan(dir: &Path, items: &[Item]) -> Vec<Finding> {
    let mut findings = Vec::new();
    for item in items {
        let mut report = |problem| {
            findings.push(Finding {
                id: item.id,
                target: item.target.clone(),
                origin: item.origin.clone(),
                problem,
            })
        };
        if let Some((copy, original)) = copies(item) {
            match fs::metadata(dir.join(copy)) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    report(Problem::MissingCopy {
                        can_restore: original.is_some_and(Path::is_file),
                    })
                }
                Err(e) => report(Problem::Unavailable(format!(
                    "Cannot check Orbit copy: {e}"
                ))),
                Ok(m) if !m.is_file() => {
                    report(Problem::Unavailable("Orbit copy is not a file".into()))
                }
                Ok(_) => {}
            }
        }
        let path = match &item.target {
            Target::Path { path } => Some(path),
            Target::Shortcut { resolved, .. } => resolved.as_ref(),
            Target::Url { .. } => None,
        };
        if let Some(path) = path {
            match path.try_exists() {
                Ok(false) => report(Problem::MissingTarget),
                Err(e) => report(Problem::Unavailable(format!(
                    "Cannot check destination: {e}"
                ))),
                Ok(true) => {}
            }
        }
    }
    findings
}

/// Publish only a complete copy and leave a concurrently restored file alone.
pub fn restore_copy(store: &Store, id: ItemId) -> anyhow::Result<()> {
    store.ensure_writable()?;
    let item = store.item(id).context("Item no longer exists")?;
    let (rel, original) = copies(item).context("Item has no managed copy")?;
    let original = original.context("Original location unknown")?;
    if !super::store::is_safe_rel(rel) {
        bail!("Invalid managed shortcut location");
    }
    let dest = store.abs(rel);
    let parent = dest.parent().context("Missing managed folder")?;
    if !original.is_file() {
        bail!("Original shortcut is unavailable");
    }
    fs::create_dir_all(parent)?;
    let mut temp = tempfile::NamedTempFile::new_in(parent)?;
    std::io::copy(&mut fs::File::open(original)?, &mut temp)?;
    temp.as_file().sync_all()?;
    temp.persist_noclobber(dest)?;
    Ok(())
}
