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
    let class = windows::core::HSTRING::from("OrbitTestRebuild");
    let mut win = HostWindow::create(&gfx, &class, Some(def_proc), std::ptr::null()).unwrap();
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

#[test]
fn any_failure_on_a_removed_device_is_device_loss() {
    use orbit::platform::window::is_gfx_loss;
    const DXGI_ERROR_INVALID_CALL: i32 = 0x887A_0001u32 as i32;
    // Seen after a display power-off: the swapchain resize failed with DEVICE_REMOVED and every
    // later render failed with INVALID_CALL, which alone does not look like device loss.
    assert!(is_gfx_loss(Some(DXGI_ERROR_INVALID_CALL), true));
    assert!(is_gfx_loss(None, true));
    assert!(is_gfx_loss(Some(0x887A_0005u32 as i32), false));
    assert!(!is_gfx_loss(Some(DXGI_ERROR_INVALID_CALL), false));
    assert!(!is_gfx_loss(None, false));
}

#[test]
fn a_fresh_device_is_not_removed() {
    // SAFETY: test-thread COM init (Gfx::new needs it).
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }
    let gfx = Gfx::new().unwrap();
    assert!(!gfx.device_removed());
}
