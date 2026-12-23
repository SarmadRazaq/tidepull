//! The manager thread owns the list of downloads and queues and carries out commands.
use crate::download::{self, Outcome, Running};
use crate::formats::{self, Choice, MAX_STREAMS};
use crate::splitter::Table;
use crate::state::{proxy_key, seal_page, site_key, Env, Shared, Trial};
use crate::store::{self, *};
use crate::util::{disk_err, lock, now_ms};
use crate::ytdlp::{self, Work};
use crate::{dpapi, filename, http, probe, queue, settings, winfs, VideoTools};
use dm_api::browser::{header_ok, MAX_COOKIES, MAX_COOKIE_HEADER, MAX_TITLE, MAX_USER_AGENT};
use dm_api::*;
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::fs::{self, File, OpenOptions};
use std::os::windows::fs::OpenOptionsExt;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

const TICK: Duration = Duration::from_millis(250);
/// Downloads running at once over all queues; more wait as `Queued`.
const MAX_RUNNING: usize = 32;
const MAX_DESCRIPTION: usize = 4096;
const SHUTDOWN_WAIT: Duration = Duration::from_secs(9);

enum Msg {
    Cmd(Command),
    Status(u64, u64, Status),
    /// A login that was typed in has been accepted.
    Accepted(u64),
    Ended(u64, u64, Outcome),
    Probed(RequestId, u64, Result<ProbeInfo, EngineError>),
    VideoProbed(RequestId, u64, Result<VideoInfo, EngineError>),
    ToolUpdated(RequestId, Result<String, EngineError>),
    Shutdown,
}

/// What the interface can read without asking the manager thread.
struct View {
    events: Mutex<VecDeque<Event>>,
    waker: Waker,
    infos: Mutex<BTreeMap<u64, DownloadInfo>>,
    queues: Mutex<Vec<QueueInfo>>,
    live: Mutex<HashMap<DownloadId, Arc<Shared>>>,
    env: Arc<Env>,
}

impl View {
    fn emit(&self, e: Event) {
        match &e {
            Event::Changed(i) => {
                lock(&self.infos).insert(i.id.0, i.clone());
            }
            Event::Removed(id) => {
                lock(&self.infos).remove(&id.0);
            }
            Event::QueuesChanged(q) => *lock(&self.queues) = q.clone(),
            _ => {}
        }
        let first = {
            let mut q = lock(&self.events);
            q.push_back(e);
            q.len() == 1
        };
        if first {
            (self.waker)();
        }
    }
}

struct Engine {
    view: Arc<View>,
    tx: Mutex<Sender<Msg>>,
    closing: AtomicBool,
    thread: Mutex<Option<JoinHandle<()>>>,
}

impl EngineApi for Engine {
    fn initial_state(&self) -> InitialState {
        InitialState {
            downloads: lock(&self.view.infos).values().cloned().collect(),
            queues: lock(&self.view.queues).clone(),
            settings: (*self.view.env.settings()).clone(),
        }
    }
    fn send(&self, cmd: Command) -> Result<(), EngineError> {
        if self.closing.load(Ordering::Acquire) {
            return Err(EngineError::ShuttingDown);
        }
        lock(&self.tx)
            .send(Msg::Cmd(cmd))
            .map_err(|_| EngineError::ShuttingDown)
    }
    fn drain_events(&self) -> Vec<Event> {
        lock(&self.view.events).drain(..).collect()
    }
    fn active_progress(&self) -> Vec<(DownloadId, Progress)> {
        let all: Vec<Arc<Shared>> = lock(&self.view.live).values().cloned().collect();
        let mut v: Vec<_> = all
            .iter()
            .filter_map(|s| Some((s.id, s.progress()?)))
            .collect();
        v.sort_by_key(|(id, _)| *id);
        v
    }
    fn details(&self, id: DownloadId) -> Option<Details> {
        let s = lock(&self.view.live).get(&id).cloned()?;
        Some(s.details())
    }
    fn shutdown(&self) {
        self.closing.store(true, Ordering::Release);
        // Held until done, so a second caller also returns only after the end.
        let mut t = lock(&self.thread);
        if let Some(h) = t.take() {
            let _ = lock(&self.tx).send(Msg::Shutdown);
            let _ = h.join();
        }
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// What to do once a running download has stopped.
#[derive(Clone, Copy, Debug, PartialEq)]
enum After {
    Nothing,
    Resume,
    Redownload,
    Requeue,
    Delete(DeleteFiles),
}

struct Item {
    shared: Arc<Shared>,
    run: Option<Running>,
    /// Tells messages of this run from those of an earlier one.
    run_no: u64,
    stopping: bool,
    after: After,
    /// With the `site_key` that a login is for.
    prompt: Option<(PromptId, PromptKind, Option<String>)>,
    /// Started by hand, waiting for one of the `MAX_RUNNING` places.
    waiting: bool,
    /// Another address, to be used once the present run has stopped.
    fresh: Option<Fresh>,
}

/// A checked and sealed request that replaces the one of a download.
struct Fresh {
    ask: Checked,
    credentials: Option<String>,
    cookies: Option<String>,
}

impl Item {
    fn new(shared: Shared) -> Self {
        Item {
            shared: Arc::new(shared),
            run: None,
            run_no: 0,
            stopping: false,
            after: After::Nothing,
            prompt: None,
            waiting: false,
            fresh: None,
        }
    }
    fn status(&self) -> Status {
        lock(&self.shared.core).rec.status.clone()
    }
    /// Only while nothing runs. The data stays; it is compared with what the new address sends.
    fn take_fresh(&mut self) {
        let Some(f) = self.fresh.take() else { return };
        let mut c = lock(&self.shared.core);
        let site = |u: &str| http::parse_url(u).ok().map(|(u, _)| site_key(&u));
        if f.credentials.is_some() || site(&c.rec.url) != site(f.ask.url.as_str()) {
            c.rec.credentials = f.credentials;
            c.credentials = f.ask.credentials;
        }
        c.trials.clear();
        c.rec.url = f.ask.url.to_string();
        if f.ask.referer.is_some() {
            c.rec.referer = f.ask.referer;
        }
        if f.ask.user_agent.is_some() {
            c.rec.user_agent = f.ask.user_agent;
        }
        if f.cookies.is_some() {
            c.rec.cookies = f.cookies;
        }
        c.browser = Arc::new(c.rec.browser());
        // Another server has marks and habits of its own.
        c.rec.etag = None;
        c.rec.last_modified = None;
        c.rec.no_range = false;
        c.rec.resumable = None;
        c.rec.refreshed = true;
    }
    fn is_video(&self) -> bool {
        lock(&self.shared.core).rec.video.is_some()
    }
    fn queue(&self) -> Option<u32> {
        lock(&self.shared.core).rec.queue
    }
    /// Forgets logins that no server has accepted, all or only those for `site`.
    fn drop_logins(&self, site: Option<&str>) {
        lock(&self.shared.core)
            .trials
            .retain(|t| t.accepted || site.is_some_and(|s| s != t.key));
    }
}

struct Probe {
    no: u64,
    cancel: Arc<AtomicBool>,
    video: bool,
}

struct Manager {
    root: PathBuf,
    view: Arc<View>,
    env: Arc<Env>,
    tx: Sender<Msg>,
    items: BTreeMap<u64, Item>,
    queues: BTreeMap<u32, QueueRec>,
    last_stop: HashMap<u32, String>,
    /// DPAPI blobs as stored on disk.
    sealed: BTreeMap<String, String>,
    probes: HashMap<RequestId, Probe>,
    /// Threads that have a tree of processes of their own.
    helpers: Vec<JoinHandle<()>>,
    /// yt-dlp is being replaced: tells it to stop.
    updating: Option<Arc<AtomicBool>>,
    next_id: u64,
    counter: u64,
    closing: bool,
    _lock: File,
}

fn mkdir(p: &Path) -> Result<(), EngineError> {
    fs::create_dir_all(p).map_err(|e| disk_err(&e))
}

pub fn start(
    root: PathBuf,
    video: VideoTools,
    waker: Waker,
) -> Result<Arc<dyn EngineApi>, EngineError> {
    let root = std::path::absolute(&root).map_err(|e| disk_err(&e))?;
    let downloads = root.join("downloads");
    mkdir(&downloads)?;
    let guard = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .share_mode(0)
        .open(root.join("engine.lock"))
        .map_err(|e| match winfs::is_busy(&e) {
            true => EngineError::Io("the data folder is in use by another instance".into()),
            false => disk_err(&e),
        })?;

    // Left by a crash while asking for qualities. In use for a moment longer, perhaps.
    let _ = store::remove_dir(&helper_dir(&root));

    let mut early = Vec::new();
    let mut corrupt = |id| {
        early.push(Event::CommandFailed {
            id,
            error: EngineError::StateCorrupt,
        })
    };

    let good = |f: &SettingsFile| {
        f.schema == SCHEMA && settings::check_settings(f.settings.clone(), &root).is_ok()
    };
    let conf = match read_json(&root, "settings", good) {
        Loaded::Ok(f) => settings::check_settings(f.settings, &root)?,
        Loaded::Missing => settings::default_settings(&root),
        Loaded::Corrupt => {
            corrupt(None);
            settings::default_settings(&root)
        }
    };

    let mut sealed = BTreeMap::new();
    let mut secrets = HashMap::new();
    match read_json(&root, "secrets", |f: &SecretsFile| f.schema == SCHEMA) {
        Loaded::Ok(f) => {
            for e in f.entries {
                if e.slot != "proxy" && !e.slot.contains("://") {
                    continue;
                }
                // Unreadable after moving to another Windows account: ask again then.
                if let Some(c) = dpapi::open(&e.data) {
                    secrets.insert(e.slot.clone(), c);
                    sealed.insert(e.slot, e.data);
                }
            }
        }
        Loaded::Missing => {}
        Loaded::Corrupt => corrupt(None),
    }

    let mut queues = BTreeMap::new();
    let mut next_id = 1;
    let good = |f: &QueuesFile| {
        f.schema == SCHEMA
            && f.queues
                .iter()
                .all(|q| queue::check(q.info.clone()).is_ok())
    };
    match read_json(&root, "queues", good) {
        Loaded::Ok(f) => {
            next_id = f.next_id.clamp(1, u64::MAX / 2);
            for mut q in f.queues {
                q.info.running = false;
                queues.insert(q.info.id.0, q);
            }
        }
        Loaded::Missing => {}
        Loaded::Corrupt => corrupt(None),
    }
    queues.entry(0).or_insert_with(|| QueueRec {
        info: queue::main_queue(),
        last_start: None,
    });

    let mut items = BTreeMap::new();
    for e in fs::read_dir(&downloads).map_err(|e| disk_err(&e))? {
        let e = e.map_err(|e| disk_err(&e))?;
        let name = e.file_name();
        let id = name.to_str().and_then(|n| n.parse::<u64>().ok());
        let Some(id) = id.filter(|i| *name == *i.to_string() && *i < u64::MAX / 2) else {
            continue;
        };
        // Also for unreadable ones: their number must not be given out again.
        next_id = next_id.max(id + 1);
        let folder = e.path();
        match load_download(&folder, id) {
            Ok((mut rec, table)) => {
                rec.status = match rec.status {
                    Status::Complete if rec.finished.is_some() => Status::Complete,
                    Status::Queued if rec.queue.is_some() => Status::Queued,
                    Status::Failed(e) => Status::Failed(e),
                    _ => Status::Stopped,
                };
                if rec.queue.is_some_and(|q| !queues.contains_key(&q)) {
                    rec.queue = None;
                    if rec.status == Status::Queued {
                        rec.status = Status::Stopped;
                    }
                }
                items.insert(id, Item::new(Shared::new(folder, rec, table)));
            }
            // An empty folder is left by a crash while adding or deleting.
            Err(EngineError::NotFound) => {
                let _ = fs::remove_dir(&folder);
            }
            Err(_) => corrupt(Some(DownloadId(id))),
        }
    }

    let env = Arc::new(Env::new(conf, secrets, video));
    let view = Arc::new(View {
        events: Mutex::new(early.into()),
        waker,
        infos: Mutex::new(items.iter().map(|(k, i)| (*k, i.shared.info())).collect()),
        queues: Mutex::new(queues.values().map(|q| q.info.clone()).collect()),
        live: Mutex::new(
            items
                .values()
                .map(|i: &Item| (i.shared.id, i.shared.clone()))
                .collect(),
        ),
        env: env.clone(),
    });
    let (tx, rx) = channel();
    let manager = Manager {
        root,
        view: view.clone(),
        env,
        tx: tx.clone(),
        items,
        queues,
        last_stop: HashMap::new(),
        sealed,
        probes: HashMap::new(),
        helpers: Vec::new(),
        updating: None,
        next_id,
        counter: 0,
        closing: false,
        _lock: guard,
    };
    if !lock(&view.events).is_empty() {
        (view.waker)();
    }
    let thread = std::thread::Builder::new()
        .name("engine".into())
        .spawn(move || manager.run(rx))
        .map_err(|e| EngineError::Io(e.to_string()))?;
    Ok(Arc::new(Engine {
        view,
        tx: Mutex::new(tx),
        closing: AtomicBool::new(false),
        thread: Mutex::new(Some(thread)),
    }))
}

impl Manager {
    fn run(mut self, rx: Receiver<Msg>) {
        loop {
            let msg = rx.recv_timeout(TICK);
            if matches!(msg, Ok(Msg::Shutdown) | Err(RecvTimeoutError::Disconnected)) {
                break;
            }
            // One bad command must not take the whole engine down.
            let r = catch_unwind(AssertUnwindSafe(|| {
                if let Ok(m) = msg {
                    self.handle(m);
                }
                self.schedules();
                self.pump();
            }));
            if r.is_err() {
                self.fail(None, EngineError::Io("internal error".into()));
            }
        }
        self.close(rx);
    }

    fn close(mut self, rx: Receiver<Msg>) {
        self.closing = true;
        for (_, p) in self.probes.drain() {
            p.cancel.store(true, Ordering::Release);
        }
        if let Some(u) = &self.updating {
            u.store(true, Ordering::Release);
        }
        for i in self.items.values_mut() {
            i.stopping = true;
            i.drop_logins(None);
            if matches!(i.after, After::Resume | After::Redownload) {
                i.after = After::Nothing;
            }
            if let Some(r) = &i.run {
                r.stop();
            }
        }
        let t0 = Instant::now();
        while self.items.values().any(|i| i.run.is_some()) && t0.elapsed() < SHUTDOWN_WAIT {
            if let Ok(m @ (Msg::Ended(..) | Msg::Status(..) | Msg::Accepted(_))) =
                rx.recv_timeout(Duration::from_millis(100))
            {
                self.handle(m);
            }
        }
        // Each ends its processes first.
        while self.helpers.iter().any(|h| !h.is_finished()) && t0.elapsed() < SHUTDOWN_WAIT {
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn handle(&mut self, m: Msg) {
        match m {
            Msg::Cmd(c) => self.command(c),
            Msg::Status(id, no, s) => {
                if self.items.get(&id).is_some_and(|i| i.run_no == no) {
                    self.set_status(id, s);
                }
            }
            Msg::Accepted(id) => self.keep_logins(id),
            Msg::Ended(id, no, o) => {
                if self.items.get(&id).is_some_and(|i| i.run_no == no) {
                    self.ended(id, o);
                }
            }
            Msg::Probed(req, no, result) => {
                // A cancelled or replaced probe reports nothing.
                if self.probes.get(&req).is_some_and(|p| p.no == no) {
                    self.probes.remove(&req);
                    self.view.emit(Event::ProbeDone { req, result });
                }
            }
            Msg::VideoProbed(req, no, result) => {
                if self.probes.get(&req).is_some_and(|p| p.no == no) {
                    self.probes.remove(&req);
                    self.view.emit(Event::VideoProbed { req, result });
                }
            }
            Msg::ToolUpdated(req, result) => {
                self.updating = None;
                self.view.emit(Event::VideoToolUpdated { req, result });
            }
            Msg::Shutdown => {}
        }
    }

    // ---- small helpers ----

    fn fail(&self, id: Option<DownloadId>, error: EngineError) {
        self.view.emit(Event::CommandFailed { id, error });
    }

    fn changed(&self, id: u64) {
        if let Some(i) = self.items.get(&id) {
            self.view.emit(Event::Changed(i.shared.info()));
        }
    }

    fn save(&self, id: u64) {
        if let Some(i) = self.items.get(&id) {
            if let Err(e) = i.shared.save() {
                self.fail(Some(DownloadId(id)), e);
            }
        }
    }

    fn set_status(&self, id: u64, s: Status) {
        if let Some(i) = self.items.get(&id) {
            {
                let mut c = lock(&i.shared.core);
                // The coordinator records completion itself, before it reports.
                if c.rec.status == Status::Complete && i.run.is_some() {
                    return;
                }
                c.rec.status = s;
            }
            self.changed(id);
        }
    }

    fn queue_list(&self) -> Vec<QueueInfo> {
        self.queues.values().map(|q| q.info.clone()).collect()
    }

    fn save_queues(&self) -> Result<(), EngineError> {
        write_json(
            &self.root,
            "queues",
            &QueuesFile {
                schema: SCHEMA,
                next_id: self.next_id,
                queues: self.queues.values().cloned().collect(),
            },
        )
    }

    fn queues_changed(&self) {
        if let Err(e) = self.save_queues() {
            self.fail(None, e);
        }
        self.view.emit(Event::QueuesChanged(self.queue_list()));
    }

    /// Members of a queue in order.
    fn members(&self, q: u32) -> Vec<u64> {
        let mut v: Vec<(u32, u64)> = self
            .items
            .iter()
            .filter_map(|(id, i)| {
                let c = lock(&i.shared.core);
                (c.rec.queue == Some(q)).then_some((c.rec.queue_pos, *id))
            })
            .collect();
        v.sort_unstable();
        v.into_iter().map(|(_, id)| id).collect()
    }

    /// Gives the listed members positions 0, 1, 2 ...
    fn renumber(&self, order: &[u64]) {
        // All positions first: writing files takes a while, and nobody should see two
        // items in one place meanwhile.
        let mut moved = vec![];
        for (pos, id) in order.iter().enumerate() {
            if let Some(i) = self.items.get(id) {
                let mut c = lock(&i.shared.core);
                if c.rec.queue_pos != pos as u32 {
                    c.rec.queue_pos = pos as u32;
                    moved.push(*id);
                }
            }
        }
        for id in moved {
            self.save(id);
            self.changed(id);
        }
    }

    /// Puts an item at the end of a queue or takes it out. Does not save.
    fn enter_queue(&self, id: u64, q: Option<u32>) {
        let Some(i) = self.items.get(&id) else { return };
        let old = i.queue();
        if old == q {
            return;
        }
        let end = q.map_or(0, |q| self.members(q).len() as u32);
        {
            let mut c = lock(&i.shared.core);
            c.rec.queue = q;
            c.rec.queue_pos = end;
        }
        if let Some(old) = old {
            self.renumber(&self.members(old));
        }
    }

    // ---- running downloads ----

    fn running(&self) -> usize {
        self.items.values().filter(|i| i.run.is_some()).count()
    }

    /// Must wait until yt-dlp has been replaced.
    fn held(&self, id: u64) -> bool {
        self.updating.is_some() && self.items.get(&id).is_some_and(Item::is_video)
    }

    fn withdraw(&mut self, id: u64) {
        if let Some((p, ..)) = self.items.get_mut(&id).and_then(|i| i.prompt.take()) {
            self.view.emit(Event::PromptWithdrawn(p));
        }
    }

    /// Starts now, or as soon as a place is free.
    fn launch(&mut self, id: u64) {
        if self.closing {
            return;
        }
        self.withdraw(id);
        let full = self.running() >= MAX_RUNNING || self.held(id);
        self.counter += 1;
        let no = self.counter;
        let Some(i) = self.items.get_mut(&id) else {
            return;
        };
        if i.run.is_some() {
            return;
        }
        i.waiting = full;
        if full {
            self.set_status(id, Status::Queued);
            self.save(id);
            return;
        }
        i.run_no = no;
        i.stopping = false;
        i.after = After::Nothing;
        let (a, b, l) = (self.tx.clone(), self.tx.clone(), self.tx.clone());
        let r = download::start(
            i.shared.clone(),
            self.env.clone(),
            move |s| {
                let _ = a.send(Msg::Status(id, no, s));
            },
            move || {
                let _ = l.send(Msg::Accepted(id));
            },
            move |o| {
                let _ = b.send(Msg::Ended(id, no, o));
            },
        );
        match r {
            Ok(r) => i.run = Some(r),
            Err(e) => {
                self.set_status(id, Status::Failed(e));
                self.save(id);
            }
        }
    }

    fn ended(&mut self, id: u64, outcome: Outcome) {
        self.keep_logins(id);
        let Some(i) = self.items.get_mut(&id) else {
            return;
        };
        i.drop_logins(match &outcome {
            // The one it asks for was refused; others are still on trial.
            Outcome::Ask(_, site) => Some(site.as_deref().unwrap_or("")),
            _ => None,
        });
        i.run = None;
        if matches!(outcome, Outcome::Complete) {
            i.fresh = None;
        }
        i.take_fresh();
        let after = std::mem::replace(&mut i.after, After::Nothing);
        let stopping = std::mem::replace(&mut i.stopping, false);
        let mut ask = None;
        let complete = matches!(outcome, Outcome::Complete);
        let status = match outcome {
            Outcome::Complete => Status::Complete,
            Outcome::Stopped => Status::Stopped,
            _ if stopping => Status::Stopped,
            Outcome::Failed(e) => Status::Failed(e),
            Outcome::Ask(kind, site) => {
                self.counter += 1;
                let p = PromptId(self.counter);
                i.prompt = Some((p, kind.clone(), site));
                ask = Some(Event::Prompt {
                    prompt: p,
                    id: DownloadId(id),
                    kind,
                });
                Status::WaitingUser
            }
        };
        let queued = i.queue().is_some();
        let status = match after {
            // It may have been taken out of the queue meanwhile.
            After::Requeue if queued && status == Status::Stopped => Status::Queued,
            _ => status,
        };
        lock(&i.shared.core).rec.status = status;
        if complete {
            self.enter_queue(id, None);
        }
        self.save(id);
        self.changed(id);
        if complete {
            self.view.emit(Event::Completed(DownloadId(id)));
        }
        if let Some(e) = ask {
            self.view.emit(e);
        }
        match after {
            After::Nothing | After::Requeue => {}
            After::Resume if !complete => self.launch(id),
            After::Resume => {}
            After::Redownload => self.redownload(id),
            After::Delete(files) => self.delete(id, files),
        }
    }

    fn stop(&mut self, id: u64, after: After) {
        self.withdraw(id);
        let Some(i) = self.items.get_mut(&id) else {
            return;
        };
        i.waiting = false;
        i.drop_logins(None);
        if let Some(r) = &i.run {
            if !matches!(i.after, After::Delete(_)) {
                i.after = after;
            }
            i.stopping = true;
            r.stop();
            return;
        }
        let status = i.status();
        let next = match after {
            After::Requeue => Status::Queued,
            _ => Status::Stopped,
        };
        if matches!(status, Status::Queued | Status::WaitingUser) && status != next {
            self.set_status(id, next);
            self.save(id);
        }
    }

    fn resume(&mut self, id: u64) {
        let Some(i) = self.items.get_mut(&id) else {
            return self.fail(Some(DownloadId(id)), EngineError::NotFound);
        };
        if i.run.is_some() {
            if i.stopping && !matches!(i.after, After::Delete(_) | After::Redownload) {
                i.after = After::Resume;
            }
        } else if i.status() == Status::Complete {
            self.fail(Some(DownloadId(id)), EngineError::InvalidState);
        } else {
            self.launch(id);
        }
    }

    fn refresh(&mut self, id: u64, r: RequestSpec) -> Result<(), EngineError> {
        let i = self.items.get_mut(&id).ok_or(EngineError::NotFound)?;
        if i.status() == Status::Complete || i.is_video() || matches!(i.after, After::Delete(_)) {
            return Err(EngineError::InvalidState);
        }
        let ask = check_request(&r)?;
        i.fresh = Some(Fresh {
            credentials: ask.credentials.as_ref().map(dpapi::seal).transpose()?,
            cookies: match ask.cookies.is_empty() {
                true => None,
                false => Some(dpapi::seal_cookies(&ask.cookies)?),
            },
            ask,
        });
        if i.run.is_some() {
            let again = i.after == After::Redownload;
            self.stop(
                id,
                if again {
                    After::Redownload
                } else {
                    After::Resume
                },
            );
            return Ok(());
        }
        i.take_fresh();
        self.save(id);
        self.launch(id);
        Ok(())
    }

    /// Always under a free name: the file may have been edited or replaced since.
    fn redownload(&mut self, id: u64) {
        let Some(i) = self.items.get(&id) else {
            return self.fail(Some(DownloadId(id)), EngineError::NotFound);
        };
        if i.run.is_some() {
            return self.stop(id, After::Redownload);
        }
        lock(&i.shared.core).rec.existing = Existing::AutoRename;
        self.start_over(id);
    }

    fn start_over(&mut self, id: u64) {
        let Some(i) = self.items.get(&id) else { return };
        {
            let mut c = lock(&i.shared.core);
            let r = &mut c.rec;
            r.status = Status::Stopped;
            r.resumable = None;
            r.etag = None;
            r.last_modified = None;
            r.no_range = false;
            r.refreshed = false;
            c.table = Table::new(None);
        }
        if let Err(e) = download::reset(&i.shared) {
            self.set_status(id, Status::Failed(e));
            return self.save(id);
        }
        self.launch(id);
    }

    fn delete(&mut self, id: u64, files: DeleteFiles) {
        if self.items.get(&id).is_some_and(|i| i.run.is_some()) {
            return self.stop(id, After::Delete(files));
        }
        self.withdraw(id);
        let Some(i) = self.items.get(&id) else {
            return self.fail(Some(DownloadId(id)), EngineError::NotFound);
        };
        let (part, finished) = {
            let c = lock(&i.shared.core);
            (
                c.rec.assembly.as_ref().map(|a| a.part.clone()),
                c.rec
                    .finished
                    .clone()
                    .filter(|_| files == DeleteFiles::TempAndFinished),
            )
        };
        for p in part.into_iter().chain(finished) {
            if let Err(e) = remove_if_there(&p) {
                // Keep the entry, so the user can try again.
                return self.fail(Some(DownloadId(id)), disk_err(&e));
            }
        }
        if id + 1 == self.next_id {
            // The folder no longer shows that this number was used.
            if let Err(e) = self.save_queues() {
                return self.fail(Some(DownloadId(id)), e);
            }
        }
        if let Err(e) = store::delete_download(&i.shared.folder) {
            return self.fail(Some(DownloadId(id)), disk_err(&e));
        }
        self.enter_queue(id, None);
        self.items.remove(&id);
        lock(&self.view.live).remove(&DownloadId(id));
        self.view.emit(Event::Removed(DownloadId(id)));
    }

    // ---- queues ----

    fn start_queue(&mut self, q: u32) {
        let Some(rec) = self.queues.get_mut(&q) else {
            return self.fail(None, EngineError::NotFound);
        };
        rec.info.running = true;
        for id in self.members(q) {
            let Some(i) = self.items.get_mut(&id) else {
                continue;
            };
            if i.stopping && i.after == After::Nothing {
                i.after = After::Requeue;
            } else if matches!(i.status(), Status::Stopped | Status::Failed(_)) && i.run.is_none() {
                self.set_status(id, Status::Queued);
                self.save(id);
            }
        }
        self.queues_changed();
    }

    fn stop_queue(&mut self, q: u32) {
        let Some(rec) = self.queues.get_mut(&q) else {
            return self.fail(None, EngineError::NotFound);
        };
        rec.info.running = false;
        for id in self.members(q) {
            // They stay in the queue for its next start.
            if self.items.get(&id).is_some_and(|i| i.run.is_some()) {
                self.stop(id, After::Requeue);
            }
        }
        self.queues_changed();
    }

    fn schedules(&mut self) {
        if self.queues.values().all(|q| !q.info.schedule.enabled) {
            return;
        }
        let now = winfs::local_time();
        let ids: Vec<u32> = self.queues.keys().copied().collect();
        for q in ids {
            let Some(rec) = self.queues.get_mut(&q) else {
                continue;
            };
            if let Some(k) = queue::due_stop(&rec.info.schedule, now) {
                if self.last_stop.get(&q) != Some(&k) {
                    self.last_stop.insert(q, k);
                    if rec.info.running {
                        self.stop_queue(q);
                    }
                }
            }
            let Some(rec) = self.queues.get_mut(&q) else {
                continue;
            };
            if let Some(k) = queue::due_start(&rec.info.schedule, now) {
                if rec.last_start.as_ref() != Some(&k) {
                    rec.last_start = Some(k);
                    self.start_queue(q);
                }
            }
        }
    }

    /// Starts waiting downloads while there is room.
    fn pump(&mut self) {
        let waiting: Vec<u64> = self
            .items
            .iter()
            .filter(|(_, i)| i.waiting)
            .map(|(id, _)| *id)
            .collect();
        for id in waiting {
            if self.running() >= MAX_RUNNING {
                return;
            }
            if !self.held(id) {
                self.launch(id);
            }
        }
        let on: Vec<(u32, usize)> = self
            .queues
            .iter()
            .filter(|(_, q)| q.info.running)
            .map(|(id, q)| (*id, q.info.max_active as usize))
            .collect();
        for (q, max) in on {
            let members = self.members(q);
            let mut active = members
                .iter()
                .filter(|id| self.items.get(id).is_some_and(|i| i.run.is_some()))
                .count();
            let mut left = 0;
            for id in members {
                let queued = self
                    .items
                    .get(&id)
                    .is_some_and(|i| i.run.is_none() && i.status() == Status::Queued);
                if !queued {
                    continue;
                }
                if active < max && self.running() < MAX_RUNNING && !self.held(id) {
                    self.launch(id);
                    active += 1;
                } else {
                    left += 1;
                }
            }
            if active == 0 && left == 0 {
                if let Some(rec) = self.queues.get_mut(&q) {
                    rec.info.running = false;
                }
                self.queues_changed();
            }
        }
    }

    // ---- commands ----

    fn command(&mut self, c: Command) {
        match c {
            Command::ProbeVideo { req, page } => self.probe_video(req, page),
            Command::UpdateVideoTool(req) => self.update_tool(req),
            Command::AddVideo { req, item } => {
                let start = item.start;
                let r = self.add_video(item);
                self.added(req, start, r);
            }
            Command::Probe { req, request } => self.probe(req, request),
            Command::CancelProbe(req) => {
                if let Some(p) = self.probes.remove(&req) {
                    p.cancel.store(true, Ordering::Release);
                }
            }
            Command::Add { req, item } => {
                let start = item.start;
                let r = self.add(item);
                self.added(req, start, r);
            }
            Command::Resume(ids) => ids.into_iter().for_each(|id| self.resume(id.0)),
            Command::Refresh { id, request } => {
                if let Err(e) = self.refresh(id.0, request) {
                    self.fail(Some(id), e);
                }
            }
            Command::Redownload(ids) => ids.into_iter().for_each(|id| self.redownload(id.0)),
            Command::Stop(ids) => {
                for id in ids {
                    match self.items.contains_key(&id.0) {
                        true => self.stop(id.0, After::Nothing),
                        false => self.fail(Some(id), EngineError::NotFound),
                    }
                }
            }
            Command::StopAll => {
                // Otherwise the queues would start the next ones at once.
                let on: Vec<u32> = self
                    .queues
                    .iter()
                    .filter(|(_, q)| q.info.running)
                    .map(|(id, _)| *id)
                    .collect();
                on.into_iter().for_each(|q| self.stop_queue(q));
                let ids: Vec<u64> = self
                    .items
                    .iter()
                    .filter(|(_, i)| {
                        // One that is stopping may be about to start again.
                        let again = matches!(i.after, After::Resume | After::Redownload);
                        i.waiting
                            || i.prompt.is_some()
                            || (i.run.is_some() && (!i.stopping || again))
                    })
                    .map(|(id, _)| *id)
                    .collect();
                ids.into_iter().for_each(|id| self.stop(id, After::Nothing));
            }
            Command::Delete { ids, files } => {
                ids.into_iter().for_each(|id| self.delete(id.0, files))
            }
            Command::DeleteCompleted => {
                let ids: Vec<u64> = self
                    .items
                    .iter()
                    .filter(|(_, i)| i.run.is_none() && i.status() == Status::Complete)
                    .map(|(id, _)| *id)
                    .collect();
                ids.into_iter()
                    .for_each(|id| self.delete(id, DeleteFiles::TempOnly));
            }
            Command::SetDescription { id, text } => {
                self.edit(id, |s| {
                    lock(&s.core).rec.description = clean_text(&text);
                });
            }
            Command::SetSpeedLimit { id, limit } => {
                let limit = settings::check_limit(limit);
                self.edit(id, |s| {
                    lock(&s.core).rec.speed_limit = limit;
                    s.limiter.set(limit);
                });
            }
            Command::SetQueue { ids, queue } => self.set_queue(ids, queue.map(|q| q.0)),
            Command::MoveInQueue { id, new_pos } => {
                let Some(q) = self.items.get(&id.0).map(Item::queue) else {
                    return self.fail(Some(id), EngineError::NotFound);
                };
                let Some(q) = q else {
                    return self.fail(Some(id), EngineError::InvalidState);
                };
                let mut m = self.members(q);
                m.retain(|x| *x != id.0);
                m.insert((new_pos as usize).min(m.len()), id.0);
                self.renumber(&m);
            }
            Command::PutQueue(q) => match queue::check(q) {
                Ok(_) if self.queues.len() >= 1000 => {
                    self.fail(None, EngineError::InvalidInput("too many queues".into()))
                }
                Ok(mut q) => {
                    let old = self.queues.get(&q.id.0);
                    // Starting and stopping have their own commands.
                    q.running = old.is_some_and(|o| o.info.running);
                    let last_start = old.and_then(|o| o.last_start.clone());
                    self.queues.insert(
                        q.id.0,
                        QueueRec {
                            info: q,
                            last_start,
                        },
                    );
                    self.queues_changed();
                }
                Err(e) => self.fail(None, e),
            },
            Command::DeleteQueue(QueueId(0)) => self.fail(None, EngineError::InvalidState),
            Command::DeleteQueue(q) => {
                if !self.queues.contains_key(&q.0) {
                    return self.fail(None, EngineError::NotFound);
                }
                let ids = self.members(q.0).into_iter().map(DownloadId).collect();
                self.set_queue(ids, None);
                self.queues.remove(&q.0);
                self.queues_changed();
            }
            Command::StartQueue(q) => self.start_queue(q.0),
            Command::StopQueue(q) => self.stop_queue(q.0),
            Command::SetSettings(s) => {
                let r = settings::check_settings(s, &self.root).and_then(|s| {
                    let f = SettingsFile {
                        schema: SCHEMA,
                        settings: s,
                    };
                    write_json(&self.root, "settings", &f).map(|_| f.settings)
                });
                match r {
                    Ok(s) => {
                        self.env.set_settings(s.clone());
                        self.view.emit(Event::SettingsChanged(s));
                    }
                    Err(e) => self.fail(None, e),
                }
            }
            Command::SetSecret { slot, value } => {
                let keys = match slot {
                    SecretSlot::Proxy => Ok(vec!["proxy".to_string()]),
                    SecretSlot::Site { host } => settings::site_keys(&host),
                };
                if let Err(e) = keys.and_then(|k| self.set_secret(k, value, true)) {
                    self.fail(None, e);
                }
            }
            Command::Answer { prompt, answer } => self.answer(prompt, answer),
        }
    }

    fn edit(&mut self, id: DownloadId, f: impl FnOnce(&Shared)) {
        match self.items.get(&id.0) {
            Some(i) => {
                f(&i.shared);
                self.save(id.0);
                self.changed(id.0);
            }
            None => self.fail(Some(id), EngineError::NotFound),
        }
    }

    fn set_queue(&mut self, ids: Vec<DownloadId>, q: Option<u32>) {
        if q.is_some_and(|q| !self.queues.contains_key(&q)) {
            return self.fail(None, EngineError::NotFound);
        }
        for id in ids {
            let Some(i) = self.items.get(&id.0) else {
                self.fail(Some(id), EngineError::NotFound);
                continue;
            };
            let status = i.status();
            let idle = i.run.is_none() && !i.waiting;
            if status == Status::Complete {
                self.fail(Some(id), EngineError::InvalidState);
                continue;
            }
            self.enter_queue(id.0, q);
            let next = match (&status, q) {
                (Status::Stopped | Status::Failed(_), Some(_)) if idle => Some(Status::Queued),
                (Status::Queued, None) if idle => Some(Status::Stopped),
                _ => None,
            };
            if let (Some(s), Some(i)) = (next, self.items.get(&id.0)) {
                lock(&i.shared.core).rec.status = s;
            }
            self.save(id.0);
            self.changed(id.0);
        }
    }

    fn set_secret(
        &mut self,
        keys: Vec<String>,
        value: Option<Credentials>,
        keep: bool,
    ) -> Result<(), EngineError> {
        if let Some(c) = &value {
            settings::check_credentials(c)?;
        }
        if keep {
            let mut sealed = self.sealed.clone();
            for k in &keys {
                match &value {
                    Some(c) => sealed.insert(k.clone(), dpapi::seal(c)?),
                    None => sealed.remove(k),
                };
            }
            let entries = sealed.iter().map(|(slot, data)| SecretRec {
                slot: slot.clone(),
                data: data.clone(),
            });
            let f = SecretsFile {
                schema: SCHEMA,
                entries: entries.collect(),
            };
            write_json(&self.root, "secrets", &f)?;
            self.sealed = sealed;
        }
        let forget = value.is_none();
        {
            let mut s = lock(&self.env.secrets);
            for k in keys {
                match &value {
                    Some(c) => s.insert(k, c.clone()),
                    None => s.remove(&k),
                };
            }
        }
        if keep && forget {
            // The backup must not keep what the user asked to forget.
            remove_if_there(&self.root.join("secrets.bak")).map_err(|e| disk_err(&e))?;
        }
        Ok(())
    }

    fn probe(&mut self, req: RequestId, r: RequestSpec) {
        let go = || -> Result<Probe, EngineError> {
            let c = check_request(&r)?;
            let browser = http::Browser::new(&c.cookies, c.user_agent.as_deref());
            let cancel = Arc::new(AtomicBool::new(false));
            let proxy = self.env.proxy();
            let agent = http::make_agent(proxy.as_ref(), self.env.read_timeout(), cancel.clone())?;
            self.counter += 1;
            let no = self.counter;
            let (env, a, tx) = (self.env.clone(), agent, self.tx.clone());
            std::thread::Builder::new()
                .name("probe".into())
                .spawn(move || {
                    let r = catch_unwind(AssertUnwindSafe(|| {
                        probe::probe(
                            &env,
                            &a,
                            &c.url,
                            c.referer.as_deref(),
                            c.credentials.as_ref(),
                            &browser,
                        )
                    }))
                    .unwrap_or_else(|_| Err(EngineError::Io("internal error".into())));
                    let _ = tx.send(Msg::Probed(req, no, r));
                })
                .map_err(|e| EngineError::Io(e.to_string()))?;
            Ok(Probe {
                no,
                cancel,
                video: false,
            })
        };
        let mut go = go;
        match go() {
            Ok(p) => {
                if let Some(old) = self.probes.insert(req, p) {
                    old.cancel.store(true, Ordering::Release);
                }
            }
            Err(e) => self.view.emit(Event::ProbeDone {
                req,
                result: Err(e),
            }),
        }
    }

    fn added(&mut self, req: RequestId, start: StartMode, r: Result<u64, EngineError>) {
        match r {
            Ok(id) => {
                self.changed(id);
                self.view.emit(Event::AddDone {
                    req,
                    result: Ok(DownloadId(id)),
                });
                if start == StartMode::Now {
                    self.launch(id);
                }
            }
            Err(e) => self.view.emit(Event::AddDone {
                req,
                result: Err(e),
            }),
        }
    }

    /// Runs `f` on a thread that `close` waits for.
    fn help(&mut self, f: impl FnOnce() + Send + 'static) -> Result<(), EngineError> {
        self.helpers.retain(|h| !h.is_finished());
        let h = std::thread::Builder::new()
            .name("video-helper".into())
            .spawn(f)
            .map_err(|e| EngineError::Io(e.to_string()))?;
        self.helpers.push(h);
        Ok(())
    }

    fn probe_video(&mut self, req: RequestId, page: VideoPage) {
        let r = check_page(page).and_then(|page| {
            if self.updating.is_some() {
                return Err(EngineError::InvalidState);
            }
            self.counter += 1;
            let no = self.counter;
            let cancel = Arc::new(AtomicBool::new(false));
            let (env, tx, c) = (self.env.clone(), self.tx.clone(), cancel.clone());
            let dir = helper_dir(&self.root).join(no.to_string());
            self.help(move || {
                let go = || {
                    let r = ytdlp::probe(&env, &page, &Work(&dir), &c);
                    r.and_then(|(v, source)| describe(&env, page, v, source))
                };
                let r = catch_unwind(AssertUnwindSafe(go))
                    .unwrap_or_else(|_| Err(EngineError::Io("internal error".into())));
                let _ = store::remove_dir(&dir);
                let _ = tx.send(Msg::VideoProbed(req, no, r));
            })?;
            Ok(Probe {
                no,
                cancel,
                video: true,
            })
        });
        match r {
            Ok(p) => {
                if let Some(old) = self.probes.insert(req, p) {
                    old.cancel.store(true, Ordering::Release);
                }
            }
            Err(e) => self.view.emit(Event::VideoProbed {
                req,
                result: Err(e),
            }),
        }
    }

    /// Only while nothing uses yt-dlp.
    fn update_tool(&mut self, req: RequestId) {
        self.helpers.retain(|h| !h.is_finished());
        let busy = self.updating.is_some()
            || !self.helpers.is_empty()
            || self.probes.values().any(|p| p.video)
            || self.items.values().any(|i| i.run.is_some() && i.is_video());
        let r = match busy {
            true => Err(EngineError::InvalidState),
            false => {
                let cancel = Arc::new(AtomicBool::new(false));
                let (env, tx, c) = (self.env.clone(), self.tx.clone(), cancel.clone());
                let dir = helper_dir(&self.root).join("update");
                self.updating = Some(cancel);
                self.help(move || {
                    let go = || ytdlp::update(&env, &Work(&dir), &c);
                    let r = catch_unwind(AssertUnwindSafe(go))
                        .unwrap_or_else(|_| Err(EngineError::Io("internal error".into())));
                    let _ = store::remove_dir(&dir);
                    let _ = tx.send(Msg::ToolUpdated(req, r));
                })
            }
        };
        if let Err(e) = r {
            if !busy {
                self.updating = None;
            }
            self.view.emit(Event::VideoToolUpdated {
                req,
                result: Err(e),
            });
        }
    }

    fn add(&mut self, a: AddDownload) -> Result<u64, EngineError> {
        let ask = check_request(&a.request)?;
        if a.max_connections.is_some_and(|n| !(1..=32).contains(&n)) {
            return Err(EngineError::InvalidInput("number of connections".into()));
        }
        let name = filename::sanitize(&a.file_name)
            .or_else(|| filename::from_url(&ask.url))
            .unwrap_or_else(|| "download".into());
        let mut rec = self.new_record(&a.dir, name, a.on_existing, a.start)?;
        rec.url = ask.url.to_string();
        rec.referer = ask.referer;
        rec.credentials = ask.credentials.as_ref().map(dpapi::seal).transpose()?;
        if !ask.cookies.is_empty() {
            rec.cookies = Some(dpapi::seal_cookies(&ask.cookies)?);
        }
        rec.user_agent = ask.user_agent;
        rec.category = a.category;
        rec.description = clean_text(&a.description);
        rec.max_connections = a.max_connections;
        rec.speed_limit = settings::check_limit(a.speed_limit);
        self.insert(rec)
    }

    fn add_video(&mut self, a: AddVideo) -> Result<u64, EngineError> {
        let page = check_page(a.page)?;
        let bad = || EngineError::InvalidInput("video quality".into());
        let choice = Choice::parse(&a.choice.key).ok_or_else(bad)?;
        if choice.source > page.streams.len() {
            return Err(bad());
        }
        let name = filename::sanitize(&a.file_name).unwrap_or_else(|| "video".into());
        let name = filename::with_ext(&name, &format!(".{}", choice.ext));
        let mut rec = self.new_record(&a.dir, name, a.on_existing, a.start)?;
        // The whole address only in the sealed part.
        let mut url = http::parse_url(&page.url)?.0;
        url.set_path("");
        url.set_query(None);
        rec.url = url.to_string();
        rec.category = a.category;
        rec.description = clean_text(&a.description);
        rec.video = Some(VideoRec {
            page: seal_page(&page)?,
            choice: choice.key(),
            expected: a.choice.size,
            bytes: 0,
            size: a.choice.size,
            totals: BTreeMap::new(),
            counts: BTreeMap::new(),
            identity: None,
            trail: BTreeMap::new(),
            flushed: BTreeMap::new(),
            parts: None,
            ready: None,
        });
        self.insert(rec)
    }

    /// Checks folder, name and queue. Address and the rest are for the caller to fill in.
    fn new_record(
        &self,
        dir: &Path,
        mut file_name: String,
        on_existing: OnExisting,
        start: StartMode,
    ) -> Result<Record, EngineError> {
        let dir = settings::check_dir(dir)?;
        let queue = match start {
            StartMode::Queue(q) if !self.queues.contains_key(&q.0) => {
                return Err(EngineError::NotFound)
            }
            StartMode::Queue(q) => Some(q.0),
            _ => None,
        };
        let target = |n: &str| {
            filename::join(&dir, n).ok_or_else(|| EngineError::InvalidInput("file name".into()))
        };
        let there = |n: &str| Ok::<_, EngineError>(target(n)?.symlink_metadata().is_ok());
        match on_existing {
            OnExisting::Fail if there(&file_name)? => return Err(EngineError::FileExists),
            OnExisting::AutoRename => {
                let taken = |n: &str| {
                    self.items.values().any(|i| {
                        let c = lock(&i.shared.core);
                        c.rec.finished.is_none()
                            && c.rec.dir == dir
                            && c.rec.file_name.to_lowercase() == n.to_lowercase()
                    })
                };
                let base = file_name.clone();
                let mut n = 1;
                while there(&file_name)? || taken(&file_name) {
                    n += 1;
                    if n > 10_000 {
                        return Err(EngineError::FileExists);
                    }
                    file_name = filename::numbered(&base, n);
                }
            }
            _ => {
                target(&file_name)?;
            }
        }
        Ok(Record {
            schema: SCHEMA,
            id: self.next_id,
            url: String::new(),
            referer: None,
            credentials: None,
            cookies: None,
            user_agent: None,
            dir,
            file_name,
            category: Category::General,
            description: String::new(),
            existing: match on_existing {
                OnExisting::AutoRename => Existing::AutoRename,
                OnExisting::Fail => Existing::Fail,
                OnExisting::Overwrite => Existing::Overwrite,
            },
            max_connections: None,
            speed_limit: None,
            queue,
            queue_pos: queue.map_or(0, |q| self.members(q).len() as u32),
            added: now_ms(),
            last_try: None,
            status: match queue {
                Some(_) => Status::Queued,
                None => Status::Stopped,
            },
            resumable: None,
            etag: None,
            last_modified: None,
            no_range: false,
            refreshed: false,
            clean: true,
            size: None,
            next_seg: 0,
            segs: Vec::new(),
            assembly: None,
            finished: None,
            video: None,
        })
    }

    fn insert(&mut self, rec: Record) -> Result<u64, EngineError> {
        let id = rec.id;
        let folder = self.root.join("downloads").join(id.to_string());
        self.next_id += 1;
        fs::create_dir(&folder).map_err(|e| disk_err(&e))?;
        let shared = Shared::new(folder.clone(), rec, Table::new(None));
        if let Err(e) = shared.save() {
            let _ = store::delete_download(&folder);
            return Err(e);
        }
        let item = Item::new(shared);
        lock(&self.view.live).insert(DownloadId(id), item.shared.clone());
        self.items.insert(id, item);
        Ok(id)
    }

    fn drop_logins(&self, id: u64) {
        if let Some(i) = self.items.get(&id) {
            i.drop_logins(None);
        }
    }

    /// Takes over the logins that servers have accepted.
    fn keep_logins(&mut self, id: u64) {
        let Some(shared) = self.items.get(&id).map(|i| i.shared.clone()) else {
            return;
        };
        let news: Vec<(String, Credentials, bool)> = {
            let c = lock(&shared.core);
            let ok = c.trials.iter().filter(|t| t.accepted);
            ok.map(|t| (t.key.clone(), t.value.clone(), t.remember))
                .collect()
        };
        for (key, value, remember) in news {
            let slot = if !key.starts_with("proxy:") {
                Some(key.clone())
            } else {
                // The settings may name another proxy by now.
                let now = self.env.proxy().map(|p| proxy_key(&p));
                (now.as_ref() == Some(&key)).then(|| "proxy".to_string())
            };
            if let Some(slot) = slot {
                let r = self.set_secret(vec![slot.clone()], Some(value.clone()), remember);
                if let Err(e) = r {
                    self.fail(Some(DownloadId(id)), e);
                    // At least for this session.
                    let _ = self.set_secret(vec![slot], Some(value), false);
                }
            }
            // Only now, so that connections find it in one place or the other.
            let mut c = lock(&shared.core);
            c.trials.retain(|t| t.key != key || !t.accepted);
        }
    }

    fn answer(&mut self, prompt: PromptId, answer: Answer) {
        let found = self.items.iter().find_map(|(id, i)| {
            i.prompt
                .as_ref()
                .filter(|(p, ..)| *p == prompt)
                .map(|(_, k, s)| (*id, k.clone(), s.clone()))
        });
        let Some((id, kind, site)) = found else {
            return self.fail(None, EngineError::NotFound);
        };
        let done = |m: &mut Self| {
            if let Some(i) = m.items.get_mut(&id) {
                i.prompt = None;
            }
        };
        match (kind, answer) {
            (PromptKind::AuthRequired { .. }, Answer::Cancel) => {
                done(self);
                self.drop_logins(id);
                self.set_status(id, Status::Failed(EngineError::AuthRequired));
                self.save(id);
            }
            (_, Answer::Cancel) => {
                done(self);
                self.drop_logins(id);
                self.set_status(id, Status::Stopped);
                self.save(id);
            }
            (PromptKind::RemoteChanged { .. } | PromptKind::CannotResume, Answer::Restart) => {
                done(self);
                self.start_over(id);
            }
            (PromptKind::AuthRequired { proxy, .. }, Answer::Credentials { value, remember }) => {
                if let Err(e) = settings::check_credentials(&value) {
                    return self.fail(Some(DownloadId(id)), e);
                }
                if let Some(i) = self.items.get(&id) {
                    let mut c = lock(&i.shared.core);
                    let origin = http::parse_url(&c.rec.url).ok().map(|(u, _)| u);
                    let own = !proxy && origin.as_ref().map(site_key) == site;
                    // The step from http to https on the default ports takes the own login
                    // along. That one was refused then; the new one is for https only.
                    let upgraded = origin.is_some_and(|mut u| {
                        u.scheme() == "http"
                            && u.port().is_none()
                            && u.set_scheme("https").is_ok()
                            && Some(site_key(&u)) == site
                    });
                    if own {
                        // Replaces whatever was refused.
                        c.credentials = (!remember).then(|| value.clone());
                        c.rec.credentials = None;
                    } else if upgraded {
                        c.credentials = None;
                        c.rec.credentials = None;
                    }
                    if let Some(key) = site.filter(|_| remember || !own) {
                        c.trials.retain(|t| t.key != key);
                        c.trials.push(Trial {
                            key,
                            value,
                            remember,
                            accepted: false,
                        });
                    }
                }
                done(self);
                self.launch(id);
            }
            _ => self.fail(Some(DownloadId(id)), EngineError::InvalidState),
        }
    }
}

/// Where yt-dlp works when it does not download.
fn helper_dir(root: &Path) -> PathBuf {
    root.join("video-tmp")
}

fn title_text(s: &str) -> String {
    let s: String = s.chars().filter(|c| !c.is_control()).collect();
    s.trim().chars().take(MAX_TITLE).collect()
}

/// What the interface shows about a video.
fn describe(
    env: &Env,
    page: VideoPage,
    v: formats::Video,
    source: usize,
) -> Result<VideoInfo, EngineError> {
    // A stream's own title is only the name of a playlist.
    let own = v.title.filter(|_| source == 0);
    let title = [own, page.title]
        .into_iter()
        .flatten()
        .map(|t| title_text(&t))
        .find(|t| !t.is_empty())
        .unwrap_or_else(|| "video".into());
    // Not a path, whatever it looks like.
    let stem = filename::sanitize(&title.replace(['/', '\\'], "_"));
    let stem = stem.unwrap_or_else(|| "video".into());
    let name = |ext: &str| {
        filename::sanitize(&format!("{stem}.{ext}")).unwrap_or_else(|| format!("video.{ext}"))
    };
    let default_choice = formats::default_choice(&v.found);
    let choices: Vec<VideoChoice> = v
        .found
        .iter()
        .map(|f| VideoChoice {
            key: f.choice.key(),
            label: f.choice.label(),
            file_name: name(&f.choice.ext),
            size: f.size,
            size_is_estimate: f.estimate,
            sound_only: f.choice.kind == formats::Kind::Sound,
        })
        .collect();
    let file = choices.get(default_choice).map(|c| c.file_name.clone());
    let (_, suggested_dir) = settings::categorize(&env.settings(), &file.unwrap_or_default());
    Ok(VideoInfo {
        title,
        duration_secs: v.duration,
        choices,
        default_choice,
        suggested_dir,
    })
}

fn check_page(p: VideoPage) -> Result<VideoPage, EngineError> {
    let bad = |what: &str| EngineError::InvalidInput(what.into());
    // Logins do not go to yt-dlp.
    let plain = |s: &str| http::parse_url(s).map(|(u, _)| u.to_string());
    if p.streams.len() > MAX_STREAMS {
        return Err(bad("streams"));
    }
    let ua = p.user_agent.as_deref().map(str::trim);
    if ua.is_some_and(|u| !header_ok(u, MAX_USER_AGENT)) {
        return Err(bad("user agent"));
    }
    Ok(VideoPage {
        url: plain(&p.url)?,
        streams: p
            .streams
            .iter()
            .map(|s| plain(s))
            .collect::<Result<_, _>>()?,
        title: p.title.map(|t| title_text(&t)).filter(|t| !t.is_empty()),
        user_agent: ua.filter(|u| !u.is_empty()).map(Into::into),
    })
}

fn clean_text(s: &str) -> String {
    s.chars()
        .filter(|c| !c.is_control() || *c == '\n')
        .take(MAX_DESCRIPTION)
        .collect()
}

struct Checked {
    url: url::Url,
    credentials: Option<Credentials>,
    referer: Option<String>,
    cookies: Vec<SiteCookies>,
    user_agent: Option<String>,
}

fn check_request(r: &RequestSpec) -> Result<Checked, EngineError> {
    let bad = |what: &str| EngineError::InvalidInput(what.into());
    let (url, from_url) = http::parse_url(&r.url)?;
    let credentials = r.credentials.clone().or(from_url);
    if let Some(c) = &credentials {
        settings::check_credentials(c)?;
    }
    let referer = match r.referer.as_deref().map(str::trim) {
        None | Some("") => None,
        Some(s) => {
            let (u, _) = http::parse_url(s).map_err(|_| bad("referer"))?;
            Some(u.to_string())
        }
    };
    if r.cookies.len() > MAX_COOKIES {
        return Err(bad("cookies"));
    }
    let mut cookies = r.cookies.clone();
    for c in &cookies {
        if http::parse_url(&c.url).is_err() || !header_ok(&c.header.0, MAX_COOKIE_HEADER) {
            return Err(bad("cookies"));
        }
    }
    cookies.retain(|c| !c.header.0.trim().is_empty());
    let user_agent = r.user_agent.as_deref().map(str::trim);
    if user_agent.is_some_and(|u| !header_ok(u, MAX_USER_AGENT)) {
        return Err(bad("user agent"));
    }
    Ok(Checked {
        url,
        credentials,
        referer,
        cookies,
        user_agent: user_agent.filter(|u| !u.is_empty()).map(Into::into),
    })
}
