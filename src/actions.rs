//! Operations that combine the store with a platform side effect.

use crate::model::item::{ItemId, Target};
use crate::model::store::{AddReport, Store};

fn name_list(names: &[String]) -> String {
    const SHOWN: usize = 3;
    let mut s = names
        .iter()
        .take(SHOWN)
        .cloned()
        .collect::<Vec<_>>()
        .join(", ");
    if names.len() > SHOWN {
        s.push_str(&format!(" and {} more", names.len() - SHOWN));
    }
    s
}

/// One-line confirmation shown after a drop.
pub fn drop_message(r: &AddReport) -> String {
    let mut parts = Vec::new();
    match r.added.len() {
        0 => {}
        1 => parts.push("Added 1 shortcut".to_string()),
        n => parts.push(format!("Added {n} shortcuts")),
    }
    if !r.duplicates.is_empty() {
        parts.push(format!("Already in Orbit: {}", name_list(&r.duplicates)));
    }
    if !r.failed.is_empty() {
        let names: Vec<String> = r.failed.iter().map(|(n, _)| n.clone()).collect();
        parts.push(format!("Couldn't add {}", name_list(&names)));
    }
    if parts.is_empty() {
        "Nothing to add".to_string()
    } else {
        parts.join(" · ")
    }
}
use crate::platform::launch::{LaunchError, LaunchSpec};

/// Launches an item through `launch` and, only if Windows accepted it, records the usage and
/// saves. A rejected launch leaves the usage untouched.
pub fn activate(
    store: &mut Store,
    id: ItemId,
    now_secs: i64,
    launch: impl FnOnce(&LaunchSpec) -> Result<(), LaunchError>,
) -> Result<(), LaunchError> {
    let target = launch_target(store, id)?;
    launch(&LaunchSpec::for_target(&target, &store.dir))?;
    record_launch(store, id, now_secs);
    if let Err(e) = store.save() {
        log::error!("saving usage failed: {e:#}");
    }
    Ok(())
}

/// What launching `id` opens. The app resolves and starts it off the UI thread, since both
/// can wait on a slow or unreachable drive.
pub fn launch_target(store: &Store, id: ItemId) -> Result<Target, LaunchError> {
    store
        .item(id)
        .map(|i| i.target.clone())
        .ok_or_else(|| LaunchError {
            code: 0,
            message: "This shortcut is no longer in Orbit.".into(),
        })
}

/// Counts a launch Windows accepted. The caller saves.
pub fn record_launch(store: &mut Store, id: ItemId, now_secs: i64) {
    if let Some(it) = store.item_mut(id) {
        it.usage.count += 1;
        it.usage.last_used = Some(now_secs);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::item::{IconSource, NewItem, Target, TargetMeta};
    use crate::platform::launch::LaunchError;

    fn store_with_one() -> (tempfile::TempDir, Store, ItemId) {
        let dir = tempfile::tempdir().unwrap();
        let mut s = Store::open(dir.path());
        let id = s
            .add_batch(vec![NewItem {
                name: "X".into(),
                target: Target::Path {
                    path: dir.path().join("x.exe"),
                },
                meta: TargetMeta::default(),
                icon: IconSource::None,
                group: None,
                managed_bytes: None,
            }])
            .added[0];
        (dir, s, id)
    }

    #[test]
    fn drop_message_wording() {
        let r = |added: usize, dups: &[&str], failed: &[&str]| AddReport {
            added: (0..added as u64).map(ItemId).collect(),
            duplicates: dups.iter().map(|s| s.to_string()).collect(),
            failed: failed
                .iter()
                .map(|s| (s.to_string(), "gone".to_string()))
                .collect(),
        };
        assert_eq!(drop_message(&r(1, &[], &[])), "Added 1 shortcut");
        assert_eq!(drop_message(&r(3, &[], &[])), "Added 3 shortcuts");
        assert_eq!(
            drop_message(&r(0, &["Blender"], &[])),
            "Already in Orbit: Blender"
        );
        assert_eq!(
            drop_message(&r(2, &["Steam"], &[])),
            "Added 2 shortcuts · Already in Orbit: Steam"
        );
        let many: Vec<String> = (0..50).map(|i| format!("App {i}")).collect();
        let many_refs: Vec<&str> = many.iter().map(String::as_str).collect();
        assert_eq!(
            drop_message(&r(0, &many_refs, &[])),
            "Already in Orbit: App 0, App 1, App 2 and 47 more"
        );
        assert_eq!(drop_message(&r(0, &[], &["X.lnk"])), "Couldn't add X.lnk");
        assert_eq!(drop_message(&r(0, &[], &[])), "Nothing to add");
    }

    #[test]
    fn launch_failure_does_not_increment_usage() {
        let (_d, mut s, id) = store_with_one();
        let r = activate(&mut s, id, 1000, |_| {
            Err(LaunchError {
                code: 2,
                message: "not found".into(),
            })
        });
        assert!(r.is_err());
        assert_eq!(s.item(id).unwrap().usage.count, 0);
        assert_eq!(s.item(id).unwrap().usage.last_used, None);
    }

    #[test]
    fn launch_success_counts_and_persists() {
        let (d, mut s, id) = store_with_one();
        activate(&mut s, id, 1234, |spec| {
            assert!(spec.file.ends_with("x.exe"));
            Ok(())
        })
        .unwrap();
        let reopened = Store::open(d.path());
        let it = reopened.item(id).unwrap();
        assert_eq!((it.usage.count, it.usage.last_used), (1, Some(1234)));
    }
}
