//! Reading dropped items: `.lnk` (IShellLinkW), `.url` (INI text), and plain paths.
//! The dropped file is only ever opened for reading.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::Context;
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

/// Schemes Orbit never stores or launches: they run script or local files, or have been used to
/// drive Windows protocol handlers from untrusted links. Launcher schemes (`steam:`,
/// `com.epicgames.launcher:`) and web links pass.
const BLOCKED_SCHEMES: &[&str] = &[
    "file",
    "javascript",
    "vbscript",
    "data",
    "ms-msdt",
    "search-ms",
    "ms-officecmd",
];

/// A link as it may be stored and launched: `scheme:rest` with a real scheme (two or more
/// characters, so `C:\x.exe` is not one), no control characters (which could inject lines into
/// a `.url` file) and not a blocked scheme.
pub fn safe_url(s: &str) -> Option<String> {
    let s = s.trim();
    let (scheme, rest) = s.split_once(':')?;
    let mut chars = scheme.chars();
    let valid = scheme.len() >= 2
        && chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'));
    let blocked = BLOCKED_SCHEMES
        .iter()
        .any(|b| scheme.eq_ignore_ascii_case(b));
    (valid && !blocked && !rest.is_empty() && !s.chars().any(char::is_control))
        .then(|| s.to_string())
}

/// True for paths on another machine (`\\host\share\…`, including the `\\?\UNC\` form).
/// Loading an icon from one makes Windows authenticate to that host, which a crafted shortcut
/// can use to collect the user's credentials.
pub fn is_remote_path(p: &Path) -> bool {
    let s = p.to_string_lossy().replace('/', "\\");
    match s.strip_prefix("\\\\") {
        Some(rest) => {
            let device = rest.starts_with("?\\") || rest.starts_with(".\\");
            !device || rest[2..].to_ascii_uppercase().starts_with("UNC\\")
        }
        None => false,
    }
}

fn non_empty(s: String) -> Option<String> {
    (!s.trim().is_empty()).then_some(s)
}

fn meta_for_path(p: &Path, is_dir: bool) -> TargetMeta {
    TargetMeta {
        ext: p.extension().map(|e| e.to_string_lossy().to_lowercase()),
        is_dir: Some(is_dir),
        path: Some(p.to_path_buf()),
        ..TargetMeta::default()
    }
}

fn display_name(p: &Path, is_dir: bool) -> String {
    let stem = if is_dir { p.file_name() } else { p.file_stem() };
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
    let url = safe_url(&url).context("this kind of link is not supported")?;
    Ok(UrlInfo {
        url,
        // An icon on another machine is ignored; the file's own shell icon is used instead.
        icon: icon_file
            .map(|f| (PathBuf::from(expand_env(&f)), icon_index))
            .filter(|(p, _)| !is_remote_path(p)),
    })
}

/// Builds a `NewItem` for a dropped file, folder, shortcut or internet shortcut.
/// Requires COM initialised on the calling thread.
pub fn read_dropped(path: &Path) -> anyhow::Result<NewItem> {
    let is_dir = fs::metadata(path)
        .with_context(|| format!("cannot read {}", path.display()))?
        .is_dir();
    let ext = path
        .extension()
        .filter(|_| !is_dir)
        .map(|e| e.to_string_lossy().to_lowercase());
    let name = display_name(path, is_dir);
    match ext.as_deref() {
        Some("lnk") => {
            let info = read_lnk(path)?;
            let icon = match (&info.icon, &info.target) {
                // A remote icon is only trusted when it is the target itself (an app the user
                // keeps on a share); anything else falls back to the target's icon.
                (Some((p, i)), t) if !is_remote_path(p) || t.as_ref() == Some(p) => {
                    IconSource::Location {
                        path: p.clone(),
                        index: *i,
                    }
                }
                (Some(_), Some(t)) if t.exists() => IconSource::Shell { path: t.clone() },
                (Some(_), _) => IconSource::Shell {
                    path: path.to_path_buf(),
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
            meta: meta_for_path(path, is_dir),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_are_checked_before_they_are_stored() {
        for ok in [
            "https://example.com/a?b=c",
            "mailto:someone@example.com",
            "steam://rungameid/264710",
            "com.epicgames.launcher://apps/x?action=launch",
        ] {
            assert_eq!(safe_url(ok).as_deref(), Some(ok), "{ok}");
        }
        assert_eq!(
            safe_url("  https://example.com \r\n").as_deref(),
            Some("https://example.com")
        );
        for bad in [
            r"C:\Tools\x.exe",
            "file:///C:/Windows/System32/calc.exe",
            "JavaScript:alert(1)",
            "ms-msdt:/id PCWDiagnostic",
            "https://example.com\r\nIconFile=\\\\host\\share\\x.ico",
            "no scheme here",
            "https:",
            "1http://x",
        ] {
            assert_eq!(safe_url(bad), None, "{bad}");
        }
    }

    #[test]
    fn remote_paths_are_recognised() {
        for remote in [
            r"\\host\share\x.ico",
            "//host/share/x.ico",
            r"\\?\UNC\host\share\x.ico",
            r"\\10.0.0.5\c$\x.dll",
        ] {
            assert!(is_remote_path(Path::new(remote)), "{remote}");
        }
        for local in [
            r"C:\Windows\explorer.exe",
            r"\\?\C:\long\path\x.ico",
            r"relative\x.ico",
            r"\\.\pipe\x",
        ] {
            assert!(!is_remote_path(Path::new(local)), "{local}");
        }
    }

    #[test]
    fn remote_icon_in_a_url_file_is_ignored() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("Site.url");
        fs::write(
            &p,
            "[InternetShortcut]\r\nURL=https://example.com\r\nIconFile=\\\\host\\share\\x.ico\r\n",
        )
        .unwrap();
        let it = read_dropped(&p).unwrap();
        assert_eq!(it.icon, IconSource::Shell { path: p.clone() });
        // A link that would run a local file is refused outright.
        fs::write(&p, "[InternetShortcut]\r\nURL=file:///C:/x.exe\r\n").unwrap();
        assert!(read_dropped(&p).is_err());
    }
}
