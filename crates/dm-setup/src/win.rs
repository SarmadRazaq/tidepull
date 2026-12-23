//! Small Win32 helpers shared by the other modules.
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};
use std::time::{Duration, Instant};
use windows_sys::core::GUID;
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Storage::FileSystem::*;
use windows_sys::Win32::System::Com::CoTaskMemFree;
use windows_sys::Win32::System::LibraryLoader::*;
use windows_sys::Win32::System::SystemInformation::{GetSystemDirectoryW, GetWindowsDirectoryW};
use windows_sys::Win32::System::Threading::*;
use windows_sys::Win32::UI::Shell::SHGetKnownFolderPath;

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().filter(|&c| c != 0).chain([0]).collect()
}
pub fn wide_path(p: &Path) -> Vec<u16> {
    let units = p.as_os_str().encode_wide();
    units.filter(|&c| c != 0).chain([0]).collect()
}
pub fn from_wide(b: &[u16]) -> String {
    let n = b.iter().position(|&c| c == 0).unwrap_or(b.len());
    String::from_utf16_lossy(&b[..n])
}
/// Nothing may be loaded from the folder the setup was downloaded to. Imports that are
/// resolved before `main` are covered by the `imports` check of setup-tools.
pub fn harden() {
    unsafe {
        SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32);
        SetDllDirectoryW([0u16].as_ptr());
    }
}
fn folder_of(f: unsafe extern "system" fn(*mut u16, u32) -> u32) -> PathBuf {
    let mut b = [0u16; 300];
    unsafe { f(b.as_mut_ptr(), b.len() as u32) };
    from_wide(&b).into()
}
pub fn system_dir() -> PathBuf {
    folder_of(GetSystemDirectoryW)
}
pub fn windows_dir() -> PathBuf {
    folder_of(GetWindowsDirectoryW)
}
pub fn known_folder(id: &GUID) -> Option<PathBuf> {
    unsafe {
        let mut s = null_mut();
        let r = SHGetKnownFolderPath(id, 0, null_mut(), &mut s);
        let p = (r >= 0 && !s.is_null()).then(|| {
            let n = (0..).take_while(|&i| *s.add(i) != 0).count();
            from_wide(std::slice::from_raw_parts(s, n)).into()
        });
        CoTaskMemFree(s as *const _);
        p
    }
}

pub fn is_link(m: &std::fs::Metadata) -> bool {
    m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}
/// Without the `\\?\` that `canonicalize` puts in front.
pub fn plain(p: &Path) -> PathBuf {
    let s = p.to_string_lossy();
    match s.strip_prefix(r"\\?\") {
        Some(r) if r.as_bytes().get(1) == Some(&b':') => r.into(),
        _ => p.into(),
    }
}
/// Compares as Windows does, near enough: without regard to case.
pub fn same_path(a: &Path, b: &Path) -> bool {
    let n = |p: &Path| {
        let s = plain(p).to_string_lossy().to_lowercase().replace('/', "\\");
        s.trim_end_matches('\\').to_owned()
    };
    n(a) == n(b)
}
/// The same file or folder, even when one name goes through a link or a short name.
pub fn same_place(a: &Path, b: &Path) -> bool {
    let c = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.into());
    same_path(a, b) || same_path(&c(a), &c(b))
}

fn busy(e: &io::Error) -> bool {
    matches!(e.raw_os_error(), Some(5) | Some(32) | Some(33))
}
/// Virus scanners hold new files open for a moment.
pub fn patient<T>(limit: Duration, mut f: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    let end = Instant::now() + limit;
    loop {
        match f() {
            Err(e) if busy(&e) && Instant::now() < end => {
                std::thread::sleep(Duration::from_millis(100))
            }
            r => return r,
        }
    }
}
/// Fails if `to` exists. Works between drives. Running programs can be moved, not replaced.
pub fn move_file(from: &Path, to: &Path) -> io::Result<()> {
    move_as(from, to, MOVEFILE_COPY_ALLOWED)
}
/// For a running program: "moved" to another drive it would be copied and stay.
pub fn move_on_drive(from: &Path, to: &Path) -> io::Result<()> {
    move_as(from, to, 0)
}
/// Puts `from` in the place of `to` in one step: at every moment there is a whole file there.
/// Fails if `to` is a running program.
pub fn replace_file(from: &Path, to: &Path) -> io::Result<()> {
    move_as(from, to, MOVEFILE_COPY_ALLOWED | MOVEFILE_REPLACE_EXISTING)
}
fn move_as(from: &Path, to: &Path, how: u32) -> io::Result<()> {
    let (f, t) = (wide_path(from), wide_path(to));
    let how = how | MOVEFILE_WRITE_THROUGH;
    match unsafe { MoveFileExW(f.as_ptr(), t.as_ptr(), how) } {
        0 => Err(io::Error::last_os_error()),
        _ => Ok(()),
    }
}
/// A running program's file cannot be opened for writing.
pub fn in_use(exe: &Path) -> bool {
    let r = std::fs::OpenOptions::new()
        .access_mode(GENERIC_WRITE)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
        .open(exe);
    r.is_err_and(|e| e.raw_os_error() == Some(32))
}

/// No clean-up of any kind.
pub fn end_now(code: u32) {
    unsafe { TerminateProcess(GetCurrentProcess(), code) };
}

pub struct Process(pub HANDLE);
impl Drop for Process {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.0) };
    }
}
impl Process {
    pub fn open(pid: u32) -> Option<Process> {
        let rights = PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE;
        let h = unsafe { OpenProcess(rights, 0, pid) };
        (!h.is_null()).then_some(Process(h))
    }
    pub fn exe(&self) -> Option<PathBuf> {
        let mut b = vec![0u16; 32768];
        let mut n = b.len() as u32;
        let ok = unsafe { QueryFullProcessImageNameW(self.0, 0, b.as_mut_ptr(), &mut n) };
        (ok != 0).then(|| from_wide(&b[..n as usize]).into())
    }
    pub fn ended(&self, wait: Duration) -> bool {
        unsafe { WaitForSingleObject(self.0, wait.as_millis() as u32) == WAIT_OBJECT_0 }
    }
}
/// Some = no other setup is at work.
pub fn claim(name: &str) -> Option<Process> {
    unsafe {
        let h = CreateMutexW(null(), 0, wide(name).as_ptr());
        let other = GetLastError() == ERROR_ALREADY_EXISTS;
        (!h.is_null()).then_some(Process(h)).filter(|_| !other)
    }
}
pub fn today() -> String {
    use windows_sys::Win32::System::SystemInformation::GetLocalTime;
    unsafe {
        let mut t: SYSTEMTIME = std::mem::zeroed();
        GetLocalTime(&mut t);
        format!("{:04}{:02}{:02}", t.wYear, t.wMonth, t.wDay)
    }
}
