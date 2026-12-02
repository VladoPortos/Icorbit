//! System queries and settings: monitors/DPI, reduced motion, clipboard text.

use std::path::PathBuf;

use windows::Win32::Foundation::{
    ERROR_FILE_NOT_FOUND, ERROR_SUCCESS, HANDLE, HGLOBAL, HWND, LPARAM, POINT, RECT,
};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, COLORONCOLOR, CreateCompatibleBitmap, CreateCompatibleDC,
    DIB_RGB_COLORS, DeleteDC, DeleteObject, EnumDisplayMonitors, GetDC, GetDIBits, GetMonitorInfoW,
    HDC, HMONITOR, MONITOR_DEFAULTTONEAREST, MONITORINFO, MONITORINFOEXW, MonitorFromPoint,
    ReleaseDC, SRCCOPY, SelectObject, SetStretchBltMode, StretchBlt,
};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree};
use windows::Win32::System::DataExchange::{CloseClipboard, GetClipboardData, OpenClipboard};
use windows::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_SET_VALUE, REG_OPTION_NON_VOLATILE, REG_SZ, RRF_RT_REG_SZ,
    RegCloseKey, RegCreateKeyExW, RegDeleteValueW, RegGetValueW, RegSetValueExW,
};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::{
    ABM_NEW, ABM_REMOVE, APPBARDATA, FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM, FOS_OVERWRITEPROMPT,
    FOS_PICKFOLDERS, FileOpenDialog, FileSaveDialog, IFileDialog, IFileOpenDialog, IFileSaveDialog,
    SHAppBarMessage, SIGDN_FILESYSPATH,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, FindWindowExW, FindWindowW, GUITHREADINFO, GetClassNameW, GetCursorPos,
    GetForegroundWindow, GetGUIThreadInfo, GetShellWindow, GetWindowRect, GetWindowThreadProcessId,
    IsWindowVisible, MONITORINFOF_PRIMARY, SPI_GETCLIENTAREAANIMATION, SW_HIDE, SW_SHOW,
    SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, ShowWindow, SystemParametersInfoW, WindowFromPoint,
};
use windows::core::BOOL;
use windows::core::{HSTRING, Interface, PCWSTR, w};

use crate::layout::RectF;
use crate::layout::placement::MonitorInfo;

const CF_UNICODETEXT: u32 = 13;

fn rect_f(r: &RECT) -> RectF {
    RectF::new(
        r.left as f32,
        r.top as f32,
        (r.right - r.left) as f32,
        (r.bottom - r.top) as f32,
    )
}

fn monitor_info(h: HMONITOR) -> Option<MonitorInfo> {
    let mut mi = MONITORINFOEXW::default();
    mi.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
    // SAFETY: MONITORINFOEXW is a valid MONITORINFO extension with cbSize set.
    unsafe {
        if !GetMonitorInfoW(h, &mut mi as *mut _ as *mut MONITORINFO).as_bool() {
            return None;
        }
        let (mut dx, mut dy) = (96, 96);
        let _ = GetDpiForMonitor(h, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
        let end = mi
            .szDevice
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(mi.szDevice.len());
        Some(MonitorInfo {
            id: String::from_utf16_lossy(&mi.szDevice[..end]),
            work: rect_f(&mi.monitorInfo.rcWork),
            dpi: dx.max(96),
            primary: mi.monitorInfo.dwFlags & MONITORINFOF_PRIMARY != 0,
        })
    }
}

unsafe extern "system" fn enum_proc(h: HMONITOR, _: HDC, _: *mut RECT, data: LPARAM) -> BOOL {
    // SAFETY: `data` is the &mut Vec passed by `monitors()` for the duration of the enumeration.
    let v = unsafe { &mut *(data.0 as *mut Vec<MonitorInfo>) };
    if let Some(m) = monitor_info(h) {
        v.push(m);
    }
    BOOL(1)
}

pub fn monitors() -> Vec<MonitorInfo> {
    let mut v: Vec<MonitorInfo> = Vec::new();
    // SAFETY: the callback only runs during this call while `v` is alive.
    unsafe {
        let _ = EnumDisplayMonitors(
            None,
            None,
            Some(enum_proc),
            LPARAM(&mut v as *mut _ as isize),
        );
    }
    v
}

/// Monitor containing (or nearest to) a pixel point.
pub fn monitor_at(x: i32, y: i32) -> Option<MonitorInfo> {
    // SAFETY: plain query.
    let h = unsafe { MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST) };
    monitor_info(h)
}

/// True when Windows animation effects are turned off.
pub fn reduced_motion() -> bool {
    let mut on = BOOL(1);
    // SAFETY: SPI_GETCLIENTAREAANIMATION writes a BOOL.
    let ok = unsafe {
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            Some(&mut on as *mut _ as *mut _),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    ok.is_ok() && !on.as_bool()
}

// ---- desktop icons ------------------------------------------------------------------------

unsafe extern "system" fn find_defview(hwnd: HWND, out: LPARAM) -> BOOL {
    // SAFETY: `out` points to the Option<HWND> owned by `desktop_listview` during enumeration.
    unsafe {
        if let Ok(dv) = FindWindowExW(Some(hwnd), None, w!("SHELLDLL_DefView"), PCWSTR::null()) {
            *(out.0 as *mut Option<HWND>) = Some(dv);
            return BOOL(0);
        }
    }
    BOOL(1)
}

/// The desktop's icon list view (child of SHELLDLL_DefView under Progman or a WorkerW).
/// True while a drag-and-drop (OLE `DoDragDrop`) is in progress anywhere on the desktop.
/// During such a drag the mouse capture of the foreground thread belongs to OLE's tracking
/// window (class `CLIPBRDWNDCLASS`); ordinary mouse drags (moving a window, selecting text) don't
/// have it, so this doesn't fire for those.
pub fn ole_drag_in_progress() -> bool {
    let tracking = |thread: u32| {
        let mut info = GUITHREADINFO {
            cbSize: size_of::<GUITHREADINFO>() as u32,
            ..Default::default()
        };
        // SAFETY: plain queries with a correctly sized struct and a local buffer.
        unsafe {
            if GetGUIThreadInfo(thread, &mut info).is_err() || info.hwndCapture.is_invalid() {
                return false;
            }
            let mut buf = [0u16; 64];
            let n = GetClassNameW(info.hwndCapture, &mut buf);
            n > 0 && String::from_utf16_lossy(&buf[..n as usize]) == "CLIPBRDWNDCLASS"
        }
    };
    // The drag source is normally the foreground thread (the user clicked it to start the
    // drag); also check the thread under the pointer in case activation didn't happen.
    if tracking(0) {
        return true;
    }
    let mut pt = POINT::default();
    // SAFETY: trivial queries; the window handle is only used to look up its thread.
    unsafe {
        if GetCursorPos(&mut pt).is_err() {
            return false;
        }
        let hwnd = WindowFromPoint(pt);
        let thread = GetWindowThreadProcessId(hwnd, None);
        thread != 0 && tracking(thread)
    }
}

pub fn desktop_listview() -> Option<HWND> {
    // SAFETY: window lookups only.
    unsafe {
        let progman = FindWindowW(w!("Progman"), PCWSTR::null()).ok();
        let mut defview = progman.and_then(|p| {
            FindWindowExW(Some(p), None, w!("SHELLDLL_DefView"), PCWSTR::null()).ok()
        });
        if defview.is_none() {
            let _ = EnumWindows(Some(find_defview), LPARAM(&mut defview as *mut _ as isize));
        }
        FindWindowExW(defview, None, w!("SysListView32"), PCWSTR::null()).ok()
    }
}

pub fn desktop_icons_visible() -> Option<bool> {
    // SAFETY: visibility query.
    desktop_listview().map(|h| unsafe { IsWindowVisible(h) }.as_bool())
}

/// Shows or hides the desktop icon view without touching the user's persistent setting.
pub fn set_desktop_icons_visible(visible: bool) -> bool {
    let Some(h) = desktop_listview() else {
        return false;
    };
    // SAFETY: changing the visibility of the desktop list view window.
    unsafe {
        let _ = ShowWindow(h, if visible { SW_SHOW } else { SW_HIDE });
    }
    true
}

// ---- full-screen detection ------------------------------------------------------------------

/// Registers an (unpositioned) appbar so the shell sends ABN_FULLSCREENAPP to `callback`.
/// No screen space is reserved because the bar never sets a position.
pub fn register_fullscreen_notifications(hwnd: HWND, callback: u32) {
    let mut d = APPBARDATA {
        cbSize: size_of::<APPBARDATA>() as u32,
        hWnd: hwnd,
        uCallbackMessage: callback,
        ..Default::default()
    };
    // SAFETY: valid APPBARDATA for our window.
    unsafe { SHAppBarMessage(ABM_NEW, &mut d) };
}

pub fn unregister_fullscreen_notifications(hwnd: HWND) {
    let mut d = APPBARDATA {
        cbSize: size_of::<APPBARDATA>() as u32,
        hWnd: hwnd,
        ..Default::default()
    };
    // SAFETY: as above.
    unsafe { SHAppBarMessage(ABM_REMOVE, &mut d) };
}

/// True if the foreground window (not the desktop) covers the whole monitor at `(x, y)`.
pub fn fullscreen_app_on_monitor(x: i32, y: i32) -> bool {
    // SAFETY: window/monitor queries only.
    unsafe {
        let fg = GetForegroundWindow();
        if fg.is_invalid() || fg == GetShellWindow() {
            return false;
        }
        let mut cls = [0u16; 64];
        let n = GetClassNameW(fg, &mut cls) as usize;
        let class = String::from_utf16_lossy(&cls[..n]);
        if class == "Progman" || class == "WorkerW" {
            return false;
        }
        let mut r = RECT::default();
        if GetWindowRect(fg, &mut r).is_err() {
            return false;
        }
        let h = MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if !GetMonitorInfoW(h, &mut mi).as_bool() {
            return false;
        }
        let m = mi.rcMonitor;
        r.left <= m.left && r.top <= m.top && r.right >= m.right && r.bottom >= m.bottom
    }
}

const RUN_KEY: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Run");

/// Sets (`Some`) or removes (`None`) a per-user sign-in command. HKCU only: no admin needed.
pub fn set_autostart(name: &str, command: Option<&str>) -> anyhow::Result<()> {
    // SAFETY: registry calls with valid handles/strings; the key is closed before returning.
    unsafe {
        let mut key = HKEY::default();
        let err = RegCreateKeyExW(
            HKEY_CURRENT_USER,
            RUN_KEY,
            None,
            None,
            REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE,
            None,
            &mut key,
            None,
        );
        if err != ERROR_SUCCESS {
            anyhow::bail!("open Run key: {err:?}");
        }
        let name = HSTRING::from(name);
        let r = match command {
            Some(cmd) => {
                let wide: Vec<u16> = cmd.encode_utf16().chain(std::iter::once(0)).collect();
                let bytes = std::slice::from_raw_parts(wide.as_ptr().cast::<u8>(), wide.len() * 2);
                RegSetValueExW(key, &name, None, REG_SZ, Some(bytes))
            }
            None => match RegDeleteValueW(key, &name) {
                ERROR_FILE_NOT_FOUND => ERROR_SUCCESS,
                e => e,
            },
        };
        let _ = RegCloseKey(key);
        if r != ERROR_SUCCESS {
            anyhow::bail!("write Run value: {r:?}");
        }
    }
    Ok(())
}

pub fn autostart_command(name: &str) -> Option<String> {
    let mut buf = vec![0u16; 1024];
    let mut size = (buf.len() * 2) as u32;
    // SAFETY: buffer and size describe the same allocation.
    let err = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            RUN_KEY,
            &HSTRING::from(name),
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr().cast()),
            Some(&mut size),
        )
    };
    if err != ERROR_SUCCESS {
        return None;
    }
    let len = (size as usize / 2).saturating_sub(1);
    Some(String::from_utf16_lossy(&buf[..len.min(buf.len())]))
}

/// What kind of path a file dialog returns.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pick {
    File,
    Folder,
    Save,
}

/// Shows a modal common file dialog owned by `owner`. Returns `None` when cancelled.
/// `filters` are (label, pattern) pairs, e.g. `("Icons", "*.ico;*.png")`.
pub fn file_dialog(
    owner: HWND,
    kind: Pick,
    title: &str,
    filters: &[(&str, &str)],
    default_name: Option<&str>,
) -> Option<PathBuf> {
    // SAFETY: COM dialog usage on the UI thread; strings outlive the calls; the returned path
    // buffer is freed with CoTaskMemFree.
    unsafe {
        let dialog: IFileDialog = if kind == Pick::Save {
            CoCreateInstance::<_, IFileSaveDialog>(&FileSaveDialog, None, CLSCTX_INPROC_SERVER)
                .ok()?
                .cast()
                .ok()?
        } else {
            CoCreateInstance::<_, IFileOpenDialog>(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)
                .ok()?
                .cast()
                .ok()?
        };
        let mut opts = dialog.GetOptions().ok()? | FOS_FORCEFILESYSTEM;
        match kind {
            Pick::Folder => opts |= FOS_PICKFOLDERS,
            Pick::File => opts |= FOS_FILEMUSTEXIST,
            Pick::Save => opts |= FOS_OVERWRITEPROMPT,
        }
        dialog.SetOptions(opts).ok()?;
        let _ = dialog.SetTitle(&HSTRING::from(title));
        let wide: Vec<(HSTRING, HSTRING)> = filters
            .iter()
            .map(|(n, s)| (HSTRING::from(*n), HSTRING::from(*s)))
            .collect();
        let specs: Vec<COMDLG_FILTERSPEC> = wide
            .iter()
            .map(|(n, s)| COMDLG_FILTERSPEC {
                pszName: PCWSTR(n.as_ptr()),
                pszSpec: PCWSTR(s.as_ptr()),
            })
            .collect();
        if !specs.is_empty() && kind != Pick::Folder {
            let _ = dialog.SetFileTypes(&specs);
        }
        if let Some(n) = default_name {
            let _ = dialog.SetFileName(&HSTRING::from(n));
        }
        if kind == Pick::Save {
            let _ = dialog.SetDefaultExtension(w!("json"));
        }
        dialog.Show(Some(owner)).ok()?;
        let item = dialog.GetResult().ok()?;
        let p = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const _));
        s.map(PathBuf::from)
    }
}

/// A picture of the screen rectangle `(x, y, w, h)` (pixels), shrunk to 1/`shrink` of its size:
/// width, height and opaque premultiplied BGRA rows, top-down. Used only for a blurred
/// backdrop, so point sampling is fine and keeps it fast.
pub fn capture_screen(x: i32, y: i32, w: i32, h: i32, shrink: i32) -> Option<(u32, u32, Vec<u8>)> {
    let (sw, sh) = (w / shrink.max(1), h / shrink.max(1));
    if sw <= 0 || sh <= 0 {
        return None;
    }
    // SAFETY: GDI objects created here are selected out and deleted again; the pixel buffer
    // is sized for the rows requested.
    unsafe {
        let screen = GetDC(None);
        if screen.is_invalid() {
            return None;
        }
        let mem = CreateCompatibleDC(Some(screen));
        let bmp = CreateCompatibleBitmap(screen, sw, sh);
        let old = SelectObject(mem, bmp.into());
        SetStretchBltMode(mem, COLORONCOLOR);
        let copied = StretchBlt(mem, 0, 0, sw, sh, Some(screen), x, y, w, h, SRCCOPY).as_bool();
        SelectObject(mem, old);
        let mut bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: sw,
                biHeight: -sh,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut buf = vec![0u8; (sw * sh * 4) as usize];
        let lines = GetDIBits(
            mem,
            bmp,
            0,
            sh as u32,
            Some(buf.as_mut_ptr().cast()),
            &mut bmi,
            DIB_RGB_COLORS,
        );
        let _ = DeleteObject(bmp.into());
        let _ = DeleteDC(mem);
        ReleaseDC(None, screen);
        if !copied || lines == 0 {
            return None;
        }
        // The screen has no alpha; GDI leaves that byte at 0.
        buf.chunks_exact_mut(4).for_each(|p| p[3] = 255);
        Some((sw as u32, sh as u32, buf))
    }
}

/// Full path of Explorer, so a program named `explorer.exe` in the working directory or on
/// the search path can never be started in its place.
pub fn explorer_path() -> PathBuf {
    std::env::var_os("SystemRoot")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"))
        .join("explorer.exe")
}

pub fn clipboard_text() -> Option<String> {
    // SAFETY: standard clipboard read; lock/unlock and close are balanced.
    unsafe {
        OpenClipboard(None).ok()?;
        let text = (|| {
            let h: HANDLE = GetClipboardData(CF_UNICODETEXT).ok()?;
            let g = HGLOBAL(h.0);
            let p = GlobalLock(g) as *const u16;
            if p.is_null() {
                return None;
            }
            // The owner need not NUL-terminate: never read past the allocation.
            let max = (GlobalSize(g) / 2).min(4096);
            let mut len = 0;
            while len < max && *p.add(len) != 0 {
                len += 1;
            }
            let s = String::from_utf16_lossy(std::slice::from_raw_parts(p, len));
            let _ = GlobalUnlock(g);
            Some(s)
        })();
        let _ = CloseClipboard();
        text
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn autostart_registry_value_roundtrip() {
        let name = "OrbitTest";
        set_autostart(name, None).unwrap();
        assert_eq!(autostart_command(name), None);
        let cmd = r#""C:\Program Files\Orbit\orbit.exe" --autostart"#;
        set_autostart(name, Some(cmd)).unwrap();
        assert_eq!(autostart_command(name).as_deref(), Some(cmd));
        set_autostart(name, None).unwrap();
        assert_eq!(autostart_command(name), None, "value removed again");
    }
}
