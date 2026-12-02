use std::fs;
use std::path::{Path, PathBuf};

use orbit::model::item::{IconSource, NewItem, Target, TargetMeta};
use orbit::model::store::Store;

fn path_item(name: &str, path: &Path) -> NewItem {
    NewItem {
        name: name.to_string(),
        target: Target::Path {
            path: path.to_path_buf(),
        },
        meta: TargetMeta::default(),
        icon: IconSource::Shell {
            path: path.to_path_buf(),
        },
        group: None,
        managed_bytes: None,
    }
}

fn shortcut_item(name: &str, lnk: &Path, resolved: &Path) -> NewItem {
    NewItem {
        name: name.to_string(),
        target: Target::Shortcut {
            managed_path: PathBuf::new(),
            original_path: lnk.to_path_buf(),
            resolved: Some(resolved.to_path_buf()),
            args: String::new(),
            workdir: None,
        },
        meta: TargetMeta::default(),
        icon: IconSource::Shell {
            path: lnk.to_path_buf(),
        },
        group: None,
        managed_bytes: None,
    }
}

fn touch(dir: &Path, name: &str) -> PathBuf {
    let p = dir.join(name);
    fs::write(&p, b"x").unwrap();
    p
}

#[test]
fn save_then_open_roundtrips() {
    let cfg = tempfile::tempdir().unwrap();
    let files = tempfile::tempdir().unwrap();
    let mut s = Store::open(cfg.path());
    let batch = ["a.txt", "b.txt", "c.txt"]
        .iter()
        .map(|n| path_item(n, &touch(files.path(), n)))
        .collect();
    let report = s.add_batch(batch);
    assert_eq!(report.added.len(), 3);
    s.save().unwrap();
    let s2 = Store::open(cfg.path());
    assert_eq!(s2.collection.items, s.collection.items);
}

#[test]
fn store_recovers_from_truncated_main_using_bak() {
    let cfg = tempfile::tempdir().unwrap();
    let files = tempfile::tempdir().unwrap();
    let mut s = Store::open(cfg.path());
    s.add_batch(vec![path_item("a", &touch(files.path(), "a"))]);
    s.save().unwrap();
    s.save().unwrap();
    let main = cfg.path().join("orbit.json");
    let bytes = fs::read(&main).unwrap();
    fs::write(&main, &bytes[..10]).unwrap();
    let s2 = Store::open(cfg.path());
    assert_eq!(s2.collection.items.len(), 1);
    assert_eq!(s2.collection.items[0].name, "a");
    let corrupt = fs::read_dir(cfg.path())
        .unwrap()
        .filter_map(Result::ok)
        .any(|e| {
            e.file_name()
                .to_string_lossy()
                .starts_with("orbit.json.corrupt-")
        });
    assert!(corrupt, "corrupt main file must be kept");
}

#[test]
fn newer_schema_is_not_overwritten() {
    let cfg = tempfile::tempdir().unwrap();
    let main = cfg.path().join("orbit.json");
    fs::write(&main, br#"{"schema": 99}"#).unwrap();
    let s = Store::open(cfg.path());
    assert!(s.collection.items.is_empty());
    let kept: Vec<_> = fs::read_dir(cfg.path())
        .unwrap()
        .filter_map(Result::ok)
        .filter(|e| {
            e.file_name()
                .to_string_lossy()
                .starts_with("orbit.json.corrupt-")
        })
        .collect();
    assert_eq!(kept.len(), 1);
    assert_eq!(fs::read(kept[0].path()).unwrap(), br#"{"schema": 99}"#);
}

#[test]
fn add_batch_reports_duplicates_within_batch() {
    let cfg = tempfile::tempdir().unwrap();
    let files = tempfile::tempdir().unwrap();
    let a = touch(files.path(), "a.exe");
    let b = touch(files.path(), "b.exe");
    let mut s = Store::open(cfg.path());
    s.add_batch(vec![path_item("B", &b)]);
    let report = s.add_batch(vec![
        path_item("A", &a),
        path_item("A'", &files.path().join("A.EXE")),
        path_item("B", &b),
    ]);
    assert_eq!(report.added.len(), 1);
    assert_eq!(report.duplicates, vec!["A'".to_string(), "B".to_string()]);
    assert_eq!(s.collection.items.len(), 2);
}

#[test]
fn remove_never_touches_target() {
    let cfg = tempfile::tempdir().unwrap();
    let files = tempfile::tempdir().unwrap();
    let target = touch(files.path(), "app.exe");
    let lnk = touch(files.path(), "App.lnk");
    let lnk_bytes = fs::read(&lnk).unwrap();
    let mut s = Store::open(cfg.path());
    let report = s.add_batch(vec![shortcut_item("App", &lnk, &target)]);
    let id = report.added[0];
    let managed = match &s.item(id).unwrap().target {
        Target::Shortcut { managed_path, .. } => s.abs(managed_path),
        _ => unreachable!(),
    };
    assert!(managed.exists(), "managed copy created");
    assert_eq!(
        fs::read(&lnk).unwrap(),
        lnk_bytes,
        "original untouched on add"
    );
    s.remove(id);
    assert!(s.item(id).is_none());
    assert!(!managed.exists(), "managed copy removed");
    assert!(target.exists(), "target never deleted");
    assert!(lnk.exists(), "original shortcut never deleted");
}

#[test]
fn export_import_roundtrip_includes_managed_links_and_custom_icons() {
    let cfg = tempfile::tempdir().unwrap();
    let files = tempfile::tempdir().unwrap();
    let target = touch(files.path(), "app.exe");
    let lnk = files.path().join("App.lnk");
    fs::write(&lnk, b"LNKDATA").unwrap();
    let mut s = Store::open(cfg.path());
    let id = s.add_batch(vec![shortcut_item("App", &lnk, &target)]).added[0];
    let icon_src = files.path().join("icon.png");
    fs::write(&icon_src, b"PNGDATA").unwrap();
    s.set_custom_icon(id, &icon_src).unwrap();
    s.save().unwrap();
    let export = files.path().join("backup.orbit.json");
    s.export(&export).unwrap();

    let cfg2 = tempfile::tempdir().unwrap();
    let mut s2 = Store::open(cfg2.path());
    s2.import(&export).unwrap();
    assert_eq!(s2.collection.items, s.collection.items);
    let it = s2.item(id).unwrap();
    let Target::Shortcut { managed_path, .. } = &it.target else {
        unreachable!()
    };
    assert_eq!(fs::read(s2.abs(managed_path)).unwrap(), b"LNKDATA");
    let icon = it.custom_icon.as_ref().unwrap();
    assert_eq!(fs::read(s2.abs(icon)).unwrap(), b"PNGDATA");
    // reopening from disk gives the same collection
    assert_eq!(
        Store::open(cfg2.path()).collection.items,
        s.collection.items
    );
}

#[test]
fn rename_persists() {
    let cfg = tempfile::tempdir().unwrap();
    let files = tempfile::tempdir().unwrap();
    let mut s = Store::open(cfg.path());
    let id = s
        .add_batch(vec![path_item("Old", &touch(files.path(), "a.exe"))])
        .added[0];
    assert!(s.rename(id, "  New name  "));
    assert!(!s.rename(id, "   "), "blank names are rejected");
    s.save().unwrap();
    assert_eq!(Store::open(cfg.path()).item(id).unwrap().name, "New name");
}

#[test]
fn set_group_none_moves_to_all_only() {
    use orbit::model::item::GroupId;
    use orbit::model::ranking::{all_items, category_items};
    let cfg = tempfile::tempdir().unwrap();
    let files = tempfile::tempdir().unwrap();
    let mut s = Store::open(cfg.path());
    let id = s
        .add_batch(vec![path_item("G", &touch(files.path(), "g.exe"))])
        .added[0];
    let games = GroupId::new("games");
    s.set_group(id, Some(games.clone()));
    assert_eq!(category_items(&s.collection, &games), vec![id]);
    s.set_group(id, None);
    assert!(category_items(&s.collection, &games).is_empty());
    assert_eq!(all_items(&s.collection), vec![id]);
}

#[test]
fn create_rename_delete_group() {
    let cfg = tempfile::tempdir().unwrap();
    let files = tempfile::tempdir().unwrap();
    let mut s = Store::open(cfg.path());
    let id = s
        .add_batch(vec![path_item("W", &touch(files.path(), "w.exe"))])
        .added[0];
    let g = s.create_group("Work").unwrap();
    assert!(
        s.create_group("work").is_none(),
        "duplicate label (case-insensitive) rejected"
    );
    assert!(s.create_group(" ").is_none());
    assert!(
        !s.collection
            .groups
            .iter()
            .find(|x| x.id == g)
            .unwrap()
            .builtin
    );
    s.set_group(id, Some(g.clone()));
    assert!(s.rename_group(&g, "Office"));
    assert_eq!(
        s.collection
            .groups
            .iter()
            .find(|x| x.id == g)
            .unwrap()
            .label,
        "Office"
    );
    assert!(s.delete_group(&g));
    assert!(s.collection.groups.iter().all(|x| x.id != g));
    assert_eq!(
        s.item(id).unwrap().group,
        None,
        "items fall back to All only"
    );
}

#[test]
fn pin_unpin_slot() {
    let cfg = tempfile::tempdir().unwrap();
    let files = tempfile::tempdir().unwrap();
    let mut s = Store::open(cfg.path());
    let ids = s
        .add_batch(
            (0..3)
                .map(|i| path_item(&format!("P{i}"), &touch(files.path(), &format!("p{i}.exe"))))
                .collect(),
        )
        .added;
    s.pin(ids[2]);
    s.pin(ids[0]);
    assert_eq!(s.item(ids[2]).unwrap().pinned_slot, Some(0));
    assert_eq!(
        s.item(ids[0]).unwrap().pinned_slot,
        Some(1),
        "next free slot"
    );
    s.unpin(ids[2]);
    assert_eq!(s.item(ids[2]).unwrap().pinned_slot, None);
    s.pin(ids[1]);
    assert_eq!(
        s.item(ids[1]).unwrap().pinned_slot,
        Some(0),
        "freed slot reused"
    );
}

#[test]
fn repair_relinks_missing_target() {
    let cfg = tempfile::tempdir().unwrap();
    let files = tempfile::tempdir().unwrap();
    let target = touch(files.path(), "app.exe");
    let lnk = touch(files.path(), "App.lnk");
    let mut s = Store::open(cfg.path());
    let id = s.add_batch(vec![shortcut_item("App", &lnk, &target)]).added[0];
    s.item_mut(id).unwrap().usage.count = 7;
    s.item_mut(id).unwrap().missing = true;
    let managed = match &s.item(id).unwrap().target {
        Target::Shortcut { managed_path, .. } => s.abs(managed_path),
        _ => unreachable!(),
    };
    let new_target = touch(files.path(), "app2.exe");
    s.relink(id, &new_target).unwrap();
    let it = s.item(id).unwrap();
    assert_eq!(
        it.target,
        Target::Path {
            path: new_target.clone()
        }
    );
    assert_eq!(it.usage.count, 7, "usage kept");
    assert!(!it.missing);
    assert_eq!(it.name, "App", "name kept");
    assert!(!managed.exists(), "old managed shortcut removed");
    assert!(lnk.exists() && target.exists(), "user files untouched");
}

#[test]
fn open_tolerates_utf8_bom_from_hand_edits() {
    let cfg = tempfile::tempdir().unwrap();
    let files = tempfile::tempdir().unwrap();
    let mut s = Store::open(cfg.path());
    s.add_batch(vec![path_item("A", &touch(files.path(), "a.exe"))]);
    s.collection.settings.idle_secs = 42;
    s.save().unwrap();
    let main = cfg.path().join("orbit.json");
    let mut bytes = vec![0xEF, 0xBB, 0xBF];
    bytes.extend(fs::read(&main).unwrap());
    fs::write(&main, bytes).unwrap();
    let s2 = Store::open(cfg.path());
    assert_eq!(s2.collection.settings.idle_secs, 42);
    assert_eq!(s2.collection.items.len(), 1);
    assert!(
        !fs::read_dir(cfg.path())
            .unwrap()
            .filter_map(Result::ok)
            .any(|e| e.file_name().to_string_lossy().contains("corrupt"))
    );
}

#[test]
fn custom_icon_outside_store_is_never_deleted() {
    let cfg = tempfile::tempdir().unwrap();
    let files = tempfile::tempdir().unwrap();
    let precious = touch(files.path(), "thesis.docx");
    let mut s = Store::open(cfg.path());
    let id = s
        .add_batch(vec![path_item("A", &touch(files.path(), "a.exe"))])
        .added[0];
    // e.g. from a crafted backup or a hand edit
    s.item_mut(id).unwrap().custom_icon = Some(precious.clone());
    s.clear_custom_icon(id);
    assert!(
        precious.exists(),
        "reset icon must not delete files outside the store"
    );
    s.item_mut(id).unwrap().custom_icon = Some(PathBuf::from(r"..\..\thesis.docx"));
    let icon = touch(files.path(), "new.png");
    s.set_custom_icon(id, &icon).unwrap();
    assert!(precious.exists());
}

#[test]
fn open_sanitizes_unsafe_paths_ids_and_settings() {
    let cfg = tempfile::tempdir().unwrap();
    let files = tempfile::tempdir().unwrap();
    let mut s = Store::open(cfg.path());
    let target = touch(files.path(), "app.exe");
    let lnk = touch(files.path(), "App.lnk");
    let ids = s
        .add_batch(vec![
            shortcut_item("App", &lnk, &target),
            path_item("B", &touch(files.path(), "b.exe")),
        ])
        .added;
    {
        let it = s.item_mut(ids[0]).unwrap();
        if let Target::Shortcut { managed_path, .. } = &mut it.target {
            *managed_path = files.path().join("evil.exe");
        }
        it.custom_icon = Some(PathBuf::from(r"C:\Windows\notepad.exe"));
    }
    s.item_mut(ids[1]).unwrap().id = ids[0]; // duplicate id
    s.collection.next_id = 1;
    s.collection.settings.frequent_limit = 0;
    s.collection.settings.idle_secs = 0;
    s.save().unwrap();

    let s2 = Store::open(cfg.path());
    let it = s2.item(ids[0]).unwrap();
    assert_eq!(
        it.target,
        Target::Path {
            path: target.clone()
        },
        "unsafe managed path falls back to the real target"
    );
    assert_eq!(it.custom_icon, None);
    assert_eq!(
        s2.collection
            .items
            .iter()
            .filter(|i| i.id == ids[0])
            .count(),
        1,
        "duplicate ids are not kept"
    );
    assert!(s2.collection.next_id > s2.collection.items.iter().map(|i| i.id.0).max().unwrap());
    assert!(s2.collection.settings.frequent_limit >= 3);
    assert!(s2.collection.settings.idle_secs >= 5);
}

#[test]
fn add_batch_uses_preloaded_bytes_without_touching_original() {
    let cfg = tempfile::tempdir().unwrap();
    let files = tempfile::tempdir().unwrap();
    let target = touch(files.path(), "app.exe");
    let gone = files.path().join("Slow share.lnk"); // not readable any more (e.g. offline share)
    let mut item = shortcut_item("Slow", &gone, &target);
    item.managed_bytes = Some(b"LNKBYTES".to_vec());
    let mut s = Store::open(cfg.path());
    let r = s.add_batch(vec![item]);
    assert_eq!(r.added.len(), 1, "{:?}", r.failed);
    let Target::Shortcut { managed_path, .. } = &s.item(r.added[0]).unwrap().target else {
        unreachable!()
    };
    assert_eq!(fs::read(s.abs(managed_path)).unwrap(), b"LNKBYTES");
}

/// Dropping the same icon five times (in one drop or five separate drops) keeps one entry; a
/// second shortcut to the same program is also recognised.
#[test]
fn same_icon_dropped_five_times_is_stored_once() {
    let cfg = tempfile::tempdir().unwrap();
    let files = tempfile::tempdir().unwrap();
    let exe = touch(files.path(), "game.exe");
    let lnk = touch(files.path(), "Game.lnk");
    let other_lnk = touch(files.path(), "Game (copy).lnk");
    let mut s = Store::open(cfg.path());
    let r = s.add_batch((0..5).map(|_| shortcut_item("Game", &lnk, &exe)).collect());
    assert_eq!((r.added.len(), r.duplicates.len()), (1, 4));
    for _ in 0..5 {
        let r = s.add_batch(vec![shortcut_item("Game", &lnk, &exe)]);
        assert!(r.added.is_empty());
    }
    let r = s.add_batch(vec![shortcut_item("Game", &other_lnk, &exe)]);
    assert!(r.added.is_empty(), "another shortcut to the same exe");
    assert_eq!(s.collection.items.len(), 1);
}

#[test]
fn default_groups_are_games_apps_files_and_origin_is_recorded() {
    let cfg = tempfile::tempdir().unwrap();
    let files = tempfile::tempdir().unwrap();
    let mut s = Store::open(cfg.path());
    let labels: Vec<&str> = s
        .collection
        .groups
        .iter()
        .map(|g| g.label.as_str())
        .collect();
    assert_eq!(labels, ["Games", "Apps", "Files"]);
    let lnk = touch(files.path(), "Tool.lnk");
    let id = s
        .add_batch(vec![shortcut_item(
            "Tool",
            &lnk,
            &touch(files.path(), "tool.exe"),
        )])
        .added[0];
    assert_eq!(s.item(id).unwrap().origin.as_deref(), Some(lnk.as_path()));
}

#[test]
fn new_items_never_reference_a_deleted_group() {
    let cfg = tempfile::tempdir().unwrap();
    let files = tempfile::tempdir().unwrap();
    let mut s = Store::open(cfg.path());
    let apps = orbit::model::item::GroupId::new("apps");
    assert!(s.delete_group(&apps));
    let mut it = path_item("Tool", &touch(files.path(), "tool.exe"));
    it.group = Some(apps);
    let id = s.add_batch(vec![it]).added[0];
    assert_eq!(s.item(id).unwrap().group, None);
}

/// Collections from before Apps existed: Create becomes Apps, unsorted programs move into it,
/// and a user's own label is kept.
#[test]
fn legacy_create_group_migrates_to_apps() {
    let cfg = tempfile::tempdir().unwrap();
    let json = r#"{"schema":1,"next_id":4,
      "groups":[{"id":"create","label":"Create","builtin":true},
                {"id":"games","label":"Games","builtin":true}],
      "items":[
        {"id":1,"name":"Blender","target":{"kind":"path","path":"C:/B/blender.exe"},
         "custom_icon":null,"group":"create","pinned_slot":null,"added_seq":1},
        {"id":2,"name":"Notepad","target":{"kind":"path","path":"C:/W/notepad.exe"},
         "custom_icon":null,"group":null,"pinned_slot":null,"added_seq":2},
        {"id":3,"name":"Docs","target":{"kind":"path","path":"C:/D/a.pdf"},
         "custom_icon":null,"group":null,"pinned_slot":null,"added_seq":3}]}"#;
    serde_json::from_str::<orbit::model::store::Collection>(json).expect("fixture parses");
    fs::write(cfg.path().join("orbit.json"), json).unwrap();
    let s = Store::open(cfg.path());
    let ids: Vec<&str> = s
        .collection
        .groups
        .iter()
        .map(|g| g.id.0.as_str())
        .collect();
    assert_eq!(ids, ["apps", "games"]);
    assert_eq!(s.collection.groups[0].label, "Apps");
    let group = |n: u64| {
        s.item(orbit::model::item::ItemId(n))
            .unwrap()
            .group
            .as_ref()
            .map(|g| g.0.clone())
    };
    assert_eq!(group(1).as_deref(), Some("apps"));
    assert_eq!(group(2).as_deref(), Some("apps"));
    assert_eq!(group(3), None, "no Files group in this collection");
}

/// Store apps (shortcuts opening `explorer.exe shell:AppsFolder\…`, or without a file target)
/// that the old rules put in Files or left unsorted move to Apps; real Files items stay.
#[test]
fn migration_moves_store_app_shortcuts_to_apps() {
    let cfg = tempfile::tempdir().unwrap();
    let json = r#"{"schema":1,"next_id":4,
      "groups":[{"id":"create","label":"Create","builtin":true},
                {"id":"files","label":"Files","builtin":true}],
      "items":[
        {"id":1,"name":"Codex","target":{"kind":"shortcut","managed_path":"links/1.lnk",
          "original_path":"C:/D/Codex.lnk","resolved":"C:/Windows/explorer.exe",
          "args":"shell:AppsFolder\\OpenAI.Codex!App","workdir":null},
         "custom_icon":null,"group":"files","pinned_slot":null,"added_seq":1},
        {"id":2,"name":"Claude","target":{"kind":"shortcut","managed_path":"links/2.lnk",
          "original_path":"C:/D/Claude.lnk","resolved":null,"args":"","workdir":null},
         "custom_icon":null,"group":null,"pinned_slot":null,"added_seq":2},
        {"id":3,"name":"Explorer","target":{"kind":"shortcut","managed_path":"links/3.lnk",
          "original_path":"C:/D/E.lnk","resolved":"C:/Windows/explorer.exe","args":"",
          "workdir":null},
         "custom_icon":null,"group":"files","pinned_slot":null,"added_seq":3}]}"#;
    fs::write(cfg.path().join("orbit.json"), json).unwrap();
    let s = Store::open(cfg.path());
    let group = |n: u64| {
        s.item(orbit::model::item::ItemId(n))
            .and_then(|i| i.group.as_ref().map(|g| g.0.clone()))
    };
    assert_eq!(group(1).as_deref(), Some("apps"));
    assert_eq!(group(2).as_deref(), Some("apps"));
    assert_eq!(group(3).as_deref(), Some("files"));
}

#[test]
fn removal_can_be_undone_with_files_usage_and_position() {
    let cfg = tempfile::tempdir().unwrap();
    let files = tempfile::tempdir().unwrap();
    let mut s = Store::open(cfg.path());
    let lnk_a = touch(files.path(), "A.lnk");
    let lnk_b = touch(files.path(), "B.lnk");
    let exe = touch(files.path(), "a.exe");
    let exe_b = touch(files.path(), "b.exe");
    let ids = s
        .add_batch(vec![
            shortcut_item("A", &lnk_a, &exe),
            shortcut_item("B", &lnk_b, &exe_b),
        ])
        .added;
    s.item_mut(ids[0]).unwrap().usage.count = 7;
    let managed = match &s.item(ids[0]).unwrap().target {
        orbit::model::item::Target::Shortcut { managed_path, .. } => s.abs(managed_path),
        _ => unreachable!(),
    };
    assert!(managed.exists());
    let removed = s.remove_undoable(ids[0]).unwrap();
    assert!(!managed.exists(), "managed copy deleted on remove");
    assert!(s.item(ids[0]).is_none());
    s.restore(removed).unwrap();
    assert!(managed.exists(), "managed copy written back");
    assert_eq!(s.collection.items[0].id, ids[0], "same position");
    assert_eq!(s.item(ids[0]).unwrap().usage.count, 7, "usage kept");
    assert!(lnk_a.exists(), "the user's original was never touched");
}

#[test]
fn one_invalid_value_does_not_cost_the_collection() {
    let cfg = tempfile::tempdir().unwrap();
    let files = tempfile::tempdir().unwrap();
    let mut s = Store::open(cfg.path());
    s.add_batch(vec![
        path_item("a", &touch(files.path(), "a")),
        path_item("b", &touch(files.path(), "b")),
    ]);
    s.collection.settings.frequent_limit = 7;
    s.save().unwrap();
    let main = cfg.path().join("orbit.json");
    let mut v: serde_json::Value = serde_json::from_slice(&fs::read(&main).unwrap()).unwrap();
    // Out of range for the field's type, an unknown enum value, and one broken item.
    v["settings"]["idle_opacity"] = 300.into();
    v["settings"]["fan_direction"] = "Sideways".into();
    v["items"][1]["id"] = "not a number".into();
    let edited = serde_json::to_vec(&v).unwrap();
    fs::write(&main, &edited).unwrap();

    let s2 = Store::open(cfg.path());
    assert_eq!(s2.collection.items.len(), 1, "the valid item survives");
    assert_eq!(s2.collection.items[0].name, "a");
    assert_eq!(
        s2.collection.settings.frequent_limit, 7,
        "valid settings kept"
    );
    assert_eq!(s2.collection.settings.idle_opacity, 50, "invalid one reset");
    assert!(
        s2.notice
            .as_deref()
            .is_some_and(|n| n.contains("3 invalid"))
    );
    // The file as the user left it is kept beside the repaired one.
    let kept: Vec<_> = fs::read_dir(cfg.path())
        .unwrap()
        .filter_map(Result::ok)
        .filter(|e| e.file_name().to_string_lossy().contains("corrupt-"))
        .collect();
    assert_eq!(kept.len(), 1);
    assert_eq!(fs::read(kept[0].path()).unwrap(), edited);
    s2.save().unwrap();
    assert!(
        Store::open(cfg.path()).notice.is_none(),
        "clean after a save"
    );
}

#[test]
fn a_clean_load_keeps_a_session_backup() {
    let cfg = tempfile::tempdir().unwrap();
    let files = tempfile::tempdir().unwrap();
    let mut s = Store::open(cfg.path());
    s.add_batch(vec![path_item("a", &touch(files.path(), "a"))]);
    s.save().unwrap();
    let before = fs::read(cfg.path().join("orbit.json")).unwrap();
    let mut s2 = Store::open(cfg.path());
    assert!(s2.notice.is_none());
    // Two saves later `.bak` no longer holds the state the session started with.
    s2.collection.items.clear();
    s2.save().unwrap();
    s2.save().unwrap();
    assert_eq!(
        fs::read(cfg.path().join("orbit.json.session.bak")).unwrap(),
        before
    );
}

#[cfg(windows)]
#[test]
fn an_unreadable_config_is_never_overwritten() {
    use std::os::windows::fs::OpenOptionsExt;
    let cfg = tempfile::tempdir().unwrap();
    let files = tempfile::tempdir().unwrap();
    let mut s = Store::open(cfg.path());
    s.add_batch(vec![path_item("a", &touch(files.path(), "a"))]);
    s.save().unwrap();
    let main = cfg.path().join("orbit.json");
    let before = fs::read(&main).unwrap();
    // Another program holds the file without sharing it (as a scanner or sync tool may).
    let lock = fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(&main)
        .unwrap();
    let mut s2 = Store::open(cfg.path());
    assert!(s2.notice.is_some(), "the user is told");
    s2.collection.items.clear();
    assert!(s2.save().is_err(), "saving is refused");
    assert!(s2.snapshot().is_err());
    drop(lock);
    assert_eq!(fs::read(&main).unwrap(), before, "the file is untouched");
    assert_eq!(Store::open(cfg.path()).collection.items.len(), 1);
}

#[cfg(windows)]
#[test]
fn unreadable_primary_protects_managed_files_even_when_a_backup_loads() {
    use std::os::windows::fs::OpenOptionsExt;
    let cfg = tempfile::tempdir().unwrap();
    let files = tempfile::tempdir().unwrap();
    let mut original = Store::open(cfg.path());
    let exe = touch(files.path(), "app.exe");
    let lnk = touch(files.path(), "A.lnk");
    let icon = touch(files.path(), "A.png");
    let id = original
        .add_batch(vec![shortcut_item("A", &lnk, &exe)])
        .added[0];
    original.set_custom_icon(id, &icon).unwrap();
    original.save().unwrap();
    original.save().unwrap();
    let export = files.path().join("backup.json");
    original.export(&export).unwrap();
    let another = original
        .add_batch(vec![shortcut_item(
            "B",
            &touch(files.path(), "B.lnk"),
            &touch(files.path(), "b.exe"),
        )])
        .added[0];
    let removed = original.remove_undoable(another).unwrap();
    let lock = fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(cfg.path().join("orbit.json"))
        .unwrap();
    let mut fallback = Store::open(cfg.path());
    assert!(fallback.item(id).is_some());
    drop(lock); // The initial read failure still protects this session.
    let before = fallback.collection.clone();
    let conflicting = cfg.path().join("links/2.lnk");
    fs::write(&conflicting, b"owned by the unreadable collection").unwrap();
    let new_drop = shortcut_item("C", &lnk, &touch(files.path(), "c.exe"));
    assert_eq!(fallback.add_batch(vec![new_drop]).failed.len(), 1);
    assert!(fallback.remove_undoable(id).is_none());
    assert!(fallback.remove(id).is_none());
    assert!(fallback.restore(removed).is_err());
    assert!(fallback.relink(id, &exe).is_err());
    assert!(
        fallback
            .set_custom_icon(id, &touch(files.path(), "B.png"))
            .is_err()
    );
    fallback.clear_custom_icon(id);
    assert!(fallback.import(&export).is_err());
    assert_eq!(fallback.collection, before);
    assert_eq!(
        fs::read(conflicting).unwrap(),
        b"owned by the unreadable collection"
    );
    assert_eq!(fs::read(cfg.path().join("links/1.lnk")).unwrap(), b"x");
    assert_eq!(fs::read(cfg.path().join("icons/1.png")).unwrap(), b"x");
}

#[cfg(windows)]
#[test]
fn failed_import_leaves_config_and_colliding_assets_usable() {
    use std::os::windows::fs::OpenOptionsExt;
    let cfg = tempfile::tempdir().unwrap();
    let files = tempfile::tempdir().unwrap();
    let mut store = Store::open(cfg.path());
    let lnk = touch(files.path(), "A.lnk");
    let id = store
        .add_batch(vec![shortcut_item(
            "A",
            &lnk,
            &touch(files.path(), "app.exe"),
        )])
        .added[0];
    store
        .set_custom_icon(id, &touch(files.path(), "A.png"))
        .unwrap();
    store.save().unwrap();
    let before = store.collection.clone();
    let main = cfg.path().join("orbit.json");
    let old_config = fs::read(&main).unwrap();
    let backup = files.path().join("backup.json");
    store.export(&backup).unwrap();
    let mut data: serde_json::Value = serde_json::from_slice(&fs::read(&backup).unwrap()).unwrap();
    data["collection"]["items"][0]["name"] = "New".into();
    data["files"]["links/1.lnk"] = "TkVX".into(); // NEW
    data["files"].as_object_mut().unwrap().remove("icons/1.png");
    fs::write(&backup, serde_json::to_vec(&data).unwrap()).unwrap();
    assert!(
        store
            .import(&backup)
            .unwrap_err()
            .to_string()
            .contains("icons")
    );
    data["files"]["icons/1.png"] = "TkVX".into();
    fs::write(&backup, serde_json::to_vec(&data).unwrap()).unwrap();
    let lock = fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(&main)
        .unwrap();
    assert!(
        store.import(&backup).is_err(),
        "final config replacement is locked"
    );
    drop(lock);
    assert_eq!(store.collection, before);
    assert_eq!(fs::read(&main).unwrap(), old_config);
    for (folder, asset) in [("links", "1.lnk"), ("icons", "1.png")] {
        assert_eq!(fs::read_dir(cfg.path().join(folder)).unwrap().count(), 1);
        assert_eq!(fs::read(cfg.path().join(folder).join(asset)).unwrap(), b"x");
    }
    store.import(&backup).unwrap();
    assert_eq!(
        fs::read(cfg.path().join("orbit.json.pre-import")).unwrap(),
        old_config
    );
    assert_eq!(Store::open(cfg.path()).collection, store.collection);
    let it = store.item(id).unwrap();
    let Target::Shortcut { managed_path, .. } = &it.target else {
        unreachable!()
    };
    assert_eq!(fs::read(store.abs(managed_path)).unwrap(), b"NEW");
    assert_eq!(
        fs::read(store.abs(it.custom_icon.as_ref().unwrap())).unwrap(),
        b"NEW"
    );
    assert_eq!(fs::read(cfg.path().join("links/1.lnk")).unwrap(), b"x");
    assert_eq!(fs::read(cfg.path().join("icons/1.png")).unwrap(), b"x");
    fs::write(&main, b"{").unwrap();
    assert_eq!(Store::open(cfg.path()).collection, before);
}

#[cfg(windows)]
#[test]
fn failed_export_preserves_the_previous_backup() {
    use std::os::windows::fs::OpenOptionsExt;
    let cfg = tempfile::tempdir().unwrap();
    let files = tempfile::tempdir().unwrap();
    let mut store = Store::open(cfg.path());
    let lnk = touch(files.path(), "A.lnk");
    store.add_batch(vec![shortcut_item(
        "A",
        &lnk,
        &touch(files.path(), "app.exe"),
    )]);
    let backup = files.path().join("backup.json");
    store.export(&backup).unwrap();
    let before = fs::read(&backup).unwrap();
    store.collection.items[0].name = "changed".into();
    let lock = fs::OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(&backup)
        .unwrap();
    assert!(store.export(&backup).is_err(), "replacement is denied");
    drop(lock);
    assert_eq!(fs::read(&backup).unwrap(), before);
    fs::remove_file(cfg.path().join("links/1.lnk")).unwrap();
    assert!(
        store
            .export(&backup)
            .unwrap_err()
            .to_string()
            .contains("1.lnk")
    );
    assert_eq!(fs::read(&backup).unwrap(), before);
}

#[test]
fn failure_staging_a_later_asset_discards_earlier_staged_files() {
    let cfg = tempfile::tempdir().unwrap();
    let source = tempfile::tempdir().unwrap();
    let files = tempfile::tempdir().unwrap();
    let mut incoming = Store::open(source.path());
    let id = incoming
        .add_batch(vec![shortcut_item(
            "App",
            &touch(files.path(), "App.lnk"),
            &touch(files.path(), "app.exe"),
        )])
        .added[0];
    incoming
        .set_custom_icon(id, &touch(files.path(), "A.png"))
        .unwrap();
    let backup = files.path().join("backup.json");
    incoming.export(&backup).unwrap();
    let mut store = Store::open(cfg.path());
    store.add_batch(vec![path_item("Original", &touch(files.path(), "old.exe"))]);
    store.save().unwrap();
    let before = store.collection.clone();
    // The icon stages first. The links directory cannot be created.
    fs::write(cfg.path().join("links"), b"existing file").unwrap();
    assert!(store.import(&backup).is_err());
    assert_eq!(fs::read_dir(cfg.path().join("icons")).unwrap().count(), 0);
    assert_eq!(
        fs::read(cfg.path().join("links")).unwrap(),
        b"existing file"
    );
    assert_eq!(store.collection, before);
    assert_eq!(Store::open(cfg.path()).collection, before);
}

#[test]
fn undo_drops_a_group_that_was_deleted_meanwhile() {
    let cfg = tempfile::tempdir().unwrap();
    let files = tempfile::tempdir().unwrap();
    let mut s = Store::open(cfg.path());
    let id = s
        .add_batch(vec![path_item("a", &touch(files.path(), "a"))])
        .added[0];
    let g = s.create_group("Tools").unwrap();
    s.set_group(id, Some(g.clone()));
    let removed = s.remove_undoable(id).unwrap();
    assert!(s.delete_group(&g));
    s.restore(removed).unwrap();
    assert_eq!(s.item(id).unwrap().group, None);
}
