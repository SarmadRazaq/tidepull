//! "Add a link", with optional login.
use super::{prompts::login_problem, IDCANCEL, IDOK};
use crate::app::{app, Key};
use crate::urls;
use crate::win32::dialog::{self, Dialog, Show};
use crate::win32::template::Template;
use crate::win32::*;
use dm_api::{Credentials, Secret};
use std::cell::RefCell;
use std::rc::Rc;
use windows_sys::Win32::UI::Controls::EM_GETMODIFY;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

struct AddUrl {
    url: RefCell<Option<String>>,
}
/// Puts an address in the window, and a login it contains in the fields for that.
fn fill(w: Wnd, url: &str) {
    let (url, login) = urls::split_login(url);
    w.set(10, &url);
    if let Some(c) = login {
        w.check(11, true);
        w.set(12, &c.user);
        w.set(13, &c.password.0);
        w.item(12).enable(true);
        w.item(13).enable(true);
    }
}
pub fn template() -> Template {
    Template::new("Add a link", 320, 122)
        .label(-1, "&Address of the file or video", (14, 12, 292, 9))
        .edit(10, 0, (14, 23, 292, 14))
        .check(11, "&Use a login for this site", (14, 44, 292, 10))
        .label(-1, "&Name", (14, 60, 100, 9))
        .edit(12, 0, (14, 70, 142, 14))
        .disabled()
        .label(-1, "&Password", (164, 60, 100, 9))
        .edit(13, ES_PASSWORD as u32, (164, 70, 142, 14))
        .disabled()
        .default(IDOK, "&Continue", (188, 96, 60, 16))
        .button(IDCANCEL, "Cancel", (252, 96, 54, 16))
        .standalone()
}
impl Dialog for AddUrl {
    fn template(&self) -> Template {
        template()
    }
    fn init(&self, w: Wnd) {
        w.cue(10, "https://");
        if let Some(u) = self.url.take() {
            fill(w, &u);
        }
        w.item(IDOK).enable(!w.get(10).trim().is_empty());
        w.select_all(10);
    }
    fn command(&self, w: Wnd, id: i32, code: u32) {
        match id {
            10 if code == EN_CHANGE => w.item(IDOK).enable(!w.get(10).trim().is_empty()),
            11 => {
                let on = w.checked(11);
                w.item(12).enable(on);
                w.item(13).enable(on);
                if on {
                    w.item(12).focus();
                }
            }
            IDOK => {
                let Some(u) = urls::parse_typed(&w.get(10)) else {
                    let t = "This is not an http or https address. Check it and try again.";
                    message_box(w, "Add a link", t, BoxKind::Error);
                    w.item(10).focus();
                    w.select_all(10);
                    return;
                };
                let own = w.checked(11);
                let bad = own.then(|| login_problem(&w.get(12), &w.get(13))).flatten();
                if let Some((at, t)) = bad {
                    message_box(w, "Add a link", t, BoxKind::Error);
                    return w.item(at.pick(12, 13)).focus();
                }
                let login = own.then(|| Credentials {
                    user: w.get(12),
                    password: Secret(w.get(13)),
                });
                dialog::end(w, 1);
                super::file_info::add(&u, login, Show::Front);
            }
            _ => {}
        }
    }
}
/// Opens the window, filled in from `url` or a single address on the clipboard.
pub fn open(url: Option<String>) {
    let a = app();
    let url = url.or_else(|| {
        if a.no_clipboard {
            return None;
        }
        urls::single(&clipboard::get_text(a.hidden)?)
    });
    if let (Some(w), Some(u)) = (a.window(Key::AddUrl), &url) {
        fill(w, u);
    }
    show(url, Show::Front);
}
fn show(url: Option<String>, how: Show) {
    app().show_window(Key::AddUrl, how, || {
        Rc::new(AddUrl {
            url: RefCell::new(url),
        })
    });
}
/// The clipboard watch found an address. What the user is typing there is left alone.
pub fn offer(url: String) {
    if let Some(w) = app().window(Key::AddUrl) {
        let typed = [10, 12, 13]
            .iter()
            .any(|i| w.item(*i).send(EM_GETMODIFY, 0, 0) != 0);
        if !typed {
            fill(w, &url);
        }
    }
    show(Some(url), Show::Quiet);
}
