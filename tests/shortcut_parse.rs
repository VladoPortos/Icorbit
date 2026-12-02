use std::fs;
use std::path::{Path, PathBuf};

use orbit::model::item::{IconSource, Target};
use orbit::platform::shortcut::read_dropped;
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, IPersistFile,
};
use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};
use windows::core::{HSTRING, Interface};

fn com() {
    // SAFETY: per-thread COM init; repeated init on the same thread is harmless (S_FALSE).
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }
}

fn make_lnk(path: &Path, target: &str, args: &str, workdir: &str, icon: (&str, i32)) {
    // SAFETY: standard IShellLinkW usage with valid wide strings.
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).unwrap();
        link.SetPath(&HSTRING::from(target)).unwrap();
        link.SetArguments(&HSTRING::from(args)).unwrap();
        link.SetWorkingDirectory(&HSTRING::from(workdir)).unwrap();
        link.SetIconLocation(&HSTRING::from(icon.0), icon.1)
            .unwrap();
        let pf: IPersistFile = link.cast().unwrap();
        pf.Save(&HSTRING::from(path), true).unwrap();
    }
}

fn sysdir() -> PathBuf {
    PathBuf::from(std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into()))
}

#[test]
fn parses_lnk_args_workdir_icon() {
    com();
    let dir = tempfile::tempdir().unwrap();
    let lnk = dir.path().join("Ünïcode app.lnk");
    let notepad = sysdir().join(r"System32\notepad.exe");
    let shell32 = sysdir().join(r"System32\shell32.dll");
    let args = r#"--x "a b""#;
    make_lnk(
        &lnk,
        notepad.to_str().unwrap(),
        args,
        sysdir().to_str().unwrap(),
        (shell32.to_str().unwrap(), 4),
    );
    let before = (
        fs::read(&lnk).unwrap(),
        fs::metadata(&lnk).unwrap().modified().unwrap(),
    );

    let item = read_dropped(&lnk).unwrap();

    assert_eq!(item.name, "Ünïcode app");
    let Target::Shortcut {
        original_path,
        resolved,
        args: a,
        workdir,
        ..
    } = &item.target
    else {
        panic!("expected shortcut, got {:?}", item.target);
    };
    assert_eq!(original_path, &lnk);
    assert_eq!(
        resolved
            .as_deref()
            .map(|p| p.to_string_lossy().to_lowercase()),
        Some(notepad.to_string_lossy().to_lowercase())
    );
    assert_eq!(a, args);
    assert_eq!(workdir.as_deref(), Some(sysdir().as_path()));
    match &item.icon {
        IconSource::Location { path, index } => {
            assert_eq!(
                path.to_string_lossy().to_lowercase(),
                shell32.to_string_lossy().to_lowercase()
            );
            assert_eq!(*index, 4);
        }
        other => panic!("icon {other:?}"),
    }
    assert_eq!(item.meta.ext.as_deref(), Some("exe"));
    let after = (
        fs::read(&lnk).unwrap(),
        fs::metadata(&lnk).unwrap().modified().unwrap(),
    );
    assert_eq!(before, after, "original shortcut must not be modified");
}

#[test]
fn parses_url_file() {
    com();
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("Docs site.url");
    fs::write(&p, "[InternetShortcut]\r\nURL=https://example.com/a?b=1\r\nIconFile=C:\\x.ico\r\nIconIndex=2\r\n").unwrap();
    let item = read_dropped(&p).unwrap();
    assert_eq!(item.name, "Docs site");
    assert_eq!(
        item.target,
        Target::Url {
            managed_path: Some(p.clone()),
            url: "https://example.com/a?b=1".into()
        }
    );
    assert_eq!(
        item.icon,
        IconSource::Location {
            path: PathBuf::from(r"C:\x.ico"),
            index: 2
        }
    );
    assert_eq!(item.meta.url.as_deref(), Some("https://example.com/a?b=1"));
}

#[test]
fn parses_folder_and_document() {
    com();
    let dir = tempfile::tempdir().unwrap();
    let sub = dir.path().join("Projects");
    fs::create_dir(&sub).unwrap();
    let it = read_dropped(&sub).unwrap();
    assert_eq!(it.name, "Projects");
    assert_eq!(it.meta.is_dir, Some(true));
    assert_eq!(it.target, Target::Path { path: sub.clone() });
    let doc = dir.path().join("report.pdf");
    fs::write(&doc, b"%PDF").unwrap();
    let it = read_dropped(&doc).unwrap();
    assert_eq!(it.name, "report");
    assert_eq!(it.meta.ext.as_deref(), Some("pdf"));
}

#[test]
fn missing_path_is_an_error() {
    com();
    assert!(read_dropped(Path::new(r"C:\definitely\not\here.lnk")).is_err());
}

#[test]
fn shortcut_check_distinguishes_copy_and_destination_and_restores_original_bytes() {
    use orbit::model::health::{Problem, restore_copy, scan};
    use orbit::model::store::Store;

    com();
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("app.exe");
    fs::write(&target, b"fixture").unwrap();
    let original = dir.path().join("Working profile.lnk");
    make_lnk(
        &original,
        target.to_str().unwrap(),
        "--profile work",
        dir.path().to_str().unwrap(),
        ("shell32.dll", 4),
    );
    let mut store = Store::open(&dir.path().join("orbit"));
    let id = store
        .add_batch(vec![read_dropped(&original).unwrap()])
        .added[0];
    let Target::Shortcut { managed_path, .. } = &store.item(id).unwrap().target else {
        panic!()
    };
    let copy = store.abs(managed_path);
    fs::remove_file(&copy).unwrap();
    fs::remove_file(target).unwrap();
    let findings = scan(&store.dir, &store.collection.items);
    assert_eq!(findings.len(), 2);
    assert_eq!(
        findings[0].problem,
        Problem::MissingCopy { can_restore: true }
    );
    assert_eq!(findings[1].problem, Problem::MissingTarget);
    restore_copy(&store, id).unwrap();
    assert_eq!(fs::read(&copy).unwrap(), fs::read(&original).unwrap());
    assert!(
        restore_copy(&store, id).is_err(),
        "an existing file must survive a retry"
    );
    let findings = scan(&store.dir, &store.collection.items);
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].problem, Problem::MissingTarget);
}

#[test]
fn locate_remembers_extensionless_files_and_dotted_folders_after_restart() {
    use orbit::model::store::Store;
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("LICENSE");
    let folder = dir.path().join("Project.v2");
    let link_named_folder = dir.path().join("archive.lnk");
    fs::create_dir(&link_named_folder).unwrap();
    assert!(matches!(
        read_dropped(&link_named_folder).unwrap().target,
        Target::Path { .. }
    ));
    fs::write(&file, b"fixture").unwrap();
    fs::create_dir(&folder).unwrap();
    let config = dir.path().join("orbit");
    let mut store = Store::open(&config);
    let ids = store
        .add_batch(vec![
            read_dropped(&file).unwrap(),
            read_dropped(&folder).unwrap(),
        ])
        .added;
    store.save().unwrap();
    fs::remove_file(file).unwrap();
    fs::remove_dir(folder).unwrap();
    let reopened = Store::open(&config);
    assert_eq!(reopened.item(ids[0]).unwrap().path_is_dir, Some(false));
    assert_eq!(reopened.item(ids[1]).unwrap().path_is_dir, Some(true));
    let mut legacy = serde_json::to_value(reopened.item(ids[0]).unwrap()).unwrap();
    legacy.as_object_mut().unwrap().remove("path_is_dir");
    let item: orbit::model::item::Item = serde_json::from_value(legacy).unwrap();
    assert_eq!(item.path_is_dir, None);
}
