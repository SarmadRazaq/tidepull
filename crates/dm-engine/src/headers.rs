//! Parsers for the response headers that matter. All input is untrusted.
use percent_encoding::percent_decode;
use std::time::{Duration, SystemTime};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContentRange {
    /// `bytes first-last/total`; the total may be `*`.
    Range {
        first: u64,
        last: u64,
        total: Option<u64>,
    },
    /// `bytes */total`
    Unsatisfied { total: u64 },
}

fn number(s: &str) -> Option<u64> {
    (!s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
        .then(|| s.parse().ok())
        .flatten()
}

pub fn parse_content_range(v: &str) -> Option<ContentRange> {
    let v = v.trim();
    let unit = v.get(..5)?;
    if !unit.eq_ignore_ascii_case("bytes") {
        return None;
    }
    let (range, total) = v[5..].trim_start().split_once('/')?;
    let (range, total) = (range.trim(), total.trim());
    if range == "*" {
        return number(total).map(|total| ContentRange::Unsatisfied { total });
    }
    let (a, b) = range.split_once('-')?;
    let (first, last) = (number(a.trim())?, number(b.trim())?);
    let total = match total {
        "*" => None,
        t => Some(number(t)?),
    };
    if last < first || last == u64::MAX || total.is_some_and(|t| last >= t) {
        return None;
    }
    Some(ContentRange::Range { first, last, total })
}

pub fn parse_content_length(v: &str) -> Option<u64> {
    number(v.trim())
}

/// Seconds or an HTTP date, capped at one hour.
pub fn parse_retry_after(v: &str, now: SystemTime) -> Option<Duration> {
    let v = v.trim();
    let d = match number(v) {
        Some(s) => Duration::from_secs(s),
        None => httpdate::parse_http_date(v)
            .ok()?
            .duration_since(now)
            .unwrap_or_default(),
    };
    Some(d.min(Duration::from_secs(3600)))
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Disposition {
    /// `filename*`, decoded.
    pub extended: Option<String>,
    /// `filename`, raw bytes.
    pub plain: Option<Vec<u8>>,
}

/// Splits `a; b="c;d"` at `sep` into parameters, minding quotes.
fn params(v: &[u8], sep: u8) -> Vec<(String, Vec<u8>)> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < v.len() {
        let mut key = Vec::new();
        while i < v.len() && v[i] != b'=' && v[i] != sep {
            key.push(v[i]);
            i += 1;
        }
        let mut val = Vec::new();
        if i < v.len() && v[i] == b'=' {
            i += 1;
            while i < v.len() && v[i].is_ascii_whitespace() {
                i += 1;
            }
            if i < v.len() && v[i] == b'"' {
                i += 1;
                while i < v.len() && v[i] != b'"' {
                    // Only \" is an escape: servers send raw backslashes in names.
                    if v[i] == b'\\' && v.get(i + 1) == Some(&b'"') {
                        i += 1;
                    }
                    val.push(v[i]);
                    i += 1;
                }
                while i < v.len() && v[i] != sep {
                    i += 1;
                }
            } else {
                while i < v.len() && v[i] != sep {
                    val.push(v[i]);
                    i += 1;
                }
                while val.last().is_some_and(|b| b.is_ascii_whitespace()) {
                    val.pop();
                }
            }
        }
        i += 1; // the separator
        let key = String::from_utf8_lossy(&key).trim().to_ascii_lowercase();
        out.push((key, val));
    }
    out
}

pub fn parse_disposition(v: &[u8]) -> Disposition {
    let mut d = Disposition::default();
    for (k, val) in params(v, b';') {
        match k.as_str() {
            "filename*" if d.extended.is_none() => d.extended = decode_extended(&val),
            "filename" if d.plain.is_none() && !val.is_empty() => d.plain = Some(val),
            _ => {}
        }
    }
    d
}

/// RFC 5987: `charset'language'percent-encoded`.
fn decode_extended(v: &[u8]) -> Option<String> {
    let mut parts = v.splitn(3, |b| *b == b'\'');
    let charset = parts.next()?;
    parts.next()?;
    let bytes: Vec<u8> = percent_decode(parts.next()?).collect();
    if charset.eq_ignore_ascii_case(b"utf-8") {
        String::from_utf8(bytes).ok()
    } else if charset.eq_ignore_ascii_case(b"iso-8859-1") {
        Some(bytes.iter().map(|b| *b as char).collect())
    } else {
        None
    }
}

/// Finds a Basic challenge. `Some(realm)` if there is one.
pub fn basic_challenge(v: &str) -> Option<Option<String>> {
    let lower = v.to_ascii_lowercase();
    let mut from = 0;
    while let Some(i) = lower[from..].find("basic") {
        let at = from + i;
        let end = at + 5;
        let starts = at == 0 || matches!(lower.as_bytes()[at - 1], b' ' | b',' | b'\t');
        let ends = lower
            .as_bytes()
            .get(end)
            .is_none_or(|b| matches!(b, b' ' | b','));
        if starts && ends {
            let rest = v.get(end..).unwrap_or("");
            let realm = params(rest.as_bytes(), b',')
                .into_iter()
                .find(|(k, _)| k == "realm")
                .map(|(_, v)| {
                    String::from_utf8_lossy(&v)
                        .chars()
                        .filter(|c| !c.is_control())
                        .take(200)
                        .collect::<String>()
                })
                .filter(|r| !r.is_empty());
            return Some(realm);
        }
        from = end;
    }
    None
}

/// Same validator, ignoring the weak marker.
pub fn same_etag(a: &str, b: &str) -> bool {
    a.trim_start_matches("W/") == b.trim_start_matches("W/")
}

pub fn is_strong_etag(e: &str) -> bool {
    e.len() >= 2 && e.starts_with('"') && e.ends_with('"')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn content_range() {
        use ContentRange::*;
        let r = |first, last, total| Some(Range { first, last, total });
        assert_eq!(parse_content_range("bytes 0-9/10"), r(0, 9, Some(10)));
        assert_eq!(parse_content_range("Bytes 5-9/*"), r(5, 9, None));
        assert_eq!(
            parse_content_range("bytes */0"),
            Some(Unsatisfied { total: 0 })
        );
        for bad in [
            "",
            "byte",
            "bytes",
            "bytes 0-9",
            "bytes 9-0/10",
            "bytes 0-10/10",
            "bytes -5/10",
            "bytes +1-2/10",
            "bytes 0-99999999999999999999/*",
            "bytes 0-18446744073709551615/*",
            "bytes */*",
            "items 0-9/10",
            "bytés 0-9/10",
        ] {
            assert_eq!(parse_content_range(bad), None, "{bad}");
        }
    }

    #[test]
    fn retry_after() {
        let now = httpdate::parse_http_date("Tue, 22 Dec 2026 10:00:00 GMT").unwrap();
        let p = |s| parse_retry_after(s, now).map(|d| d.as_secs());
        assert_eq!(p("7"), Some(7));
        assert_eq!(p("999999"), Some(3600));
        assert_eq!(p("Tue, 22 Dec 2026 10:00:30 GMT"), Some(30));
        assert_eq!(p("Tue, 22 Dec 2026 09:00:00 GMT"), Some(0));
        assert_eq!(p("soon"), None);
        assert_eq!(p("-3"), None);
    }

    #[test]
    fn disposition() {
        let p = |s: &str| parse_disposition(s.as_bytes());
        let plain = |s: &str| p(s).plain.map(|b| String::from_utf8(b).unwrap());
        assert_eq!(
            plain("attachment; filename=a.txt").as_deref(),
            Some("a.txt")
        );
        assert_eq!(
            plain("attachment; filename=\"a;b\\\"c.txt\" ; x=y").as_deref(),
            Some("a;b\"c.txt")
        );
        assert_eq!(
            plain("attachment; FileName = \"..\\..\\x.exe\"").as_deref(),
            Some("..\\..\\x.exe")
        );
        assert_eq!(plain("attachment; filename=\"open"), Some("open".into()));
        assert_eq!(plain("attachment; filename="), None);
        assert_eq!(
            p("a; filename*=iso-8859-1'en'%A3.txt").extended.as_deref(),
            Some("£.txt")
        );
        assert_eq!(p("a; filename*=utf-8''%ff").extended, None);
        assert_eq!(p("a; filename*=nothing").extended, None);
        assert_eq!(p("\"\\"), Disposition::default());
    }

    #[test]
    fn challenges() {
        assert_eq!(
            basic_challenge("Basic realm=\"My, site\""),
            Some(Some("My, site".into()))
        );
        assert_eq!(basic_challenge("Digest realm=\"x\", Basic"), Some(None));
        assert_eq!(basic_challenge("Digest realm=\"x\""), None);
        assert_eq!(basic_challenge("NotBasic"), None);
        assert_eq!(basic_challenge(""), None);
    }

    #[test]
    fn etags() {
        assert!(same_etag("W/\"a\"", "\"a\""));
        assert!(!same_etag("\"a\"", "\"b\""));
        assert!(is_strong_etag("\"a\""));
        assert!(!is_strong_etag("W/\"a\""));
    }
}
