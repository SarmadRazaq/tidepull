//! Shortcuts, the folder picker and opening files.
use crate::win::{from_wide, wide, wide_path};
use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};
use windows_sys::core::{GUID, HRESULT};
use windows_sys::Win32::System::Com::*;
use windows_sys::Win32::UI::Shell::*;
use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

const IID_SHELL_LINK: GUID = GUID::from_u128(0x000214F9_0000_0000_C000_000000000046);
const IID_PERSIST_FILE: GUID = GUID::from_u128(0x0000010B_0000_0000_C000_000000000046);
const IID_FILE_OPEN: GUID = GUID::from_u128(0xd57c7288_d4ad_4768_be02_9d969532d960);
const IID_SHELL_ITEM: GUID = GUID::from_u128(0x43826d1e_e718_42ee_bc55_a1e261c37bfe);

/// A COM object that releases itself; windows-sys has no interface definitions.
struct Obj(*mut c_void);
impl Drop for Obj {
    fn drop(&mut self) {
        unsafe { com!(self, 2, (), ()) };
    }
}
/// Calls slot `n` of a COM object's method table.
macro_rules! com {
    ($obj:expr, $n:literal, ($($t:ty),*), ($($a:expr),*)) => {{
        let o: *mut c_void = $obj.0;
        let table = *(o as *const *const *const c_void);
        let f: unsafe extern "system" fn(*mut c_void $(, $t)*) -> HRESULT =
            std::mem::transmute(*table.add($n));
        f(o $(, $a)*)
    }};
}
use com;

fn good(r: HRESULT) -> std::io::Result<()> {
    match r {
        0.. => Ok(()),
        r => Err(std::io::Error::from_raw_os_error(r)),
    }
}
pub fn com_init() {
    unsafe { CoInitializeEx(null(), COINIT_APARTMENTTHREADED as u32) };
}
fn create(class: &GUID, iid: &GUID) -> std::io::Result<Obj> {
    let mut o = null_mut();
    good(unsafe { CoCreateInstance(class, null_mut(), CLSCTX_INPROC_SERVER, iid, &mut o) })?;
    Ok(Obj(o))
}
fn link() -> std::io::Result<(Obj, Obj)> {
    let l = create(&ShellLink, &IID_SHELL_LINK)?;
    let mut f = null_mut();
    good(unsafe {
        com!(
            l,
            0,
            (*const GUID, *mut *mut c_void),
            (&IID_PERSIST_FILE, &mut f)
        )
    })?;
    Ok((l, Obj(f)))
}
pub fn write_shortcut(at: &Path, target: &Path, about: &str) -> std::io::Result<()> {
    let (l, f) = link()?;
    let (t, d) = (wide_path(target), wide(about));
    let dir = wide_path(target.parent().unwrap_or(target));
    unsafe {
        good(com!(l, 20, (*const u16), (t.as_ptr())))?;
        good(com!(l, 9, (*const u16), (dir.as_ptr())))?;
        good(com!(l, 7, (*const u16), (d.as_ptr())))?;
        good(com!(l, 17, (*const u16, i32), (t.as_ptr(), 0)))?;
        good(com!(f, 6, (*const u16, i32), (wide_path(at).as_ptr(), 1)))
    }
}
pub fn shortcut_target(at: &Path) -> Option<PathBuf> {
    let (l, f) = link().ok()?;
    let mut b = vec![0u16; 1024];
    let n = b.len() as i32;
    unsafe {
        good(com!(f, 5, (*const u16, u32), (wide_path(at).as_ptr(), 0))).ok()?;
        good(com!(
            l,
            3,
            (*mut u16, i32, *mut c_void, u32),
            (b.as_mut_ptr(), n, null_mut(), 0)
        ))
        .ok()?;
    }
    Some(from_wide(&b))
        .filter(|s| !s.is_empty())
        .map(Into::into)
}
/// The modern folder picker.
/// `owner` is a window handle.
pub fn pick_folder(owner: isize, title: &str, start: &Path) -> Option<PathBuf> {
    let d = create(&FileOpenDialog, &IID_FILE_OPEN).ok()?;
    let start = wide_path(start.ancestors().find(|p| p.is_dir())?);
    unsafe {
        let mut opts = 0u32;
        com!(d, 10, (*mut u32), (&mut opts));
        // FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM
        com!(d, 9, (u32), (opts | 0x20 | 0x40));
        com!(d, 17, (*const u16), (wide(title).as_ptr()));
        let mut it = null_mut();
        if SHCreateItemFromParsingName(start.as_ptr(), null_mut(), &IID_SHELL_ITEM, &mut it) >= 0 {
            com!(d, 12, (*mut c_void), (it));
            drop(Obj(it));
        }
        good(com!(d, 3, (isize), (owner))).ok()?;
        let mut r = null_mut();
        good(com!(d, 20, (*mut *mut c_void), (&mut r))).ok()?;
        let r = Obj(r);
        let mut s: *mut u16 = null_mut();
        // SIGDN_FILESYSPATH
        good(com!(r, 5, (u32, *mut *mut u16), (0x80058000, &mut s))).ok()?;
        let n = (0..).take_while(|&i| *s.add(i) != 0).count();
        let p = from_wide(std::slice::from_raw_parts(s, n));
        CoTaskMemFree(s as *const _);
        Some(p.into())
    }
}
pub fn open(p: &Path) -> bool {
    let f = wide_path(p);
    let r = unsafe {
        ShellExecuteW(
            null_mut(),
            null(),
            f.as_ptr(),
            null(),
            null(),
            SW_SHOWNORMAL,
        )
    };
    r as isize > 32
}
