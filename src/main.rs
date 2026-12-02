#![windows_subsystem = "windows"]

use std::fs::{self, File};
use std::io::{self, Write};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{FromRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};

use anyhow::Context;
use simplelog::{Config, LevelFilter, WriteLogger};
use windows::Win32::Foundation::{
    CloseHandle, ERROR_ALREADY_EXISTS, ERROR_FILE_NOT_FOUND, GetLastError, HWND, LPARAM, WPARAM,
};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::System::Threading::{CreateMutexW, MUTEX_MODIFY_STATE, OpenMutexW};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowW, PostMessageW, SMTO_ABORTIFHUNG, SendMessageTimeoutW, WM_COPYDATA,
};
use windows::core::{HSTRING, PCWSTR};

use orbit::app::{self, App};
use orbit::ui::preview::{self, PreviewArgs};

const MAX_LOG_BYTES: u64 = 1024 * 1024;

fn init_logging() {
    let Some(dir) = dirs::data_local_dir().map(|d| d.join("Orbit")) else {
        return;
    };
    if fs::create_dir_all(&dir).is_err() {
        return;
    }
    if let Ok(file) = CappedLog::open(dir.join("orbit.log"), MAX_LOG_BYTES) {
        let _ = WriteLogger::init(LevelFilter::Info, Config::default(), file);
    }
}

/// Log file that stays near `max` bytes while the process runs: once full, it is moved to
/// `<name>.log.old` (replacing the previous one) and a fresh file is started. Rotation waits for
/// a line end, so a record written in several pieces never straddles two files.
struct CappedLog {
    path: PathBuf,
    /// None only if reopening after a rotation failed; retried on the next write.
    file: Option<File>,
    len: u64,
    max: u64,
    at_line_start: bool,
}

impl CappedLog {
    fn open(path: PathBuf, max: u64) -> io::Result<Self> {
        let file = Self::open_append(&path)?;
        let len = file.metadata()?.len();
        Ok(Self {
            path,
            file: Some(file),
            len,
            max,
            at_line_start: true,
        })
    }

    fn open_append(path: &Path) -> io::Result<File> {
        fs::OpenOptions::new().create(true).append(true).open(path)
    }

    fn rotate(&mut self) -> io::Result<()> {
        // Windows can't rename a file that is still open.
        self.file = None;
        let file = match fs::rename(&self.path, self.path.with_extension("log.old")) {
            Ok(()) => Self::open_append(&self.path)?,
            // Old file locked (e.g. open in an editor): start over in place instead.
            Err(_) => File::create(&self.path)?,
        };
        self.file = Some(file);
        self.len = 0;
        Ok(())
    }
}

impl Write for CappedLog {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if self.file.is_none() || (self.len >= self.max && self.at_line_start) {
            self.rotate()?;
        }
        let file = self.file.as_mut().ok_or(io::ErrorKind::NotFound)?;
        let n = file.write(buf)?;
        self.len += n as u64;
        if let Some(&last) = buf[..n].last() {
            self.at_line_start = last == b'\n';
        }
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.as_mut().map_or(Ok(()), File::flush)
    }
}

/// Resolve aliases before hashing, including on the first launch of a new profile.
fn profile_id(dir: &Path) -> io::Result<u64> {
    fs::create_dir_all(dir)?;
    let path = fs::canonicalize(dir)?;
    let bytes = path.as_os_str().encode_wide().flat_map(u16::to_le_bytes);
    Ok(hash_profile_path(bytes))
}

fn hash_profile_path(bytes: impl Iterator<Item = u8>) -> u64 {
    bytes.fold(0xcbf2_9ce4_8422_2325u64, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
    })
}

/// Older builds keyed the mutex by the configured spelling and had no per-profile host class.
fn check_legacy_instance(dir: &Path) -> anyhow::Result<()> {
    let id = hash_profile_path(dir.to_string_lossy().to_lowercase().bytes());
    let name = HSTRING::from(format!("Local\\Orbit.SingleInstance.{id:016x}"));
    // SAFETY: looking up a named object. A successful open gives us a handle to close.
    match unsafe { OpenMutexW(MUTEX_MODIFY_STATE, false, &name) } {
        Ok(handle) => {
            unsafe { CloseHandle(handle)? };
            anyhow::bail!(
                "quit the older Orbit using {} before continuing",
                dir.display()
            )
        }
        Err(e) if e.code() == ERROR_FILE_NOT_FOUND.to_hresult() => Ok(()),
        Err(e) => Err(e).context("checking the older Orbit instance"),
    }
}

/// The first process keeps this handle until it finishes using the collection.
fn claim_single_instance(id: u64) -> windows::core::Result<Option<OwnedHandle>> {
    let name = HSTRING::from(format!("Local\\Orbit.Profile.{id:016x}"));
    // SAFETY: CreateMutexW returns a handle owned by this caller even when the object exists.
    unsafe {
        let handle = CreateMutexW(None, false, &name)?;
        let existing = GetLastError() == ERROR_ALREADY_EXISTS;
        let handle = OwnedHandle::from_raw_handle(handle.0);
        Ok((!existing).then_some(handle))
    }
}

/// The running instance's window. It may still be starting, so this waits a little for it.
fn running_window(class: &HSTRING) -> Option<HWND> {
    for attempt in 0..15 {
        if attempt > 0 {
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
        // SAFETY: plain window lookup by class name.
        if let Ok(hwnd) = unsafe { FindWindowW(class, PCWSTR::null()) } {
            return Some(hwnd);
        }
    }
    None
}

/// Hands `--add` paths to the running instance, which owns the collection in memory: writing
/// the file from here would be undone by its next save.
fn forward_add(hwnd: HWND, paths: &[std::path::PathBuf]) -> bool {
    let bytes = app::encode_add_paths(paths);
    let cds = COPYDATASTRUCT {
        dwData: app::COPYDATA_ADD,
        cbData: bytes.len() as u32,
        lpData: bytes.as_ptr() as *mut _,
    };
    let mut handled = 0usize;
    // SAFETY: `cds` and the buffer it points to outlive this synchronous send.
    let sent = unsafe {
        SendMessageTimeoutW(
            hwnd,
            WM_COPYDATA,
            WPARAM(0),
            LPARAM(&cds as *const _ as isize),
            SMTO_ABORTIFHUNG,
            5000,
            Some(&mut handled),
        )
    };
    sent.0 != 0 && handled != 0
}

fn main() {
    init_logging();
    if let Err(e) = run() {
        log::error!("{e:#}");
        std::process::exit(1);
    }
}

fn run() -> anyhow::Result<()> {
    log::info!("Orbit {} starting", env!("CARGO_PKG_VERSION"));
    // SAFETY: COM for the UI thread, initialised once before any COM use.
    if let Err(e) = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.ok() {
        log::error!("COM init failed: {e}");
        return Ok(());
    }
    // `args()` panics on arguments that are not valid Unicode (possible in NTFS names).
    let os_args: Vec<std::ffi::OsString> = std::env::args_os().collect();
    let args: Vec<String> = os_args
        .iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    if let Some(p) = PreviewArgs::parse(&args) {
        if let Err(e) = preview::run(&p) {
            log::error!("preview failed: {e:#}");
            std::process::exit(1);
        }
        return Ok(());
    }
    let dir = app::config_dir();
    let id = profile_id(&dir).with_context(|| format!("opening profile {}", dir.display()))?;
    let class = HSTRING::from(format!("OrbitHost.{id:016x}"));
    let claim = claim_single_instance(id).context("claiming the profile")?;
    if claim.is_some() {
        check_legacy_instance(&dir)?;
        let absolute = std::path::absolute(&dir)?;
        if absolute.as_os_str() != dir.as_os_str() {
            check_legacy_instance(&absolute)?;
        }
    }
    if let Some(i) = args.iter().position(|a| a == "--add") {
        // Absolute: the running instance has another working directory.
        let paths: Vec<std::path::PathBuf> = os_args[i + 1..]
            .iter()
            .map(|a| std::path::absolute(a).unwrap_or_else(|_| a.into()))
            .collect();
        if claim.is_none() {
            match running_window(&class) {
                Some(hwnd) if forward_add(hwnd, &paths) => {
                    log::info!("--add: {} paths handed to the running Orbit", paths.len())
                }
                _ => {
                    log::error!("--add: the running Orbit did not take the paths; nothing added");
                    std::process::exit(1);
                }
            }
            return Ok(());
        }
        let mut store = orbit::model::store::Store::open(&dir);
        let r = app::commit_drop(&mut store, app::prepare_drop(&paths, &[]));
        if !r.added.is_empty()
            && let Err(e) = store.save()
        {
            log::error!("--add: saving failed: {e:#}");
            std::process::exit(1);
        }
        log::info!(
            "--add: {} added, {} duplicates, {} failed",
            r.added.len(),
            r.duplicates.len(),
            r.failed.len()
        );
        return Ok(());
    }
    let want_settings = args.iter().any(|a| a == "--settings");
    if claim.is_none() {
        let hwnd = running_window(&class).context("the running profile's window is unavailable")?;
        let msg = if want_settings {
            app::WM_APP_SETTINGS
        } else {
            app::WM_APP_SHOW
        };
        // SAFETY: posting a plain message to the other instance's window.
        unsafe { PostMessageW(Some(hwnd), msg, WPARAM(0), LPARAM(0))? };
        log::info!("already running; asked the existing instance to show itself");
        return Ok(());
    }
    match App::new(&dir, &class) {
        Ok(app) => {
            if want_settings {
                app.borrow_mut().open_settings();
            }
            app::run(app)
        }
        Err(e) => log::error!("startup failed: {e:#}"),
    }
    log::info!("Orbit exiting");
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use super::{CappedLog, claim_single_instance, profile_id};

    #[test]
    fn profile_aliases_share_a_claim_and_distinct_profiles_do_not() {
        let root = tempfile::tempdir().unwrap();
        let first = root.path().join("First");
        let first_id = profile_id(&first).unwrap();
        let second_id = profile_id(&root.path().join("Second")).unwrap();
        let alias_id = profile_id(&root.path().join(r"Second\..\FIRST\.")).unwrap();
        assert_eq!(first_id, alias_id);
        assert_eq!(
            first_id,
            profile_id(&first.canonicalize().unwrap()).unwrap()
        );
        assert_ne!(first_id, second_id);

        let first_claim = claim_single_instance(first_id).unwrap().unwrap();
        let _second_claim = claim_single_instance(second_id).unwrap().unwrap();
        assert!(claim_single_instance(alias_id).unwrap().is_none());
        drop(first_claim);
        assert!(claim_single_instance(alias_id).unwrap().is_some());
    }

    #[test]
    fn rotates_once_full_and_keeps_one_previous_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("orbit.log");
        let mut log = CappedLog::open(path.clone(), 10).unwrap();
        log.write_all(b"0123456789\n").unwrap();
        log.write_all(b"second\n").unwrap();
        log.flush().unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"second\n");
        let old = path.with_extension("log.old");
        assert_eq!(std::fs::read(&old).unwrap(), b"0123456789\n");
        // The next rotation replaces the previous old file.
        log.write_all(b"third line\n").unwrap();
        log.write_all(b"fourth\n").unwrap();
        log.flush().unwrap();
        assert_eq!(std::fs::read(&old).unwrap(), b"second\nthird line\n");
        assert_eq!(std::fs::read(&path).unwrap(), b"fourth\n");
    }

    #[test]
    fn never_splits_a_record_across_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("orbit.log");
        let mut log = CappedLog::open(path.clone(), 4).unwrap();
        // One record written in pieces, the way the logger formats it.
        for part in [&b"12:00 "[..], b"[INFO] ", b"hello\n", b"next\n"] {
            log.write_all(part).unwrap();
        }
        log.flush().unwrap();
        assert_eq!(
            std::fs::read(path.with_extension("log.old")).unwrap(),
            b"12:00 [INFO] hello\n"
        );
        assert_eq!(std::fs::read(&path).unwrap(), b"next\n");
    }

    #[test]
    fn an_oversized_log_from_a_previous_run_rotates_on_first_write() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("orbit.log");
        std::fs::write(&path, b"old run, far too long\n").unwrap();
        let mut log = CappedLog::open(path.clone(), 8).unwrap();
        log.write_all(b"new\n").unwrap();
        log.flush().unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"new\n");
        assert_eq!(
            std::fs::read(path.with_extension("log.old")).unwrap(),
            b"old run, far too long\n"
        );
    }

    #[test]
    fn appends_below_the_cap() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("orbit.log");
        std::fs::write(&path, b"a\n").unwrap();
        let mut log = CappedLog::open(path.clone(), 100).unwrap();
        log.write_all(b"b\n").unwrap();
        log.flush().unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"a\nb\n");
        assert!(!path.with_extension("log.old").exists());
    }
}
