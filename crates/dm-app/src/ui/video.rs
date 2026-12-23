//! "Download a video": which quality of a video from a streaming site, where to save it, and
//! start now or later. See docs/VIDEO.md.
use super::browser::Token;
use super::{file_info, set_icon, small, tool, IDCANCEL, IDOK};
use crate::app::{app, Key, Reply};
use crate::win32::dialog::{self, Dialog, Show};
use crate::win32::gdi::Icon;
use crate::win32::template::Template;
use crate::win32::{listview as lv, *};
use crate::{format, urls};
use dm_api::*;
use std::cell::{Cell, RefCell};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};
use windows_sys::Win32::UI::Controls::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const TITLE: &str = "Download a video";
const URL: i32 = 10;
const NAME: i32 = 11;
const QUALITY: i32 = 12;
const CATEGORY: i32 = 13;
const SAVE_AS: i32 = 14;
const BROWSE: i32 = 15;
const NOTE: i32 = 16;
const ICON: i32 = 17;
const LENGTH: i32 = 18;
const SIZE: i32 = 19;
const STATUS: i32 = 20;
const LATER: i32 = 21;
/// In the place of the list while there is none.
const MESSAGE: i32 = 22;
const UPDATE: i32 = 23;
const RETRY: i32 = 24;
/// Posted to itself: the list has its new size now.
const WM_COLUMNS: u32 = WM_APP + 50;

const LEGAL: i32 = 25;

pub fn template() -> Template {
    Template::new(TITLE, 340, 280)
        .icon(ICON, (14, 11, 32, 30))
        .value(NAME, (54, 13, 272, 11))
        .value(LENGTH, (54, 27, 84, 9))
        .value(SIZE, (142, 27, 184, 9))
        .label(-1, "&Quality", (14, 48, 100, 9))
        .list(QUALITY, LVS_SINGLESEL | LVS_NOSORTHEADER, (14, 58, 312, 66))
        .hidden()
        .para(MESSAGE, (14, 60, 312, 40))
        .button(UPDATE, "Update the &video tool", (14, 104, 92, 14))
        .hidden()
        .button(RETRY, "Tr&y again", (112, 104, 54, 14))
        .hidden()
        .label(-1, "&Save as", (14, 130, 100, 9))
        .edit(SAVE_AS, 0, (14, 140, 252, 14))
        .button(BROWSE, "&Browse...", (272, 140, 54, 14))
        .label(-1, "Ca&tegory", (14, 160, 100, 9))
        .combo(CATEGORY, (14, 170, 102, 14))
        .label(-1, "&Description", (124, 160, 100, 9))
        .edit(NOTE, 0, (124, 170, 202, 14))
        .label(-1, "&Address", (14, 190, 100, 9))
        .edit(URL, ES_READONLY as u32, (14, 200, 312, 14))
        .value(STATUS, (14, 221, 312, 9))
        .label(
            LEGAL,
            "Only download videos that you may save.",
            (14, 234, 312, 9),
        )
        .button(LATER, "Download &later", (14, 254, 78, 16))
        .default(IDOK, "D&ownload now", (190, 254, 78, 16))
        .button(IDCANCEL, "Cancel", (272, 254, 54, 16))
        .standalone()
}
fn dress(w: Wnd) {
    use crate::win32::theme::{tone, Tone};
    tone(w, NAME, Tone::Title);
    for id in [LENGTH, SIZE, LEGAL] {
        tone(w, id, Tone::Muted);
    }
}

fn columns(l: Wnd) {
    let bar = scale(20, l.dpi());
    let r = l.rect();
    let cw = r.right - r.left - bar;
    for (n, part) in [(0, 6), (1, 4)] {
        l.send(LVM_SETCOLUMNWIDTH, n, (cw * part / 10) as isize);
    }
}
fn size_text(c: &VideoChoice) -> String {
    match c.size {
        Some(n) if c.size_is_estimate => format!("about {}", format::size(n)),
        Some(n) => format::size(n),
        None => "Unknown".into(),
    }
}
/// As players show it: 4:05 or 1:02:03.
fn clock(s: u64) -> String {
    let (h, m, sec) = (s / 3600, s / 60 % 60, s % 60);
    if h > 0 {
        format!("{h}:{m:02}:{sec:02}")
    } else {
        format!("{m}:{sec:02}")
    }
}
/// A name the user has typed, for another quality: only an extension that was ours changes.
fn follow(name: &str, old: &str, new: &str) -> String {
    let (old, new) = (urls::extension(old), urls::extension(new));
    match name.rsplit_once('.') {
        Some((stem, _)) if urls::extension(name) == old && !new.is_empty() => {
            format!("{stem}.{new}")
        }
        _ => name.into(),
    }
}

#[derive(Default)]
struct Video {
    page: VideoPage,
    _count: Option<Token>,
    probe: Cell<Option<RequestId>>,
    info: RefCell<Option<VideoInfo>>,
    chosen: Cell<usize>,
    /// Start or Later was pressed: what the user saw then is what gets added.
    adding: Cell<bool>,
    /// The user typed a path or picked a category, which then stay.
    edited: Cell<bool>,
    own_category: Cell<bool>,
    setting: Cell<bool>,
    icon: RefCell<Option<Icon>>,
    me: RefCell<Weak<Video>>,
}
impl Video {
    fn enable(&self, w: Wnd, on: bool) {
        for id in [
            IDOK, LATER, QUALITY, SAVE_AS, BROWSE, CATEGORY, NOTE, UPDATE, RETRY,
        ] {
            w.item(id).enable(on);
        }
    }
    fn focus(&self, w: Wnd, id: i32) {
        w.post(WM_NEXTDLGCTL, w.item(id).0 as usize, 1);
    }
    /// Shows a text in the place of the list. Only Cancel can be used then, and the buttons
    /// below the text if there are any.
    fn say(&self, w: Wnd, text: &str, update: bool, retry: bool) {
        self.enable(w, false);
        w.item(QUALITY).show(false);
        w.item(MESSAGE).show(true);
        w.set(MESSAGE, text);
        for (id, on) in [(UPDATE, update), (RETRY, retry)] {
            w.item(id).show(on);
            w.item(id).enable(on);
        }
        self.focus(w, if retry { RETRY } else { IDCANCEL });
    }
    fn probe(&self, w: Wnd) {
        self.say(w, "Looking for qualities...", false, false);
        let (me, page) = (self.me.borrow().clone(), self.page.clone());
        let id = app().request(
            |req| Command::ProbeVideo { req, page },
            Box::new(move |r| {
                if let (Some(d), Reply::Video(r)) = (me.upgrade(), r) {
                    d.probe.set(None);
                    if w.exists() {
                        d.probed(w, r);
                    }
                }
            }),
        );
        self.probe.set(Some(id));
    }
    fn probed(&self, w: Wnd, r: Result<VideoInfo, EngineError>) {
        let info = match r {
            Ok(i) if !i.choices.is_empty() => i,
            Ok(_) => return self.failed(w, &EngineError::Video(VideoError::Unsupported)),
            Err(e) => return self.failed(w, &e),
        };
        w.set(NAME, &info.title);
        let length = info.duration_secs.map(clock);
        w.set(LENGTH, &length.unwrap_or("Length unknown".into()));
        let rows: Vec<_> = info
            .choices
            .iter()
            .map(|c| vec![c.label.clone(), size_text(c)])
            .collect();
        let n = info.default_choice.min(rows.len() - 1);
        self.info.replace(Some(info));
        self.enable(w, true);
        for id in [MESSAGE, UPDATE, RETRY] {
            w.item(id).show(false);
        }
        let l = w.item(QUALITY);
        lv::sync(l, &rows);
        l.show(true);
        self.chosen.set(n);
        self.choose(w, n);
        lv::select(l, n as i32);
        let twin = app().with_list(|d, _| {
            let same = |i: &&DownloadInfo| i.video.is_some() && i.url == self.page.url;
            d.values().find(same).cloned()
        });
        if let Some(i) = twin {
            let q = i.video.unwrap_or_default();
            w.set(
                STATUS,
                &format!("Already in the list: {} ({q})", i.file_name),
            );
        }
        self.focus(w, QUALITY);
    }
    fn failed(&self, w: Wnd, e: &EngineError) {
        let update = tool::may_help(e);
        let mut t = format::sentence(&format::error(e));
        if update {
            t += "\nThe update is fetched from GitHub.";
        }
        let retry = *e != EngineError::Video(VideoError::Protected);
        self.say(w, &t, update, retry);
        if update {
            self.focus(w, UPDATE);
        }
    }
    fn update_tool(&self, w: Wnd) {
        self.say(
            w,
            "Updating the video tool from GitHub. This can take a minute...",
            false,
            false,
        );
        let me = self.me.borrow().clone();
        tool::update(move |r| {
            let Some(d) = me.upgrade().filter(|_| w.exists()) else {
                return;
            };
            match r {
                Ok(_) => d.probe(w),
                Err(e) => {
                    let e = format::sentence(&format::error(e));
                    let t = format!("The video tool was not updated. {e}");
                    d.say(w, &t, true, true);
                }
            }
        });
    }

    /// Fills in what goes with a quality, but leaves alone what the user has set.
    fn choose(&self, w: Wnd, n: usize) {
        let info = self.info.borrow();
        let Some(info) = info.as_ref() else { return };
        let of = |n: usize| info.choices.get(n);
        let (Some(c), Some(old)) = (of(n), of(self.chosen.replace(n))) else {
            return;
        };
        w.set(SIZE, &size_text(c));
        let s = app().settings();
        let kind = |c: &VideoChoice| urls::category_of(&c.file_name, &s.categories);
        if !self.own_category.get() {
            self.set_category(w, kind(c));
        }
        let at = PathBuf::from(w.get(SAVE_AS));
        if self.edited.get() {
            let name = at.file_name().unwrap_or_default().to_string_lossy();
            let name = follow(&name, &old.file_name, &c.file_name);
            return self.set_path(w, &at.with_file_name(name));
        }
        let usual = of(info.default_choice).map(kind) == Some(self.category(w));
        let dir = if usual && !self.own_category.get() {
            info.suggested_dir.clone()
        } else {
            file_info::dir_for(&s, self.category(w))
        };
        self.set_path(w, &dir.join(&c.file_name));
    }
    fn category(&self, w: Wnd) -> Category {
        w.combo_sel(CATEGORY)
            .and_then(|n| format::CATEGORIES.get(n).copied())
            .unwrap_or(Category::Video)
    }
    fn set_category(&self, w: Wnd, c: Category) {
        let n = format::CATEGORIES.iter().position(|x| *x == c).unwrap_or(0);
        w.item(CATEGORY).send(CB_SETCURSEL, n, 0);
    }
    fn set_path(&self, w: Wnd, p: &Path) {
        self.setting.set(true);
        w.set(SAVE_AS, &p.display().to_string());
        self.setting.set(false);
        self.show_icon(w, &p.to_string_lossy());
    }
    fn show_icon(&self, w: Wnd, name: &str) {
        let i = shell::type_icon(&format!("x.{}", urls::extension(name)), true);
        set_icon(w, ICON, &i);
        self.icon.replace(Some(i));
    }

    /// Everything the user has chosen, or the control to go to and what is wrong there.
    fn order(&self, w: Wnd) -> Result<AddVideo, (i32, &'static str)> {
        let n = lv::selected(w.item(QUALITY));
        let choice = self
            .info
            .borrow()
            .as_ref()
            .zip(n)
            .and_then(|(i, n)| i.choices.get(n as usize).cloned())
            .ok_or((QUALITY, "Choose a quality."))?;
        let (dir, file_name) = file_info::target_of(&w.get(SAVE_AS)).map_err(|t| (SAVE_AS, t))?;
        Ok(AddVideo {
            page: self.page.clone(),
            choice,
            dir,
            file_name,
            category: self.category(w),
            description: w.get(NOTE).trim().into(),
            start: StartMode::Now,
            on_existing: OnExisting::Fail,
        })
    }
    fn release(&self, w: Wnd) {
        if w.exists() {
            self.adding.set(false);
            self.enable(w, true);
            w.set(STATUS, "");
        }
    }
    fn submit(&self, w: Wnd, item: AddVideo, then: Option<QueueId>) {
        w.set(STATUS, "Adding the download...");
        let sent = item.clone();
        let me = self.me.borrow().clone();
        app().request(
            |req| Command::AddVideo { req, item: sent },
            Box::new(move |r| {
                let (Some(d), Reply::Add(r)) = (me.upgrade(), r) else {
                    return;
                };
                match r {
                    Ok(id) => {
                        file_info::added(id, item.start, then);
                        dialog::end(w, 1);
                    }
                    Err(e) => d.refused(w, e, item, then),
                }
            }),
        );
    }
    fn refused(&self, w: Wnd, e: EngineError, item: AddVideo, then: Option<QueueId>) {
        w.set(STATUS, "");
        if e != EngineError::FileExists {
            let e = format::sentence(&format::error(&e));
            let t = format!("The download was not added.\n\n{e}");
            message_box(w, TITLE, &t, BoxKind::Error);
            return self.release(w);
        }
        // The answer holds for this folder and name only.
        let on_existing = match small::exists(w, &item.dir.join(&item.file_name)) {
            Some(small::Existing::Number) => OnExisting::AutoRename,
            Some(small::Existing::Replace) => OnExisting::Overwrite,
            other => {
                self.release(w);
                if other.is_some() && w.exists() {
                    w.item(SAVE_AS).focus();
                    w.select_all(SAVE_AS);
                }
                return;
            }
        };
        self.submit(
            w,
            AddVideo {
                on_existing,
                ..item
            },
            then,
        );
    }
}
impl Dialog for Video {
    fn template(&self) -> Template {
        template()
    }
    fn init(&self, w: Wnd) {
        dress(w);
        w.set(URL, &self.page.url);
        w.set(NAME, self.page.title.as_deref().unwrap_or(""));
        w.combo_fill(CATEGORY, &format::CATEGORIES.map(format::category), 0);
        self.set_category(w, Category::Video);
        self.show_icon(w, "x.mp4");
        let l = w.item(QUALITY);
        lv::style(l, LVS_EX_FULLROWSELECT | LVS_EX_DOUBLEBUFFER);
        lv::column(l, 0, "Quality", 100, false);
        lv::column(l, 1, "Size", 100, true);
        columns(l);
        self.probe(w);
    }
    fn message(&self, w: Wnd, msg: u32, _: usize, _: isize) -> Option<isize> {
        match msg {
            WM_DPICHANGED => w.post(WM_COLUMNS, 0, 0),
            WM_COLUMNS => columns(w.item(QUALITY)),
            _ => {}
        }
        None
    }
    fn notify(&self, w: Wnd, h: &NMHDR, _: isize) -> isize {
        if h.idFrom == QUALITY as usize && h.code == LVN_ITEMCHANGED && !self.adding.get() {
            match lv::selected(w.item(QUALITY)) {
                Some(n) if n as usize != self.chosen.get() => self.choose(w, n as usize),
                _ => {}
            }
        }
        0
    }
    fn command(&self, w: Wnd, id: i32, code: u32) {
        // Enter reaches the default button also while it is disabled.
        if self.adding.get() || !w.item(id).enabled() {
            return;
        }
        match id {
            SAVE_AS if code == EN_CHANGE && !self.setting.get() => self.edited.set(true),
            SAVE_AS if code == EN_KILLFOCUS => self.show_icon(w, &w.get(SAVE_AS)),
            CATEGORY if code == CBN_SELCHANGE => {
                self.own_category.set(true);
                let old = PathBuf::from(w.get(SAVE_AS));
                let dir = file_info::dir_for(&app().settings(), self.category(w));
                self.set_path(w, &dir.join(old.file_name().unwrap_or_default()));
            }
            BROWSE => {
                let p = PathBuf::from(w.get(SAVE_AS));
                if let Some(p) = shell::pick_save(w, "Save as", &p, "All files|*.*|") {
                    self.set_path(w, &p);
                    self.edited.set(true);
                }
            }
            RETRY => self.probe(w),
            UPDATE => self.update_tool(w),
            IDOK | LATER => {
                let mut item = match self.order(w) {
                    Ok(o) => o,
                    Err((at, t)) => {
                        message_box(w, TITLE, t, BoxKind::Error);
                        return w.item(at).focus();
                    }
                };
                self.adding.set(true);
                self.enable(w, false);
                let how = if id == LATER {
                    small::later(w)
                } else {
                    Some((StartMode::Now, None))
                };
                match how {
                    Some((mode, then)) => {
                        item.start = mode;
                        self.submit(w, item, then);
                    }
                    None => self.release(w),
                }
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

/// Which window a page belongs to. Some players change the video without changing the address;
/// then only the playlists tell them apart. They come in no particular order.
fn window_key(page: &VideoPage) -> Key {
    let mut h = DefaultHasher::new();
    page.url.hash(&mut h);
    if urls::video_page(&page.url).is_none() {
        let mut s: Vec<&String> = page.streams.iter().collect();
        s.sort();
        s.dedup();
        s.hash(&mut h);
    }
    Key::Video(h.finish())
}
/// Entry point for every video. There is one window per video.
pub fn open(mut page: VideoPage, how: Show) {
    page.url = urls::video_page(&page.url).unwrap_or_else(|| urls::split_login(&page.url).0);
    let key = window_key(&page);
    let a = app();
    // Copied addresses must not bury the user.
    if how == Show::Quiet && a.window(key).is_none() && !super::browser::room() {
        return;
    }
    a.show_window(key, how, || {
        let d = Rc::new(Video {
            page,
            _count: (how != Show::Front).then(Token::new),
            ..Default::default()
        });
        d.me.replace(Rc::downgrade(&d));
        d
    });
}
pub fn open_url(url: &str, how: Show) {
    let page = VideoPage {
        url: url.into(),
        ..Default::default()
    };
    open(page, how);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn texts() {
        let mut c = VideoChoice {
            key: "k".into(),
            label: "1080p MP4".into(),
            file_name: "a.mp4".into(),
            size: Some(2 << 20),
            size_is_estimate: true,
            sound_only: false,
        };
        assert_eq!(size_text(&c), "about 2.00 MB");
        c.size_is_estimate = false;
        assert_eq!(size_text(&c), "2.00 MB");
        c.size = None;
        assert_eq!(size_text(&c), "Unknown");
        assert_eq!((clock(5), clock(245)), ("0:05".into(), "4:05".into()));
        assert_eq!(clock(3723), "1:02:03");
    }
    #[test]
    fn typed_names_keep_their_stem() {
        assert_eq!(follow("mine.mp4", "a.mp4", "a.m4a"), "mine.m4a");
        assert_eq!(follow("v1.2.MP4", "a.mp4", "a.mkv"), "v1.2.mkv");
        assert_eq!(follow("mine.avi", "a.mp4", "a.mkv"), "mine.avi");
        assert_eq!(follow("mine", "a.mp4", "a.mkv"), "mine");
    }
}
