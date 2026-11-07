//! A restored plain-file item becomes a real Windows shortcut to that file.

use std::fs;

use orbit::model::item::Target;
use orbit::platform::desktop::{Desktops, Plan, execute};
use orbit::platform::shortcut::read_dropped;
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};

#[test]
fn link_plan_creates_a_shortcut_that_opens_the_target() {
    // SAFETY: test-thread COM init.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }
    let tmp = tempfile::tempdir().unwrap();
    let desk = tmp.path().join("Desktop");
    fs::create_dir(&desk).unwrap();
    let target = tmp.path().join("report.txt");
    fs::write(&target, b"hello").unwrap();
    let d = Desktops {
        user: desk.clone(),
        public: None,
    };
    let dest = desk.join("report.lnk");
    let made = execute(
        &Plan::Link {
            target: target.clone(),
            dest: dest.clone(),
        },
        &d,
    )
    .unwrap();
    assert_eq!(made, dest);
    let back = read_dropped(&dest).unwrap();
    match back.target {
        Target::Shortcut { resolved, .. } => {
            assert_eq!(resolved.as_deref(), Some(target.as_path()))
        }
        t => panic!("{t:?}"),
    }
    assert_eq!(fs::read(&target).unwrap(), b"hello", "target untouched");
}
