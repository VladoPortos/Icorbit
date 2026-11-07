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
    assert!(it.meta.is_dir);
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
