//! Options window. Pages work on copies; nothing changes until OK.
use super::{prompts::login_problem, set_icon, tool, IDCANCEL, IDOK};
use crate::app::app;
use crate::format;
use crate::icons::{icon, Art};
use crate::settings::{Duplicate, UiSettings};
use crate::win32::dialog::{self, Dialog, Tabs};
use crate::win32::gdi::Icon;
use crate::win32::template::Template;
use crate::win32::{listview as lv, *};
use dm_api::*;
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use windows_sys::Win32::UI::Controls::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const W: i16 = 270;
const H: i16 = 226;
const CONNECTIONS: [u8; 7] = [1, 2, 4, 8, 16, 24, 32];

struct State {
    settings: RefCell<Settings>,
    ui: RefCell<UiSettings>,
    secrets: RefCell<Vec<(SecretSlot, Option<Credentials>)>>,
}
/// Problem on a page: the control to go to and what to say.
type Check = Result<(), (i32, &'static str)>;
trait Page: Dialog {
    fn collect(&self, w: Wnd) -> Check;
}

fn head(text: &str) -> Template {
    Template::page(W, H)
        .icon(90, (7, 4, 21, 20))
        .label(-1, text, (36, 10, 226, 9))
        .line((7, 27, 256, 1))
}
fn general_template() -> Template {
    head("How Tidepull runs")
        .check(10, "&Start Tidepull when I sign in to Windows", (7, 36, 256, 10))
        .check(11, "&Keep running next to the clock when I close the window", (7, 52, 256, 10))
        .check(12, "&Watch the clipboard for download addresses", (7, 68, 256, 10))
        .label(
            -1,
            "When you copy an address of a file type listed on the Save To page, Tidepull offers to download it. It never starts by itself.",
            (19, 80, 244, 28),
        )
}
fn save_template() -> Template {
    head("Where files are saved")
        .label(-1, "&Category", (7, 38, 60, 9))
        .combo(10, (70, 36, 110, 14))
        .label(
            -1,
            "File &types in this category, separated by spaces",
            (7, 58, 256, 9),
        )
        .multiline(11, 0, (7, 69, 256, 52))
        .label(-1, "&Folder", (7, 130, 256, 9))
        .edit(12, 0, (7, 141, 196, 14))
        .button(13, "&Browse...", (209, 141, 54, 14))
        .para(14, (7, 162, 256, 28))
}
fn downloads_template() -> Template {
    head("Windows shown while downloading")
        .check(
            10,
            "Show the file &info window before a download starts",
            (7, 36, 256, 10),
        )
        .check(
            11,
            "Show the &progress window when a download starts",
            (7, 52, 256, 10),
        )
        .check(
            12,
            "Show a window when a download is &complete",
            (7, 68, 256, 10),
        )
        .check(
            13,
            "Ask for a &queue when I choose Download Later",
            (7, 84, 256, 10),
        )
        .label(
            -1,
            "Downloads in a queue never open windows.",
            (7, 100, 256, 9),
        )
        .line((7, 116, 256, 1))
        .label(
            -1,
            "If an &address is already in the list",
            (7, 124, 256, 9),
        )
        .combo(14, (7, 135, 200, 14))
        .line((7, 153, 256, 1))
        .label(-1, "Videos from streaming sites", (7, 157, 256, 9))
        .para(15, (7, 168, 180, 18))
        .button(16, "&Update", (193, 168, 70, 14))
        .para(17, (7, 187, 256, 18))
        .label(
            -1,
            "An update comes from GitHub, and only when you press the button. Only download videos that you may save.",
            (7, 207, 256, 18),
        )
}
fn connection_template() -> Template {
    head("Connections and retries")
        .label(-1, "Most &connections for one file", (7, 36, 140, 9))
        .combo(10, (152, 34, 50, 14))
        .label(-1, "E&xceptions for some sites", (7, 54, 190, 9))
        .list(11, LVS_SINGLESEL | LVS_NOSORTHEADER, (7, 65, 194, 74))
        .button(12, "&New...", (207, 65, 56, 14))
        .button(13, "&Edit...", (207, 83, 56, 14))
        .button(14, "&Delete", (207, 101, 56, 14))
        .line((7, 147, 256, 1))
        .label(-1, "&Retries after an error", (7, 157, 140, 9))
        .edit(15, ES_NUMBER as u32, (152, 155, 50, 14))
        .label(-1, "&Wait between retries", (7, 175, 140, 9))
        .edit(16, ES_NUMBER as u32, (152, 173, 50, 14))
        .label(-1, "seconds", (207, 175, 56, 9))
        .label(-1, "&Give up on a silent server after", (7, 193, 140, 9))
        .edit(17, ES_NUMBER as u32, (152, 191, 50, 14))
        .label(-1, "seconds", (207, 193, 56, 9))
}
fn proxy_template() -> Template {
    head("Proxy server")
        .radio(10, "&No proxy", true, (7, 36, 256, 10))
        .radio(11, "&Use an HTTP proxy", false, (7, 50, 256, 10))
        .label(-1, "&Address", (19, 68, 180, 9))
        .edit(12, 0, (19, 79, 176, 14))
        .label(-1, "P&ort", (203, 68, 50, 9))
        .edit(13, ES_NUMBER as u32, (203, 79, 50, 14))
        .check(14, "The proxy needs a &login", (19, 101, 234, 10))
        .label(-1, "U&ser name", (19, 119, 100, 9))
        .edit(15, 0, (19, 130, 112, 14))
        .label(-1, "&Password", (141, 119, 100, 9))
        .edit(16, ES_PASSWORD as u32, (141, 130, 112, 14))
        .para(17, (19, 150, 234, 18))
}
fn logins_template() -> Template {
    head("Saved logins")
        .label(
            -1,
            "&Sites that need a user name and password",
            (7, 36, 256, 9),
        )
        .list(10, LVS_SINGLESEL | LVS_NOSORTHEADER, (7, 47, 194, 130))
        .button(11, "&New...", (207, 47, 56, 14))
        .button(12, "&Edit...", (207, 65, 56, 14))
        .button(13, "&Delete", (207, 83, 56, 14))
        .label(
            -1,
            "Passwords are encrypted for your Windows account and are never shown.",
            (7, 184, 256, 18),
        )
}
fn browsers_template() -> Template {
    head("Downloads from your browser")
        .label(
            -1,
            "The Tidepull add-on hands downloads over from Chrome, Edge, Brave, Opera and Vivaldi. Browsers do not let programs add it, so please do this once in each browser you use:",
            (7, 34, 256, 27),
        )
        .label(-1, "1.", (7, 66, 10, 9))
        .label(
            -1,
            "Open the browser's extensions page: type chrome://extensions into the address bar, with the browser's own name in place of \"chrome\".",
            (19, 66, 244, 18),
        )
        .label(-1, "2.", (7, 89, 10, 9))
        .label(-1, "Turn on \"Developer mode\" on that page.", (19, 89, 244, 9))
        .label(-1, "3.", (7, 103, 10, 9))
        .label(
            -1,
            "Choose \"Load unpacked\" and select this &folder:",
            (19, 103, 244, 9),
        )
        .edit(10, ES_READONLY as u32, (19, 114, 244, 14))
        .button(11, "&Open add-on folder", (19, 132, 84, 14))
        .button(12, "&Copy folder path", (109, 132, 84, 14))
        .button(14, "Fi&refox...", (199, 132, 64, 14))
        .para(13, (19, 151, 244, 18))
        .label(
            -1,
            "The browser uses the add-on from that folder, so leave it where it is. To stop using it, remove the add-on on the same page.",
            (7, 175, 256, 18),
        )
}
fn template() -> Template {
    Template::new("Options", 292, 274)
        .tabs(20, (6, 6, 280, 244))
        .default(IDOK, "OK", (180, 256, 50, 14))
        .button(IDCANCEL, "Cancel", (236, 256, 50, 14))
}
fn limit_template() -> Template {
    Template::new("Connections for a site", 230, 88)
        .label(-1, "&Site", (7, 8, 216, 9))
        .edit(10, 0, (7, 19, 216, 14))
        .label(
            -1,
            "Use * for any text, for example *.example.com",
            (7, 36, 216, 9),
        )
        .label(-1, "&Most connections", (7, 53, 120, 9))
        .combo(11, (130, 51, 50, 14))
        .default(IDOK, "OK", (117, 70, 50, 14))
        .button(IDCANCEL, "Cancel", (173, 70, 50, 14))
}
fn login_template() -> Template {
    Template::new("Site login", 240, 86)
        .label(-1, "&Site", (7, 9, 60, 9))
        .edit(10, 0, (70, 7, 163, 14))
        .label(-1, "&User name", (7, 27, 60, 9))
        .edit(11, 0, (70, 25, 163, 14))
        .label(-1, "&Password", (7, 45, 60, 9))
        .edit(12, ES_PASSWORD as u32, (70, 43, 163, 14))
        .default(IDOK, "OK", (127, 66, 50, 14))
        .button(IDCANCEL, "Cancel", (183, 66, 50, 14))
}
#[cfg(test)]
pub fn templates() -> Vec<(&'static str, Template)> {
    vec![
        ("options", template()),
        ("options general", general_template()),
        ("options save", save_template()),
        ("options downloads", downloads_template()),
        ("options connection", connection_template()),
        ("options proxy", proxy_template()),
        ("options logins", logins_template()),
        ("options browsers", browsers_template()),
        ("options limit", limit_template()),
        ("options login", login_template()),
    ]
}

type Pic = RefCell<Option<Icon>>;
fn page_icon(w: Wnd, keep: &Pic, art: Art) {
    let i = icon(art, scale(32, w.dpi()));
    set_icon(w, 90, &i);
    keep.replace(Some(i));
}

struct General(Rc<State>, Pic);
impl Dialog for General {
    fn template(&self) -> Template {
        general_template()
    }
    fn init(&self, w: Wnd) {
        page_icon(w, &self.1, Art::App);
        let u = self.0.ui.borrow().clone();
        w.check(10, u.run_at_login);
        w.check(11, u.close_to_tray);
        w.check(12, u.watch_clipboard);
    }
}
impl Page for General {
    fn collect(&self, w: Wnd) -> Check {
        let v = [10, 11, 12].map(|i| w.checked(i));
        let mut u = self.0.ui.borrow_mut();
        (u.run_at_login, u.close_to_tray, u.watch_clipboard) = (v[0], v[1], v[2]);
        Ok(())
    }
}

struct SaveTo(Rc<State>, Pic, Cell<usize>);
impl SaveTo {
    fn load(&self, w: Wnd) {
        let c = format::CATEGORIES[self.2.get()];
        let r = self
            .0
            .settings
            .borrow()
            .categories
            .iter()
            .find(|r| r.category == c)
            .cloned();
        let (ext, dir) = r.map_or(Default::default(), |r| (r.extensions.join(" "), r.dir));
        let general = c == Category::General;
        w.set(11, &ext);
        w.set(12, &dir.display().to_string());
        w.item(11).enable(!general);
        w.set(
            14,
            if general {
                "General takes every file that fits no other category."
            } else {
                ""
            },
        );
    }
    fn store(&self, w: Wnd) {
        let category = format::CATEGORIES[self.2.get()];
        let mut extensions: Vec<String> = vec![];
        for e in w.get(11).split([' ', ',', ';', '\r', '\n', '\t']) {
            let e = e.trim_start_matches(['*', '.']).to_lowercase();
            if !e.is_empty() && !extensions.contains(&e) {
                extensions.push(e);
            }
        }
        let dir = PathBuf::from(w.get(12).trim());
        let rule = CategoryRule {
            category,
            extensions,
            dir,
        };
        let v = &mut self.0.settings.borrow_mut().categories;
        match v.iter_mut().find(|r| r.category == category) {
            Some(r) => *r = rule,
            None => v.push(rule),
        }
    }
}
impl Dialog for SaveTo {
    fn template(&self) -> Template {
        save_template()
    }
    fn init(&self, w: Wnd) {
        page_icon(w, &self.1, Art::SaveTo);
        w.combo_fill(10, &format::CATEGORIES.map(format::category), self.2.get());
        self.load(w);
    }
    fn command(&self, w: Wnd, id: i32, code: u32) {
        match id {
            10 if code == CBN_SELCHANGE => {
                self.store(w);
                self.2.set(w.combo_sel(10).unwrap_or(0));
                self.load(w);
            }
            13 => {
                if let Some(p) = shell::pick_folder(w, "Folder", &PathBuf::from(w.get(12))) {
                    w.set(12, &p.display().to_string());
                }
            }
            _ => {}
        }
    }
}
impl Page for SaveTo {
    fn collect(&self, w: Wnd) -> Check {
        self.store(w);
        let bad = {
            let s = self.0.settings.borrow();
            s.categories
                .iter()
                .find(|r| !r.dir.is_absolute())
                .map(|r| r.category)
        };
        let Some(c) = bad else { return Ok(()) };
        let n = format::CATEGORIES.iter().position(|x| *x == c).unwrap_or(0);
        self.2.set(n);
        w.item(10).send(CB_SETCURSEL, n, 0);
        self.load(w);
        Err((12, "Enter a full folder path, such as C:\\Downloads."))
    }
}

struct Downloads(Rc<State>, Pic);
const DUPLICATE: [(Duplicate, &str); 3] = [
    (Duplicate::Ask, "Ask what to do"),
    (Duplicate::AddNumbered, "Add it again with a numbered name"),
    (Duplicate::ShowExisting, "Show the existing download"),
];
impl Dialog for Downloads {
    fn template(&self) -> Template {
        downloads_template()
    }
    fn init(&self, w: Wnd) {
        page_icon(w, &self.1, Art::Resume);
        let u = self.0.ui.borrow().clone();
        w.check(10, u.show_file_info);
        w.check(11, u.show_progress);
        w.check(12, u.show_complete);
        w.check(13, u.ask_queue);
        let n = DUPLICATE
            .iter()
            .position(|d| d.0 == u.duplicate)
            .unwrap_or(0);
        w.combo_fill(14, &DUPLICATE.map(|d| d.1), n);
        w.set(17, tool::ffmpeg_state());
        if tool::updating() {
            update_tool(w);
        } else {
            show_tool(w);
        }
    }
    fn command(&self, w: Wnd, id: i32, _: u32) {
        if id == 16 {
            update_tool(w);
        }
    }
}
fn show_tool(w: Wnd) {
    w.set(15, &tool::state());
    w.item(16).enable(tool::installed() && !tool::updating());
}
fn update_tool(w: Wnd) {
    tool::update(move |r| {
        if !w.exists() {
            return;
        }
        w.item(16).enable(true);
        match r {
            Ok(v) => w.set(15, &format!("Up to date: yt-dlp, version {v}")),
            Err(e) => {
                let e = format::sentence(&format::error(e));
                w.set(15, &format!("Not updated. {e}"));
            }
        }
    });
    show_tool(w);
}
impl Page for Downloads {
    fn collect(&self, w: Wnd) -> Check {
        let v = [10, 11, 12, 13].map(|i| w.checked(i));
        let d = DUPLICATE[w.combo_sel(14).unwrap_or(0).min(2)].0;
        let mut u = self.0.ui.borrow_mut();
        (
            u.show_file_info,
            u.show_progress,
            u.show_complete,
            u.ask_queue,
        ) = (v[0], v[1], v[2], v[3]);
        u.duplicate = d;
        Ok(())
    }
}

struct Connection(Rc<State>, Pic);
impl Connection {
    fn fill(&self, w: Wnd) {
        let s = self.0.settings.borrow().site_limits.clone();
        let rows: Vec<_> = s
            .iter()
            .map(|s| vec![s.pattern.clone(), s.connections.to_string()])
            .collect();
        lv::sync(w.item(11), &rows);
        buttons(w, 11, [13, 14]);
    }
    fn edit(&self, w: Wnd, at: Option<usize>) {
        let old = at.and_then(|n| self.0.settings.borrow().site_limits.get(n).cloned());
        let d = Rc::new(LimitDlg {
            old,
            out: RefCell::default(),
        });
        dialog::run(d.clone(), w);
        let Some(new) = d.out.take() else { return };
        {
            let v = &mut self.0.settings.borrow_mut().site_limits;
            if let Some(n) = at {
                v.remove(n);
            }
            v.retain(|s| !s.pattern.eq_ignore_ascii_case(&new.pattern));
            let n = at.unwrap_or(v.len()).min(v.len());
            v.insert(n, new);
        }
        self.fill(w);
    }
}
/// Edit and Delete apply only to a selected row.
fn buttons(w: Wnd, list: i32, ids: [i32; 2]) {
    let on = lv::selected(w.item(list)).is_some();
    for id in ids {
        w.item(id).enable(on);
    }
}
fn two_columns(l: Wnd, a: &str, b: &str) {
    lv::style(l, LVS_EX_FULLROWSELECT | LVS_EX_DOUBLEBUFFER);
    let cw = l.client().right - unsafe { GetSystemMetrics(SM_CXVSCROLL) };
    lv::column(l, 0, a, cw * 3 / 5, false);
    lv::column(l, 1, b, cw * 2 / 5, false);
}
fn row(w: Wnd, list: i32) -> Option<usize> {
    lv::selected(w.item(list)).map(|n| n as usize)
}
impl Dialog for Connection {
    fn template(&self) -> Template {
        connection_template()
    }
    fn init(&self, w: Wnd) {
        page_icon(w, &self.1, Art::Connection);
        let s = self.0.settings.borrow().clone();
        let n = CONNECTIONS
            .iter()
            .position(|c| *c >= s.max_connections)
            .unwrap_or(6);
        w.combo_fill(10, &CONNECTIONS.map(|c| c.to_string()), n);
        two_columns(w.item(11), "Site", "Connections");
        w.set(15, &s.max_retries.to_string());
        w.set(16, &s.retry_delay_secs.to_string());
        w.set(17, &s.read_timeout_secs.to_string());
        self.fill(w);
    }
    fn notify(&self, w: Wnd, h: &NMHDR, _: isize) -> isize {
        match (h.idFrom, h.code) {
            (11, LVN_ITEMCHANGED) => buttons(w, 11, [13, 14]),
            (11, NM_DBLCLK) if row(w, 11).is_some() => self.edit(w, row(w, 11)),
            _ => {}
        }
        0
    }
    fn command(&self, w: Wnd, id: i32, _: u32) {
        match (id, row(w, 11)) {
            (12, _) => self.edit(w, None),
            (13, Some(n)) => self.edit(w, Some(n)),
            (14, Some(n)) => {
                self.0.settings.borrow_mut().site_limits.remove(n);
                self.fill(w);
            }
            _ => {}
        }
    }
}
impl Page for Connection {
    fn collect(&self, w: Wnd) -> Check {
        let num = |id, lo: u64, hi: u64| {
            w.get_num(id)
                .filter(|v| (lo..=hi).contains(v))
                .map(|v| v as u32)
        };
        let max = CONNECTIONS[w.combo_sel(10).unwrap_or(3).min(6)];
        let retries = num(15, 0, 1000).ok_or((15, "Enter 0 to 1000 retries."))?;
        let delay = num(16, 0, 3600).ok_or((16, "Enter 0 to 3600 seconds."))?;
        let timeout = num(17, 5, 600).ok_or((17, "Enter 5 to 600 seconds."))?;
        let mut s = self.0.settings.borrow_mut();
        s.max_connections = max;
        (s.max_retries, s.retry_delay_secs, s.read_timeout_secs) = (retries, delay, timeout);
        Ok(())
    }
}

struct LimitDlg {
    old: Option<SiteLimit>,
    out: RefCell<Option<SiteLimit>>,
}
/// Accepts a host or a pattern, and picks the host out of a pasted address.
fn site(s: &str) -> Option<String> {
    let s = s.trim().to_lowercase();
    let s = s.split_once("://").map_or(s.as_str(), |x| x.1);
    let s = s.split(['/', '?', '#']).next().unwrap_or("");
    let ok = |c: char| c.is_alphanumeric() || ".-*:[]_".contains(c);
    (!s.is_empty() && s.chars().all(ok)).then(|| s.to_owned())
}
impl Dialog for LimitDlg {
    fn template(&self) -> Template {
        limit_template()
    }
    fn init(&self, w: Wnd) {
        let c = self.old.as_ref().map_or(4, |o| o.connections);
        let n = CONNECTIONS.iter().position(|x| *x >= c).unwrap_or(6);
        w.combo_fill(11, &CONNECTIONS.map(|c| c.to_string()), n);
        if let Some(o) = &self.old {
            w.set(10, &o.pattern);
        }
    }
    fn command(&self, w: Wnd, id: i32, _: u32) {
        if id != IDOK {
            return;
        }
        let Some(pattern) = site(&w.get(10)) else {
            message_box(
                w,
                "Connections for a site",
                "Enter a site name.",
                BoxKind::Error,
            );
            return w.item(10).focus();
        };
        let connections = CONNECTIONS[w.combo_sel(11).unwrap_or(2).min(6)];
        self.out.replace(Some(SiteLimit {
            pattern,
            connections,
        }));
        dialog::end(w, 1);
    }
}

struct Proxy(Rc<State>, Pic);
impl Proxy {
    fn update(&self, w: Wnd) {
        let on = w.checked(11);
        for id in [12, 13, 14] {
            w.item(id).enable(on);
        }
        for id in [15, 16] {
            w.item(id).enable(on && w.checked(14));
        }
    }
}
impl Dialog for Proxy {
    fn template(&self) -> Template {
        proxy_template()
    }
    fn init(&self, w: Wnd) {
        page_icon(w, &self.1, Art::Proxy);
        let p = self.0.settings.borrow().proxy.clone();
        let user = self.0.ui.borrow().proxy_user.clone();
        w.check(10, matches!(p, ProxyMode::None));
        w.check(11, !matches!(p, ProxyMode::None));
        w.set(13, "8080");
        if let ProxyMode::Http { host, port } = p {
            w.set(12, &host);
            w.set(13, &port.to_string());
        }
        w.check(14, !user.is_empty());
        w.set(15, &user);
        if !user.is_empty() {
            w.set(17, "A password is saved. Leave the box empty to keep it.");
        }
        self.update(w);
    }
    fn command(&self, w: Wnd, id: i32, _: u32) {
        if matches!(id, 10 | 11 | 14) {
            self.update(w);
        }
    }
}
impl Page for Proxy {
    fn collect(&self, w: Wnd) -> Check {
        let old = self.0.ui.borrow().proxy_user.clone();
        if w.checked(10) {
            self.0.settings.borrow_mut().proxy = ProxyMode::None;
            return Ok(());
        }
        let host = site(&w.get(12)).ok_or((12, "Enter the address of the proxy."))?;
        let port = w
            .get_num(13)
            .and_then(|p| u16::try_from(p).ok())
            .filter(|p| *p > 0);
        let port = port.ok_or((13, "Enter a port from 1 to 65535."))?;
        let (login, user, pass) = (w.checked(14), w.get(15).trim().to_owned(), w.get(16));
        if login && user.is_empty() {
            return Err((15, "Enter the user name for the proxy."));
        }
        if let Some((at, t)) = login.then(|| login_problem(&user, &pass)).flatten() {
            return Err((at.pick(15, 16), t));
        }
        if login && user != old && pass.is_empty() {
            return Err((16, "Enter the password for the proxy."));
        }
        self.0.settings.borrow_mut().proxy = ProxyMode::Http { host, port };
        let mut secrets = self.0.secrets.borrow_mut();
        secrets.retain(|s| !matches!(s.0, SecretSlot::Proxy));
        if login && !pass.is_empty() {
            let c = Credentials {
                user: user.clone(),
                password: Secret(pass),
            };
            secrets.push((SecretSlot::Proxy, Some(c)));
        } else if !login && !old.is_empty() {
            secrets.push((SecretSlot::Proxy, None));
        }
        self.0.ui.borrow_mut().proxy_user = if login { user } else { String::new() };
        Ok(())
    }
}

struct Logins(Rc<State>, Pic);
impl Logins {
    fn fill(&self, w: Wnd) {
        let v = self.0.ui.borrow().logins.clone();
        let rows: Vec<_> = v.into_iter().map(|l| vec![l.host, l.user]).collect();
        lv::sync(w.item(10), &rows);
        buttons(w, 10, [12, 13]);
    }
    fn edit(&self, w: Wnd, at: Option<usize>) {
        let old = at.and_then(|n| self.0.ui.borrow().logins.get(n).cloned());
        let d = Rc::new(LoginDlg {
            old: old.as_ref().map(|o| (o.host.clone(), o.user.clone())),
            out: RefCell::default(),
        });
        dialog::run(d.clone(), w);
        let Some((host, c)) = d.out.take() else {
            return;
        };
        if let Some(o) = old.filter(|o| o.host != host) {
            self.forget(&o.host);
        }
        self.0.ui.borrow_mut().remember_login(&host, &c.user);
        self.0
            .secrets
            .borrow_mut()
            .push((SecretSlot::Site { host }, Some(c)));
        self.fill(w);
    }
    fn forget(&self, host: &str) {
        self.0.ui.borrow_mut().logins.retain(|l| l.host != host);
        self.0
            .secrets
            .borrow_mut()
            .push((SecretSlot::Site { host: host.into() }, None));
    }
}
impl Dialog for Logins {
    fn template(&self) -> Template {
        logins_template()
    }
    fn init(&self, w: Wnd) {
        page_icon(w, &self.1, Art::Key);
        two_columns(w.item(10), "Site", "User name");
        self.fill(w);
    }
    fn notify(&self, w: Wnd, h: &NMHDR, _: isize) -> isize {
        match (h.idFrom, h.code) {
            (10, LVN_ITEMCHANGED) => buttons(w, 10, [12, 13]),
            (10, NM_DBLCLK) if row(w, 10).is_some() => self.edit(w, row(w, 10)),
            _ => {}
        }
        0
    }
    fn command(&self, w: Wnd, id: i32, _: u32) {
        match (id, row(w, 10)) {
            (11, _) => self.edit(w, None),
            (12, Some(n)) => self.edit(w, Some(n)),
            (13, Some(n)) => {
                let h = self.0.ui.borrow().logins.get(n).map(|l| l.host.clone());
                if let Some(h) = h {
                    self.forget(&h);
                }
                self.fill(w);
            }
            _ => {}
        }
    }
}
impl Page for Logins {
    fn collect(&self, _: Wnd) -> Check {
        Ok(())
    }
}

struct Browsers(Pic);
/// The add-on is installed beside the program.
fn addon_folder() -> PathBuf {
    let exe = std::env::current_exe().unwrap_or_default();
    exe.with_file_name("extension")
}
fn firefox_addon() -> PathBuf {
    addon_folder().with_file_name("tidepull-firefox.xpi")
}
/// Setup's page with the steps for every browser.
fn guide() -> PathBuf {
    addon_folder().with_file_name("browser-addon.html")
}
impl Dialog for Browsers {
    fn template(&self) -> Template {
        browsers_template()
    }
    fn init(&self, w: Wnd) {
        page_icon(w, &self.0, Art::Connection);
        let dir = addon_folder();
        w.set(10, &dir.display().to_string());
        let there = dir.join("manifest.json").is_file();
        w.item(11).enable(there);
        w.item(12).enable(there);
        if !there {
            let t = "This folder is missing or incomplete. Install Tidepull again to get it back.";
            w.set(13, t);
        }
        // Firefox takes its add-on from a file that only some setups bring along.
        w.item(14)
            .show(firefox_addon().is_file() && guide().is_file());
    }
    fn command(&self, w: Wnd, id: i32, _: u32) {
        match id {
            11 => shell::open_folder(addon_folder().join("manifest.json")),
            14 => shell::open_file(guide()),
            12 if app().no_clipboard => eprintln!("no-clipboard: would copy {:?}", w.get(10)),
            12 => {
                let ok = clipboard::set_text(w, &w.get(10));
                w.set(
                    13,
                    if ok {
                        "Copied."
                    } else {
                        "Another program is using the clipboard. Try again."
                    },
                );
            }
            _ => {}
        }
    }
}
impl Page for Browsers {
    fn collect(&self, _: Wnd) -> Check {
        Ok(())
    }
}
struct LoginDlg {
    old: Option<(String, String)>,
    out: RefCell<Option<(String, Credentials)>>,
}
impl Dialog for LoginDlg {
    fn template(&self) -> Template {
        login_template()
    }
    fn init(&self, w: Wnd) {
        if let Some((h, u)) = &self.old {
            w.set(10, h);
            w.set(11, u);
        }
    }
    fn command(&self, w: Wnd, id: i32, _: u32) {
        if id != IDOK {
            return;
        }
        let host = site(&w.get(10));
        let bad = match () {
            _ if host.is_none() => Some((10, "Enter a site name.")),
            _ if w.get(12).is_empty() && !w.get(11).trim().is_empty() => {
                Some((12, "Enter the password."))
            }
            _ => login_problem(w.get(11).trim(), &w.get(12)).map(|(at, t)| (at.pick(11, 12), t)),
        };
        if let Some((id, t)) = bad {
            message_box(w, "Site login", t, BoxKind::Error);
            return w.item(id).focus();
        }
        let c = Credentials {
            user: w.get(11).trim().into(),
            password: Secret(w.get(12)),
        };
        self.out.replace(Some((host.unwrap_or_default(), c)));
        dialog::end(w, 1);
    }
}

struct Options {
    state: Rc<State>,
    tabs: Tabs,
    pages: RefCell<Vec<Rc<dyn Page>>>,
}
impl Dialog for Options {
    fn template(&self) -> Template {
        template()
    }
    fn init(&self, w: Wnd) {
        let s = || self.state.clone();
        let p = Pic::default;
        let general = Rc::new(General(s(), p()));
        let save = Rc::new(SaveTo(s(), p(), Cell::new(0)));
        let downloads = Rc::new(Downloads(s(), p()));
        let connection = Rc::new(Connection(s(), p()));
        let proxy = Rc::new(Proxy(s(), p()));
        let logins = Rc::new(Logins(s(), p()));
        let browsers = Rc::new(Browsers(p()));
        self.tabs.init(
            w,
            20,
            vec![
                ("General", general.clone()),
                ("Save To", save.clone()),
                ("Downloads", downloads.clone()),
                ("Connection", connection.clone()),
                ("Proxy", proxy.clone()),
                ("Logins", logins.clone()),
                ("Browsers", browsers.clone()),
            ],
        );
        self.pages.replace(vec![
            general, save, downloads, connection, proxy, logins, browsers,
        ]);
        w.post(WM_NEXTDLGCTL, w.item(20).0 as usize, 1);
    }
    fn message(&self, w: Wnd, msg: u32, _: usize, _: isize) -> Option<isize> {
        if msg == WM_SIZE {
            self.tabs.layout(w);
        }
        None
    }
    fn notify(&self, _: Wnd, h: &NMHDR, _: isize) -> isize {
        self.tabs.notify(h);
        0
    }
    fn command(&self, w: Wnd, id: i32, _: u32) {
        if id != IDOK {
            return;
        }
        let pages = self.pages.borrow().clone();
        for (n, p) in pages.iter().enumerate() {
            let pw = self.tabs.page(n);
            if let Err((id, text)) = p.collect(pw) {
                self.tabs.select(n);
                message_box(w, "Options", text, BoxKind::Error);
                pw.item(id).focus();
                pw.select_all(id);
                return;
            }
        }
        dialog::end(w, 1);
    }
}
pub fn run(owner: Wnd) {
    let a = app();
    let mut before = a.ui();
    // Setup can turn this on too, so what Windows has counts.
    if let (Some(c), Some(v)) = (login_command(), shell::run_at_login(RUN_NAME)) {
        before.run_at_login = v.is_some_and(|v| v.eq_ignore_ascii_case(&c));
    }
    let state = Rc::new(State {
        settings: RefCell::new(a.settings()),
        ui: RefCell::new(before.clone()),
        secrets: RefCell::default(),
    });
    let d = Options {
        state: state.clone(),
        tabs: Tabs::default(),
        pages: RefCell::default(),
    };
    if dialog::run(Rc::new(d), owner) != 1 {
        return;
    }
    // The list may have changed behind the dialog, so copy only what the pages edit.
    let (new, mut s) = (state.settings.borrow().clone(), a.settings());
    s.max_connections = new.max_connections;
    s.site_limits = new.site_limits;
    s.proxy = new.proxy;
    s.categories = new.categories;
    (s.max_retries, s.retry_delay_secs, s.read_timeout_secs) =
        (new.max_retries, new.retry_delay_secs, new.read_timeout_secs);
    a.set_settings(s);
    for (slot, value) in state.secrets.take() {
        a.send(Command::SetSecret { slot, value });
    }
    let n = state.ui.borrow().clone();
    let mut run_at_login = before.run_at_login;
    if n.run_at_login != before.run_at_login {
        // The only place that touches the registry, and only when the box was changed.
        if set_run_at_login(n.run_at_login) {
            run_at_login = n.run_at_login;
        } else {
            let t = "Windows did not allow the start-up setting to be changed.";
            message_box(owner, "Options", t, BoxKind::Error);
        }
    }
    a.update_ui(|u| {
        u.run_at_login = run_at_login;
        u.close_to_tray = n.close_to_tray;
        u.watch_clipboard = n.watch_clipboard;
        u.show_file_info = n.show_file_info;
        u.show_progress = n.show_progress;
        u.show_complete = n.show_complete;
        u.ask_queue = n.ask_queue;
        u.duplicate = n.duplicate;
        u.logins = n.logins;
        u.proxy_user = n.proxy_user;
    });
    super::tray::apply_options();
}
const RUN_NAME: &str = "Tidepull";
fn login_command() -> Option<String> {
    let exe = std::env::current_exe().ok()?;
    let dir = &app().data_dir;
    let other = (*dir != crate::args::default_data_dir()).then_some(dir);
    Some(run_command(&exe, other))
}
fn set_run_at_login(on: bool) -> bool {
    login_command().is_some_and(|c| shell::set_run_at_login(RUN_NAME, on.then_some(c.as_str())))
}
fn run_command(exe: &std::path::Path, dir: Option<&PathBuf>) -> String {
    let mut c = format!("\"{}\" --minimized", exe.display());
    if let Some(d) = dir {
        let d = d.display().to_string();
        let d = d.trim_end_matches('\\');
        // A backslash before the closing quote would escape it, so a drive root needs two:
        // "D:" alone means the current folder of that drive.
        let root = if d.ends_with(':') { "\\\\" } else { "" };
        c += &format!(" --data-dir \"{d}{root}\"");
    }
    c
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn start_up_command_is_quoted() {
        let c = run_command(
            "C:\\Program Files\\t.exe".as_ref(),
            Some(&"D:\\my data\\".into()),
        );
        assert_eq!(
            c,
            "\"C:\\Program Files\\t.exe\" --minimized --data-dir \"D:\\my data\""
        );
        assert_eq!(
            run_command("C:\\t.exe".as_ref(), Some(&"D:\\".into())),
            r#""C:\t.exe" --minimized --data-dir "D:\\""#
        );
        assert_eq!(
            run_command("C:\\t.exe".as_ref(), None),
            "\"C:\\t.exe\" --minimized"
        );
    }
    #[test]
    fn site_patterns() {
        assert_eq!(site(" *.Example.com ").as_deref(), Some("*.example.com"));
        assert_eq!(site("https://a.test/x?y").as_deref(), Some("a.test"));
        assert_eq!(site("a b"), None);
        assert_eq!(site(""), None);
    }
}
