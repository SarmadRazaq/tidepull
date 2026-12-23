//! State shared by all windows, and the path from engine events to them. UI thread only.
use crate::model::{Downloads, Rates};
use crate::settings::UiSettings;
use crate::ui;
use crate::win32::{dialog, dialog::Show, Wnd};
use dm_api::*;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::mpsc::{channel, Sender};
use std::sync::Arc;

pub enum Reply {
    Probe(Result<ProbeInfo, EngineError>),
    Add(Result<DownloadId, EngineError>),
    Video(Result<VideoInfo, EngineError>),
    /// Version of the updated tool.
    Tool(Result<String, EngineError>),
}
type Callback = Box<dyn FnOnce(Reply)>;

/// Windows of which there is at most one per key.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Key {
    Progress(DownloadId),
    Complete,
    Properties(DownloadId),
    Prompt(PromptId),
    Refresh(DownloadId),
    PowerOff,
    Scheduler,
    AddUrl,
    /// By the address of the page.
    Video(u64),
}

pub struct App {
    pub engine: Arc<dyn EngineApi>,
    pub data_dir: PathBuf,
    pub no_clipboard: bool,
    pub hidden: Wnd,
    pub main: Cell<Wnd>,
    downloads: RefCell<Downloads>,
    rates: RefCell<Rates>,
    queues: RefCell<Vec<QueueInfo>>,
    settings: RefCell<Settings>,
    ui: RefCell<UiSettings>,
    inbox: RefCell<VecDeque<Event>>,
    replies: RefCell<HashMap<RequestId, Callback>>,
    next_req: Cell<u64>,
    windows: RefCell<HashMap<Key, Wnd>>,
    saver: RefCell<Option<(Sender<UiSettings>, std::thread::JoinHandle<()>)>>,
    pub quitting: Cell<bool>,
}
thread_local! {
    static APP: RefCell<Option<Rc<App>>> = const { RefCell::new(None) };
}
pub fn app() -> Rc<App> {
    APP.with_borrow(|a| a.clone()).expect("app started")
}
pub fn try_app() -> Option<Rc<App>> {
    APP.with_borrow(|a| a.clone())
}

impl App {
    pub fn install(
        engine: Arc<dyn EngineApi>,
        data_dir: PathBuf,
        ui: UiSettings,
        no_clipboard: bool,
        hidden: Wnd,
    ) -> Rc<App> {
        let s = engine.initial_state();
        let (tx, rx) = channel::<UiSettings>();
        let dir = data_dir.clone();
        let saver = std::thread::spawn(move || {
            while let Ok(mut u) = rx.recv() {
                // Only the newest state matters.
                while let Ok(n) = rx.try_recv() {
                    u = n;
                }
                if let Err(e) = u.save(&dir) {
                    eprintln!("ui.json: {e}");
                }
            }
        });
        let a = Rc::new(App {
            engine,
            data_dir,
            no_clipboard,
            hidden,
            main: Cell::new(Wnd::NULL),
            downloads: RefCell::new(s.downloads.into_iter().map(|d| (d.id, d)).collect()),
            rates: RefCell::default(),
            queues: RefCell::new(s.queues),
            settings: RefCell::new(s.settings),
            ui: RefCell::new(ui),
            inbox: RefCell::default(),
            replies: RefCell::default(),
            next_req: Cell::new(1),
            windows: RefCell::default(),
            saver: RefCell::new(Some((tx, saver))),
            quitting: Cell::new(false),
        });
        APP.set(Some(a.clone()));
        dialog::set_on_close(|w| {
            if let Some(a) = try_app() {
                a.windows.borrow_mut().retain(|_, x| *x != w);
            }
        });
        a
    }

    // Copies, so that no borrow is ever held while messages are pumped.
    pub fn download(&self, id: DownloadId) -> Option<DownloadInfo> {
        self.downloads.borrow().get(&id).cloned()
    }
    pub fn progress(&self, id: DownloadId) -> Option<Progress> {
        self.rates.borrow().get(&id).copied()
    }
    /// Reads the list in place. `f` must not send window messages.
    pub fn with_list<R>(&self, f: impl FnOnce(&Downloads, &Rates) -> R) -> R {
        f(&self.downloads.borrow(), &self.rates.borrow())
    }
    pub fn queues(&self) -> Vec<QueueInfo> {
        self.queues.borrow().clone()
    }
    pub fn settings(&self) -> Settings {
        self.settings.borrow().clone()
    }
    pub fn ui(&self) -> UiSettings {
        self.ui.borrow().clone()
    }
    pub fn update_ui(&self, f: impl FnOnce(&mut UiSettings)) {
        let mut u = self.ui.borrow_mut();
        let old = u.clone();
        f(&mut u);
        if *u != old {
            if let Some((tx, _)) = &*self.saver.borrow() {
                let _ = tx.send(u.clone());
            }
        }
    }
    /// Waits until ui.json is written.
    pub fn finish_saving(&self) {
        if let Some((tx, t)) = self.saver.take() {
            drop(tx);
            let _ = t.join();
        }
    }

    pub fn send(&self, c: Command) {
        // The only possible error is that the engine is closing, and then nothing is left to do.
        let _ = self.engine.send(c);
    }
    pub fn set_settings(&self, s: Settings) {
        self.settings.replace(s.clone());
        self.send(Command::SetSettings(s));
    }
    pub fn request(&self, make: impl FnOnce(RequestId) -> Command, f: Callback) -> RequestId {
        let id = RequestId(self.next_req.replace(self.next_req.get() + 1));
        self.replies.borrow_mut().insert(id, f);
        self.send(make(id));
        id
    }
    pub fn cancel_probe(&self, id: RequestId) {
        if self.replies.borrow_mut().remove(&id).is_some() {
            self.send(Command::CancelProbe(id));
        }
    }

    /// Shows the window for `key`, opening it when it is not there yet.
    pub fn show_window(
        &self,
        key: Key,
        how: Show,
        make: impl FnOnce() -> Rc<dyn dialog::Dialog>,
    ) -> Wnd {
        if let Some(w) = self.window(key) {
            dialog::present(w, how);
            return w;
        }
        let w = dialog::open(make(), self.main.get(), how);
        if !w.is_null() {
            self.windows.borrow_mut().insert(key, w);
        }
        w
    }
    pub fn window(&self, key: Key) -> Option<Wnd> {
        self.windows
            .borrow()
            .get(&key)
            .copied()
            .filter(|w| w.exists())
    }
    fn close_window(&self, key: Key) {
        if let Some(w) = self.window(key) {
            dialog::end(w, 0);
        }
    }

    /// Takes everything the engine has reported. Handlers may open blocking questions, so events
    /// wait in `inbox` where a nested call can go on with them.
    pub fn pump_events(&self) {
        if self.quitting.get() {
            return;
        }
        self.inbox.borrow_mut().extend(self.engine.drain_events());
        let mut any = false;
        loop {
            let next = self.inbox.borrow_mut().pop_front();
            let Some(e) = next else { break };
            any = true;
            self.handle(e);
        }
        if any {
            self.changed();
        }
    }
    /// Events that no window has seen, for the time when none will any more.
    pub fn unhandled(&self) -> Vec<Event> {
        let mut v: Vec<Event> = self.inbox.borrow_mut().drain(..).collect();
        v.extend(self.engine.drain_events());
        v
    }
    fn changed(&self) {
        ui::main_window::refresh();
        dialog::refresh_all();
    }
    /// Half-second poll of speeds.
    pub fn tick(&self) {
        self.pump_events();
        let r: Rates = self.engine.active_progress().into_iter().collect();
        self.rates.replace(r);
        ui::main_window::refresh_progress();
    }
    pub fn total_rate(&self) -> (usize, u64) {
        let r = self.rates.borrow();
        (
            r.values().filter(|p| p.rate > 0).count(),
            r.values().map(|p| p.rate).sum(),
        )
    }

    fn reply(&self, req: RequestId, r: Reply) {
        let f = self.replies.borrow_mut().remove(&req);
        if let Some(f) = f {
            f(r);
        }
    }
    fn handle(&self, e: Event) {
        match e {
            Event::ProbeDone { req, result } => self.reply(req, Reply::Probe(result)),
            Event::AddDone { req, result } => self.reply(req, Reply::Add(result)),
            Event::VideoProbed { req, result } => self.reply(req, Reply::Video(result)),
            Event::VideoToolUpdated { req, result } => self.reply(req, Reply::Tool(result)),
            Event::Changed(i) => {
                if !crate::model::is_active(&i.status) {
                    self.rates.borrow_mut().remove(&i.id);
                }
                let (id, status) = (i.id, i.status.clone());
                let old = self.downloads.borrow_mut().insert(id, i);
                ui::power::changed(old.map(|o| o.status).as_ref(), &status);
                ui::prompts::status(id, &status);
            }
            Event::Removed(id) => {
                self.downloads.borrow_mut().remove(&id);
                self.rates.borrow_mut().remove(&id);
                for k in [Key::Progress(id), Key::Properties(id), Key::Refresh(id)] {
                    self.close_window(k);
                }
                ui::complete::removed(id);
                ui::prompts::removed(id);
            }
            Event::Completed(id) => {
                self.close_window(Key::Progress(id));
                // Queues run unattended, so they do not raise a window per file.
                let queued = self.download(id).is_none_or(|i| i.queue.is_some());
                if self.ui().show_complete && !queued {
                    ui::complete::open(id);
                }
            }
            Event::QueuesChanged(q) => {
                self.queues.replace(q);
                ui::main_window::queues_changed();
            }
            Event::SettingsChanged(s) => {
                self.settings.replace(s);
            }
            Event::Prompt { prompt, id, kind } => ui::prompts::open(prompt, id, kind),
            Event::PromptWithdrawn(p) => self.close_window(Key::Prompt(p)),
            Event::CommandFailed { id, error } => {
                let name = id.and_then(|i| self.download(i)).map(|i| i.file_name);
                let text = crate::format::sentence(&crate::format::error(&error));
                let text = name.map_or(text.clone(), |n| format!("{n}\n\n{text}"));
                ui::small::news("Tidepull could not do that", &text);
                id.into_iter().for_each(ui::prompts::refused);
            }
        }
    }
}
