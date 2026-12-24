//! Installing and updating. Every step is written down so that a failure undoes all of them.
use crate::payload::Payload;
use crate::places::{Browser, Places};
use crate::reg::{self, Value};
use crate::safe::{self, check_dir, valid_rel};
use crate::win::{self, move_file, patient, same_path};
use crate::*;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;
use std::time::Duration;

pub const MANIFEST: &str = "install-manifest.json";
/// Working folders inside the install folder.
pub const NEW: &str = ".tidepull-new";
pub const OLD: &str = ".tidepull-old";
const RETRY: Duration = Duration::from_secs(3);

/// What setup put where. Uninstalling removes nothing that is not listed here.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Manifest {
    pub product: String,
    pub schema: u32,
    pub version: String,
    pub files: Vec<String>,
    /// Parents before children.
    pub dirs: Vec<String>,
    /// Only while setup or the uninstaller is at work. Found later, it tells that the work was
    /// cut off, and what the user had chosen.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending: Option<Pending>,
}
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Pending {
    desktop: bool,
    start_menu: bool,
    autostart: bool,
    browsers: Vec<String>,
}
impl Pending {
    fn new(c: &Choices) -> Pending {
        Pending {
            desktop: c.desktop,
            start_menu: c.start_menu,
            autostart: c.autostart,
            browsers: c.browsers.iter().map(|b| b.name().to_owned()).collect(),
        }
    }
}
impl Manifest {
    pub fn read(dir: &Path) -> Option<Manifest> {
        let p = dir.join(MANIFEST);
        let small = fs::symlink_metadata(&p).is_ok_and(|m| m.is_file() && m.len() < 4 << 20);
        let b = small.then(|| fs::read(&p).ok()).flatten()?;
        let mut m: Manifest = serde_json::from_slice(&b).ok()?;
        // The file may have been changed; only paths inside the folder count.
        m.files.retain(|f| valid_rel(f));
        m.dirs.retain(|f| valid_rel(f));
        (m.product == PRODUCT && m.schema == 1).then_some(m)
    }
    fn write(&self, at: &Path) -> std::io::Result<()> {
        write_new(at, &serde_json::to_vec_pretty(self)?)
    }
}
fn write_new(at: &Path, b: &[u8]) -> std::io::Result<()> {
    let mut f = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(at)?;
    f.write_all(b)?;
    f.sync_all()
}

#[derive(Clone, Debug)]
pub struct Choices {
    pub dir: PathBuf,
    pub desktop: bool,
    pub start_menu: bool,
    pub autostart: bool,
    pub browsers: Vec<Browser>,
}

/// An installation Windows knows about and that is still there.
pub struct Installed {
    pub dir: PathBuf,
    pub version: String,
}
pub fn installed(p: &Places) -> Option<Installed> {
    let dir: PathBuf = reg::get_text(&p.uninstall_key(), "InstallLocation")?.into();
    let version = Manifest::read(&dir)?.version;
    Some(Installed { dir, version })
}
/// The program a start-up entry starts.
pub fn run_target(p: &Places) -> Option<PathBuf> {
    let c = reg::get_text(&p.run_key(), PRODUCT)?;
    let exe = match c.strip_prefix('"') {
        Some(r) => r.split('"').next()?,
        None => c.split(" --").next()?,
    };
    Some(exe.into())
}
pub fn starts_at_login(p: &Places, dir: &Path) -> bool {
    run_target(p).is_some_and(|e| same_path(&e, &dir.join(APP_EXE)))
}
/// Names of the working folders. One that cannot be removed at once, because a browser still
/// runs the old host in it, keeps its name, and the next one gets a number.
pub fn is_work(name: &str) -> bool {
    [NEW, OLD].iter().any(|w| match name.strip_prefix(w) {
        Some("") => true,
        Some(n) => n
            .strip_prefix('-')
            .is_some_and(|n| !n.is_empty() && n.len() < 6 && n.bytes().all(|b| b.is_ascii_digit())),
        None => false,
    })
}
/// The working folders there are, whoever left them.
pub fn work_folders(dir: &Path) -> Vec<String> {
    let all = fs::read_dir(dir).into_iter().flatten().flatten();
    let names = all.filter_map(|e| e.file_name().into_string().ok());
    names.filter(|n| is_work(n)).collect()
}
/// Makes a working folder under a name nothing has yet.
fn make_work(dir: &Path, base: &str) -> std::io::Result<PathBuf> {
    let names = std::iter::once(base.to_owned()).chain((1..1000).map(|i| format!("{base}-{i}")));
    for n in names {
        match fs::create_dir(dir.join(&n)) {
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            r => return r.map(|_| dir.join(n)),
        }
    }
    Err(std::io::ErrorKind::AlreadyExists.into())
}
/// Which of the two names has our shortcut.
pub fn find_shortcut(names: &[PathBuf; 2], dir: &Path) -> Option<PathBuf> {
    names.iter().find(|l| our_shortcut(l, dir)).cloned()
}
pub fn our_shortcut(at: &Path, dir: &Path) -> bool {
    let t = at.is_file().then(|| shell::shortcut_target(at)).flatten();
    t.is_some_and(|t| win::same_place(&t, &dir.join(APP_EXE)))
}
/// What to do unless told otherwise: as before when updating, else the usual choices.
pub fn defaults(p: &Places) -> Choices {
    let cut_off = |d: &PathBuf| Manifest::read(d).is_some_and(|m| m.pending.is_some());
    let known = installed(p).map(|i| i.dir);
    match known.or_else(|| Some(p.default_dir.clone()).filter(cut_off)) {
        Some(dir) => present(p, dir),
        None => Choices {
            dir: p.default_dir.clone(),
            desktop: true,
            start_menu: true,
            autostart: false,
            browsers: Browser::OFFERED
                .into_iter()
                .filter(|b| p.present(*b))
                .collect(),
        },
    }
}
/// How the installation in `dir` is set up, or was meant to be when the work was cut off.
fn present(p: &Places, dir: PathBuf) -> Choices {
    if let Some(c) = Manifest::read(&dir).and_then(|m| m.pending) {
        let known = c.browsers.iter().filter_map(|b| Browser::from_name(b));
        return Choices {
            desktop: c.desktop,
            start_menu: c.start_menu,
            autostart: c.autostart,
            browsers: known.collect(),
            dir,
        };
    }
    let [d, s] = p.shortcuts().map(|l| find_shortcut(&l, &dir).is_some());
    let on = |b: &Browser| p.connected(*b, &dir);
    Choices {
        desktop: d,
        start_menu: s,
        autostart: starts_at_login(p, &dir),
        browsers: Browser::ALL.into_iter().filter(on).collect(),
        dir,
    }
}
/// Notes in the list that removing has begun, so that setup can bring back the same thing.
pub fn note_removal(p: &Places, dir: &Path, m: &Manifest) -> std::io::Result<()> {
    if m.pending.is_some() {
        return Ok(());
    }
    let mut m = m.clone();
    m.pending = Some(Pending::new(&present(p, dir.into())));
    let new = make_work(dir, NEW)?;
    p.step();
    let at = new.join(MANIFEST);
    let r = m.write(&at).and_then(|_| {
        p.step();
        patient(RETRY, || win::replace_file(&at, &dir.join(MANIFEST)))
    });
    p.step();
    let _ = fs::remove_file(&at);
    let _ = fs::remove_dir(&new);
    r
}
/// Can this folder be installed to? The answer is its full path.
pub fn check_target(raw: &str, p: &Places) -> Res<PathBuf> {
    let bad = |t: String| Fail::new(code::FOLDER, t);
    let dir = check_dir(raw, p).map_err(bad)?;
    if let Some(i) = installed(p).filter(|i| !win::same_place(&i.dir, &dir)) {
        return Err(bad(format!(
            "Tidepull is already installed in\n{}\n\nUpdate it there, or uninstall it first.",
            i.dir.display()
        )));
    }
    if Manifest::read(&dir).is_some() {
        return Ok(dir);
    }
    // Left by a first installation that was cut off.
    let work = |n: &std::ffi::OsStr| n.to_str().is_some_and(is_work);
    match fs::read_dir(&dir) {
        Ok(mut d) => match d.any(|e| !e.is_ok_and(|e| work(&e.file_name()))) {
            true => Err(bad(
                "This folder already holds other files. Choose an empty or a new folder.".into(),
            )),
            false => Ok(dir),
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(dir),
        Err(e) => Err(bad(format!("The folder cannot be used: {e}"))),
    }
}

enum Undo {
    /// Move it back, in the place of what is there now.
    Back {
        now: PathBuf,
        was: PathBuf,
    },
    Delete(PathBuf),
    RemoveDir(PathBuf),
    MakeDir(PathBuf),
    Key(String, Option<Vec<(String, Value)>>),
    Value(String, &'static str, Option<Value>),
}
struct Journal<'a> {
    steps: Vec<Undo>,
    places: &'a Places,
    log: &'a Log,
    /// The working folders of this run.
    new: PathBuf,
    old: PathBuf,
    count: u32,
}
impl Journal<'_> {
    /// A new name in the folder for what was replaced.
    fn spare(&mut self) -> PathBuf {
        self.count += 1;
        self.old.join(self.count.to_string())
    }
    /// Puts `staged` in the place of `at`, or takes `at` away, keeping what was there until the
    /// end. There is a whole file at `at` at every moment, unless a program runs from it: that
    /// can only be moved aside first, and is refused without `may_run`.
    fn put(&mut self, staged: Option<&Path>, at: &Path, may_run: bool) -> Res<()> {
        let fail = |e: std::io::Error| Fail::io("This file could not be replaced:", at, &e);
        let there = match fs::symlink_metadata(at) {
            Ok(m) if m.is_dir() => {
                return Err(fail(std::io::Error::other("a folder is in the way")))
            }
            Ok(m) => Some(m),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return Err(fail(e)),
        };
        if let Some(m) = there {
            let old = self.spare();
            let plain = !win::is_link(&m) && !m.permissions().readonly();
            if let Some(s) = staged.filter(|_| plain && !(may_run && win::in_use(at))) {
                patient(RETRY, || fs::copy(at, &old)).map_err(fail)?;
                self.places.step();
                // On a busy computer a scanner can take its time with a program just written.
                // The app is another matter: `put_closed` asks it to close and tries again.
                let asks = at.ends_with(APP_EXE) || at.ends_with(YTDLP);
                let limit = RETRY * if asks { 1 } else { 4 };
                match patient(limit, || win::replace_file(s, at)) {
                    Ok(()) => {
                        self.steps.push(Undo::Back {
                            now: old,
                            was: at.into(),
                        });
                        self.places.step();
                        return Ok(());
                    }
                    Err(e) => {
                        let _ = fs::remove_file(&old);
                        if !(may_run && win::in_use(at)) {
                            return Err(fail(e));
                        }
                    }
                }
            }
            patient(RETRY, || move_file(at, &old)).map_err(fail)?;
            self.steps.push(Undo::Back {
                now: old,
                was: at.into(),
            });
            self.places.step();
        }
        if let Some(s) = staged {
            patient(RETRY, || move_file(s, at)).map_err(fail)?;
            self.steps.push(Undo::Delete(at.into()));
            self.places.step();
        }
        Ok(())
    }
    /// Takes away what setup put at `p`, even if it was started in the meantime.
    fn clear(&mut self, p: &Path) -> std::io::Result<()> {
        match patient(RETRY, || fs::remove_file(p)) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(_) if win::in_use(p) => win::move_on_drive(p, &self.spare()),
            r => r,
        }
    }
    fn key(&mut self, key: String, new: Option<&[(&str, Value)]>) -> Res<()> {
        let fail = |e| registry(&key, e);
        self.steps.push(Undo::Key(key.clone(), reg::values(&key)));
        if let Some(v) = new {
            for (n, v) in v {
                reg::set(&key, n, v).map_err(fail)?;
                self.places.step();
            }
            return Ok(());
        }
        reg::delete_key(&key).map_err(fail)?;
        self.places.step();
        Ok(())
    }
    fn undo(&mut self) -> bool {
        let mut all = true;
        for s in std::mem::take(&mut self.steps).into_iter().rev() {
            let (what, r) = match s {
                Undo::Back { now, was } => {
                    let r = patient(RETRY, || win::replace_file(&now, &was)).or_else(|_| {
                        self.clear(&was)?;
                        move_file(&now, &was)
                    });
                    (was.display().to_string(), r)
                }
                Undo::Delete(p) => (p.display().to_string(), self.clear(&p)),
                Undo::RemoveDir(p) => (p.display().to_string(), fs::remove_dir(&p)),
                Undo::MakeDir(p) => (p.display().to_string(), fs::create_dir(&p)),
                Undo::Key(k, old) => {
                    let r = reg::delete_key(&k).and_then(|_| {
                        let mut old = old.into_iter().flatten();
                        old.try_for_each(|(n, v)| reg::set(&k, &n, &v))
                    });
                    (k, r)
                }
                Undo::Value(k, n, old) => {
                    let r = match old {
                        Some(v) => reg::set(&k, n, &v),
                        None => reg::delete_value(&k, n),
                    };
                    (k, r)
                }
            };
            if let Err(e) = r {
                all = false;
                self.log.line(format!("could not restore {what}: {e}"));
            }
        }
        all
    }
}
fn registry(key: &str, e: std::io::Error) -> Fail {
    let t = format!("The registry could not be changed:\n{key}\n\n{e}.");
    Fail::new(code::FAILED, t)
}

/// Installs into `c.dir`, which `check_target` has accepted. `close` asks a running Tidepull to
/// close and fails if it does not; the caller has done that once already, before the slow part.
pub fn install(
    p: &Places,
    pay: &Payload,
    c: &Choices,
    log: &Log,
    close: &dyn Fn() -> Res<()>,
    progress: &dyn Fn(u32),
) -> Res<()> {
    let dir = &c.dir;
    log.line(format!("installing {} to {}", pay.version, dir.display()));
    let mut j = Journal {
        steps: vec![],
        places: p,
        log,
        new: PathBuf::new(),
        old: PathBuf::new(),
        count: 0,
    };
    let r = steps(p, pay, c, &mut j, close, progress);
    match r {
        Ok(()) => {
            // Also those of runs that were cut off. A browser may still run an old host; its
            // file is then left for the next time.
            for n in work_folders(dir) {
                if let Err(e) = remove_work(dir, &n) {
                    log.line(format!("{n} is left for later: {e}"));
                }
                p.step();
            }
            crate::uninstall::sweep(p, log);
            log.line("installed");
            Ok(())
        }
        Err(mut f) => {
            log.line(format!("failed: {}", f.text));
            // The new folders go only after the old files are back.
            let made_dir = matches!(j.steps.first(), Some(Undo::RemoveDir(_)));
            let dirs: Vec<Undo> = if made_dir {
                let n = j
                    .steps
                    .iter()
                    .take_while(|s| matches!(s, Undo::RemoveDir(_)));
                let n = n.count();
                j.steps.drain(..n).collect()
            } else {
                vec![]
            };
            let all = j.undo();
            let _ = fs::remove_dir_all(&j.new);
            if all {
                let short = Duration::from_secs(2);
                if let Err(e) = patient(short, || fs::remove_dir_all(&j.old)) {
                    log.line(format!("{} is left for later: {e}", j.old.display()));
                }
                for d in dirs.into_iter().rev() {
                    if let Undo::RemoveDir(d) = d {
                        let _ = fs::remove_dir(d);
                    }
                }
            }
            f.text += if all {
                "\n\nEverything was put back as it was."
            } else {
                "\n\nNot everything could be put back. Run Setup again to repair Tidepull."
            };
            log.line(if all { "undone" } else { "undone in part" });
            Err(f)
        }
    }
}
pub fn remove_work(dir: &Path, name: &str) -> std::io::Result<()> {
    let d = dir.join(name);
    match fs::symlink_metadata(&d) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
        // remove_dir_all does not follow links inside; one in its own place is not ours.
        Ok(m) if win::is_link(&m) || !m.is_dir() => Err(std::io::Error::other("not a folder")),
        Ok(_) => fs::remove_dir_all(&d),
    }
}

fn steps(
    p: &Places,
    pay: &Payload,
    c: &Choices,
    j: &mut Journal,
    close: &dyn Fn() -> Res<()>,
    progress: &dyn Fn(u32),
) -> Res<()> {
    let dir = &c.dir;
    let cannot = |at: &Path, e| Fail::io("This could not be written:", at, &e);

    // The folder itself, remembering which parents are new.
    let mut absent: Vec<&Path> = dir.ancestors().take_while(|a| !a.exists()).collect();
    while let Some(d) = absent.pop() {
        fs::create_dir(d).map_err(|e| cannot(d, e))?;
        j.steps.push(Undo::RemoveDir(d.into()));
        p.step();
    }
    // What a run that was cut off had prepared only takes space. What it had replaced stays
    // until this one has succeeded.
    for n in work_folders(dir).iter().filter(|n| n.starts_with(NEW)) {
        let _ = remove_work(dir, n);
    }
    j.new = make_work(dir, NEW).map_err(|e| cannot(dir, e))?;
    p.step();
    j.old = make_work(dir, OLD).map_err(|e| cannot(dir, e))?;
    p.step();
    let new = j.new.clone();

    // Everything is written next to the old files first; that is what takes time and space.
    let extra = [
        (HOST_FILE.to_owned(), host_json(dir)),
        (FIREFOX_HOST_FILE.to_owned(), firefox_host_json(dir)),
        (
            GUIDE.to_owned(),
            guide(dir, &c.browsers, pay.has(FIREFOX_XPI)),
        ),
    ];
    let mut files: Vec<(&str, &[u8])> = pay.files.iter().map(|f| (&*f.0, f.1)).collect();
    files.extend(extra.iter().map(|f| (&*f.0, f.1.as_bytes())));
    // The uninstaller first, so that whatever is there can be removed. The app last: once it can
    // be started again, everything it needs is new.
    files.sort_by_key(|f| (f.0 == APP_EXE, f.0 == YTDLP, f.0 != UNINSTALL_EXE));
    let total: usize = files.iter().map(|f| f.1.len()).sum::<usize>().max(1);
    let mut done = 0;
    for (rel, b) in &files {
        let at = new.join(rel);
        safe::make_parents(&new, rel, |_| {})
            .and_then(|_| write_new(&at, b))
            .map_err(|e| cannot(&at, e))?;
        p.step();
        done += b.len();
        progress((done * 80 / total) as u32);
    }

    p.pause("staged");
    // From here on the folder is ours, even if the power fails half-way.
    let before = Manifest::read(dir);
    let mut now = Manifest {
        product: PRODUCT.into(),
        schema: 1,
        version: pay.version.clone(),
        files: files.iter().map(|f| f.0.to_owned()).collect(),
        dirs: vec![],
        pending: None,
    };
    for f in &now.files {
        for (i, _) in f.match_indices('\\') {
            if !now.dirs.iter().any(|d| d == &f[..i]) {
                now.dirs.push(f[..i].into());
            }
        }
    }
    let listed = |v: &[String], f: &str| v.iter().any(|x| x.eq_ignore_ascii_case(f));
    let mut both = now.clone();
    both.pending = Some(Pending::new(c));
    if let Some(b) = &before {
        both.version = b.version.clone();
        let old = b.files.iter().filter(|f| !listed(&now.files, f));
        both.files.extend(old.cloned());
        let old = b.dirs.iter().filter(|f| !listed(&now.dirs, f));
        both.dirs.extend(old.cloned());
    }
    let list = |m: &Manifest, j: &mut Journal, n: &str| {
        let at = new.join(n);
        m.write(&at).map_err(|e| cannot(&at, e))?;
        p.step();
        j.put(Some(&at), &dir.join(MANIFEST), false)
    };
    list(&both, j, "list-1")?;
    progress(83);

    let text = |p: &Path| Value::text(&p.to_string_lossy());
    let un = dir.join(UNINSTALL_EXE);
    // The place first: with it, setup finds even an entry that was cut off.
    let entry = [
        ("InstallLocation", text(dir)),
        ("DisplayName", Value::text(PRODUCT)),
        ("DisplayVersion", Value::text(&pay.version)),
        ("DisplayIcon", text(&dir.join(APP_EXE))),
        ("Publisher", Value::text("Tidepull")),
        ("InstallDate", Value::text(&win::today())),
        ("EstimatedSize", Value::number(total.div_ceil(1024) as u32)),
        (
            "UninstallString",
            Value::text(&format!("\"{}\"", un.display())),
        ),
        (
            "QuietUninstallString",
            Value::text(&format!("\"{}\" /S", un.display())),
        ),
        ("NoModify", Value::number(1)),
        ("NoRepair", Value::number(1)),
    ];
    for (rel, _) in &files {
        let mut made = vec![];
        let r = safe::make_parents(dir, rel, |d| made.push(d.to_path_buf()));
        let made_steps = made.into_iter().map(Undo::RemoveDir);
        // Never first: the steps for the install folder itself stay together in front.
        j.steps.extend(made_steps);
        r.map_err(|e| cannot(&dir.join(rel), e))?;
        let (staged, at) = (new.join(rel), dir.join(rel));
        match *rel {
            APP_EXE => put_app(p, j, close, dir, &staged)?,
            YTDLP if newer(&at, &staged) => {
                let l = "yt-dlp has updated itself; the newer one stays";
                j.log.line(l);
            }
            YTDLP => put_closed(j, close, dir, &staged, &at, &|| ())?,
            _ => j.put(Some(&staged), &at, *rel == HOST_EXE)?,
        }
        if *rel == UNINSTALL_EXE {
            j.key(p.uninstall_key(), Some(&entry))?;
        }
    }
    // Files of the old version that the new one no longer has.
    for f in before.iter().flat_map(|b| &b.files) {
        if !listed(&now.files, f) {
            let inside = no_links(dir, f);
            if inside {
                j.put(None, &dir.join(f), true)?;
            }
        }
    }
    progress(90);

    for (names, on) in p.shortcuts().iter().zip([c.desktop, c.start_menu]) {
        if !on {
            for at in names.iter().filter(|l| our_shortcut(l, dir)) {
                j.put(None, at, false)?;
            }
            continue;
        }
        let free = |l: &&PathBuf| {
            fs::symlink_metadata(l).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
        };
        let ours = find_shortcut(names, dir);
        let first = names.iter().find(free).cloned();
        if ours.as_ref() != Some(&names[0]) && !free(&&names[0]) {
            let l = names[0].display();
            j.log
                .line(format!("{l} belongs to something else and stays"));
        }
        let Some(at) = ours.or(first) else {
            j.log
                .line("no shortcut was made there: both names are taken");
            continue;
        };
        let staged = new.join("shortcut.lnk");
        let about = "Download files faster and resume them later";
        shell::write_shortcut(&staged, &dir.join(APP_EXE), about)
            .and_then(|_| fs::create_dir_all(at.parent().unwrap_or(&at)))
            .map_err(|e| cannot(&at, e))?;
        p.step();
        j.put(Some(&staged), &at, false)?;
    }

    for b in Browser::ALL {
        if c.browsers.contains(&b) {
            let path = dir.join(b.host_file());
            let v = [("", Value::text(&path.to_string_lossy()))];
            j.key(p.host_key(b), Some(&v))?;
        } else if p.connected(b, dir) {
            j.key(p.host_key(b), None)?;
        }
    }
    // An entry that is already ours may name a data folder; it stays as it is.
    let ours = starts_at_login(p, dir);
    if c.autostart != ours {
        let k = p.run_key();
        j.steps
            .push(Undo::Value(k.clone(), PRODUCT, reg::get(&k, PRODUCT)));
        let r = match c.autostart {
            true => {
                let v = format!("\"{}\" --minimized", dir.join(APP_EXE).display());
                reg::set(&k, PRODUCT, &Value::text(&v))
            }
            false => reg::delete_value(&k, PRODUCT),
        };
        r.map_err(|e| registry(&k, e))?;
        p.step();
    }
    progress(97);

    for d in before.iter().flat_map(|b| b.dirs.iter().rev()) {
        let at = dir.join(d);
        // Only if empty.
        if !listed(&now.dirs, d) && at.exists() && safe::delete(dir, d).is_ok() {
            j.steps.push(Undo::MakeDir(at));
            p.step();
        }
    }
    // Last, the list without what is gone.
    list(&now, j, "list-2")?;
    progress(100);
    Ok(())
}
/// The user, or a browser, can start Tidepull at any moment. So it is asked to close again right
/// before its file is replaced, and again right after. If it does not, everything is put back.
fn put_app(
    p: &Places,
    j: &mut Journal,
    close: &dyn Fn() -> Res<()>,
    dir: &Path,
    staged: &Path,
) -> Res<()> {
    let at = dir.join(APP_EXE);
    put_closed(j, close, dir, staged, &at, &|| p.pause("swap"))?;
    p.pause("swapped");
    if crate::app::is_running(dir) {
        close()?;
    }
    p.pause("app");
    Ok(())
}
/// Replaces the file of a program that has to be closed for it.
fn put_closed(
    j: &mut Journal,
    close: &dyn Fn() -> Res<()>,
    dir: &Path,
    staged: &Path,
    at: &Path,
    closed: &dyn Fn(),
) -> Res<()> {
    let mut tries = 0;
    loop {
        close()?;
        closed();
        match j.put(Some(staged), at, false) {
            Ok(()) => return Ok(()),
            // Started in between: its file cannot be replaced then.
            Err(_) if tries < 3 && crate::app::is_running(dir) => tries += 1,
            Err(f) => return Err(f),
        }
    }
}
/// yt-dlp replaces its own file when it updates itself. What is there stays if it is a
/// program with a higher version than the one setup brings.
fn newer(at: &Path, staged: &Path) -> bool {
    let real = fs::symlink_metadata(at).is_ok_and(|m| m.is_file() && !win::is_link(&m));
    let version = |p| crate::resource::file_version(p);
    real && version(at).zip(version(staged)).is_some_and(|(a, b)| a > b)
}
/// No folder on the way to `rel` is a link.
fn no_links(dir: &Path, rel: &str) -> bool {
    let mut parents = Path::new(rel).ancestors().skip(1);
    parents.all(|a| {
        let m = fs::symlink_metadata(dir.join(a));
        m.is_ok_and(|m| m.is_dir() && !win::is_link(&m))
    })
}

fn host(dir: &Path, who: &str, allowed: String) -> String {
    let v = serde_json::json!({
        "name": HOST_NAME,
        "description": "Hands downloads from the browser to Tidepull",
        "path": dir.join(HOST_EXE).to_string_lossy(),
        "type": "stdio",
        who: [allowed],
    });
    serde_json::to_string_pretty(&v).expect("plain data")
}
pub fn host_json(dir: &Path) -> String {
    let origin = format!("chrome-extension://{EXTENSION_ID}/");
    host(dir, "allowed_origins", origin)
}
/// Firefox names add-ons in its own way and refuses a file with Chrome's.
pub fn firefox_host_json(dir: &Path) -> String {
    host(dir, "allowed_extensions", FIREFOX_ID.to_owned())
}
fn escape(s: &str) -> String {
    let s = s.replace('&', "&amp;").replace('<', "&lt;");
    s.replace('>', "&gt;").replace('"', "&quot;")
}
/// `xpi`: this setup has the add-on for Firefox. Without it Firefox is left out, because Firefox
/// takes no add-on that Mozilla has not signed.
pub fn guide(dir: &Path, browsers: &[Browser], xpi: bool) -> String {
    let some = match browsers {
        [] => &Browser::OFFERED[..],
        b => b,
    };
    let firefox = xpi && some.iter().any(|b| b.is_firefox());
    // Firefox alone, in a setup without its add-on: the other browsers are better than nothing.
    let some = match some {
        [Browser::Firefox] if !xpi => &Browser::OFFERED[..],
        s => s,
    };
    let pages: String = some
        .iter()
        .filter(|b| !b.is_firefox())
        .flat_map(|b| b.pages())
        .map(|(name, page)| format!("<li>{name}: <code>{page}</code></li>"))
        .collect();
    let mut body = String::new();
    if !pages.is_empty() {
        let folder = escape(&dir.join("extension").to_string_lossy());
        let t = include_str!("guide-chromium.html");
        let head = if firefox {
            "<h2>Chrome, Edge, Brave, Opera and Vivaldi</h2>"
        } else {
            ""
        };
        body += head;
        body += &t.replace("{PAGES}", &pages).replace("{FOLDER}", &folder);
    }
    if firefox {
        let file = escape(&dir.join(FIREFOX_XPI).to_string_lossy());
        let t = include_str!("guide-firefox.html");
        body += &t.replace("{FILE}", &file);
    }
    include_str!("guide.html").replace("{BODY}", &body)
}
