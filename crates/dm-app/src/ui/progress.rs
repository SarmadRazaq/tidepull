//! Progress window of one download.
use super::{segment_bar, small, tool, IDCANCEL};
use crate::app::{app, Key};
use crate::win32::dialog::{self, Dialog, Show, Tabs};
use crate::win32::template::Template;
use crate::win32::theme::{self, Tone};
use crate::win32::{listview as lv, *};
use crate::{format, model};
use dm_api::*;
use std::cell::RefCell;
use std::rc::Rc;
use windows_sys::Win32::UI::Controls::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const TABS: i32 = 10;
const DETAILS: i32 = 12;
const PAUSE: i32 = 13;
const SEGS: i32 = 14;
/// Only when a newer video tool or, for other downloads, a new link may help.
const UPDATE: i32 = 17;
const NAME: i32 = 18;
const ADDRESS: i32 = 19;
const PERCENT: i32 = 20;
const STATE: i32 = 21;
const SPEED: i32 = 22;
const AMOUNT: i32 = 23;
const TICK: usize = 1;
/// Height of the window in dialog units without the details.
const SHORT: i32 = 124;
const FULL: i32 = 268;
const WIDTH: i32 = 340;

fn template(title: &str) -> Template {
    Template::new(title, WIDTH as i16, FULL as i16)
        .value(NAME, (14, 11, 312, 11))
        .value(ADDRESS, (14, 24, 312, 9))
        .value(PERCENT, (14, 40, 82, 22))
        .value(STATE, (100, 42, 226, 9))
        .value(SPEED, (100, 53, 226, 9))
        .add(segment_bar::CLASS, SEGS, "", 0, (14, 68, 312, 9))
        .value(AMOUNT, (14, 82, 312, 9))
        .button(DETAILS, "Show &more", (14, 98, 62, 16))
        .button(UPDATE, "Update the &video tool", (82, 98, 96, 16))
        .hidden()
        .default(PAUSE, "&Pause", (206, 98, 62, 16))
        .button(IDCANCEL, "Cancel", (272, 98, 54, 16))
        .tabs(TABS, (14, 124, 312, 136))
        .standalone()
}
const LIST: i32 = 15;
fn parts_template() -> Template {
    let mut t = Template::page(306, 119);
    for (n, s) in ["File size", "Can be continued"].iter().enumerate() {
        let y = 7 + n as i16 * 12;
        t = t
            .label(30 + n as i32, s, (0, y, 72, 9))
            .value(11 + n as i32, (76, y, 226, 9));
    }
    t.list(LIST, LVS_NOSORTHEADER | LVS_SINGLESEL, (0, 34, 302, 82))
}
fn limit_template() -> Template {
    Template::page(306, 119)
        .check(11, "&Limit the speed of this download", (0, 9, 200, 10))
        .label(-1, "Ma&ximum", (12, 28, 42, 9))
        .edit(12, ES_NUMBER as u32, (56, 26, 50, 14))
        .label(-1, "KB/sec", (111, 28, 40, 9))
        .button(13, "&Apply", (156, 26, 50, 14))
        .para(14, (0, 48, 302, 18))
}
fn done_template() -> Template {
    Template::page(306, 119)
        .label(-1, "Saved as", (0, 9, 60, 9))
        .path(10, (0, 20, 302, 9))
        .check(
            11,
            "Show a &window when a download is complete",
            (0, 38, 302, 10),
        )
        .check(
            12,
            "S&how this window when a download starts",
            (0, 52, 302, 10),
        )
}
#[cfg(test)]
pub fn templates() -> Vec<(&'static str, Template)> {
    vec![
        ("progress", template("x")),
        ("progress parts", parts_template()),
        ("progress limit", limit_template()),
        ("progress done", done_template()),
    ]
}

/// Row "Can be continued", or for a video its quality.
const LAST_ROW: i32 = 31;
struct PartsPage {
    video: bool,
}
impl Dialog for PartsPage {
    fn template(&self) -> Template {
        parts_template()
    }
    fn init(&self, w: Wnd) {
        let l = w.item(LIST);
        lv::style(l, LVS_EX_FULLROWSELECT | LVS_EX_DOUBLEBUFFER);
        let cw = l.client().right - unsafe { GetSystemMetrics(SM_CXVSCROLL) };
        lv::column(l, 0, "Part", cw / 8, false);
        lv::column(l, 1, "Received", cw / 4, false);
        lv::column(l, 2, "What it does now", cw - cw / 8 - cw / 4, false);
        if self.video {
            // The video tool does not tell about its connections.
            l.show(false);
            w.set(LAST_ROW, "Quality");
        }
    }
}
struct LimitPage(DownloadId);
impl Dialog for LimitPage {
    fn template(&self) -> Template {
        limit_template()
    }
    fn init(&self, w: Wnd) {
        let a = app();
        let l = a.download(self.0).and_then(|i| i.speed_limit);
        w.check(11, l.is_some());
        w.set(
            12,
            &l.map_or(a.ui().limit_kb, |l| (l / 1024).max(1)).to_string(),
        );
        w.set(
            14,
            "The limit is kept for this download when you stop and continue it.",
        );
        w.item(12).enable(l.is_some());
        w.item(13).enable(false);
    }
    fn command(&self, w: Wnd, id: i32, code: u32) {
        match id {
            11 => {
                w.item(12).enable(w.checked(11));
                w.item(13).enable(true);
            }
            12 if code == EN_CHANGE => w.item(13).enable(true),
            13 => {
                let on = w.checked(11);
                let kb = w.get_num(12).filter(|k| (1..=1_000_000_000).contains(k));
                if on && kb.is_none() {
                    let t = "Enter a speed of 1 KB/sec or more.";
                    message_box(w, "Speed limiter", t, BoxKind::Error);
                    return;
                }
                let limit = kb.filter(|_| on).map(|k| k * 1024);
                app().send(Command::SetSpeedLimit { id: self.0, limit });
                w.item(12).focus();
                w.item(13).enable(false);
            }
            _ => {}
        }
    }
}
struct DonePage(DownloadId);
impl Dialog for DonePage {
    fn template(&self) -> Template {
        done_template()
    }
    fn init(&self, w: Wnd) {
        let a = app();
        if let Some(i) = a.download(self.0) {
            w.set(10, &i.dir.join(i.file_name).display().to_string());
        }
        w.check(11, a.ui().show_complete);
        w.check(12, a.ui().show_progress);
    }
    fn command(&self, w: Wnd, id: i32, _: u32) {
        if matches!(id, 11 | 12) {
            app().update_ui(|u| {
                u.show_complete = w.checked(11);
                u.show_progress = w.checked(12);
            });
        }
    }
}

struct Progress {
    id: DownloadId,
    video: bool,
    tabs: Tabs,
    title: RefCell<String>,
}
impl Progress {
    fn show_details(&self, w: Wnd, on: bool) {
        w.item(TABS).show(on);
        if on {
            let n = w.item(TABS).send(TCM_GETCURSEL, 0, 0);
            self.tabs.select(n.max(0) as usize);
        } else {
            (0..3).for_each(|n| self.tabs.page(n).show(false));
        }
        w.set(DETAILS, if on { "Show &less" } else { "Show &more" });
        dialog::fit(w, (WIDTH, if on { FULL } else { SHORT }));
    }
    fn update(&self, w: Wnd) {
        let a = app();
        let Some(i) = a.download(self.id) else { return };
        let d = a.engine.details(self.id);
        let p = d.as_ref().map(|d| d.progress).unwrap_or(dm_api::Progress {
            downloaded: i.downloaded,
            size: i.size,
            ..Default::default()
        });
        let size = p.size.or(i.size);
        let active = model::is_active(&i.status);
        let pct = format::percent(p.downloaded, size);

        let mut t = pct.as_deref().map_or(String::new(), |p| {
            format!("{}% ", p.split('.').next().unwrap_or("0"))
        });
        t += &i.file_name;
        if *self.title.borrow() != t {
            w.set_text(&t);
            self.title.replace(t);
        }
        w.set(NAME, &i.file_name);
        w.set(ADDRESS, &i.url);
        w.set(
            PERCENT,
            &pct.as_deref().map_or(String::new(), |p| {
                format!("{}%", p.split('.').next().unwrap_or("0"))
            }),
        );
        w.set(STATE, &format::status_long(&i, now_ms()));
        let left = match p.eta_secs {
            Some(e) if active => format!("{} left", format::duration(e)),
            _ => String::new(),
        };
        let rate = active.then(|| format::rate(p.rate));
        let line: Vec<String> = [rate, Some(left)]
            .into_iter()
            .flatten()
            .filter(|s| !s.is_empty())
            .collect();
        w.set(SPEED, &line.join("  \u{00b7}  "));
        w.set(
            AMOUNT,
            &match size {
                Some(n) => format!("{} of {}", format::size(p.downloaded), format::size(n)),
                None => format!("{} received, size unknown", format::size(p.downloaded)),
            },
        );
        let s = self.tabs.page(0);
        s.set(
            11,
            &size.map_or("Unknown".into(), |n| {
                format!("{}  ({})", format::size(n), format::exact(n))
            }),
        );
        s.set(
            12,
            &match (&i.video, i.resumable) {
                (Some(q), Some(false)) => format!("{q} (stopping loses the received data)"),
                (Some(q), _) => q.clone(),
                (None, Some(true)) => "Yes".into(),
                (None, Some(false)) => "No, stopping loses the received data".into(),
                (None, None) => "Unknown".into(),
            },
        );
        let help = matches!(&i.status, Status::Failed(e)
            if tool::may_help(e) || !self.video && model::expired(e));
        let b = w.item(UPDATE);
        if b.visible() != help {
            b.show(help);
        }
        let go = model::can_resume(&i.status);
        w.set(
            PAUSE,
            match i.status {
                Status::WaitingUser => "&Answer...",
                _ if go => "&Start",
                _ => "&Pause",
            },
        );
        w.item(PAUSE).enable(go || model::can_stop(&i.status));

        let (mut segs, conns) = d.map_or((vec![], vec![]), |d| (d.segments, d.connections));
        if segs.is_empty() {
            // Nothing is known about the parts, only how much there is.
            segs.push(SegmentView {
                start: 0,
                end: size,
                done: p.downloaded,
                active: false,
            });
        }
        segment_bar::set(w.item(SEGS), size, segs);
        let rows: Vec<Vec<String>> = conns
            .iter()
            .map(|c| {
                vec![
                    c.number.to_string(),
                    format::size(c.downloaded),
                    format::connection(c.state).into(),
                ]
            })
            .collect();
        lv::sync(s.item(LIST), &rows);
    }
}
pub fn now_ms() -> UnixMs {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}
impl Dialog for Progress {
    fn template(&self) -> Template {
        template("Download")
    }
    fn size(&self, w: Wnd) -> (i32, i32) {
        let on = w.item(TABS).visible();
        (WIDTH, if on { FULL } else { SHORT })
    }
    fn init(&self, w: Wnd) {
        for (id, t) in [
            (NAME, Tone::Title),
            (ADDRESS, Tone::Muted),
            (PERCENT, Tone::Big),
            (STATE, Tone::Value),
            (SPEED, Tone::Muted),
            (AMOUNT, Tone::Muted),
        ] {
            theme::tone(w, id, t);
        }
        self.tabs.init(
            w,
            TABS,
            vec![
                ("Details", Rc::new(PartsPage { video: self.video })),
                ("Speed limit", Rc::new(LimitPage(self.id))),
                ("When finished", Rc::new(DonePage(self.id))),
            ],
        );
        self.show_details(w, app().ui().progress_details);
        if !self.video {
            w.set(UPDATE, "Get a &new link...");
        }
        self.update(w);
        w.set_timer(TICK, 250);
        // Not on Pause: a key meant for another window would stop the download.
        w.post(WM_NEXTDLGCTL, w.item(DETAILS).0 as usize, 1);
    }
    fn notify(&self, _: Wnd, h: &NMHDR, _: isize) -> isize {
        self.tabs.notify(h);
        0
    }
    fn timer(&self, w: Wnd, _: usize) {
        if unsafe { IsIconic(w.0) } == 0 {
            self.update(w);
        } else if let Some(p) = app().progress(self.id) {
            // Minimised: only the task bar title is visible.
            if let (Some(i), Some(x)) = (
                app().download(self.id),
                format::percent(p.downloaded, p.size),
            ) {
                w.set_text(&format!(
                    "{}% {}",
                    x.split('.').next().unwrap_or("0"),
                    i.file_name
                ));
                self.title.take();
            }
        }
    }
    fn refresh(&self, w: Wnd) {
        self.update(w);
    }
    fn command(&self, w: Wnd, id: i32, _: u32) {
        match id {
            DETAILS => {
                let on = !w.item(TABS).visible();
                app().update_ui(|u| u.progress_details = on);
                self.show_details(w, on);
            }
            UPDATE if !self.video => super::refresh::open(self.id),
            UPDATE => {
                let b = w.item(UPDATE);
                w.item(PAUSE).focus();
                b.enable(false);
                b.set_text("Updating...");
                let id = self.id;
                tool::update(move |r| {
                    if b.exists() {
                        b.set_text("Update the &video tool");
                        b.enable(true);
                    }
                    match r {
                        Ok(_) => app().send(Command::Resume(vec![id])),
                        Err(e) => small::news(
                            "The video tool was not updated",
                            &format::sentence(&format::error(e)),
                        ),
                    }
                });
            }
            PAUSE => {
                let Some(i) = app().download(self.id) else {
                    return;
                };
                if i.status == Status::WaitingUser && super::prompts::show_for(self.id) {
                    // Answering is the way on.
                } else if model::can_resume(&i.status) {
                    app().send(Command::Resume(vec![self.id]));
                } else if model::can_stop(&i.status) {
                    small::stop(w, vec![self.id]);
                }
            }
            _ => {}
        }
    }
    /// Cancel and Escape stop the download; the title-bar cross only closes the window.
    fn cancel(&self, w: Wnd) {
        if let Some(i) = app().download(self.id) {
            if model::can_stop(&i.status) && !small::stop(w, vec![self.id]) {
                return;
            }
        }
        dialog::end(w, 0);
    }
    fn message(&self, w: Wnd, msg: u32, _: usize, _: isize) -> Option<isize> {
        match msg {
            WM_CLOSE => {
                dialog::end(w, 0);
                Some(1)
            }
            // Pages follow the tab control, also after a scale change.
            WM_SIZE => {
                self.tabs.layout(w);
                None
            }
            _ => None,
        }
    }
}
pub fn open(id: DownloadId) {
    open_as(id, Show::Front);
}
pub fn open_as(id: DownloadId, how: Show) {
    let make = || {
        Rc::new(Progress {
            id,
            video: app().download(id).is_some_and(|i| i.video.is_some()),
            tabs: Tabs::default(),
            title: RefCell::default(),
        }) as Rc<dyn Dialog>
    };
    app().show_window(Key::Progress(id), how, make);
}
