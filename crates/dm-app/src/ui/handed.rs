//! What the browser has handed over and the user has not decided about. The browser has dropped
//! its own copy, so whatever is still here when the program ends goes into the list, stopped.
use super::file_info::dir_for;
use crate::app::App;
use crate::urls;
use dm_api::*;
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

type Now = Rc<dyn Fn() -> Option<AddDownload>>;
struct Entry {
    request: RequestSpec,
    name: String,
    /// It is on its way to the engine, which has not answered yet.
    sent: Option<RequestId>,
    /// What the window shows by now.
    now: Option<Now>,
}
thread_local! {
    static LIST: RefCell<BTreeMap<u64, Entry>> = const { RefCell::new(BTreeMap::new()) };
    static NEXT: Cell<u64> = const { Cell::new(0) };
}

/// Goes along with one item, from the message until the user has decided; dropped then.
pub struct Handed(u64);
impl Handed {
    pub fn new(request: &RequestSpec, name: &str) -> Self {
        let n = NEXT.get();
        NEXT.set(n + 1);
        let e = Entry {
            request: request.clone(),
            name: name.into(),
            sent: None,
            now: None,
        };
        LIST.with_borrow_mut(|l| l.insert(n, e));
        Handed(n)
    }
    fn edit(&self, f: impl FnOnce(&mut Entry)) {
        LIST.with_borrow_mut(|l| l.get_mut(&self.0).map(f));
    }
    pub fn sent(&self, r: Option<RequestId>) {
        self.edit(|e| e.sent = r);
    }
    pub fn follow(&self, f: impl Fn() -> Option<AddDownload> + 'static) {
        self.edit(|e| e.now = Some(Rc::new(f)));
    }
}
impl Drop for Handed {
    fn drop(&mut self) {
        let e = LIST.with_borrow_mut(|l| l.remove(&self.0));
        drop(e);
    }
}

/// Another download with this address makes saving one more pointless: the user resumes that.
fn stands_for_it(s: &Status) -> bool {
    !matches!(s, Status::Complete | Status::Failed(_))
}
fn later(mut i: AddDownload) -> AddDownload {
    i.start = StartMode::Later;
    i.on_existing = OnExisting::AutoRename;
    i
}

/// Hands everything undecided to the engine. Call before the windows are closed, because closing
/// one looks like a decision, and once nothing more is accepted.
pub fn save_all(a: &App) -> Saving {
    let s = a.settings();
    let mut seen: HashSet<String> = a.with_list(|d, _| {
        let there = d.values().filter(|i| stands_for_it(&i.status));
        there.map(|i| i.url.clone()).collect()
    });
    let mut waiting = vec![];
    let mut rest = vec![];
    for e in LIST.take().into_values() {
        let shown = e.now.as_ref().and_then(|f| f());
        let item = shown.unwrap_or_else(|| {
            let category = urls::category_of(&e.name, &s.categories);
            AddDownload {
                dir: dir_for(&s, category),
                request: e.request,
                file_name: e.name,
                category,
                description: String::new(),
                start: StartMode::Later,
                on_existing: OnExisting::AutoRename,
                max_connections: None,
                speed_limit: None,
            }
        });
        match e.sent {
            Some(req) => {
                seen.insert(item.request.url.clone());
                waiting.push((req, item, 0));
            }
            None => rest.push(later(item)),
        }
    }
    for item in rest {
        if seen.insert(item.request.url.clone()) {
            let i = item.clone();
            let req = a.request(|req| Command::Add { req, item: i }, Box::new(|_| {}));
            waiting.push((req, item, 1));
        }
    }
    Saving {
        engine: a.engine.clone(),
        events: a.unhandled(),
        waiting,
        spare: dir_for(&s, Category::General),
    }
}

/// The engine has all of it; this sees to what it could not take. Any thread.
pub struct Saving {
    engine: Arc<dyn EngineApi>,
    events: Vec<Event>,
    /// With the number of ways already tried.
    waiting: Vec<(RequestId, AddDownload, u32)>,
    spare: PathBuf,
}
impl Saving {
    /// Returns how many could not be saved.
    pub fn finish(mut self, limit: Duration) -> usize {
        let t0 = Instant::now();
        // Far away from the numbers that windows use.
        let mut next = u64::MAX;
        let mut lost = 0;
        loop {
            for e in std::mem::take(&mut self.events) {
                let Event::AddDone { req, result } = e else {
                    continue;
                };
                let Some(n) = self.waiting.iter().position(|w| w.0 == req) else {
                    continue;
                };
                let (_, item, tried) = self.waiting.swap_remove(n);
                if result.is_ok() {
                    continue;
                }
                let mut item = later(item);
                if tried == 1 {
                    item.dir = self.spare.clone();
                }
                let req = RequestId(next);
                next -= 1;
                let c = Command::Add {
                    req,
                    item: item.clone(),
                };
                if tried > 1 || self.engine.send(c).is_err() {
                    lost += 1;
                } else {
                    self.waiting.push((req, item, tried + 1));
                }
            }
            // Those still waiting are carried out before the engine ends.
            if self.waiting.is_empty() || t0.elapsed() > limit {
                return lost;
            }
            self.events = self.engine.drain_events();
            if self.events.is_empty() {
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    /// Refuses the first `n` attempts to add.
    struct Stub {
        refuse: Mutex<u32>,
        events: Mutex<Vec<Event>>,
        dirs: Mutex<Vec<PathBuf>>,
    }
    impl EngineApi for Stub {
        fn initial_state(&self) -> InitialState {
            unreachable!()
        }
        fn send(&self, c: Command) -> Result<(), EngineError> {
            let Command::Add { req, item } = c else {
                panic!()
            };
            assert_eq!(item.start, StartMode::Later);
            assert_eq!(item.on_existing, OnExisting::AutoRename);
            self.dirs.lock().unwrap().push(item.dir);
            let mut n = self.refuse.lock().unwrap();
            let result = if *n > 0 {
                *n -= 1;
                Err(EngineError::FileExists)
            } else {
                Ok(DownloadId(1))
            };
            let e = Event::AddDone { req, result };
            self.events.lock().unwrap().push(e);
            Ok(())
        }
        fn drain_events(&self) -> Vec<Event> {
            std::mem::take(&mut self.events.lock().unwrap())
        }
        fn active_progress(&self) -> Vec<(DownloadId, Progress)> {
            vec![]
        }
        fn details(&self, _: DownloadId) -> Option<Details> {
            None
        }
        fn shutdown(&self) {}
    }
    fn run(refuse: u32) -> (usize, Vec<PathBuf>) {
        let e = Arc::new(Stub {
            refuse: Mutex::new(refuse),
            events: Mutex::default(),
            dirs: Mutex::default(),
        });
        let item = AddDownload {
            request: RequestSpec::default(),
            dir: "C:\\a".into(),
            file_name: "x".into(),
            category: Category::General,
            description: String::new(),
            start: StartMode::Now,
            on_existing: OnExisting::Fail,
            max_connections: None,
            speed_limit: None,
        };
        let s = Saving {
            engine: e.clone(),
            events: vec![Event::AddDone {
                req: RequestId(7),
                result: Err(EngineError::FileExists),
            }],
            waiting: vec![(RequestId(7), item, 0)],
            spare: "C:\\spare".into(),
        };
        let lost = s.finish(Duration::from_secs(5));
        let dirs = std::mem::take(&mut *e.dirs.lock().unwrap());
        (lost, dirs)
    }
    #[test]
    fn refused_ones_get_other_chances() {
        let (a, s) = (PathBuf::from("C:\\a"), PathBuf::from("C:\\spare"));
        assert_eq!(run(0), (0, vec![a.clone()]));
        assert_eq!(run(1), (0, vec![a.clone(), s.clone()]));
        assert_eq!(run(9), (1, vec![a, s]));
    }
    #[test]
    fn dropped_when_decided() {
        let n = || LIST.with_borrow(|l| l.len());
        let a = Handed::new(&RequestSpec::default(), "a");
        let b = Handed::new(&RequestSpec::default(), "b");
        a.sent(Some(RequestId(1)));
        assert_eq!(n(), 2);
        drop(a);
        assert_eq!(n(), 1);
        drop(b);
        assert_eq!(n(), 0);
    }
}
