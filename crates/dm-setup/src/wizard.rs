//! The windows of setup and uninstaller: one dialog whose controls belong to pages.
//!
//! Positions are dialog units, turned into pixels here rather than by Windows, so that the
//! window follows the monitor's scale and tests can draw it at any scale.
use crate::install::{self, Choices};
use crate::payload::Payload;
use crate::places::{Browser, Places};
use crate::win::{from_wide, wide};
use crate::*;
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::ptr::{null, null_mut};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use windows_sys::Win32::Foundation::SIZE as Size;
use windows_sys::Win32::Foundation::{HWND, LPARAM, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::SystemServices::*;
use windows_sys::Win32::UI::Controls::*;
use windows_sys::Win32::UI::HiDpi::*;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

pub fn message(title: &str, text: &str) {
    let f = MB_OK | MB_ICONINFORMATION | MB_SETFOREGROUND;
    unsafe { MessageBoxW(null_mut(), wide(text).as_ptr(), wide(title).as_ptr(), f) };
}
pub fn start_app(p: &Places, dir: &Path, log: &Log) {
    let exe = dir.join(APP_EXE);
    log.line(format!("starting {}", exe.display()));
    if p.test.is_none() {
        if let Err(e) = std::process::Command::new(&exe).current_dir(dir).spawn() {
            log.line(format!("it did not start: {e}"));
        }
    }
}
fn show_guide(p: &Places, dir: &Path, log: &Log) {
    let f = dir.join(GUIDE);
    log.line(format!("opening {}", f.display()));
    if p.test.is_none() && !shell::open(&f) {
        log.line("no program opens it");
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Page {
    Start,
    Work,
    Done,
    Failed,
}
mod id {
    pub const HEADING: i32 = 90;
    pub const ICON: i32 = 91;
    pub const FOLDER: i32 = 100;
    pub const BROWSE: i32 = 101;
    pub const HINT: i32 = 102;
    pub const DESKTOP: i32 = 103;
    pub const START_MENU: i32 = 104;
    pub const LOGIN: i32 = 105;
    /// Plus the position in `Browser::OFFERED`.
    pub const BROWSER: i32 = 110;
    pub const DATA: i32 = 120;
    pub const STATUS: i32 = 130;
    pub const BAR: i32 = 131;
    pub const TEXT: i32 = 140;
    pub const RUN: i32 = 141;
    pub const GUIDE: i32 = 142;
    pub const ERROR: i32 = 150;
    pub const OK: i32 = 1;
    pub const CANCEL: i32 = 2;
}
const WM_PROGRESS: u32 = WM_APP + 1;
const WM_FINISHED: u32 = WM_APP + 2;
/// Dialog units.
const SIZE: (i32, i32) = (290, 206);

type R = (i32, i32, i32, i32);
struct Ctl {
    id: i32,
    /// None = on every page.
    page: Option<Page>,
    class: &'static str,
    text: String,
    style: u32,
    r: R,
}
const TAB: u32 = WS_TABSTOP;
fn ctl(page: Option<Page>, id: i32, class: &'static str, text: &str, style: u32, r: R) -> Ctl {
    let text = text.into();
    Ctl {
        id,
        page,
        class,
        text,
        style,
        r,
    }
}
fn label(page: Page, id: i32, text: &str, r: R) -> Ctl {
    ctl(Some(page), id, "Static", text, SS_LEFT, r)
}
/// Text put in while running, which may hold a path: `&` is not a mnemonic there.
fn para(page: Page, id: i32, text: &str, r: R) -> Ctl {
    let style = SS_LEFT | SS_NOPREFIX | SS_EDITCONTROL;
    ctl(Some(page), id, "Static", text, style, r)
}
fn check(page: Page, id: i32, text: &str, r: R) -> Ctl {
    let style = BS_AUTOCHECKBOX as u32 | TAB;
    ctl(Some(page), id, "Button", text, style, r)
}
fn button(page: Option<Page>, id: i32, text: &str, r: R) -> Ctl {
    ctl(page, id, "Button", text, BS_PUSHBUTTON as u32 | TAB, r)
}
fn frame(mut middle: Vec<Ctl>) -> Vec<Ctl> {
    let mut v = vec![
        ctl(
            None,
            id::ICON,
            "Static",
            "",
            SS_ICON | SS_CENTERIMAGE,
            (10, 7, 22, 20),
        ),
        ctl(
            None,
            id::HEADING,
            "Static",
            "",
            SS_LEFT | SS_NOPREFIX,
            (38, 13, 242, 10),
        ),
        ctl(None, -1, "Static", "", SS_ETCHEDHORZ, (10, 32, 270, 1)),
    ];
    v.append(&mut middle);
    v.extend([
        label(Page::Work, id::STATUS, "", (10, 62, 270, 10)),
        ctl(
            Some(Page::Work),
            id::BAR,
            PROGRESS,
            "",
            PBS_SMOOTH,
            (10, 76, 270, 10),
        ),
        para(Page::Failed, id::ERROR, "", (10, 42, 270, 130)),
        button(None, id::OK, "", (172, 185, 52, 14)),
        button(None, id::CANCEL, "", (228, 185, 52, 14)),
    ]);
    v
}
const PROGRESS: &str = "msctls_progress32";

struct Report {
    window: isize,
    stop: AtomicBool,
    /// While waiting for Tidepull to close, Cancel goes back; later it is too late.
    may_stop: AtomicBool,
}
impl Report {
    fn post(&self, msg: u32, w: usize) {
        unsafe { PostMessageW(self.window as HWND, msg, w, 0) };
    }
    fn wait_for_app(&self, dir: &Path, log: &Log) -> Res<()> {
        let day = Duration::from_secs(24 * 3600);
        app::close(dir, day, log, &|| !self.stop.load(Ordering::SeqCst))
            .map_err(|_| Fail::new(code::CANCELLED, ""))?;
        self.may_stop.store(false, Ordering::SeqCst);
        self.post(WM_PROGRESS, 0);
        Ok(())
    }
}
type Job = Box<dyn FnOnce(&Report) -> Res<String> + Send>;

/// What setup and uninstaller do differently.
trait Task {
    fn title(&self) -> &'static str;
    fn heading(&self, p: Page) -> String;
    fn controls(&self) -> Vec<Ctl>;
    fn init(&self, u: &Ui);
    /// The caption of the main button on the first page, and what the work is called.
    fn verb(&self) -> (&'static str, &'static str);
    /// Checks the first page. None = something has to be changed there.
    fn start(&self, u: &Ui) -> Option<(PathBuf, Job)>;
    fn done(&self, u: &Ui);
    fn closed(&self, _u: &Ui) {}
}

struct Ui {
    h: Cell<HWND>,
    page: Cell<Page>,
    dpi: Cell<u32>,
    fixed_dpi: Option<u32>,
    font: Cell<HFONT>,
    /// Where the two buttons at the bottom belong.
    buttons: Cell<((i32, i32), (i32, i32))>,
    controls: Vec<Ctl>,
    task: Box<dyn Task>,
    report: RefCell<Option<Arc<Report>>>,
    result: RefCell<Option<std::sync::mpsc::Receiver<Res<String>>>>,
    outcome: RefCell<Res<()>>,
}
thread_local! {
    static UI: RefCell<Option<Rc<Ui>>> = const { RefCell::new(None) };
}

impl Ui {
    fn item(&self, id: i32) -> HWND {
        unsafe { GetDlgItem(self.h.get(), id) }
    }
    fn send(&self, id: i32, msg: u32, w: usize, l: isize) -> isize {
        unsafe { SendMessageW(self.item(id), msg, w, l) }
    }
    fn set(&self, id: i32, s: &str) {
        unsafe { SetWindowTextW(self.item(id), wide(s).as_ptr()) };
    }
    fn get(&self, id: i32) -> String {
        let mut b = vec![0u16; 1024];
        unsafe { GetWindowTextW(self.item(id), b.as_mut_ptr(), b.len() as i32) };
        from_wide(&b)
    }
    fn tick(&self, id: i32, on: bool) {
        self.send(id, BM_SETCHECK, on as usize, 0);
    }
    fn ticked(&self, id: i32) -> bool {
        self.send(id, BM_GETCHECK, 0, 0) == 1
    }
    fn enable(&self, id: i32, on: bool) {
        unsafe { EnableWindow(self.item(id), on as i32) };
    }
    fn focus(&self, id: i32) {
        self.send_dialog(WM_NEXTDLGCTL, self.item(id) as usize, 1);
    }
    fn send_dialog(&self, msg: u32, w: usize, l: isize) {
        unsafe { SendMessageW(self.h.get(), msg, w, l) };
    }
    fn ask(&self, text: &str, flags: u32) -> bool {
        let title = wide(self.task.title());
        let r = unsafe { MessageBoxW(self.h.get(), wide(text).as_ptr(), title.as_ptr(), flags) };
        r == IDOK
    }

    fn create(&self) {
        for c in &self.controls {
            let ex = if c.class == "Edit" {
                WS_EX_CLIENTEDGE
            } else {
                0
            };
            let shown = if c.page.is_none() { WS_VISIBLE } else { 0 };
            unsafe {
                CreateWindowExW(
                    ex,
                    wide(c.class).as_ptr(),
                    wide(&c.text).as_ptr(),
                    c.style | WS_CHILD | shown,
                    0,
                    0,
                    0,
                    0,
                    self.h.get(),
                    c.id as isize as HMENU,
                    GetModuleHandleW(null()),
                    null(),
                )
            };
        }
    }
    /// Sizes everything for the current scale; `at` is where the window goes.
    fn arrange(&self, at: Option<(i32, i32)>) {
        let h = self.h.get();
        let dpi = self.dpi.get();
        unsafe {
            let mut m: NONCLIENTMETRICSW = std::mem::zeroed();
            m.cbSize = size_of::<NONCLIENTMETRICSW>() as u32;
            let p = &mut m as *mut _ as *mut _;
            SystemParametersInfoForDpi(SPI_GETNONCLIENTMETRICS, m.cbSize, p, 0, dpi);
            let old = self.font.replace(CreateFontIndirectW(&m.lfMessageFont));
            let font = self.font.get();
            SendMessageW(h, WM_SETFONT, font as usize, 0);

            // The size of a dialog unit follows from the font, as Windows defines it.
            let dc = GetDC(h);
            let before = SelectObject(dc, font);
            let s = wide("ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz");
            let mut z = Size { cx: 0, cy: 0 };
            GetTextExtentPoint32W(dc, s.as_ptr(), 52, &mut z);
            SelectObject(dc, before);
            ReleaseDC(h, dc);
            let (bx, by) = ((z.cx / 26 + 1) / 2, z.cy);
            let px = |r: R| (r.0 * bx / 4, r.1 * by / 8, r.2 * bx / 4, r.3 * by / 8);

            for (i, c) in self.controls.iter().enumerate() {
                let (x, y, w, ht) = px(c.r);
                let k = self.nth(i);
                SendMessageW(k, WM_SETFONT, font as usize, 1);
                SetWindowPos(
                    k,
                    null_mut(),
                    x,
                    y,
                    w,
                    ht.max(2),
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
            let at_of = |id| {
                let c = self.controls.iter().find(|c| c.id == id);
                c.map_or((0, 0), |c| (px(c.r).0, px(c.r).1))
            };
            self.buttons.set((at_of(id::OK), at_of(id::CANCEL)));
            self.place_ok();
            let (_, _, cw, ch) = px((0, 0, SIZE.0, SIZE.1));
            let mut r = RECT {
                left: 0,
                top: 0,
                right: cw,
                bottom: ch,
            };
            let style = GetWindowLongW(h, GWL_STYLE) as u32;
            let ex = GetWindowLongW(h, GWL_EXSTYLE) as u32;
            // The frame is drawn by Windows, at the true scale.
            AdjustWindowRectExForDpi(&mut r, style, 0, ex, GetDpiForWindow(h));
            let (w, ht) = (r.right - r.left, r.bottom - r.top);
            let (x, y) = at.unwrap_or_else(|| {
                let mut a: RECT = std::mem::zeroed();
                SystemParametersInfoW(SPI_GETWORKAREA, 0, &mut a as *mut _ as *mut _, 0);
                let mid = |a: i32, b: i32, n: i32| a + ((b - a - n) / 2).max(0);
                (mid(a.left, a.right, w), mid(a.top, a.bottom, ht))
            });
            SetWindowPos(h, null_mut(), x, y, w, ht, SWP_NOZORDER | SWP_NOACTIVATE);

            let icon = |n: u32| {
                let n = (n * dpi / 96) as i32;
                let one = std::ptr::without_provenance(1);
                let h = LoadImageW(GetModuleHandleW(null()), one, IMAGE_ICON, n, n, 0);
                match h.is_null() {
                    true => LoadIconW(null_mut(), IDI_APPLICATION),
                    false => h as HICON,
                }
            };
            let old_icon = self.send(id::ICON, STM_SETICON, icon(32) as usize, 0);
            let old_big = SendMessageW(h, WM_SETICON, ICON_BIG as usize, icon(32) as isize);
            let old_small = SendMessageW(h, WM_SETICON, ICON_SMALL as usize, icon(16) as isize);
            for i in [old_icon, old_big, old_small] {
                DestroyIcon(i as HICON);
            }
            DeleteObject(old);
            InvalidateRect(h, null(), 1);
        }
    }
    /// A button that is alone stands at the edge of the window.
    fn place_ok(&self) {
        let (ok, cancel) = self.buttons.get();
        let at = if self.page.get() == Page::Done {
            cancel
        } else {
            ok
        };
        let how = SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOSIZE;
        unsafe { SetWindowPos(self.item(id::OK), null_mut(), at.0, at.1, 0, 0, how) };
    }
    /// Children are in the order they were made.
    fn nth(&self, i: usize) -> HWND {
        unsafe {
            let first = GetWindow(self.h.get(), GW_CHILD);
            (0..i).fold(first, |k, _| GetWindow(k, GW_HWNDNEXT))
        }
    }
    fn show(&self, p: Page) {
        self.page.set(p);
        for (i, c) in self.controls.iter().enumerate() {
            if let Some(q) = c.page {
                unsafe { ShowWindow(self.nth(i), if q == p { SW_SHOW } else { SW_HIDE }) };
            }
        }
        self.set(id::HEADING, &self.task.heading(p));
        let (ok, cancel) = match p {
            Page::Start => (self.task.verb().0, "Cancel"),
            Page::Work => ("", "Cancel"),
            Page::Done => ("&Finish", ""),
            Page::Failed => ("&Try again", "Close"),
        };
        for (id, t) in [(id::OK, ok), (id::CANCEL, cancel)] {
            self.set(id, t);
            self.enable(id, !t.is_empty());
            let how = if t.is_empty() { SW_HIDE } else { SW_SHOW };
            unsafe { ShowWindow(self.item(id), how) };
        }
        let main = if p == Page::Work { id::CANCEL } else { id::OK };
        self.focus(main);
        self.send_dialog(DM_SETDEFID, main as usize, 0);
        for id in [id::OK, id::CANCEL] {
            let style = if id == main {
                BS_DEFPUSHBUTTON
            } else {
                BS_PUSHBUTTON
            };
            self.send(id, BM_SETSTYLE, style as usize, 1);
        }
        self.place_ok();
    }

    fn work(&self) {
        let Some((dir, job)) = self.task.start(self) else {
            return;
        };
        let running = app::is_running(&dir);
        if running {
            let t = "Tidepull is running and has to be closed first. It saves its list, and \
                     downloads that can be resumed go on from where they were.\n\nClose it now?";
            if !self.ask(t, MB_OKCANCEL | MB_ICONQUESTION) {
                return;
            }
        }
        self.show(Page::Work);
        self.set(
            id::STATUS,
            if running {
                "Waiting for Tidepull to close. It may ask you about running downloads."
            } else {
                self.task.verb().1
            },
        );
        self.send(id::BAR, PBM_SETPOS, 0, 0);
        let report = Arc::new(Report {
            window: self.h.get() as isize,
            stop: AtomicBool::new(false),
            may_stop: AtomicBool::new(true),
        });
        self.report.replace(Some(report.clone()));
        let (tx, rx) = std::sync::mpsc::channel();
        self.result.replace(Some(rx));
        std::thread::spawn(move || {
            shell::com_init();
            let _ = tx.send(job(&report));
            report.post(WM_FINISHED, 0);
        });
    }
    fn finished(&self) {
        let r = self.result.take().and_then(|r| r.recv().ok());
        let r = r.unwrap_or_else(|| Err(Fail::new(code::FAILED, "Setup stopped unexpectedly.")));
        match r {
            Ok(t) => {
                let _ = self.outcome.replace(Ok(()));
                self.set(id::TEXT, &t);
                self.task.done(self);
                self.show(Page::Done);
            }
            Err(f) if f.code == code::CANCELLED => self.show(Page::Start),
            Err(f) => {
                self.set(id::ERROR, &f.text);
                // The user has read it by the time the window closes.
                let _ = self.outcome.replace(Err(Fail::new(f.code, f.text)));
                self.show(Page::Failed);
            }
        }
    }
    fn command(&self, id: i32) {
        match (id, self.page.get()) {
            (id::OK, Page::Start) => self.work(),
            (id::OK, Page::Failed) => self.show(Page::Start),
            (id::OK, Page::Done) => {
                self.task.closed(self);
                self.end();
            }
            (id::CANCEL, Page::Work) => {
                let r = self.report.borrow().clone();
                if let Some(r) = r.filter(|r| r.may_stop.load(Ordering::SeqCst)) {
                    r.stop.store(true, Ordering::SeqCst);
                }
            }
            (id::CANCEL, _) => self.end(),
            (id::BROWSE, Page::Start) => {
                let now = self.get(id::FOLDER);
                let title = "Choose where to install Tidepull";
                if let Some(d) = shell::pick_folder(self.h.get() as isize, title, Path::new(&now)) {
                    // A folder with other things in it gets one of our own inside.
                    let used = std::fs::read_dir(&d).is_ok_and(|mut d| d.next().is_some());
                    let ours = install::Manifest::read(&d).is_some();
                    let d = if used && !ours { d.join(PRODUCT) } else { d };
                    self.set(id::FOLDER, &d.to_string_lossy());
                }
            }
            _ => {}
        }
    }
    fn end(&self) {
        unsafe { DestroyWindow(self.h.get()) };
    }
}

unsafe extern "system" fn proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> isize {
    let Some(u) = UI.with_borrow(|u| u.clone()) else {
        return 0;
    };
    match msg {
        WM_INITDIALOG => {
            u.h.set(h);
            SetDialogDpiChangeBehavior(h, DDC_DISABLE_ALL, DDC_DISABLE_ALL);
            u.dpi.set(u.fixed_dpi.unwrap_or_else(|| GetDpiForWindow(h)));
            u.create();
            u.arrange(None);
            u.task.init(&u);
            u.show(Page::Start);
            return 0; // the focus is set already
        }
        WM_COMMAND if (wp >> 16) as u32 == BN_CLICKED => u.command((wp & 0xffff) as i32),
        WM_CLOSE => u.command(id::CANCEL),
        WM_DPICHANGED => {
            let r = &*(lp as *const RECT);
            if u.fixed_dpi.is_none() {
                u.dpi.set((wp & 0xffff) as u32);
                u.arrange(Some((r.left, r.top)));
            }
        }
        WM_PROGRESS => {
            u.enable(id::CANCEL, false);
            u.set(id::STATUS, u.task.verb().1);
            u.send(id::BAR, PBM_SETPOS, wp, 0);
        }
        WM_FINISHED => u.finished(),
        WM_DESTROY => PostQuitMessage(0),
        _ => return 0,
    }
    1
}

fn show(task: Box<dyn Task>, dpi: Option<u32>) -> Res<()> {
    unsafe {
        let c = INITCOMMONCONTROLSEX {
            dwSize: size_of::<INITCOMMONCONTROLSEX>() as u32,
            dwICC: ICC_PROGRESS_CLASS | ICC_STANDARD_CLASSES,
        };
        InitCommonControlsEx(&c);
    }
    let title = wide(task.title());
    let ui = Rc::new(Ui {
        h: Cell::new(null_mut()),
        page: Cell::new(Page::Start),
        dpi: Cell::new(96),
        fixed_dpi: dpi,
        font: Cell::new(null_mut()),
        buttons: Cell::default(),
        controls: frame(task.controls()),
        task,
        report: RefCell::default(),
        result: RefCell::default(),
        outcome: RefCell::new(Err(Fail::new(code::CANCELLED, "Cancelled."))),
    });
    UI.set(Some(ui.clone()));
    // An empty DLGTEMPLATE; `create` and `arrange` do the rest.
    let style = WS_POPUP | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX | WS_CLIPCHILDREN;
    let mut t = [0u32; 6];
    (t[0], t[1]) = (style, WS_EX_APPWINDOW);
    unsafe {
        let me = GetModuleHandleW(null());
        let h = CreateDialogIndirectParamW(me, t.as_ptr() as *const _, null_mut(), Some(proc), 0);
        if h.is_null() {
            return Err(Fail::new(code::FAILED, "The window could not be opened."));
        }
        SetWindowTextW(h, title.as_ptr());
        ShowWindow(h, SW_SHOWNORMAL);
        SetForegroundWindow(h);
        let mut m: MSG = std::mem::zeroed();
        while GetMessageW(&mut m, null_mut(), 0, 0) > 0 {
            if IsDialogMessageW(h, &m) == 0 {
                TranslateMessage(&m);
                DispatchMessageW(&m);
            }
        }
        DeleteObject(ui.font.get());
    }
    UI.set(None);
    let r = ui.outcome.replace(Ok(()));
    match r {
        // Already shown on the last page.
        Err(f) if f.code != code::CANCELLED => Err(Fail { shown: true, ..f }),
        r => r,
    }
}

// ---- Setup ----

struct Install {
    places: Arc<Places>,
    payload: Arc<Payload<'static>>,
    first: Choices,
    old: Option<String>,
    size: usize,
    log: Arc<Log>,
    dir: RefCell<PathBuf>,
}
pub fn install(p: Places, pay: Payload<'static>, c: Choices, log: Arc<Log>) -> Res<()> {
    let dpi = p.test.as_ref().and_then(|t| t.dpi);
    let old = install::installed(&p).map(|i| i.version);
    show(
        Box::new(Install {
            size: pay.files.iter().map(|f| f.1.len()).sum(),
            places: Arc::new(p),
            payload: Arc::new(pay),
            dir: RefCell::new(c.dir.clone()),
            first: c,
            old,
            log,
        }),
        dpi,
    )
}
impl Install {
    /// With the position in `Browser::OFFERED`. Firefox only if this setup has its add-on.
    fn offered(&self) -> impl Iterator<Item = (usize, Browser)> + '_ {
        let all = Browser::OFFERED.into_iter().enumerate();
        all.filter(|(_, b)| !b.is_firefox() || self.payload.has(FIREFOX_XPI))
    }
    fn browsers(&self, u: &Ui) -> Vec<Browser> {
        let ticked = self
            .offered()
            .filter(|(i, _)| u.ticked(id::BROWSER + *i as i32));
        let mut v: Vec<Browser> = ticked.map(|(_, b)| b).collect();
        // Not on the page, so they stay as they are.
        let on_page: Vec<Browser> = self.offered().map(|(_, b)| b).collect();
        let was = self.first.browsers.iter();
        v.extend(was.filter(|b| !on_page.contains(b)));
        v
    }
}
impl Task for Install {
    fn title(&self) -> &'static str {
        "Tidepull Setup"
    }
    fn heading(&self, p: Page) -> String {
        let new = &self.payload.version;
        match (p, &self.old) {
            (Page::Done, _) => format!("Tidepull {new} is installed"),
            (Page::Failed, _) => "Tidepull could not be installed".into(),
            (_, None) => format!("Install Tidepull {new}"),
            (_, Some(o)) if o == new => format!("Install Tidepull {new} again"),
            (_, Some(o)) => format!("Update Tidepull from {o} to {new}"),
        }
    }
    fn verb(&self) -> (&'static str, &'static str) {
        let v = if self.old.is_some() {
            "&Update"
        } else {
            "&Install"
        };
        (v, "Copying files...")
    }
    fn controls(&self) -> Vec<Ctl> {
        let s = Page::Start;
        let mb = (self.size as f64 / 1048576.0 * 10.0).ceil() / 10.0;
        let hint = match self.old {
            Some(_) => "To use another folder, uninstall Tidepull first.".into(),
            None => format!("Takes {mb:.1} MB. Administrator rights are not needed."),
        };
        let edit = ES_AUTOHSCROLL as u32 | TAB;
        let mut v = vec![
            label(s, -1, "&Folder:", (10, 39, 270, 10)),
            ctl(Some(s), id::FOLDER, "Edit", "", edit, (10, 50, 212, 12)),
            button(Some(s), id::BROWSE, "B&rowse...", (228, 49, 52, 14)),
            label(s, id::HINT, &hint, (10, 66, 270, 10)),
            check(
                s,
                id::DESKTOP,
                "Put a shortcut on the &desktop",
                (10, 83, 270, 10),
            ),
            check(
                s,
                id::START_MENU,
                "Add Tidepull to the Start &menu",
                (10, 96, 270, 10),
            ),
            check(
                s,
                id::LOGIN,
                "Start Tidepull when I si&gn in to Windows",
                (10, 109, 270, 10),
            ),
            label(s, -1, "Connect to:", (10, 124, 270, 10)),
        ];
        // Two in a row; the first name is a long one.
        for (n, (i, b)) in self.offered().enumerate() {
            let found = if self.places.present(b) {
                ""
            } else {
                " (not found)"
            };
            let (x, y) = (10 + 150 * (n as i32 % 2), 135 + 12 * (n as i32 / 2));
            let t = match b {
                Browser::Firefox => format!("Firefo&x{found}"),
                b => format!("&{}{found}", b.label()),
            };
            v.push(check(s, id::BROWSER + i as i32, &t, (x, y, 146, 10)));
        }
        v.extend([
            label(
                s,
                -1,
                "Each browser also needs Tidepull's add-on. Browsers let only you add it; the \
                 last page can show you how.",
                (10, 162, 270, 20),
            ),
            para(Page::Done, id::TEXT, "", (10, 42, 270, 62)),
            check(Page::Done, id::RUN, "&Start Tidepull", (10, 112, 270, 10)),
            check(
                Page::Done,
                id::GUIDE,
                "Show &how to add the browser add-on",
                (10, 126, 270, 10),
            ),
        ]);
        v
    }
    fn init(&self, u: &Ui) {
        let c = &self.first;
        u.send(id::FOLDER, EM_SETLIMITTEXT, 400, 0);
        u.set(id::FOLDER, &c.dir.to_string_lossy());
        if self.old.is_some() {
            u.send(id::FOLDER, EM_SETREADONLY, 1, 0);
            u.enable(id::BROWSE, false);
        }
        u.tick(id::DESKTOP, c.desktop);
        u.tick(id::START_MENU, c.start_menu);
        u.tick(id::LOGIN, c.autostart);
        for (i, b) in self.offered() {
            u.tick(id::BROWSER + i as i32, c.browsers.contains(&b));
        }
        u.tick(id::RUN, true);
    }
    fn start(&self, u: &Ui) -> Option<(PathBuf, Job)> {
        let dir = match install::check_target(&u.get(id::FOLDER), &self.places) {
            Ok(d) => d,
            Err(f) => {
                u.ask(&f.text, MB_OK | MB_ICONWARNING);
                u.focus(id::FOLDER);
                return None;
            }
        };
        u.set(id::FOLDER, &dir.to_string_lossy());
        self.dir.replace(dir.clone());
        let c = Choices {
            dir: dir.clone(),
            desktop: u.ticked(id::DESKTOP),
            start_menu: u.ticked(id::START_MENU),
            autostart: u.ticked(id::LOGIN),
            browsers: self.browsers(u),
        };
        let (p, pay, log) = (self.places.clone(), self.payload.clone(), self.log.clone());
        let job: Job = Box::new(move |r| {
            r.wait_for_app(&c.dir, &log)?;
            // Started again meanwhile. It is too late for Cancel here, so not for ever.
            let close = || app::close(&c.dir, Duration::from_secs(60), &log, &|| true);
            let progress = |n: u32| r.post(WM_PROGRESS, n as usize);
            install::install(&p, &pay, &c, &log, &close, &progress)?;
            let text = match c.browsers.as_slice() {
                [] => "No browser was connected. You can run Setup again to do that.".to_owned(),
                b => {
                    let names: Vec<&str> = b.iter().map(|b| b.label()).collect();
                    let names = match names.split_last() {
                        Some((l, r)) if !r.is_empty() => format!("{} and {l}", r.join(", ")),
                        _ => names.concat(),
                    };
                    format!(
                        "{names} can now talk to Tidepull.\n\nOne step is left, and only you can \
                         do it: add Tidepull's add-on in the browser. Until then, downloads stay \
                         in the browser. It takes about a minute, once in each browser."
                    )
                }
            };
            Ok(text)
        });
        Some((dir, job))
    }
    fn done(&self, u: &Ui) {
        let any = !self.browsers(u).is_empty();
        u.tick(id::GUIDE, any && self.old.is_none());
    }
    fn closed(&self, u: &Ui) {
        let dir = self.dir.borrow();
        if u.ticked(id::RUN) {
            start_app(&self.places, &dir, &self.log);
        }
        if u.ticked(id::GUIDE) {
            show_guide(&self.places, &dir, &self.log);
        }
    }
}

// ---- Uninstaller ----

struct Remove {
    places: Arc<Places>,
    dir: PathBuf,
    delete_data: bool,
    log: Arc<Log>,
}
pub fn uninstall(p: Places, dir: PathBuf, delete_data: bool, log: Arc<Log>) -> Res<()> {
    let dpi = p.test.as_ref().and_then(|t| t.dpi);
    show(
        Box::new(Remove {
            places: Arc::new(p),
            dir,
            delete_data,
            log,
        }),
        dpi,
    )
}
impl Task for Remove {
    fn title(&self) -> &'static str {
        "Uninstall Tidepull"
    }
    fn heading(&self, p: Page) -> String {
        match p {
            Page::Done => "Tidepull has been removed",
            Page::Failed => "Tidepull could not be removed completely",
            _ => "Remove Tidepull from this computer",
        }
        .into()
    }
    fn verb(&self) -> (&'static str, &'static str) {
        ("&Remove", "Removing files...")
    }
    fn controls(&self) -> Vec<Ctl> {
        let s = Page::Start;
        let t = format!("Tidepull will be removed from\n{}", self.dir.display());
        vec![
            para(s, -1, &t, (10, 42, 270, 42)),
            check(
                s,
                id::DATA,
                "&Also delete settings, saved logins and unfinished downloads",
                (10, 92, 270, 10),
            ),
            para(
                s,
                -1,
                "Files you have finished downloading always stay where they are.",
                (10, 108, 270, 20),
            ),
            para(Page::Done, id::TEXT, "", (10, 42, 270, 130)),
        ]
    }
    fn init(&self, u: &Ui) {
        u.tick(id::DATA, self.delete_data);
    }
    fn start(&self, u: &Ui) -> Option<(PathBuf, Job)> {
        let data = u.ticked(id::DATA);
        let (p, dir, log) = (self.places.clone(), self.dir.clone(), self.log.clone());
        let job: Job = Box::new(move |r| {
            r.wait_for_app(&dir, &log)?;
            let kept = uninstall::uninstall(&p, &dir, data, &log)?;
            let mut t = "In each browser where you added Tidepull's add-on, remove it on the \
                         browser's page for add-ons."
                .to_owned();
            if let Some(d) = kept.folder {
                t += &format!(
                    "\n\nThis folder was kept because it holds other files:\n{}",
                    d.display()
                );
            }
            if let Some(d) = kept.data {
                t += &format!(
                    "\n\nOther files were found among the settings and kept:\n{}",
                    d.display()
                );
            }
            if !data && p.data.is_dir() {
                t += "\n\nYour settings and unfinished downloads were kept for next time.";
            }
            Ok(t)
        });
        Some((self.dir.clone(), job))
    }
    fn done(&self, _: &Ui) {}
}

#[cfg(test)]
mod tests {
    use super::*;
    /// Letters after `&` on one page must differ, or Alt+letter only moves the focus.
    #[test]
    fn mnemonics() {
        let test = args::Test {
            reg: format!("{}\\none", places::TEST_KEY),
            root: std::env::temp_dir().join("tp-none"),
            dpi: None,
            ..args::Test::default()
        };
        let p = || Places::new(Some(&test)).unwrap();
        let make = |old: Option<String>| Install {
            first: install::defaults(&p()),
            places: Arc::new(p()),
            payload: Arc::new(Payload {
                version: "1".into(),
                files: vec![],
            }),
            old,
            size: 1,
            log: Arc::default(),
            dir: RefCell::default(),
        };
        let remove = Remove {
            places: Arc::new(p()),
            dir: "C:\\x".into(),
            delete_data: false,
            log: Arc::default(),
        };
        let tasks: [Box<dyn Task>; 3] = [
            Box::new(make(None)),
            Box::new(make(Some("0".into()))),
            Box::new(remove),
        ];
        for t in &tasks {
            for page in [Page::Start, Page::Done] {
                let ok = if page == Page::Start {
                    t.verb().0
                } else {
                    "&Finish"
                };
                let mut keys: Vec<char> = vec![];
                let all = t.controls();
                let on = all.iter().filter(|c| c.page == Some(page));
                for s in on.map(|c| c.text.as_str()).chain([ok]) {
                    if let Some((_, r)) = s.split_once('&') {
                        let k = r.chars().next().unwrap().to_ascii_lowercase();
                        assert!(!keys.contains(&k), "{s} repeats {k}");
                        keys.push(k);
                    }
                }
            }
        }
    }
}
