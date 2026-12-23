//! Queues: their schedules, their files, starting and stopping.
use super::{small, IDCANCEL};
use crate::app::{app, Key};
use crate::format;
use crate::win32::dialog::{self, Dialog, Tabs};
use crate::win32::template::{Template, GROUP, TAB};
use crate::win32::{listview as lv, *};
use dm_api::*;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use windows_sys::Win32::UI::Controls::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const QUEUES: i32 = 10;
const NEW: i32 = 11;
const DELETE: i32 = 12;
const TABS: i32 = 13;
const START: i32 = 14;
const STOP: i32 = 15;
const APPLY: i32 = 16;
const RENAME: i32 = 17;
const DAYS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];

fn template() -> Template {
    Template::new("Scheduler", 440, 246)
        .label(-1, "&Queues", (7, 7, 110, 9))
        .list(
            QUEUES,
            LVS_NOCOLUMNHEADER | LVS_SINGLESEL,
            (7, 18, 112, 156),
        )
        .button(NEW, "&New queue...", (7, 180, 112, 14))
        .button(RENAME, "Rena&me...", (7, 198, 54, 14))
        .button(DELETE, "&Delete", (65, 198, 54, 14))
        .tabs(TABS, (126, 5, 307, 208))
        .button(START, "&Start now", (126, 225, 62, 14))
        .button(STOP, "S&top", (194, 225, 62, 14))
        .button(APPLY, "&Apply", (315, 225, 56, 14))
        .default(IDCANCEL, "Close", (377, 225, 56, 14))
        .standalone()
}
fn time_template() -> Template {
    let mut t = Template::page(299, 188)
        .check(10, "&Run this queue on a schedule", (7, 7, 285, 10))
        .check(11, "Be&gin at", (19, 26, 60, 10))
        .date(12, true, (82, 24, 70, 14))
        .radio(13, "On these da&ys", true, (31, 45, 200, 10));
    for (n, d) in DAYS.iter().enumerate() {
        t = t.add(
            "Button",
            20 + n as i32,
            d,
            BS_AUTOCHECKBOX as u32 | TAB | if n == 0 { GROUP } else { 0 },
            (43 + n as i16 * 35, 59, 34, 10),
        );
    }
    t.radio(14, "Only &once, on", false, (31, 77, 74, 10))
        .date(15, false, (108, 75, 90, 14))
        .check(16, "Sto&p at", (19, 98, 60, 10))
        .date(17, true, (82, 96, 70, 14))
        .line((7, 120, 285, 1))
        .label(-1, "&Files downloaded at the same time", (7, 131, 150, 9))
        .combo(18, (162, 129, 40, 14))
        .para(19, (7, 152, 285, 27))
}
fn files_template() -> Template {
    Template::page(299, 188)
        .list(10, LVS_SINGLESEL | LVS_NOSORTHEADER, (7, 7, 222, 174))
        .button(11, "Move &up", (235, 7, 57, 14))
        .button(12, "Move do&wn", (235, 25, 57, 14))
        .button(13, "&Remove", (235, 49, 57, 14))
}
#[cfg(test)]
pub fn templates() -> Vec<(&'static str, Template)> {
    vec![
        ("scheduler", template()),
        ("scheduler time", time_template()),
        ("scheduler files", files_template()),
    ]
}

fn queue(id: QueueId) -> Option<QueueInfo> {
    app().queues().into_iter().find(|q| q.id == id)
}

struct TimePage {
    ready: Cell<bool>,
    dirty: Cell<bool>,
}
impl TimePage {
    fn load(&self, w: Wnd, q: &QueueInfo) {
        self.ready.set(false);
        let s = &q.schedule;
        let now = now_local();
        let time = |m: Option<u16>, or: u16| {
            let m = m.unwrap_or(or).min(1439);
            LocalTime {
                hour: (m / 60) as u8,
                minute: (m % 60) as u8,
                ..now
            }
        };
        w.check(10, s.enabled);
        w.check(11, s.start_min.is_some());
        dtp_set(w.item(12), time(s.start_min, 23 * 60));
        w.check(13, s.once_date.is_none());
        w.check(14, s.once_date.is_some());
        for n in 0..7 {
            w.check(20 + n, s.days >> n & 1 == 1);
        }
        let d = s.once_date.map_or(now, |d| LocalTime {
            year: d.0,
            month: d.1,
            day: d.2,
            ..now
        });
        dtp_set(w.item(15), d);
        w.check(16, s.stop_min.is_some());
        dtp_set(w.item(17), time(s.stop_min, 7 * 60));
        let n = (q.max_active.clamp(1, 32) - 1) as usize;
        w.combo_fill(
            18,
            &(1..=32).map(|n: u32| n.to_string()).collect::<Vec<_>>(),
            n,
        );
        self.update(w);
        self.dirty.set(false);
        self.ready.set(true);
    }
    fn update(&self, w: Wnd) {
        let on = w.checked(10);
        let start = on && w.checked(11);
        w.item(11).enable(on);
        w.item(16).enable(on);
        w.item(12).enable(start);
        w.item(13).enable(start);
        w.item(14).enable(start);
        for n in 0..7 {
            w.item(20 + n).enable(start && w.checked(13));
        }
        w.item(15).enable(start && w.checked(14));
        w.item(17).enable(on && w.checked(16));
        w.set(19, "Tidepull must be running at that time. It keeps running next to the clock when its window is closed.");
    }
    fn read(&self, w: Wnd, q: QueueInfo) -> Result<QueueInfo, &'static str> {
        let mins = |id| {
            let t = dtp_get(w.item(id));
            t.hour as u16 * 60 + t.minute as u16
        };
        let days = (0..7)
            .filter(|n| w.checked(20 + n))
            .fold(0u8, |d, n| d | 1 << n);
        let enabled = w.checked(10);
        let start_min = w.checked(11).then(|| mins(12));
        let stop_min = w.checked(16).then(|| mins(17));
        let once_date = w.checked(14).then(|| {
            let t = dtp_get(w.item(15));
            (t.year, t.month, t.day)
        });
        if enabled && start_min.is_none() && stop_min.is_none() {
            return Err("Choose a start time, a stop time or both.");
        }
        if enabled && start_min.is_some() && once_date.is_none() && days == 0 {
            return Err("Tick at least one day.");
        }
        if enabled && start_min.is_some() && start_min == stop_min {
            return Err("The start and stop times must differ.");
        }
        Ok(QueueInfo {
            max_active: w.combo_sel(18).unwrap_or(0) as u8 + 1,
            schedule: Schedule {
                enabled,
                start_min,
                stop_min,
                days,
                once_date,
            },
            ..q
        })
    }
    fn touched(&self, w: Wnd) {
        if self.ready.get() {
            self.dirty.set(true);
            // Lights the Apply button of the window that holds the page.
            Wnd(unsafe { GetParent(w.0) }).item(APPLY).enable(true);
        }
    }
}
impl Dialog for TimePage {
    fn template(&self) -> Template {
        time_template()
    }
    fn init(&self, w: Wnd) {
        for id in [12, 17] {
            dtp_format(w.item(id), "HH':'mm");
        }
    }
    fn command(&self, w: Wnd, id: i32, code: u32) {
        if !self.ready.get() || (id == 18 && code != CBN_SELCHANGE) {
            return;
        }
        self.update(w);
        self.touched(w);
    }
    fn notify(&self, w: Wnd, h: &NMHDR, _: isize) -> isize {
        if h.code == DTN_DATETIMECHANGE {
            self.touched(w);
        }
        0
    }
}

struct FilesPage {
    queue: Cell<QueueId>,
    rows: RefCell<Vec<DownloadId>>,
}
impl FilesPage {
    fn fill(&self, w: Wnd) {
        let q = self.queue.get();
        let l = w.item(10);
        let picked = lv::selected(l).and_then(|n| self.rows.borrow().get(n as usize).copied());
        let v = app().with_list(|d, r| {
            let mut v: Vec<_> = d
                .values()
                .filter(|i| i.queue == Some(q) && i.status != Status::Complete)
                .map(|i| {
                    let done = crate::model::downloaded(i, r);
                    let row = vec![
                        i.file_name.clone(),
                        format::size_opt(i.size),
                        format::status(i, done),
                    ];
                    (i.queue_pos, i.id, row)
                })
                .collect();
            v.sort();
            v
        });
        let ids: Vec<_> = v.iter().map(|x| x.1).collect();
        let rows: Vec<_> = v.into_iter().map(|x| x.2).collect();
        lv::sync(l, &rows);
        let at = picked.and_then(|p| ids.iter().position(|i| *i == p));
        self.rows.replace(ids);
        if let Some(n) = at.filter(|n| lv::selected(l) != Some(*n as i32)) {
            lv::select(l, n as i32);
        }
        self.buttons(w);
    }
    fn buttons(&self, w: Wnd) {
        let n = lv::selected(w.item(10));
        let count = self.rows.borrow().len() as i32;
        w.item(11).enable(n.is_some_and(|n| n > 0));
        w.item(12).enable(n.is_some_and(|n| n + 1 < count));
        w.item(13).enable(n.is_some());
    }
}
impl Dialog for FilesPage {
    fn template(&self) -> Template {
        files_template()
    }
    fn init(&self, w: Wnd) {
        let l = w.item(10);
        lv::style(l, LVS_EX_FULLROWSELECT | LVS_EX_DOUBLEBUFFER);
        let cw = l.client().right - unsafe { GetSystemMetrics(SM_CXVSCROLL) };
        for (n, (t, p)) in [("File name", 50), ("Size", 24), ("Status", 26)]
            .iter()
            .enumerate()
        {
            lv::column(l, n, t, cw * p / 100, false);
        }
    }
    fn notify(&self, w: Wnd, h: &NMHDR, _: isize) -> isize {
        if h.idFrom == 10 && h.code == LVN_ITEMCHANGED {
            self.buttons(w);
        }
        0
    }
    fn command(&self, w: Wnd, id: i32, _: u32) {
        let Some(n) = lv::selected(w.item(10)) else {
            return;
        };
        let Some(d) = self.rows.borrow().get(n as usize).copied() else {
            return;
        };
        let to = match id {
            11 if n > 0 => n - 1,
            12 => n + 1,
            13 => {
                return app().send(Command::SetQueue {
                    ids: vec![d],
                    queue: None,
                })
            }
            _ => return,
        };
        app().send(Command::MoveInQueue {
            id: d,
            new_pos: to as u32,
        });
    }
}

struct Scheduler {
    cur: Cell<QueueId>,
    ids: RefCell<Vec<QueueId>>,
    /// Queue just created; selected once the engine reports it.
    wanted: Cell<Option<QueueId>>,
    tabs: Tabs,
    time: Rc<TimePage>,
    files: Rc<FilesPage>,
    filling: Cell<bool>,
}
impl Scheduler {
    fn fill(&self, w: Wnd) {
        let q = app().queues();
        self.filling.set(true);
        let rows: Vec<_> = q
            .iter()
            .map(|q| {
                vec![if q.running {
                    format!("{} (running)", q.name)
                } else {
                    q.name.clone()
                }]
            })
            .collect();
        lv::sync(w.item(QUEUES), &rows);
        self.ids.replace(q.iter().map(|q| q.id).collect());
        let mut load = false;
        if let Some(n) = self.wanted.get().filter(|n| q.iter().any(|q| q.id == *n)) {
            self.wanted.set(None);
            self.cur.set(n);
            load = true;
        }
        if !q.iter().any(|q| q.id == self.cur.get()) {
            self.cur.set(QueueId(0));
            load = true;
        }
        let at = q.iter().position(|q| q.id == self.cur.get()).unwrap_or(0);
        if lv::selected(w.item(QUEUES)) != Some(at as i32) {
            lv::select(w.item(QUEUES), at as i32);
        }
        self.filling.set(false);
        if load {
            self.load(w);
        }
        let x = q.get(at);
        w.item(START).enable(x.is_some_and(|q| !q.running));
        w.item(STOP).enable(x.is_some_and(|q| q.running));
        w.item(DELETE).enable(self.cur.get() != QueueId(0));
        self.files.queue.set(self.cur.get());
        self.files.fill(self.tabs.page(1));
    }
    fn load(&self, w: Wnd) {
        if let Some(q) = queue(self.cur.get()) {
            self.time.load(self.tabs.page(0), &q);
        }
        w.item(APPLY).enable(false);
    }
    /// Saves the schedule page. False if it has a mistake.
    fn apply(&self, w: Wnd) -> bool {
        let Some(q) = queue(self.cur.get()) else {
            return true;
        };
        match self.time.read(self.tabs.page(0), q) {
            Ok(q) => {
                app().send(Command::PutQueue(q));
                self.time.dirty.set(false);
                w.item(APPLY).enable(false);
                true
            }
            Err(t) => {
                self.tabs.select(0);
                message_box(w, "Scheduler", t, BoxKind::Error);
                false
            }
        }
    }
    /// Offers to save changes before leaving a queue. False means stay.
    fn leave(&self, w: Wnd) -> bool {
        if !self.time.dirty.get() {
            return true;
        }
        let name = queue(self.cur.get()).map(|q| q.name).unwrap_or_default();
        let q = format!("Save the changes to the queue \"{name}\"?");
        if message_box(w, "Scheduler", &q, BoxKind::YesNoWarn) {
            return self.apply(w);
        }
        self.time.dirty.set(false);
        true
    }
    fn switch(&self, w: Wnd, to: QueueId) {
        if to == self.cur.get() {
            return;
        }
        if self.leave(w) {
            self.cur.set(to);
            self.load(w);
        }
        self.fill(w);
    }
}
impl Dialog for Scheduler {
    fn template(&self) -> Template {
        template()
    }
    fn init(&self, w: Wnd) {
        self.tabs.init(
            w,
            TABS,
            vec![
                ("Schedule", self.time.clone()),
                ("Files in the queue", self.files.clone()),
            ],
        );
        let l = w.item(QUEUES);
        lv::style(l, LVS_EX_FULLROWSELECT | LVS_EX_DOUBLEBUFFER);
        lv::column(l, 0, "", l.client().right, false);
        self.load(w);
        self.fill(w);
    }
    fn refresh(&self, w: Wnd) {
        self.fill(w);
    }
    fn message(&self, w: Wnd, msg: u32, _: usize, _: isize) -> Option<isize> {
        match msg {
            WM_SIZE => {
                self.tabs.layout(w);
                None
            }
            WM_SWITCH => {
                let n = lv::selected(w.item(QUEUES));
                let to = n.and_then(|n| self.ids.borrow().get(n as usize).copied());
                match to {
                    Some(q) => self.switch(w, q),
                    // A click on empty space clears the selection; put it back.
                    None => self.fill(w),
                }
                Some(1)
            }
            _ => None,
        }
    }
    fn notify(&self, w: Wnd, h: &NMHDR, lp: isize) -> isize {
        self.tabs.notify(h);
        if h.idFrom == QUEUES as usize && h.code == LVN_ITEMCHANGED && !self.filling.get() {
            let c = unsafe { &*(lp as *const NMLISTVIEW) };
            if (c.uNewState ^ c.uOldState) & LVIS_SELECTED != 0 {
                // Handled after the list has finished changing.
                w.post(WM_SWITCH, 0, 0);
            }
        }
        0
    }
    fn command(&self, w: Wnd, id: i32, _: u32) {
        let a = app();
        let cur = self.cur.get();
        match id {
            NEW => {
                if !self.leave(w) {
                    return;
                }
                let Some(name) = small::ask(w, "New queue", "&Name of the queue", "") else {
                    return;
                };
                let id = QueueId(a.queues().iter().map(|q| q.id.0 + 1).max().unwrap_or(1));
                let schedule = Schedule {
                    enabled: false,
                    start_min: Some(23 * 60),
                    stop_min: None,
                    days: 0x7f,
                    once_date: None,
                };
                self.wanted.set(Some(id));
                a.send(Command::PutQueue(QueueInfo {
                    id,
                    name,
                    max_active: 1,
                    running: false,
                    schedule,
                }));
            }
            RENAME => {
                let Some(q) = queue(cur) else { return };
                if let Some(name) = small::ask(w, "Rename queue", "&Name of the queue", &q.name) {
                    a.send(Command::PutQueue(QueueInfo { name, ..q }));
                }
            }
            DELETE if cur != QueueId(0) => {
                let Some(q) = queue(cur) else { return };
                let t = format!(
                    "Delete the queue \"{}\"?\n\nIts downloads stay in the list without a queue.",
                    q.name
                );
                if message_box(w, "Scheduler", &t, BoxKind::YesNoWarn) {
                    self.time.dirty.set(false);
                    a.send(Command::DeleteQueue(cur));
                }
            }
            START => {
                if self.leave(w) {
                    a.send(Command::StartQueue(cur));
                }
            }
            STOP => super::small::stop_queue(w, cur),
            APPLY => {
                self.apply(w);
            }
            _ => {}
        }
    }
    fn cancel(&self, w: Wnd) {
        if self.leave(w) {
            dialog::end(w, 0);
        }
    }
}
const WM_SWITCH: u32 = WM_APP + 60;

pub fn open(q: QueueId) {
    let make = || {
        Rc::new(Scheduler {
            cur: Cell::new(q),
            ids: RefCell::default(),
            wanted: Cell::new(None),
            tabs: Tabs::default(),
            time: Rc::new(TimePage {
                ready: Cell::new(false),
                dirty: Cell::new(false),
            }),
            files: Rc::new(FilesPage {
                queue: Cell::new(q),
                rows: RefCell::default(),
            }),
            filling: Cell::new(false),
        }) as Rc<dyn Dialog>
    };
    app().show_window(Key::Scheduler, dialog::Show::Front, make);
}
