//! "Get a new link": the address of an unfinished download has expired. The user starts the
//! download on its page once more, or pastes a new address, and it goes on where it stopped.
use super::browser::Hint;
use super::handed::Handed;
use super::{batch, file_info, progress, IDCANCEL, IDOK};
use crate::app::{app, Key, Reply};
use crate::win32::dialog::{self, Dialog, Show};
use crate::win32::template::Template;
use crate::win32::theme::{tone, Tone};
use crate::win32::*;
use crate::{format, model, urls};
use dm_api::*;
use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const TITLE: &str = "Get a new link";
const NAME: i32 = 10;
const SO_FAR: i32 = 11;
const STEPS: i32 = 12;
const PAGE: i32 = 13;
const LINK: i32 = 14;
const STATUS: i32 = 15;

pub fn template() -> Template {
    Template::new(TITLE, 320, 178)
        .value(NAME, (14, 11, 292, 11))
        .value(SO_FAR, (14, 25, 292, 9))
        .para(STEPS, (14, 42, 292, 27))
        .button(PAGE, "&Open the page", (14, 74, 78, 16))
        .label(
            -1,
            "Or paste a new &link to the same file",
            (14, 100, 292, 9),
        )
        .edit(LINK, 0, (14, 110, 292, 14))
        .para(STATUS, (14, 129, 292, 18))
        .default(IDOK, "&Continue", (188, 153, 60, 16))
        .button(IDCANCEL, "Cancel", (252, 153, 54, 16))
        .standalone()
}

/// How sure it is, before asking the server, that a link leads to the file we want.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Match {
    /// The size is right. Links often work only once, so the server is not asked first.
    Sure,
    /// The name is right and one of the sizes is unknown.
    Maybe,
    No,
}
fn matches(i: &DownloadInfo, h: &Hint) -> Match {
    let same = |n: &String| n.eq_ignore_ascii_case(&i.file_name);
    match (i.size, h.size) {
        (Some(a), Some(b)) if a == b => Match::Sure,
        (Some(_), Some(_)) => Match::No,
        _ if h.name.as_ref().is_some_and(same) => Match::Maybe,
        _ => Match::No,
    }
}
/// Why the file behind a new link is not the one we have a part of.
fn problem(i: &DownloadInfo, p: &ProbeInfo) -> Option<String> {
    let what = match (i.size, p.size) {
        _ if i.downloaded == 0 => return None,
        (Some(a), Some(b)) if a != b => format!(
            "This link leads to another file: {} instead of {}.",
            format::size(b),
            format::size(a)
        ),
        (Some(_), None) => "The server behind this link does not tell the size of the file.".into(),
        _ if !p.resumable => "The server behind this link cannot continue a download.".into(),
        _ => return None,
    };
    Some(format!("{what} Nothing was changed."))
}

/// Something the browser has handed over, until it is clear what it is for.
type Offer = (batch::File, Hint);

struct Refresh {
    id: DownloadId,
    w: Cell<Wnd>,
    probe: Cell<Option<RequestId>>,
    me: Weak<Refresh>,
}
thread_local! {
    static OPEN: RefCell<Vec<Weak<Refresh>>> = const { RefCell::new(vec![]) };
}
impl Refresh {
    fn info(&self) -> Option<DownloadInfo> {
        app().download(self.id).filter(model::can_refresh)
    }
    fn busy(&self, on: bool) {
        let w = self.w.get();
        for id in [PAGE, LINK, IDOK] {
            w.item(id).enable(!on);
        }
        if !on {
            self.buttons();
        }
    }
    fn buttons(&self) {
        let w = self.w.get();
        w.item(PAGE)
            .enable(self.info().is_some_and(|i| i.referer.is_some()));
        w.item(IDOK).enable(!w.get(LINK).trim().is_empty());
    }
    fn go(&self, request: RequestSpec, how: Show) {
        app().send(Command::Refresh {
            id: self.id,
            request,
        });
        // First, because only the program in front may open a window in front.
        if app().ui().show_progress {
            progress::open_as(self.id, how);
        }
        dialog::end(self.w.get(), 1);
    }
    /// Asks the server what is behind the link before anything changes.
    fn ask(&self, request: RequestSpec, offer: Option<Offer>) {
        let w = self.w.get();
        self.busy(true);
        w.set(STATUS, "Asking the server about the file...");
        let me = self.me.clone();
        let mut test = request.clone();
        test.referer = test.referer.or(self.info().and_then(|i| i.referer));
        let id = app().request(
            |req| Command::Probe { req, request: test },
            Box::new(move |r| {
                if let (Some(d), Reply::Probe(r)) = (me.upgrade(), r) {
                    d.answered(request, offer, r);
                }
            }),
        );
        self.probe.set(Some(id));
    }
    fn answered(
        &self,
        request: RequestSpec,
        offer: Option<Offer>,
        r: Result<ProbeInfo, EngineError>,
    ) {
        self.probe.set(None);
        let w = self.w.get();
        let Some(i) = self.info().filter(|_| w.exists()) else {
            return;
        };
        let how = if offer.is_some() {
            Show::Guarded
        } else {
            Show::Front
        };
        let bad = match r {
            Ok(p) => problem(&i, &p),
            // The engine asks for the login itself.
            Err(EngineError::AuthRequired) => None,
            Err(e) => Some(format::sentence(&format::error(&e))),
        };
        let Some(bad) = bad else {
            return self.go(request, how);
        };
        self.busy(false);
        match offer {
            // Not for this download after all, so it is a new one.
            Some((f, h)) => {
                w.set(STATUS, "");
                file_info::add_request(f.request, h, how, f.handed);
            }
            None => {
                w.set(STATUS, &bad);
                w.item(LINK).focus();
                w.select_all(LINK);
            }
        }
    }
}
impl Dialog for Refresh {
    fn template(&self) -> Template {
        template()
    }
    fn init(&self, w: Wnd) {
        self.w.set(w);
        tone(w, NAME, Tone::Title);
        tone(w, SO_FAR, Tone::Muted);
        w.cue(LINK, "https://");
        let page = self.info().is_some_and(|i| i.referer.is_some());
        w.set(
            STEPS,
            if page {
                "Some links stop working after a while. Open the page this file came from and \
                 start the download there again. Tidepull notices it and continues where it \
                 stopped."
            } else {
                "Some links stop working after a while. Start the download again on the page \
                 this file came from. Tidepull notices it and continues where it stopped."
            },
        );
        self.refresh(w);
        self.buttons();
        OPEN.with_borrow_mut(|v| {
            v.retain(|x| x.strong_count() > 0);
            v.push(self.me.clone());
        });
        let first = if page { PAGE } else { LINK };
        w.post(WM_NEXTDLGCTL, w.item(first).0 as usize, 1);
    }
    fn refresh(&self, w: Wnd) {
        let Some(i) = self.info() else {
            // Finished or on its way there.
            return w.post(WM_COMMAND, IDCANCEL as usize, 0);
        };
        w.set(NAME, &i.file_name);
        let done = app()
            .progress(self.id)
            .map_or(i.downloaded, |p| p.downloaded);
        w.set(
            SO_FAR,
            &match i.size {
                Some(n) => format!("{} of {} received", format::size(done), format::size(n)),
                None => format!("{} received, size unknown", format::size(done)),
            },
        );
    }
    fn command(&self, w: Wnd, id: i32, code: u32) {
        match id {
            PAGE => {
                if let Some(u) = self.info().and_then(|i| i.referer) {
                    shell::open_page(&u);
                    w.set(
                        STATUS,
                        "Waiting for the download to start in the browser...",
                    );
                }
            }
            LINK if code == EN_CHANGE && self.probe.get().is_none() => self.buttons(),
            IDOK if self.probe.get().is_none() => {
                let Some(u) = urls::parse_typed(&w.get(LINK)) else {
                    w.set(STATUS, "This is not an http or https address.");
                    return w.item(LINK).focus();
                };
                let (url, credentials) = urls::split_login(&u);
                let request = RequestSpec {
                    url,
                    credentials,
                    ..Default::default()
                };
                self.ask(request, None);
            }
            _ => {}
        }
    }
    fn destroyed(&self) {
        if let Some(p) = self.probe.take() {
            app().cancel_probe(p);
        }
    }
}

pub fn open(id: DownloadId) {
    if !app().download(id).is_some_and(|i| model::can_refresh(&i)) {
        return;
    }
    app().show_window(Key::Refresh(id), Show::Front, || {
        Rc::new_cyclic(|me| Refresh {
            id,
            w: Cell::new(Wnd::NULL),
            probe: Cell::new(None),
            me: me.clone(),
        })
    });
}
fn windows() -> Vec<Rc<Refresh>> {
    let v: Vec<_> = OPEN.with_borrow(|v| v.iter().filter_map(Weak::upgrade).collect());
    v.into_iter()
        .filter(|d| d.w.get().exists() && d.probe.get().is_none())
        .collect()
}
/// The browser has started a download. Gives it back if no open window waits for it.
pub fn offer(f: batch::File, h: Hint) -> Option<(batch::File, Hint)> {
    let all: Vec<_> = windows()
        .into_iter()
        .filter_map(|d| Some((matches(&d.info()?, &h), d)))
        .collect();
    let of = |m| all.iter().find(|x| x.0 == m).map(|x| x.1.clone());
    if let Some(d) = of(Match::Sure) {
        d.go(f.request, Show::Guarded);
        // It counts as decided only now that the engine has it.
        drop::<Option<Handed>>(f.handed);
        return None;
    }
    match of(Match::Maybe) {
        Some(d) => {
            d.ask(f.request.clone(), Some((f, h)));
            None
        }
        None => Some((f, h)),
    }
}
/// The user has copied an address: it can only be meant for the one window that waits for one.
pub fn paste(url: &str) -> bool {
    match windows().as_slice() {
        [d] if d.w.get().get(LINK).trim().is_empty() => {
            d.w.get().set(LINK, url);
            d.buttons();
            true
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::tests::info;

    fn hint(name: &str, size: Option<u64>) -> Hint {
        Hint {
            name: Some(name.into()),
            size,
        }
    }
    #[test]
    fn which_browser_download_is_meant() {
        let i = info(1, "a.zip", Some(100), Status::Stopped);
        assert_eq!(matches(&i, &hint("other.zip", Some(100))), Match::Sure);
        assert_eq!(matches(&i, &hint("a.zip", Some(101))), Match::No);
        assert_eq!(matches(&i, &hint("A.zip", None)), Match::Maybe);
        assert_eq!(matches(&i, &hint("b.zip", None)), Match::No);
        assert_eq!(matches(&i, &Hint::default()), Match::No);
        let i = info(1, "a.zip", None, Status::Stopped);
        assert_eq!(matches(&i, &hint("a.zip", Some(5))), Match::Maybe);
    }
    #[test]
    fn links_to_something_else() {
        let p = |size, resumable| ProbeInfo {
            final_url: "http://a.test/".into(),
            file_name: "a".into(),
            size,
            resumable,
            category: Category::General,
            suggested_dir: "C:\\".into(),
        };
        let mut i = info(1, "a.zip", Some(100), Status::Stopped);
        assert_eq!(problem(&i, &p(Some(7), true)), None);
        i.downloaded = 50;
        assert_eq!(problem(&i, &p(Some(100), true)), None);
        assert!(problem(&i, &p(Some(7), true)).unwrap().contains("another"));
        assert!(problem(&i, &p(None, true)).is_some());
        assert!(problem(&i, &p(Some(100), false)).is_some());
    }
}
