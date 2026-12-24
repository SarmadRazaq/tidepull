//! One running download of a video: yt-dlp does the work, this keeps it in hand.
//! It runs on the coordinator's thread and tells its outcome like any other download.
use crate::assemble::{assemble_video, Trouble};
use crate::download::Outcome;
use crate::formats::Choice;
use crate::join::{self, header_len, Joined};
use crate::state::{Env, Shared};
use crate::store::{self, Existing, Identity, Mark, Print, Ready};
use crate::util::{disk_err, hash, lock, now_ms};
use crate::ytdlp::{self, Config, Errors, Fault, Line, Tools, Work, DOWNLOAD_ARGS};
use crate::{proc, winfs};
use dm_api::*;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const TICK: Duration = Duration::from_millis(50);
const SAVE_EVERY: Duration = Duration::from_secs(5);
const MARK_EVERY: Duration = Duration::from_secs(1);
const RATE_WINDOW: Duration = Duration::from_secs(3);
/// A new speed limit needs a new process, so not for every step of a slider.
const LIMIT_SETTLE: Duration = Duration::from_secs(2);
/// When only the number of downloads that share the common limit has changed.
const SHARE_SETTLE: Duration = Duration::from_secs(10);
const SHARE_LIFE: Duration = Duration::from_secs(30);
/// Marks kept for each file.
const TRAIL: usize = 8;
/// How much of a film must be the same again after a break.
const PRINT: u64 = 64 * 1024;
const MAX_LINE: usize = 4096;
/// Less than this is no progress that would justify more tries.
const PROGRESS: u64 = 16 * 1024;
/// Whole restarts in one run because the site's formats or files changed.
const MAX_RESTARTS: u32 = 3;

pub fn folder(download: &Path) -> PathBuf {
    download.join("video")
}

/// What the reader threads have understood so far.
#[derive(Default)]
struct Heard {
    /// Per format: bytes there, total, is the total exact and for a single file.
    parts: BTreeMap<String, Part>,
    /// Grows with every line.
    lines: u64,
    receiving: bool,
    identity: Option<Identity>,
    /// Format and file.
    done: BTreeMap<String, String>,
    errors: Errors,
}
#[derive(Clone, Copy, Default)]
struct Part {
    have: u64,
    total: Option<u64>,
    fixed: bool,
    count: Option<u64>,
    /// Received in this process, without what was there before.
    first: Option<u64>,
}

enum End {
    Stopped,
    /// Start yt-dlp again at once, going on where it was.
    Again,
    /// The file on the server is another one now.
    Changed,
    Fault(Fault),
}
impl<E: Into<Fault>> From<E> for End {
    fn from(e: E) -> Self {
        End::Fault(e.into())
    }
}

struct Run<'a> {
    s: &'a Shared,
    env: &'a Env,
    stop: &'a AtomicBool,
    report: &'a dyn Fn(Status),
    last: Option<Status>,
    work: PathBuf,
    choice: Choice,
    /// Of earlier processes in this run.
    received: u64,
    samples: VecDeque<(Instant, u64)>,
    saved_at: Instant,
    /// Where the current process went on in films that come in pieces.
    starts: BTreeMap<String, Mark>,
    /// Of these, where the film was seen to go on as before.
    proven: BTreeSet<String>,
    /// Marks that are not flushed and recorded yet.
    fresh: BTreeMap<String, Vec<Mark>>,
    /// The files are as we left them: no crash and no power cut in between.
    trusted: bool,
    /// The last piece in `fresh` or before it.
    marked: BTreeMap<String, u64>,
}

/// The speed limit of a process, and what it was made of.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Limit {
    own: Option<u64>,
    common: Option<u64>,
    /// Bytes per second.
    now: Option<u64>,
}
impl Limit {
    fn new(own: Option<u64>, common: Option<u64>, running: usize) -> Limit {
        let share = common.map(|n| n / running.max(1) as u64);
        let least = [share, own].into_iter().flatten().min();
        Limit {
            own,
            common,
            now: least.map(|n| n.max(1024)),
        }
    }
    /// How long `new` must last before it is worth a new process, which costs some seconds.
    fn patience(&self, new: &Limit, life: Duration) -> Option<Duration> {
        if new.now == self.now {
            return None;
        }
        if (new.own, new.common) != (self.own, self.common) {
            return Some(LIMIT_SETTLE);
        }
        // More or fewer downloads. The common limit keeps the others in check meanwhile.
        let small = matches!((self.now, new.now), (Some(a), Some(b)) if a.abs_diff(b) <= a / 4);
        (!small && life >= SHARE_LIFE).then_some(SHARE_SETTLE)
    }
}

pub fn run(s: &Shared, env: &Env, stop: &AtomicBool, report: &dyn Fn(Status)) -> Outcome {
    let choice = lock(&s.core)
        .rec
        .video
        .as_ref()
        .and_then(|v| Choice::parse(&v.choice));
    let Some(choice) = choice else {
        return Outcome::Failed(EngineError::StateCorrupt);
    };
    let mut r = Run {
        s,
        env,
        stop,
        report,
        last: None,
        work: folder(&s.folder),
        choice,
        received: 0,
        samples: VecDeque::new(),
        saved_at: Instant::now(),
        starts: BTreeMap::new(),
        proven: BTreeSet::new(),
        marked: BTreeMap::new(),
        fresh: BTreeMap::new(),
        trusted: std::mem::replace(&mut lock(&s.core).rec.clean, false),
    };
    let out = r.go();
    {
        let mut c = lock(&s.core);
        c.rate = 0;
        c.rec.clean |= r.trusted;
    }
    let _ = s.save();
    out
}

impl Run<'_> {
    fn stopped(&self) -> bool {
        self.stop.load(Ordering::Acquire)
    }

    fn status(&mut self, s: Status) {
        if self.last.as_ref() != Some(&s) {
            (self.report)(s.clone());
            self.last = Some(s);
        }
    }

    fn go(&mut self) -> Outcome {
        self.status(Status::Connecting);
        let page = {
            let mut c = lock(&self.s.core);
            c.rec.last_try = Some(now_ms());
            c.received = 0;
            c.rate = 0;
            let v = c.rec.video.as_ref();
            let started = v.is_some_and(|v| v.bytes > 0) || c.rec.assembly.is_some();
            let target = c.rec.dir.join(&c.rec.file_name);
            if !started && c.rec.existing == Existing::Fail && target.symlink_metadata().is_ok() {
                return Outcome::Failed(EngineError::FileExists);
            }
            c.page.clone()
        };
        let Some(page) = page else {
            // Sealed for another Windows account.
            let text = "the saved address cannot be read".into();
            return Outcome::Failed(EngineError::Video(VideoError::Failed(text)));
        };
        let (mut failures, mut restarts) = (0, 0);
        loop {
            if self.stopped() {
                return Outcome::Stopped;
            }
            if lock(&self.s.core).rec.ready().is_some() {
                self.status(Status::Assembling);
                match assemble_video(self.s, &self.work, &|| self.stopped()) {
                    Ok(()) => return Outcome::Complete,
                    Err(Trouble::Stopped) => return Outcome::Stopped,
                    Err(Trouble::Failed(e)) => return Outcome::Failed(e),
                    Err(Trouble::Lost) => {
                        restarts += 1;
                        if restarts > MAX_RESTARTS {
                            return Outcome::Failed(EngineError::DataMismatch);
                        }
                    }
                }
            }
            let before = self.bytes();
            let made = match self.parts() {
                None => self.attempt(&page),
                Some(p) => self.join(&p),
            };
            let fault = match made {
                Ok(()) | Err(End::Again) => continue,
                Err(End::Stopped) => return Outcome::Stopped,
                Err(End::Changed) => {
                    restarts += 1;
                    if restarts > MAX_RESTARTS {
                        return Outcome::Failed(EngineError::DataMismatch);
                    }
                    match self.wipe() {
                        Ok(()) => continue,
                        Err(e) => return Outcome::Failed(e),
                    }
                }
                Err(End::Fault(f)) if f.gone && restarts < MAX_RESTARTS => {
                    restarts += 1;
                    match self.choose_again(&page) {
                        Ok(()) => continue,
                        Err(End::Fault(f)) => f,
                        Err(_) => return Outcome::Stopped,
                    }
                }
                Err(End::Fault(f)) => f,
            };
            if self.stopped() {
                return Outcome::Stopped;
            }
            let settings = self.env.settings();
            if self.bytes() > before.saturating_add(PROGRESS) {
                failures = 0;
            }
            failures += 1;
            if !fault.again || failures > settings.max_retries {
                return Outcome::Failed(fault.error);
            }
            self.pause(Duration::from_secs(settings.retry_delay_secs as u64));
            self.status(Status::Connecting);
        }
    }

    fn bytes(&self) -> u64 {
        let c = lock(&self.s.core);
        c.rec.video.as_ref().map_or(0, |v| v.bytes)
    }

    fn pause(&mut self, wait: Duration) {
        lock(&self.s.core).rate = 0;
        let _ = self.s.save();
        self.status(Status::WaitingRetry {
            at: now_ms().saturating_add(wait.as_millis() as i64),
        });
        let t0 = Instant::now();
        while t0.elapsed() < wait && !self.stopped() {
            std::thread::sleep(TICK);
        }
    }

    /// Starts from nothing.
    fn wipe(&mut self) -> Result<(), EngineError> {
        self.status(Status::Connecting);
        self.samples.clear();
        crate::download::reset(self.s)
    }

    /// The old formats are gone: the same height again, from the start.
    fn choose_again(&mut self, page: &VideoPage) -> Result<(), End> {
        let t = Tools::find(&self.env.video)?;
        let work = Work(&self.work);
        let v = ytdlp::describe(self.env, &t, page, self.choice.source, &work, self.stop)?;
        if self.stopped() {
            return Err(End::Stopped);
        }
        let found = self.choice.same_quality(&v.found).ok_or_else(|| {
            let text = "this quality is no longer offered".to_string();
            EngineError::Video(VideoError::Failed(text))
        })?;
        self.wipe()?;
        self.choice = found.choice.clone();
        if let Some(v) = lock(&self.s.core).rec.video.as_mut() {
            v.choice = self.choice.key();
            v.expected = found.size;
            v.size = found.size;
        }
        self.s.save()?;
        Ok(())
    }

    /// The complete parts, if they are still there.
    fn parts(&self) -> Option<Vec<Ready>> {
        let mut c = lock(&self.s.core);
        let v = c.rec.video.as_mut()?;
        let there =
            |r: &Ready| fs::metadata(self.work.join(&r.name)).is_ok_and(|m| m.len() == r.len);
        v.parts = v.parts.take().filter(|p| p.iter().all(there));
        v.parts.clone()
    }

    fn join(&mut self, parts: &[Ready]) -> Result<(), End> {
        self.status(Status::Assembling);
        let t = Tools::find(&self.env.video);
        let ffmpeg = t.as_ref().ok().and_then(|t| t.ffmpeg.as_deref());
        let stop = || self.stopped();
        match join::join(&self.work, parts, &self.choice, ffmpeg, &stop)? {
            Joined::Stopped => Err(End::Stopped),
            Joined::Refused(why) => {
                self.wipe()?;
                Err(VideoError::Failed(why.into()).into())
            }
            Joined::Done(r) => {
                if let Some(v) = lock(&self.s.core).rec.video.as_mut() {
                    v.bytes = r.len.max(v.bytes);
                    v.size = Some(v.bytes);
                    v.ready = Some(r);
                }
                self.s.save()?;
                Ok(())
            }
        }
    }

    /// For this process: the own limit, and a fair part of the common one.
    fn limit(&self) -> Limit {
        let running = self.env.running.load(Ordering::Relaxed);
        let own = lock(&self.s.core).rec.speed_limit;
        Limit::new(own, self.env.settings().speed_limit, running)
    }

    /// One run of yt-dlp. `Ok` when all parts are complete and on record.
    fn attempt(&mut self, page: &VideoPage) -> Result<(), End> {
        let t = Tools::find(&self.env.video)?;
        // Others may turn out to need it once they are here; see `join.rs`.
        if self.choice.joins() && self.choice.ext != "mp4" && t.ffmpeg.is_none() {
            return Err(VideoError::FfmpegMissing.into());
        }
        let work_dir = self.work.clone();
        let work = Work(&work_dir);
        work.prepare(&|| self.stopped())?;
        if self.stopped() {
            return Err(End::Stopped);
        }
        self.restore().map_err(|e| disk_err(&e))?;
        // On record before anything is written: from now on only flushed data counts.
        self.s.save()?;
        {
            let c = lock(&self.s.core);
            let v = c.rec.video.as_ref();
            let left = v.and_then(|v| Some(v.size?.saturating_sub(v.bytes)));
            if left.is_some_and(|n| winfs::free_space(&work_dir).is_some_and(|f| f < n)) {
                return Err(EngineError::DiskFull.into());
            }
        }
        let limit = self.limit();
        let mut config = Config::request(self.env, page, self.choice.source)?;
        config.word(&format!("--format={}", self.choice.selector()))?;
        if let Some(n) = limit.now {
            config.word(&format!("--limit-rate={n}"))?;
        }
        self.status(Status::Connecting);
        let (tree, out, err) = ytdlp::spawn(&t, &DOWNLOAD_ARGS, config, &work)?;
        let heard = Arc::new(Mutex::new(Heard::default()));
        let io = |e: std::io::Error| EngineError::Io(e.to_string());
        let (a, b) = (heard.clone(), heard.clone());
        let ours = self.choice.formats.clone();
        let out = proc::read_lines(out, MAX_LINE, move |l| hear(&a, &ours, l)).map_err(io)?;
        let err = proc::read_lines(err, MAX_LINE, move |l| {
            hear(&b, &[], l);
            lock(&b).errors.add(l);
        })
        .map_err(io)?;

        let r = self.watch(&tree, &heard, limit);
        // Whatever happened: nothing of it may be left when the files are used again.
        let all_gone = tree.kill();
        let read = out.finish().and(err.finish()).is_some();
        let _ = work.clean();
        let mut other = false;
        if let Ok(code) = &r {
            // The end may have brought more news.
            other = self.take_news(&heard) || self.prove(*code == 0);
            if *code == 0 && !all_gone {
                return Err(EngineError::Io("yt-dlp did not end".into()).into());
            }
        }
        {
            let base = self.received;
            self.received = base + received(&lock(&heard));
            lock(&self.s.core).received = self.received;
        }
        // Nothing writes any more. What is flushed now is there after a power cut too.
        self.trusted = !other && all_gone && self.flush(true).is_ok();
        let code = r?;
        if other {
            return Err(End::Changed);
        }
        let mut h = lock(&heard);
        if code != 0 {
            return Err(h.errors.fault().into());
        }
        let done = std::mem::take(&mut h.done);
        drop(h);
        let mut parts = vec![];
        for id in &self.choice.formats {
            // It leaves out what the site no longer has.
            let name = done.get(id).filter(|n| read && store::good_file(n));
            let name = name.ok_or(Fault {
                gone: true,
                ..VideoError::Failed("this quality is no longer offered".into()).into()
            })?;
            let m = fs::symlink_metadata(work_dir.join(name)).ok();
            let len = m.filter(|m| m.is_file()).map_or(0, |m| m.len());
            if len == 0 {
                return Err(VideoError::Failed("yt-dlp left no file".into()).into());
            }
            sync(&work_dir.join(name)).map_err(|e| disk_err(&e))?;
            parts.push(Ready {
                name: name.clone(),
                len,
            });
        }
        if let Some(v) = lock(&self.s.core).rec.video.as_mut() {
            v.parts = Some(parts);
        }
        self.s.save()?;
        Ok(())
    }

    /// Follows a process to its end and returns its exit code.
    fn watch(&mut self, tree: &proc::Tree, heard: &Mutex<Heard>, limit: Limit) -> Result<u32, End> {
        let started = Instant::now();
        let mut other_speed: Option<Instant> = None;
        let (mut lines, mut grown, mut alive) = (0, 0, started);
        let mut seen: BTreeMap<String, Mark> = BTreeMap::new();
        loop {
            if self.stopped() {
                return Err(End::Stopped);
            }
            if let Some(code) = tree.exit_code() {
                return Ok(code);
            }
            let now = Instant::now();
            if self.take_news(heard) || self.prove(false) {
                return Err(End::Changed);
            }
            self.measure(now, received(&lock(heard)));
            let news = self.look_for_marks(&mut seen);
            let since = now.duration_since(self.saved_at);
            if since >= SAVE_EVERY || news && since >= MARK_EVERY {
                self.saved_at = now;
                self.flush(false).map_err(|e| disk_err(&e))?;
                self.s.save()?;
            }

            // Too long without a word or a byte: the timeouts of yt-dlp itself have failed.
            let n = lock(heard).lines;
            let size = folder_size(&self.work);
            if n != lines || size != grown {
                (lines, grown, alive) = (n, size, now);
            }
            let patience = self.env.read_timeout() * 6 + Duration::from_secs(10);
            if now.duration_since(alive) > patience {
                return Err(End::Fault(Fault {
                    error: EngineError::Timeout,
                    again: true,
                    gone: false,
                }));
            }

            // Never before data flows, or a video might not get anywhere.
            let new = self.limit();
            let patience = limit.patience(&new, now.duration_since(started));
            match patience.filter(|_| lock(heard).receiving) {
                Some(p) => {
                    if now.duration_since(*other_speed.get_or_insert(now)) >= p {
                        return Err(End::Again);
                    }
                }
                None => other_speed = None,
            }
            std::thread::sleep(TICK);
        }
    }

    /// Takes over the progress. `true` if the server has another file than before.
    fn take_news(&mut self, heard: &Mutex<Heard>) -> bool {
        let (parts, receiving, identity) = {
            let h = lock(heard);
            (h.parts.clone(), h.receiving, h.identity)
        };
        {
            let mut c = lock(&self.s.core);
            let Some(v) = c.rec.video.as_mut() else {
                return false;
            };
            if let Some(new) = identity {
                let old = *v.identity.get_or_insert(new);
                let secs = old.secs.zip(new.secs);
                if old.id != new.id || secs.is_some_and(|(a, b)| a.abs_diff(b) > 1) {
                    return true;
                }
            }
            for (id, p) in &parts {
                if let Some(n) = p.count {
                    if *v.counts.entry(id.clone()).or_insert(n) != n {
                        return true;
                    }
                }
                if let Some(total) = p.total.filter(|_| p.fixed) {
                    if *v.totals.entry(id.clone()).or_insert(total) != total {
                        return true;
                    }
                }
            }
            let have: u64 = parts.values().map(|p| p.have).sum();
            v.bytes = v.bytes.max(have);
            let known: Option<u64> = parts.values().map(|p| p.total).sum();
            let size = match known {
                Some(n) if parts.len() == self.choice.formats.len() => Some(n),
                _ => v.expected,
            };
            if !parts.is_empty() {
                v.size = size.map(|n| n.max(v.bytes));
            }
            if receiving {
                c.rec.resumable = Some(true);
            }
        }
        if receiving {
            self.status(Status::Downloading);
        }
        false
    }

    fn measure(&mut self, now: Instant, received: u64) {
        let total = self.received + received;
        let last = self.samples.back();
        if last.is_some_and(|(t, _)| now.duration_since(*t) < Duration::from_millis(200)) {
            return;
        }
        // The other downloads have to make do with the rest of the common limit.
        let old = last.map_or(self.received, |(_, n)| *n);
        self.env.global.charge(total.saturating_sub(old));
        self.samples.push_back((now, total));
        while self.samples.len() > 2
            && self
                .samples
                .get(1)
                .is_some_and(|(t, _)| now.duration_since(*t) >= RATE_WINDOW)
        {
            self.samples.pop_front();
        }
        let mut c = lock(&self.s.core);
        c.received = total;
        if let Some((t, n)) = self.samples.front() {
            let secs = now.duration_since(*t).as_secs_f64();
            if secs > 0.1 {
                c.rate = (total.saturating_sub(*n) as f64 / secs) as u64;
            }
        }
    }

    // ---- films that come in many pieces ----
    //
    // yt-dlp appends each piece to the `.part` and then notes its number in a `.ytdl` file.
    // Killed in between, it would add a piece twice or go on after half of one. So we write
    // down pairs of number and length that belong together and go back to the last one.

    //
    // The address may lead to another film by then ("latest episode"). So each mark also has a
    // print of what followed it, and after a break the same must follow again.

    /// Collects pairs that did not change from one look to the next. `true` if there are new ones.
    /// Going on with an MP4 playlist, yt-dlp adds the film's header again and counts it as a
    /// piece, so its numbers are one too high from then on. At the next start it would leave out
    /// a real piece; the marks therefore hold the right number.
    fn look_for_marks(&mut self, seen: &mut BTreeMap<String, Mark>) -> bool {
        for name in in_pieces(&self.work).unwrap_or_default() {
            let Some(piece) = read_piece(&self.work.join(format!("{name}.ytdl"))) else {
                continue;
            };
            let part = self.work.join(format!("{name}.part"));
            let Ok(m) = File::open(&part).and_then(|f| f.metadata()) else {
                continue;
            };
            let mut mark = Mark {
                piece,
                len: m.len(),
                next: None,
            };
            if seen.insert(name.clone(), mark) != Some(mark) {
                continue;
            }
            let start = self.starts.get(&name).copied();
            if let Some(start) = start.filter(|s| mark.len > s.len) {
                match header_at(&part, start.len) {
                    Ok(true) => mark.piece = mark.piece.saturating_sub(1),
                    Ok(false) => {}
                    Err(_) => continue,
                }
            }
            let last = self.marked.entry(name.clone()).or_default();
            if mark.piece > *last {
                *last = mark.piece;
                let list = self.fresh.entry(name).or_default();
                list.push(mark);
                if list.len() > TRAIL {
                    list.remove(0);
                }
            }
        }
        self.fresh.values().any(|l| !l.is_empty())
    }

    /// Looks whether the film goes on after the marks as it did before. `true` if it does not.
    fn prove(&mut self, ended: bool) -> bool {
        for (name, mark) in &self.starts {
            if self.proven.contains(name) {
                continue;
            }
            match self.same_as_before(name, mark) {
                Ok(Some(true)) => {
                    self.proven.insert(name.clone());
                }
                Ok(Some(false)) => return true,
                _ if ended => return true,
                _ => {}
            }
        }
        false
    }

    fn same_as_before(&self, name: &str, m: &Mark) -> io::Result<Option<bool>> {
        let Some(want) = m.next else {
            return Ok(Some(false));
        };
        let part = self.work.join(format!("{name}.part"));
        let mut f = File::open(part).or_else(|_| File::open(self.work.join(name)))?;
        let Some(h) = header_len(&mut f, m.len)? else {
            return Ok(None);
        };
        let now = print(&mut f, m.len + h, want.len as u64)?;
        Ok((now.len == want.len).then_some(now == want))
    }

    /// Flushes what has arrived and only then puts it on record.
    fn flush(&mut self, ended: bool) -> io::Result<()> {
        for (name, file, len) in files(&self.work)? {
            let started = self.starts.contains_key(&name);
            let pieces = started
                || self.fresh.contains_key(&name)
                || self.work.join(format!("{name}.ytdl")).exists();
            let path = self.work.join(&file);
            if !pieces {
                let old = {
                    let c = lock(&self.s.core);
                    let v = c.rec.video.as_ref();
                    v.and_then(|v| v.flushed.get(&file).copied())
                };
                if old != Some(len) {
                    // Renamed or gone at this moment: next time.
                    match sync(&path) {
                        Err(_) if !ended => continue,
                        r => r?,
                    }
                    if let Some(v) = lock(&self.s.core).rec.video.as_mut() {
                        v.flushed.insert(file, len);
                    }
                }
                continue;
            }
            if started && !self.proven.contains(&name) {
                // It may be another film.
                continue;
            }
            let new = self.fresh.remove(&name).unwrap_or_default();
            let mut trail = {
                let c = lock(&self.s.core);
                let v = c.rec.video.as_ref();
                v.and_then(|v| v.trail.get(&name).cloned())
                    .unwrap_or_default()
            };
            for m in new {
                // Of two numbers for one length the first was noted too early.
                while trail.last().is_some_and(|l| l.len >= m.len) {
                    trail.pop();
                }
                trail.push(m);
            }
            let done = sync(&path).and_then(|_| {
                let mut f = File::open(&path)?;
                for i in 0..trail.len() {
                    let end = trail.get(i + 1).map_or(len, |m| m.len);
                    if let Some(m) = trail[i..].first_mut().filter(|m| m.next.is_none()) {
                        m.next = next_print(&mut f, m.len, end)?;
                    }
                }
                Ok(())
            });
            if let Err(e) = done {
                if ended {
                    return Err(e);
                }
                continue;
            }
            let extra = trail.len().saturating_sub(TRAIL);
            trail.drain(..extra);
            if let Some(v) = lock(&self.s.core).rec.video.as_mut() {
                v.trail.insert(name, trail);
            }
        }
        Ok(())
    }

    /// Before the next start, while nothing uses the files: brings all of them back to a point
    /// from which yt-dlp can go on.
    fn restore(&mut self) -> io::Result<()> {
        self.starts.clear();
        self.proven.clear();
        self.fresh.clear();
        self.marked.clear();
        let trusted = std::mem::replace(&mut self.trusted, false);
        let (mut trail, mut flushed) = {
            let c = lock(&self.s.core);
            let v = c.rec.video.as_ref();
            v.map(|v| (v.trail.clone(), v.flushed.clone()))
                .unwrap_or_default()
        };
        for e in fs::read_dir(&self.work)? {
            let e = e?;
            let name = e.file_name().to_string_lossy().into_owned();
            let base = name.strip_suffix(".ytdl").unwrap_or(&name);
            let base = base.strip_suffix(".part").unwrap_or(base);
            // Also pieces that were still under way, and what a join has left.
            let ours = base.starts_with("v.f") && store::good_file(base);
            if !ours && e.file_type()?.is_file() {
                store::remove_if_there(&e.path())?;
            }
        }
        let notes_of = |n: &str| self.work.join(format!("{n}.ytdl"));
        for (name, file, len) in files(&self.work)? {
            let part = self.work.join(format!("{name}.part"));
            let notes = notes_of(&name);
            if !trail.contains_key(&name) && !notes.exists() {
                if trusted || flushed.get(&file) == Some(&len) {
                    continue;
                }
                // The end of it may be missing or empty after a power cut.
                let sure = [&file, &format!("{name}.part")].map(|n| flushed.get(n).copied());
                let sure = sure.into_iter().flatten().max().unwrap_or(0).min(len);
                if file == name {
                    fs::rename(self.work.join(&name), &part)?;
                }
                cut(&part, sure)?;
                flushed.remove(&name);
                continue;
            }
            let list = trail.remove(&name).unwrap_or_default();
            let good = |m: &&Mark| m.len <= len && m.next.is_some();
            let Some(m) = list.iter().rev().find(good).copied() else {
                store::remove_if_there(&notes)?;
                store::remove_if_there(&self.work.join(&file))?;
                continue;
            };
            // Complete ones too: only so can they be seen to belong to the same film.
            if file == name {
                fs::rename(self.work.join(&name), &part)?;
            }
            cut(&part, m.len)?;
            fs::write(&notes, piece_notes(m.piece))?;
            let list = list.into_iter().filter(|x| x.len <= m.len).collect();
            trail.insert(name.clone(), list);
            self.marked.insert(name.clone(), m.piece);
            self.starts.insert(name, m);
        }
        trail.retain(|n, _| self.starts.contains_key(n));
        if let Some(v) = lock(&self.s.core).rec.video.as_mut() {
            (v.trail, v.flushed) = (trail, flushed);
        }
        Ok(())
    }
}

/// Films in the folder: the final name, the present one, and the length.
fn files(dir: &Path) -> io::Result<Vec<(String, String, u64)>> {
    let mut v = vec![];
    for e in fs::read_dir(dir)? {
        let Some(file) = e?.file_name().to_str().map(String::from) else {
            continue;
        };
        let name = file.strip_suffix(".part").unwrap_or(&file).to_string();
        if name.starts_with("v.f") && store::good_file(&name) {
            // Through a handle, because the folder's own entry lags behind.
            if let Ok(m) = File::open(dir.join(&file)).and_then(|f| f.metadata()) {
                v.push((name, file, m.len()));
            }
        }
    }
    Ok(v)
}

fn sync(p: &Path) -> io::Result<()> {
    fs::OpenOptions::new().write(true).open(p)?.sync_all()
}

fn cut(p: &Path, len: u64) -> io::Result<()> {
    let f = fs::OpenOptions::new().write(true).open(p)?;
    if f.metadata()?.len() > len {
        f.set_len(len)?;
    }
    Ok(())
}

/// Of up to `max` bytes from `at`.
fn print(f: &mut File, at: u64, max: u64) -> io::Result<Print> {
    f.seek(SeekFrom::Start(at))?;
    let mut b = vec![];
    f.take(max.min(PRINT)).read_to_end(&mut b)?;
    Ok(Print {
        len: b.len() as u32,
        hash: hash(&b),
    })
}

/// Of the film between a mark and `end`. A header that was put in again does not count.
fn next_print(f: &mut File, at: u64, end: u64) -> io::Result<Option<Print>> {
    let from = match header_len(f, at)? {
        Some(h) if at + h < end => at + h,
        _ => return Ok(None),
    };
    print(f, from, end - from).map(Some)
}

/// Does the header of an MP4 file begin there?
fn header_at(p: &Path, at: u64) -> io::Result<bool> {
    let mut f = File::open(p)?;
    let mut b = [0u8; 8];
    f.seek(SeekFrom::Start(at))?;
    f.read_exact(&mut b)?;
    Ok(&b[4..] == b"ftyp")
}

fn piece_notes(piece: u64) -> String {
    format!(
        "{{\"downloader\": {{\"current_fragment\": {{\"index\": {piece}}}, \"extra_state\": {{}}}}}}"
    )
}

fn read_piece(p: &Path) -> Option<u64> {
    let v: serde_json::Value = serde_json::from_slice(&fs::read(p).ok()?).ok()?;
    v.pointer("/downloader/current_fragment/index")?.as_u64()
}

/// Names of files for which there is a `.ytdl`.
fn in_pieces(dir: &Path) -> io::Result<Vec<String>> {
    let mut v = vec![];
    for e in fs::read_dir(dir)? {
        let name = e?.file_name();
        if let Some(n) = name.to_str().and_then(|n| n.strip_suffix(".ytdl")) {
            v.push(n.to_string());
        }
    }
    Ok(v)
}

fn folder_size(dir: &Path) -> u64 {
    let Ok(all) = fs::read_dir(dir) else { return 0 };
    // Through a handle, because the folder's own entry lags behind.
    all.flatten()
        .filter_map(|e| fs::metadata(e.path()).ok())
        .map(|m| m.len())
        .sum()
}

fn received(h: &Heard) -> u64 {
    let new = |p: &Part| p.first.map_or(0, |f| p.have.saturating_sub(f));
    h.parts.values().map(new).sum()
}

fn hear(h: &Mutex<Heard>, ours: &[String], line: &str) {
    let mut h = lock(h);
    h.lines += 1;
    match ytdlp::read_line(line) {
        Some(Line::Progress {
            format,
            running,
            have,
            total,
            exact,
            pieces,
            count,
        }) if ours.contains(&format) => {
            let p = h.parts.entry(format).or_default();
            // A part that was there already has no count of its own.
            let have = have.or(total.filter(|_| !running)).unwrap_or(0);
            p.have = p.have.max(have);
            if running {
                p.total = total.or(p.total);
                p.fixed |= exact && !pieces;
                p.count = count.filter(|_| pieces).or(p.count);
                p.first.get_or_insert(have);
                h.receiving = true;
            } else {
                p.total = total.or(p.total).or(Some(p.have));
            }
        }
        Some(Line::Id { secs, id }) => {
            h.identity = Some(Identity {
                id: hash(id.as_bytes()),
                secs,
            })
        }
        Some(Line::Done(format, name)) if ours.contains(&format) => {
            h.done.insert(format, name);
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_of_two_parts() {
        let h = Mutex::new(Heard::default());
        let ours = ["137".to_string(), "140".to_string()];
        let say = |l: &str| hear(&h, &ours, l);
        say("TP|downloading|137|500|1000|NA|NA|NA");
        say("TP|downloading|evil|99999|99999|NA|NA|NA");
        say("TP|downloading|137|900|1000|NA|NA|NA");
        assert_eq!(received(&lock(&h)), 400);
        say("TP|finished|137|1000|1000|NA|NA|NA");
        say("TP|finished|140|NA|77|NA|NA|NA");
        let g = lock(&h);
        assert_eq!(g.parts.len(), 2);
        assert_eq!(g.parts["140"].have, 77);
        assert!(g.parts["137"].fixed && !g.parts["140"].fixed);
        assert_eq!(received(&g), 500);
    }

    #[test]
    fn when_a_new_limit_is_worth_a_restart() {
        let old = Limit::new(None, Some(1_000_000), 2);
        assert_eq!(old.now, Some(500_000));
        let (young, long) = (Duration::from_secs(5), Duration::from_secs(60));
        let share = |n| Limit::new(None, Some(1_000_000), n);
        assert_eq!(old.patience(&old, long), None);
        // By the user: soon.
        let own = Limit::new(Some(400_000), Some(1_000_000), 2);
        assert_eq!(old.patience(&own, young), Some(LIMIT_SETTLE));
        assert_eq!(
            old.patience(&Limit::new(None, None, 2), young),
            Some(LIMIT_SETTLE)
        );
        // By the number of downloads: slowly, and not for a little.
        assert_eq!(old.patience(&share(1), young), None);
        assert_eq!(old.patience(&share(1), long), Some(SHARE_SETTLE));
        assert_eq!(share(5).patience(&share(4), long), None);
        assert_eq!(share(4).patience(&share(5), long), None);
        // Without an effect.
        let own = Limit::new(Some(1_000), Some(1_000_000), 2);
        let other = Limit::new(Some(1_000), Some(1_000_000), 9);
        assert_eq!(own.patience(&other, long), None);
    }

    #[test]
    fn notes_like_those_of_yt_dlp() {
        let d = crate::util::testutil::TempDir::new();
        let p = d.path().join("v.mp4.ytdl");
        fs::write(&p, piece_notes(12)).unwrap();
        assert_eq!(read_piece(&p), Some(12));
        assert_eq!(in_pieces(d.path()).unwrap(), ["v.mp4"]);
        fs::write(&p, "{\"downloader\": {\"curr").unwrap();
        assert_eq!(read_piece(&p), None);
    }
}
