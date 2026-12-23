//! Runs dialogs built from `Template`. Every dialog is modeless underneath, so one message loop
//! serves them all; "modal" ones disable their owner and pump until they end.
use super::template::Template;
use super::*;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};
use windows_sys::Win32::System::Threading::GetCurrentProcessId;

pub const WM_REFRESH: u32 = WM_APP + 40;
/// Posted to itself after a change of scale.
const WM_FIT: u32 = WM_APP + 41;

pub trait Dialog {
    fn template(&self) -> Template;
    /// Width and height of the content in dialog units.
    fn size(&self, _w: Wnd) -> (i32, i32) {
        let t = self.template();
        (t.w.into(), t.h.into())
    }
    fn init(&self, _w: Wnd) {}
    fn command(&self, _w: Wnd, _id: i32, _code: u32) {}
    /// Enter pressed or the default button clicked is delivered through `command(IDOK)`.
    fn cancel(&self, w: Wnd) {
        end(w, 0);
    }
    fn notify(&self, _w: Wnd, _h: &NMHDR, _lp: isize) -> isize {
        0
    }
    fn timer(&self, _w: Wnd, _id: usize) {}
    /// Application data changed.
    fn refresh(&self, _w: Wnd) {}
    fn message(&self, _w: Wnd, _msg: u32, _wp: usize, _lp: isize) -> Option<isize> {
        None
    }
    fn destroyed(&self) {}
}

/// How a window appears.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Show {
    /// The user asked for it here: it comes to the front, unless they have meanwhile gone on
    /// to another program.
    Front,
    /// Something happened (a download finished, an address was copied): it never takes the
    /// keyboard, only flashes.
    Quiet,
    /// Another program handed us an address: it comes to the front, but ignores the keys the
    /// user may still be typing there.
    Guarded,
}
const GUARD: Duration = Duration::from_millis(700);

struct Guard {
    wnd: Wnd,
    since: Instant,
}
/// Whether a key press belongs to what the user was doing before the window came up. A key held
/// down since then keeps repeating, and none of the repeats count either.
fn is_stray(shown_for: Duration, repeat: bool) -> bool {
    shown_for < GUARD || repeat
}
pub fn guarded(m: &MSG) -> bool {
    if !(WM_KEYFIRST..=WM_KEYLAST).contains(&m.message) {
        return false;
    }
    GUARDED.with_borrow_mut(|v| {
        v.retain(|g| g.wnd.exists());
        let on = |g: &Guard| m.hwnd == g.wnd.0 || unsafe { IsChild(g.wnd.0, m.hwnd) != 0 };
        let Some(n) = v.iter().position(on) else {
            return false;
        };
        let stray = is_stray(v[n].since.elapsed(), m.lParam & (1 << 30) != 0);
        if !stray {
            v.remove(n);
        }
        stray
    })
}
/// Shows a window, new or already open, the way `how` says.
pub fn present(w: Wnd, how: Show) {
    let ours = || unsafe {
        let f = GetForegroundWindow();
        let mut pid = 0;
        GetWindowThreadProcessId(f, &mut pid);
        f.is_null() || pid == GetCurrentProcessId()
    };
    match how {
        Show::Front if ours() => w.to_front(),
        Show::Front | Show::Quiet => {
            if !w.visible() {
                unsafe { ShowWindow(w.0, SW_SHOWNOACTIVATE) };
            }
            w.flash();
        }
        Show::Guarded => {
            GUARDED.with_borrow_mut(|v| {
                v.retain(|g| g.wnd != w);
                v.push(Guard {
                    wnd: w,
                    since: Instant::now(),
                });
            });
            w.to_front_from_outside();
        }
    }
}

struct Modal {
    wnd: Wnd,
    owner: Wnd,
    reenable: bool,
    done: Rc<Cell<Option<i32>>>,
}
thread_local! {
    static OPEN: RefCell<Vec<Wnd>> = const { RefCell::new(vec![]) };
    static GUARDED: RefCell<Vec<Guard>> = const { RefCell::new(vec![]) };
    /// A quiet window is being made: it must not take the focus from its own creation on.
    static QUIET: Cell<bool> = const { Cell::new(false) };
    /// Control that gets the focus when such a window is first used.
    static FOCUS_LATER: RefCell<Vec<(Wnd, usize)>> = const { RefCell::new(vec![]) };
    static MODALS: RefCell<Vec<Modal>> = const { RefCell::new(vec![]) };
    static ICONS: Cell<(HICON, HICON)> = const { Cell::new((null_mut(), null_mut())) };
    static CASCADE: Cell<i32> = const { Cell::new(0) };
    static ON_CLOSE: Cell<Option<fn(Wnd)>> = const { Cell::new(None) };
}
type Boxed = Rc<dyn Dialog>;

/// Called whenever a dialog window has gone.
pub fn set_on_close(f: fn(Wnd)) {
    ON_CLOSE.set(Some(f));
}
/// Icons given to every dialog. Owned by the caller for the life of the program.
pub fn set_icons(big: HICON, small: HICON) {
    ICONS.set((big, small));
}

fn create(d: Boxed, owner: Wnd, how: Show) -> Wnd {
    let old = QUIET.replace(how == Show::Quiet);
    let w = create_now(d, owner);
    QUIET.set(old);
    w
}
fn create_now(d: Boxed, owner: Wnd) -> Wnd {
    let t = d.template().build();
    let param = Box::into_raw(Box::new(d));
    let h = unsafe {
        CreateDialogIndirectParamW(
            hinstance(),
            t.as_ptr() as *const DLGTEMPLATE,
            owner.0,
            Some(proc),
            param as isize,
        )
    };
    // On failure before WM_INITDIALOG the box is leaked rather than risk a double free.
    Wnd(h)
}

/// Opens a free-standing dialog and returns at once.
pub fn open(d: Rc<dyn Dialog>, near: Wnd, how: Show) -> Wnd {
    let w = create(d, Wnd::NULL, how);
    if !w.exists() {
        return Wnd::NULL;
    }
    OPEN.with_borrow_mut(|v| v.push(w));
    let c = CASCADE.get();
    CASCADE.set((c + 1) % 6);
    center(w, near, (c - 2) * scale(22, w.dpi()));
    present(w, how);
    w
}

/// Opens a page inside a tab control.
pub fn open_page(d: Rc<dyn Dialog>, parent: Wnd) -> Wnd {
    create_now(d, parent)
}

/// Runs a dialog that blocks `owner`. Pumps messages: hold no RefCell borrow.
pub fn run(d: Rc<dyn Dialog>, owner: Wnd) -> i32 {
    run_as(d, owner, Show::Front)
}
pub fn run_as(d: Rc<dyn Dialog>, owner: Wnd, how: Show) -> i32 {
    let _b = Blocking::new();
    let owner = if owner.exists() {
        Wnd(unsafe { GetAncestor(owner.0, GA_ROOT) })
    } else {
        Wnd::NULL
    };
    // Opened behind another blocking window, it belongs on top of that one.
    let top = MODALS.with_borrow(|v| v.last().map(|m| m.wnd));
    let owner = top.filter(|_| !owner.enabled()).unwrap_or(owner);
    let w = create(d, owner, how);
    if !w.exists() {
        return 0;
    }
    let done = Rc::new(Cell::new(None));
    let reenable = !owner.is_null() && owner.enabled();
    if reenable {
        unsafe { EnableWindow(owner.0, 0) };
    }
    OPEN.with_borrow_mut(|v| v.push(w));
    MODALS.with_borrow_mut(|v| {
        v.push(Modal {
            wnd: w,
            owner,
            reenable,
            done: done.clone(),
        })
    });
    center(w, owner, 0);
    present(w, how);
    while done.get().is_none() {
        if !pump_one() {
            // WM_QUIT: hand it to the outer loop.
            end(w, 0);
            unsafe { PostQuitMessage(0) };
        }
    }
    done.get().unwrap_or(0)
}

/// Closes a dialog opened by `open` or `run`.
pub fn end(w: Wnd, result: i32) {
    release(w, result);
    w.destroy();
}
fn release(w: Wnd, result: i32) {
    let m = MODALS.with_borrow_mut(|v| v.iter().position(|m| m.wnd == w).map(|i| v.remove(i)));
    if let Some(m) = m {
        // Enable the owner before the dialog goes, or another program gets the focus.
        if m.reenable {
            unsafe {
                EnableWindow(m.owner.0, 1);
                SetActiveWindow(m.owner.0);
            }
        }
        m.done.set(Some(result));
    }
}

/// The window that waits for an answer, if one is open.
pub fn question() -> Option<Wnd> {
    MODALS.with_borrow(|v| v.last().map(|m| m.wnd))
}

/// Sends `refresh` to every open dialog.
pub fn refresh_all() {
    let v = OPEN.with_borrow(|v| v.clone());
    for w in v {
        if w.exists() {
            w.send(WM_REFRESH, 0, 0);
        }
    }
}
pub fn close_all() {
    let v = OPEN.with_borrow(|v| v.clone());
    for w in v.into_iter().rev() {
        if w.exists() {
            end(w, 0);
        }
    }
}

type Filter = Box<dyn Fn(&MSG) -> bool>;
thread_local! {
    static PRE: RefCell<Option<Rc<Filter>>> = const { RefCell::new(None) };
}
/// Installs the main window's accelerator handling.
pub fn set_prefilter(f: Filter) {
    PRE.set(Some(Rc::new(f)));
}

/// Handles one message. False means WM_QUIT.
pub fn pump_one() -> bool {
    unsafe {
        let mut m = zero::<MSG>();
        if GetMessageW(&mut m, null_mut(), 0, 0) <= 0 {
            return false;
        }
        if guarded(&m) {
            return true;
        }
        let dlgs = OPEN.with_borrow(|v| v.clone());
        for w in dlgs {
            if (m.hwnd == w.0 || IsChild(w.0, m.hwnd) != 0) && IsDialogMessageW(w.0, &m) != 0 {
                return true;
            }
        }
        let pre = PRE.with_borrow(|p| p.clone());
        if pre.is_some_and(|f| f(&m)) {
            return true;
        }
        TranslateMessage(&m);
        DispatchMessageW(&m);
        true
    }
}

unsafe extern "system" fn proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> isize {
    let w = Wnd(h);
    if msg == WM_INITDIALOG {
        SetWindowLongPtrW(h, DWLP_USER as i32, lp);
        let d = (*(lp as *const Boxed)).clone();
        if GetWindowLongPtrW(h, GWL_STYLE) as u32 & WS_CHILD == 0 {
            let (big, small) = ICONS.get();
            w.send(WM_SETICON, ICON_BIG as usize, big as isize);
            w.send(WM_SETICON, ICON_SMALL as usize, small as isize);
        }
        let quiet = QUIET.replace(false);
        theme::dress(w);
        d.init(w);
        // 1 = give the first control the focus.
        return !quiet as isize;
    }
    let p = GetWindowLongPtrW(h, DWLP_USER as i32) as *mut Boxed;
    if p.is_null() {
        return 0;
    }
    // Keep the dialog object alive even if the handler destroys the window.
    let d = (*p).clone();
    let ret = |v: isize| {
        SetWindowLongPtrW(h, DWLP_MSGRESULT as i32, v);
        1
    };
    if let Some(r) = d.message(w, msg, wp, lp) {
        return r;
    }
    match msg {
        // Setting the focus would bring the window forward, so that waits until the user does.
        WM_NEXTDLGCTL if lp != 0 && GetWindowLongPtrW(h, GWL_STYLE) as u32 & WS_CHILD == 0 => {
            if GetActiveWindow() == h {
                return 0;
            }
            FOCUS_LATER.with_borrow_mut(|v| {
                v.retain(|x| x.0 != w);
                v.push((w, wp))
            });
            1
        }
        WM_ACTIVATE => {
            if loword(wp) != WA_INACTIVE {
                let mine = |v: &mut Vec<(Wnd, usize)>| {
                    let n = v.iter().position(|x| x.0 == w);
                    n.map(|n| v.remove(n).1)
                };
                if let Some(c) = FOCUS_LATER.with_borrow_mut(mine) {
                    w.post(WM_NEXTDLGCTL, c, 1);
                }
            }
            0
        }
        WM_DPICHANGED => {
            // Windows scales the outer size, which can leave the last row of buttons cut off.
            // Its own handling comes after this, so correct the size after that.
            w.post(WM_FIT, 0, 0);
            0
        }
        WM_FIT => {
            if IsIconic(h) == 0 {
                fit(w, d.size(w));
            }
            theme::rescale(w);
            1
        }
        WM_COMMAND => {
            let (id, code) = (loword(wp) as i32, hiword(wp));
            if id == IDCANCEL {
                if GetWindowLongPtrW(h, GWL_STYLE) as u32 & WS_CHILD != 0 {
                    return 0;
                }
                d.cancel(w);
            } else {
                d.command(w, id, code);
            }
            1
        }
        WM_CTLCOLORDLG | WM_CTLCOLORSTATIC => {
            theme::control_color(msg, wp as HDC, Wnd(lp as HWND)).unwrap_or(0)
        }
        WM_NOTIFY => {
            if let Some(r) = theme::button(&*(lp as *const NMHDR), lp) {
                return ret(r);
            }
            let r = d.notify(w, &*(lp as *const NMHDR), lp);
            ret(r)
        }
        WM_TIMER => {
            d.timer(w, wp);
            1
        }
        WM_REFRESH => {
            d.refresh(w);
            1
        }
        WM_NCDESTROY => {
            SetWindowLongPtrW(h, DWLP_USER as i32, 0);
            OPEN.with_borrow_mut(|v| v.retain(|x| *x != w));
            FOCUS_LATER.with_borrow_mut(|v| v.retain(|x| x.0 != w));
            release(w, 0);
            if let Some(f) = ON_CLOSE.get() {
                f(w);
            }
            d.destroyed();
            drop(Box::from_raw(p));
            0
        }
        _ => 0,
    }
}

/// Makes a dialog as large as `units` of content need at its present scale.
pub fn fit(w: Wnd, units: (i32, i32)) {
    let mut d = zero::<RECT>();
    (d.right, d.bottom) = units;
    unsafe { MapDialogRect(w.0, &mut d) };
    let (r, c) = (w.rect(), w.client());
    let wide = outer(d.right, r.right - r.left, c.right);
    let high = outer(d.bottom, r.bottom - r.top, c.bottom);
    if (wide, high) != (r.right - r.left, r.bottom - r.top) {
        w.place(r.left, r.top, wide, high);
    }
}
/// The frame is what the present outer size has beyond its client size, whatever that is.
fn outer(content: i32, outer: i32, client: i32) -> i32 {
    content + outer - client
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn keys_typed_before_the_window_came_up() {
        let ms = Duration::from_millis;
        assert!(is_stray(ms(0), false) && is_stray(ms(699), false));
        assert!(!is_stray(ms(700), false));
        assert!(is_stray(ms(5000), true));
    }
    #[test]
    fn height_does_not_depend_on_the_present_one() {
        // Shown short at 192 dpi (640 + 60 frame), then with its details.
        assert_eq!(outer(1032, 700, 640), 1092);
        assert_eq!(outer(1032, 1092, 1032), 1092);
        assert_eq!(outer(640, 1092, 1032), 700);
    }
}

pub const DWLP_MSGRESULT: u32 = 0;
pub const DWLP_USER: u32 = 16;

/// Tab control plus one child page per tab.
#[derive(Default)]
pub struct Tabs {
    pages: RefCell<Vec<Wnd>>,
    tab: Cell<Option<Wnd>>,
}
impl Tabs {
    pub fn init(&self, w: Wnd, tab_id: i32, pages: Vec<(&str, Rc<dyn Dialog>)>) {
        let tab = w.item(tab_id);
        self.tab.set(Some(tab));
        theme::tab_strip(tab);
        let mut v = vec![];
        for (n, (title, d)) in pages.into_iter().enumerate() {
            let t = wide(title);
            let it = TCITEMW {
                mask: TCIF_TEXT,
                pszText: t.as_ptr() as *mut u16,
                ..zero()
            };
            tab.send(TCM_INSERTITEMW, n, &it as *const _ as isize);
            v.push(open_page(d, w));
        }
        self.pages.replace(v);
        self.layout(w);
        self.select(0);
    }
    pub fn layout(&self, w: Wnd) {
        let Some(tab) = self.tab.get() else { return };
        let mut r = tab.rect();
        unsafe {
            MapWindowPoints(null_mut(), w.0, &mut r as *mut RECT as *mut POINT, 2);
        }
        tab.send(TCM_ADJUSTRECT, 0, &mut r as *mut _ as isize);
        for p in self.pages.borrow().iter() {
            unsafe {
                SetWindowPos(
                    p.0,
                    HWND_TOP,
                    r.left,
                    r.top,
                    r.right - r.left,
                    r.bottom - r.top,
                    SWP_NOACTIVATE,
                )
            };
        }
    }
    pub fn select(&self, n: usize) {
        if let Some(t) = self.tab.get() {
            t.send(TCM_SETCURSEL, n, 0);
        }
        let pages = self.pages.borrow().clone();
        for (i, p) in pages.iter().enumerate() {
            p.show(i == n);
        }
    }
    /// Call from `notify`; switches pages when the tab changes.
    pub fn notify(&self, h: &NMHDR) {
        if Some(Wnd(h.hwndFrom)) == self.tab.get() && h.code == TCN_SELCHANGE {
            let n = Wnd(h.hwndFrom).send(TCM_GETCURSEL, 0, 0);
            self.select(n.max(0) as usize);
        }
    }
    pub fn page(&self, n: usize) -> Wnd {
        self.pages.borrow().get(n).copied().unwrap_or(Wnd::NULL)
    }
}
