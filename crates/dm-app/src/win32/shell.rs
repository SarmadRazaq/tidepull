//! Shell integration: opening files, pickers, tray icon, file-type icons, the Run key.
use super::gdi::Icon;
use super::*;
use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use windows_sys::core::{w, GUID, HRESULT};
use windows_sys::Win32::Storage::FileSystem::*;
use windows_sys::Win32::System::Com::*;
use windows_sys::Win32::System::Registry::*;
use windows_sys::Win32::UI::Controls::Dialogs::*;
use windows_sys::Win32::UI::Shell::*;

fn wide_path(p: &Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    p.as_os_str().encode_wide().chain([0]).collect()
}
pub fn com_init() {
    unsafe { CoInitializeEx(null(), COINIT_APARTMENTTHREADED as u32) };
}
/// Test aid (`--no-shell`): only write down what would be opened or registered.
static OFF: AtomicBool = AtomicBool::new(false);
pub fn turn_off() {
    OFF.store(true, Ordering::Relaxed);
}
fn skipped(what: &str, on: &dyn std::fmt::Debug) -> bool {
    let off = OFF.load(Ordering::Relaxed);
    if off {
        eprintln!("no-shell: {what} {on:?}");
    }
    off
}
/// The version a program file says it has.
pub fn file_version(p: &Path) -> Option<[u16; 4]> {
    let name = wide_path(p);
    unsafe {
        let n = GetFileVersionInfoSizeW(name.as_ptr(), null_mut());
        // In words, because the answer points to a structure of them.
        let mut b = vec![0u32; n.div_ceil(4) as usize];
        if n == 0 || GetFileVersionInfoW(name.as_ptr(), 0, n, b.as_mut_ptr().cast()) == 0 {
            return None;
        }
        let (mut v, mut len) = (null_mut::<c_void>(), 0);
        let ok = VerQueryValueW(b.as_ptr().cast(), w!("\\"), &mut v, &mut len);
        if ok == 0 || v.is_null() || (len as usize) < size_of::<VS_FIXEDFILEINFO>() {
            return None;
        }
        let i = &*(v as *const VS_FIXEDFILEINFO);
        let (a, b) = (i.dwFileVersionMS, i.dwFileVersionLS);
        Some([(a >> 16) as u16, a as u16, (b >> 16) as u16, b as u16])
    }
}
/// Shell verbs can take seconds, so they get their own thread.
fn on_thread(f: impl FnOnce() + Send + 'static) {
    std::thread::spawn(move || {
        com_init();
        f();
        unsafe { CoUninitialize() };
    });
}
/// Normal shell open. Windows' own prompts (SmartScreen, UAC, missing file) still appear.
pub fn open_file(p: PathBuf) {
    if skipped("open", &p) {
        return;
    }
    on_thread(move || unsafe {
        let f = wide_path(&p);
        let dir = p.parent().map(wide_path);
        let mut i = SHELLEXECUTEINFOW {
            cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
            fMask: SEE_MASK_NOASYNC,
            lpFile: f.as_ptr(),
            lpDirectory: dir.as_ref().map_or(null(), |d| d.as_ptr()),
            nShow: SW_SHOWNORMAL,
            ..zero()
        };
        ShellExecuteExW(&mut i);
    });
}
/// A web page in the user's browser. Nothing but web addresses.
pub fn open_page(url: &str) {
    if !(url.starts_with("http://") || url.starts_with("https://")) || skipped("open page", &url) {
        return;
    }
    let u = wide(url);
    on_thread(move || unsafe {
        ShellExecuteW(
            null_mut(),
            w!("open"),
            u.as_ptr(),
            null(),
            null(),
            SW_SHOWNORMAL,
        );
    });
}
pub fn open_with(p: PathBuf) {
    if skipped("open with", &p) {
        return;
    }
    on_thread(move || unsafe {
        let f = wide_path(&p);
        let i = OPENASINFO {
            pcszFile: f.as_ptr(),
            pcszClass: null(),
            oaifInFlags: OAIF_EXEC,
        };
        SHOpenWithDialog(null_mut(), &i);
    });
}
/// Opens the folder with the file selected, or just the folder when the file is missing.
pub fn open_folder(p: PathBuf) {
    if skipped("open folder", &p) {
        return;
    }
    on_thread(move || unsafe {
        let id = ILCreateFromPathW(wide_path(&p).as_ptr());
        if !id.is_null() {
            SHOpenFolderAndSelectItems(id, 0, null(), 0);
            ILFree(id);
            return;
        }
        let dir = p.parent().unwrap_or(&p);
        let d = wide_path(dir);
        ShellExecuteW(
            null_mut(),
            w!("explore"),
            d.as_ptr(),
            null(),
            null(),
            SW_SHOWNORMAL,
        );
    });
}

/// Icon Windows shows for a file name, chosen by extension without touching the disk.
pub fn type_icon(name: &str, large: bool) -> Icon {
    unsafe {
        let mut i: SHFILEINFOW = zero();
        SHGetFileInfoW(
            wide(name).as_ptr(),
            FILE_ATTRIBUTE_NORMAL,
            &mut i,
            size_of::<SHFILEINFOW>() as u32,
            SHGFI_USEFILEATTRIBUTES
                | SHGFI_ICON
                | if large {
                    SHGFI_LARGEICON
                } else {
                    SHGFI_SMALLICON
                },
        );
        Icon(i.hIcon)
    }
}

/// Save-file picker. Overwriting is decided later by our own question, not here.
pub fn pick_save(owner: Wnd, title: &str, start: &Path, filter: &str) -> Option<PathBuf> {
    pick_file(owner, title, start, filter, true)
}
pub fn pick_open(owner: Wnd, title: &str, filter: &str) -> Option<PathBuf> {
    pick_file(owner, title, Path::new(""), filter, false)
}
fn pick_file(owner: Wnd, title: &str, start: &Path, filter: &str, save: bool) -> Option<PathBuf> {
    let _b = Blocking::new();
    let mut buf = vec![0u16; 4096];
    if let Some(n) = start.file_name() {
        copy_wide(&mut buf, &n.to_string_lossy());
    }
    let dir = start.parent().map(wide_path).unwrap_or_else(|| vec![0]);
    // "Name|*.ext|" pairs, double NUL at the end.
    let filter: Vec<u16> = filter
        .encode_utf16()
        .map(|c| if c == 124 { 0 } else { c })
        .chain([0, 0])
        .collect();
    let title = wide(title);
    unsafe {
        let mut o: OPENFILENAMEW = zero();
        o.lStructSize = size_of::<OPENFILENAMEW>() as u32;
        o.hwndOwner = owner.0;
        o.lpstrFilter = filter.as_ptr();
        o.lpstrFile = buf.as_mut_ptr();
        o.nMaxFile = buf.len() as u32;
        o.lpstrInitialDir = if dir.len() > 1 { dir.as_ptr() } else { null() };
        o.lpstrTitle = title.as_ptr();
        o.Flags = OFN_EXPLORER | OFN_NOCHANGEDIR | OFN_HIDEREADONLY;
        let ok = if save {
            o.Flags |= OFN_PATHMUSTEXIST | OFN_NOREADONLYRETURN;
            GetSaveFileNameW(&mut o)
        } else {
            o.Flags |= OFN_FILEMUSTEXIST;
            GetOpenFileNameW(&mut o)
        };
        (ok != 0).then(|| PathBuf::from(from_wide(&buf)))
    }
}

const CLSID_FILE_OPEN: GUID = GUID::from_u128(0xDC1C5A9C_E88A_4DDE_A5A1_60F82A20AEF7);
const IID_FILE_OPEN: GUID = GUID::from_u128(0xd57c7288_d4ad_4768_be02_9d969532d960);
const IID_SHELL_ITEM: GUID = GUID::from_u128(0x43826d1e_e718_42ee_bc55_a1e261c37bfe);

/// Calls slot `n` of a COM object's method table.
macro_rules! com {
    ($obj:expr, $n:literal, ($($t:ty),*), ($($a:expr),*)) => {{
        let o: *mut c_void = $obj;
        let table = *(o as *const *const *const c_void);
        let f: unsafe extern "system" fn(*mut c_void $(, $t)*) -> HRESULT =
            std::mem::transmute(*table.add($n));
        f(o $(, $a)*)
    }};
}

/// The modern folder picker (IFileOpenDialog); windows-sys has no interface definitions.
pub fn pick_folder(owner: Wnd, title: &str, start: &Path) -> Option<PathBuf> {
    const RELEASE_OK: i32 = 0;
    let _b = Blocking::new();
    unsafe {
        let mut d: *mut c_void = null_mut();
        if CoCreateInstance(
            &CLSID_FILE_OPEN,
            null_mut(),
            CLSCTX_INPROC_SERVER,
            &IID_FILE_OPEN,
            &mut d,
        ) < 0
        {
            return None;
        }
        let mut opts = 0u32;
        com!(d, 10, (*mut u32), (&mut opts));
        // FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM
        com!(d, 9, (u32), (opts | 0x20 | 0x40));
        com!(d, 17, (*const u16), (wide(title).as_ptr()));
        let mut it: *mut c_void = null_mut();
        if SHCreateItemFromParsingName(
            wide_path(start).as_ptr(),
            null_mut(),
            &IID_SHELL_ITEM,
            &mut it,
        ) >= 0
        {
            com!(d, 12, (*mut c_void), (it));
            com!(it, 2, (), ());
        }
        let mut out = None;
        if com!(d, 3, (HWND), (owner.0)) == RELEASE_OK {
            let mut r: *mut c_void = null_mut();
            if com!(d, 20, (*mut *mut c_void), (&mut r)) >= 0 {
                let mut s: *mut u16 = null_mut();
                // SIGDN_FILESYSPATH
                if com!(r, 5, (u32, *mut *mut u16), (0x80058000, &mut s)) >= 0 {
                    let n = (0..).take_while(|&i| *s.add(i) != 0).count();
                    out = Some(PathBuf::from(String::from_utf16_lossy(
                        std::slice::from_raw_parts(s, n),
                    )));
                    CoTaskMemFree(s as *const _);
                }
                com!(r, 2, (), ());
            }
        }
        com!(d, 2, (), ());
        out
    }
}

/// Keeps the PC, but not its screen, from going to sleep.
pub fn stay_awake(on: bool) {
    use windows_sys::Win32::System::Power::*;
    let more = if on { ES_SYSTEM_REQUIRED } else { 0 };
    unsafe { SetThreadExecutionState(ES_CONTINUOUS | more) };
}
/// Takes up the right to shut down the PC, which users normally have.
pub fn may_shut_down() -> bool {
    use windows_sys::Win32::Security::*;
    use windows_sys::Win32::System::Threading::*;
    unsafe {
        let mut t = null_mut();
        let access = TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY;
        if OpenProcessToken(GetCurrentProcess(), access, &mut t) == 0 {
            return false;
        }
        let mut p: TOKEN_PRIVILEGES = zero();
        p.PrivilegeCount = 1;
        p.Privileges[0].Attributes = SE_PRIVILEGE_ENABLED;
        let found = LookupPrivilegeValueW(null(), SE_SHUTDOWN_NAME, &mut p.Privileges[0].Luid);
        // It also reports success when it has granted nothing.
        let ok = found != 0
            && AdjustTokenPrivileges(t, 0, &p, 0, null_mut(), null_mut()) != 0
            && GetLastError() == ERROR_SUCCESS;
        CloseHandle(t);
        ok
    }
}
/// Shuts down the PC the way the Start menu does: programs with unsaved work may object.
pub fn shut_down() -> bool {
    use windows_sys::Win32::System::Shutdown::*;
    if skipped("shut down", &"the PC") {
        return true;
    }
    let why = SHTDN_REASON_MAJOR_APPLICATION | SHTDN_REASON_FLAG_PLANNED;
    may_shut_down() && unsafe { ExitWindowsEx(EWX_POWEROFF | EWX_FORCEIFHUNG, why) != 0 }
}

pub const TRAY_ID: u32 = 1;
fn tray_data(w: Wnd) -> NOTIFYICONDATAW {
    let mut d: NOTIFYICONDATAW = zero();
    d.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
    d.hWnd = w.0;
    d.uID = TRAY_ID;
    d
}
pub fn tray_set(w: Wnd, msg: u32, icon: HICON, tip: &str, add: bool) {
    let mut d = tray_data(w);
    d.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP;
    d.uCallbackMessage = msg;
    d.hIcon = icon;
    copy_wide(&mut d.szTip, tip);
    unsafe {
        if add {
            Shell_NotifyIconW(NIM_ADD, &d);
            d.Anonymous.uVersion = NOTIFYICON_VERSION_4;
            Shell_NotifyIconW(NIM_SETVERSION, &d);
        } else {
            Shell_NotifyIconW(NIM_MODIFY, &d);
        }
    }
}
pub fn tray_remove(w: Wnd) {
    unsafe { Shell_NotifyIconW(NIM_DELETE, &tray_data(w)) };
}

const RUN_KEY: *const u16 = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
/// Our start-up entry as Windows has it; the outer None = not looked at or not readable.
pub fn run_at_login(value: &str) -> Option<Option<String>> {
    if skipped("read run at login", &value) {
        return None;
    }
    let mut buf = [0u16; 2048];
    let mut bytes = std::mem::size_of_val(&buf) as u32;
    let r = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            RUN_KEY,
            wide(value).as_ptr(),
            RRF_RT_REG_SZ,
            null_mut(),
            buf.as_mut_ptr() as *mut _,
            &mut bytes,
        )
    };
    match r {
        ERROR_SUCCESS => {
            let n = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
            Some(Some(String::from_utf16_lossy(&buf[..n])))
        }
        ERROR_FILE_NOT_FOUND => Some(None),
        _ => None,
    }
}
/// Adds or removes our start-up entry. Called only when the user changes that option.
pub fn set_run_at_login(value: &str, command: Option<&str>) -> bool {
    if skipped("run at login", &command) {
        return true;
    }
    unsafe {
        let mut k = null_mut();
        if RegCreateKeyExW(
            HKEY_CURRENT_USER,
            RUN_KEY,
            0,
            null(),
            0,
            KEY_SET_VALUE,
            null(),
            &mut k,
            null_mut(),
        ) != ERROR_SUCCESS
        {
            return false;
        }
        let name = wide(value);
        let r = match command {
            Some(c) => {
                let c = wide(c);
                RegSetValueExW(
                    k,
                    name.as_ptr(),
                    0,
                    REG_SZ,
                    c.as_ptr() as *const u8,
                    c.len() as u32 * 2,
                )
            }
            None => match RegDeleteValueW(k, name.as_ptr()) {
                ERROR_FILE_NOT_FOUND => ERROR_SUCCESS,
                e => e,
            },
        };
        RegCloseKey(k);
        r == ERROR_SUCCESS
    }
}
