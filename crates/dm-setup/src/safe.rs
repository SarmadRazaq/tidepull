//! Which folders may be installed to, and deleting that cannot leave the install folder.
use crate::places::Places;
use crate::win::{self, known_folder, same_path};
use std::ffi::c_void;
use std::io;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::path::{Component, Path, PathBuf, Prefix};
use windows_sys::Win32::Storage::FileSystem::*;
use windows_sys::Win32::UI::Shell::*;

fn plain_name(n: &str) -> bool {
    let stem = n.split('.').next().unwrap_or("").trim_end().to_uppercase();
    let device = matches!(&*stem, "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$")
        || ["COM", "LPT"].iter().any(|d| {
            let rest = stem.strip_prefix(d).map(|r| r.chars().collect::<Vec<_>>());
            rest.is_some_and(|r| r.len() == 1 && "0123456789¹²³".contains(r[0]))
        });
    !n.is_empty()
        && !device
        && !n.ends_with(['.', ' '])
        && !n.starts_with(' ')
        && !n.contains(|c: char| c < ' ' || "<>:\"/\\|?*".contains(c))
}
/// A path inside the install folder as setup writes it in its list: `a\b.c`, nothing clever.
pub fn valid_rel(rel: &str) -> bool {
    rel.len() < 200 && rel.split('\\').all(plain_name)
}
fn below(p: &Path, dir: &Path) -> bool {
    let low = |p: &Path| PathBuf::from(win::plain(p).to_string_lossy().to_lowercase());
    low(p).starts_with(low(dir))
}

/// Folders that hold other things: neither they nor a folder above them can be ours.
fn precious() -> Vec<PathBuf> {
    let ids = [
        FOLDERID_ProgramFiles,
        FOLDERID_ProgramFilesX86,
        FOLDERID_ProgramFilesCommon,
        FOLDERID_ProgramData,
        FOLDERID_Profile,
        FOLDERID_LocalAppData,
        FOLDERID_RoamingAppData,
        FOLDERID_LocalAppDataLow,
        FOLDERID_UserProgramFiles,
        FOLDERID_Desktop,
        FOLDERID_Documents,
        FOLDERID_Downloads,
        FOLDERID_Music,
        FOLDERID_Pictures,
        FOLDERID_Videos,
        FOLDERID_Programs,
        FOLDERID_StartMenu,
        FOLDERID_Startup,
        FOLDERID_Public,
        FOLDERID_SkyDrive,
    ];
    let mut v: Vec<PathBuf> = ids.iter().filter_map(known_folder).collect();
    v.push(std::env::temp_dir());
    v
}
fn dangerous(p: &Path, places: &Places) -> Option<&'static str> {
    if p.parent().is_none() {
        return Some("A whole drive cannot be used. Choose a folder on it.");
    }
    if below(p, &win::windows_dir()) || below(&win::windows_dir(), p) {
        return Some("The Windows folder cannot be used.");
    }
    if precious().iter().any(|q| below(q, p)) {
        return Some("This folder is used by Windows for other things. Choose a folder inside it.");
    }
    if below(p, &places.data) || below(&places.data, p) {
        return Some("Tidepull keeps its settings there. Choose another folder.");
    }
    None
}

/// Checks a folder for installing to or removing from. Does not look at its contents.
pub fn check_dir(raw: &str, places: &Places) -> Result<PathBuf, String> {
    let full = || "Give the full path of a folder, such as D:\\Programs\\Tidepull.".to_owned();
    let p = Path::new(raw.trim());
    let drive = |p: &Path| {
        matches!(p.components().next(),
            Some(Component::Prefix(x)) if matches!(x.kind(), Prefix::Disk(_)))
    };
    if !p.is_absolute() || !drive(p) {
        return Err(full());
    }
    // Before Windows tidies the path, which would hide "..." or a trailing dot.
    let rest = p.components().skip(2);
    for c in rest {
        match c {
            Component::ParentDir => {}
            Component::Normal(n) if n.to_str().is_some_and(plain_name) => {}
            _ => return Err("The folder name is not valid.".into()),
        }
    }
    let p = std::path::absolute(p).map_err(|_| full())?;
    if p.as_os_str().len() > 150 {
        return Err("The folder path is too long.".into());
    }
    if let Some(e) = dangerous(&p, places) {
        return Err(e.into());
    }
    // The same questions for where links on the way really lead.
    let real = real_path(&p).map_err(|e| format!("The folder cannot be used: {e}"))?;
    if !drive(&real) {
        return Err("A network folder cannot be used.".into());
    }
    if let Some(e) = dangerous(&real, places) {
        return Err(e.into());
    }
    if std::fs::symlink_metadata(&p).is_ok_and(|m| win::is_link(&m)) {
        return Err("The folder is a link to another one. Choose a real folder.".into());
    }
    if places.test.as_ref().is_some_and(|t| !below(&p, &t.root)) {
        return Err("Test mode installs only inside the test folder.".into());
    }
    Ok(p)
}
/// Resolves links in the part of the path that exists.
fn real_path(p: &Path) -> io::Result<PathBuf> {
    for a in p.ancestors() {
        match a.canonicalize() {
            Ok(c) => {
                let rest = p.strip_prefix(a).unwrap_or(Path::new(""));
                return Ok(win::plain(&c).join(rest));
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::NotFound,
        "the drive does not exist",
    ))
}

/// Makes the folders above `rel` and refuses any that is a link, so nothing is written elsewhere.
pub fn make_parents(root: &Path, rel: &str, mut made: impl FnMut(&Path)) -> io::Result<()> {
    let mut p = root.to_path_buf();
    let Some((dirs, _)) = rel.rsplit_once('\\') else {
        return Ok(());
    };
    for d in dirs.split('\\') {
        p.push(d);
        match std::fs::symlink_metadata(&p) {
            Ok(m) if m.is_dir() && !win::is_link(&m) => {}
            Ok(_) => return Err(io::Error::other("a link or file is in the way")),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                std::fs::create_dir(&p)?;
                made(&p);
            }
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

fn final_path(f: &std::fs::File) -> io::Result<PathBuf> {
    let mut b = vec![0u16; 32768];
    let n = unsafe {
        GetFinalPathNameByHandleW(f.as_raw_handle() as _, b.as_mut_ptr(), b.len() as u32, 0)
    };
    match n as usize {
        0 => Err(io::Error::last_os_error()),
        n if n >= b.len() => Err(io::ErrorKind::InvalidData.into()),
        n => Ok(win::from_wide(&b[..n]).into()),
    }
}
/// Opens a folder below `root` and checks that it is that very folder and no link. While the
/// result lives, nobody can rename it or put a link in its place.
pub fn hold(root: &Path, rel: &str) -> io::Result<std::fs::File> {
    let expect = root.canonicalize()?.join(rel);
    let f = std::fs::OpenOptions::new()
        .access_mode(FILE_LIST_DIRECTORY | FILE_READ_ATTRIBUTES)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(root.join(rel))?;
    let m = f.metadata()?;
    if !m.is_dir() || win::is_link(&m) || !same_path(&final_path(&f)?, &expect) {
        return Err(io::Error::other("a link or file is in place of the folder"));
    }
    Ok(f)
}
/// Deletes one file or empty folder below `root`. The open handle is checked to be exactly
/// that item, so a link put anywhere on the way cannot lead the delete elsewhere.
/// Missing counts as done.
pub fn delete(root: &Path, rel: &str) -> io::Result<()> {
    if !valid_rel(rel) {
        return Err(io::Error::other("not a path inside the folder"));
    }
    let real = root.canonicalize()?;
    delete_item(&root.join(rel), &real.join(rel))
}
pub fn delete_root(root: &Path) -> io::Result<()> {
    delete_item(root, &root.canonicalize()?)
}
fn delete_item(p: &Path, expect: &Path) -> io::Result<()> {
    let open = std::fs::OpenOptions::new()
        .access_mode(DELETE | FILE_READ_ATTRIBUTES)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(p);
    let f = match open {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        r => r?,
    };
    if win::is_link(&f.metadata()?) || !same_path(&final_path(&f)?, expect) {
        return Err(io::Error::other("a link leads out of the folder"));
    }
    let set = |class, p: *const c_void, n: usize| unsafe {
        SetFileInformationByHandle(f.as_raw_handle() as _, class, p, n as u32) != 0
    };
    let how = FILE_DISPOSITION_INFO_EX {
        Flags: FILE_DISPOSITION_FLAG_DELETE
            | FILE_DISPOSITION_FLAG_POSIX_SEMANTICS
            | FILE_DISPOSITION_FLAG_IGNORE_READONLY_ATTRIBUTE,
    };
    let n = size_of::<FILE_DISPOSITION_INFO_EX>();
    if set(FileDispositionInfoEx, &how as *const _ as _, n) {
        return Ok(());
    }
    let e = io::Error::last_os_error();
    // Drives other than NTFS know only the older request.
    if matches!(e.raw_os_error(), Some(1) | Some(50) | Some(87)) {
        let del = 1u8;
        if set(FileDispositionInfo, &del as *const _ as _, 1) {
            return Ok(());
        }
        return Err(io::Error::last_os_error());
    }
    Err(e)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::args::Test;

    fn places(root: &Path) -> Places {
        let t = Test {
            reg: format!("{}\\none", crate::places::TEST_KEY),
            root: root.into(),
            ..Test::default()
        };
        Places::new(Some(&t)).unwrap()
    }
    #[test]
    fn names_in_the_list() {
        for ok in [
            "Tidepull.exe",
            r"extension\icons\a-1.png",
            "é ü.txt",
            "日本.js",
        ] {
            assert!(valid_rel(ok), "{ok}");
        }
        for bad in [
            "",
            ".",
            "..",
            r"..\x",
            r"a\..\..\x",
            r"\x",
            r"C:\x",
            "C:x",
            "a/b",
            r"a\\b",
            "a:b",
            "x.",
            "x ",
            "NUL",
            r"a\con.txt",
            "com1.log",
            "a\nb",
            r"a\",
            "x*",
        ] {
            assert!(!valid_rel(bad), "{bad:?}");
        }
    }
    #[test]
    fn dangerous_folders() {
        let p = places(&std::env::temp_dir().join("tp-none"));
        let win = win::windows_dir();
        let mut bad: Vec<PathBuf> = vec!["C:\\".into(), win.clone(), win.join("Tidepull")];
        bad.extend(precious());
        bad.extend(precious().iter().filter_map(|q| Some(q.parent()?.into())));
        bad.push(p.data.clone());
        bad.push(p.data.join("x"));
        for b in &bad {
            let r = check_dir(&b.to_string_lossy(), &p);
            assert!(
                r.as_ref().is_err_and(|e| !e.contains("Test mode")),
                "{b:?} {r:?}"
            );
        }
        for b in [
            "",
            "x",
            "C:",
            "C:x",
            r"\x",
            r"\\srv\share\x",
            r"\\?\C:\x",
            r"\\.\C:\x",
            r"C:\a\..",
            r"C:\a\...",
            r"C:\a.\b",
            r"C:\a:b",
            r"C:\nul\x",
            r"C:\a\..\Windows\x",
            "C:\\a?b",
            r"C:\WINDOWS\..\windows\System32\x",
            "1:\\x",
        ] {
            let r = check_dir(b, &p);
            assert!(
                r.as_ref().is_err_and(|e| !e.contains("Test mode")),
                "{b:?} {r:?}"
            );
        }
        let e = check_dir(r"C:\Elsewhere\Tidepull", &p).unwrap_err();
        assert!(e.contains("Test mode"), "{e}");
    }
}
