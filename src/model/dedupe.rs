use std::path::Path;

use super::item::Target;

fn norm_path(p: &Path) -> String {
    let abs = std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf());
    let s = abs.to_string_lossy().replace('/', "\\").to_lowercase();
    s.trim_end_matches('\\').to_string()
}

fn norm_url(url: &str) -> String {
    let url = url.trim();
    match url.split_once("://") {
        Some((scheme, rest)) => {
            let (host, tail) = match rest.find(['/', '?', '#']) {
                Some(i) => rest.split_at(i),
                None => (rest, ""),
            };
            let tail = if tail == "/" { "" } else { tail };
            format!(
                "{}://{}{}",
                scheme.to_lowercase(),
                host.to_lowercase(),
                tail
            )
        }
        None => match url.split_once(':') {
            Some((scheme, rest)) => format!("{}:{}", scheme.to_lowercase(), rest),
            None => url.to_string(),
        },
    }
}

/// Key under which two targets count as the same entry.
pub fn dedupe_key(t: &Target) -> String {
    match t {
        Target::Shortcut {
            original_path,
            resolved,
            args,
            ..
        } => {
            let p = resolved.as_deref().unwrap_or(original_path);
            format!("file:{}\0{}", norm_path(p), args.trim())
        }
        Target::Path { path } => format!("file:{}\0", norm_path(path)),
        Target::Url { url, .. } => format!("url:{}", norm_url(url)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn url_host_and_scheme_case_insensitive_path_sensitive() {
        let a = Target::Url {
            managed_path: None,
            url: "HTTPS://Example.COM/A?b=1".into(),
        };
        let b = Target::Url {
            managed_path: None,
            url: "https://example.com/A?b=1".into(),
        };
        let c = Target::Url {
            managed_path: None,
            url: "https://example.com/a?b=1".into(),
        };
        assert_eq!(dedupe_key(&a), dedupe_key(&b));
        assert_ne!(dedupe_key(&a), dedupe_key(&c));
    }

    #[test]
    fn shortcut_to_same_target_with_other_args_is_distinct() {
        let mk = |args: &str| Target::Shortcut {
            managed_path: PathBuf::new(),
            original_path: PathBuf::from(r"C:\x\a.lnk"),
            resolved: Some(PathBuf::from(r"C:\Apps\App.exe")),
            args: args.into(),
            workdir: None,
        };
        let p = Target::Path {
            path: PathBuf::from(r"c:\apps\app.exe"),
        };
        assert_eq!(dedupe_key(&mk("")), dedupe_key(&p));
        assert_ne!(dedupe_key(&mk("--x")), dedupe_key(&p));
    }
}
