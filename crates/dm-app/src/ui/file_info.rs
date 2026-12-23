//! "New download": what the server reported, where to save, and start now or later.
use super::browser::{Hint, Token};
use super::handed::Handed;
use super::{set_icon, small, IDCANCEL, IDOK};
use crate::app::{app, Reply};
use crate::settings::Duplicate;
use crate::win32::dialog::{self, Dialog, Show};
use crate::win32::gdi::Icon;
use crate::win32::template::Template;
use crate::win32::*;
use crate::{format, urls};
use dm_api::*;
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const URL: i32 = 10;
const CATEGORY: i32 = 11;
const SAVE_AS: i32 = 12;
const BROWSE: i32 = 13;
const REMEMBER: i32 = 14;
const NOTE: i32 = 15;
const ICON: i32 = 16;
const SIZE: i32 = 17;
const RESUMABLE: i32 = 18;
const STATUS: i32 = 19;
const RETRY: i32 = 20;
const LATER: i32 = 21;

const NAME: i32 = 22;
const TITLE: &str = "New download";

pub fn template() -> Template {
    Template::new(TITLE, 340, 206)
        .icon(ICON, (14, 11, 32, 30))
        .value(NAME, (54, 13, 272, 11))
        .value(SIZE, (54, 27, 84, 9))
        .value(RESUMABLE, (142, 27, 184, 9))
        .label(-1, "&Save as", (14, 48, 100, 9))
        .edit(SAVE_AS, 0, (14, 58, 252, 14))
        .button(BROWSE, "&Browse...", (272, 58, 54, 14))
        .label(-1, "Ca&tegory", (14, 78, 100, 9))
        .combo(CATEGORY, (14, 88, 102, 14))
        .label(-1, "&Description", (124, 78, 100, 9))
        .edit(NOTE, 0, (124, 88, 202, 14))
        .check(REMEMBER, "", (14, 108, 312, 10))
        .label(-1, "&Address", (14, 126, 100, 9))
        .edit(URL, ES_READONLY as u32, (14, 136, 312, 14))
        .para(STATUS, (14, 156, 252, 18))
        .button(RETRY, "Tr&y again", (272, 157, 54, 14))
        .hidden()
        .button(LATER, "Download &later", (14, 180, 78, 16))
        .default(IDOK, "D&ownload now", (190, 180, 78, 16))
        .button(IDCANCEL, "Cancel", (272, 180, 54, 16))
        .standalone()
}
fn dress(w: Wnd) {
    use crate::win32::theme::{tone, Tone};
    tone(w, NAME, Tone::Title);
    tone(w, SIZE, Tone::Muted);
    tone(w, RESUMABLE, Tone::Muted);
}

/// What Start or Later was pressed for.
struct Order {
    item: AddDownload,
    /// Queue to start afterwards.
    then: Option<QueueId>,
    remember: bool,
}
impl Order {
    /// The same download, with the user's answer about the file that is in its way. The answer
    /// holds for the folder and name in the question and for nothing else.
    fn retry(self, e: small::Existing) -> Option<Order> {
        let on_existing = match e {
            small::Existing::Number => OnExisting::AutoRename,
            small::Existing::Replace => OnExisting::Overwrite,
            small::Existing::Rename => return None,
        };
        Some(Order {
            item: AddDownload {
                on_existing,
                ..self.item
            },
            ..self
        })
    }
}

#[derive(Default)]
struct FileInfo {
    /// Without the login.
    ask: RequestSpec,
    hint: Hint,
    _count: Option<Token>,
    /// Given up as soon as the engine has it.
    handed: RefCell<Option<Handed>>,
    login: RefCell<Option<Credentials>>,
    /// To be remembered as soon as the server has accepted it.
    keep: RefCell<Option<Credentials>>,
    probe: Cell<Option<RequestId>>,
    /// The user has pressed Start or Later: what they saw then is what gets added, so nothing
    /// may change the fields any more.
    adding: Cell<bool>,
    /// The question to the server was dropped for that reason.
    unanswered: Cell<bool>,
    /// The user typed a path, so the server's answer must not replace it.
    edited: Cell<bool>,
    setting: Cell<bool>,
    icon: RefCell<Option<Icon>>,
    me: RefCell<std::rc::Weak<FileInfo>>,
}
impl FileInfo {
    fn probe(&self, w: Wnd) {
        w.item(RETRY).show(false);
        w.set(STATUS, "Asking the server about the file...");
        w.set(SIZE, "");
        let me = self.me.borrow().clone();
        let request = self.request();
        let id = app().request(
            |req| Command::Probe { req, request },
            Box::new(move |r| {
                if let (Some(d), Reply::Probe(r)) = (me.upgrade(), r) {
                    d.probed(w, r);
                }
            }),
        );
        self.probe.set(Some(id));
    }
    /// Freezes the window for adding.
    fn hold(&self, w: Wnd) {
        self.adding.set(true);
        self.enable(w, false);
        if let Some(p) = self.probe.take() {
            app().cancel_probe(p);
            self.unanswered.set(true);
        }
    }
    /// Nothing was added, so the window is in use again.
    fn release(&self, w: Wnd) {
        if !w.exists() {
            return;
        }
        self.adding.set(false);
        self.enable(w, true);
        w.set(STATUS, "");
        // The user has seen and used this path; the server's name must not replace it now.
        self.edited.set(true);
        if self.unanswered.replace(false) {
            self.probe(w);
        }
    }
    fn request(&self) -> RequestSpec {
        RequestSpec {
            credentials: self.login.borrow().clone(),
            ..self.ask.clone()
        }
    }
    fn probed(&self, w: Wnd, r: Result<ProbeInfo, EngineError>) {
        self.probe.set(None);
        if !w.exists() || self.adding.get() {
            return;
        }
        let keep = self.keep.take();
        match r {
            Ok(p) => {
                if let Some(c) = keep {
                    super::prompts::save_login(&self.ask.url, &c);
                }
                // Another file than the browser was offered, such as a login page?
                let other = p.size.zip(self.hint.size).filter(|(a, b)| a != b);
                w.set(
                    STATUS,
                    &other.map_or(String::new(), |(_, b)| {
                        format!("The browser reported another size: {}.", format::size(b))
                    }),
                );
                w.set(SIZE, &p.size.map_or("Size unknown".into(), format::size));
                w.set(
                    RESUMABLE,
                    if p.resumable {
                        ""
                    } else {
                        "Cannot be paused and continued"
                    },
                );
                if !self.edited.get() {
                    let name = self.hint.better_than(&p);
                    if name == p.file_name {
                        self.set_category(w, p.category);
                        self.set_path(w, &p.suggested_dir.join(name));
                    } else {
                        self.suggest(w, &name);
                    }
                }
            }
            Err(e) => {
                w.set(SIZE, "Size unknown");
                w.set(STATUS, &format::sentence(&format::error(&e)));
                w.item(RETRY).show(true);
                w.set(
                    RETRY,
                    if e == EngineError::AuthRequired {
                        "Log &in..."
                    } else {
                        "Tr&y again"
                    },
                );
            }
        }
    }
    fn category(&self, w: Wnd) -> Category {
        w.combo_sel(CATEGORY)
            .and_then(|n| format::CATEGORIES.get(n).copied())
            .unwrap_or(Category::General)
    }
    fn set_category(&self, w: Wnd, c: Category) {
        let n = format::CATEGORIES.iter().position(|x| *x == c).unwrap_or(0);
        w.item(CATEGORY).send(CB_SETCURSEL, n, 0);
        w.set(
            REMEMBER,
            &format!(
                "&Remember this folder for the category \"{}\"",
                format::category(c)
            ),
        );
    }
    fn set_path(&self, w: Wnd, p: &Path) {
        self.setting.set(true);
        w.set(SAVE_AS, &p.display().to_string());
        self.setting.set(false);
        self.show_icon(w);
    }
    /// Category and folder that go with a name.
    fn suggest(&self, w: Wnd, name: &str) {
        let s = app().settings();
        let c = urls::category_of(name, &s.categories);
        self.set_category(w, c);
        self.set_path(w, &dir_for(&s, c).join(name));
    }
    fn show_icon(&self, w: Wnd) {
        let name = PathBuf::from(w.get(SAVE_AS));
        let name = name.file_name().unwrap_or_default().to_string_lossy();
        w.set(NAME, &name);
        let e = urls::extension(&name);
        let i = shell::type_icon(&format!("x.{e}"), true);
        set_icon(w, ICON, &i);
        self.icon.replace(Some(i));
    }
    /// Folder and file name, or what is wrong with them.
    fn target(&self, w: Wnd) -> Result<(PathBuf, String), &'static str> {
        target_of(&w.get(SAVE_AS))
    }
    /// Everything the user has chosen, as it stands now.
    fn item(&self, w: Wnd) -> Result<AddDownload, &'static str> {
        let (dir, file_name) = self.target(w)?;
        Ok(AddDownload {
            request: self.request(),
            dir,
            file_name,
            category: self.category(w),
            description: w.get(NOTE).trim().into(),
            start: StartMode::Now,
            on_existing: OnExisting::Fail,
            max_connections: None,
            speed_limit: None,
        })
    }
    fn order(&self, w: Wnd) -> Option<Order> {
        match self.item(w) {
            Ok(item) => Some(Order {
                item,
                then: None,
                remember: w.checked(REMEMBER),
            }),
            Err(p) => {
                message_box(w, TITLE, p, BoxKind::Error);
                w.item(SAVE_AS).focus();
                None
            }
        }
    }
    fn sent(&self, r: Option<RequestId>) {
        if let Some(h) = &*self.handed.borrow() {
            h.sent(r);
        }
    }
    fn submit(&self, w: Wnd, o: Order) {
        w.set(STATUS, "Adding the download...");
        let item = o.item.clone();
        let me = self.me.borrow().clone();
        let req = app().request(
            |req| Command::Add { req, item },
            Box::new(move |r| {
                let (Some(d), Reply::Add(r)) = (me.upgrade(), r) else {
                    return;
                };
                match r {
                    Ok(id) => {
                        d.handed.take();
                        if o.remember {
                            remember_dir(o.item.category, &o.item.dir);
                        }
                        if let Some(c) = d.keep.take() {
                            super::prompts::save_when_proven(id, &d.ask.url, c);
                        }
                        // First, because only the program in front may open a window in front,
                        // and with the main window hidden that ends with this one.
                        added(id, o.item.start, o.then);
                        dialog::end(w, 1);
                    }
                    Err(e) => {
                        d.sent(None);
                        d.add_failed(w, e, o)
                    }
                }
            }),
        );
        self.sent(Some(req));
    }
    fn add_failed(&self, w: Wnd, e: EngineError, o: Order) {
        w.set(STATUS, "");
        if e != EngineError::FileExists {
            let t = format!(
                "The download was not added.\n\n{}",
                format::sentence(&format::error(&e))
            );
            message_box(w, TITLE, &t, BoxKind::Error);
            return self.release(w);
        }
        let choice = small::exists(w, &o.item.dir.join(&o.item.file_name));
        if let Some(o) = choice.and_then(|c| o.retry(c)) {
            return self.submit(w, o);
        }
        self.release(w);
        if choice == Some(small::Existing::Rename) && w.exists() {
            w.item(SAVE_AS).focus();
            w.select_all(SAVE_AS);
        }
    }
    fn enable(&self, w: Wnd, on: bool) {
        for id in [
            IDOK, LATER, SAVE_AS, BROWSE, CATEGORY, NOTE, REMEMBER, RETRY,
        ] {
            w.item(id).enable(on);
        }
    }
}
impl Dialog for FileInfo {
    fn template(&self) -> Template {
        template()
    }
    fn init(&self, w: Wnd) {
        dress(w);
        w.set(URL, &self.ask.url);
        w.combo_fill(CATEGORY, &format::CATEGORIES.map(format::category), 0);
        let guess = || urls::guess_name(&self.ask.url);
        self.suggest(w, &self.hint.name.clone().unwrap_or_else(guess));
        if let Some(h) = &*self.handed.borrow() {
            let me = self.me.borrow().clone();
            h.follow(move || me.upgrade().filter(|_| w.exists())?.item(w).ok());
        }
        self.probe(w);
        w.post(WM_NEXTDLGCTL, w.item(IDOK).0 as usize, 1);
    }
    fn command(&self, w: Wnd, id: i32, code: u32) {
        if self.adding.get() {
            return;
        }
        match id {
            SAVE_AS if code == EN_CHANGE && !self.setting.get() => self.edited.set(true),
            SAVE_AS if code == EN_KILLFOCUS => self.show_icon(w),
            CATEGORY if code == CBN_SELCHANGE => {
                let c = self.category(w);
                self.set_category(w, c);
                let old = PathBuf::from(w.get(SAVE_AS));
                let name = old.file_name().map(|n| n.to_owned()).unwrap_or_default();
                self.set_path(w, &dir_for(&app().settings(), c).join(name));
                self.edited.set(true);
            }
            BROWSE => {
                let p = PathBuf::from(w.get(SAVE_AS));
                if let Some(p) = shell::pick_save(w, "Save as", &p, "All files|*.*|") {
                    self.set_path(w, &p);
                    self.edited.set(true);
                }
            }
            RETRY => {
                if w.get(RETRY).starts_with("Log") {
                    let host = urls::host(&self.ask.url);
                    let Some((c, keep)) = super::prompts::login(w, &host, None) else {
                        return;
                    };
                    self.keep.replace(keep.then(|| c.clone()));
                    self.login.replace(Some(c));
                }
                self.probe(w);
            }
            IDOK => {
                if let Some(o) = self.order(w) {
                    self.hold(w);
                    self.submit(w, o);
                }
            }
            LATER => {
                let Some(mut o) = self.order(w) else { return };
                self.hold(w);
                match small::later(w) {
                    Some((mode, then)) => {
                        (o.item.start, o.then) = (mode, then);
                        self.submit(w, o);
                    }
                    None => self.release(w),
                }
            }
            _ => {}
        }
    }
    fn destroyed(&self) {
        // Closed by the user: decided.
        self.handed.take();
        if let Some(p) = self.probe.take() {
            app().cancel_probe(p);
        }
    }
}

/// Folder and file name in a typed path, or what is wrong with them.
pub fn target_of(text: &str) -> Result<(PathBuf, String), &'static str> {
    let text = text.trim();
    let name = text.rsplit(['\\', '/']).next().unwrap_or("").to_owned();
    let dir = Path::new(text).parent().unwrap_or(Path::new(""));
    match urls::name_problem(&name) {
        Some(p) => Err(p),
        None if !dir.is_absolute() => Err("Enter a full path, such as C:\\Downloads\\file.zip."),
        None => Ok((dir.to_path_buf(), name)),
    }
}
pub fn dir_for(s: &Settings, c: Category) -> PathBuf {
    let find = |c| {
        s.categories
            .iter()
            .find(|r| r.category == c)
            .map(|r| r.dir.clone())
    };
    find(c)
        .or_else(|| find(Category::General))
        .unwrap_or_default()
}
fn remember_dir(c: Category, dir: &Path) {
    let mut s = app().settings();
    match s.categories.iter_mut().find(|r| r.category == c) {
        Some(r) if r.dir == dir => return,
        Some(r) => r.dir = dir.into(),
        None => s.categories.push(CategoryRule {
            category: c,
            extensions: vec![],
            dir: dir.into(),
        }),
    }
    app().set_settings(s);
}
/// After a successful add: show progress, or start the chosen queue.
pub fn added(id: DownloadId, start: StartMode, then: Option<QueueId>) {
    let a = app();
    if start == StartMode::Now && a.ui().show_progress {
        super::progress::open(id);
    }
    if let Some(q) = then {
        a.send(Command::StartQueue(q));
    }
}

/// Things to deal with one at a time, in order, and only while nothing else is being asked.
struct Line<T>(VecDeque<T>);
impl<T> Line<T> {
    fn next(&mut self, blocked: bool) -> Option<T> {
        if blocked {
            None
        } else {
            self.0.pop_front()
        }
    }
}
type Waiting = (RequestSpec, Hint, Show, Option<Handed>);
thread_local! {
    /// Addresses already in the list, waiting until the user can be asked about them.
    static WAITING: RefCell<Line<Waiting>> = const { RefCell::new(Line(VecDeque::new())) };
}
/// Called regularly.
pub fn ask_waiting() {
    let next = WAITING.with_borrow_mut(|q| q.next(blocked() || app().quitting.get()));
    if let Some((request, hint, how, handed)) = next {
        add_request(request, hint, how, handed);
    }
}
pub fn waiting() -> usize {
    WAITING.with_borrow(|q| q.0.len())
}

pub fn add(url: &str, login: Option<Credentials>, how: Show) {
    let request = RequestSpec {
        url: url.into(),
        credentials: login,
        ..Default::default()
    };
    add_request(request, Hint::default(), how, None);
}
/// Entry point for every single address. `Guarded` means it came from another program, and then
/// the window is always shown so nothing starts without the user seeing it.
pub fn add_request(mut request: RequestSpec, hint: Hint, how: Show, handed: Option<Handed>) {
    if urls::video_page(&request.url).is_some() {
        // Saving the web page would be no use, and nobody has cancelled a download of it.
        return super::video::open_url(&request.url, how);
    }
    let a = app();
    let outside = how == Show::Guarded;
    let (url, inside) = urls::split_login(&request.url);
    request.url = url;
    request.credentials = request.credentials.or(inside);
    let twin = a.with_list(|d, _| d.values().find(|i| i.url == request.url).cloned());
    if let Some(i) = twin {
        let show = match a.ui().duplicate {
            Duplicate::AddNumbered => false,
            Duplicate::ShowExisting => true,
            Duplicate::Ask if blocked() => {
                WAITING.with_borrow_mut(|q| q.0.push_back((request, hint, how, handed)));
                if outside {
                    // Bring up what has to be answered first.
                    super::main_window::show_question();
                }
                return;
            }
            Duplicate::Ask => {
                let Some((show, always)) = small::duplicate(a.main.get(), &i, how) else {
                    return;
                };
                if always {
                    let d = if show {
                        Duplicate::ShowExisting
                    } else {
                        Duplicate::AddNumbered
                    };
                    a.update_ui(|u| u.duplicate = d);
                }
                show
            }
        };
        if show {
            if crate::model::is_active(&i.status) {
                super::progress::open_as(i.id, how);
            } else {
                super::properties::open_as(i.id, how);
            }
            return;
        }
    }
    if a.ui().show_file_info || outside {
        show_info(request, hint, how, handed);
    } else {
        start_directly(request);
    }
}
fn show_info(mut ask: RequestSpec, hint: Hint, how: Show, handed: Option<Handed>) {
    let login = ask.credentials.take();
    let d = Rc::new(FileInfo {
        ask,
        hint,
        _count: (how == Show::Guarded).then(Token::new),
        handed: RefCell::new(handed),
        login: RefCell::new(login),
        ..Default::default()
    });
    d.me.replace(Rc::downgrade(&d));
    dialog::open(d, app().main.get(), how);
}
/// The user switched the info window off: ask the server for the name, then start.
fn start_directly(request: RequestSpec) {
    let r = request.clone();
    let done = move |p: Reply| {
        let Reply::Probe(p) = p else { return };
        let p = match p {
            Ok(p) => p,
            // That window says what is wrong and has the button for logging in.
            Err(EngineError::AuthRequired) => {
                return show_info(r, Hint::default(), Show::Front, None)
            }
            Err(e) => {
                return small::news(
                    "The download could not start",
                    &format!("{}\n\n{}", r.url, format::sentence(&format::error(&e))),
                )
            }
        };
        let item = AddDownload {
            request: r,
            dir: p.suggested_dir,
            file_name: p.file_name,
            category: p.category,
            description: String::new(),
            start: StartMode::Now,
            on_existing: OnExisting::AutoRename,
            max_connections: None,
            speed_limit: None,
        };
        app().request(
            |req| Command::Add { req, item },
            Box::new(|r| match r {
                Reply::Add(Ok(id)) => added(id, StartMode::Now, None),
                Reply::Add(Err(e)) => small::news(
                    "The download was not added",
                    &format::sentence(&format::error(&e)),
                ),
                _ => {}
            }),
        );
    };
    app().request(|req| Command::Probe { req, request }, Box::new(done));
}

#[cfg(test)]
mod tests {
    use super::*;
    fn order() -> Order {
        Order {
            item: AddDownload {
                request: RequestSpec {
                    url: "http://a.test/a.bin".into(),
                    referer: None,
                    credentials: None,
                    cookies: vec![],
                    user_agent: None,
                },
                dir: "C:\\x".into(),
                file_name: "a.bin".into(),
                category: Category::General,
                description: String::new(),
                start: StartMode::Later,
                on_existing: OnExisting::Fail,
                max_connections: None,
                speed_limit: None,
            },
            then: None,
            remember: false,
        }
    }
    #[test]
    fn replace_is_for_the_file_in_the_question() {
        let o = order().retry(small::Existing::Replace).unwrap();
        assert_eq!(
            o.item.dir.join(&o.item.file_name),
            Path::new("C:\\x\\a.bin")
        );
        assert_eq!(o.item.on_existing, OnExisting::Overwrite);
        assert_eq!(o.item.start, StartMode::Later);
        let o = order().retry(small::Existing::Number).unwrap();
        assert_eq!(o.item.on_existing, OnExisting::AutoRename);
        assert!(order().retry(small::Existing::Rename).is_none());
    }
    #[test]
    fn questions_wait_their_turn() {
        let mut l = Line(VecDeque::new());
        l.0.extend([1, 2, 3]);
        assert_eq!(l.next(true), None);
        assert_eq!(l.next(false), Some(1));
        // The first question is open now.
        assert_eq!(l.next(true), None);
        assert_eq!((l.next(false), l.next(false)), (Some(2), Some(3)));
        assert_eq!(l.next(false), None);
    }
}
