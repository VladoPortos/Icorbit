#![windows_subsystem = "windows"]

use std::fs;

use simplelog::{Config, LevelFilter, WriteLogger};
use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError, LPARAM, WPARAM};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, PostMessageW};
use windows::core::{HSTRING, PCWSTR};

use orbit::app::{self, App};
use orbit::platform::window::CLASS_NAME;
use orbit::ui::preview::{self, PreviewArgs};

const MAX_LOG_BYTES: u64 = 1024 * 1024;

fn init_logging() {
    let Some(dir) = dirs::data_local_dir().map(|d| d.join("Orbit")) else {
        return;
    };
    if fs::create_dir_all(&dir).is_err() {
        return;
    }
    let path = dir.join("orbit.log");
    let too_big = fs::metadata(&path).is_ok_and(|m| m.len() > MAX_LOG_BYTES);
    let file = fs::OpenOptions::new()
        .create(true)
        .append(!too_big)
        .write(true)
        .truncate(too_big)
        .open(&path);
    if let Ok(file) = file {
        let _ = WriteLogger::init(LevelFilter::Info, Config::default(), file);
    }
}

/// One Orbit per config directory. A second launch asks the first to show itself and exits.
fn claim_single_instance(open_settings: bool) -> bool {
    let key = app::config_dir().to_string_lossy().to_lowercase();
    let hash = key.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
    });
    let name = HSTRING::from(format!("Local\\Orbit.SingleInstance.{hash:016x}"));
    // SAFETY: named mutex creation; the handle is intentionally kept for the process lifetime.
    unsafe {
        let handle = CreateMutexW(None, true, &name);
        if handle.is_ok() && GetLastError() == ERROR_ALREADY_EXISTS {
            if let Ok(hwnd) = FindWindowW(CLASS_NAME, PCWSTR::null()) {
                let msg = if open_settings {
                    app::WM_APP_SETTINGS
                } else {
                    app::WM_APP_SHOW
                };
                let _ = PostMessageW(Some(hwnd), msg, WPARAM(0), LPARAM(0));
            }
            return false;
        }
        std::mem::forget(handle);
    }
    true
}

fn main() {
    init_logging();
    log::info!("Orbit {} starting", env!("CARGO_PKG_VERSION"));
    // SAFETY: COM for the UI thread, initialised once before any COM use.
    if let Err(e) = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.ok() {
        log::error!("COM init failed: {e}");
        return;
    }
    let args: Vec<String> = std::env::args().collect();
    if let Some(p) = PreviewArgs::parse(&args) {
        if let Err(e) = preview::run(&p) {
            log::error!("preview failed: {e:#}");
            std::process::exit(1);
        }
        return;
    }
    if let Some(i) = args.iter().position(|a| a == "--add") {
        let paths: Vec<std::path::PathBuf> =
            args[i + 1..].iter().map(std::path::PathBuf::from).collect();
        let mut store = orbit::model::store::Store::open(&app::config_dir());
        let r = app::commit_drop(&mut store, app::prepare_drop(&paths, &[]));
        log::info!(
            "--add: {} added, {} duplicates, {} failed",
            r.added.len(),
            r.duplicates.len(),
            r.failed.len()
        );
        return;
    }
    let want_settings = args.iter().any(|a| a == "--settings");
    if !claim_single_instance(want_settings) {
        log::info!("already running; asked the existing instance to show itself");
        return;
    }
    match App::new() {
        Ok(app) => {
            if want_settings {
                app.borrow_mut().open_settings();
            }
            app::run(app)
        }
        Err(e) => log::error!("startup failed: {e:#}"),
    }
    log::info!("Orbit exiting");
}
