//! Notification-area icon with a small native menu, and the global hotkey.

use windows::Win32::Foundation::{HWND, LPARAM, POINT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    HOT_KEY_MODIFIERS, RegisterHotKey, UnregisterHotKey,
};
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW, Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyMenu, GetCursorPos, HICON, LoadIconW, MF_GRAYED,
    MF_SEPARATOR, MF_STRING, PostMessageW, RegisterWindowMessageW, SetForegroundWindow,
    TPM_BOTTOMALIGN, TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenu, WM_NULL,
};
use windows::core::{HSTRING, PCWSTR, w};

use crate::model::settings::Hotkey;

const MOD_NOREPEAT: u32 = 0x4000;
pub const HOTKEY_ID: i32 = 1;

/// Registers the global hotkey on `hwnd` (replacing any previous registration).
pub fn register_hotkey(hwnd: HWND, hk: Hotkey) -> windows::core::Result<()> {
    // SAFETY: plain registration calls for our own window.
    unsafe {
        let _ = UnregisterHotKey(Some(hwnd), HOTKEY_ID);
        RegisterHotKey(
            Some(hwnd),
            HOTKEY_ID,
            HOT_KEY_MODIFIERS(hk.mods | MOD_NOREPEAT),
            hk.vk,
        )
    }
}

pub fn unregister_hotkey(hwnd: HWND) {
    // SAFETY: as above.
    unsafe {
        let _ = UnregisterHotKey(Some(hwnd), HOTKEY_ID);
    }
}

pub enum MenuItem<'a> {
    Item {
        id: u32,
        label: &'a str,
        enabled: bool,
    },
    Separator,
}

pub struct Tray {
    hwnd: HWND,
    callback: u32,
    icon: HICON,
    /// `TaskbarCreated` broadcast id: re-add the icon when Explorer restarts.
    pub taskbar_created: u32,
}

impl Tray {
    pub fn new(hwnd: HWND, callback: u32) -> Tray {
        // SAFETY: loading our embedded icon resource (id 1) and a registered message id.
        let (icon, taskbar_created) = unsafe {
            let hinst = GetModuleHandleW(None).ok();
            let icon = hinst
                .and_then(|h| LoadIconW(Some(h.into()), PCWSTR(1 as _)).ok())
                .unwrap_or_default();
            (icon, RegisterWindowMessageW(w!("TaskbarCreated")))
        };
        let t = Tray {
            hwnd,
            callback,
            icon,
            taskbar_created,
        };
        t.add();
        t
    }

    fn data(&self) -> NOTIFYICONDATAW {
        let mut d = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: 1,
            uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
            uCallbackMessage: self.callback,
            hIcon: self.icon,
            ..Default::default()
        };
        for (dst, src) in d.szTip.iter_mut().zip("Orbit".encode_utf16()) {
            *dst = src;
        }
        d
    }

    pub fn add(&self) {
        // SAFETY: valid NOTIFYICONDATAW for our window.
        if !unsafe { Shell_NotifyIconW(NIM_ADD, &self.data()) }.as_bool() {
            log::warn!("tray icon could not be added (taskbar not ready?)");
        }
    }

    pub fn remove(&self) {
        // SAFETY: as above.
        unsafe {
            let _ = Shell_NotifyIconW(NIM_DELETE, &self.data());
        }
    }

    /// Shows a popup menu at the cursor; returns the chosen id.
    pub fn menu(&self, items: &[MenuItem]) -> Option<u32> {
        // SAFETY: standard popup-menu sequence; the menu is destroyed before returning.
        unsafe {
            let m = CreatePopupMenu().ok()?;
            for it in items {
                match it {
                    MenuItem::Item { id, label, enabled } => {
                        let flags = if *enabled {
                            MF_STRING
                        } else {
                            MF_STRING | MF_GRAYED
                        };
                        let _ = AppendMenuW(m, flags, *id as usize, &HSTRING::from(*label));
                    }
                    MenuItem::Separator => {
                        let _ = AppendMenuW(m, MF_SEPARATOR, 0, PCWSTR::null());
                    }
                }
            }
            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            let _ = SetForegroundWindow(self.hwnd);
            let cmd = TrackPopupMenu(
                m,
                TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_BOTTOMALIGN,
                pt.x,
                pt.y,
                None,
                self.hwnd,
                None,
            );
            let _ = PostMessageW(Some(self.hwnd), WM_NULL, WPARAM(0), LPARAM(0));
            let _ = DestroyMenu(m);
            (cmd.0 > 0).then_some(cmd.0 as u32)
        }
    }
}
