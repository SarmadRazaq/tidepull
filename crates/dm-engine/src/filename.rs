//! Safe Windows file names from untrusted input.
use percent_encoding::percent_decode;
use std::path::{Path, PathBuf};

const MAX_UNITS: usize = 200;

fn utf16_len(s: &str) -> usize {
    s.encode_utf16().count()
}

/// The longest prefix of `s` that fits in `max` UTF-16 units.
fn cut(s: &str, max: usize) -> &str {
    let mut used = 0;
    for (i, c) in s.char_indices() {
        used += c.len_utf16();
        if used > max {
            return &s[..i];
        }
    }
    s
}

fn is_bidi(c: char) -> bool {
    matches!(c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' | '\u{200E}' | '\u{200F}' | '\u{061C}')
}

fn is_reserved(name: &str) -> bool {
    let base = name.split('.').next().unwrap_or("").trim_end();
    let up = base.to_uppercase();
    if matches!(
        up.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) {
        return true;
    }
    let rest = up.strip_prefix("COM").or_else(|| up.strip_prefix("LPT"));
    rest.is_some_and(|r| {
        let mut c = r.chars();
        matches!(c.next(), Some('1'..='9' | '¹' | '²' | '³')) && c.next().is_none()
    })
}

/// Cleans an already decoded name. `None` if nothing usable is left.
pub fn sanitize(raw: &str) -> Option<String> {
    let last = raw.rsplit(['/', '\\']).next().unwrap_or("");
    let mapped: String = last
        .chars()
        .filter(|c| !is_bidi(*c))
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '|' | '?' | '*' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .collect();
    let trim = |s: &str| {
        s.trim_start()
            .trim_end_matches([' ', '.'])
            .trim_end()
            .to_string()
    };
    let mut name = trim(&mapped);
    // Trimming can expose more to trim (". ." and the like).
    loop {
        let again = trim(&name);
        if again == name {
            break;
        }
        name = again;
    }
    if name.is_empty() {
        return None;
    }
    if is_reserved(&name) {
        name.insert(0, '_');
    }
    if utf16_len(&name) > MAX_UNITS {
        let (stem, ext) = split_ext(&name);
        let ext = if utf16_len(ext) <= 40 { ext } else { "" };
        let stem = cut(stem, MAX_UNITS - utf16_len(ext)).trim_end_matches([' ', '.']);
        name = trim(&format!("{stem}{ext}"));
    }
    (!name.is_empty()).then_some(name)
}

/// ("name", ".ext"), or the whole name and "".
pub fn split_ext(name: &str) -> (&str, &str) {
    match name.rfind('.') {
        Some(i) if i > 0 => name.split_at(i),
        _ => (name, ""),
    }
}

/// `name` with this extension (".mp4"), added unless it has it already.
pub fn with_ext(name: &str, ext: &str) -> String {
    if format!(".{}", extension(name)) == ext {
        return name.to_string();
    }
    sanitize(&format!("{name}{ext}")).unwrap_or_else(|| format!("video{ext}"))
}

/// Lower-case extension without the dot.
pub fn extension(name: &str) -> String {
    split_ext(name).1.trim_start_matches('.').to_lowercase()
}

/// Percent-decodes once and cleans.
pub fn from_encoded(raw: &[u8]) -> Option<String> {
    let bytes: Vec<u8> = percent_decode(raw).collect();
    let text = match String::from_utf8(bytes) {
        Ok(s) => s,
        // Not UTF-8 after decoding: keep the text as it was sent.
        Err(_) => latin1_or_utf8(raw),
    };
    sanitize(&text)
}

pub fn latin1_or_utf8(raw: &[u8]) -> String {
    match std::str::from_utf8(raw) {
        Ok(s) => s.to_string(),
        Err(_) => raw.iter().map(|b| *b as char).collect(),
    }
}

/// Content-Disposition, then the URL path, then "download".
pub fn choose(disposition: Option<&[u8]>, url: &url::Url) -> String {
    disposition
        .and_then(|d| {
            let d = crate::headers::parse_disposition(d);
            d.extended
                .as_deref()
                .and_then(sanitize)
                .or_else(|| d.plain.as_deref().and_then(from_encoded))
        })
        .or_else(|| from_url(url))
        .unwrap_or_else(|| "download".into())
}

pub fn from_url(url: &url::Url) -> Option<String> {
    let last = url.path_segments()?.next_back()?;
    from_encoded(last.as_bytes())
}

/// `dir\name`, only if that really is a direct child of `dir`.
pub fn join(dir: &Path, name: &str) -> Option<PathBuf> {
    if sanitize(name).as_deref() != Some(name) {
        return None;
    }
    let p = dir.join(name);
    (p.parent() == Some(dir) && p.file_name() == Some(name.as_ref())).then_some(p)
}

/// "name.ext" -> "name (2).ext"
pub fn numbered(name: &str, n: u32) -> String {
    let (stem, ext) = split_ext(name);
    let suffix = format!(" ({n})");
    let room = MAX_UNITS.saturating_sub(utf16_len(ext) + utf16_len(&suffix));
    format!("{}{suffix}{ext}", cut(stem, room))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hostile_names() {
        for (i, o) in [
            ("a.zip", "a.zip"),
            ("../../evil.exe", "evil.exe"),
            ("..\\..\\evil.exe", "evil.exe"),
            ("C:\\Windows\\x.dll", "x.dll"),
            ("C:evil.exe", "C_evil.exe"),
            ("a.txt:stream", "a.txt_stream"),
            ("what?<>|*\".txt", "what______.txt"),
            ("trail. . .", "trail"),
            ("  lead", "lead"),
            ("tab\there\0", "tab_here_"),
            ("cod\u{202E}gpj.exe", "codgpj.exe"),
            ("con", "_con"),
            ("CON.txt", "_CON.txt"),
            ("con .txt", "_con .txt"),
            ("NUL.tar.gz", "_NUL.tar.gz"),
            ("com1", "_com1"),
            ("LPT².log", "_LPT².log"),
            ("com0", "com0"),
            ("com10", "com10"),
            ("CONIN$", "_CONIN$"),
            ("console.log", "console.log"),
            (".gitignore", ".gitignore"),
        ] {
            assert_eq!(sanitize(i).as_deref(), Some(o), "{i:?}");
        }
        for i in [
            "", ".", "..", "...", " . . ", "/", "a/", "x\\..", "\u{202E}",
        ] {
            assert_eq!(sanitize(i), None, "{i:?}");
        }
    }

    #[test]
    fn length_cap_keeps_extension() {
        let n = sanitize(&format!("{}.tar", "é".repeat(500))).unwrap();
        assert_eq!(utf16_len(&n), 200);
        assert!(n.ends_with(".tar"));
        let n = sanitize(&"😀".repeat(150)).unwrap();
        assert!(utf16_len(&n) <= 200);
        let n = sanitize(&format!("a.{}", "x".repeat(300))).unwrap();
        assert!(utf16_len(&n) <= 200);
        assert!(utf16_len(&numbered(&format!("{}.zip", "a".repeat(196)), 12)) <= 200);
    }

    #[test]
    fn sources_in_order() {
        let u = url::Url::parse("http://h/dir/from%20url.bin?x=/y.txt").unwrap();
        let c = |d: &[u8]| choose(Some(d), &u);
        assert_eq!(
            c(b"attachment; filename=\"a.txt\"; filename*=UTF-8''%e2%82%ac.txt"),
            "€.txt"
        );
        assert_eq!(c(b"attachment; filename=\"b c.txt\""), "b c.txt");
        assert_eq!(c(b"attachment; filename=\"..%2F..%2Fz.exe\""), "z.exe");
        // Decoded once only.
        assert_eq!(c(b"attachment; filename=\"%252e%252e.txt\""), "%2e%2e.txt");
        assert_eq!(c(b"attachment; filename=\"..\""), "from url.bin");
        assert_eq!(c(b"inline"), "from url.bin");
        assert_eq!(choose(None, &u), "from url.bin");
        let root = url::Url::parse("http://h/").unwrap();
        assert_eq!(choose(None, &root), "download");
    }

    #[test]
    fn join_stays_inside() {
        let d = Path::new("C:\\dl");
        assert_eq!(join(d, "a.txt"), Some(PathBuf::from("C:\\dl\\a.txt")));
        for bad in ["..", "a\\b", "C:\\x", "C:x", "a/b", "nul", "x:y", ""] {
            assert_eq!(join(d, bad), None, "{bad}");
        }
        assert!(join(Path::new("C:\\"), "a").is_some());
    }

    #[test]
    fn numbering() {
        assert_eq!(numbered("a.txt", 2), "a (2).txt");
        assert_eq!(numbered("a", 3), "a (3)");
        assert_eq!(numbered(".env", 2), ".env (2)");
    }

    #[test]
    fn random_bytes_never_escape() {
        let mut r = crate::util::testutil::Rng(5);
        let alphabet: Vec<char> = "ab./\\:%2eF*\u{202E}\0 CONul1²😀".chars().collect();
        for _ in 0..20_000 {
            let s: String = (0..r.below(12))
                .map(|_| alphabet[r.below(alphabet.len() as u64) as usize])
                .collect();
            if let Some(n) = from_encoded(s.as_bytes()) {
                assert!(join(Path::new("C:\\dl"), &n).is_some(), "{s:?} -> {n:?}");
            }
        }
    }
}
