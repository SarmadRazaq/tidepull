//! Joins the segments into the finished file, surviving a crash at any point.
use crate::filename;
use crate::splitter::Table;
use crate::state::Shared;
use crate::store::{part_name, patient, remove_if_there, seg_path, Assembly, Existing};
use crate::util::{disk_err, lock};
use crate::winfs;
use dm_api::{EngineError, Status};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

#[derive(Debug)]
pub enum Trouble {
    Stopped,
    /// Data is missing; the table says again what to download.
    Lost,
    Failed(EngineError),
}
impl From<std::io::Error> for Trouble {
    fn from(e: std::io::Error) -> Self {
        Trouble::Failed(disk_err(&e))
    }
}
impl From<EngineError> for Trouble {
    fn from(e: EngineError) -> Self {
        Trouble::Failed(e)
    }
}

fn exists(p: &Path) -> bool {
    fs::symlink_metadata(p).is_ok()
}

fn file_len(p: &Path) -> Option<u64> {
    fs::metadata(p)
        .ok()
        .filter(|m| m.is_file())
        .map(|m| m.len())
}

pub fn assemble(s: &Shared, stop: &dyn Fn() -> bool) -> Result<(), Trouble> {
    let (dir, table, size, plan) = {
        let c = lock(&s.core);
        let size = c.table.size().ok_or(Trouble::Lost)?;
        (
            c.rec.dir.clone(),
            c.table.clone(),
            size,
            c.rec.assembly.clone(),
        )
    };
    let count = table.segs().len();

    // Did an earlier run get as far as naming the file?
    if let Some(a) = &plan {
        if let Some(t) = a.target.as_ref().filter(|_| a.done_segs == count) {
            let ours = a.file_id.is_some() && winfs::file_id(t).ok() == a.file_id;
            if !exists(&a.part) && ours && file_len(t) == Some(size) {
                return finish(s, t.clone());
            }
        }
    }

    // Everything not yet in the part file must be on disk in full.
    let from = plan.as_ref().map_or(0, |a| a.done_segs);
    let short: Vec<u32> = table
        .segs()
        .iter()
        .skip(from)
        .filter(|g| file_len(&seg_path(&s.folder, g.id)).unwrap_or(0) != g.done())
        .map(|g| g.id)
        .collect();
    if !short.is_empty() {
        let mut c = lock(&s.core);
        short.iter().for_each(|id| c.table.reset(*id));
        drop(c);
        s.save()?;
        return Err(Trouble::Lost);
    }

    fs::create_dir_all(&dir)?;
    let mut plan = match plan {
        Some(p) => p,
        None => new_part(s, &dir)?,
    };
    let mut part = open_part(s, &table, &plan)?;

    let mut buf = vec![0u8; 1 << 20];
    for (i, seg) in table.segs().iter().enumerate().skip(plan.done_segs) {
        let path = seg_path(&s.folder, seg.id);
        if seg.done() > 0 {
            let mut src = patient(|| File::open(&path))?;
            loop {
                if stop() {
                    return Err(Trouble::Stopped);
                }
                let n = src.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                part.write_all(&buf[..n])?;
            }
        }
        part.sync_data()?;
        plan.done_segs = i + 1;
        plan.len += seg.done();
        lock(&s.core).rec.assembly = Some(plan.clone());
        s.save()?;
        // Only after the state says the data is in the part file.
        remove_if_there(&path)?;
    }
    if part.metadata()?.len() != size {
        drop(part);
        return Err(start_over(s, &table, &plan));
    }
    drop(part);
    mark_from_internet(&plan.part);
    let target = place(s, &dir, &mut plan, stop)?;
    finish(s, target)
}

/// The same for a video that yt-dlp has finished in `from`. `Lost` = it is not there any more.
pub fn assemble_video(s: &Shared, from: &Path, stop: &dyn Fn() -> bool) -> Result<(), Trouble> {
    let (dir, ready, plan) = {
        let c = lock(&s.core);
        let ready = c.rec.ready().cloned().ok_or(Trouble::Lost)?;
        (c.rec.dir.clone(), ready, c.rec.assembly.clone())
    };
    let src = from.join(&ready.name);
    let size = ready.len;
    if let Some((a, t)) = plan.as_ref().and_then(|a| Some((a, a.target.as_ref()?))) {
        let ours = a.file_id.is_some() && winfs::file_id(t).ok() == a.file_id;
        if !exists(&a.part) && ours && file_len(t) == Some(size) {
            return finish(s, t.clone());
        }
    }
    fs::create_dir_all(&dir)?;
    let mut plan = match plan {
        Some(p) => p,
        None => {
            {
                let mut c = lock(&s.core);
                let name = filename::with_ext(&c.rec.file_name, filename::split_ext(&ready.name).1);
                c.rec.file_name = name;
            }
            new_part(s, &dir)?
        }
    };
    if file_len(&src) == Some(size) {
        // The part's name was free when it was recorded, so what is there now is ours.
        remove_if_there(&plan.part)?;
        match winfs::move_no_replace(&src, &plan.part) {
            // Another drive.
            Err(e) if e.raw_os_error() == Some(17) => copy(&src, &plan.part, stop)?,
            r => r?,
        }
        plan.len = size;
        lock(&s.core).rec.assembly = Some(plan.clone());
        s.save()?;
    } else if file_len(&plan.part) != Some(size) {
        // Neither here nor there. A move leaves it in one place or the other, whole.
        remove_if_there(&plan.part)?;
        crate::download::reset(s)?;
        return Err(Trouble::Lost);
    }
    mark_from_internet(&plan.part);
    let target = place(s, &dir, &mut plan, stop)?;
    finish(s, target)
}

/// The source stays until everything is finished, so a broken copy is made again.
fn copy(from: &Path, to: &Path, stop: &dyn Fn() -> bool) -> Result<(), Trouble> {
    let mut src = patient(|| File::open(from))?;
    let mut out = File::create(to)?;
    let mut buf = vec![0u8; 1 << 20];
    loop {
        if stop() {
            return Err(Trouble::Stopped);
        }
        let n = src.read(&mut buf)?;
        if n == 0 {
            break;
        }
        out.write_all(&buf[..n])?;
    }
    out.sync_all()?;
    Ok(())
}

/// Picks and records a part name that does not exist yet.
fn new_part(s: &Shared, dir: &Path) -> Result<Assembly, Trouble> {
    let name = lock(&s.core).rec.file_name.clone();
    let part = (0..1000)
        .map(|n| dir.join(part_name(&name, s.id.0, n)))
        .find(|p| !exists(p))
        .ok_or(EngineError::FileExists)?;
    let a = Assembly {
        part,
        done_segs: 0,
        len: 0,
        target: None,
        file_id: None,
    };
    lock(&s.core).rec.assembly = Some(a.clone());
    s.save()?;
    Ok(a)
}

fn open_part(s: &Shared, table: &Table, a: &Assembly) -> Result<File, Trouble> {
    let mut o = OpenOptions::new();
    o.write(true).read(true);
    if a.done_segs == 0 {
        // The name was free when it was recorded, so what is there now is ours.
        o.create(true).truncate(true);
    } else if file_len(&a.part).is_none_or(|n| n < a.len) {
        return Err(start_over(s, table, a));
    }
    let mut f = patient(|| o.open(&a.part))?;
    f.set_len(a.len)?;
    f.seek(SeekFrom::Start(a.len))?;
    Ok(f)
}

/// The part file is damaged: download again what was only in there.
fn start_over(s: &Shared, table: &Table, a: &Assembly) -> Trouble {
    if let Err(e) = remove_if_there(&a.part) {
        return e.into();
    }
    {
        let mut c = lock(&s.core);
        for g in table.segs().iter().take(a.done_segs) {
            c.table.reset(g.id);
        }
        c.rec.assembly = None;
    }
    match s.save() {
        Ok(()) => Trouble::Lost,
        Err(e) => e.into(),
    }
}

/// Lets SmartScreen treat the file as downloaded. Not every file system can store it.
fn mark_from_internet(part: &Path) {
    let mut stream = part.as_os_str().to_owned();
    stream.push(":Zone.Identifier");
    let _ = fs::write(stream, "[ZoneTransfer]\r\nZoneId=3\r\n");
}

fn place(
    s: &Shared,
    dir: &Path,
    plan: &mut Assembly,
    stop: &dyn Fn() -> bool,
) -> Result<PathBuf, Trouble> {
    let (name, policy) = {
        let c = lock(&s.core);
        (c.rec.file_name.clone(), c.rec.existing)
    };
    for n in 1..10_000 {
        let name = match n {
            1 => name.clone(),
            n => filename::numbered(&name, n),
        };
        let target =
            filename::join(dir, &name).ok_or(EngineError::InvalidInput("file name".into()))?;
        if policy != Existing::Overwrite && exists(&target) {
            if policy == Existing::Fail {
                return Err(EngineError::FileExists.into());
            }
            continue;
        }
        plan.target = Some(target.clone());
        plan.file_id = patient(|| winfs::file_id(&plan.part)).ok();
        lock(&s.core).rec.assembly = Some(plan.clone());
        s.save()?;
        let mut tries = 0;
        let moved = loop {
            let r = if policy == Existing::Overwrite {
                winfs::move_replace(&plan.part, &target)
            } else {
                winfs::move_no_replace(&plan.part, &target)
            };
            match r {
                // Replacing a file that is open gives "access denied" instead of "in use".
                Err(e)
                    if tries < 50
                        && (winfs::is_busy(&e)
                            || policy == Existing::Overwrite && e.raw_os_error() == Some(5)) =>
                {
                    if stop() {
                        return Err(Trouble::Stopped);
                    }
                    tries += 1;
                    std::thread::sleep(std::time::Duration::from_millis(100));
                }
                r => break r,
            }
        };
        match moved {
            Ok(()) => return Ok(target),
            Err(e) if winfs::already_exists(&e) => match policy {
                Existing::AutoRename => continue,
                _ => return Err(EngineError::FileExists.into()),
            },
            Err(e) => return Err(e.into()),
        }
    }
    Err(EngineError::FileExists.into())
}

fn finish(s: &Shared, target: PathBuf) -> Result<(), Trouble> {
    let before = {
        let mut c = lock(&s.core);
        let before = c.rec.clone();
        if let Some(n) = target.file_name().and_then(|n| n.to_str()) {
            c.rec.file_name = n.to_string();
        }
        if let Some(v) = &mut c.rec.video {
            let len = v.ready.take().map_or(v.bytes, |r| r.len);
            (v.bytes, v.size) = (len, Some(len));
            v.forget();
            v.parts = None;
        }
        c.rec.finished = Some(target);
        c.rec.assembly = None;
        c.rec.status = Status::Complete;
        c.rec.clean = true;
        // Nothing is left to ask the site for.
        c.rec.cookies = None;
        c.rec.user_agent = None;
        before
    };
    if let Err(e) = s.save() {
        // The file is in place but not on record. Remember that, so that the next attempt
        // finds it instead of downloading everything again.
        let mut c = lock(&s.core);
        c.rec.file_name = before.file_name;
        c.rec.finished = before.finished;
        c.rec.assembly = before.assembly;
        c.rec.status = before.status;
        c.rec.video = before.video;
        c.rec.cookies = before.cookies;
        c.rec.user_agent = before.user_agent;
        return Err(e.into());
    }
    lock(&s.core).browser = Default::default();
    if before.cookies.is_some() {
        // The backup still has them.
        let _ = crate::store::drop_old_cookies(&s.folder);
    }
    let _ = crate::store::prune_segments(&s.folder, &|_| false);
    let _ = crate::store::remove_dir(&crate::video::folder(&s.folder));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{load_download, tests::record, write_json};
    use crate::util::testutil::TempDir;

    struct Rig {
        d: TempDir,
        data: Vec<u8>,
    }
    impl Rig {
        fn new() -> Self {
            let d = TempDir::new();
            for n in ["data", "out"] {
                fs::create_dir(d.path().join(n)).unwrap();
            }
            let data: Vec<u8> = (0..100_000u32).map(|i| (i * 7 / 3) as u8).collect();
            let r = Rig { d, data };
            write_json(&r.folder(), "state", &record(1, &r.out())).unwrap();
            fs::write(seg_path(&r.folder(), 0), &r.data[..50_000]).unwrap();
            fs::write(seg_path(&r.folder(), 1), &r.data[50_000..]).unwrap();
            r
        }
        fn folder(&self) -> PathBuf {
            self.d.path().join("data")
        }
        fn out(&self) -> PathBuf {
            self.d.path().join("out")
        }
        fn load(&self) -> Shared {
            let (rec, t) = load_download(&self.folder(), 1).unwrap();
            Shared::new(self.folder(), rec, t)
        }
        fn listing(&self) -> Vec<String> {
            let mut v: Vec<String> = fs::read_dir(self.out())
                .unwrap()
                .map(|e| e.unwrap().file_name().into_string().unwrap())
                .collect();
            v.sort();
            v
        }
    }

    #[test]
    fn joins_and_marks() {
        let r = Rig::new();
        let s = r.load();
        assemble(&s, &|| false).unwrap();
        let f = r.out().join("x.bin");
        assert_eq!(fs::read(&f).unwrap(), r.data);
        assert_eq!(r.listing(), ["x.bin"]);
        let mut z = f.into_os_string();
        z.push(":Zone.Identifier");
        assert!(fs::read_to_string(z).unwrap().contains("ZoneId=3"));
        assert_eq!(s.info().status, Status::Complete);
        assert!(!seg_path(&r.folder(), 0).exists());
    }

    #[test]
    fn never_overwrites_unless_told() {
        let r = Rig::new();
        fs::write(r.out().join("x.bin"), "mine").unwrap();
        fs::write(r.out().join("x (2).bin"), "mine too").unwrap();
        let s = r.load();
        assemble(&s, &|| false).unwrap();
        assert_eq!(fs::read(r.out().join("x.bin")).unwrap(), b"mine");
        assert_eq!(fs::read(r.out().join("x (2).bin")).unwrap(), b"mine too");
        assert_eq!(fs::read(r.out().join("x (3).bin")).unwrap(), r.data);
        assert_eq!(s.info().file_name, "x (3).bin");

        let r = Rig::new();
        fs::write(r.out().join("x.bin"), "mine").unwrap();
        let s = r.load();
        lock(&s.core).rec.existing = Existing::Fail;
        assert!(matches!(
            assemble(&s, &|| false),
            Err(Trouble::Failed(EngineError::FileExists))
        ));
        assert_eq!(fs::read(r.out().join("x.bin")).unwrap(), b"mine");
        // The data is kept: after the user moves the file away it completes.
        fs::remove_file(r.out().join("x.bin")).unwrap();
        assemble(&r.load(), &|| false).unwrap();
        assert_eq!(fs::read(r.out().join("x.bin")).unwrap(), r.data);

        let r = Rig::new();
        fs::write(r.out().join("x.bin"), "mine").unwrap();
        let s = r.load();
        lock(&s.core).rec.existing = Existing::Overwrite;
        assemble(&s, &|| false).unwrap();
        assert_eq!(fs::read(r.out().join("x.bin")).unwrap(), r.data);
    }

    #[test]
    fn stop_at_every_point_then_resume() {
        for n in 0..6 {
            let r = Rig::new();
            let left = std::cell::Cell::new(n);
            let stop = || {
                let k = left.get();
                left.set(k - 1);
                k <= 0
            };
            match assemble(&r.load(), &stop) {
                Ok(()) => {}
                Err(Trouble::Stopped) => assemble(&r.load(), &|| false).unwrap(),
                e => panic!("{e:?}"),
            }
            assert_eq!(fs::read(r.out().join("x.bin")).unwrap(), r.data);
            assert_eq!(r.listing(), ["x.bin"]);
        }
    }

    #[test]
    fn crash_between_move_and_record() {
        let r = Rig::new();
        let s = r.load();
        assemble(&s, &|| false).unwrap();
        // Put the state back to the moment before the record was written.
        {
            let mut c = lock(&s.core);
            c.rec.status = Status::Assembling;
            c.rec.finished = None;
            c.rec.assembly = Some(Assembly {
                part: r.out().join(part_name("x.bin", 1, 0)),
                done_segs: 2,
                len: 100_000,
                target: Some(r.out().join("x.bin")),
                file_id: winfs::file_id(&r.out().join("x.bin")).ok(),
            });
        }
        s.save().unwrap();
        let s = r.load();
        assemble(&s, &|| false).unwrap();
        assert_eq!(s.info().status, Status::Complete);
        assert_eq!(r.listing(), ["x.bin"]);
    }

    #[test]
    fn foreign_file_under_our_name() {
        // Same size, but it is not the file we moved.
        let r = Rig::new();
        let s = r.load();
        fs::write(r.out().join("other"), "x").unwrap();
        let not_ours = winfs::file_id(&r.out().join("other")).ok();
        fs::write(r.out().join("x.bin"), vec![0; 100_000]).unwrap();
        for file_id in [not_ours, None] {
            lock(&s.core).rec.assembly = Some(Assembly {
                part: r.out().join(part_name("x.bin", 1, 0)),
                done_segs: 2,
                len: 100_000,
                target: Some(r.out().join("x.bin")),
                file_id,
            });
            assert!(matches!(assemble(&s, &|| false), Err(Trouble::Lost)));
        }
    }

    #[test]
    fn state_cannot_be_written_after_the_move() {
        let r = Rig::new();
        let s = r.load();
        assemble(&s, &|| false).unwrap();
        let target = r.out().join("x.bin");
        // Back to the moment after the move, now with a state file that cannot be written.
        {
            let mut c = lock(&s.core);
            c.rec.status = Status::Assembling;
            c.rec.finished = None;
            c.rec.assembly = Some(Assembly {
                part: r.out().join(part_name("x.bin", 1, 0)),
                done_segs: 2,
                len: 100_000,
                target: Some(target.clone()),
                file_id: winfs::file_id(&target).ok(),
            });
        }
        let block = r.folder().join("state.new");
        fs::create_dir(&block).unwrap();
        assert!(matches!(finish(&s, target), Err(Trouble::Failed(_))));
        assert_ne!(s.info().status, Status::Complete);
        fs::remove_dir(&block).unwrap();
        // Trying again finds the file; without its record it would be fetched once more.
        assemble(&s, &|| false).unwrap();
        assert_eq!(s.info().status, Status::Complete);
        assert_eq!(r.listing(), ["x.bin"]);
    }

    #[test]
    fn lost_pieces_are_downloaded_again() {
        // The part file vanished after the first segment went in.
        let r = Rig::new();
        let s = r.load();
        lock(&s.core).rec.assembly = Some(Assembly {
            part: r.out().join(part_name("x.bin", 1, 0)),
            done_segs: 1,
            len: 50_000,
            target: None,
            file_id: None,
        });
        assert!(matches!(assemble(&s, &|| false), Err(Trouble::Lost)));
        assert_eq!(lock(&s.core).table.downloaded(), 50_000);
        // A segment file was shortened.
        let r = Rig::new();
        let s = r.load();
        fs::write(seg_path(&r.folder(), 1), "x").unwrap();
        assert!(matches!(assemble(&s, &|| false), Err(Trouble::Lost)));
        assert_eq!(lock(&s.core).table.downloaded(), 50_000);
    }
}
