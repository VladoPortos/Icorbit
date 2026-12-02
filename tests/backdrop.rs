//! The glass backdrop: a shrunken picture of the screen, blurred once and kept as a brush.
//! Only reads the screen; nothing is shown.

use std::time::Instant;

use orbit::platform::gfx::Gfx;
use orbit::platform::system;
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};

#[test]
fn screen_capture_becomes_a_backdrop_brush() {
    // SAFETY: test-thread COM init.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }
    let mons = system::monitors();
    let Some(m) = mons.first() else {
        eprintln!("no monitor: skipped");
        return;
    };
    // The size the app captures: 800 DIP each way around the node, at most the work area.
    let (cw, ch) = (
        (m.work.w as i32).min((1600.0 * m.scale()) as i32),
        (m.work.h as i32).min((1600.0 * m.scale()) as i32),
    );
    let started = Instant::now();
    let Some((w, h, bgra)) = system::capture_screen(m.work.x as i32, m.work.y as i32, cw, ch, 4)
    else {
        // No interactive desktop (service session, locked screen): nothing to capture.
        eprintln!("screen capture unavailable: skipped");
        return;
    };
    let captured = started.elapsed();
    assert_eq!((w, h), (cw as u32 / 4, ch as u32 / 4));
    assert_eq!(bgra.len(), (w * h * 4) as usize);
    assert!(
        bgra.chunks_exact(4).all(|p| p[3] == 255),
        "the picture is opaque"
    );

    let mut gfx = Gfx::new().unwrap();
    assert!(gfx.backdrop().is_none());
    let blur = Instant::now();
    gfx.set_backdrop(w, h, &bgra, 4.0 / m.scale(), (12.0, 34.0), 22.0)
        .unwrap();
    println!(
        "backdrop {w}x{h}: capture {captured:.1?}, upload and blur {:.1?}",
        blur.elapsed()
    );
    let b = gfx.backdrop().expect("backdrop installed");
    assert!((b.dips_per_px - 4.0 / m.scale()).abs() < 1e-6);
    assert_eq!(b.origin, (12.0, 34.0));
    gfx.clear_backdrop();
    assert!(gfx.backdrop().is_none());

    // A buffer that does not match its stated size is refused, and nothing is installed.
    assert!(
        gfx.set_backdrop(w, h, &bgra[4..], 1.0, (0.0, 0.0), 22.0)
            .is_err()
    );
    assert!(gfx.set_backdrop(0, 0, &[], 1.0, (0.0, 0.0), 22.0).is_err());
    assert!(gfx.backdrop().is_none());

    // Nothing to shrink to: no picture rather than an empty one.
    assert!(system::capture_screen(0, 0, 2, 2, 4).is_none());
}
