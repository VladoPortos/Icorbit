//! Background worker: icon extraction (shell), PNG icon cache (WIC) and target-existence checks.
//! Results are delivered through a callback (the app posts them to its window).

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use std::thread;
use std::time::UNIX_EPOCH;

use anyhow::{Context, bail};
use windows::Win32::Foundation::{GENERIC_READ, GENERIC_WRITE, SIZE};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, DIB_RGB_COLORS, DeleteDC,
    DeleteObject, GetDIBits, GetObjectW, HBITMAP, HGDIOBJ,
};
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_ContainerFormatPng, GUID_WICPixelFormat32bppBGRA,
    IWICBitmapFrameEncode, IWICImagingFactory, WICBitmapDitherTypeNone, WICBitmapEncoderNoCache,
    WICBitmapPaletteTypeCustom, WICDecodeMetadataCacheOnDemand,
};
use windows::Win32::System::Com::StructuredStorage::IPropertyBag2;
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
    CoUninitialize,
};
use windows::Win32::UI::Shell::{
    IShellItemImageFactory, SHCreateItemFromParsingName, SHDefExtractIconW, SIIGBF,
    SIIGBF_BIGGERSIZEOK, SIIGBF_ICONONLY, SIIGBF_RESIZETOFIT,
};
use windows::Win32::UI::WindowsAndMessaging::{DestroyIcon, GetIconInfo, HICON, ICONINFO};
use windows::core::HSTRING;

use crate::model::item::{IconSource, ItemId};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IconResult {
    pub id: ItemId,
    pub width: u32,
    pub height: u32,
    /// Premultiplied BGRA, top-down rows.
    pub bgra: Vec<u8>,
    pub cached: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorkerResult {
    Icon(IconResult),
    IconFailed { id: ItemId, error: String },
    Exists { id: ItemId, exists: bool },
}

enum Job {
    Icon {
        id: ItemId,
        src: IconSource,
        px: u32,
    },
}

/// Handle to the worker threads; dropping it stops them after their current job.
pub struct IconCache {
    stopped: Arc<AtomicBool>,
    tx: Sender<Job>,
    /// Existence checks get their own thread: one unreachable network path can block for tens
    /// of seconds and must not hold up every icon queued behind it.
    tx_exists: Sender<(ItemId, Option<PathBuf>)>,
}

impl Drop for IconCache {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::Relaxed);
    }
}

impl IconCache {
    pub fn spawn(
        cache_dir: PathBuf,
        notify: impl Fn(WorkerResult) + Send + Sync + 'static,
    ) -> IconCache {
        let notify = Arc::new(notify);
        let stopped = Arc::new(AtomicBool::new(false));
        let checker_stopped = stopped.clone();
        let icons_stopped = stopped.clone();
        let (tx, rx) = mpsc::channel::<Job>();
        let (tx_exists, rx_exists) = mpsc::channel::<(ItemId, Option<PathBuf>)>();
        let report = std::sync::Arc::clone(&notify);
        let checker = thread::Builder::new()
            .name("orbit-exists".into())
            .spawn(move || {
                while let Ok((id, path)) = rx_exists.recv() {
                    if checker_stopped.load(Ordering::Relaxed) {
                        break;
                    }
                    report(WorkerResult::Exists {
                        id,
                        exists: path.is_none_or(|p| p.exists()),
                    });
                }
            });
        if let Err(e) = checker {
            log::error!("existence worker failed to start: {e}");
        }
        let spawned = thread::Builder::new()
            .name("orbit-icons".into())
            .spawn(move || {
                // SAFETY: COM initialised for this thread only and uninitialised on exit.
                let com = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok();
                let _ = fs::create_dir_all(&cache_dir);
                // SAFETY: plain COM object creation on an STA thread.
                let wic: Option<IWICImagingFactory> = unsafe {
                    CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)
                }
                .ok();
                while let Ok(job) = rx.recv() {
                    if icons_stopped.load(Ordering::Relaxed) {
                        break;
                    }
                    let result = match job {
                        Job::Icon { id, src, px } => {
                            match load_or_extract(wic.as_ref(), &cache_dir, &src, px) {
                                Ok((w, h, bgra, cached)) => WorkerResult::Icon(IconResult {
                                    id,
                                    width: w,
                                    height: h,
                                    bgra,
                                    cached,
                                }),
                                Err(e) => WorkerResult::IconFailed {
                                    id,
                                    error: format!("{e:#}"),
                                },
                            }
                        }
                    };
                    notify(result);
                }
                drop(wic);
                if com {
                    // SAFETY: balances the successful CoInitializeEx above.
                    unsafe { CoUninitialize() };
                }
            });
        if let Err(e) = spawned {
            log::error!("icon worker failed to start: {e}");
        }
        IconCache {
            stopped,
            tx,
            tx_exists,
        }
    }

    pub fn request_icon(&self, id: ItemId, src: IconSource, px: u32) {
        let _ = self.tx.send(Job::Icon { id, src, px });
    }

    /// `None` path means there is nothing to check (e.g. a web link) and reports `exists`.
    pub fn check_exists(&self, id: ItemId, path: Option<PathBuf>) {
        let _ = self.tx_exists.send((id, path));
    }
}

/// FNV-1a, stable across builds (cache file names must not change between versions).
fn fnv1a(s: &str) -> u64 {
    s.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
    })
}

fn source_path(src: &IconSource) -> Option<&Path> {
    match src {
        IconSource::Shell { path } | IconSource::Location { path, .. } => Some(path),
        IconSource::None => None,
    }
}

fn cache_key(src: &IconSource, px: u32) -> String {
    let mtime = source_path(src)
        .and_then(|p| fs::metadata(p).ok())
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs());
    format!("{:016x}", fnv1a(&format!("{src:?}|{mtime}|{px}")))
}

type Pixels = (u32, u32, Vec<u8>, bool);

fn load_or_extract(
    wic: Option<&IWICImagingFactory>,
    dir: &Path,
    src: &IconSource,
    px: u32,
) -> anyhow::Result<Pixels> {
    let file = dir.join(format!("{}.png", cache_key(src, px)));
    if let Some(wic) = wic
        && file.exists()
    {
        match read_png(wic, &file) {
            Ok((w, h, bgra)) if !is_padded_icon(w, h, &bgra) => return Ok((w, h, bgra, true)),
            Ok(_) => {} // Retry older jumbo cache entries with excessive padding.
            Err(e) => log::warn!("bad icon cache file {}: {e:#}", file.display()),
        }
    }
    let (w, h, bgra) = extract(src, px)?;
    if let Some(wic) = wic {
        let cache = || -> anyhow::Result<()> {
            let tmp = tempfile::NamedTempFile::new_in(dir)?.into_temp_path();
            write_png_file(wic, &tmp, w, h, &bgra)?;
            tmp.persist(&file)?;
            Ok(())
        };
        if let Err(e) = cache() {
            log::warn!("could not cache icon: {e:#}");
        }
    }
    Ok((w, h, bgra, false))
}

/// Extracts an icon synchronously (premultiplied BGRA). Requires COM on the calling thread.
pub fn extract(src: &IconSource, px: u32) -> anyhow::Result<(u32, u32, Vec<u8>)> {
    let (w, h, pixels) = extract_at(src, px)?;
    // Older programs sometimes provide a 32 px icon inside a 256 px shell
    // image. Ask the shell for the native small size instead of magnifying its frame.
    if px > 48
        && is_padded_icon(w, h, &pixels)
        && let Ok(small) = extract_at(src, 48)
        && !is_padded_icon(small.0, small.1, &small.2)
    {
        return Ok(small);
    }
    Ok((w, h, pixels))
}

fn is_padded_icon(w: u32, h: u32, pixels: &[u8]) -> bool {
    if w < 128 || w != h {
        return false;
    }
    let side = w as usize;
    let mut found = false;
    for (i, p) in pixels.chunks_exact(4).enumerate() {
        if p[3] < 128 {
            continue;
        }
        let middle = side / 4..side - side / 4;
        if !middle.contains(&(i % side)) || !middle.contains(&(i / side)) {
            return false;
        }
        found = true;
    }
    found
}

fn extract_at(src: &IconSource, px: u32) -> anyhow::Result<(u32, u32, Vec<u8>)> {
    match src {
        IconSource::Shell { path } => {
            let ext = path
                .extension()
                .map(|e| e.to_string_lossy().to_lowercase())
                .unwrap_or_default();
            let image = matches!(
                ext.as_str(),
                "png" | "jpg" | "jpeg" | "bmp" | "gif" | "webp"
            );
            let flags = if image {
                SIIGBF_RESIZETOFIT
            } else {
                SIIGBF_ICONONLY | SIIGBF_BIGGERSIZEOK
            };
            shell_image(path, px, flags)
        }
        IconSource::Location { path, index } => {
            let mut hicon = HICON::default();
            // SAFETY: out-pointer is a valid HICON; size packs large size in the low word.
            let hr = unsafe {
                SHDefExtractIconW(
                    &HSTRING::from(path.as_path()),
                    *index,
                    0,
                    Some(&mut hicon),
                    None,
                    px,
                )
            };
            if hr.is_err() || hicon.is_invalid() {
                // Fall back to the file's own shell icon.
                return shell_image(path, px, SIIGBF_ICONONLY | SIIGBF_BIGGERSIZEOK);
            }
            let r = icon_pixels(hicon);
            // SAFETY: we own the icon returned by SHDefExtractIconW.
            unsafe {
                let _ = DestroyIcon(hicon);
            }
            r
        }
        IconSource::None => bail!("no icon source"),
    }
}

fn shell_image(path: &Path, px: u32, flags: SIIGBF) -> anyhow::Result<(u32, u32, Vec<u8>)> {
    // SAFETY: COM calls with valid arguments; the returned HBITMAP is owned and deleted here.
    unsafe {
        let factory: IShellItemImageFactory =
            SHCreateItemFromParsingName(&HSTRING::from(path), None).context("shell item")?;
        let size = SIZE {
            cx: px as i32,
            cy: px as i32,
        };
        let hbm = factory.GetImage(size, flags).context("GetImage")?;
        let r = bitmap_pixels(hbm);
        let _ = DeleteObject(HGDIOBJ(hbm.0));
        r
    }
}

/// Reads a 32bpp bitmap as top-down BGRA and normalises alpha to premultiplied.
fn bitmap_pixels(hbm: HBITMAP) -> anyhow::Result<(u32, u32, Vec<u8>)> {
    // SAFETY: GDI calls on a valid bitmap; buffer sized to w*h*4.
    unsafe {
        let mut bm = BITMAP::default();
        if GetObjectW(
            HGDIOBJ(hbm.0),
            size_of::<BITMAP>() as i32,
            Some(&mut bm as *mut _ as *mut _),
        ) == 0
        {
            bail!("GetObject failed");
        }
        let (w, h) = (bm.bmWidth.unsigned_abs(), bm.bmHeight.unsigned_abs());
        if w == 0 || h == 0 {
            bail!("empty bitmap");
        }
        let mut bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w as i32,
                biHeight: -(h as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut buf = vec![0u8; (w * h * 4) as usize];
        let dc = CreateCompatibleDC(None);
        let lines = GetDIBits(
            dc,
            hbm,
            0,
            h,
            Some(buf.as_mut_ptr().cast()),
            &mut bmi,
            DIB_RGB_COLORS,
        );
        let _ = DeleteDC(dc);
        if lines == 0 {
            bail!("GetDIBits failed");
        }
        normalize_alpha(&mut buf);
        Ok((w, h, buf))
    }
}

fn icon_pixels(hicon: HICON) -> anyhow::Result<(u32, u32, Vec<u8>)> {
    // SAFETY: GetIconInfo hands us copies of the icon bitmaps, which we delete.
    unsafe {
        let mut info = ICONINFO::default();
        GetIconInfo(hicon, &mut info).context("GetIconInfo")?;
        let r = if info.hbmColor.is_invalid() {
            Err(anyhow::anyhow!("monochrome icon"))
        } else {
            bitmap_pixels(info.hbmColor)
        };
        let _ = DeleteObject(HGDIOBJ(info.hbmColor.0));
        let _ = DeleteObject(HGDIOBJ(info.hbmMask.0));
        r
    }
}

/// Bitmaps from the shell are usually premultiplied, icon colour bitmaps are straight alpha and
/// old icons have no alpha at all. Detect which and convert to premultiplied.
fn normalize_alpha(bgra: &mut [u8]) {
    if bgra.chunks_exact(4).all(|p| p[3] == 0) {
        bgra.chunks_exact_mut(4).for_each(|p| p[3] = 255);
        return;
    }
    let straight = bgra
        .chunks_exact(4)
        .any(|p| p[0] > p[3] || p[1] > p[3] || p[2] > p[3]);
    if straight {
        for p in bgra.chunks_exact_mut(4) {
            let a = u16::from(p[3]);
            for c in &mut p[..3] {
                *c = ((u16::from(*c) * a + 127) / 255) as u8;
            }
        }
    }
}

/// Cache files hold the premultiplied bytes verbatim (labelled BGRA) so they round-trip exactly.
/// They are internal: semi-transparent edges look darker in an image viewer.
pub(crate) fn write_png_file(
    wic: &IWICImagingFactory,
    path: &Path,
    w: u32,
    h: u32,
    bgra: &[u8],
) -> anyhow::Result<()> {
    // SAFETY: WIC encoder calls with buffers matching the declared size and format.
    unsafe {
        let stream = wic.CreateStream()?;
        stream.InitializeFromFilename(&HSTRING::from(path), GENERIC_WRITE.0)?;
        let encoder = wic.CreateEncoder(&GUID_ContainerFormatPng, std::ptr::null())?;
        encoder.Initialize(&stream, WICBitmapEncoderNoCache)?;
        let mut frame: Option<IWICBitmapFrameEncode> = None;
        let mut props: Option<IPropertyBag2> = None;
        encoder.CreateNewFrame(&mut frame, &mut props)?;
        let frame = frame.context("no frame")?;
        frame.Initialize(props.as_ref())?;
        frame.SetSize(w, h)?;
        let mut fmt = GUID_WICPixelFormat32bppBGRA;
        frame.SetPixelFormat(&mut fmt)?;
        if fmt != GUID_WICPixelFormat32bppBGRA {
            bail!("PNG encoder refused BGRA");
        }
        frame.WritePixels(h, w * 4, bgra)?;
        frame.Commit()?;
        encoder.Commit()?;
    }
    Ok(())
}

fn read_png(wic: &IWICImagingFactory, path: &Path) -> anyhow::Result<(u32, u32, Vec<u8>)> {
    // SAFETY: WIC decoder calls; output buffer sized to w*h*4.
    unsafe {
        let decoder = wic.CreateDecoderFromFilename(
            &HSTRING::from(path),
            None,
            GENERIC_READ,
            WICDecodeMetadataCacheOnDemand,
        )?;
        let frame = decoder.GetFrame(0)?;
        let conv = wic.CreateFormatConverter()?;
        conv.Initialize(
            &frame,
            &GUID_WICPixelFormat32bppBGRA,
            WICBitmapDitherTypeNone,
            None,
            0.0,
            WICBitmapPaletteTypeCustom,
        )?;
        let (mut w, mut h) = (0, 0);
        conv.GetSize(&mut w, &mut h)?;
        let mut buf = vec![0u8; (w * h * 4) as usize];
        conv.CopyPixels(std::ptr::null(), w * 4, &mut buf)?;
        Ok((w, h, buf))
    }
}

#[cfg(test)]
mod tests {
    use super::{is_padded_icon, normalize_alpha};

    #[test]
    fn padded_shell_bitmaps_are_detected_but_regular_art_is_preserved() {
        let mut px = vec![0; 256 * 256 * 4];
        assert!(!is_padded_icon(256, 256, &px));
        px[(128 * 256 + 128) * 4 + 3] = 255;
        px[3] = 30;
        assert!(is_padded_icon(256, 256, &px));
        px[3] = 255;
        assert!(!is_padded_icon(256, 256, &px));
    }

    #[test]
    fn straight_alpha_is_premultiplied_and_opaque_icons_get_alpha() {
        let mut px = vec![200, 100, 50, 128];
        normalize_alpha(&mut px);
        assert_eq!(px, vec![100, 50, 25, 128]);
        let mut pre = vec![60, 60, 60, 128];
        normalize_alpha(&mut pre);
        assert_eq!(pre, vec![60, 60, 60, 128], "already premultiplied stays");
        let mut none = vec![10, 20, 30, 0, 40, 50, 60, 0];
        normalize_alpha(&mut none);
        assert_eq!(none, vec![10, 20, 30, 255, 40, 50, 60, 255]);
    }
}
