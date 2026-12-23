//! The few Win32 calls the standard library does not cover.
use std::io;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use windows_sys::Win32::Foundation::SYSTEMTIME;
use windows_sys::Win32::Storage::FileSystem::{
    GetDiskFreeSpaceExW, GetFileInformationByHandle, MoveFileExW, BY_HANDLE_FILE_INFORMATION,
    MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
};
use windows_sys::Win32::System::Com::CoTaskMemFree;
use windows_sys::Win32::System::SystemInformation::GetLocalTime;
use windows_sys::Win32::UI::Shell::{FOLDERID_Downloads, SHGetKnownFolderPath};

/// NUL-terminated, with the `\\?\` prefix when the path is too long for plain Win32.
fn wide(path: &Path) -> io::Result<Vec<u16>> {
    let abs = std::path::absolute(path)?;
    let raw: Vec<u16> = abs.as_os_str().encode_wide().collect();
    if raw.contains(&0) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let verbatim: Vec<u16> = r"\\?\".encode_utf16().collect();
    let slashes: Vec<u16> = r"\\".encode_utf16().collect();
    let mut out = Vec::with_capacity(raw.len() + 9);
    if raw.len() < 240 || raw.starts_with(&verbatim) {
        out.extend(&raw);
    } else if raw.starts_with(&slashes) {
        out.extend(r"\\?\UNC\".encode_utf16());
        out.extend(&raw[2..]);
    } else {
        out.extend(&verbatim);
        out.extend(&raw);
    }
    out.push(0);
    Ok(out)
}

fn move_file(from: &Path, to: &Path, flags: u32) -> io::Result<()> {
    let (f, t) = (wide(from)?, wide(to)?);
    // SAFETY: both strings are NUL-terminated and outlive the call.
    match unsafe { MoveFileExW(f.as_ptr(), t.as_ptr(), flags) } {
        0 => Err(io::Error::last_os_error()),
        _ => Ok(()),
    }
}

/// Fails if `to` exists (`std::fs::rename` would overwrite it).
pub fn move_no_replace(from: &Path, to: &Path) -> io::Result<()> {
    move_file(from, to, MOVEFILE_WRITE_THROUGH)
}

pub fn move_replace(from: &Path, to: &Path) -> io::Result<()> {
    move_file(from, to, MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH)
}

pub fn already_exists(e: &io::Error) -> bool {
    matches!(e.raw_os_error(), Some(80) | Some(183))
}

/// Another program (often a virus scanner) has the file open for the moment.
pub fn is_busy(e: &io::Error) -> bool {
    matches!(e.raw_os_error(), Some(32) | Some(33))
}

/// Volume serial number and file number.
pub type FileId = (u32, u64);

pub fn file_id(p: &Path) -> io::Result<FileId> {
    let f = std::fs::File::open(p)?;
    // SAFETY: the handle is open, and the structure is plain integers.
    unsafe {
        let mut i: BY_HANDLE_FILE_INFORMATION = std::mem::zeroed();
        if GetFileInformationByHandle(f.as_raw_handle() as _, &mut i) == 0 {
            return Err(io::Error::last_os_error());
        }
        let number = (i.nFileIndexHigh as u64) << 32 | i.nFileIndexLow as u64;
        Ok((i.dwVolumeSerialNumber, number))
    }
}

pub fn free_space(dir: &Path) -> Option<u64> {
    let w = wide(dir).ok()?;
    let mut free = 0u64;
    // SAFETY: valid string; the optional outputs may be null.
    let ok = unsafe {
        GetDiskFreeSpaceExW(
            w.as_ptr(),
            &mut free,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    (ok != 0).then_some(free)
}

/// The user's Downloads folder. Only looks it up; creates nothing.
pub fn downloads_dir() -> Option<PathBuf> {
    let mut p: *mut u16 = std::ptr::null_mut();
    // SAFETY: on success `p` is a NUL-terminated string that we free below;
    // freeing null (on failure) is allowed.
    unsafe {
        let hr = SHGetKnownFolderPath(&FOLDERID_Downloads, 0, std::ptr::null_mut(), &mut p);
        let out = if hr >= 0 && !p.is_null() {
            let mut n = 0;
            while *p.add(n) != 0 {
                n += 1;
            }
            let s = std::ffi::OsString::from_wide(std::slice::from_raw_parts(p, n));
            Some(PathBuf::from(s))
        } else {
            None
        };
        CoTaskMemFree(p as *const _);
        out
    }
    .or_else(|| std::env::var_os("USERPROFILE").map(|h| PathBuf::from(h).join("Downloads")))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LocalTime {
    pub year: u16,
    pub month: u8,
    pub day: u8,
    /// Minutes since local midnight.
    pub minute: u16,
}

pub fn local_time() -> LocalTime {
    // SAFETY: SYSTEMTIME is plain integers, so all-zero is valid.
    let t = unsafe {
        let mut t: SYSTEMTIME = std::mem::zeroed();
        GetLocalTime(&mut t);
        t
    };
    LocalTime {
        year: t.wYear,
        month: t.wMonth as u8,
        day: t.wDay as u8,
        minute: t.wHour * 60 + t.wMinute,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::util::testutil::TempDir;

    #[test]
    fn move_never_overwrites() {
        let d = TempDir::new();
        let (a, b) = (d.path().join("a"), d.path().join("b"));
        std::fs::write(&a, "new").unwrap();
        std::fs::write(&b, "old").unwrap();
        assert!(already_exists(&move_no_replace(&a, &b).unwrap_err()));
        assert_eq!(std::fs::read(&b).unwrap(), b"old");
        move_replace(&a, &b).unwrap();
        assert_eq!(std::fs::read(&b).unwrap(), b"new");
    }

    #[test]
    fn long_paths() {
        let d = TempDir::new();
        let long = d.path().join("x".repeat(120)).join("y".repeat(120));
        std::fs::create_dir_all(&long).unwrap();
        std::fs::write(long.join("a"), "1").unwrap();
        move_no_replace(&long.join("a"), &long.join("b")).unwrap();
        assert!(long.join("b").exists());
    }

    #[test]
    fn lookups() {
        assert!(free_space(&std::env::temp_dir()).unwrap() > 0);
        assert!(downloads_dir().unwrap().is_absolute());
        let t = local_time();
        assert!(t.year >= 2026 && (1..=12).contains(&t.month) && t.minute < 1440);
    }
}
