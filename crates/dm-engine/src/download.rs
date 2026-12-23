//! Coordinator of one running download: opens connections, handles their endings,
//! and joins the segments at the end. Runs on its own thread.
use crate::assemble::{assemble, Trouble};
use crate::ramp::Ramp;
use crate::splitter::Table;
use crate::state::{Conn, Env, Shared};
use crate::store::{prune_segments, remove_if_there, seg_path, Existing};
use crate::util::{disk_err, lock, now_ms};
use crate::worker::{End, Failure, Job, OVERLAP};
use dm_api::*;
use std::collections::VecDeque;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

const TICK: Duration = Duration::from_millis(50);
const SAVE_EVERY: Duration = Duration::from_secs(5);
/// Flushed data is recorded sooner, but not more often than this.
const SAVE_GAP: Duration = Duration::from_millis(500);
const RATE_WINDOW: Duration = Duration::from_secs(3);
/// Stop waits this long for connections stuck in name lookup or connecting. They hold
/// no file and have lost their segment, so they can finish on their own.
const SOFT_STOP: Duration = Duration::from_millis(700);
const HARD_STOP: Duration = Duration::from_secs(8);
const MAX_MISMATCHES: u32 = 3;
/// Whole-file restarts per run when a server without validators keeps changing the file.
const MAX_RESTARTS: u32 = 3;

/// Never repeats while the program runs, so a connection left behind by an earlier run
/// cannot be mistaken for one of this run.
fn new_token() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

pub enum Msg {
    End(u64, End),
    Wake,
}

#[derive(Debug)]
pub enum Outcome {
    Stopped,
    Complete,
    Failed(EngineError),
    Ask(PromptKind, Option<String>),
}

/// Handle the manager keeps for a running download.
pub struct Running {
    stop: Arc<AtomicBool>,
    wake: Sender<Msg>,
}
impl Running {
    pub fn stop(&self) {
        self.stop.store(true, Ordering::Release);
        let _ = self.wake.send(Msg::Wake);
    }
}

/// Starts the coordinator. `report` gets every status change, `done` the outcome.
pub fn start(
    shared: Arc<Shared>,
    env: Arc<Env>,
    report: impl Fn(Status) + Send + 'static,
    accepted: impl Fn() + Send + 'static,
    done: impl FnOnce(Outcome) + Send + 'static,
) -> Result<Running, EngineError> {
    let stop = Arc::new(AtomicBool::new(false));
    let (tx, rx) = channel();
    let handle = Running {
        stop: stop.clone(),
        wake: tx.clone(),
    };
    shared.running.store(true, Ordering::Release);
    let for_error = shared.clone();
    std::thread::Builder::new()
        .name(format!("download-{}", shared.id.0))
        .spawn(move || {
            env.running.fetch_add(1, Ordering::Relaxed);
            if lock(&shared.core).rec.video.is_some() {
                let go = || crate::video::run(&shared, &env, &stop, &report);
                let out = catch_unwind(AssertUnwindSafe(go))
                    .unwrap_or_else(|_| Outcome::Failed(EngineError::Io("internal error".into())));
                env.running.fetch_sub(1, Ordering::Relaxed);
                shared.running.store(false, Ordering::Release);
                return done(out);
            }
            let now = Instant::now();
            let mut run = Run {
                shared: shared.clone(),
                env: env.clone(),
                stop,
                tx,
                rx,
                report: Box::new(report),
                accepted: Box::new(accepted),
                told: false,
                last: None,
                started: now,
                ramp: Ramp::new(0),
                hold_until: now,
                extra_hold: None,
                check_first: false,
                alive: None,
                failures: 0,
                mismatches: 0,
                file_resets: 0,
                saved_at: now,
                samples: VecDeque::new(),
            };
            let out = catch_unwind(AssertUnwindSafe(|| run.go()))
                .unwrap_or_else(|_| Outcome::Failed(EngineError::Io("internal error".into())));
            run.halt();
            env.running.fetch_sub(1, Ordering::Relaxed);
            shared.running.store(false, Ordering::Release);
            done(out);
        })
        .map_err(|e| {
            for_error.running.store(false, Ordering::Release);
            EngineError::Io(e.to_string())
        })?;
    Ok(handle)
}

struct Run {
    shared: Arc<Shared>,
    env: Arc<Env>,
    stop: Arc<AtomicBool>,
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    report: Box<dyn Fn(Status) + Send>,
    /// Tells the manager to take over accepted logins.
    accepted: Box<dyn Fn() + Send>,
    told: bool,
    last: Option<Status>,
    started: Instant,
    ramp: Ramp,
    /// No new connection before this moment.
    hold_until: Instant,
    /// Until then not more than this many: the server refused more.
    extra_hold: Option<(Instant, u8)>,
    /// The server does not allow a second request while the first one waits.
    check_first: bool,
    /// When data last arrived, unless a quick retry already followed.
    alive: Option<Instant>,
    /// Failed attempts in a row without any progress.
    failures: u32,
    mismatches: u32,
    file_resets: u32,
    saved_at: Instant,
    samples: VecDeque<(Instant, u64)>,
}

impl Run {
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
        match self.prepare() {
            Ok(None) => {}
            Ok(Some(o)) => return o,
            Err(e) => return Outcome::Failed(e),
        }
        loop {
            if self.stopped() {
                return Outcome::Stopped;
            }
            if lock(&self.shared.core).table.complete() {
                self.halt();
                self.status(Status::Assembling);
                let stop = self.stop.clone();
                match assemble(&self.shared, &|| stop.load(Ordering::Acquire)) {
                    Ok(()) => return Outcome::Complete,
                    Err(Trouble::Stopped) => return Outcome::Stopped,
                    Err(Trouble::Failed(e)) => return Outcome::Failed(e),
                    Err(Trouble::Lost) => {
                        self.failures += 1;
                        if self.failures > 3 {
                            return Outcome::Failed(EngineError::DataMismatch);
                        }
                        if let Err(e) = self.set_dirty() {
                            return Outcome::Failed(e);
                        }
                    }
                }
            }
            if let Err(o) = self.tick() {
                return o;
            }
            match self.rx.recv_timeout(TICK) {
                Ok(Msg::End(token, end)) => {
                    if let Some(o) = self.ended(token, end) {
                        return o;
                    }
                }
                Ok(Msg::Wake) | Err(RecvTimeoutError::Timeout) => {}
                // We hold a sender ourselves, so this cannot happen.
                Err(RecvTimeoutError::Disconnected) => return Outcome::Stopped,
            }
        }
    }

    fn set_dirty(&self) -> Result<(), EngineError> {
        lock(&self.shared.core).rec.clean = false;
        self.shared.save()
    }

    fn prepare(&mut self) -> Result<Option<Outcome>, EngineError> {
        {
            let mut c = lock(&self.shared.core);
            c.rec.last_try = Some(now_ms());
            c.by_number.clear();
            c.retrying.clear();
            c.rate = 0;
            let started = c.table.downloaded() > 0;
            if !started && c.rec.assembly.is_none() && c.rec.existing == Existing::Fail {
                let p = c.rec.dir.join(&c.rec.file_name);
                if p.symlink_metadata().is_ok() {
                    return Ok(Some(Outcome::Failed(EngineError::FileExists)));
                }
            }
            // Of unknown length: no server can continue it reliably.
            if started && c.table.size().is_none() {
                return Ok(Some(Outcome::Ask(PromptKind::CannotResume, None)));
            }
        }
        self.set_dirty()?;
        Ok(None)
    }

    /// Most connections allowed now.
    fn limit(&self, c: &crate::state::Core) -> u8 {
        if c.rec.resumable != Some(true) || c.table.size().is_none() {
            return 1;
        }
        let s = self.env.settings();
        let site = crate::settings::site_limit(&s, &c.rec.url);
        match (c.rec.max_connections, site) {
            (Some(own), Some(site)) => own.min(site),
            (Some(n), None) | (None, Some(n)) => n,
            (None, None) => s.max_connections,
        }
    }

    fn tick(&mut self) -> Result<(), Outcome> {
        let now = Instant::now();
        self.measure(now);
        let news = lock(&self.shared.core).trials.iter().any(|t| t.accepted);
        if news && !self.told {
            (self.accepted)();
        }
        self.told = news;
        let (open, receiving, target) = {
            let c = lock(&self.shared.core);
            let open = c.conns.len() as u8;
            let receiving = c
                .conns
                .iter()
                .filter(|x| x.state == ConnState::Receiving)
                .count() as u8;
            let limit = self.limit(&c);
            let left = c.table.remaining().unwrap_or(0);
            let ms = now.duration_since(self.started).as_millis() as u64;
            let target = self
                .ramp
                .poll(ms, open, open > 0 && open == receiving, limit, left);
            (open, receiving, target)
        };
        let target = match self.extra_hold {
            Some((until, most)) if now < until => target.min(most.max(1)),
            _ => target,
        };
        if receiving > 0 {
            self.alive = Some(now);
            self.status(Status::Downloading);
        }
        if now >= self.hold_until {
            for _ in open..target {
                if !self.open_connection()? {
                    break;
                }
            }
        }
        let unsaved = lock(&self.shared.core).unsaved;
        let since = now.duration_since(self.saved_at);
        if since >= SAVE_EVERY || unsaved && since >= SAVE_GAP {
            self.saved_at = now;
            self.shared.save().map_err(Outcome::Failed)?;
        }
        Ok(())
    }

    fn measure(&mut self, now: Instant) {
        let mut c = lock(&self.shared.core);
        let due = self
            .samples
            .back()
            .is_none_or(|(t, _)| now.duration_since(*t) >= Duration::from_millis(200));
        if !due {
            return;
        }
        self.samples.push_back((now, c.received));
        while self.samples.len() > 2
            && self
                .samples
                .get(1)
                .is_some_and(|(t, _)| now.duration_since(*t) >= RATE_WINDOW)
        {
            self.samples.pop_front();
        }
        if let Some((t, b)) = self.samples.front() {
            let secs = now.duration_since(*t).as_secs_f64();
            if secs > 0.1 {
                c.rate = (c.received.saturating_sub(*b) as f64 / secs) as u64;
            }
        }
    }

    /// `Ok(false)` if there is nothing left to hand out.
    fn open_connection(&mut self) -> Result<bool, Outcome> {
        let token = new_token();
        let cancel = Arc::new(AtomicBool::new(false));
        let (assigned, number, fresh) = {
            let mut c = lock(&self.shared.core);
            // Too little data to compare with is as good as none.
            let fresh = c.conns.is_empty()
                && c.rec.assembly.is_none()
                && c.table.segs().iter().all(|s| s.done() < OVERLAP);
            let Some(a) = c.table.assign(token) else {
                return Ok(false);
            };
            let number = (1..=u8::MAX)
                .find(|n| c.conns.iter().all(|x| x.number != *n))
                .unwrap_or(u8::MAX);
            c.retrying.retain(|n| *n != number);
            c.conns.push(Conn {
                token,
                number,
                state: ConnState::Connecting,
                cancel: cancel.clone(),
                file_open: false,
            });
            (a, number, fresh)
        };
        if assigned.split {
            // Both halves must be on disk before the new one gets data.
            if let Err(e) = self.shared.save() {
                self.forget(token);
                return Err(Outcome::Failed(e));
            }
        }
        if matches!(self.last, Some(Status::WaitingRetry { .. })) {
            self.status(Status::Connecting);
        }
        let job = Job {
            shared: self.shared.clone(),
            env: self.env.clone(),
            token,
            number,
            seg: assigned.id,
            fresh,
            check_first: self.check_first,
            cancel,
        };
        let tx = self.tx.clone();
        let spawned = std::thread::Builder::new()
            .name(format!("connection-{}-{number}", self.shared.id.0))
            .stack_size(512 * 1024)
            .spawn(move || {
                let end = catch_unwind(AssertUnwindSafe(|| job.run())).unwrap_or_else(|_| {
                    End::Failed(Failure {
                        error: EngineError::Io("internal error".into()),
                        fatal: true,
                        local: true,
                        progressed: false,
                        retry_after: None,
                    })
                });
                let _ = tx.send(Msg::End(token, end));
            });
        if let Err(e) = spawned {
            self.forget(token);
            if lock(&self.shared.core).conns.is_empty() {
                return Err(Outcome::Failed(EngineError::Io(e.to_string())));
            }
            // Out of threads: carry on with the connections we have.
            let open = lock(&self.shared.core).conns.len() as u8;
            self.extra_hold = Some((Instant::now() + Duration::from_secs(5), open));
            return Ok(false);
        }
        Ok(true)
    }

    fn forget(&self, token: u64) -> Option<u8> {
        let mut c = lock(&self.shared.core);
        c.table.release(token);
        let i = c.conns.iter().position(|x| x.token == token)?;
        Some(c.conns.swap_remove(i).number)
    }

    /// Ends every connection and waits until no segment file is open.
    fn halt(&mut self) {
        {
            let mut c = lock(&self.shared.core);
            c.retrying.clear();
            for x in &c.conns {
                x.cancel.store(true, Ordering::Release);
            }
        }
        let t0 = Instant::now();
        let mut clean = true;
        loop {
            let (left, writing) = {
                let c = lock(&self.shared.core);
                (c.conns.len(), c.conns.iter().any(|x| x.file_open))
            };
            if left == 0 || (!writing && t0.elapsed() > SOFT_STOP) {
                break;
            }
            if t0.elapsed() > HARD_STOP {
                clean = false;
                break;
            }
            if let Ok(Msg::End(token, _)) = self.rx.recv_timeout(Duration::from_millis(20)) {
                self.forget(token);
            }
        }
        let mut c = lock(&self.shared.core);
        let tokens: Vec<u64> = c.conns.drain(..).map(|x| x.token).collect();
        tokens.into_iter().for_each(|t| c.table.release(t));
        c.rate = 0;
        // Everything received is flushed only if every connection said goodbye.
        let flushed = c.table.segs().iter().all(|s| s.synced == s.done());
        c.rec.clean = clean && flushed;
        drop(c);
        let _ = self.shared.save();
    }

    fn ended(&mut self, token: u64, end: End) -> Option<Outcome> {
        let number = self.forget(token)?;
        let open = lock(&self.shared.core).conns.len();
        match end {
            End::Cancelled => None,
            End::Done => {
                self.failures = 0;
                self.shared.save().err().map(Outcome::Failed)
            }
            End::WithoutRange => None,
            End::Mismatch { seg, vouched } => self.mismatch(seg, vouched),
            End::CheckFailed(_) if open == 0 && !self.check_first => {
                self.check_first = true;
                None
            }
            End::CheckFailed(f) => self.failed(f, number),
            End::Ask(kind, site)
                if open == 0 || matches!(kind, PromptKind::RemoteChanged { .. }) =>
            {
                Some(Outcome::Ask(kind, site))
            }
            End::Ask(..) => {
                // The others still work: just use fewer connections.
                self.refused();
                None
            }
            End::Failed(f) => self.failed(f, number),
        }
    }

    fn refused(&mut self) {
        let working = lock(&self.shared.core)
            .conns
            .iter()
            .filter(|c| c.state == ConnState::Receiving)
            .count();
        self.ramp.refused(working as u8);
    }

    fn failed(&mut self, f: Failure, number: u8) -> Option<Outcome> {
        let open = lock(&self.shared.core).conns.len();
        let settings = self.env.settings();
        let now = Instant::now();
        if open > 0 && !f.local {
            if !f.progressed {
                self.refused();
            }
            lock(&self.shared.core).retrying.push(number);
            let pause = f.retry_after.unwrap_or(Duration::from_secs(1));
            // The working ones may be replaced as they finish; only more must wait.
            let until = self.extra_hold.map_or(now, |(t, _)| t).max(now + pause);
            self.extra_hold = Some((until, open as u8));
            return None;
        }
        if f.fatal {
            return Some(Outcome::Failed(f.error));
        }
        let single = lock(&self.shared.core).rec.resumable == Some(false);
        if single {
            // What we have cannot be continued.
            if let Err(e) = self.reset_file() {
                return Some(Outcome::Failed(e));
            }
        } else if f.progressed && settings.max_retries > 0 {
            self.failures = 0;
            lock(&self.shared.core).retrying.push(number);
            self.hold_until = now + Duration::from_millis(250);
            return None;
        }
        self.failures += 1;
        if self.failures > settings.max_retries {
            return Some(Outcome::Failed(f.error));
        }
        let mut wait = Duration::from_secs(settings.retry_delay_secs as u64);
        if let Some(after) = f.retry_after {
            // A server that allows few connections may still count the one that just ended,
            // so ask once more soon before believing a long wait.
            let quick = self
                .alive
                .take()
                .is_some_and(|t| now.duration_since(t) < Duration::from_secs(2));
            wait = if quick {
                Duration::from_secs(1)
            } else {
                wait.max(after)
            };
        }
        self.hold_until = now + wait;
        lock(&self.shared.core).retrying = vec![number];
        self.status(Status::WaitingRetry {
            at: now_ms().saturating_add(wait.as_millis() as i64),
        });
        None
    }

    fn mismatch(&mut self, seg: u32, vouched: bool) -> Option<Outcome> {
        let (refreshed, size) = {
            let c = lock(&self.shared.core);
            (c.rec.refreshed, c.table.size())
        };
        if refreshed {
            // The new address leads to another file. What we have is still good.
            self.halt();
            return Some(Outcome::Ask(
                PromptKind::RemoteChanged {
                    old_size: size,
                    new_size: size,
                    etag_changed: false,
                    modified_changed: false,
                },
                None,
            ));
        }
        self.mismatches += 1;
        if vouched && self.mismatches < MAX_MISMATCHES {
            return self.reset_segment(seg).err().map(Outcome::Failed);
        }
        // Without the server's word that it is the same file, all data is suspect.
        let most = if vouched { 1 } else { MAX_RESTARTS };
        if self.file_resets >= most {
            return Some(Outcome::Failed(EngineError::DataMismatch));
        }
        self.file_resets += 1;
        self.mismatches = 0;
        self.halt();
        self.reset_file().err().map(Outcome::Failed)
    }

    fn reset_file(&mut self) -> Result<(), EngineError> {
        reset(&self.shared)?;
        self.set_dirty()
    }

    /// Forgets one segment that no connection holds.
    fn reset_segment(&mut self, id: u32) -> Result<(), EngineError> {
        let p = seg_path(&self.shared.folder, id);
        remove_if_there(&p).map_err(|e| disk_err(&e))?;
        lock(&self.shared.core).table.reset(id);
        self.shared.save()
    }
}

/// Forgets all downloaded data, but not a file finished earlier. Only while no connection
/// is open.
pub fn reset(s: &Shared) -> Result<(), EngineError> {
    let part = {
        let mut c = lock(&s.core);
        c.table = Table::new(c.table.size());
        if let Some(v) = &mut c.rec.video {
            v.reset();
        }
        c.rec.assembly.take().map(|a| a.part)
    };
    // The state first: a crash in between leaves stray files, not wrong data.
    lock(&s.core).rec.clean = false;
    s.save()?;
    prune_segments(&s.folder, &|_| false).map_err(|e| disk_err(&e))?;
    crate::store::remove_dir(&crate::video::folder(&s.folder)).map_err(|e| disk_err(&e))?;
    if let Some(p) = part {
        remove_if_there(&p).map_err(|e| disk_err(&e))?;
    }
    Ok(())
}
