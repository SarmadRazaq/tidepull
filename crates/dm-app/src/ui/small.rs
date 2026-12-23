//! Small dialogs: notices, questions, find, speed limiter, About.
use super::{set_icon, IDCANCEL, IDOK};
use crate::app::app;
use crate::icons::{icon, Art};
use crate::win32::dialog::{self, Dialog, Show};
use crate::win32::gdi::Icon;
use crate::win32::template::Template;
use crate::win32::{listview as lv, *};
use crate::{format, model};
use dm_api::*;
use std::cell::RefCell;
use std::rc::Rc;
use windows_sys::Win32::UI::Controls::{LVS_EX_FULLROWSELECT, LVS_NOCOLUMNHEADER, LVS_SINGLESEL};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

type Out<T> = RefCell<Option<T>>;

#[cfg(test)]
pub fn templates() -> Vec<(&'static str, Template)> {
    vec![
        ("notice", notice_template("Title")),
        ("limiter", limiter_template()),
        ("about", about_template()),
        ("keys", keys_template()),
        ("delete", delete_template()),
        ("exists", exists_template()),
        ("duplicate", duplicate_template()),
        ("queue", queue_template()),
        ("text", text_template("Title", "Label")),
    ]
}

// ---- Notice that does not block ----

struct Notice {
    title: String,
    text: String,
    icon: RefCell<Option<Icon>>,
}
fn notice_template(title: &str) -> Template {
    Template::new(title, 270, 92)
        .icon(10, (10, 10, 21, 20))
        .para(11, (40, 10, 220, 56))
        .default(IDOK, "OK", (210, 71, 50, 14))
}
impl Dialog for Notice {
    fn template(&self) -> Template {
        notice_template(&self.title)
    }
    fn init(&self, w: Wnd) {
        w.set(11, &self.text);
        let i = icon(Art::App, scale(32, w.dpi()));
        set_icon(w, 10, &i);
        self.icon.replace(Some(i));
    }
    fn command(&self, w: Wnd, id: i32, _: u32) {
        if id == IDOK {
            dialog::end(w, 1);
        }
    }
}
pub fn notice(title: &str, text: &str) {
    notice_as(title, text, Show::Front);
}
/// For news that did not come from something the user just did.
pub fn news(title: &str, text: &str) {
    notice_as(title, text, Show::Quiet);
}
pub fn notice_as(title: &str, text: &str, how: Show) {
    let d = Notice {
        title: title.into(),
        text: text.into(),
        icon: RefCell::new(None),
    };
    dialog::open(Rc::new(d), app().main.get(), how);
}

// ---- Stopping ----

/// Every way of stopping comes through here, so that none loses data without asking.
/// `affected` picks the downloads that would stop. False = the user decided against it.
fn may_stop(owner: Wnd, affected: impl Fn(&DownloadInfo) -> bool) -> bool {
    let lost = app().with_list(|d, _| model::lost_by_stopping(d.values().filter(|i| affected(i))));
    model::loss_warning(&lost).is_none_or(|t| {
        let q = format!("{t}\n\nStop anyway?");
        message_box(owner, "Stop", &q, BoxKind::YesNoWarn)
    })
}
pub fn stop(owner: Wnd, ids: Vec<DownloadId>) -> bool {
    let go = may_stop(owner, |i| ids.contains(&i.id));
    if go {
        app().send(Command::Stop(ids));
    }
    go
}
pub fn stop_all(owner: Wnd) {
    if may_stop(owner, |_| true) {
        app().send(Command::StopAll);
    }
}
/// Stopping a queue also stops its running downloads.
pub fn stop_queue(owner: Wnd, q: QueueId) {
    if may_stop(owner, |i| i.queue == Some(q)) {
        app().send(Command::StopQueue(q));
    }
}

// ---- Speed limiter ----

struct Limiter {
    on: bool,
    kb: u64,
    out: Out<(bool, u64)>,
    icon: RefCell<Option<Icon>>,
}
fn limiter_template() -> Template {
    Template::new("Speed limiter", 240, 102)
        .icon(20, (10, 10, 21, 20))
        .check(10, "&Limit the total download speed", (42, 10, 190, 10))
        .label(-1, "&Maximum", (42, 30, 40, 9))
        .edit(11, ES_NUMBER as u32, (84, 28, 50, 14))
        .label(-1, "KB/sec", (140, 30, 60, 9))
        .para(12, (42, 50, 190, 18))
        .default(IDOK, "OK", (127, 81, 50, 14))
        .button(IDCANCEL, "Cancel", (183, 81, 50, 14))
}
impl Dialog for Limiter {
    fn template(&self) -> Template {
        limiter_template()
    }
    fn init(&self, w: Wnd) {
        w.check(10, self.on);
        w.set(11, &self.kb.to_string());
        w.item(11).enable(self.on);
        w.set(12, "The limit is shared by all downloads. A limit for one file can be set in its progress window.");
        let i = icon(Art::Speed, scale(32, w.dpi()));
        set_icon(w, 20, &i);
        self.icon.replace(Some(i));
    }
    fn command(&self, w: Wnd, id: i32, _: u32) {
        match id {
            10 => w.item(11).enable(w.checked(10)),
            IDOK => match (w.checked(10), w.get_num(11)) {
                (on, Some(kb @ 1..=1_000_000_000)) => {
                    self.out.replace(Some((on, kb)));
                    dialog::end(w, 1);
                }
                (false, _) => {
                    self.out.replace(Some((false, self.kb)));
                    dialog::end(w, 1);
                }
                _ => {
                    message_box(
                        w,
                        "Speed limiter",
                        "Enter a speed of 1 KB/sec or more.",
                        BoxKind::Error,
                    );
                    w.item(11).focus();
                }
            },
            _ => {}
        }
    }
}
pub fn limiter(owner: Wnd, on: bool, kb: u64) -> Option<(bool, u64)> {
    let d = Rc::new(Limiter {
        on,
        kb,
        out: Out::default(),
        icon: RefCell::new(None),
    });
    dialog::run(d.clone(), owner);
    d.out.take()
}

// ---- About and shortcuts ----

struct About(RefCell<Option<Icon>>);
fn about_template() -> Template {
    Template::new("About Tidepull", 230, 110)
        .icon(10, (12, 12, 32, 30))
        .label(-1, "Tidepull", (56, 12, 160, 9))
        .label(11, "", (56, 24, 160, 9))
        .label(
            -1,
            "A download manager for Windows. It splits files into parts, fetches them at the same time and continues after interruptions.",
            (56, 42, 164, 38),
        )
        .default(IDOK, "OK", (173, 89, 50, 14))
}
impl Dialog for About {
    fn template(&self) -> Template {
        about_template()
    }
    fn init(&self, w: Wnd) {
        w.set(11, concat!("Version ", env!("CARGO_PKG_VERSION")));
        let i = icon(Art::App, scale(48, w.dpi()));
        set_icon(w, 10, &i);
        self.0.replace(Some(i));
    }
    fn command(&self, w: Wnd, id: i32, _: u32) {
        if id == IDOK {
            dialog::end(w, 1);
        }
    }
}
pub fn about(owner: Wnd) {
    dialog::run(Rc::new(About(RefCell::new(None))), owner);
}

struct Keys;
const KEYS: [(&str, &str); 14] = [
    ("Alt", "Open the menu"),
    ("Ctrl+N", "Add a new download"),
    ("Ctrl+V", "Add the addresses on the clipboard"),
    ("Ctrl+R", "Resume the selected downloads"),
    ("Ctrl+S", "Pause the selected downloads"),
    ("Ctrl+Shift+S", "Pause all"),
    ("Del", "Remove the selected downloads"),
    ("Enter", "Open the file or its window"),
    ("Ctrl+Enter", "Open the folder"),
    ("Alt+Enter", "Properties"),
    ("Ctrl+C", "Copy the address"),
    ("Ctrl+F", "Search"),
    ("Ctrl+O", "Options"),
    ("Tab", "Move between the search, list and side panel"),
];
fn keys_template() -> Template {
    let mut t = Template::new("Keyboard shortcuts", 240, 202);
    for (n, (k, v)) in KEYS.iter().enumerate() {
        let y = 8 + n as i16 * 12;
        t = t.label(-1, k, (10, y, 62, 9)).label(-1, v, (76, y, 156, 9));
    }
    t.default(IDOK, "OK", (183, 181, 50, 14))
}
impl Dialog for Keys {
    fn template(&self) -> Template {
        keys_template()
    }
    fn command(&self, w: Wnd, id: i32, _: u32) {
        if id == IDOK {
            dialog::end(w, 1);
        }
    }
}
pub fn keys(owner: Wnd) {
    dialog::run(Rc::new(Keys), owner);
}

// ---- Delete ----

struct Delete {
    items: Vec<DownloadInfo>,
    out: Out<bool>,
    icon: RefCell<Option<Icon>>,
}
fn delete_template() -> Template {
    Template::new("Remove downloads", 300, 172)
        .icon(20, (10, 9, 21, 20))
        .para(10, (40, 9, 250, 18))
        .list(11, LVS_NOCOLUMNHEADER | LVS_SINGLESEL, (40, 32, 250, 70))
        .para(12, (40, 108, 250, 9))
        .check(
            13,
            "&Also delete the finished files from the disk",
            (40, 124, 250, 10),
        )
        .default(IDOK, "&Remove", (184, 151, 50, 14))
        .button(IDCANCEL, "Cancel", (240, 151, 50, 14))
}
impl Dialog for Delete {
    fn template(&self) -> Template {
        delete_template()
    }
    fn init(&self, w: Wnd) {
        let n = self.items.len();
        let done = self
            .items
            .iter()
            .filter(|i| i.status == Status::Complete)
            .count();
        w.set(
            10,
            &match n {
                1 => "Remove this download from the list?".into(),
                _ => format!("Remove these {n} downloads from the list?"),
            },
        );
        let l = w.item(11);
        lv::style(l, LVS_EX_FULLROWSELECT);
        let cw = l.client().right - unsafe { GetSystemMetrics(SM_CXVSCROLL) };
        lv::column(l, 0, "", cw * 7 / 10, false);
        lv::column(l, 1, "", cw * 3 / 10, false);
        let rows: Vec<_> = self
            .items
            .iter()
            .map(|i| vec![i.file_name.clone(), format::status(i, i.downloaded)])
            .collect();
        lv::sync(l, &rows);
        w.set(
            12,
            match (done, n - done) {
                (_, 0) => "The finished files stay on the disk unless you tick the box below.",
                (0, _) => "The part already received for unfinished downloads will be deleted.",
                _ => "Parts of unfinished downloads will be deleted. Finished files stay.",
            },
        );
        w.item(13).show(done > 0);
        let i = icon(Art::Alert, scale(32, w.dpi()));
        set_icon(w, 20, &i);
        self.icon.replace(Some(i));
    }
    fn command(&self, w: Wnd, id: i32, _: u32) {
        if id != IDOK {
            return;
        }
        let files = w.checked(13);
        if files {
            let done: Vec<_> = self
                .items
                .iter()
                .filter(|i| i.status == Status::Complete)
                .map(|i| i.dir.join(&i.file_name).display().to_string())
                .collect();
            let more = done.len().saturating_sub(12);
            let mut list = done[..done.len() - more].join("\n");
            if more > 0 {
                list += &format!("\n...and {more} more");
            }
            let q = format!(
                "Permanently delete {} from the disk?\n\n{list}\n\nThis cannot be undone.",
                if done.len() == 1 {
                    "this file".into()
                } else {
                    format!("these {} files", done.len())
                }
            );
            if !message_box(w, "Delete files", &q, BoxKind::YesNoWarn) {
                return;
            }
        }
        self.out.replace(Some(files));
        dialog::end(w, 1);
    }
}
pub fn delete(owner: Wnd, ids: Vec<DownloadId>) {
    let a = app();
    let items: Vec<_> = ids.iter().filter_map(|i| a.download(*i)).collect();
    if items.is_empty() {
        return;
    }
    let shown: Vec<_> = items
        .iter()
        .map(|i| (i.id, i.status == Status::Complete))
        .collect();
    let d = Rc::new(Delete {
        items,
        out: Out::default(),
        icon: RefCell::new(None),
    });
    dialog::run(d.clone(), owner);
    let Some(files) = d.out.take() else { return };
    // A download that finished while the question was open was not in the list of files
    // the user agreed to delete.
    let (agreed, late): (Vec<_>, Vec<_>) = shown.into_iter().partition(|(id, was)| {
        *was || a
            .download(*id)
            .is_some_and(|i| i.status != Status::Complete)
    });
    let ids = |v: Vec<(DownloadId, bool)>| v.into_iter().map(|x| x.0).collect::<Vec<_>>();
    let mode = if files {
        DeleteFiles::TempAndFinished
    } else {
        DeleteFiles::TempOnly
    };
    // Unfinished ones go separately with TempOnly for the same reason.
    let (done, open): (Vec<_>, Vec<_>) = agreed.into_iter().partition(|x| x.1);
    for (v, files) in [
        (done, mode),
        (open, DeleteFiles::TempOnly),
        (late, DeleteFiles::TempOnly),
    ] {
        if !v.is_empty() {
            a.send(Command::Delete { ids: ids(v), files });
        }
    }
}

// ---- File exists / address already in the list ----

struct Choice {
    make: fn() -> Template,
    text: String,
    out: Out<usize>,
    icon: RefCell<Option<Icon>>,
}
fn exists_template() -> Template {
    Template::new("File already exists", 300, 122)
        .icon(20, (10, 9, 21, 20))
        .para(10, (40, 9, 250, 26))
        .radio(
            11,
            "&Add a number to the new file's name",
            true,
            (40, 42, 250, 10),
        )
        .radio(12, "&Replace the existing file", false, (40, 56, 250, 10))
        .radio(13, "&Choose another name", false, (40, 70, 250, 10))
        .default(IDOK, "OK", (184, 101, 50, 14))
        .button(IDCANCEL, "Cancel", (240, 101, 50, 14))
}
fn duplicate_template() -> Template {
    Template::new("Address already in the list", 300, 122)
        .icon(20, (10, 9, 21, 20))
        .para(10, (40, 9, 250, 26))
        .radio(11, "&Show the existing download", true, (40, 42, 250, 10))
        .radio(
            12,
            "&Add it again with a numbered name",
            false,
            (40, 56, 250, 10),
        )
        .check(14, "&Do this every time", (40, 78, 250, 10))
        .default(IDOK, "OK", (184, 101, 50, 14))
        .button(IDCANCEL, "Cancel", (240, 101, 50, 14))
}
impl Dialog for Choice {
    fn template(&self) -> Template {
        (self.make)()
    }
    fn init(&self, w: Wnd) {
        w.set(10, &self.text);
        w.check(11, true);
        let i = icon(Art::Documents, scale(32, w.dpi()));
        set_icon(w, 20, &i);
        self.icon.replace(Some(i));
    }
    fn command(&self, w: Wnd, id: i32, _: u32) {
        if id == IDOK {
            let n = (11..14).position(|i| w.checked(i)).unwrap_or(0);
            // Bit 4 carries the "every time" box.
            self.out.replace(Some(n | (w.checked(14) as usize) << 4));
            dialog::end(w, 1);
        }
    }
}
fn choose(owner: Wnd, make: fn() -> Template, text: String, how: Show) -> Option<usize> {
    let d = Rc::new(Choice {
        make,
        text,
        out: Out::default(),
        icon: RefCell::new(None),
    });
    dialog::run_as(d.clone(), owner, how);
    d.out.take()
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Existing {
    Number,
    Replace,
    Rename,
}
pub fn exists(owner: Wnd, path: &std::path::Path) -> Option<Existing> {
    let t = format!(
        "This file already exists:\n{}\nWhat should happen to the new download?",
        path.display()
    );
    choose(owner, exists_template, t, Show::Front)
        .map(|n| [Existing::Number, Existing::Replace, Existing::Rename][n.min(2)])
}
/// Returns (show the existing one, remember).
pub fn duplicate(owner: Wnd, i: &DownloadInfo, how: Show) -> Option<(bool, bool)> {
    let t = format!("This address is already in the list as\n{}", i.file_name);
    choose(owner, duplicate_template, t, how).map(|n| (n & 1 == 0, n & 16 != 0))
}

// ---- Choose a queue for "Download Later" ----

struct QueueDlg {
    queues: Vec<QueueInfo>,
    out: Out<(Option<QueueId>, bool)>,
}
fn queue_template() -> Template {
    Template::new("Download later", 220, 122)
        .label(-1, "&Add the download to", (7, 8, 200, 9))
        .combo(10, (7, 19, 206, 14))
        .check(11, "&Start this queue now", (7, 42, 206, 10))
        .check(12, "&Don't ask again, use the main queue", (7, 56, 206, 10))
        .para(13, (7, 74, 206, 18))
        .default(IDOK, "OK", (107, 101, 50, 14))
        .button(IDCANCEL, "Cancel", (163, 101, 50, 14))
}
impl Dialog for QueueDlg {
    fn template(&self) -> Template {
        queue_template()
    }
    fn init(&self, w: Wnd) {
        let mut v: Vec<&str> = self.queues.iter().map(|q| q.name.as_str()).collect();
        v.push("No queue, just the list");
        w.combo_fill(10, &v, 0);
        w.set(13, "Set when each queue runs in the Scheduler.");
    }
    fn command(&self, w: Wnd, id: i32, code: u32) {
        let q = w
            .combo_sel(10)
            .and_then(|n| self.queues.get(n))
            .map(|q| q.id);
        match id {
            10 if code == CBN_SELCHANGE => {
                w.item(11).enable(q.is_some());
                if q.is_none() {
                    w.check(11, false);
                }
            }
            IDOK => {
                if w.checked(12) {
                    app().update_ui(|u| u.ask_queue = false);
                }
                self.out.replace(Some((q, w.checked(11))));
                dialog::end(w, 1);
            }
            _ => {}
        }
    }
}
/// Returns how to add the item and a queue to start afterwards.
pub fn later(owner: Wnd) -> Option<(StartMode, Option<QueueId>)> {
    if !app().ui().ask_queue {
        return Some((StartMode::Queue(QueueId(0)), None));
    }
    let d = Rc::new(QueueDlg {
        queues: app().queues(),
        out: Out::default(),
    });
    dialog::run(d.clone(), owner);
    let (q, start) = d.out.take()?;
    Some(match q {
        Some(q) => (StartMode::Queue(q), start.then_some(q)),
        None => (StartMode::Later, None),
    })
}

// ---- One line of text ----

struct Ask {
    title: String,
    label: String,
    old: String,
    out: Out<String>,
}
fn text_template(title: &str, label: &str) -> Template {
    Template::new(title, 220, 66)
        .label(-1, label, (7, 8, 206, 9))
        .edit(10, 0, (7, 19, 206, 14))
        .default(IDOK, "OK", (107, 45, 50, 14))
        .button(IDCANCEL, "Cancel", (163, 45, 50, 14))
}
impl Dialog for Ask {
    fn template(&self) -> Template {
        text_template(&self.title, &self.label)
    }
    fn init(&self, w: Wnd) {
        w.set(10, &self.old);
        w.select_all(10);
        w.item(IDOK).enable(!self.old.trim().is_empty());
    }
    fn command(&self, w: Wnd, id: i32, code: u32) {
        let t = || w.get(10).trim().to_owned();
        match id {
            10 if code == EN_CHANGE => w.item(IDOK).enable(!t().is_empty()),
            IDOK if !t().is_empty() => {
                self.out.replace(Some(t()));
                dialog::end(w, 1);
            }
            _ => {}
        }
    }
}
pub fn ask(owner: Wnd, title: &str, label: &str, old: &str) -> Option<String> {
    let d = Rc::new(Ask {
        title: title.into(),
        label: label.into(),
        old: old.into(),
        out: Out::default(),
    });
    dialog::run(d.clone(), owner);
    d.out.take()
}
