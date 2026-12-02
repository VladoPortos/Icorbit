//! Putting items back on the desktop: the original shortcut file (from Orbit's managed copy) or,
//! for plain files and folders, a new shortcut. Never overwrites anything that is already there.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::Context;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, IPersistFile};
use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};
use windows::core::{HSTRING, Interface};

use crate::model::item::{Item, Target};

/// The user's desktop folder and the shared (Public) one, whose items also appear on the desktop.
#[derive(Debug, Clone)]
pub struct Desktops {
    pub user: PathBuf,
    pub public: Option<PathBuf>,
}

impl Desktops {
    pub fn current() -> Option<Desktops> {
        Some(Desktops {
            user: dirs::desktop_dir()?,
            public: std::env::var_os("PUBLIC").map(|p| PathBuf::from(p).join("Desktop")),
        })
    }

    /// True if `p` sits directly in one of the desktop folders.
    pub fn holds(&self, p: &Path) -> bool {
        let Some(parent) = p.parent() else {
            return false;
        };
        std::iter::once(&self.user)
            .chain(self.public.as_ref())
            .any(|d| same_path(d, parent))
    }
}

fn same_path(a: &Path, b: &Path) -> bool {
    let norm = |p: &Path| {
        p.to_string_lossy()
            .replace('/', "\\")
            .trim_end_matches('\\')
            .to_lowercase()
    };
    norm(a) == norm(b)
}

/// What restoring an item would do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Plan {
    /// Copy Orbit's copy of the original shortcut back to `dest`.
    Copy { from: PathBuf, dest: PathBuf },
    /// Create a new shortcut at `dest` that opens `target`.
    Link { target: PathBuf, dest: PathBuf },
    /// Write an Internet shortcut for `url` at `dest`.
    Url { url: String, dest: PathBuf },
    /// Something with that name is already on the desktop.
    Already(PathBuf),
    /// Can't be restored (the reason is shown to the user).
    Impossible(String),
}

/// File-name-safe version of an item name.
fn file_stem(name: &str) -> String {
    let s: String = name
        .chars()
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .collect();
    let s = s.trim().trim_end_matches('.').trim();
    if s.is_empty() {
        "Shortcut".into()
    } else {
        s.to_string()
    }
}

/// Decides how to put `item` back on the desktop. Items dropped from the desktop go back to the
/// exact file they came from; anything else gets a shortcut named after the item.
pub fn plan(item: &Item, store_dir: &Path, d: &Desktops) -> Plan {
    let named = |ext: &str| d.user.join(format!("{}.{ext}", file_stem(&item.name)));
    let dest_for = |ext: &str| match &item.origin {
        Some(o) if d.holds(o) => o.clone(),
        _ => named(ext),
    };
    let managed = |m: &Path| {
        let ext = m
            .extension()
            .map_or("lnk".into(), |e| e.to_string_lossy().to_lowercase());
        (store_dir.join(m), dest_for(&ext))
    };
    let plan = match &item.target {
        Target::Shortcut {
            managed_path,
            resolved,
            ..
        } => {
            let (from, dest) = managed(managed_path);
            if from.is_file() {
                Plan::Copy { from, dest }
            } else if let Some(t) = resolved.as_ref().filter(|t| t.exists()) {
                Plan::Link {
                    target: t.clone(),
                    dest: dest.with_extension("lnk"),
                }
            } else {
                return Plan::Impossible(format!("{} has no shortcut to restore", item.name));
            }
        }
        Target::Url {
            managed_path: Some(m),
            url,
        } => {
            let (from, dest) = managed(m);
            if from.is_file() {
                Plan::Copy { from, dest }
            } else {
                Plan::Url {
                    url: url.clone(),
                    dest: dest.with_extension("url"),
                }
            }
        }
        Target::Url {
            managed_path: None,
            url,
        } => Plan::Url {
            url: url.clone(),
            dest: dest_for("url"),
        },
        Target::Path { path } => {
            if d.holds(path) {
                return if path.exists() {
                    Plan::Already(path.clone())
                } else {
                    Plan::Impossible(format!(
                        "{} was a file on the desktop itself and has been deleted",
                        item.name
                    ))
                };
            }
            if !path.exists() {
                return Plan::Impossible(format!("{} no longer exists", item.name));
            }
            Plan::Link {
                target: path.clone(),
                dest: named("lnk"),
            }
        }
    };
    match &plan {
        Plan::Copy { dest, .. } | Plan::Link { dest, .. } | Plan::Url { dest, .. }
            if dest.exists() =>
        {
            Plan::Already(dest.clone())
        }
        _ => plan,
    }
}

/// Items that were dropped from the desktop and are no longer there.
pub fn missing_from_desktop<'a>(items: &'a [Item], d: &Desktops) -> Vec<&'a Item> {
    items
        .iter()
        .filter(|i| !matches!(i.target, Target::Path { .. }))
        .filter(|i| i.origin.as_ref().is_some_and(|o| d.holds(o) && !o.exists()))
        .collect()
}

/// Carries out a plan; returns the file created. A location that can't be written (the Public
/// desktop needs administrator rights) falls back to the user's desktop.
pub fn execute(plan: &Plan, d: &Desktops) -> anyhow::Result<PathBuf> {
    let write = |dest: &Path| -> anyhow::Result<()> {
        if dest.exists() {
            anyhow::bail!("{} already exists", dest.display());
        }
        match plan {
            Plan::Copy { from, .. } => {
                fs::copy(from, dest).with_context(|| format!("copy to {}", dest.display()))?;
            }
            Plan::Link { target, .. } => create_link(target, dest)?,
            Plan::Url { url, .. } => {
                // A line break in the link would add keys of its own to the file.
                let url: String = url.chars().filter(|c| !c.is_control()).collect();
                fs::write(dest, format!("[InternetShortcut]\r\nURL={url}\r\n"))
                    .with_context(|| format!("write {}", dest.display()))?;
            }
            Plan::Already(_) | Plan::Impossible(_) => {}
        }
        Ok(())
    };
    let dest = match plan {
        Plan::Copy { dest, .. } | Plan::Link { dest, .. } | Plan::Url { dest, .. } => dest,
        Plan::Already(p) => anyhow::bail!("{} is already on the desktop", p.display()),
        Plan::Impossible(why) => anyhow::bail!("{why}"),
    };
    match write(dest) {
        Ok(()) => Ok(dest.clone()),
        Err(e) if !same_path(dest.parent().unwrap_or(dest), &d.user) => {
            let fallback = d.user.join(dest.file_name().unwrap_or_default());
            log::info!(
                "restore to {} failed ({e:#}); using user desktop",
                dest.display()
            );
            write(&fallback)?;
            Ok(fallback)
        }
        Err(e) => Err(e),
    }
}

/// Creates a `.lnk` at `dest` opening `target` (COM must be initialised on this thread).
pub fn create_link(target: &Path, dest: &Path) -> anyhow::Result<()> {
    // SAFETY: COM objects created and used on this thread; strings outlive the calls.
    unsafe {
        let link: IShellLinkW =
            CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).context("ShellLink")?;
        link.SetPath(&HSTRING::from(target.as_os_str()))?;
        if let Some(dir) = target.parent().filter(|_| target.is_file()) {
            link.SetWorkingDirectory(&HSTRING::from(dir.as_os_str()))?;
        }
        let file: IPersistFile = link.cast()?;
        file.Save(&HSTRING::from(dest.as_os_str()), true)
            .with_context(|| format!("save {}", dest.display()))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::item::{IconSource, ItemId, Usage};

    fn item(name: &str, target: Target, origin: Option<PathBuf>) -> Item {
        Item {
            id: ItemId(1),
            name: name.into(),
            target,
            icon: IconSource::None,
            custom_icon: None,
            group: None,
            pinned_slot: None,
            usage: Usage::default(),
            added_seq: 1,
            origin,
            path_is_dir: None,
            missing: false,
        }
    }

    struct Env {
        _tmp: tempfile::TempDir,
        store: PathBuf,
        d: Desktops,
        elsewhere: PathBuf,
    }

    fn env() -> Env {
        let tmp = tempfile::tempdir().unwrap();
        let mk = |n: &str| {
            let p = tmp.path().join(n);
            fs::create_dir_all(&p).unwrap();
            p
        };
        let store = mk("store");
        fs::create_dir_all(store.join("links")).unwrap();
        let d = Desktops {
            user: mk("Desktop"),
            public: Some(mk("PublicDesktop")),
        };
        let elsewhere = mk("StartMenu");
        Env {
            store,
            d,
            elsewhere,
            _tmp: tmp,
        }
    }

    fn shortcut(e: &Env, origin: &Path) -> Item {
        fs::write(e.store.join("links/1.lnk"), b"LNK").unwrap();
        item(
            "Game",
            Target::Shortcut {
                managed_path: PathBuf::from("links/1.lnk"),
                original_path: origin.to_path_buf(),
                resolved: None,
                args: String::new(),
                workdir: None,
            },
            Some(origin.to_path_buf()),
        )
    }

    #[test]
    fn shortcut_from_desktop_goes_back_to_its_original_file() {
        let e = env();
        let origin = e.d.user.join("My Game.lnk");
        let it = shortcut(&e, &origin);
        let p = plan(&it, &e.store, &e.d);
        assert_eq!(
            p,
            Plan::Copy {
                from: e.store.join("links/1.lnk"),
                dest: origin.clone()
            }
        );
        assert_eq!(execute(&p, &e.d).unwrap(), origin);
        assert_eq!(fs::read(&origin).unwrap(), b"LNK");
        assert_eq!(plan(&it, &e.store, &e.d), Plan::Already(origin.clone()));
        assert!(
            execute(&Plan::Already(origin), &e.d).is_err(),
            "never overwrites"
        );
    }

    #[test]
    fn shortcut_from_elsewhere_is_copied_to_the_desktop_under_its_name() {
        let e = env();
        let origin = e.elsewhere.join("game.lnk");
        let mut it = shortcut(&e, &origin);
        it.name = "Game: Deluxe?".into();
        match plan(&it, &e.store, &e.d) {
            Plan::Copy { dest, .. } => assert_eq!(dest, e.d.user.join("Game_ Deluxe_.lnk")),
            p => panic!("{p:?}"),
        }
    }

    #[test]
    fn desktop_file_itself_cannot_be_restored_once_deleted() {
        let e = env();
        let f = e.d.user.join("notes.txt");
        let it = item("notes", Target::Path { path: f.clone() }, Some(f.clone()));
        assert!(matches!(plan(&it, &e.store, &e.d), Plan::Impossible(_)));
        fs::write(&f, b"x").unwrap();
        assert_eq!(plan(&it, &e.store, &e.d), Plan::Already(f));
    }

    #[test]
    fn url_without_copy_writes_internet_shortcut() {
        let e = env();
        let it = item(
            "Site",
            Target::Url {
                managed_path: None,
                url: "https://example.com".into(),
            },
            None,
        );
        let p = plan(&it, &e.store, &e.d);
        let made = execute(&p, &e.d).unwrap();
        assert_eq!(made, e.d.user.join("Site.url"));
        assert!(
            fs::read_to_string(made)
                .unwrap()
                .contains("URL=https://example.com")
        );
    }

    #[test]
    fn restore_all_picks_only_desktop_items_that_are_gone() {
        let e = env();
        let gone = shortcut(&e, &e.d.user.join("Gone.lnk"));
        let mut there = shortcut(&e, &e.d.public.clone().unwrap().join("There.lnk"));
        fs::write(e.d.public.as_ref().unwrap().join("There.lnk"), b"x").unwrap();
        there.id = ItemId(2);
        let mut start_menu = shortcut(&e, &e.elsewhere.join("S.lnk"));
        start_menu.id = ItemId(3);
        let items = vec![gone, there, start_menu];
        let ids: Vec<ItemId> = missing_from_desktop(&items, &e.d)
            .iter()
            .map(|i| i.id)
            .collect();
        assert_eq!(ids, [ItemId(1)]);
    }
}
