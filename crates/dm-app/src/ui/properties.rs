//! Properties of one download.
use super::{set_icon, IDCANCEL, IDOK};
use crate::app::{app, Key};
use crate::win32::dialog::{self, Dialog, Show};
use crate::win32::gdi::Icon;
use crate::win32::template::Template;
use crate::win32::*;
use crate::{format, model, urls};
use dm_api::*;
use std::cell::RefCell;
use std::rc::Rc;
use windows_sys::Win32::UI::WindowsAndMessaging::ES_READONLY;

const ROWS: [&str; 8] = [
    "Status",
    "Size",
    "Downloaded",
    "Category",
    "Queue",
    "Added",
    "Last try",
    "Quality",
];
/// Videos have one more row.
pub fn template(video: bool) -> Template {
    let ro = ES_READONLY as u32;
    let more = if video { 12 } else { 0 };
    let mut t = Template::new("Properties", 330, 218 + more)
        .icon(10, (10, 7, 24, 22))
        .value(11, (44, 13, 278, 9))
        .line((8, 33, 314, 1));
    for (n, s) in ROWS.iter().take(7 + video as usize).enumerate() {
        let y = 40 + n as i16 * 12;
        t = t
            .label(-1, s, (8, y, 64, 9))
            .value(20 + n as i32, (76, y, 246, 9));
    }
    t.label(-1, "&Address", (8, 129 + more, 64, 9))
        .edit(12, ro, (76, 127 + more, 246, 14))
        .label(-1, "&Save to", (8, 147 + more, 64, 9))
        .edit(13, ro, (76, 145 + more, 246, 14))
        .label(-1, "&Description", (8, 165 + more, 64, 9))
        .edit(14, 0, (76, 163 + more, 246, 14))
        .button(15, "&Resume", (8, 197 + more, 54, 14))
        .button(16, "Open &folder", (68, 197 + more, 60, 14))
        .default(IDOK, "OK", (216, 197 + more, 50, 14))
        .button(IDCANCEL, "Cancel", (272, 197 + more, 50, 14))
        .standalone()
}
struct Properties {
    id: DownloadId,
    video: bool,
    icon: RefCell<Option<Icon>>,
}
impl Dialog for Properties {
    fn template(&self) -> Template {
        template(self.video)
    }
    fn init(&self, w: Wnd) {
        let Some(i) = app().download(self.id) else {
            return;
        };
        let ic = shell::type_icon(&format!("x.{}", urls::extension(&i.file_name)), true);
        set_icon(w, 10, &ic);
        self.icon.replace(Some(ic));
        w.set(12, &i.url);
        w.set(14, &i.description);
        self.refresh(w);
    }
    fn refresh(&self, w: Wnd) {
        let a = app();
        let Some(i) = a.download(self.id) else { return };
        let done = a.progress(self.id).map_or(i.downloaded, |p| p.downloaded);
        w.set(11, &i.file_name);
        w.set(13, &i.dir.join(&i.file_name).display().to_string());
        let date = |t: Option<UnixMs>| t.map_or("Never".into(), |t| format::date(local_time(t)));
        let queue = i
            .queue
            .and_then(|q| a.queues().into_iter().find(|x| x.id == q));
        let size = |n: u64| format!("{}  ({})", format::size(n), format::exact(n));
        let rows = [
            format::status_long(&i, super::progress::now_ms()),
            i.size.map_or("Unknown".into(), size),
            match format::percent(done, i.size) {
                Some(p) => format!("{}  ({p})", format::size(done)),
                None => format::size(done),
            },
            format::category(i.category).into(),
            queue.map_or("None".into(), |q| q.name),
            date(Some(i.added)),
            date(i.last_try),
            i.video.clone().unwrap_or_default(),
        ];
        for (n, t) in rows.iter().take(7 + self.video as usize).enumerate() {
            w.set(20 + n as i32, t);
        }
        w.item(15)
            .enable(model::can_resume(&i.status) || i.status == dm_api::Status::WaitingUser);
    }
    fn command(&self, w: Wnd, id: i32, _: u32) {
        let Some(i) = app().download(self.id) else {
            return;
        };
        match id {
            15 | IDOK => {
                let text = w.get(14).trim().to_owned();
                if text != i.description {
                    app().send(Command::SetDescription { id: self.id, text });
                }
                dialog::end(w, 1);
                if id == 15 {
                    super::main_window::resume(&[self.id]);
                }
            }
            16 => shell::open_folder(i.dir.join(i.file_name)),
            _ => {}
        }
    }
}
pub fn open(id: DownloadId) {
    open_as(id, Show::Front);
}
pub fn open_as(id: DownloadId, how: Show) {
    app().show_window(Key::Properties(id), how, || {
        Rc::new(Properties {
            id,
            video: app().download(id).is_some_and(|i| i.video.is_some()),
            icon: RefCell::new(None),
        })
    });
}
