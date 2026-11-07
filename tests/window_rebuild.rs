//! Device-loss recovery must keep the same window: hotkey, tray icon, drop target, appbar,
//! timers and the icon worker are all registered against that HWND.

use orbit::platform::gfx::Gfx;
use orbit::platform::window::HostWindow;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
use windows::Win32::UI::WindowsAndMessaging::{DefWindowProcW, DestroyWindow};

unsafe extern "system" fn def_proc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    // SAFETY: default handling for a test window.
    unsafe { DefWindowProcW(h, m, w, l) }
}

#[test]
fn rebuild_on_new_device_keeps_the_same_window_and_renders() {
    // SAFETY: test-thread COM init.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }
    let gfx = Gfx::new().unwrap();
    let mut win = HostWindow::create(&gfx, Some(def_proc), std::ptr::null()).unwrap();
    let hwnd = win.hwnd;
    win.set_bounds(
        &gfx,
        RECT {
            left: 0,
            top: 0,
            right: 64,
            bottom: 64,
        },
        false,
    )
    .unwrap();
    win.render(&gfx, 96.0, |_| {}).unwrap();

    // Simulate a lost device: a brand-new graphics stack.
    let gfx2 = Gfx::new().unwrap();
    win.rebuild(&gfx2).unwrap();
    assert_eq!(
        win.hwnd, hwnd,
        "the window (and everything registered on it) survives"
    );
    assert_eq!(win.size(), (64, 64));
    win.render(&gfx2, 96.0, |_| {}).unwrap();
    // SAFETY: destroying our test window.
    unsafe {
        let _ = DestroyWindow(win.hwnd);
    }
}

#[test]
fn device_loss_codes_are_recognised() {
    use orbit::platform::window::is_device_loss;
    assert!(is_device_loss(0x8899_000Cu32 as i32)); // D2DERR_RECREATE_TARGET
    assert!(is_device_loss(0x887A_0005u32 as i32)); // DXGI_ERROR_DEVICE_REMOVED
    assert!(is_device_loss(0x887A_0007u32 as i32)); // DXGI_ERROR_DEVICE_RESET
    assert!(!is_device_loss(0x8007_0057u32 as i32)); // E_INVALIDARG
}
