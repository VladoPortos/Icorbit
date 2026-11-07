use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::Duration;

use orbit::model::item::{IconSource, ItemId, Target};
use orbit::platform::icons::{IconCache, WorkerResult};
use orbit::platform::launch::{LaunchSpec, launch};

#[test]
fn launch_missing_target_returns_error_and_no_panic() {
    let spec = LaunchSpec {
        file: r"C:\definitely\not\here\x.exe".into(),
        params: None,
        dir: None,
    };
    let err = launch(&spec).unwrap_err();
    assert!(err.code != 0);
    assert!(!err.message.is_empty());
}

#[test]
fn launch_spec_uses_managed_shortcut_and_urls() {
    let store = Path::new(r"C:\Users\u\AppData\Roaming\Orbit");
    let sc = Target::Shortcut {
        managed_path: PathBuf::from(r"links\3.lnk"),
        original_path: PathBuf::from(r"C:\Users\u\Desktop\App.lnk"),
        resolved: Some(PathBuf::from(r"C:\App\app.exe")),
        args: "--x".into(),
        workdir: None,
    };
    let s = LaunchSpec::for_target(&sc, store);
    assert_eq!(s.file, store.join(r"links\3.lnk").to_string_lossy());
    assert_eq!(s.params, None, "arguments live inside the managed .lnk");

    let url = Target::Url {
        managed_path: None,
        url: "https://example.com".into(),
    };
    assert_eq!(
        LaunchSpec::for_target(&url, store).file,
        "https://example.com"
    );

    let p = Target::Path {
        path: PathBuf::from(r"D:\Docs"),
    };
    let s = LaunchSpec::for_target(&p, store);
    assert_eq!(s.file, r"D:\Docs");
}

#[test]
fn icon_extracted_and_cached_for_notepad() {
    let cache = tempfile::tempdir().unwrap();
    let (tx, rx) = mpsc::channel();
    let worker = IconCache::spawn(cache.path().to_path_buf(), move |r| {
        let _ = tx.send(r);
    });
    let notepad = PathBuf::from(std::env::var("SystemRoot").unwrap()).join(r"System32\notepad.exe");
    let src = IconSource::Shell { path: notepad };
    worker.request_icon(ItemId(1), src.clone(), 256);
    let first = match rx.recv_timeout(Duration::from_secs(10)).unwrap() {
        WorkerResult::Icon(i) => i,
        other => panic!("{other:?}"),
    };
    assert_eq!(first.id, ItemId(1));
    assert!(!first.cached);
    assert!(first.width >= 32 && first.height >= 32);
    assert_eq!(first.bgra.len(), (first.width * first.height * 4) as usize);
    assert!(
        first.bgra.chunks(4).any(|p| p[3] > 0),
        "icon has visible pixels"
    );
    let pngs = std::fs::read_dir(cache.path())
        .unwrap()
        .filter_map(Result::ok)
        .filter(|e| e.path().extension().is_some_and(|x| x == "png"))
        .count();
    assert_eq!(pngs, 1);

    worker.request_icon(ItemId(2), src, 256);
    let second = match rx.recv_timeout(Duration::from_secs(10)).unwrap() {
        WorkerResult::Icon(i) => i,
        other => panic!("{other:?}"),
    };
    assert!(second.cached);
    assert_eq!((second.width, second.height), (first.width, first.height));
    assert_eq!(second.bgra, first.bgra);
}

#[test]
fn location_icon_and_exists_check() {
    let cache = tempfile::tempdir().unwrap();
    let (tx, rx) = mpsc::channel();
    let worker = IconCache::spawn(cache.path().to_path_buf(), move |r| {
        let _ = tx.send(r);
    });
    let shell32 = PathBuf::from(std::env::var("SystemRoot").unwrap()).join(r"System32\shell32.dll");
    worker.request_icon(
        ItemId(7),
        IconSource::Location {
            path: shell32,
            index: 4,
        },
        256,
    );
    match rx.recv_timeout(Duration::from_secs(10)).unwrap() {
        WorkerResult::Icon(i) => assert!(i.bgra.chunks(4).any(|p| p[3] > 0)),
        other => panic!("{other:?}"),
    }
    worker.check_exists(ItemId(8), Some(PathBuf::from(r"C:\definitely\not\here")));
    match rx.recv_timeout(Duration::from_secs(10)).unwrap() {
        WorkerResult::Exists { id, exists } => assert!(id == ItemId(8) && !exists),
        other => panic!("{other:?}"),
    }
}

#[test]
fn file_targets_start_in_their_own_folder() {
    let dir = tempfile::tempdir().unwrap();
    let exe = dir.path().join("tool.exe");
    std::fs::write(&exe, b"MZ").unwrap();
    let store = Path::new(r"C:\Orbit");
    let s = LaunchSpec::for_target(&Target::Path { path: exe.clone() }, store);
    assert_eq!(
        s.dir.as_deref(),
        Some(dir.path()),
        "portable tools expect their folder as working directory"
    );
    let folder = LaunchSpec::for_target(
        &Target::Path {
            path: dir.path().to_path_buf(),
        },
        store,
    );
    assert_eq!(folder.dir, None, "folders open as themselves");
}
