//! Removing an installation: only what its list names, and only inside its folder.
use crate::install::{self, our_shortcut, Manifest, MANIFEST};
use crate::places::{Browser, Places};
use crate::safe::{self, check_dir};
use crate::win::{patient, same_path};
use crate::*;
use std::fs;
use std::io;
use std::path::PathBuf;
use std::time::Duration;

const RETRY: Duration = Duration::from_secs(3);

pub fn check(raw: &str, p: &Places) -> Res<PathBuf> {
    let dir = check_dir(raw, p).map_err(|t| Fail::new(code::FOLDER, t))?;
    if Manifest::read(&dir).is_none() {
        let t = format!("Tidepull is not installed in\n{}", dir.display());
        return Err(Fail::new(code::FOLDER, t));
    }
    Ok(dir)
}
/// What was kept because setup did not put it there, for the last page.
#[derive(Debug, Default)]
pub struct Kept {
    pub folder: Option<PathBuf>,
    pub data: Option<PathBuf>,
}

/// Tidepull must be closed.
pub fn uninstall(p: &Places, dir: &Path, delete_data: bool, log: &Log) -> Res<Kept> {
    log.line(format!("removing {}", dir.display()));
    let Some(list) = Manifest::read(dir) else {
        return Err(Fail::new(
            code::FOLDER,
            "The list of installed files is gone.",
        ));
    };
    let reg_fail = |e: io::Error| {
        Fail::new(
            code::FAILED,
            format!("The registry could not be changed: {e}."),
        )
    };

    if let Err(e) = install::note_removal(p, dir, &list) {
        log.line(format!("the list could not be changed: {e}"));
    }

    // First what points here, so nothing is left that starts a missing program.
    for b in Browser::ALL {
        if p.connected(b, dir) {
            reg::delete_key(&p.host_key(b)).map_err(reg_fail)?;
            reg::delete_if_empty(&p.hosts_key(b));
            log.line(format!("{} disconnected", b.name()));
            p.step();
        }
    }
    if install::starts_at_login(p, dir) {
        reg::delete_value(&p.run_key(), PRODUCT).map_err(reg_fail)?;
        p.step();
    }
    for s in p.shortcuts().into_iter().flatten() {
        if our_shortcut(&s, dir) {
            let r = patient(RETRY, || fs::remove_file(&s));
            r.map_err(|e| Fail::io("This shortcut could not be removed:", &s, &e))?;
            p.step();
        }
    }

    let mut failed = None;
    // The uninstaller goes last: with it, a failed attempt can be repeated.
    let last = |f: &&String| f.eq_ignore_ascii_case(UNINSTALL_EXE);
    for f in list.files.iter().filter(|f| !last(f)) {
        if let Err(e) = patient(RETRY, || safe::delete(dir, f)).or_else(|e| match f == HOST_EXE {
            true => aside(p, dir, f, log).map_err(|_| e),
            false => Err(e),
        }) {
            log.line(format!("could not delete {f}: {e}"));
            failed.get_or_insert((dir.join(f), e));
        }
        p.step();
    }
    // yt-dlp updates itself: the next one is written beside it, and the one before is renamed.
    let tool = list.files.iter().find(|f| f.eq_ignore_ascii_case(YTDLP));
    for f in tool
        .iter()
        .flat_map(|t| [format!("{t}.old"), format!("{t}.new")])
    {
        if let Err(e) = patient(RETRY, || safe::delete(dir, &f)) {
            failed.get_or_insert((dir.join(&f), e));
        }
        p.step();
    }
    for n in install::work_folders(dir) {
        if let Err(e) = remove_work(p, dir, &n, log) {
            failed.get_or_insert((dir.join(&n), e));
        }
        p.step();
    }
    if let Some((f, e)) = failed {
        return Err(Fail::io("This file could not be removed:", &f, &e));
    }
    for d in list.dirs.iter().rev() {
        let _ = safe::delete(dir, d); // stays if someone else put a file there
        p.step();
    }
    for f in list.files.iter().filter(last) {
        let r = patient(RETRY * 3, || safe::delete(dir, f));
        r.map_err(|e| Fail::io("This file could not be removed:", &dir.join(f), &e))?;
        p.step();
    }
    let key = p.uninstall_key();
    let place = reg::get_text(&key, "InstallLocation");
    if place.is_some_and(|l| same_path(Path::new(&l), dir)) {
        reg::delete_key(&key).map_err(reg_fail)?;
        p.step();
    }
    patient(RETRY, || safe::delete(dir, MANIFEST))
        .map_err(|e| Fail::io("This file could not be removed:", &dir.join(MANIFEST), &e))?;
    p.step();
    let mut kept = Kept::default();
    if patient(Duration::from_secs(1), || safe::delete_root(dir)).is_err() && dir.exists() {
        log.line("the folder is kept: it holds other files");
        kept.folder = Some(dir.into());
    }
    if delete_data {
        kept.data = remove_data(&p.data, log)?;
    }
    sweep(p, log);
    log.line("removed");
    Ok(kept)
}
/// Removes a working folder that setup left. A browser may still run an old host in it.
fn remove_work(p: &Places, dir: &Path, name: &str, log: &Log) -> io::Result<()> {
    if fs::symlink_metadata(dir.join(name)).is_ok_and(|m| win::is_link(&m) || !m.is_dir()) {
        log.line(format!("{name} is not a folder of ours and stays"));
        return Ok(());
    }
    if install::remove_work(dir, name).is_ok() {
        return Ok(());
    }
    let held = safe::hold(dir, name)?;
    for f in fs::read_dir(dir.join(name))?.flatten() {
        if let Some(f) = f.file_name().to_str() {
            let _ = aside(p, dir, &format!("{name}\\{f}"), log);
        }
    }
    drop(held);
    patient(RETRY, || install::remove_work(dir, name))
}
/// A browser may still be running the host. A running program cannot be deleted, but it can be
/// moved out of the way on the same drive; `sweep` deletes it later. The folder is held while
/// that happens, so that no link can take its place and lead to someone else's program.
fn aside(p: &Places, dir: &Path, rel: &str, log: &Log) -> io::Result<()> {
    let _held = safe::hold(dir, rel.rsplit_once('\\').map_or("", |r| r.0))?;
    let f = dir.join(rel);
    let m = fs::symlink_metadata(&f)?;
    if !m.is_file() || win::is_link(&m) || !win::in_use(&f) {
        return Err(io::Error::other("not a running program"));
    }
    let to = p.temp.join(format!("tidepull-old-{:x}.exe", unique()));
    fs::create_dir_all(&p.temp)?;
    win::move_on_drive(&f, &to)?;
    log.line(format!(
        "{} still runs and was moved to {}",
        f.display(),
        to.display()
    ));
    Ok(())
}
/// The names `aside` and `start_copy` give, and no others.
fn copy_name(n: &str) -> bool {
    let hex = |s: &str| {
        (1..=32).contains(&s.len()) && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    };
    let digits = |s: &str| (1..=10).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_digit());
    let Some(n) = n.strip_suffix(".exe") else {
        return false;
    };
    match n.strip_prefix("tidepull-uninstall-") {
        Some(r) => r.split_once('-').is_some_and(|(a, b)| digits(a) && hex(b)),
        None => n.strip_prefix("tidepull-old-").is_some_and(hex),
    }
}
/// Says so itself, in its version resource. Nothing of it is run.
fn made_by_us(exe: &Path) -> bool {
    let v = resource::of_file(exe, resource::RT_VERSION, &resource::Id::Number(1));
    let units = |s: &str| {
        s.encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect::<Vec<u8>>()
    };
    let has = |v: &[u8], s: &str| v.windows(units(s).len()).any(|w| w == units(s));
    v.is_ok_and(|v| v.is_some_and(|v| has(&v, "ProductName") && has(&v, "Tidepull")))
}
/// Deletes copies of ours that earlier runs left in the temporary folder: hosts that still ran
/// then, and an uninstaller that did not vanish. Young ones may be about to start.
pub fn sweep(p: &Places, log: &Log) {
    let all = fs::read_dir(&p.temp).into_iter().flatten().flatten();
    for n in all.filter_map(|e| e.file_name().into_string().ok()) {
        let f = p.temp.join(&n);
        let old = || {
            let m = fs::symlink_metadata(&f).ok()?;
            let real = m.is_file() && !win::is_link(&m);
            Some(real && m.modified().ok()?.elapsed().ok()? > Duration::from_secs(600))
        };
        if copy_name(&n) && old() == Some(true) && made_by_us(&f) {
            match safe::delete(&p.temp, &n) {
                Ok(()) => log.line(format!("deleted the old copy {}", f.display())),
                Err(e) => log.line(format!("{} stays: {e}", f.display())),
            }
        }
    }
}

/// Settings, the list and unfinished downloads, by the names the engine and the window use.
/// Anything else in there stays, above all finished downloads.
fn remove_data(data: &Path, log: &Log) -> Res<Option<PathBuf>> {
    if !data.is_dir() {
        return Ok(None);
    }
    let fail = |at: &Path, e: io::Error| Fail::io("This could not be deleted:", at, &e);
    let lock = data.join("engine.lock");
    if lock.exists() {
        use std::os::windows::fs::OpenOptionsExt;
        // The engine holds it for as long as it runs, whichever copy of the program it is.
        let f = fs::OpenOptions::new().write(true).share_mode(0).open(&lock);
        f.map_err(|e| fail(&lock, e))?;
    }
    let del = |rel: &str| {
        let r = patient(RETRY, || safe::delete(data, rel));
        r.map_err(|e| fail(&data.join(rel), e))
    };
    let names = |d: PathBuf| {
        let real = fs::symlink_metadata(&d).is_ok_and(|m| m.is_dir() && !win::is_link(&m));
        let all = real.then(|| fs::read_dir(d).ok()).flatten();
        let all = all.into_iter().flatten().flatten();
        all.filter_map(|e| e.file_name().into_string().ok())
            .collect::<Vec<_>>()
    };
    let number = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    for id in names(data.join("downloads")) {
        if !number(&id) {
            continue;
        }
        let folder = format!("downloads\\{id}");
        if let Some(part) = unfinished_part(&data.join(&folder), &id) {
            let r = patient(RETRY, || fs::remove_file(&part));
            r.map_err(|e| fail(&part, e))?;
        }
        for f in names(data.join(&folder)) {
            let seg = f.strip_prefix("seg-").and_then(|n| n.strip_suffix(".tmp"));
            if seg.is_some_and(number) || ["state.new", "state.bak", "state.json"].contains(&&*f) {
                del(&format!("{folder}\\{f}"))?;
            }
        }
        let _ = safe::delete(data, &folder);
    }
    let _ = safe::delete(data, "downloads");
    for n in ["settings", "queues", "secrets", "ui"] {
        for e in ["json", "bak", "new", "json.new", "json.bak"] {
            del(&format!("{n}.{e}"))?;
        }
    }
    del("engine.lock")?;
    let _ = safe::delete_root(data);
    let left = data.exists();
    log.line(match left {
        true => "settings deleted; other files in their folder are kept",
        false => "settings deleted",
    });
    Ok(left.then(|| data.into()))
}
/// While a download is put together, its `name.<id>.part` lies in the folder it is saved to.
/// The same rules as in the engine's store.rs decide whether a name can be such a file.
fn unfinished_part(folder: &Path, id: &str) -> Option<PathBuf> {
    let read = |n: &str| {
        let b = fs::read(folder.join(n)).ok()?;
        serde_json::from_slice::<serde_json::Value>(&b).ok()
    };
    let state = read("state.json").or_else(|| read("state.bak"))?;
    let part: PathBuf = state["assembly"]["part"].as_str()?.into();
    let dir = Path::new(state["dir"].as_str()?);
    let name = part.file_name()?.to_str()?.strip_suffix(".part")?;
    let mut ends = name.rsplit('.');
    let named = ends.next() == Some(id) || ends.next() == Some(id);
    let file = fs::symlink_metadata(&part).is_ok_and(|m| m.is_file() && !win::is_link(&m));
    (named && file && part.is_absolute() && part.parent() == Some(dir)).then_some(part)
}

/// The uninstaller cannot delete itself while it runs. It starts a copy in the temporary
/// folder and ends. The copy's file was opened as "delete when closed" and that handle is
/// handed on, first to the copy and at its end to a short-lived Windows program, so the copy
/// disappears once nothing uses it.
pub fn start_copy(p: &Places, dir: &Path, args: &[String]) -> Res<()> {
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Foundation::*;
    use windows_sys::Win32::Storage::FileSystem::*;
    let id = std::process::id();
    let copy = p
        .temp
        .join(format!("tidepull-uninstall-{id}-{:x}.exe", unique()));
    let fail = |e: io::Error| Fail::io("The uninstaller could not start from", &copy, &e);
    let me = std::env::current_exe().map_err(fail)?;
    fs::create_dir_all(&p.temp).map_err(fail)?;
    write_copy(&me, &copy).map_err(fail)?;
    let started = (|| {
        let f = patient(RETRY, || {
            fs::OpenOptions::new()
                .access_mode(GENERIC_READ | DELETE)
                .share_mode(FILE_SHARE_READ | FILE_SHARE_DELETE)
                .custom_flags(FILE_FLAG_DELETE_ON_CLOSE)
                .open(&copy)
        })?;
        let h = f.as_raw_handle();
        if unsafe { SetHandleInformation(h as _, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT) } == 0 {
            return Err(io::Error::last_os_error());
        }
        std::process::Command::new(&copy)
            .args(args)
            .arg(format!("/FROM={}", dir.display()))
            .arg(format!("/PARENT={id}"))
            .current_dir(win::system_dir())
            .spawn()
    })();
    if started.is_err() {
        let _ = fs::remove_file(&copy);
    }
    started.map(|_| ()).map_err(fail)
}
fn write_copy(from: &Path, to: &Path) -> io::Result<()> {
    let b = fs::read(from)?;
    // create_new: a file or link already lying in the shared folder is never used.
    let mut f = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(to)?;
    f.write_all(&b)
}
fn unique() -> u128 {
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    t.map_or(0, |d| d.as_nanos())
}
/// Called by the copy when it is done; see `start_copy`.
pub fn vanish() {
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};
    use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;
    // Waits about seven seconds by sending packets to this same computer. Windows does not try
    // again if the file is in use at the moment the last handle closes, as by a virus scanner
    // looking at a program that has just run. With two seconds that left 4 copies in 120 tries on
    // a busy computer, with seven none; `sweep` is there for the rest.
    let _ = Command::new(win::system_dir().join("ping.exe"))
        .args(["-n", "8", "127.0.0.1"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .current_dir(win::system_dir())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn();
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_real_part_files() {
        let d = std::env::temp_dir().join(format!("tp-part-{}", std::process::id()));
        fs::create_dir_all(d.join("7")).unwrap();
        fs::create_dir_all(d.join("out")).unwrap();
        for f in ["a.bin.7.part", "a.bin.7.2.part", "a.bin", "a.bin.8.part"] {
            fs::write(d.join("out").join(f), "x").unwrap();
        }
        let out = d.join("out");
        let try_one = |part: PathBuf, dir: &Path| {
            let v = serde_json::json!({"dir": dir, "assembly": {"part": part}});
            fs::write(d.join("7/state.json"), v.to_string()).unwrap();
            unfinished_part(&d.join("7"), "7").is_some()
        };
        assert!(try_one(out.join("a.bin.7.part"), &out));
        assert!(try_one(out.join("a.bin.7.2.part"), &out));
        assert!(!try_one(out.join("a.bin"), &out));
        assert!(!try_one(out.join("a.bin.8.part"), &out));
        assert!(!try_one(out.join("a.bin.7.part"), &d));
        assert!(!try_one(d.join("7/../out/a.bin.7.part"), &out));
        fs::remove_dir_all(&d).unwrap();
    }
}
