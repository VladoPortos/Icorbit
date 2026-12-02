//! Rule-based assignment of new items to the builtin groups: games and files by known paths,
//! names and extensions; any other program is an app. Uncertain → `None`.

use super::item::{GroupId, TargetMeta};

const GAME_PATH_SEGMENTS: &[&str] = &[
    "steamapps",
    "epic games",
    "gog galaxy",
    "gog games",
    "riot games",
    "ubisoft game launcher",
    "battle.net",
    "ea games",
    "xboxgames",
];
const GAME_URL_SCHEMES: &[&str] = &[
    "steam:",
    "com.epicgames.launcher:",
    "uplay:",
    "battlenet:",
    "goggalaxy:",
];
const GAME_EXES: &[&str] = &[
    "steam",
    "epicgameslauncher",
    "galaxyclient",
    "battle.net",
    "riotclientservices",
    "ubisoftconnect",
    "eadesktop",
];
const FILE_EXTS: &[&str] = &[
    "pdf", "doc", "docx", "xls", "xlsx", "ppt", "pptx", "txt", "md", "rtf", "odt", "ods", "odp",
    "csv", "png", "jpg", "jpeg", "gif", "webp", "zip", "7z", "rar",
];
/// Lowercase exe stems; a trailing `*` means prefix match.
const FILE_EXES: &[&str] = &["explorer", "totalcmd64", "totalcmd", "doublecmd", "files"];

fn stem_matches(stem: &str, patterns: &[&str]) -> bool {
    patterns.iter().any(|p| match p.strip_suffix('*') {
        Some(prefix) => stem.starts_with(prefix),
        None => stem == *p,
    })
}

pub fn classify(m: &TargetMeta) -> Option<GroupId> {
    let group = |s: &str| Some(GroupId::new(s));
    if m.app_link {
        return group(GroupId::APPS);
    }
    if let Some(url) = &m.url {
        let url = url.to_ascii_lowercase();
        return GAME_URL_SCHEMES
            .iter()
            .any(|s| url.starts_with(s))
            .then(|| GroupId::new(GroupId::GAMES));
    }
    if m.is_dir == Some(true) {
        return group(GroupId::FILES);
    }
    let path = m.path.as_ref()?;
    let lower = path.to_string_lossy().to_lowercase().replace('/', "\\");
    if lower
        .split('\\')
        .any(|seg| GAME_PATH_SEGMENTS.contains(&seg))
    {
        return group(GroupId::GAMES);
    }
    let ext = m
        .ext
        .clone()
        .or_else(|| path.extension().map(|e| e.to_string_lossy().to_lowercase()));
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    if ext.as_deref() == Some("exe") {
        if stem_matches(&stem, GAME_EXES) {
            return group(GroupId::GAMES);
        }
        if stem_matches(&stem, FILE_EXES) {
            return group(GroupId::FILES);
        }
        return group(GroupId::APPS);
    }
    match ext {
        Some(e) if FILE_EXTS.contains(&e.as_str()) => group(GroupId::FILES),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::item::TargetMeta;
    use std::path::PathBuf;

    fn file(p: &str) -> TargetMeta {
        let path = PathBuf::from(p);
        TargetMeta {
            ext: path.extension().map(|e| e.to_string_lossy().to_lowercase()),
            path: Some(path),
            ..TargetMeta::default()
        }
    }

    fn url(u: &str) -> TargetMeta {
        TargetMeta {
            url: Some(u.into()),
            ..TargetMeta::default()
        }
    }

    fn g(s: &str) -> Option<GroupId> {
        Some(GroupId::new(s))
    }

    #[test]
    fn classify_examples() {
        assert_eq!(
            classify(&file(r"D:\SteamLibrary\steamapps\common\X\x.exe")),
            g("games")
        );
        assert_eq!(classify(&url("steam://rungameid/1")), g("games"));
        assert_eq!(
            classify(&file(r"C:\Program Files (x86)\Steam\steam.exe")),
            g("games")
        );
        assert_eq!(
            classify(&file(
                r"C:\Program Files\Blender Foundation\Blender 4.2\blender.exe"
            )),
            g("apps")
        );
        assert_eq!(
            classify(&file(r"C:\Program Files\Krita (x64)\bin\krita.exe")),
            g("apps")
        );
        assert_eq!(
            classify(&file(r"C:\Program Files\Unity Hub\Unity Hub.exe")),
            g("apps")
        );
        assert_eq!(
            classify(&file(r"C:\Program Files\GIMP 2\bin\gimp-2.10.exe")),
            g("apps")
        );
        let dir = TargetMeta {
            is_dir: Some(true),
            path: Some(PathBuf::from(r"C:\Users\v\Documents")),
            ..TargetMeta::default()
        };
        assert_eq!(classify(&dir), g("files"));
        assert_eq!(classify(&file(r"C:\Users\v\report.PDF")), g("files"));
        assert_eq!(
            classify(&file(r"C:\Windows\System32\notepad.exe")),
            g("apps")
        );
        assert_eq!(classify(&file(r"C:\Windows\explorer.exe")), g("files"));
        // Store apps: explorer shell:AppsFolder\… links, or links with no file target.
        let store_app = TargetMeta::for_shortcut(
            Some(std::path::Path::new(r"C:\Windows\explorer.exe")),
            r"shell:AppsFolder\OpenAI.Codex_abc!App",
        );
        assert_eq!(classify(&store_app), g("apps"));
        assert_eq!(classify(&TargetMeta::for_shortcut(None, "")), g("apps"));
        assert_eq!(classify(&url("https://example.com")), None);
        assert_eq!(classify(&TargetMeta::default()), None);
    }
}
