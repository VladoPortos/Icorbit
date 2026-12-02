//! OLE drop target for the host window. Accepts files/folders/shortcuts (CF_HDROP) and web links
//! (UniformResourceLocatorW). The drop effect is LINK (or COPY), never MOVE, so the source item is
//! never moved or deleted. Events are queued in an [`Inbox`] and the window is woken.

use std::path::PathBuf;

use crate::platform::inbox::Inbox;
use windows::Win32::Foundation::{HWND, POINTL};
use windows::Win32::System::Com::{DVASPECT_CONTENT, FORMATETC, IDataObject, TYMED_HGLOBAL};
use windows::Win32::System::DataExchange::RegisterClipboardFormatW;
use windows::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
use windows::Win32::System::Ole::{
    DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_LINK, DROPEFFECT_NONE, IDropTarget, IDropTarget_Impl,
    ReleaseStgMedium,
};
use windows::Win32::System::SystemServices::MODIFIERKEYS_FLAGS;
use windows::Win32::UI::Shell::{DragQueryFileW, HDROP};
use windows::core::{Ref, implement, w};

pub const CF_HDROP: u16 = 15;

#[derive(Debug, Clone, PartialEq)]
pub enum DragEvent {
    Enter {
        compatible: bool,
    },
    Leave,
    Drop {
        paths: Vec<PathBuf>,
        urls: Vec<String>,
        x: i32,
        y: i32,
    },
}

#[implement(IDropTarget)]
pub struct DropTarget {
    hwnd: isize,
    msg: u32,
    inbox: Inbox<DragEvent>,
    compatible: std::cell::Cell<bool>,
}

impl DropTarget {
    /// Events are queued in `inbox`; `msg` is posted to `hwnd` as a wake-up.
    pub fn new_target(hwnd: HWND, msg: u32, inbox: Inbox<DragEvent>) -> IDropTarget {
        DropTarget {
            hwnd: hwnd.0 as isize,
            msg,
            inbox,
            compatible: std::cell::Cell::new(false),
        }
        .into()
    }

    fn post(&self, e: DragEvent) {
        self.inbox.push_and_wake(e, self.hwnd, self.msg);
    }
}

fn url_format() -> u16 {
    // SAFETY: registering (or looking up) a named clipboard format.
    unsafe { RegisterClipboardFormatW(w!("UniformResourceLocatorW")) as u16 }
}

fn fmt(cf: u16) -> FORMATETC {
    FORMATETC {
        cfFormat: cf,
        ptd: std::ptr::null_mut(),
        dwAspect: DVASPECT_CONTENT.0,
        lindex: -1,
        tymed: TYMED_HGLOBAL.0 as u32,
    }
}

fn has_format(data: &IDataObject, cf: u16) -> bool {
    // SAFETY: QueryGetData only inspects the format.
    unsafe { data.QueryGetData(&fmt(cf)).is_ok() }
}

fn is_compatible(data: &IDataObject) -> bool {
    has_format(data, CF_HDROP) || has_format(data, url_format())
}

fn read_paths(data: &IDataObject) -> Vec<PathBuf> {
    let mut out = Vec::new();
    // SAFETY: GetData returns a medium we release; DragQueryFileW reads the HDROP.
    unsafe {
        let Ok(mut medium) = data.GetData(&fmt(CF_HDROP)) else {
            return out;
        };
        let hdrop = HDROP(medium.u.hGlobal.0);
        let n = DragQueryFileW(hdrop, u32::MAX, None);
        for i in 0..n {
            let len = DragQueryFileW(hdrop, i, None) as usize;
            let mut buf = vec![0u16; len + 1];
            let got = DragQueryFileW(hdrop, i, Some(&mut buf)) as usize;
            out.push(PathBuf::from(String::from_utf16_lossy(&buf[..got])));
        }
        ReleaseStgMedium(&mut medium);
    }
    out
}

fn read_url(data: &IDataObject) -> Option<String> {
    // SAFETY: GetData medium locked/unlocked and released.
    unsafe {
        let mut medium = data.GetData(&fmt(url_format())).ok()?;
        let g = medium.u.hGlobal;
        let p = GlobalLock(g) as *const u16;
        let s = if p.is_null() {
            None
        } else {
            // The source need not NUL-terminate: never read past the allocation.
            let max = (GlobalSize(g) / 2).min(8192);
            let mut len = 0;
            while len < max && *p.add(len) != 0 {
                len += 1;
            }
            Some(String::from_utf16_lossy(std::slice::from_raw_parts(p, len)))
        };
        let _ = GlobalUnlock(g);
        ReleaseStgMedium(&mut medium);
        s.and_then(|s| crate::platform::shortcut::safe_url(&s))
    }
}

/// Writes the chosen effect through OLE's in/out pointer (ignored when null).
///
/// # Safety
/// `effect` must be null or valid for reads and writes.
unsafe fn apply_effect(effect: *mut DROPEFFECT, compatible: bool) {
    // SAFETY: guaranteed by the caller.
    if let Some(e) = unsafe { effect.as_mut() } {
        *e = choose_effect(*e, compatible);
    }
}

/// LINK when allowed (the source keeps its file), otherwise COPY; never MOVE.
fn choose_effect(allowed: DROPEFFECT, compatible: bool) -> DROPEFFECT {
    if !compatible {
        DROPEFFECT_NONE
    } else if allowed.0 & DROPEFFECT_LINK.0 != 0 {
        DROPEFFECT_LINK
    } else if allowed.0 & DROPEFFECT_COPY.0 != 0 {
        DROPEFFECT_COPY
    } else {
        DROPEFFECT_NONE
    }
}

// The COM trait signature (raw `*mut DROPEFFECT`) is fixed by windows-rs; OLE guarantees the pointer.
#[allow(clippy::not_unsafe_ptr_arg_deref)]
impl IDropTarget_Impl for DropTarget_Impl {
    fn DragEnter(
        &self,
        data: Ref<IDataObject>,
        _keys: MODIFIERKEYS_FLAGS,
        _pt: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> windows::core::Result<()> {
        let compatible = data.as_ref().is_some_and(is_compatible);
        self.compatible.set(compatible);
        // SAFETY: OLE passes a valid in/out pointer.
        unsafe { apply_effect(effect, compatible) };
        self.post(DragEvent::Enter { compatible });
        Ok(())
    }

    fn DragOver(
        &self,
        _keys: MODIFIERKEYS_FLAGS,
        _pt: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> windows::core::Result<()> {
        // SAFETY: as above.
        unsafe { apply_effect(effect, self.compatible.get()) };
        Ok(())
    }

    fn DragLeave(&self) -> windows::core::Result<()> {
        self.post(DragEvent::Leave);
        Ok(())
    }

    fn Drop(
        &self,
        data: Ref<IDataObject>,
        _keys: MODIFIERKEYS_FLAGS,
        pt: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> windows::core::Result<()> {
        let (paths, urls) = match data.as_ref() {
            Some(d) => {
                let paths = read_paths(d);
                let urls = if paths.is_empty() {
                    read_url(d).into_iter().collect()
                } else {
                    Vec::new()
                };
                (paths, urls)
            }
            None => (Vec::new(), Vec::new()),
        };
        let compatible = !(paths.is_empty() && urls.is_empty());
        // SAFETY: as above.
        unsafe { apply_effect(effect, compatible) };
        self.post(DragEvent::Leave);
        if compatible {
            self.post(DragEvent::Drop {
                paths,
                urls,
                x: pt.x,
                y: pt.y,
            });
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::Ole::DROPEFFECT_MOVE;

    #[test]
    fn never_moves_the_source() {
        let all = DROPEFFECT(DROPEFFECT_COPY.0 | DROPEFFECT_MOVE.0 | DROPEFFECT_LINK.0);
        assert_eq!(choose_effect(all, true), DROPEFFECT_LINK);
        let copy_move = DROPEFFECT(DROPEFFECT_COPY.0 | DROPEFFECT_MOVE.0);
        assert_eq!(choose_effect(copy_move, true), DROPEFFECT_COPY);
        assert_eq!(choose_effect(DROPEFFECT_MOVE, true), DROPEFFECT_NONE);
        assert_eq!(choose_effect(all, false), DROPEFFECT_NONE);
    }
}
