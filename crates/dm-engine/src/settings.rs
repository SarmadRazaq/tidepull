//! Default settings and validation of what the interface sends.
use crate::winfs;
use dm_api::*;
use std::path::{Component, Path, PathBuf, Prefix};

const TYPES: &[(Category, &str, &[&str])] = &[
    (Category::General, "", &[]),
    (
        Category::Compressed,
        "Compressed",
        &[
            "zip", "rar", "7z", "gz", "tgz", "bz2", "tbz2", "xz", "txz", "zst", "lz", "lz4",
            "lzma", "tar", "z", "cab", "arj", "lzh", "ace", "sit", "sitx", "iso", "img", "r00",
            "r01", "001",
        ],
    ),
    (
        Category::Documents,
        "Documents",
        &[
            "pdf", "doc", "docx", "docm", "dot", "dotx", "xls", "xlsx", "xlsm", "xlsb", "ppt",
            "pptx", "pps", "ppsx", "odt", "ods", "odp", "rtf", "txt", "md", "csv", "epub", "mobi",
            "azw3", "djvu", "ps", "tex", "xps",
        ],
    ),
    (
        Category::Music,
        "Music",
        &[
            "mp3", "wav", "wma", "flac", "aac", "m4a", "m4b", "ogg", "oga", "opus", "aif", "aiff",
            "ape", "alac", "mid", "midi", "mka", "ra", "ac3", "dts",
        ],
    ),
    (
        Category::Programs,
        "Programs",
        &[
            "exe",
            "msi",
            "msix",
            "msixbundle",
            "appx",
            "appxbundle",
            "msu",
            "msp",
            "apk",
            "xapk",
            "aab",
            "dmg",
            "pkg",
            "deb",
            "rpm",
            "appimage",
            "jar",
            "bin",
            "run",
            "vsix",
            "nupkg",
        ],
    ),
    (
        Category::Video,
        "Video",
        &[
            "mp4", "mkv", "avi", "mov", "wmv", "webm", "flv", "f4v", "m4v", "mpg", "mpeg", "mpe",
            "m2v", "m2ts", "mts", "ts", "vob", "ogv", "3gp", "3g2", "asf", "rm", "rmvb", "qt",
            "divx",
        ],
    ),
];

pub fn default_settings(data_dir: &Path) -> Settings {
    // Only named here; folders are created when a finished file goes into them.
    let base = winfs::downloads_dir()
        .filter(|d| d.is_absolute())
        .unwrap_or_else(|| data_dir.join("Finished"));
    Settings {
        max_connections: 8,
        site_limits: Vec::new(),
        speed_limit: None,
        proxy: ProxyMode::None,
        categories: TYPES
            .iter()
            .map(|(c, dir, ext)| CategoryRule {
                category: *c,
                extensions: ext.iter().map(|e| e.to_string()).collect(),
                dir: if dir.is_empty() {
                    base.clone()
                } else {
                    base.join(dir)
                },
            })
            .collect(),
        max_retries: 20,
        retry_delay_secs: 5,
        read_timeout_secs: 30,
    }
}

fn bad<T>(what: &str) -> Result<T, EngineError> {
    Err(EngineError::InvalidInput(what.into()))
}

/// An absolute folder on a drive or network share, without `..` or device paths.
pub fn check_dir(d: &Path) -> Result<PathBuf, EngineError> {
    let mut parts = d.components();
    let ok = match parts.next() {
        Some(Component::Prefix(p)) => matches!(p.kind(), Prefix::Disk(_) | Prefix::UNC(..)),
        _ => false,
    };
    let clean = d.components().skip(2).all(|c| match c {
        Component::Normal(n) => n
            .to_str()
            .is_some_and(|n| crate::filename::sanitize(n).as_deref() == Some(n)),
        _ => false,
    });
    if !ok || !d.is_absolute() || !clean || d.as_os_str().len() > 4096 {
        return bad("folder");
    }
    // Rebuilt from its parts: no doubled or mixed separators.
    Ok(d.components().collect())
}

pub fn check_limit(n: Option<u64>) -> Option<u64> {
    n.filter(|n| *n > 0)
}

/// Host name or address without port, path or anything else.
pub fn check_host(h: &str) -> Result<String, EngineError> {
    let h = h.trim().trim_start_matches('[').trim_end_matches(']');
    let text = if h.contains(':') {
        format!("http://[{h}]/")
    } else {
        format!("http://{h}/")
    };
    match url::Url::parse(&text) {
        Ok(u) if !h.is_empty() && !h.contains(['/', '\\', '@', '?', '#', ' ']) => {
            let host = u.host_str().unwrap_or("");
            Ok(host
                .trim_start_matches('[')
                .trim_end_matches(']')
                .to_string())
        }
        _ => bad("host"),
    }
}

/// Turns "host" (the default ports) or "host:port" into the keys a login is stored under:
/// one for http and one for https, as the user did not say which. With "http://" or
/// "https://" in front, only that one.
pub fn site_keys(h: &str) -> Result<Vec<String>, EngineError> {
    let h = h.trim();
    for (i, scheme) in ["http://", "https://"].into_iter().enumerate() {
        if let Some(rest) = h.strip_prefix(scheme) {
            if rest.contains('/') {
                return bad("host");
            }
            return Ok(vec![site_keys(rest)?.swap_remove(i)]);
        }
    }
    let bare_v6 = h.parse::<std::net::Ipv6Addr>().is_ok();
    let text = if bare_v6 {
        format!("[{h}]")
    } else {
        h.to_string()
    };
    if h.is_empty() || h.contains(['/', '\\', '@', '?', '#', ' ']) || h.ends_with(':') && !bare_v6 {
        return bad("host");
    }
    let parse = |scheme: &str| {
        crate::http::parse_url(&format!("{scheme}://{text}/"))
            .map(|(u, _)| u)
            .or_else(|_| bad("host"))
    };
    let (mut plain, mut secure) = (parse("http")?, parse("https")?);
    // Each hides its own default port, so an explicit one shows in at least one of them.
    if let Some(p) = plain.port().or(secure.port()) {
        if plain.set_port(Some(p)).is_err() || secure.set_port(Some(p)).is_err() {
            return bad("host");
        }
    }
    Ok(vec![
        crate::state::site_key(&plain),
        crate::state::site_key(&secure),
    ])
}

pub fn check_credentials(c: &Credentials) -> Result<(), EngineError> {
    let ok = |s: &str| s.len() <= 1024 && !s.chars().any(char::is_control);
    if !ok(&c.user) || !ok(&c.password.0) || c.user.contains(':') {
        return bad("user name or password");
    }
    Ok(())
}

pub fn check_settings(mut s: Settings, data_dir: &Path) -> Result<Settings, EngineError> {
    if !(1..=32).contains(&s.max_connections) {
        return bad("number of connections");
    }
    if s.site_limits.len() > 1000 {
        return bad("too many site limits");
    }
    for l in &mut s.site_limits {
        l.pattern = l.pattern.trim().to_ascii_lowercase();
        let ok =
            |c: char| c.is_alphanumeric() || matches!(c, '.' | '-' | '_' | '*' | ':' | '[' | ']');
        if l.pattern.is_empty() || l.pattern.len() > 253 || !l.pattern.chars().all(ok) {
            return bad("site pattern");
        }
        if !(1..=32).contains(&l.connections) {
            return bad("number of connections");
        }
    }
    s.speed_limit = check_limit(s.speed_limit);
    if let ProxyMode::Http { host, port } = &mut s.proxy {
        *host = check_host(host).map_err(|_| EngineError::InvalidInput("proxy address".into()))?;
        if *port == 0 {
            return bad("proxy port");
        }
    }
    if !(1..=3600).contains(&s.read_timeout_secs) {
        return bad("timeout");
    }
    if s.retry_delay_secs > 86_400 || s.max_retries > 100_000 {
        return bad("retries");
    }
    let defaults = default_settings(data_dir).categories;
    let mut out: Vec<CategoryRule> = Vec::new();
    for d in defaults {
        let mut rule = match s.categories.iter().find(|r| r.category == d.category) {
            Some(r) => r.clone(),
            None => d,
        };
        rule.dir = check_dir(&rule.dir)?;
        if rule.extensions.len() > 1000 {
            return bad("extensions");
        }
        let mut seen = std::collections::HashSet::new();
        rule.extensions = rule
            .extensions
            .iter()
            .map(|e| e.trim().trim_start_matches(['*', '.']).to_lowercase())
            .filter(|e| !e.is_empty() && e.len() <= 32 && seen.insert(e.clone()))
            .collect();
        out.push(rule);
    }
    s.categories = out;
    Ok(s)
}

/// `*` stands for any run of characters.
fn matches(pattern: &str, host: &str) -> bool {
    let mut parts = pattern.split('*');
    let first = parts.next().unwrap_or("");
    let Some(mut rest) = host.strip_prefix(first) else {
        return false;
    };
    let mut parts: Vec<&str> = parts.collect();
    let Some(last) = parts.pop() else {
        return rest.is_empty();
    };
    for p in parts {
        match rest.find(p) {
            Some(i) => rest = &rest[i + p.len()..],
            None => return false,
        }
    }
    rest.ends_with(last)
}

/// The first rule that fits the host wins.
pub fn site_limit(s: &Settings, url: &str) -> Option<u8> {
    if s.site_limits.is_empty() {
        return None;
    }
    let url = url::Url::parse(url).ok()?;
    let host = url.host_str()?;
    s.site_limits
        .iter()
        .find(|l| matches(&l.pattern, host))
        .map(|l| l.connections)
}

pub fn categorize(s: &Settings, file_name: &str) -> (Category, PathBuf) {
    let ext = crate::filename::extension(file_name);
    let rule = s
        .categories
        .iter()
        .find(|r| r.extensions.contains(&ext))
        .or_else(|| {
            s.categories
                .iter()
                .find(|r| r.category == Category::General)
        });
    match rule {
        Some(r) => (r.category, r.dir.clone()),
        None => (
            Category::General,
            winfs::downloads_dir().unwrap_or_default(),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn login_keys() {
        let k = |h: &str| site_keys(h).unwrap();
        assert_eq!(k("https://a.test"), ["site:https://a.test:443"]);
        assert_eq!(k("http://a.test"), ["site:http://a.test:80"]);
        assert_eq!(k("https://a.test:8443"), ["site:https://a.test:8443"]);
        assert!(site_keys("https://").is_err());
        assert!(site_keys("https://http://a.test").is_err());
        assert_eq!(
            k("Ex.org"),
            ["site:http://ex.org:80", "site:https://ex.org:443"]
        );
        assert_eq!(
            k("ex.org:80"),
            ["site:http://ex.org:80", "site:https://ex.org:80"]
        );
        assert_eq!(k("ex.org:443")[1], "site:https://ex.org:443");
        assert_eq!(
            k("ex.org:81"),
            ["site:http://ex.org:81", "site:https://ex.org:81"]
        );
        // The same key a URL gives, also for IPv6, with and without brackets.
        for (host, url) in [
            ("::1", "http://[::1]/x"),
            ("[::1]", "http://[0:0::1]/x"),
            ("[::1]:8080", "http://[::1]:8080/"),
            ("ex.org", "http://EX.org:80/a"),
        ] {
            let u = crate::http::parse_url(url).unwrap().0;
            assert_eq!(k(host)[0], crate::state::site_key(&u), "{host}");
        }
        for bad in [
            "", " ", "a/b", "u@h", "h:0", "h:99999", "h:", "[::1", "a b", "h?x",
        ] {
            assert!(site_keys(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn defaults_are_valid_and_distinct() {
        let s = default_settings(Path::new("C:\\data"));
        let mut all: Vec<&String> = s.categories.iter().flat_map(|c| &c.extensions).collect();
        let n = all.len();
        all.sort();
        all.dedup();
        assert_eq!(all.len(), n, "an extension is listed twice");
        assert_eq!(s.categories.len(), 6);
        let c = check_settings(s.clone(), Path::new("C:\\data")).unwrap();
        assert_eq!(categorize(&c, "a.ZIP").0, Category::Compressed);
        assert_eq!(categorize(&c, "a.tar.gz").0, Category::Compressed);
        assert_eq!(categorize(&c, "clip.mp4").0, Category::Video);
        assert_eq!(categorize(&c, "noext").0, Category::General);
        assert_eq!(categorize(&c, "noext").1, s.categories[0].dir);
    }

    #[test]
    fn folders() {
        for ok in ["C:\\a\\b", "C:\\", "C:/a//b/", "\\\\server\\share\\x"] {
            assert!(check_dir(Path::new(ok)).is_ok(), "{ok}");
        }
        assert_eq!(
            check_dir(Path::new("C:/a//b/")).unwrap().as_os_str(),
            "C:\\a\\b"
        );
        for no in [
            "",
            "a",
            "\\a",
            "C:a",
            "C:\\a\\..\\b",
            "\\\\.\\pipe\\x",
            "\\\\?\\C:\\x",
            "C:\\a:b",
            "C:\\nul",
        ] {
            assert!(check_dir(Path::new(no)).is_err(), "{no}");
        }
    }

    #[test]
    fn site_patterns() {
        let m = |p, h| assert!(matches(p, h), "{p} {h}");
        let n = |p, h| assert!(!matches(p, h), "{p} {h}");
        m("a.com", "a.com");
        m("*.a.com", "x.a.com");
        m("*", "anything");
        m("a*c*e", "abcde");
        n("*.a.com", "a.com");
        n("a.com", "xa.com");
        n("a.com", "a.com.evil");
        n("ab*ba", "aba");
    }

    #[test]
    fn rejects_bad_settings() {
        let base = default_settings(Path::new("C:\\data"));
        let t = |f: &dyn Fn(&mut Settings)| {
            let mut s = base.clone();
            f(&mut s);
            check_settings(s, Path::new("C:\\data"))
        };
        assert!(t(&|s| s.max_connections = 0).is_err());
        assert!(t(&|s| s.max_connections = 33).is_err());
        assert!(t(&|s| s.read_timeout_secs = 0).is_err());
        assert!(t(&|s| s.categories[1].dir = "rel".into()).is_err());
        let proxy = |h: &str, p| ProxyMode::Http {
            host: h.into(),
            port: p,
        };
        assert!(t(&|s| s.proxy = proxy("h/x", 1)).is_err());
        assert!(t(&|s| s.proxy = proxy("u:p@h", 1)).is_err());
        assert!(t(&|s| s.proxy = proxy("h", 0)).is_err());
        assert!(t(&|s| s.proxy = proxy("::1", 1)).is_ok());
        assert_eq!(t(&|s| s.speed_limit = Some(0)).unwrap().speed_limit, None);
        assert_eq!(t(&|s| s.categories.clear()).unwrap().categories.len(), 6);
    }
}
