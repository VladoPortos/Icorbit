//! Drives the OLE drop target with a real shell data object (two temp files) and checks what it
//! posts to the window.

use std::fs;
use std::path::PathBuf;

use orbit::platform::dragdrop::{DragEvent, DropTarget};
use orbit::platform::inbox::Inbox;
use windows::Win32::Foundation::{HWND, POINTL};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, IDataObject};
use windows::Win32::System::Ole::{DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_LINK, DROPEFFECT_MOVE};
use windows::Win32::System::SystemServices::MODIFIERKEYS_FLAGS;
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{
    BHID_DataObject, ILFree, SHCreateShellItemArrayFromIDLists, SHParseDisplayName,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, HWND_MESSAGE, MSG, PM_REMOVE, PeekMessageW, WINDOW_EX_STYLE,
    WINDOW_STYLE, WM_APP,
};
use windows::core::{HSTRING, w};

const MSG_ID: u32 = WM_APP + 3;

#[test]
fn drop_of_two_files_posts_paths_and_links_without_moving() {
    // SAFETY: test-thread COM/window setup; all objects released at the end.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let dir = tempfile::tempdir().unwrap();
        let files: Vec<PathBuf> = ["a b.txt", "Ünï.lnk"]
            .iter()
            .map(|n| dir.path().join(n))
            .collect();
        for f in &files {
            fs::write(f, b"x").unwrap();
        }
        let mut pidls: Vec<*mut ITEMIDLIST> = Vec::new();
        for f in &files {
            let mut p = std::ptr::null_mut();
            SHParseDisplayName(&HSTRING::from(f.as_path()), None, &mut p, 0, None).unwrap();
            pidls.push(p);
        }
        let consts: Vec<*const ITEMIDLIST> = pidls.iter().map(|p| *p as *const _).collect();
        let array = SHCreateShellItemArrayFromIDLists(&consts).unwrap();
        let data: IDataObject = array.BindToHandler(None, &BHID_DataObject).unwrap();

        let hwnd: HWND = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("STATIC"),
            w!(""),
            WINDOW_STYLE(0),
            0,
            0,
            0,
            0,
            Some(HWND_MESSAGE),
            None,
            None,
            None,
        )
        .unwrap();
        let inbox: Inbox<DragEvent> = Inbox::default();
        let target = DropTarget::new_target(hwnd, MSG_ID, inbox.clone());
        let pt = POINTL { x: 10, y: 20 };
        let mut effect = DROPEFFECT(DROPEFFECT_COPY.0 | DROPEFFECT_MOVE.0 | DROPEFFECT_LINK.0);
        target
            .DragEnter(&data, MODIFIERKEYS_FLAGS(0), pt, &mut effect)
            .unwrap();
        assert_eq!(effect, DROPEFFECT_LINK);
        let mut effect = DROPEFFECT(DROPEFFECT_COPY.0 | DROPEFFECT_MOVE.0 | DROPEFFECT_LINK.0);
        target
            .Drop(&data, MODIFIERKEYS_FLAGS(0), pt, &mut effect)
            .unwrap();
        assert_eq!(effect, DROPEFFECT_LINK, "never MOVE");

        // Messages are only wake-ups; the events themselves wait in the inbox, so nothing is lost
        // if the app cannot handle a message at that moment.
        let mut wakeups = 0;
        let mut msg = MSG::default();
        while PeekMessageW(&mut msg, Some(hwnd), MSG_ID, MSG_ID, PM_REMOVE).as_bool() {
            assert_eq!(msg.lParam.0, 0, "no ownership passed through lParam");
            wakeups += 1;
        }
        assert!(wakeups >= 1);
        let events: Vec<DragEvent> = inbox.drain();
        assert_eq!(events.len(), 3, "{events:?}");
        assert_eq!(events[0], DragEvent::Enter { compatible: true });
        assert_eq!(events[1], DragEvent::Leave);
        match &events[2] {
            DragEvent::Drop { paths, urls, x, y } => {
                let mut got: Vec<String> = paths
                    .iter()
                    .map(|p| p.to_string_lossy().to_lowercase())
                    .collect();
                let mut want: Vec<String> = files
                    .iter()
                    .map(|p| p.to_string_lossy().to_lowercase())
                    .collect();
                got.sort();
                want.sort();
                assert_eq!(got, want);
                assert!(urls.is_empty());
                assert_eq!((*x, *y), (10, 20));
            }
            other => panic!("{other:?}"),
        }
        assert!(files.iter().all(|f| f.exists()), "sources untouched");
        for p in pidls {
            ILFree(Some(p));
        }
        let _ = DestroyWindow(hwnd);
    }
}
