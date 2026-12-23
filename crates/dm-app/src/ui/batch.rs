//! Adds many addresses at once.
use super::{browser::Token, file_info::dir_for, handed::Handed, IDCANCEL, IDOK};
use crate::app::{app, Reply};
use crate::win32::dialog::{self, Dialog, Show};
use crate::win32::template::Template;
use crate::win32::{listview as lv, *};
use crate::{format, urls};
use dm_api::*;
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use windows_sys::Win32::UI::Controls::*;
use windows_sys::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXVSCROLL};

const LIST: i32 = 10;
const BY_TYPE: i32 = 11;
const ONE_CATEGORY: i32 = 12;
const ONE_FOLDER: i32 = 13;
const CATEGORY: i32 = 14;
const FOLDER: i32 = 15;
const BROWSE: i32 = 16;
const ALL: i32 = 17;
const NONE: i32 = 18;
const COUNT: i32 = 19;
const START: i32 = 20;
const LEFT_OUT: i32 = 21;

pub fn template() -> Template {
    Template::new("Add several downloads", 480, 290)
        .label(-1, "Tick the files to &download", (7, 7, 200, 9))
        .list(LIST, LVS_SINGLESEL, (7, 19, 466, 170))
        .group("Save to", (7, 194, 300, 88))
        .radio(
            BY_TYPE,
            "The folder of each file's &category",
            true,
            (14, 206, 285, 10),
        )
        .radio(
            ONE_CATEGORY,
            "The folder of &this category",
            false,
            (14, 221, 120, 10),
        )
        .combo(CATEGORY, (140, 219, 100, 14))
        .radio(ONE_FOLDER, "This &folder", false, (14, 240, 285, 10))
        .edit(FOLDER, 0, (26, 254, 214, 14))
        .button(BROWSE, "&Browse...", (246, 254, 54, 14))
        .button(ALL, "Tick &all", (315, 197, 60, 14))
        .button(NONE, "Tick &none", (381, 197, 60, 14))
        .value(COUNT, (315, 217, 158, 9))
        .para(LEFT_OUT, (315, 250, 158, 17))
        .label(-1, "&When", (315, 236, 24, 9))
        .combo(START, (342, 234, 131, 14))
        .default(IDOK, "OK", (367, 268, 50, 14))
        .button(IDCANCEL, "Cancel", (423, 268, 50, 14))
        .standalone()
}
pub struct File {
    pub request: RequestSpec,
    /// Name to save it under.
    pub name: String,
    pub handed: Option<Handed>,
}
struct Batch {
    files: RefCell<Vec<File>>,
    /// Videos, which need a quality each and so are added by themselves.
    left_out: usize,
    _count: Option<Token>,
    queues: RefCell<Vec<QueueId>>,
    ready: Cell<bool>,
}
impl Batch {
    fn update(&self, w: Wnd) {
        let l = w.item(LIST);
        let n = (0..lv::count(l)).filter(|i| lv::is_checked(l, *i)).count();
        w.set(
            COUNT,
            &format!("{n} of {} ticked", self.files.borrow().len()),
        );
        w.item(IDOK).enable(n > 0);
        w.item(CATEGORY).enable(w.checked(ONE_CATEGORY));
        w.item(FOLDER).enable(w.checked(ONE_FOLDER));
        w.item(BROWSE).enable(w.checked(ONE_FOLDER));
    }
    fn tick(&self, w: Wnd, on: bool) {
        self.ready.set(false);
        for i in 0..self.files.borrow().len() as i32 {
            lv::set_checked(w.item(LIST), i, on);
        }
        self.ready.set(true);
        self.update(w);
    }
}
impl Dialog for Batch {
    fn template(&self) -> Template {
        template()
    }
    fn init(&self, w: Wnd) {
        let a = app();
        let s = a.settings();
        let l = w.item(LIST);
        lv::style(
            l,
            LVS_EX_CHECKBOXES | LVS_EX_FULLROWSELECT | LVS_EX_DOUBLEBUFFER,
        );
        let d = w.dpi();
        lv::column(l, 0, "File name", scale(230, d), false);
        lv::column(l, 1, "Category", scale(90, d), false);
        let rest = l.client().right - scale(320, d) - unsafe { GetSystemMetrics(SM_CXVSCROLL) };
        lv::column(l, 2, "Address", rest, false);
        set_redraw(l, false);
        for (n, f) in self.files.borrow().iter().enumerate() {
            let c = format::category(urls::category_of(&f.name, &s.categories));
            for (k, t) in [&f.name, c, &f.request.url].into_iter().enumerate() {
                lv::set_cell(l, n as i32, k as i32, t);
            }
        }
        set_redraw(l, true);
        w.combo_fill(CATEGORY, &format::CATEGORIES.map(format::category), 0);
        w.set(
            FOLDER,
            &dir_for(&s, Category::General).display().to_string(),
        );
        let q = a.queues();
        let mut v = vec![
            "Add to the list only".to_owned(),
            "Start all now".to_owned(),
        ];
        v.extend(q.iter().map(|q| format!("Add to the queue \"{}\"", q.name)));
        w.combo_fill(START, &v, 2);
        self.queues.replace(q.into_iter().map(|q| q.id).collect());
        if self.left_out > 0 {
            let n = self.left_out;
            let s = if n == 1 { "" } else { "s" };
            w.set(
                LEFT_OUT,
                &format!("{n} YouTube video{s} left out. Add videos one at a time with Add URL."),
            );
        }
        w.check(BY_TYPE, true);
        self.tick(w, true);
    }
    fn notify(&self, w: Wnd, h: &NMHDR, _: isize) -> isize {
        if h.idFrom == LIST as usize && h.code == LVN_ITEMCHANGED && self.ready.get() {
            self.update(w);
        }
        0
    }
    fn command(&self, w: Wnd, id: i32, _: u32) {
        match id {
            ALL => self.tick(w, true),
            NONE => self.tick(w, false),
            BY_TYPE | ONE_CATEGORY | ONE_FOLDER => self.update(w),
            BROWSE => {
                if let Some(p) = shell::pick_folder(w, "Save to", &PathBuf::from(w.get(FOLDER))) {
                    w.set(FOLDER, &p.display().to_string());
                }
            }
            IDOK => {
                let a = app();
                let s = a.settings();
                let folder = PathBuf::from(w.get(FOLDER).trim());
                if w.checked(ONE_FOLDER) && !folder.is_absolute() {
                    let t = "Enter a full folder path, such as C:\\Downloads.";
                    message_box(w, "Add several downloads", t, BoxKind::Error);
                    return w.item(FOLDER).focus();
                }
                let start = match w.combo_sel(START) {
                    Some(1) => StartMode::Now,
                    Some(n @ 2..) => self
                        .queues
                        .borrow()
                        .get(n - 2)
                        .map_or(StartMode::Later, |q| StartMode::Queue(*q)),
                    _ => StartMode::Later,
                };
                let one = w
                    .checked(ONE_CATEGORY)
                    .then(|| format::CATEGORIES[w.combo_sel(CATEGORY).unwrap_or(0).min(5)]);
                let l = w.item(LIST);
                let failed = Rc::new(RefCell::new((0usize, Vec::<String>::new())));
                let picked: Vec<_> = self
                    .files
                    .take()
                    .into_iter()
                    .enumerate()
                    .filter(|(n, _)| lv::is_checked(l, *n as i32))
                    .map(|x| x.1)
                    .collect();
                failed.borrow_mut().0 = picked.len();
                let in_folder = w.checked(ONE_FOLDER);
                for File {
                    request,
                    name: file_name,
                    handed,
                } in picked
                {
                    let handed = handed.map(Rc::new);
                    let sent = handed.clone();
                    let url = request.url.clone();
                    let category =
                        one.unwrap_or_else(|| urls::category_of(&file_name, &s.categories));
                    let item = AddDownload {
                        request,
                        dir: if in_folder {
                            folder.clone()
                        } else {
                            dir_for(&s, category)
                        },
                        file_name,
                        category,
                        description: String::new(),
                        start,
                        on_existing: OnExisting::AutoRename,
                        max_connections: None,
                        speed_limit: None,
                    };
                    let f = failed.clone();
                    let req = a.request(
                        |req| Command::Add { req, item },
                        Box::new(move |r| {
                            drop(handed);
                            let mut f = f.borrow_mut();
                            f.0 -= 1;
                            if let Reply::Add(Err(e)) = r {
                                f.1.push(format!("{url}\n  {}", format::error(&e)));
                            }
                            if f.0 == 0 && !f.1.is_empty() {
                                let n = f.1.len();
                                f.1.truncate(4);
                                let t = format!("{n} not added:\n{}", f.1.join("\n"));
                                super::small::notice("Some downloads were not added", &t);
                            }
                        }),
                    );
                    if let Some(h) = sent {
                        h.sent(Some(req));
                    }
                }
                dialog::end(w, 1);
            }
            _ => {}
        }
    }
}
pub fn open(urls: Vec<String>) {
    const MAX: usize = 5000;
    let file = |u: &String| {
        let (url, credentials) = urls::split_login(u);
        File {
            name: urls::guess_name(&url),
            handed: None,
            request: RequestSpec {
                url,
                credentials,
                ..Default::default()
            },
        }
    };
    open_files(urls.iter().take(MAX).map(file).collect(), Show::Front);
}
pub fn open_files(mut files: Vec<File>, how: Show) {
    let mut videos = std::collections::BTreeSet::new();
    files.retain(|f| match urls::video_page(&f.request.url) {
        Some(v) => {
            videos.insert(v);
            false
        }
        None => true,
    });
    if let (true, Some(v)) = (files.is_empty(), videos.first()) {
        if videos.len() == 1 {
            return super::video::open_url(v, how);
        }
        let t = format!(
            "These {} addresses are YouTube videos, and each needs its own choice of quality. \
             Add them with Add URL, or with the Tidepull button on the video's page.",
            videos.len()
        );
        return super::small::notice_as("Videos are added one at a time", &t, how);
    }
    let d = Batch {
        left_out: videos.len(),
        files: RefCell::new(files),
        _count: (how == Show::Guarded).then(Token::new),
        queues: RefCell::default(),
        ready: Cell::new(false),
    };
    dialog::open(Rc::new(d), app().main.get(), how);
}
