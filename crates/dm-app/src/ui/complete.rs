//! Shown when a download has finished. There is only ever one such window: when more downloads
//! finish while it is open, it turns into a list of them.
use super::{set_icon, IDCANCEL, IDOK};
use crate::app::{app, Key};
use crate::icons::{icon, Art};
use crate::win32::dialog::{self, Dialog, Show};
use crate::win32::gdi::Icon;
use crate::win32::template::Template;
use crate::win32::{listview as lv, *};
use crate::{format, urls};
use dm_api::{DownloadId, DownloadInfo};
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use windows_sys::Win32::UI::Controls::{
    LVN_ITEMCHANGED, LVS_EX_DOUBLEBUFFER, LVS_EX_FULLROWSELECT, LVS_SHOWSELALWAYS, LVS_SINGLESEL,
    NMHDR,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetSystemMetrics, ES_READONLY, SM_CXVSCROLL, WM_NEXTDLGCTL,
};

const WITH: i32 = 15;
const FOLDER: i32 = 16;
const HIDE: i32 = 17;
const LIST: i32 = 18;

pub fn template() -> Template {
    let ro = ES_READONLY as u32;
    Template::new("Download complete", 340, 154)
        .icon(10, (14, 11, 32, 30))
        .value(11, (54, 13, 272, 11))
        .value(12, (54, 27, 272, 9))
        .label(-1, "&Saved as", (14, 48, 100, 9))
        .edit(14, ro, (14, 58, 312, 14))
        .label(-1, "&Address", (14, 78, 100, 9))
        .edit(13, ro, (14, 88, 312, 14))
        .check(HIDE, "&Don't show this window again", (14, 108, 312, 10))
        .button(FOLDER, "Open &folder", (14, 128, 62, 16))
        .button(WITH, "Open &with...", (80, 128, 62, 16))
        .default(IDOK, "&Open", (206, 128, 62, 16))
        .button(IDCANCEL, "&Close", (272, 128, 54, 16))
        .standalone()
}
pub fn list_template() -> Template {
    Template::new("Downloads complete", 340, 190)
        .icon(10, (14, 11, 21, 20))
        .value(11, (42, 16, 284, 11))
        .list(LIST, LVS_SINGLESEL | LVS_SHOWSELALWAYS, (14, 38, 312, 100))
        .check(HIDE, "&Don't show this window again", (14, 145, 312, 10))
        .button(FOLDER, "Open &folder", (14, 164, 62, 16))
        .button(WITH, "Open &with...", (80, 164, 62, 16))
        .default(IDOK, "&Open", (206, 164, 62, 16))
        .button(IDCANCEL, "&Close", (272, 164, 54, 16))
        .standalone()
}

thread_local! {
    /// What the open window is about, oldest first.
    static DONE: RefCell<Vec<DownloadId>> = const { RefCell::new(vec![]) };
}
fn done() -> Vec<DownloadInfo> {
    let v = DONE.with_borrow(|v| v.clone());
    v.into_iter().filter_map(|i| app().download(i)).collect()
}

struct Complete {
    many: bool,
    icon: RefCell<Option<Icon>>,
}
impl Complete {
    fn chosen(&self, w: Wnd) -> Option<DownloadInfo> {
        let n = if self.many {
            lv::selected(w.item(LIST))? as usize
        } else {
            0
        };
        done().into_iter().nth(n)
    }
    fn buttons(&self, w: Wnd) {
        let on = self.chosen(w).is_some();
        for id in [IDOK, WITH, FOLDER] {
            if w.item(id).enabled() != on {
                w.item(id).enable(on);
            }
        }
    }
}
impl Dialog for Complete {
    fn template(&self) -> Template {
        if self.many {
            list_template()
        } else {
            template()
        }
    }
    fn init(&self, w: Wnd) {
        theme::tone(w, 11, theme::Tone::Title);
        theme::tone(w, 12, theme::Tone::Muted);
        let ic = if self.many {
            let l = w.item(LIST);
            lv::style(l, LVS_EX_FULLROWSELECT | LVS_EX_DOUBLEBUFFER);
            let cw = l.client().right - unsafe { GetSystemMetrics(SM_CXVSCROLL) };
            lv::column(l, 0, "File name", cw * 4 / 10, false);
            lv::column(l, 1, "Size", cw * 2 / 10, true);
            lv::column(l, 2, "Folder", cw * 4 / 10, false);
            self.refresh(w);
            lv::select(l, 0);
            icon(Art::Finished, scale(32, w.dpi()))
        } else {
            let v = done();
            let Some(i) = v.first() else { return };
            w.set(11, &i.file_name);
            let n = i.size.unwrap_or(i.downloaded);
            w.set(
                12,
                &match &i.video {
                    Some(q) => format!("{q}, {} ({})", format::size(n), format::exact(n)),
                    None => format!("Downloaded {} ({})", format::size(n), format::exact(n)),
                },
            );
            w.set(13, &i.url);
            w.set(14, &path(i).display().to_string());
            let e = urls::extension(&i.file_name);
            shell::type_icon(&format!("x.{e}"), true)
        };
        set_icon(w, 10, &ic);
        self.icon.replace(Some(ic));
        // Focus on Close, so that a stray Enter does not open a new file.
        w.post(WM_NEXTDLGCTL, w.item(IDCANCEL).0 as usize, 1);
    }
    fn refresh(&self, w: Wnd) {
        if !self.many {
            return;
        }
        let v = done();
        w.set(11, &format!("{} downloads have finished.", v.len()));
        let rows: Vec<_> = v
            .iter()
            .map(|i| {
                vec![
                    i.file_name.clone(),
                    format::size(i.size.unwrap_or(i.downloaded)),
                    i.dir.display().to_string(),
                ]
            })
            .collect();
        lv::sync(w.item(LIST), &rows);
        self.buttons(w);
    }
    fn notify(&self, w: Wnd, h: &NMHDR, _: isize) -> isize {
        if h.idFrom == LIST as usize && h.code == LVN_ITEMCHANGED {
            self.buttons(w);
        }
        0
    }
    fn command(&self, w: Wnd, id: i32, _: u32) {
        if id == HIDE {
            app().update_ui(|u| u.show_complete = !w.checked(HIDE));
            return;
        }
        let Some(p) = self.chosen(w).as_ref().map(path) else {
            return;
        };
        match id {
            IDOK => shell::open_file(p),
            WITH => shell::open_with(p),
            FOLDER => shell::open_folder(p),
            _ => return,
        }
        // With several files the user may want the next one too.
        if !self.many {
            dialog::end(w, 1);
        }
    }
    fn destroyed(&self) {
        if app().window(Key::Complete).is_none() {
            DONE.set(vec![]);
        }
    }
}
fn path(i: &DownloadInfo) -> PathBuf {
    i.dir.join(&i.file_name)
}

/// What a newly finished download does to the window.
#[derive(Debug, PartialEq, Eq)]
enum Step {
    OpenSingle,
    SwitchToList,
    AddRow,
}
fn step(open: bool, shown_before: usize) -> Step {
    match shown_before {
        _ if !open => Step::OpenSingle,
        0 | 1 => Step::SwitchToList,
        _ => Step::AddRow,
    }
}
pub fn open(id: DownloadId) {
    let a = app();
    let old = a.window(Key::Complete);
    let before = DONE.with_borrow_mut(|v| {
        if old.is_none() {
            v.clear();
        }
        let n = v.iter().filter(|x| **x != id).count();
        v.retain(|x| *x != id);
        v.push(id);
        n
    });
    let step = step(old.is_some(), before);
    let make = |many| {
        move || {
            Rc::new(Complete {
                many,
                icon: RefCell::new(None),
            }) as Rc<dyn Dialog>
        }
    };
    match (step, old) {
        (Step::SwitchToList, Some(w)) if before > 0 => {
            let ids = DONE.with_borrow(|v| v.clone());
            let (r, hide) = (w.rect(), w.checked(HIDE));
            dialog::end(w, 0);
            DONE.set(ids);
            let n = a.show_window(Key::Complete, Show::Quiet, make(true));
            let s = n.rect();
            n.place(r.left, r.top, s.right - s.left, s.bottom - s.top);
            n.check(HIDE, hide);
        }
        (Step::OpenSingle, _) | (_, None) => {
            a.show_window(Key::Complete, Show::Quiet, make(false));
        }
        (_, Some(w)) => {
            w.send(dialog::WM_REFRESH, 0, 0);
            w.flash();
        }
    }
}
/// The download has left the list.
pub fn removed(id: DownloadId) {
    let (had, left) = DONE.with_borrow_mut(|v| {
        let n = v.len();
        v.retain(|x| *x != id);
        (n != v.len(), v.len())
    });
    if let Some(w) = app().window(Key::Complete).filter(|_| had) {
        if left == 0 {
            dialog::end(w, 0);
        } else {
            w.send(dialog::WM_REFRESH, 0, 0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn one_window_however_many_finish() {
        assert_eq!(step(false, 0), Step::OpenSingle);
        assert_eq!(step(true, 1), Step::SwitchToList);
        assert_eq!(step(true, 2), Step::AddRow);
    }
}
