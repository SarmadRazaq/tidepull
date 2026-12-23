//! What the browser add-on's host and the program say to each other; see docs/BROWSER.md.
//! Both ends check every message with `parse`: any program of this user can send one.
use crate::{RequestSpec, Secret, SiteCookies, VideoPage};
use serde::Deserialize;
use std::path::{Path, PathBuf};
use url::Url;

/// `dwData` of the WM_COPYDATA that carries a message.
pub const MAGIC: usize = 0x5449_4242;
pub const MAX_MESSAGE: usize = 1 << 20;
pub const MAX_ITEMS: usize = 500;
/// Class of the program's hidden window. Its title is the `instance_name`.
pub const HIDDEN_CLASS: &str = "TidepullMessages";

/// The program's answers to WM_COPYDATA. Anything else means that it did not look at it.
pub const TAKEN: isize = 1;
/// Closing down: not taken, but the way will soon be clear.
pub const CLOSING: isize = 2;
pub const REFUSED: isize = 3;

pub const MAX_COOKIES: usize = 10;
pub const MAX_COOKIE_HEADER: usize = 32 * 1024;
pub const MAX_USER_AGENT: usize = 1024;
const MAX_URL: usize = 16 * 1024;
const MAX_NAME: usize = 1024;
const MAX_STREAMS: usize = 5;
/// In characters.
pub const MAX_TITLE: usize = 300;

pub fn default_data_dir() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
    base.unwrap_or_else(std::env::temp_dir).join("Tidepull")
}

/// Name shared by all launches that use the same data folder.
pub fn instance_name(data_dir: &Path) -> String {
    let p = std::fs::canonicalize(data_dir).unwrap_or_else(|_| data_dir.to_path_buf());
    let s = p.to_string_lossy().to_lowercase();
    let s = s.trim_start_matches(r"\\?\").trim_end_matches(['\\', '/']);
    // FNV-1a: stable between builds, unlike the standard hasher.
    let h = s.bytes().fold(0xcbf29ce484222325u64, |h, b| {
        (h ^ b as u64).wrapping_mul(0x100000001b3)
    });
    format!("Tidepull-{h:016x}")
}

/// Can this be sent as the value of a header without adding another one?
pub fn header_ok(s: &str, max: usize) -> bool {
    s.len() <= max && !s.chars().any(char::is_control)
}

#[derive(Clone, Debug)]
pub struct Item {
    pub request: RequestSpec,
    /// Hints only, and not cleaned: the page chose them.
    pub file_name: Option<String>,
    pub mime: Option<String>,
    pub size: Option<u64>,
}
#[derive(Clone, Debug)]
pub enum Message {
    Ping,
    /// Show the main window.
    Open,
    Add(Vec<Item>),
    /// A player on a page, without a plain file; see docs/VIDEO.md.
    Video(VideoPage),
}

// No Debug for these: they hold cookies.
#[derive(Deserialize)]
struct RawMessage {
    v: u32,
    #[serde(rename = "type")]
    kind: String,
    items: Option<Vec<RawItem>>,
    page: Option<RawPage>,
}
#[derive(Deserialize)]
struct RawPage {
    url: String,
    title: Option<String>,
    streams: Option<Vec<String>>,
    user_agent: Option<String>,
}
#[derive(Deserialize)]
struct RawItem {
    url: String,
    referer: Option<String>,
    user_agent: Option<String>,
    file_name: Option<String>,
    mime: Option<String>,
    /// Browsers report -1 for an unknown size.
    size: Option<serde_json::Number>,
    cookies: Option<Vec<RawCookies>>,
}
#[derive(Deserialize)]
struct RawCookies {
    url: String,
    header: String,
}

fn web(s: &str) -> bool {
    s.len() <= MAX_URL
        && Url::parse(s).is_ok_and(|u| {
            matches!(u.scheme(), "http" | "https") && u.host_str().is_some_and(|h| !h.is_empty())
        })
}
/// None = not usable at all; Some(None) = none given.
fn agent(s: Option<String>) -> Option<Option<String>> {
    let s = s.filter(|u| !u.trim().is_empty());
    let ok = s.as_ref().is_none_or(|u| header_ok(u, MAX_USER_AGENT));
    ok.then_some(s)
}
fn video(r: RawPage) -> Option<VideoPage> {
    let streams = r.streams.unwrap_or_default();
    if !web(&r.url) || streams.len() > MAX_STREAMS || !streams.iter().all(|s| web(s)) {
        return None;
    }
    // A hint like the names of files: one that is not usable is left out.
    let title = r.title.filter(|t| {
        !t.trim().is_empty() && t.chars().count() <= MAX_TITLE && !t.chars().any(char::is_control)
    });
    Some(VideoPage {
        url: r.url,
        streams,
        title,
        user_agent: agent(r.user_agent)?,
    })
}
fn item(r: RawItem) -> Option<Item> {
    if !web(&r.url) {
        return None;
    }
    let raw = r.cookies.unwrap_or_default();
    if raw.len() > MAX_COOKIES {
        return None;
    }
    let mut cookies = vec![];
    for c in raw {
        if !web(&c.url) || !header_ok(&c.header, MAX_COOKIE_HEADER) {
            return None;
        }
        if !c.header.trim().is_empty() {
            cookies.push(SiteCookies {
                url: c.url,
                header: Secret(c.header),
            });
        }
    }
    let user_agent = agent(r.user_agent)?;
    let short = |s: Option<String>| s.filter(|s| !s.trim().is_empty() && s.len() <= MAX_NAME);
    Some(Item {
        request: RequestSpec {
            url: r.url,
            // Pages without a web address, such as about:blank, have none to give.
            referer: r.referer.filter(|s| web(s)),
            credentials: None,
            cookies,
            user_agent,
        },
        file_name: short(r.file_name),
        mime: short(r.mime),
        size: r.size.and_then(|n| n.as_u64()),
    })
}

/// None for anything that is not exactly a message of the agreed form.
pub fn parse(bytes: &[u8]) -> Option<Message> {
    if bytes.len() > MAX_MESSAGE {
        return None;
    }
    let m: RawMessage = serde_json::from_slice(bytes).ok()?;
    if m.v != 1 {
        return None;
    }
    match m.kind.as_str() {
        "ping" => Some(Message::Ping),
        "open" => Some(Message::Open),
        "add" => {
            let items = m.items?;
            if !(1..=MAX_ITEMS).contains(&items.len()) {
                return None;
            }
            let v: Option<Vec<Item>> = items.into_iter().map(item).collect();
            v.map(Message::Add)
        }
        "video" => video(m.page?).map(Message::Video),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn add(items: &str) -> Option<Vec<Item>> {
        match parse(format!(r#"{{"v":1,"type":"add","items":{items}}}"#).as_bytes()) {
            Some(Message::Add(v)) => Some(v),
            _ => None,
        }
    }
    #[test]
    fn full_item() {
        let v = add(
            r#"[{"url":"https://a.test/f?x=1","referer":"https://a.test/p","user_agent":"Mozilla/5.0",
            "file_name":"f.zip","mime":"application/zip","size":12,"new":[1],
            "cookies":[{"url":"https://a.test/","header":"a=b; c=d"},{"url":"https://b.test/","header":""}]}]"#,
        )
        .unwrap();
        let i = &v[0];
        assert_eq!(i.request.referer.as_deref(), Some("https://a.test/p"));
        assert_eq!(i.request.user_agent.as_deref(), Some("Mozilla/5.0"));
        assert_eq!((i.size, i.request.cookies.len()), (Some(12), 1));
        assert_eq!(i.request.cookies[0].header.0, "a=b; c=d");
        assert!(!format!("{v:?}").contains("a=b"));
    }
    #[test]
    fn only_the_address_is_needed() {
        let v = add(r#"[{"url":"http://a.test/"},{"url":"http://a.test/","size":-1,"cookies":null,"referer":"about:blank"}]"#).unwrap();
        assert!(v
            .iter()
            .all(|i| i.size.is_none() && i.request.referer.is_none()));
    }
    #[test]
    fn refused() {
        let long = format!(r#"[{{"url":"http://a/{}"}}]"#, "x".repeat(MAX_URL));
        let many = format!("[{}]", vec![r#"{"url":"http://a/"}"#; 501].join(","));
        let jar = [r#"{"url":"http://a/","header":"a=b"}"#; 11].join(",");
        let jar = format!(r#"[{{"url":"http://a/","cookies":[{jar}]}}]"#);
        for s in [
            "[]",
            "{}",
            "[{}]",
            r#"["http://a/"]"#,
            r#"[{"url":7}]"#,
            r#"[{"url":"file:///c:/x"}]"#,
            r#"[{"url":"javascript:alert(1)"}]"#,
            r#"[{"url":"http://a/"},{"url":"ftp://a/"}]"#,
            r#"[{"url":"http://a/","cookies":[{"url":"http://a/","header":"a=b\r\nX: y"}]}]"#,
            r#"[{"url":"http://a/","cookies":[{"url":"about:blank","header":"a=b"}]}]"#,
            r#"[{"url":"http://a/","user_agent":"a\nb"}]"#,
            &long,
            &many,
            &jar,
        ] {
            assert!(add(s).is_none(), "{}", &s[..s.len().min(80)]);
        }
        for s in [
            "",
            "null",
            "[]",
            r#"{"v":2,"type":"ping"}"#,
            r#"{"type":"ping"}"#,
            r#"{"v":1,"type":"add"}"#,
            r#"{"v":1,"type":"run"}"#,
            "{\"v\":1,\"type\":\"ping\"}x",
        ] {
            assert!(parse(s.as_bytes()).is_none(), "{s}");
        }
        assert!(parse(&[0xff, 0xfe]).is_none());
        assert!(parse("[".repeat(500_000).as_bytes()).is_none());
        assert!(parse(&vec![b' '; MAX_MESSAGE + 1]).is_none());
        assert!(matches!(
            parse(br#"{"v":1,"type":"open"}"#),
            Some(Message::Open)
        ));
    }
    fn page(p: &str) -> Option<VideoPage> {
        match parse(format!(r#"{{"v":1,"type":"video","page":{p}}}"#).as_bytes()) {
            Some(Message::Video(p)) => Some(p),
            _ => None,
        }
    }
    #[test]
    fn videos() {
        let p = page(
            r#"{"url":"https://a.test/watch?v=1","title":"Sea & sky","user_agent":"Mozilla/5.0",
            "streams":["https://b.test/m.m3u8"],"new":1}"#,
        );
        let want = VideoPage {
            url: "https://a.test/watch?v=1".into(),
            streams: vec!["https://b.test/m.m3u8".into()],
            title: Some("Sea & sky".into()),
            user_agent: Some("Mozilla/5.0".into()),
        };
        assert_eq!(p, Some(want));
        let p = page(r#"{"url":"http://a.test/","streams":null,"title":" ","user_agent":""}"#);
        let bare = VideoPage {
            url: "http://a.test/".into(),
            ..Default::default()
        };
        assert_eq!(p, Some(bare.clone()));
        // A title is only a hint.
        for t in ["é".repeat(301), "a\\nb".into()] {
            let p = page(&format!(r#"{{"url":"http://a.test/","title":"{t}"}}"#));
            assert_eq!(p, Some(bare.clone()));
        }
        let t = "é".repeat(300);
        let p = page(&format!(r#"{{"url":"http://a.test/","title":"{t}"}}"#)).unwrap();
        assert_eq!(p.title, Some(t));
    }
    #[test]
    fn videos_refused() {
        let long = format!(r#"{{"url":"http://a/{}"}}"#, "x".repeat(MAX_URL));
        let streams = |s: &str| format!(r#"{{"url":"http://a/","streams":[{s}]}}"#);
        let six = [r#""http://a/""#; 6].join(",");
        let ua = "x".repeat(MAX_USER_AGENT + 1);
        for s in [
            "null",
            "[]",
            "{}",
            r#"{"url":7}"#,
            r#"{"url":"file:///c:/x"}"#,
            r#"{"url":"--exec calc"}"#,
            r#"{"url":"http://a/","user_agent":"a\nb"}"#,
            &format!(r#"{{"url":"http://a/","user_agent":"{ua}"}}"#),
            &streams(r#""ftp://a/x.m3u8""#),
            &streams(r#""http://a/","blob:http://a/1""#),
            &streams("7"),
            &streams(&six),
            &long,
        ] {
            assert!(page(s).is_none(), "{}", &s[..s.len().min(80)]);
        }
        assert!(page(&streams(&six[..six.len() - 12])).is_some());
        assert!(parse(br#"{"v":1,"type":"video"}"#).is_none());
        assert!(parse(br#"{"v":1,"type":"video","items":[{"url":"http://a/"}]}"#).is_none());
    }
    #[test]
    fn instance_names() {
        let n = |s: &str| instance_name(Path::new(s));
        assert_eq!(n(r"Q:\No\Such"), n(r"q:\no\such\"));
        assert_ne!(n(r"Q:\No\Such"), n(r"Q:\No\Other"));
    }
}
