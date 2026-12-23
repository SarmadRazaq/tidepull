//! Questions the engine asks while downloading, and the login window.
use super::{set_icon, IDCANCEL, IDOK};
use crate::app::{app, Key};
use crate::format;
use crate::icons::{icon, Art};
use crate::urls;
use crate::win32::dialog::{self, Dialog, Show};
use crate::win32::gdi::Icon;
use crate::win32::template::Template;
use crate::win32::*;
use dm_api::*;
use std::cell::RefCell;
use std::rc::Rc;
use windows_sys::Win32::UI::WindowsAndMessaging::ES_PASSWORD;

fn restart_template(title: &str) -> Template {
    Template::new(title, 310, 142)
        .icon(10, (10, 10, 21, 20))
        .value(11, (42, 10, 258, 9))
        .para(12, (42, 24, 258, 44))
        .para(13, (42, 72, 258, 36))
        .button(14, "&Get a new link...", (10, 121, 84, 14))
        .default(IDOK, "&Download again", (128, 121, 80, 14))
        .button(IDCANCEL, "&Keep and stop", (214, 121, 88, 14))
        .standalone()
}
fn login_template() -> Template {
    Template::new("Login needed", 280, 128)
        .icon(10, (10, 9, 21, 20))
        .para(11, (42, 9, 230, 18))
        .value(12, (42, 30, 230, 9))
        .label(-1, "&User name", (42, 48, 66, 9))
        .edit(13, 0, (112, 46, 160, 14))
        .label(-1, "&Password", (42, 66, 66, 9))
        .edit(14, ES_PASSWORD as u32, (112, 64, 160, 14))
        .check(15, "&Remember this login", (42, 84, 230, 10))
        .default(IDOK, "OK", (166, 107, 50, 14))
        .button(IDCANCEL, "Cancel", (222, 107, 50, 14))
}
#[cfg(test)]
pub fn templates() -> Vec<(&'static str, Template)> {
    vec![
        ("restart", restart_template("Title")),
        ("login", login_template()),
    ]
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum LoginField {
    User,
    Password,
}
impl LoginField {
    pub fn pick<T>(self, user: T, password: T) -> T {
        if self == LoginField::User {
            user
        } else {
            password
        }
    }
}
/// What the engine would refuse, checked while the window is still there to correct it.
pub fn login_problem(user: &str, password: &str) -> Option<(LoginField, &'static str)> {
    use LoginField::*;
    let odd = |s: &str| s.len() > 1024 || s.contains(char::is_control);
    if user.is_empty() {
        Some((User, "Enter the user name."))
    } else if user.contains(':') {
        Some((User, "A user name cannot contain a colon (:)."))
    } else if odd(user) {
        Some((User, "This user name cannot be used."))
    } else if odd(password) {
        Some((Password, "This password cannot be used."))
    } else {
        None
    }
}

/// Logins to remember, held back until a server has accepted them.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Unproven {
    id: DownloadId,
    host: String,
    proxy: bool,
    value: Credentials,
    /// Where to store it. None if the engine does so itself, as for its own questions.
    origin: Option<String>,
}
#[derive(Default)]
struct Trial(Vec<Unproven>);
impl Trial {
    fn begin(&mut self, u: Unproven) {
        self.refused(u.id, &u.host, u.proxy);
        self.0.push(u);
    }
    /// The same place asks again, so the login was wrong.
    fn refused(&mut self, id: DownloadId, host: &str, proxy: bool) {
        self.0
            .retain(|u| u.id != id || u.proxy != proxy || u.host != host);
    }
    fn forget(&mut self, id: DownloadId) {
        self.0.retain(|u| u.id != id);
    }
    /// Data arriving proves every login on the way to it. Returns those.
    fn status(&mut self, id: DownloadId, s: &Status) -> Vec<Unproven> {
        match s {
            Status::Downloading | Status::Assembling | Status::Complete => {
                let (good, rest) = std::mem::take(&mut self.0)
                    .into_iter()
                    .partition(|u| u.id == id);
                self.0 = rest;
                good
            }
            Status::Failed(_) => {
                self.forget(id);
                vec![]
            }
            _ => vec![],
        }
    }
}

struct Restart {
    prompt: PromptId,
    id: DownloadId,
    title: &'static str,
    what: String,
    then: &'static str,
    icon: RefCell<Option<Icon>>,
}
fn answer(p: PromptId, answer: Answer) {
    app().send(Command::Answer { prompt: p, answer });
}
impl Dialog for Restart {
    fn template(&self) -> Template {
        restart_template(self.title)
    }
    fn init(&self, w: Wnd) {
        w.set(
            11,
            &app()
                .download(self.id)
                .map(|i| i.file_name)
                .unwrap_or_default(),
        );
        w.set(12, &self.what);
        w.item(14)
            .show(app().download(self.id).is_some_and(|i| i.video.is_none()));
        w.set(13, self.then);
        let i = icon(Art::Alert, scale(32, w.dpi()));
        set_icon(w, 10, &i);
        self.icon.replace(Some(i));
        // Restarting discards data, so the safe button has the focus.
        w.post(
            windows_sys::Win32::UI::WindowsAndMessaging::WM_NEXTDLGCTL,
            w.item(IDCANCEL).0 as usize,
            1,
        );
    }
    fn command(&self, w: Wnd, id: i32, _: u32) {
        match id {
            IDOK => {
                answer(self.prompt, Answer::Restart);
                dialog::end(w, 1);
            }
            14 => {
                answer(self.prompt, Answer::Cancel);
                super::refresh::open(self.id);
                dialog::end(w, 0);
            }
            _ => {}
        }
    }
    fn cancel(&self, w: Wnd) {
        answer(self.prompt, Answer::Cancel);
        dialog::end(w, 0);
    }
}

struct Login {
    /// Set when the engine asked; None when a window of ours did.
    prompt: Option<(PromptId, DownloadId)>,
    host: String,
    realm: Option<String>,
    proxy: bool,
    out: RefCell<Option<(Credentials, bool)>>,
    icon: RefCell<Option<Icon>>,
}
impl Dialog for Login {
    fn template(&self) -> Template {
        let t = login_template();
        if self.prompt.is_some() {
            t.standalone()
        } else {
            t
        }
    }
    fn init(&self, w: Wnd) {
        let what = if self.proxy { "The proxy" } else { "The site" };
        w.set(
            11,
            &format!("{what} {} asks for a user name and password.", self.host),
        );
        w.set(
            12,
            &self
                .realm
                .as_ref()
                .map_or(String::new(), |r| format!("Area: {r}")),
        );
        let u = app().ui();
        let known = if self.proxy {
            u.proxy_user
        } else {
            u.logins
                .into_iter()
                .find(|l| l.host.eq_ignore_ascii_case(&self.host))
                .map(|l| l.user)
                .unwrap_or_default()
        };
        w.set(13, &known);
        let i = icon(Art::Key, scale(32, w.dpi()));
        set_icon(w, 10, &i);
        self.icon.replace(Some(i));
        if !known.is_empty() {
            w.post(
                windows_sys::Win32::UI::WindowsAndMessaging::WM_NEXTDLGCTL,
                w.item(14).0 as usize,
                1,
            );
        }
    }
    fn command(&self, w: Wnd, id: i32, _: u32) {
        if id != IDOK {
            return;
        }
        if let Some((at, t)) = login_problem(&w.get(13), &w.get(14)) {
            message_box(w, "Login needed", t, BoxKind::Error);
            return w.item(at.pick(13, 14)).focus();
        }
        let value = Credentials {
            user: w.get(13),
            password: Secret(w.get(14)),
        };
        let remember = w.checked(15);
        match self.prompt {
            Some((p, id)) => {
                if remember {
                    TRIAL.with_borrow_mut(|t| {
                        t.begin(Unproven {
                            id,
                            host: self.host.clone(),
                            proxy: self.proxy,
                            value: value.clone(),
                            origin: None,
                        })
                    });
                }
                // The engine stores it only once the server has accepted it.
                answer(p, Answer::Credentials { value, remember });
            }
            None => {
                self.out.replace(Some((value, remember)));
            }
        }
        dialog::end(w, 1);
    }
    fn cancel(&self, w: Wnd) {
        if let Some((p, _)) = self.prompt {
            answer(p, Answer::Cancel);
        }
        dialog::end(w, 0);
    }
}
/// Remembers the name for display; the engine keeps the password.
fn note_login(host: &str, user: &str, proxy: bool) {
    app().update_ui(|u| {
        if proxy {
            u.proxy_user = user.into();
        } else {
            u.remember_login(host, user);
        }
    });
}
/// Remembers a login that has worked for this address, and only for its kind of connection.
pub fn save_login(url: &str, c: &Credentials) {
    note_login(&urls::host(url), &c.user, false);
    store(urls::origin(url), c);
}
fn store(origin: String, c: &Credentials) {
    app().send(Command::SetSecret {
        slot: SecretSlot::Site { host: origin },
        value: Some(c.clone()),
    });
}
/// Remembers a site login once this download has received data with it.
pub fn save_when_proven(id: DownloadId, url: &str, value: Credentials) {
    TRIAL.with_borrow_mut(|t| {
        t.begin(Unproven {
            id,
            host: urls::host(url),
            proxy: false,
            value,
            origin: Some(urls::origin(url)),
        })
    });
}
/// Called for every reported state of a download.
pub fn status(id: DownloadId, s: &Status) {
    for u in TRIAL.with_borrow_mut(|t| t.status(id, s)) {
        note_login(&u.host, &u.value.user, u.proxy);
        if let Some(o) = u.origin {
            store(o, &u.value);
        }
    }
    if *s != Status::WaitingUser {
        // Its question, if any, has been settled.
        let old = PENDING.with_borrow_mut(|p| {
            let n = p.iter().position(|x| x.id == id);
            n.map(|n| p.remove(n))
        });
        if let Some(w) = old.and_then(|x| app().window(Key::Prompt(x.prompt))) {
            dialog::end(w, 0);
        }
    }
}
pub fn removed(id: DownloadId) {
    TRIAL.with_borrow_mut(|t| t.forget(id));
    PENDING.with_borrow_mut(|p| p.retain(|x| x.id != id));
}
/// A command for this download was refused. If that was our answer, the question still stands.
pub fn refused(id: DownloadId) {
    let waits = app()
        .download(id)
        .is_some_and(|i| i.status == Status::WaitingUser);
    let p = PENDING.with_borrow(|p| p.iter().find(|x| x.id == id).cloned());
    if let Some(p) = p.filter(|_| waits) {
        TRIAL.with_borrow_mut(|t| t.forget(id));
        if app().window(Key::Prompt(p.prompt)).is_none() {
            show(p, Show::Quiet);
        }
    }
}
/// Asks for a login on behalf of another window. Returns it and whether to keep it.
pub fn login(owner: Wnd, host: &str, realm: Option<String>) -> Option<(Credentials, bool)> {
    let d = Rc::new(Login {
        prompt: None,
        host: host.into(),
        realm,
        proxy: false,
        out: RefCell::default(),
        icon: RefCell::default(),
    });
    dialog::run(d.clone(), owner);
    d.out.take()
}

pub fn open(prompt: PromptId, id: DownloadId, kind: PromptKind) {
    if let PromptKind::AuthRequired { host, proxy, .. } = &kind {
        TRIAL.with_borrow_mut(|t| t.refused(id, host, *proxy));
    }
    let p = Pending { id, prompt, kind };
    PENDING.with_borrow_mut(|v| {
        v.retain(|x| x.id != id);
        v.push(p.clone());
    });
    show(p, Show::Quiet);
}
fn show(p: Pending, how: Show) {
    let Pending { id, prompt, kind } = p;
    let restart = |title, what, then| {
        Rc::new(Restart {
            prompt,
            id,
            title,
            what,
            then,
            icon: RefCell::default(),
        }) as Rc<dyn Dialog>
    };
    let d: Rc<dyn Dialog> = match kind {
        PromptKind::RemoteChanged {
            old_size,
            new_size,
            etag_changed,
            modified_changed,
        } => restart(
            "The file on the server has changed",
            changed_text(old_size, new_size, etag_changed, modified_changed),
            "The part already received no longer fits. Download the new version from the \
             beginning, or keep the received part and stop?",
        ),
        PromptKind::CannotResume => restart(
            "This download cannot be continued",
            "The server no longer lets downloads continue from the middle.".into(),
            "Download the file again from the beginning, or keep the received part and stop? \
             The server may allow it again later.",
        ),
        PromptKind::AuthRequired { host, realm, proxy } => Rc::new(Login {
            prompt: Some((prompt, id)),
            host,
            realm,
            proxy,
            out: RefCell::default(),
            icon: RefCell::default(),
        }),
    };
    app().show_window(Key::Prompt(prompt), how, move || d);
}
#[derive(Clone)]
struct Pending {
    id: DownloadId,
    prompt: PromptId,
    kind: PromptKind,
}
thread_local! {
    static PENDING: RefCell<Vec<Pending>> = const { RefCell::new(vec![]) };
    static TRIAL: RefCell<Trial> = const { RefCell::new(Trial(vec![])) };
}
/// Brings the open question for a download to the front.
pub fn show_for(id: DownloadId) -> bool {
    let p = PENDING.with_borrow(|p| p.iter().find(|x| x.id == id).cloned());
    let found = p.is_some();
    if let Some(p) = p {
        show(p, Show::Front);
    }
    found
}
fn changed_text(old: Option<u64>, new: Option<u64>, etag: bool, modified: bool) -> String {
    let mut v = vec![];
    if old != new {
        v.push(format!(
            "Size: {} before, {} now",
            format::size_opt(old),
            format::size_opt(new)
        ));
    }
    if modified {
        v.push("The server reports a newer date.".into());
    }
    if etag {
        v.push("The server reports a different version.".into());
    }
    if v.is_empty() {
        v.push("Its content is different.".into());
    }
    v.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    fn login(id: u64, host: &str, proxy: bool, user: &str) -> Unproven {
        Unproven {
            id: DownloadId(id),
            host: host.into(),
            proxy,
            value: Credentials {
                user: user.into(),
                password: Secret("p".into()),
            },
            origin: None,
        }
    }
    #[test]
    fn logins_the_engine_would_refuse() {
        let at = |u, p| login_problem(u, p).map(|x| x.0);
        assert_eq!(at("me@x", "a:b "), None);
        assert_eq!(at("me", ""), None);
        let long = "u".repeat(1025);
        for u in ["", "a:b", "a\nb", &long] {
            assert_eq!(at(u, "p"), Some(LoginField::User), "{u}");
        }
        assert_eq!(at("me", "a\tb"), Some(LoginField::Password));
    }
    #[test]
    fn logins_are_kept_only_once_they_worked() {
        let (mut t, a, b) = (Trial::default(), DownloadId(1), DownloadId(2));
        t.begin(login(1, "a.test", false, "wrong"));
        assert!(t.status(a, &Status::Connecting).is_empty());
        t.refused(a, "a.test", false);
        assert!(t.status(a, &Status::Downloading).is_empty());

        // The proxy let us through and then the site asked: both count when data comes.
        t.begin(login(1, "proxy", true, "p"));
        t.refused(a, "a.test", false);
        t.begin(login(1, "a.test", false, "typo"));
        t.begin(login(1, "a.test", false, "me"));
        assert!(t.status(b, &Status::Complete).is_empty());
        let v = t.status(a, &Status::Downloading);
        assert_eq!(
            v,
            [
                login(1, "proxy", true, "p"),
                login(1, "a.test", false, "me")
            ]
        );
        assert!(t.status(a, &Status::Complete).is_empty());

        t.begin(login(2, "a.test", false, "me"));
        t.status(b, &Status::Failed(EngineError::AuthRequired));
        assert!(t.0.is_empty());
    }
    #[test]
    fn change_description() {
        let t = super::changed_text(Some(1024), None, true, false);
        assert_eq!(
            t,
            "Size: 1.00 KB before, Unknown now\nThe server reports a different version."
        );
    }
}
