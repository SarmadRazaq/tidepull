//! Downloads handed over by the browser add-on, through its host. Nothing here starts one: each
//! message only leads to a window in which the user decides.
use super::handed::Handed;
use super::{batch, file_info, main_window, refresh, tray, video};
use crate::app::app;
use crate::urls;
use crate::win32::dialog::Show;
use dm_api::browser::{parse, Item, Message, REFUSED, TAKEN};
use dm_api::{ProbeInfo, VideoPage};
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;

/// More windows than this at once would only bury the user; the rest wait.
const MAX_WINDOWS: usize = 10;
const MAX_WAITING: usize = 2000;

enum Todo {
    Open,
    One(batch::File, Hint),
    Several(Vec<batch::File>),
    Video(VideoPage),
}
thread_local! {
    static INBOX: RefCell<VecDeque<Todo>> = const { RefCell::new(VecDeque::new()) };
    static WINDOWS: Cell<usize> = const { Cell::new(0) };
}

/// Held by every window that another program has caused.
pub struct Token(());
impl Token {
    pub fn new() -> Self {
        WINDOWS.set(WINDOWS.get() + 1);
        Token(())
    }
}
impl Drop for Token {
    fn drop(&mut self) {
        WINDOWS.set(WINDOWS.get() - 1);
    }
}

fn weight(t: &Todo) -> usize {
    match t {
        Todo::Several(v) => v.len(),
        _ => 1,
    }
}
fn full(more: usize) -> bool {
    let now: usize = INBOX.with_borrow(|q| q.iter().map(weight).sum());
    now + file_info::waiting() + more > MAX_WAITING
}
/// Is there still room for one more window that the user has not asked for here?
pub fn room() -> bool {
    WINDOWS.get() < MAX_WINDOWS
}
/// The answer to one message. Windows come later, so that the browser is not kept waiting.
pub fn take(bytes: &[u8]) -> isize {
    let todo = match parse(bytes) {
        None => return REFUSED,
        Some(Message::Ping) => return TAKEN,
        Some(Message::Open) => Todo::Open,
        Some(Message::Video(_)) if full(1) => return REFUSED,
        Some(Message::Video(p)) => Todo::Video(p),
        Some(Message::Add(mut v)) => {
            if full(v.len()) {
                return REFUSED;
            }
            match v.pop() {
                Some(i) if v.is_empty() => {
                    let h = Hint::new(&i);
                    Todo::One(file(i), h)
                }
                last => Todo::Several(v.into_iter().chain(last).map(file).collect()),
            }
        }
    };
    INBOX.with_borrow_mut(|q| q.push_back(todo));
    app().hidden.post(tray::WM_BROWSER, 0, 0);
    TAKEN
}
/// Opens what there is room for. Called for every message and regularly.
pub fn show_waiting() {
    while !app().quitting.get() && room() {
        // Showing one may pump messages, so no borrow is held then.
        let Some(t) = INBOX.with_borrow_mut(|q| q.pop_front()) else {
            return;
        };
        match t {
            Todo::Open => main_window::show(),
            Todo::One(f, h) => {
                if let Some((f, h)) = refresh::offer(f, h) {
                    file_info::add_request(f.request, h, Show::Guarded, f.handed);
                }
            }
            Todo::Several(v) => batch::open_files(v, Show::Guarded),
            Todo::Video(p) => video::open(p, Show::Guarded),
        }
    }
}
fn file(i: Item) -> batch::File {
    let name = Hint::new(&i).name;
    let mut request = i.request;
    let (url, login) = urls::split_login(&request.url);
    request.credentials = login;
    request.url = url;
    let name = name.unwrap_or_else(|| urls::guess_name(&request.url));
    batch::File {
        handed: Some(Handed::new(&request, &name)),
        name,
        request,
    }
}

/// What the browser knows about the file.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Hint {
    /// Usable as it is.
    pub name: Option<String>,
    pub size: Option<u64>,
}
impl Hint {
    fn new(i: &Item) -> Hint {
        let usable = |s: &String| urls::name_problem(s).is_none();
        let given = i.file_name.as_deref().map(urls::clean_name);
        let given = given.filter(usable);
        let guess = urls::guess_name(&i.request.url);
        let mime = i.mime.as_deref().and_then(extension_of);
        let name = given.clone().unwrap_or_else(|| guess.clone());
        let name = match mime {
            Some(e) if urls::extension(&name).is_empty() => format!("{name}.{e}"),
            _ => name,
        };
        Hint {
            name: (given.is_some() || name != guess)
                .then_some(name)
                .filter(usable),
            size: i.size,
        }
    }
    /// The name to suggest once the server has answered. One the server itself gave comes
    /// first, but the browser knows more than the mere address says.
    pub fn better_than(&self, p: &ProbeInfo) -> String {
        match &self.name {
            Some(n) if p.file_name == urls::guess_name(&p.final_url) => n.clone(),
            _ => p.file_name.clone(),
        }
    }
}
/// For names without one. Only types that say clearly what the file is.
fn extension_of(mime: &str) -> Option<&'static str> {
    let m = mime.split(';').next()?.trim().to_ascii_lowercase();
    Some(match m.as_str() {
        "video/mp4" => "mp4",
        "video/webm" => "webm",
        "video/x-matroska" => "mkv",
        "video/quicktime" => "mov",
        "audio/mpeg" | "audio/mp3" => "mp3",
        "audio/mp4" | "audio/x-m4a" => "m4a",
        "audio/ogg" => "ogg",
        "audio/wav" | "audio/x-wav" => "wav",
        "audio/flac" | "audio/x-flac" => "flac",
        "application/pdf" => "pdf",
        "application/zip" | "application/x-zip-compressed" => "zip",
        "application/x-7z-compressed" => "7z",
        "application/gzip" => "gz",
        "image/jpeg" => "jpg",
        "image/png" => "png",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use dm_api::{Category, RequestSpec};

    fn hint(url: &str, name: Option<&str>, mime: Option<&str>) -> Hint {
        Hint::new(&Item {
            request: RequestSpec {
                url: url.into(),
                ..Default::default()
            },
            file_name: name.map(Into::into),
            mime: mime.map(Into::into),
            size: None,
        })
    }
    fn name(url: &str, name: Option<&str>, mime: Option<&str>) -> Option<String> {
        hint(url, name, mime).name
    }
    #[test]
    fn names_from_the_browser() {
        let u = "http://a.test/get?id=1";
        assert_eq!(name(u, Some("x.zip"), None).as_deref(), Some("x.zip"));
        let path = "C:\\Users\\me\\Downloads\\x.zip";
        assert_eq!(name(u, Some(path), None).as_deref(), Some("x.zip"));
        assert_eq!(
            name(u, Some("../../CON.txt"), None).as_deref(),
            Some("_CON.txt")
        );
        assert_eq!(name(u, Some(".."), None), None);
        assert_eq!(name(u, Some(&"x".repeat(300)), None), None);
        assert_eq!(name(u, None, None), None);
        let v = "http://a.test/videoplayback?x";
        let mp4 = Some("video/mp4; codecs=x");
        assert_eq!(name(v, None, mp4).as_deref(), Some("videoplayback.mp4"));
        assert_eq!(name(v, Some("a.bin"), mp4).as_deref(), Some("a.bin"));
        assert_eq!(name("http://a.test/a.zip", None, mp4), None);
    }
    #[test]
    fn whose_name_wins() {
        let p = |url: &str, name: &str| ProbeInfo {
            final_url: url.into(),
            file_name: name.into(),
            size: None,
            resumable: true,
            category: Category::General,
            suggested_dir: "C:\\".into(),
        };
        let h = hint("http://a.test/get", Some("page.zip"), None);
        // The server named it.
        let named = p("http://a.test/get", "server.zip");
        assert_eq!(h.better_than(&named), "server.zip");
        // Only the address did.
        let bare = p("http://b.test/raw", "raw");
        assert_eq!(h.better_than(&bare), "page.zip");
        assert_eq!(Hint::default().better_than(&bare), "raw");
    }
    #[test]
    fn windows_are_counted() {
        let a = Token::new();
        let b = Token::new();
        assert_eq!(WINDOWS.get(), 2);
        drop((a, b));
        assert_eq!(WINDOWS.get(), 0);
    }
}
