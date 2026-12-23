//! Thin safe-ish wrappers over the Win32 calls the user interface needs. All FFI lives below here.
pub mod clipboard;
pub mod dialog;
pub mod gdi;
pub mod instance;
pub mod listview;
pub mod shell;
pub mod template;
pub mod theme;

use std::cell::Cell;
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::SystemInformation::GetLocalTime;
use windows_sys::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};
use windows_sys::Win32::UI::Controls::Dialogs::OPENFILENAMEW;
use windows_sys::Win32::UI::Controls::*;
use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
use windows_sys::Win32::UI::Shell::{NOTIFYICONDATAW, SHELLEXECUTEINFOW, SHFILEINFOW};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

/// Plain C structs for which all-zero bytes are a valid value.
pub trait Zeroable: Sized {}
pub fn zero<T: Zeroable>() -> T {
    unsafe { std::mem::zeroed() }
}
macro_rules! zeroable {
    ($($t:ty),* $(,)?) => { $(impl Zeroable for $t {})* };
}
zeroable!(
    windows_sys::Win32::Security::TOKEN_PRIVILEGES,
    MSG,
    RECT,
    POINT,
    SIZE,
    SYSTEMTIME,
    PAINTSTRUCT,
    MONITORINFO,
    WINDOWPLACEMENT,
    NONCLIENTMETRICSW,
    BITMAPINFO,
    BITMAPINFOHEADER,
    TVHITTESTINFO,
    TCITEMW,
    LVCOLUMNW,
    LVITEMW,
    TVINSERTSTRUCTW,
    TVITEMEXW,
    TBBUTTON,
    SHELLEXECUTEINFOW,
    SHFILEINFOW,
    OPENFILENAMEW,
    NOTIFYICONDATAW,
);

pub fn wide(s: &str) -> Vec<u16> {
    // An embedded NUL would silently truncate the text, so drop it.
    s.encode_utf16().filter(|&c| c != 0).chain([0]).collect()
}
pub fn from_wide(b: &[u16]) -> String {
    let n = b.iter().position(|&c| c == 0).unwrap_or(b.len());
    String::from_utf16_lossy(&b[..n])
}
pub fn copy_wide(dst: &mut [u16], s: &str) {
    if dst.is_empty() {
        return;
    }
    let mut n = 0;
    for ch in s.chars() {
        let mut b = [0u16; 2];
        let e = ch.encode_utf16(&mut b);
        if n + e.len() >= dst.len() {
            break;
        }
        dst[n..n + e.len()].copy_from_slice(e);
        n += e.len();
    }
    dst[n] = 0;
}
pub fn hinstance() -> HINSTANCE {
    unsafe { GetModuleHandleW(null()) }
}
pub fn loword(v: usize) -> u32 {
    (v & 0xffff) as u32
}
pub fn hiword(v: usize) -> u32 {
    ((v >> 16) & 0xffff) as u32
}
pub fn point_of(lp: isize) -> (i32, i32) {
    (
        (lp & 0xffff) as i16 as i32,
        ((lp >> 16) & 0xffff) as i16 as i32,
    )
}
pub fn scale(v: i32, dpi: u32) -> i32 {
    (v * dpi as i32 + 48) / 96
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Wnd(pub HWND);

impl Wnd {
    pub const NULL: Wnd = Wnd(null_mut());
    pub fn is_null(self) -> bool {
        self.0.is_null()
    }
    pub fn exists(self) -> bool {
        !self.is_null() && unsafe { IsWindow(self.0) != 0 }
    }
    pub fn send(self, msg: u32, wp: usize, lp: isize) -> isize {
        unsafe { SendMessageW(self.0, msg, wp, lp) }
    }
    pub fn post(self, msg: u32, wp: usize, lp: isize) {
        unsafe { PostMessageW(self.0, msg, wp, lp) };
    }
    pub fn dpi(self) -> u32 {
        match unsafe { GetDpiForWindow(self.0) } {
            0 => 96,
            d => d,
        }
    }
    pub fn item(self, id: i32) -> Wnd {
        Wnd(unsafe { GetDlgItem(self.0, id) })
    }
    pub fn text(self) -> String {
        unsafe {
            let n = GetWindowTextLengthW(self.0);
            let mut b = vec![0u16; n as usize + 1];
            GetWindowTextW(self.0, b.as_mut_ptr(), b.len() as i32);
            from_wide(&b)
        }
    }
    /// Sets the text only when it differs, which keeps labels from flickering.
    pub fn set_text(self, s: &str) {
        if self.text() != s {
            unsafe { SetWindowTextW(self.0, wide(s).as_ptr()) };
        }
    }
    pub fn enable(self, on: bool) {
        unsafe {
            // Never leave the focus on a control that is being disabled.
            if !on && GetFocus() == self.0 {
                let p = GetAncestor(self.0, GA_ROOT);
                SendMessageW(p, WM_NEXTDLGCTL, 0, 0);
            }
            EnableWindow(self.0, on as i32)
        };
    }
    pub fn enabled(self) -> bool {
        unsafe { IsWindowEnabled(self.0) != 0 }
    }
    pub fn show(self, on: bool) {
        unsafe { ShowWindow(self.0, if on { SW_SHOW } else { SW_HIDE }) };
    }
    pub fn visible(self) -> bool {
        unsafe { IsWindowVisible(self.0) != 0 }
    }
    pub fn focus(self) {
        unsafe { SetFocus(self.0) };
    }
    pub fn invalidate(self) {
        unsafe { InvalidateRect(self.0, null(), 0) };
    }
    pub fn rect(self) -> RECT {
        let mut r = zero::<RECT>();
        unsafe { GetWindowRect(self.0, &mut r) };
        r
    }
    pub fn client(self) -> RECT {
        let mut r = zero::<RECT>();
        unsafe { GetClientRect(self.0, &mut r) };
        r
    }
    pub fn place(self, x: i32, y: i32, w: i32, h: i32) {
        unsafe {
            SetWindowPos(
                self.0,
                null_mut(),
                x,
                y,
                w,
                h,
                SWP_NOZORDER | SWP_NOACTIVATE,
            )
        };
    }
    pub fn to_front(self) {
        unsafe {
            if IsIconic(self.0) != 0 {
                ShowWindow(self.0, SW_RESTORE);
            } else {
                ShowWindow(self.0, SW_SHOW);
            }
            SetForegroundWindow(self.0);
        }
    }
    /// For something the user asked for in another program. Windows may not let us come to the
    /// front then, although the user is waiting for exactly that.
    pub fn to_front_from_outside(self) {
        self.to_front();
        unsafe {
            if GetForegroundWindow() == self.0 {
                return;
            }
            // An empty mouse event, which moves and presses nothing: the program that had the
            // latest input may choose the front window.
            let i = INPUT {
                r#type: INPUT_MOUSE,
                Anonymous: INPUT_0 {
                    mi: MOUSEINPUT {
                        dx: 0,
                        dy: 0,
                        mouseData: 0,
                        dwFlags: 0,
                        time: 0,
                        dwExtraInfo: 0,
                    },
                },
            };
            SendInput(1, &i, size_of::<INPUT>() as i32);
            SetForegroundWindow(self.0);
            if GetForegroundWindow() != self.0 {
                // Then at least in sight, above the other program's window.
                for z in [HWND_TOPMOST, HWND_NOTOPMOST] {
                    let f = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE;
                    SetWindowPos(self.0, z, 0, 0, 0, 0, f);
                }
                self.flash();
            }
        }
    }
    /// Asks for attention without taking the keyboard from the program in use.
    pub fn flash(self) {
        let f = FLASHWINFO {
            cbSize: size_of::<FLASHWINFO>() as u32,
            hwnd: self.0,
            dwFlags: FLASHW_ALL | FLASHW_TIMERNOFG,
            uCount: 3,
            dwTimeout: 0,
        };
        unsafe { FlashWindowEx(&f) };
    }
    pub fn destroy(self) {
        unsafe { DestroyWindow(self.0) };
    }
    pub fn set_timer(self, id: usize, ms: u32) {
        unsafe { SetTimer(self.0, id, ms, None) };
    }

    // Dialog item helpers.
    pub fn get(self, id: i32) -> String {
        self.item(id).text()
    }
    pub fn set(self, id: i32, s: &str) {
        self.item(id).set_text(s);
    }
    pub fn check(self, id: i32, on: bool) {
        self.item(id).send(BM_SETCHECK, on as usize, 0);
    }
    pub fn checked(self, id: i32) -> bool {
        self.item(id).send(BM_GETCHECK, 0, 0) == 1
    }
    pub fn combo_fill<S: AsRef<str>>(self, id: i32, items: &[S], sel: usize) {
        let c = self.item(id);
        c.send(CB_RESETCONTENT, 0, 0);
        for s in items {
            c.send(CB_ADDSTRING, 0, wide(s.as_ref()).as_ptr() as isize);
        }
        c.send(CB_SETCURSEL, sel, 0);
    }
    pub fn combo_sel(self, id: i32) -> Option<usize> {
        usize::try_from(self.item(id).send(CB_GETCURSEL, 0, 0)).ok()
    }
    pub fn select_all(self, id: i32) {
        self.item(id).send(EM_SETSEL, 0, -1);
    }
    /// Shows grey hint text in an empty edit control.
    pub fn cue(self, id: i32, s: &str) {
        self.item(id)
            .send(EM_SETCUEBANNER, 1, wide(s).as_ptr() as isize);
    }
    pub fn get_num(self, id: i32) -> Option<u64> {
        self.get(id).trim().parse().ok()
    }
}

pub fn set_redraw(w: Wnd, on: bool) {
    w.send(WM_SETREDRAW, on as usize, 0);
    if on {
        unsafe {
            RedrawWindow(
                w.0,
                null(),
                null_mut(),
                RDW_INVALIDATE | RDW_ALLCHILDREN | RDW_FRAME,
            )
        };
    }
}

/// Moves `w` to the centre of `over` (or its monitor), offset for cascading, kept on screen.
pub fn center(w: Wnd, over: Wnd, cascade: i32) {
    unsafe {
        let r = w.rect();
        let (ww, hh) = (r.right - r.left, r.bottom - r.top);
        let usable = over.exists() && over.visible() && IsIconic(over.0) == 0;
        let mon = if usable {
            MonitorFromWindow(over.0, MONITOR_DEFAULTTONEAREST)
        } else {
            let mut p = zero::<POINT>();
            GetCursorPos(&mut p);
            MonitorFromPoint(p, MONITOR_DEFAULTTONEAREST)
        };
        let mut mi = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..zero()
        };
        GetMonitorInfoW(mon, &mut mi);
        let a = mi.rcWork;
        let o = if usable { over.rect() } else { a };
        let x = o.left + (o.right - o.left - ww) / 2 + cascade;
        let y = o.top + (o.bottom - o.top - hh) / 2 + cascade;
        let x = x.min(a.right - ww).max(a.left);
        let y = y.min(a.bottom - hh).max(a.top);
        SetWindowPos(
            w.0,
            null_mut(),
            x,
            y,
            0,
            0,
            SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
        );
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LocalTime {
    pub year: u16,
    pub month: u8,
    pub day: u8,
    pub hour: u8,
    pub minute: u8,
}
fn from_system(s: SYSTEMTIME) -> LocalTime {
    LocalTime {
        year: s.wYear,
        month: s.wMonth as u8,
        day: s.wDay as u8,
        hour: s.wHour as u8,
        minute: s.wMinute as u8,
    }
}
pub fn local_time(unix_ms: i64) -> LocalTime {
    unsafe {
        let ft = (unix_ms.max(0) as u64 + 11_644_473_600_000) * 10_000;
        let ft = FILETIME {
            dwLowDateTime: ft as u32,
            dwHighDateTime: (ft >> 32) as u32,
        };
        let (mut utc, mut loc) = (zero::<SYSTEMTIME>(), zero::<SYSTEMTIME>());
        FileTimeToSystemTime(&ft, &mut utc);
        SystemTimeToTzSpecificLocalTime(null(), &utc, &mut loc);
        from_system(loc)
    }
}
pub fn now_local() -> LocalTime {
    unsafe { from_system(GetLocalTime_()) }
}
#[allow(non_snake_case)]
unsafe fn GetLocalTime_() -> SYSTEMTIME {
    let mut s = zero::<SYSTEMTIME>();
    GetLocalTime(&mut s);
    s
}

/// Reads / writes a date-time picker.
pub fn dtp_get(w: Wnd) -> LocalTime {
    let mut s = zero::<SYSTEMTIME>();
    w.send(DTM_GETSYSTEMTIME, 0, &mut s as *mut _ as isize);
    from_system(s)
}
pub fn dtp_set(w: Wnd, t: LocalTime) {
    let s = SYSTEMTIME {
        wYear: t.year.max(1980),
        wMonth: t.month.max(1) as u16,
        wDay: t.day.max(1) as u16,
        wHour: t.hour as u16,
        wMinute: t.minute as u16,
        ..zero()
    };
    w.send(DTM_SETSYSTEMTIME, 0, &s as *const _ as isize);
}
pub fn dtp_format(w: Wnd, f: &str) {
    w.send(DTM_SETFORMATW, 0, wide(f).as_ptr() as isize);
}

pub fn init_controls() {
    let c = INITCOMMONCONTROLSEX {
        dwSize: size_of::<INITCOMMONCONTROLSEX>() as u32,
        dwICC: ICC_LISTVIEW_CLASSES
            | ICC_TREEVIEW_CLASSES
            | ICC_BAR_CLASSES
            | ICC_TAB_CLASSES
            | ICC_PROGRESS_CLASS
            | ICC_UPDOWN_CLASS
            | ICC_DATE_CLASSES
            | ICC_STANDARD_CLASSES,
    };
    unsafe { InitCommonControlsEx(&c) };
    theme::init();
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum BoxKind {
    Error,
    YesNoWarn,
}
thread_local! {
    static BLOCKING: Cell<u32> = const { Cell::new(0) };
}
/// Exists while a window that waits for an answer is open.
pub struct Blocking(());
impl Blocking {
    #[allow(clippy::new_without_default)]
    pub fn new() -> Self {
        BLOCKING.set(BLOCKING.get() + 1);
        Blocking(())
    }
}
impl Drop for Blocking {
    fn drop(&mut self) {
        BLOCKING.set(BLOCKING.get() - 1);
    }
}
/// A question is open. Another one now would keep the first from taking effect.
pub fn blocked() -> bool {
    BLOCKING.get() > 0
}

unsafe extern "system" fn box_filter(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if code == MSGF_DIALOGBOX as i32 && dialog::guarded(&*(lp as *const MSG)) {
        return 1;
    }
    CallNextHookEx(null_mut(), code, wp, lp)
}
fn thread_id() -> u32 {
    unsafe { windows_sys::Win32::System::Threading::GetCurrentThreadId() }
}

/// Standard message box. Pumps messages: never call with a RefCell borrowed.
pub fn message_box(owner: Wnd, title: &str, text: &str, kind: BoxKind) -> bool {
    let f = match kind {
        BoxKind::Error => MB_OK | MB_ICONERROR,
        BoxKind::YesNoWarn => MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2,
    };
    let f = if owner.is_null() {
        f | MB_SETFOREGROUND
    } else {
        f
    };
    let _b = Blocking::new();
    let r = unsafe {
        // Message boxes have a loop of their own, which knows nothing of our guard.
        let hook = SetWindowsHookExW(WH_MSGFILTER, Some(box_filter), null_mut(), thread_id());
        let r = MessageBoxW(owner.0, wide(text).as_ptr(), wide(title).as_ptr(), f);
        UnhookWindowsHookEx(hook);
        r
    };
    r == IDOK || r == IDYES
}

pub fn key_down(vk: u16) -> bool {
    unsafe { GetKeyState(vk as i32) < 0 }
}

pub fn register_class(name: &str, proc: WNDPROC, brush: HBRUSH, style: u32) {
    let n = wide(name);
    let c = WNDCLASSEXW {
        cbSize: size_of::<WNDCLASSEXW>() as u32,
        style,
        lpfnWndProc: proc,
        cbClsExtra: 0,
        cbWndExtra: size_of::<usize>() as i32,
        hInstance: hinstance(),
        hIcon: null_mut(),
        hCursor: unsafe { LoadCursorW(null_mut(), IDC_ARROW) },
        hbrBackground: brush,
        lpszMenuName: null(),
        lpszClassName: n.as_ptr(),
        hIconSm: null_mut(),
    };
    unsafe { RegisterClassExW(&c) };
}
pub fn create_window(
    class: &str,
    title: &str,
    style: u32,
    ex: u32,
    r: (i32, i32, i32, i32),
    parent: Wnd,
    id: usize,
) -> Wnd {
    unsafe {
        Wnd(CreateWindowExW(
            ex,
            wide(class).as_ptr(),
            wide(title).as_ptr(),
            style,
            r.0,
            r.1,
            r.2,
            r.3,
            parent.0,
            id as HMENU,
            hinstance(),
            null(),
        ))
    }
}
