//! Reading dropped items: `.lnk` (IShellLinkW), `.url` (INI text), and plain paths.
//! The dropped file is only ever opened for reading.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, bail};
use windows::Win32::Storage::FileSystem::WIN32_FIND_DATAW;
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, CoCreateInstance, IPersistFile, STGM_READ,
};
use windows::Win32::System::Environment::ExpandEnvironmentStringsW;
use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};
use windows::core::{HSTRING, Interface};

use crate::model::item::{IconSource, NewItem, Target, TargetMeta};

fn from_wide(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

fn expand_env(s: &str) -> String {
    if !s.contains('%') {
        return s.to_string();
    }
    let mut buf = vec![0u16; 1024];
    // SAFETY: buffer is valid for its length; return value is the required size.
    let n = unsafe { ExpandEnvironmentStringsW(&HSTRING::from(s), Some(&mut buf)) } as usize;
    if n == 0 || n > buf.len() {
        s.to_string()
    } else {
        from_wide(&buf)
    }
}

fn non_empty(s: String) -> Option<String> {
    (!s.trim().is_empty()).then_some(s)
}

fn meta_for_path(p: &Path) -> TargetMeta {
    TargetMeta {
        ext: p.extension().map(|e| e.to_string_lossy().to_lowercase()),
        is_dir: p.is_dir(),
        path: Some(p.to_path_buf()),
        ..TargetMeta::default()
    }
}

fn display_name(p: &Path) -> String {
    let stem = if p.is_dir() {
        p.file_name()
    } else {
        p.file_stem()
    };
    stem.map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| p.to_string_lossy().into_owned())
}

struct LinkInfo {
    target: Option<PathBuf>,
    args: String,
    workdir: Option<PathBuf>,
    icon: Option<(PathBuf, i32)>,
}

/// Requires COM initialised on the calling thread.
fn read_lnk(path: &Path) -> anyhow::Result<LinkInfo> {
    // SAFETY: COM calls on a freshly created ShellLink object; buffers are sized slices.
    unsafe {
        let link: IShellLinkW =
            CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).context("ShellLink")?;
        let pf: IPersistFile = link.cast()?;
        pf.Load(&HSTRING::from(path), STGM_READ)
            .context("load shortcut")?;
        let mut buf = vec![0u16; 4096];
        let mut fd = WIN32_FIND_DATAW::default();
        let target = link
            .GetPath(&mut buf, &mut fd, 0)
            .ok()
            .map(|_| from_wide(&buf))
            .and_then(non_empty);
        buf.fill(0);
        let args = link
            .GetArguments(&mut buf)
            .map(|_| from_wide(&buf))
            .unwrap_or_default();
        buf.fill(0);
        let workdir = link
            .GetWorkingDirectory(&mut buf)
            .ok()
            .map(|_| from_wide(&buf))
            .and_then(non_empty);
        buf.fill(0);
        let mut index = 0;
        let icon = link
            .GetIconLocation(&mut buf, &mut index)
            .ok()
            .map(|_| from_wide(&buf))
            .and_then(non_empty)
            .map(|p| (PathBuf::from(expand_env(&p)), index));
        Ok(LinkInfo {
            target: target.map(|t| PathBuf::from(expand_env(&t))),
            args,
            workdir: workdir.map(|w| PathBuf::from(expand_env(&w))),
            icon,
        })
    }
}

struct UrlInfo {
    url: String,
    icon: Option<(PathBuf, i32)>,
}

fn read_url_file(path: &Path) -> anyhow::Result<UrlInfo> {
    let bytes = fs::read(path).context("read .url")?;
    let text = String::from_utf8_lossy(&bytes);
    let (mut in_section, mut url, mut icon_file, mut icon_index) = (false, None, None, 0);
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            in_section = line.eq_ignore_ascii_case("[InternetShortcut]");
            continue;
        }
        if !in_section {
            continue;
        }
        if let Some((k, v)) = line.split_once('=') {
            match k.trim().to_ascii_lowercase().as_str() {
                "url" => url = non_empty(v.trim().to_string()),
                "iconfile" => icon_file = non_empty(v.trim().to_string()),
                "iconindex" => icon_index = v.trim().parse().unwrap_or(0),
                _ => {}
            }
        }
    }
    let url = url.context("no URL in .url file")?;
    Ok(UrlInfo {
        url,
        icon: icon_file.map(|f| (PathBuf::from(expand_env(&f)), icon_index)),
    })
}

/// Builds a `NewItem` for a dropped file, folder, shortcut or internet shortcut.
/// Requires COM initialised on the calling thread.
pub fn read_dropped(path: &Path) -> anyhow::Result<NewItem> {
    if !path.exists() {
        bail!("{} does not exist", path.display());
    }
    let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase());
    let name = display_name(path);
    match ext.as_deref() {
        Some("lnk") => {
            let info = read_lnk(path)?;
            let icon = match (&info.icon, &info.target) {
                (Some((p, i)), _) => IconSource::Location {
                    path: p.clone(),
                    index: *i,
                },
                (None, Some(t)) if t.exists() => IconSource::Shell { path: t.clone() },
                _ => IconSource::Shell {
                    path: path.to_path_buf(),
                },
            };
            let meta = TargetMeta::for_shortcut(info.target.as_deref(), &info.args);
            Ok(NewItem {
                name,
                target: Target::Shortcut {
                    managed_path: PathBuf::new(),
                    original_path: path.to_path_buf(),
                    resolved: info.target,
                    args: info.args,
                    workdir: info.workdir,
                },
                meta,
                icon,
                group: None,
                managed_bytes: None,
            })
        }
        Some("url") => {
            let info = read_url_file(path)?;
            let icon = match info.icon {
                Some((p, i)) => IconSource::Location { path: p, index: i },
                None => IconSource::Shell {
                    path: path.to_path_buf(),
                },
            };
            Ok(NewItem {
                name,
                meta: TargetMeta {
                    url: Some(info.url.clone()),
                    ..TargetMeta::default()
                },
                target: Target::Url {
                    managed_path: Some(path.to_path_buf()),
                    url: info.url,
                },
                icon,
                group: None,
                managed_bytes: None,
            })
        }
        _ => Ok(NewItem {
            name,
            target: Target::Path {
                path: path.to_path_buf(),
            },
            meta: meta_for_path(path),
            icon: IconSource::Shell {
                path: path.to_path_buf(),
            },
            group: None,
            managed_bytes: None,
        }),
    }
}

/// A web link dropped as text (e.g. from a browser address bar).
pub fn url_item(url: &str) -> NewItem {
    let name = url
        .split_once("://")
        .map_or(url, |(_, rest)| rest)
        .split(['/', '?', '#'])
        .next()
        .unwrap_or(url)
        .trim_start_matches("www.")
        .to_string();
    NewItem {
        name,
        target: Target::Url {
            managed_path: None,
            url: url.to_string(),
        },
        meta: TargetMeta {
            url: Some(url.to_string()),
            ..TargetMeta::default()
        },
        icon: IconSource::None,
        group: None,
        managed_bytes: None,
    }
}
