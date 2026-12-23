//! Test harness: an engine and a server, both confined to 127.0.0.1 and a temp folder.
#![allow(dead_code)]
use dm_api::*;
use dm_testserver::TestServer;
use sha2::{Digest, Sha256};
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub struct TempDir(PathBuf);
impl TempDir {
    pub fn new() -> Self {
        static N: AtomicU32 = AtomicU32::new(0);
        let p = std::env::temp_dir().join(format!(
            "tidepull-test-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&p).unwrap();
        TempDir(p)
    }
    pub fn path(&self) -> &Path {
        &self.0
    }
}
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub fn sha(data: &[u8]) -> Vec<u8> {
    Sha256::digest(data).to_vec()
}

pub fn test_settings(out: &Path) -> Settings {
    let rule = |category, ext: &[&str], dir: &str| CategoryRule {
        category,
        extensions: ext.iter().map(|s| s.to_string()).collect(),
        dir: out.join(dir),
    };
    Settings {
        max_connections: 8,
        site_limits: vec![],
        speed_limit: None,
        proxy: ProxyMode::None,
        categories: vec![
            rule(Category::General, &[], "general"),
            rule(Category::Compressed, &["zip"], "compressed"),
            rule(Category::Documents, &["pdf"], "documents"),
            rule(Category::Music, &["mp3"], "music"),
            rule(Category::Programs, &["exe"], "programs"),
            rule(Category::Video, &["mp4"], "video"),
        ],
        max_retries: 5,
        retry_delay_secs: 0,
        read_timeout_secs: 3,
    }
}

pub struct Rig {
    pub server: TestServer,
    pub dir: TempDir,
    pub engine: RefCell<Option<Arc<dyn EngineApi>>>,
    /// Everything reported so far.
    pub events: RefCell<Vec<Event>>,
    pub video: RefCell<dm_engine::VideoTools>,
    req: Cell<u64>,
}

impl Rig {
    pub fn new() -> Self {
        let r = Rig {
            server: TestServer::start().unwrap(),
            dir: TempDir::new(),
            engine: RefCell::new(None),
            events: RefCell::new(vec![]),
            video: Default::default(),
            req: Cell::new(1),
        };
        std::fs::create_dir(r.out()).unwrap();
        r.open();
        r.settings(|_| {});
        r
    }
    pub fn data(&self) -> PathBuf {
        self.dir.path().join("data")
    }
    pub fn out(&self) -> PathBuf {
        self.dir.path().join("out")
    }
    pub fn open(&self) {
        let cfg = dm_engine::EngineConfig {
            data_dir: self.data(),
            video: self.video.borrow().clone(),
        };
        *self.engine.borrow_mut() = Some(dm_engine::start(cfg, Arc::new(|| {})).unwrap());
    }
    pub fn close(&self) {
        let e = self.engine.borrow_mut().take().unwrap();
        e.shutdown();
        self.events.borrow_mut().extend(e.drain_events());
    }
    pub fn api(&self) -> Arc<dyn EngineApi> {
        self.engine.borrow().clone().unwrap()
    }
    pub fn send(&self, c: Command) {
        self.api().send(c).unwrap();
    }
    pub fn settings(&self, f: impl FnOnce(&mut Settings)) {
        let mut s = test_settings(&self.out());
        f(&mut s);
        let from = self.mark();
        self.send(Command::SetSettings(s));
        self.wait(from, |e| {
            matches!(e, Event::SettingsChanged(_)).then_some(())
        });
    }

    /// Position in the event list, to wait only for what comes later.
    pub fn mark(&self) -> usize {
        self.pull();
        self.events.borrow().len()
    }
    fn pull(&self) {
        if let Some(e) = self.engine.borrow().as_ref() {
            self.events.borrow_mut().extend(e.drain_events());
        }
    }
    pub fn wait_for<T>(
        &self,
        from: usize,
        limit: Duration,
        f: impl Fn(&Event) -> Option<T>,
    ) -> Option<T> {
        let t0 = Instant::now();
        loop {
            self.pull();
            if let Some(v) = self.events.borrow().iter().skip(from).find_map(&f) {
                return Some(v);
            }
            if t0.elapsed() > limit {
                return None;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    pub fn wait<T>(&self, from: usize, f: impl Fn(&Event) -> Option<T>) -> T {
        self.wait_for(from, Duration::from_secs(40), f)
            .unwrap_or_else(|| {
                let ev = self.events.borrow();
                let tail = ev.len().saturating_sub(12);
                panic!("timed out; last events: {:#?}", &ev[tail..])
            })
    }
    pub fn until(&self, what: &str, f: impl Fn() -> bool) {
        let t0 = Instant::now();
        while !f() {
            assert!(t0.elapsed() < Duration::from_secs(40), "timed out: {what}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    pub fn item(&self, path: &str, name: &str) -> AddDownload {
        AddDownload {
            request: RequestSpec {
                url: self.server.url(path),
                referer: None,
                credentials: None,
                ..Default::default()
            },
            dir: self.out(),
            file_name: name.into(),
            category: Category::General,
            description: String::new(),
            start: StartMode::Now,
            on_existing: OnExisting::AutoRename,
            max_connections: None,
            speed_limit: None,
        }
    }
    pub fn try_add(&self, item: AddDownload) -> Result<DownloadId, EngineError> {
        let n = self.req.get();
        self.req.set(n + 1);
        let from = self.mark();
        self.send(Command::Add {
            req: RequestId(n),
            item,
        });
        self.wait(from, |e| match e {
            Event::AddDone { req, result } if req.0 == n => Some(result.clone()),
            _ => None,
        })
    }
    pub fn add(&self, item: AddDownload) -> DownloadId {
        self.try_add(item).unwrap()
    }
    pub fn probe(&self, request: RequestSpec) -> Result<ProbeInfo, EngineError> {
        let n = self.req.get();
        self.req.set(n + 1);
        let from = self.mark();
        self.send(Command::Probe {
            req: RequestId(n),
            request,
        });
        self.wait(from, |e| match e {
            Event::ProbeDone { req, result } if req.0 == n => Some(result.clone()),
            _ => None,
        })
    }

    pub fn status(&self, id: DownloadId) -> Status {
        self.info(id).status
    }
    pub fn info(&self, id: DownloadId) -> DownloadInfo {
        self.api()
            .initial_state()
            .downloads
            .into_iter()
            .find(|d| d.id == id)
            .unwrap()
    }
    pub fn downloaded(&self, id: DownloadId) -> u64 {
        self.api().details(id).unwrap().progress.downloaded
    }
    pub fn wait_status(&self, from: usize, id: DownloadId, f: impl Fn(&Status) -> bool) -> Status {
        self.wait(from, |e| match e {
            Event::Changed(i) if i.id == id && f(&i.status) => Some(i.status.clone()),
            _ => None,
        })
    }
    /// Waits for the end and requires success.
    pub fn complete(&self, from: usize, id: DownloadId) {
        let s = self.wait_status(from, id, |s| {
            matches!(
                s,
                Status::Complete | Status::Failed(_) | Status::WaitingUser
            )
        });
        assert_eq!(s, Status::Complete);
        self.wait(from, |e| {
            matches!(e, Event::Completed(i) if *i == id).then_some(())
        });
    }
    pub fn failed(&self, from: usize, id: DownloadId) -> EngineError {
        match self.wait_status(from, id, |s| {
            matches!(s, Status::Complete | Status::Failed(_))
        }) {
            Status::Failed(e) => e,
            s => panic!("{s:?}"),
        }
    }
    pub fn prompt(&self, from: usize, id: DownloadId) -> (PromptId, PromptKind) {
        self.wait(from, |e| match e {
            Event::Prompt {
                prompt,
                id: i,
                kind,
            } if *i == id => Some((*prompt, kind.clone())),
            _ => None,
        })
    }
    pub fn stop(&self, id: DownloadId) {
        let from = self.mark();
        self.send(Command::Stop(vec![id]));
        self.wait_status(from, id, |s| *s == Status::Stopped);
    }
    /// The finished file has the server's content and nothing else is lying around.
    pub fn check(&self, name: &str, seed: u64, size: u64) {
        let got = std::fs::read(self.out().join(name)).unwrap();
        assert_eq!(got.len() as u64, size);
        assert_eq!(
            sha(&got),
            sha(&dm_testserver::content(seed, size)),
            "wrong content"
        );
        assert!(
            !self.listing().iter().any(|n| n.ends_with(".part")),
            "{:?}",
            self.listing()
        );
    }
    pub fn listing(&self) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(self.out())
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        v.sort();
        v
    }
    /// First byte of every Range request so far.
    pub fn starts(&self) -> Vec<u64> {
        self.server
            .log()
            .iter()
            .filter_map(|l| {
                let r = l.range.as_ref()?.strip_prefix("bytes=")?;
                r.split('-').next()?.parse().ok()
            })
            .collect()
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        if let Some(e) = self.engine.borrow_mut().take() {
            e.shutdown();
        }
    }
}

pub fn creds(u: &str, p: &str) -> Credentials {
    Credentials {
        user: u.into(),
        password: Secret(p.into()),
    }
}

/// Every file below `dir` as (path, bytes).
pub fn all_files(dir: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut out = vec![];
    for e in std::fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.is_dir() {
            out.extend(all_files(&p));
        } else if let Ok(b) = std::fs::read(&p) {
            out.push((p, b));
        }
    }
    out
}
