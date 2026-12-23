//! Addresses: checking, guessing file names, finding them in text.
use dm_api::{Category, CategoryRule, Credentials, Secret};
use url::Url;

/// Returns the normalised address if it is a usable http(s) one.
pub fn parse(s: &str) -> Option<String> {
    let s = s.trim();
    if s.is_empty() || s.len() > 32 * 1024 || s.contains(char::is_whitespace) {
        return None;
    }
    let u = Url::parse(s).ok()?;
    (matches!(u.scheme(), "http" | "https") && u.host_str().is_some_and(|h| !h.is_empty()))
        .then(|| u.into())
}
/// Like `parse`, but accepts "example.com/file.zip" typed without a scheme.
pub fn parse_typed(s: &str) -> Option<String> {
    let t = s.trim();
    parse(t).or_else(|| {
        let host = t.split(['/', '?', '#']).next()?;
        (!t.contains("://") && host.contains('.') && !host.contains('@'))
            .then(|| parse(&format!("https://{t}")))?
    })
}
/// Takes a login written into the address ("https://user:password@host/") out of it, so that
/// it never shows on screen. The part after "#" goes too: it is never sent.
pub fn split_login(s: &str) -> (String, Option<Credentials>) {
    let Ok(mut u) = Url::parse(s) else {
        return (s.into(), None);
    };
    let c = (!u.username().is_empty()).then(|| Credentials {
        user: percent_decode(u.username()),
        password: Secret(percent_decode(u.password().unwrap_or(""))),
    });
    // These fail only for addresses that cannot hold a login.
    let _ = u.set_username("");
    let _ = u.set_password(None);
    u.set_fragment(None);
    (u.into(), c)
}
/// The site a login belongs to: the host, with its port when that is unusual.
pub fn host(s: &str) -> String {
    let u = Url::parse(s).ok();
    let h = u.as_ref().and_then(|u| Some((u.host_str()?, u.port())));
    match h {
        Some((h, Some(p))) => format!("{h}:{p}"),
        Some((h, None)) => h.into(),
        None => String::new(),
    }
}

/// "https://host" with the port if it is unusual: what a login is stored for.
pub fn origin(s: &str) -> String {
    let scheme = Url::parse(s).map_or(String::new(), |u| u.scheme().into());
    format!("{scheme}://{}", host(s))
}

/// Name to show until the server tells us the real one.
pub fn guess_name(url: &str) -> String {
    let u = Url::parse(url).ok();
    let seg = u
        .as_ref()
        .and_then(|u| u.path_segments()?.next_back().map(str::to_owned))
        .unwrap_or_default();
    let n = clean_name(&percent_decode(&seg));
    if n.is_empty() {
        "download".into()
    } else {
        n
    }
}
fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut o = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = |c: u8| (c as char).to_digit(16);
        if b[i] == b'%' && i + 2 < b.len() {
            if let (Some(h), Some(l)) = (hex(b[i + 1]), hex(b[i + 2])) {
                o.push((h * 16 + l) as u8);
                i += 3;
                continue;
            }
        }
        o.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&o).into_owned()
}
/// Drops characters Windows does not allow; the engine checks again.
pub fn clean_name(s: &str) -> String {
    let s: String = s
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or("")
        .chars()
        .filter(|c| {
            !c.is_control()
                && !matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{200e}' | '\u{200f}' | '\u{61c}')
        })
        .map(|c| if "<>:\"|?*".contains(c) { '_' } else { c })
        .collect();
    let s = s.trim_start().trim_end_matches([' ', '.']);
    if is_reserved(s) {
        format!("_{s}")
    } else {
        s.to_owned()
    }
}
/// Device names, which Windows treats specially whatever the extension.
fn is_reserved(name: &str) -> bool {
    let b = name.split('.').next().unwrap_or("").trim_end();
    let b = b.to_uppercase();
    let number = |p| {
        b.strip_prefix(p).is_some_and(|r| {
            let mut c = r.chars();
            matches!(c.next(), Some('1'..='9' | '¹' | '²' | '³')) && c.next().is_none()
        })
    };
    matches!(
        b.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) || number("COM")
        || number("LPT")
}
/// Longer names are shortened by the engine.
const LONGEST: usize = 200;
/// Why a typed file name cannot be used, if it cannot.
pub fn name_problem(s: &str) -> Option<&'static str> {
    // The engine would quietly use another name than the one shown, so refuse here whatever it
    // would change.
    if s.trim().is_empty() {
        Some("Enter a file name.")
    } else if is_reserved(s) {
        Some("Windows keeps this name for a device. Choose another file name.")
    } else if s.encode_utf16().count() > LONGEST {
        Some("The file name is too long. Use 200 characters or fewer.")
    } else if s != clean_name(s) {
        Some("The file name has characters Windows does not allow: < > : \" | ? * or a space or dot at the end.")
    } else {
        None
    }
}
pub fn extension(name: &str) -> String {
    match name.rsplit_once('.') {
        Some((a, e)) if !a.is_empty() => e.to_lowercase(),
        _ => String::new(),
    }
}
pub fn category_of(name: &str, rules: &[CategoryRule]) -> Category {
    let e = extension(name);
    rules
        .iter()
        .find(|r| !e.is_empty() && r.extensions.iter().any(|x| x.eq_ignore_ascii_case(&e)))
        .map_or(Category::General, |r| r.category)
}

/// Every distinct http(s) address in a piece of text, in order.
pub fn extract(text: &str) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    let mut seen = std::collections::HashSet::new();
    let split = |c: char| c.is_whitespace() || "\"'<>`|".contains(c);
    for w in text.split(split) {
        let l = w.to_ascii_lowercase();
        let Some(at) = [l.find("http://"), l.find("https://")]
            .into_iter()
            .flatten()
            .min()
        else {
            continue;
        };
        let mut s = w[at..].trim_end_matches(['.', ',', ';', '!']);
        // Drop a closing bracket only if it was opened outside the address.
        while let Some(t) = s.strip_suffix([')', ']', '}']) {
            if s.contains(['(', '[', '{']) {
                break;
            }
            s = t;
        }
        if let Some(u) = parse(s) {
            if seen.insert(u.clone()) {
                out.push(u);
            }
        }
    }
    out
}
/// The page of a YouTube video, as docs/VIDEO.md writes it, for any address of one. There the
/// page itself is never what the user wants to save.
pub fn video_page(url: &str) -> Option<String> {
    let u = Url::parse(url).ok()?;
    if !matches!(u.scheme(), "http" | "https") || u.port().is_some() {
        return None;
    }
    let h = u.host_str()?;
    let path: Vec<&str> = u.path_segments()?.filter(|s| !s.is_empty()).collect();
    let id = match (h, path.as_slice()) {
        ("youtu.be", [id]) => id.to_string(),
        ("youtube.com" | "www.youtube.com" | "m.youtube.com" | "music.youtube.com", ["watch"]) => {
            u.query_pairs().find(|p| p.0 == "v")?.1.into_owned()
        }
        (
            "youtube.com" | "www.youtube.com" | "m.youtube.com" | "www.youtube-nocookie.com",
            ["shorts" | "embed", id],
        ) => id.to_string(),
        _ => return None,
    };
    let ok = |b: u8| b.is_ascii_alphanumeric() || b == b'-' || b == b'_';
    // An embedded playlist has this word in the place of the video.
    (id.len() == 11 && id.bytes().all(ok) && id != "videoseries")
        .then(|| format!("https://www.youtube.com/watch?v={id}"))
}
/// Clipboard text that is exactly one address.
pub fn single(text: &str) -> Option<String> {
    let t = text.trim();
    (t.len() < 8192).then(|| parse(t)).flatten()
}
/// Clipboard monitoring offers only files of a type the user has set up, and videos.
pub fn worth_offering(text: &str, rules: &[CategoryRule]) -> Option<String> {
    let u = single(text)?;
    let known = category_of(&guess_name(&u), rules) != Category::General;
    (known || video_page(&u).is_some()).then_some(u)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn origin_keeps_the_scheme_and_unusual_port() {
        assert_eq!(origin("https://u:p@A.test/x?y"), "https://a.test");
        assert_eq!(origin("http://a.test:8080/x"), "http://a.test:8080");
    }
    fn rules() -> Vec<CategoryRule> {
        vec![CategoryRule {
            category: Category::Compressed,
            extensions: vec!["zip".into(), "7Z".into()],
            dir: "C:\\x".into(),
        }]
    }
    #[test]
    fn schemes() {
        assert!(parse("https://a.test/x").is_some());
        for s in [
            "",
            "ftp://a/x",
            "javascript:alert(1)",
            "file:///c:/x",
            "a b",
            "http://",
            "x",
        ] {
            assert_eq!(parse(s), None, "{s}");
        }
        assert_eq!(
            parse_typed("example.com/a.zip").as_deref(),
            Some("https://example.com/a.zip")
        );
        assert_eq!(parse_typed("hello"), None);
        assert_eq!(parse_typed("ftp://example.com/a"), None);
    }
    #[test]
    fn names() {
        assert_eq!(guess_name("http://a/b/My%20File.zip?x=1"), "My File.zip");
        assert_eq!(guess_name("http://a/"), "download");
        assert_eq!(guess_name("http://a/..%2f..%5cevil.exe"), "evil.exe");
        assert_eq!(guess_name("http://a/a%3Ab."), "a_b");
        assert_eq!(guess_name("http://a/%E2%80%AEgpj.exe"), "gpj.exe");
        assert_eq!(guess_name("http://a/%4"), "%4");
        assert!(name_problem("a?.zip").is_some() && name_problem("..").is_some());
        assert!(name_problem("ok.zip").is_none() && name_problem("console.txt").is_none());
        assert!(name_problem("con.txt").is_some() && name_problem("LPT1").is_some());
        assert!(name_problem(&"a".repeat(201)).is_some());
        assert_eq!(guess_name("http://a/nul.txt"), "_nul.txt");
    }
    #[test]
    fn logins_leave_the_address() {
        let (u, c) = split_login("https://me%40x:p%3Aw@a.test:81/f.zip?q=1#part");
        assert_eq!(u, "https://a.test:81/f.zip?q=1");
        let c = c.unwrap();
        assert_eq!((c.user.as_str(), c.password.0.as_str()), ("me@x", "p:w"));
        let (u, c) = split_login("https://a.test/f@b.zip");
        assert_eq!(u, "https://a.test/f@b.zip");
        assert!(c.is_none());
        assert_eq!(split_login("https://:pw@a.test/").0, "https://a.test/");
        assert_eq!(host("http://a.test:80/"), "a.test");
        assert_eq!(host("http://a.test:8080/"), "a.test:8080");
    }
    #[test]
    fn categories() {
        assert_eq!(category_of("A.ZIP", &rules()), Category::Compressed);
        assert_eq!(category_of("a.7z", &rules()), Category::Compressed);
        assert_eq!(category_of("zip", &rules()), Category::General);
        assert_eq!(category_of(".zip", &rules()), Category::General);
    }
    #[test]
    fn extraction() {
        let t = "See http://a.test/1.zip, (https://a.test/2.zip) and <a href=\"http://a.test/3_(x).zip\">\n\
                 http://a.test/1.zip ftp://no/ nothttp HTTPS://A.test/4";
        assert_eq!(
            extract(t),
            [
                "http://a.test/1.zip",
                "https://a.test/2.zip",
                "http://a.test/3_(x).zip",
                "https://a.test/4"
            ]
        );
        assert!(extract("nothing here").is_empty());
    }
    #[test]
    fn clipboard_logic() {
        assert_eq!(
            single("  https://a.test/x \r\n").as_deref(),
            Some("https://a.test/x")
        );
        assert_eq!(single("text https://a.test/x"), None);
        assert!(worth_offering("https://a.test/x.zip", &rules()).is_some());
        for t in [
            "see https://a.test/x.zip",
            "ftp://a.test/x.zip",
            "https://a.test/x.zip https://a.test/y.zip",
            "",
        ] {
            assert_eq!(worth_offering(t, &rules()), None, "{t}");
        }
        assert!(worth_offering("https://me:pw@a.test/x.zip", &rules()).is_some());
        assert!(worth_offering("https://a.test/page.html", &rules()).is_none());
        assert!(worth_offering("https://youtu.be/aqz-KE-bpKQ", &rules()).is_some());
        assert!(worth_offering("https://www.youtube.com/", &rules()).is_none());
    }
    #[test]
    fn videos() {
        for s in [
            "https://www.youtube.com/watch?v=aqz-KE-bpKQ",
            "http://youtube.com/watch?app=desktop&v=aqz-KE-bpKQ&list=PL1&t=30s#x",
            "https://m.youtube.com/watch/?v=aqz-KE-bpKQ",
            "https://youtu.be/aqz-KE-bpKQ?si=abc",
            "https://www.youtube.com/shorts/aqz-KE-bpKQ",
            "https://www.youtube-nocookie.com/embed/aqz-KE-bpKQ?rel=0",
        ] {
            let want = "https://www.youtube.com/watch?v=aqz-KE-bpKQ";
            assert_eq!(video_page(s).as_deref(), Some(want), "{s}");
        }
        for s in [
            "https://www.youtube.com/",
            "https://www.youtube.com/watch",
            "https://www.youtube.com/watch?v=short",
            "https://www.youtube.com/watch?v=aqz-KE-bpK%22",
            "https://www.youtube.com/playlist?list=PL1",
            "https://www.youtube.com/@channel/videos",
            "https://www.youtube.com/embed/videoseries?list=PL1",
            "https://youtube.com.evil.test/watch?v=aqz-KE-bpKQ",
            "https://notyoutube.com/watch?v=aqz-KE-bpKQ",
            "ftp://youtu.be/aqz-KE-bpKQ",
            "youtu.be",
        ] {
            assert_eq!(video_page(s), None, "{s}");
        }
    }
}
