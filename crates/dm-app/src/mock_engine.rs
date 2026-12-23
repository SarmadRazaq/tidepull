//! A simulated engine for `--mock`. It never touches the network or any file.
//! The simulation advances in fixed 100 ms steps and is repeatable for a given seed.
//!
//! Words in an address pick a scenario: `notfound`, `auth`, `changed`, `noresume`, `drop`, `unknown`;
//! for videos see `video_problem`, and `breaks` for one that fails halfway.
use crate::urls;
use dm_api::*;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

const STEP_MS: i64 = 100;
const MIN_SPLIT: u64 = 23_363;

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E3779B97F4A7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58476D1CE4E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D049BB133111EB);
        z ^ (z >> 31)
    }
    fn range(&mut self, a: u64, b: u64) -> u64 {
        a + self.next() % (b - a).max(1)
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Scenario {
    Normal,
    NotFound,
    Auth,
    Changed,
    NoResume,
    /// Loses the connection at 60 %, then again after one retry.
    Drop(u8),
}
struct Seg {
    start: u64,
    end: u64,
    pos: u64,
    worker: Option<u8>,
}
struct Item {
    info: DownloadInfo,
    scenario: Scenario,
    segs: Vec<Seg>,
    /// Bytes received by each connection.
    workers: Vec<u64>,
    wait: u32,
    age: u32,
    speed: u64,
    rate: u64,
    max: u8,
}
impl Item {
    fn done(&self) -> u64 {
        self.segs.iter().map(|s| s.pos - s.start).sum()
    }
    fn reset(&mut self) {
        self.segs.clear();
        self.workers.clear();
        self.info.downloaded = 0;
    }
    fn total(&self) -> u64 {
        // Unknown sizes still need an end for the simulation.
        self.info.size.unwrap_or(9_000_000)
    }
}

pub struct Sim {
    rng: Rng,
    now: UnixMs,
    items: BTreeMap<DownloadId, Item>,
    queues: Vec<QueueInfo>,
    settings: Settings,
    events: Vec<Event>,
    probes: Vec<(UnixMs, RequestId, Result<ProbeInfo, EngineError>)>,
    video_probes: Vec<(UnixMs, RequestId, Result<VideoInfo, EngineError>)>,
    /// Version of the pretended yt-dlp, and when an update that was asked for is there.
    tool: &'static str,
    updates: Vec<(UnixMs, RequestId)>,
    prompts: BTreeMap<u64, DownloadId>,
    next_id: u64,
    next_prompt: u64,
}

pub fn default_settings(base: &Path) -> Settings {
    let rule = |category, dir: &str, ext: &str| CategoryRule {
        category,
        extensions: ext
            .split(' ')
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect(),
        dir: if dir.is_empty() {
            base.to_path_buf()
        } else {
            base.join(dir)
        },
    };
    Settings {
        max_connections: 8,
        site_limits: vec![SiteLimit {
            pattern: "*.slowmirror.test".into(),
            connections: 2,
        }],
        speed_limit: None,
        proxy: ProxyMode::None,
        categories: vec![
            rule(Category::General, "", ""),
            rule(
                Category::Compressed,
                "Compressed",
                "zip rar 7z gz bz2 xz tar tgz zst iso img",
            ),
            rule(
                Category::Documents,
                "Documents",
                "pdf doc docx xls xlsx ppt pptx odt epub",
            ),
            rule(
                Category::Music,
                "Music",
                "mp3 flac wav ogg m4a aac wma opus",
            ),
            rule(Category::Programs, "Programs", "exe msi msix apk"),
            rule(Category::Video, "Video", "mp4 mkv avi mov wmv webm mpg flv"),
        ],
        max_retries: 5,
        retry_delay_secs: 5,
        read_timeout_secs: 30,
    }
}

fn scenario(url: &str) -> Scenario {
    let has = |w| url.contains(w);
    match () {
        _ if has("notfound") => Scenario::NotFound,
        _ if has("auth") => Scenario::Auth,
        _ if has("changed") => Scenario::Changed,
        _ if has("noresume") => Scenario::NoResume,
        _ if has("drop") => Scenario::Drop(2),
        _ => Scenario::Normal,
    }
}
fn video_problem(url: &str, tool: &str) -> Option<VideoError> {
    use VideoError::*;
    let all = [
        ("no-tool", ToolMissing),
        ("no-ffmpeg", FfmpegMissing),
        ("no-video", Unsupported),
        ("drm", Protected),
        ("is-live", Live),
        ("sign-in", SignIn),
        ("gone", Unavailable),
        ("outdated", Outdated),
        ("failed", Failed("unexpected answer".into())),
    ];
    let e = all.into_iter().find(|x| url.contains(x.0))?.1;
    // An update helps with this one.
    (e != Outdated || tool == "2026.12.12").then_some(e)
}
fn fake_size(url: &str) -> Option<u64> {
    if url.contains("unknown") {
        return None;
    }
    let h = url
        .bytes()
        .fold(7u64, |h, b| h.wrapping_mul(131).wrapping_add(b as u64));
    Some(4_000_000 + h % 120_000_000)
}

impl Sim {
    pub fn new(seed: u64, now: UnixMs, base: &Path) -> Self {
        let schedule = Schedule {
            enabled: false,
            start_min: Some(23 * 60),
            stop_min: Some(7 * 60 + 30),
            days: 0x7f,
            once_date: None,
        };
        let queue = |id, name: &str, max_active| QueueInfo {
            id: QueueId(id),
            name: name.into(),
            max_active,
            running: false,
            schedule: schedule.clone(),
        };
        let mut s = Sim {
            rng: Rng(seed),
            now,
            items: BTreeMap::new(),
            queues: vec![queue(0, "Main queue", 2), queue(1, "Overnight", 1)],
            settings: default_settings(base),
            events: vec![],
            probes: vec![],
            video_probes: vec![],
            tool: "2026.12.12",
            updates: vec![],
            prompts: BTreeMap::new(),
            next_id: 1,
            next_prompt: 1,
        };
        const MB: u64 = 1 << 20;
        let h = "https://files.example.test";
        // name, address, size, fraction done in %, status, queue, description
        type Row = (
            &'static str,
            &'static str,
            Option<u64>,
            u64,
            Status,
            Option<u32>,
            &'static str,
        );
        let rows: [Row; 13] = [
            (
                "field-recordings.zip",
                "a/field-recordings.zip",
                Some(214 * MB),
                100,
                Status::Complete,
                None,
                "Birdsong, spring trip",
            ),
            (
                "Tide Tables 2027.pdf",
                "a/tides.pdf",
                Some(3 * MB),
                100,
                Status::Complete,
                None,
                "",
            ),
            (
                "Harbour at Dawn.mp4",
                "v/harbour.mp4",
                Some(934 * MB),
                22,
                Status::Downloading,
                None,
                "4K master",
            ),
            (
                "sketchbook-setup.exe",
                "p/drop/sketchbook-setup.exe",
                Some(88 * MB),
                48,
                Status::Downloading,
                None,
                "",
            ),
            (
                "lighthouse-photos.7z",
                "a/lighthouse-photos.7z",
                Some(411 * MB),
                0,
                Status::Queued,
                Some(0),
                "For the calendar",
            ),
            (
                "Sea Shanties.flac",
                "m/shanties.flac",
                Some(302 * MB),
                0,
                Status::Queued,
                Some(0),
                "",
            ),
            (
                "survey-data.csv",
                "d/changed/survey-data.csv",
                Some(56 * MB),
                41,
                Status::Stopped,
                None,
                "Changes on the server",
            ),
            (
                "old-server.iso",
                "a/noresume/old-server.iso",
                Some(640 * MB),
                12,
                Status::Stopped,
                None,
                "Server cannot continue",
            ),
            (
                "members-only.docx",
                "d/auth/members-only.docx",
                Some(2 * MB),
                0,
                Status::Stopped,
                None,
                "Needs a login",
            ),
            (
                "missing.rar",
                "a/notfound/missing.rar",
                None,
                0,
                Status::Failed(EngineError::Http { status: 404 }),
                None,
                "",
            ),
            (
                "Low Tide Mix.mp3",
                "m/low-tide.mp3",
                Some(11 * MB),
                100,
                Status::Complete,
                None,
                "",
            ),
            (
                "live-stream.webm",
                "v/unknown/live.webm",
                None,
                0,
                Status::Stopped,
                Some(1),
                "Size not known",
            ),
            (
                "Rock pools at low tide.mp4",
                "watch/rock-pools",
                Some(186 * MB),
                35,
                Status::Stopped,
                None,
                "",
            ),
        ];
        let count = rows.len() as i64;
        for (n, (name, path, size, pct, status, queue, desc)) in rows.into_iter().enumerate() {
            let url = format!("{h}/{path}");
            let category = urls::category_of(name, &s.settings.categories);
            let id = DownloadId(s.next_id);
            s.next_id += 1;
            let added = now - (count - n as i64) * 5_400_000;
            let done = size.unwrap_or(0) / 100 * pct;
            let mut it = Item {
                info: DownloadInfo {
                    id,
                    url: url.clone(),
                    referer: Some(format!("{h}/downloads.html")),
                    file_name: name.into(),
                    dir: s.dir_for(category),
                    category,
                    description: desc.into(),
                    size,
                    resumable: size.map(|_| true),
                    queue: queue.map(QueueId),
                    queue_pos: n as u32,
                    added,
                    last_try: (status != Status::Queued).then_some(added + 60_000),
                    downloaded: if pct == 100 { size.unwrap_or(0) } else { done },
                    speed_limit: None,
                    status,
                    video: path.starts_with("watch/").then(|| "1080p MP4".into()),
                },
                scenario: scenario(&url),
                segs: vec![],
                workers: vec![],
                wait: 0,
                age: 0,
                speed: s.rng.range(3 * MB, 9 * MB),
                rate: 0,
                max: 8,
            };
            if it.info.video.is_some() {
                it.max = 1;
                it.segs.push(Seg {
                    start: 0,
                    end: it.total(),
                    pos: done,
                    worker: None,
                });
            } else if let (Some(total), 1..=99) = (size, pct) {
                // Partly done already: four areas, each filled from its start.
                for k in 0..4 {
                    let (a, b) = (
                        total / 4 * k,
                        if k == 3 { total } else { total / 4 * (k + 1) },
                    );
                    let pos = a + (done / 4).min(b - a);
                    it.segs.push(Seg {
                        start: a,
                        end: b,
                        pos,
                        worker: None,
                    });
                }
                it.info.downloaded = it.done();
            }
            s.items.insert(id, it);
        }
        s
    }
    fn dir_for(&self, c: Category) -> PathBuf {
        let r = &self.settings.categories;
        r.iter()
            .find(|r| r.category == c)
            .map(|r| r.dir.clone())
            .unwrap_or_default()
    }
    fn changed(&mut self, id: DownloadId) {
        if let Some(i) = self.items.get_mut(&id) {
            if i.info.status != Status::Complete && !i.segs.is_empty() {
                i.info.downloaded = i.done();
            }
            self.events.push(Event::Changed(i.info.clone()));
        }
    }
    fn set_status(&mut self, id: DownloadId, st: Status) {
        if let Some(i) = self.items.get_mut(&id) {
            if !matches!(st, Status::Downloading) {
                i.rate = 0;
                i.segs.iter_mut().for_each(|s| s.worker = None);
            }
            if st == Status::Connecting {
                i.info.last_try = Some(self.now);
                i.wait = 8;
                i.age = 0;
                i.workers.clear();
            }
            i.info.status = st;
        }
        self.changed(id);
    }
    fn prompt(&mut self, id: DownloadId, kind: PromptKind) {
        let p = PromptId(self.next_prompt);
        self.next_prompt += 1;
        self.set_status(id, Status::WaitingUser);
        self.prompts.insert(p.0, id);
        self.events.push(Event::Prompt {
            prompt: p,
            id,
            kind,
        });
    }
    fn withdraw(&mut self, id: DownloadId) {
        let gone: Vec<u64> = self
            .prompts
            .iter()
            .filter(|p| *p.1 == id)
            .map(|p| *p.0)
            .collect();
        for p in gone {
            self.prompts.remove(&p);
            self.events.push(Event::PromptWithdrawn(PromptId(p)));
        }
    }

    /// Advances the simulation by 100 ms.
    pub fn step(&mut self) {
        self.now += STEP_MS;
        let now = self.now;
        let (due, rest) = std::mem::take(&mut self.probes)
            .into_iter()
            .partition(|p| p.0 <= now);
        self.probes = rest;
        let due: Vec<_> = due;
        for (_, req, result) in due {
            self.events.push(Event::ProbeDone { req, result });
        }
        while let Some(n) = self.video_probes.iter().position(|p| p.0 <= now) {
            let (_, req, result) = self.video_probes.remove(n);
            self.events.push(Event::VideoProbed { req, result });
        }
        while let Some(n) = self.updates.iter().position(|p| p.0 <= now) {
            let (_, req) = self.updates.remove(n);
            self.tool = "2026.12.20";
            let result = Ok(self.tool.into());
            self.events.push(Event::VideoToolUpdated { req, result });
        }
        self.step_queues();
        let active: Vec<DownloadId> = self.items.keys().copied().collect();
        let running = self
            .items
            .values()
            .filter(|i| i.info.status == Status::Downloading)
            .count()
            .max(1);
        let share = self.settings.speed_limit.map(|l| l / running as u64);
        for id in active {
            self.step_item(id, share);
        }
    }
    fn step_queues(&mut self) {
        let mut stopped = false;
        for q in 0..self.queues.len() {
            let (qid, max, running) = {
                let q = &self.queues[q];
                (q.id, q.max_active as usize, q.running)
            };
            if !running {
                continue;
            }
            let mine = |i: &&Item| i.info.queue == Some(qid);
            let active = self
                .items
                .values()
                .filter(mine)
                .filter(|i| crate::model::is_active(&i.info.status))
                .count();
            let mut waiting: Vec<_> = self
                .items
                .values()
                .filter(mine)
                .filter(|i| i.info.status == Status::Queued)
                .map(|i| (i.info.queue_pos, i.info.id))
                .collect();
            waiting.sort();
            if active == 0 && waiting.is_empty() {
                self.queues[q].running = false;
                stopped = true;
            }
            for (_, id) in waiting.into_iter().take(max.saturating_sub(active)) {
                self.set_status(id, Status::Connecting);
            }
        }
        if stopped {
            self.events.push(Event::QueuesChanged(self.queues.clone()));
        }
    }
    fn step_item(&mut self, id: DownloadId, share: Option<u64>) {
        let now = self.now;
        let Some(i) = self.items.get_mut(&id) else {
            return;
        };
        match i.info.status.clone() {
            Status::Connecting => {
                i.wait = i.wait.saturating_sub(1);
                if i.wait > 0 {
                    return;
                }
                let begun = i.done() > 0;
                match i.scenario {
                    Scenario::NotFound => {
                        self.set_status(id, Status::Failed(EngineError::Http { status: 404 }));
                    }
                    Scenario::Auth => {
                        let host = urls::host(&i.info.url);
                        let realm = Some("Members' area".into());
                        self.prompt(
                            id,
                            PromptKind::AuthRequired {
                                host,
                                realm,
                                proxy: false,
                            },
                        );
                    }
                    Scenario::Changed if begun => {
                        let old_size = i.info.size;
                        let kind = PromptKind::RemoteChanged {
                            old_size,
                            new_size: old_size.map(|s| s + 1_234_567),
                            etag_changed: true,
                            modified_changed: true,
                        };
                        self.prompt(id, kind);
                    }
                    Scenario::NoResume if begun => self.prompt(id, PromptKind::CannotResume),
                    s => {
                        if i.info.size.is_none() && !i.info.url.contains("unknown") {
                            i.info.size = fake_size(&i.info.url);
                        }
                        i.info.resumable = Some(i.info.size.is_some() && s != Scenario::NoResume);
                        if i.segs.is_empty() {
                            i.segs = vec![Seg {
                                start: 0,
                                end: i.total(),
                                pos: 0,
                                worker: None,
                            }];
                        }
                        self.set_status(id, Status::Downloading);
                    }
                }
            }
            Status::WaitingRetry { at } if now >= at => self.set_status(id, Status::Connecting),
            Status::Assembling => {
                i.wait = i.wait.saturating_sub(1);
                if i.wait == 0 {
                    i.info.size = Some(i.done());
                    i.info.downloaded = i.done();
                    self.set_status(id, Status::Complete);
                    self.events.push(Event::Completed(id));
                }
            }
            Status::Downloading => self.receive(id, share),
            _ => {}
        }
    }
    fn receive(&mut self, id: DownloadId, share: Option<u64>) {
        let now = self.now;
        let Some(i) = self.items.get_mut(&id) else {
            return;
        };
        i.age += 1;
        let cap = if i.info.resumable == Some(true) {
            i.max.clamp(1, 32)
        } else {
            1
        };
        // One more doubling every two seconds, as the real engine does.
        let target = (1u32 << (i.age / 20).min(5)).min(cap as u32) as u8;
        while i.workers.len() < target as usize {
            i.workers.push(0);
        }
        for w in 0..i.workers.len() as u8 {
            if i.segs.iter().any(|s| s.worker == Some(w)) {
                continue;
            }
            if let Some(s) = i
                .segs
                .iter_mut()
                .find(|s| s.worker.is_none() && s.pos < s.end)
            {
                s.worker = Some(w);
            } else if let Some(s) = i
                .segs
                .iter_mut()
                .filter(|s| s.end - s.pos >= MIN_SPLIT)
                .max_by_key(|s| (s.end - s.pos, u64::MAX - s.start))
            {
                let mid = s.pos + (s.end - s.pos).div_ceil(2);
                let end = std::mem::replace(&mut s.end, mid);
                i.segs.push(Seg {
                    start: mid,
                    end,
                    pos: mid,
                    worker: Some(w),
                });
            }
        }
        i.segs.sort_by_key(|s| s.start);
        let busy = i.segs.iter().filter(|s| s.worker.is_some()).count().max(1) as u64;
        // Each connection adds speed until the line is full.
        let mut speed = (i.speed / 4 * busy).min(i.speed);
        for l in [share, i.info.speed_limit].into_iter().flatten() {
            speed = speed.min(l);
        }
        let mut got = 0;
        for s in i.segs.iter_mut() {
            let Some(w) = s.worker else { continue };
            let n = speed / 10 / busy;
            let n = (n * self.rng.range(70, 131) / 100).min(s.end - s.pos);
            s.pos += n;
            got += n;
            i.workers[w as usize] += n;
            if s.pos == s.end {
                s.worker = None;
            }
        }
        i.rate = (i.rate * 9 + got * 10) / 10;
        let (done, total) = (i.done(), i.total());
        if let Scenario::Drop(left) = i.scenario {
            if done > total / 10 * 6 {
                if left > 1 {
                    i.scenario = Scenario::Drop(left - 1);
                    self.set_status(id, Status::WaitingRetry { at: now + 4000 });
                } else {
                    i.scenario = Scenario::Normal;
                    self.set_status(id, Status::Failed(EngineError::Disconnected));
                }
                return;
            }
        }
        let old_tool = self.tool == "2026.12.12";
        if i.info.video.is_some() && i.info.url.contains("breaks") && old_tool && done > total / 5 {
            let e = EngineError::Video(VideoError::Outdated);
            return self.set_status(id, Status::Failed(e));
        }
        if done == total {
            i.wait = if i.info.video.is_some() { 30 } else { 10 };
            self.set_status(id, Status::Assembling);
        }
    }

    pub fn command(&mut self, c: Command) {
        match c {
            Command::Probe { req, request } => {
                let u = request.url;
                let r = match scenario(&u) {
                    Scenario::NotFound => Err(EngineError::Http { status: 404 }),
                    Scenario::Auth if request.credentials.is_none() => {
                        Err(EngineError::AuthRequired)
                    }
                    s => {
                        let file_name = urls::guess_name(&u);
                        let category = urls::category_of(&file_name, &self.settings.categories);
                        let size = fake_size(&u);
                        Ok(ProbeInfo {
                            final_url: u,
                            file_name,
                            size,
                            resumable: size.is_some() && s != Scenario::NoResume,
                            category,
                            suggested_dir: self.dir_for(category),
                        })
                    }
                };
                self.probes.push((self.now + 900, req, r));
            }
            Command::CancelProbe(r) => {
                self.probes.retain(|p| p.1 != r);
                self.video_probes.retain(|p| p.1 != r);
            }
            Command::ProbeVideo { req, page } => {
                let r = match video_problem(&page.url, self.tool) {
                    Some(e) => Err(EngineError::Video(e)),
                    None => Ok(self.video_info(&page)),
                };
                self.video_probes.push((self.now + 2500, req, r));
            }
            Command::AddVideo { req, item } => {
                let a = AddDownload {
                    request: RequestSpec {
                        url: item.page.url,
                        ..Default::default()
                    },
                    dir: item.dir,
                    file_name: item.file_name,
                    category: item.category,
                    description: item.description,
                    start: item.start,
                    on_existing: item.on_existing,
                    max_connections: Some(1),
                    speed_limit: None,
                };
                self.add(req, a, Some(item.choice));
            }
            Command::UpdateVideoTool(req) => self.updates.push((self.now + 2000, req)),
            Command::Add { req, item } => self.add(req, item, None),
            Command::Redownload(ids) => {
                for id in ids {
                    self.withdraw(id);
                    if let Some(i) = self.items.get_mut(&id) {
                        i.reset();
                        if matches!(i.scenario, Scenario::Changed | Scenario::NoResume) {
                            i.scenario = Scenario::Normal;
                        }
                        self.set_status(id, Status::Connecting);
                    }
                }
            }
            Command::Refresh { id, request } => {
                self.withdraw(id);
                if let Some(i) = self.items.get_mut(&id) {
                    i.scenario = scenario(&request.url);
                    i.info.url = request.url;
                    self.set_status(id, Status::Connecting);
                }
            }
            Command::Resume(ids) => {
                for id in ids {
                    let ok = |i: &Item| crate::model::can_resume(&i.info.status);
                    if self.items.get(&id).is_some_and(ok) {
                        self.set_status(id, Status::Connecting);
                    }
                }
            }
            Command::Stop(ids) => ids.into_iter().for_each(|id| self.stop(id)),
            Command::StopAll => {
                self.queues.iter_mut().for_each(|q| q.running = false);
                self.events.push(Event::QueuesChanged(self.queues.clone()));
                let all: Vec<_> = self.items.keys().copied().collect();
                all.into_iter().for_each(|id| self.stop(id));
            }
            Command::Delete { ids, .. } => ids.into_iter().for_each(|id| self.remove(id)),
            Command::DeleteCompleted => {
                let done = |i: &&Item| i.info.status == Status::Complete;
                let ids: Vec<_> = self
                    .items
                    .values()
                    .filter(done)
                    .map(|i| i.info.id)
                    .collect();
                ids.into_iter().for_each(|id| self.remove(id));
            }
            Command::SetDescription { id, text } => self.edit(id, |i| i.info.description = text),
            Command::SetSpeedLimit { id, limit } => self.edit(id, |i| i.info.speed_limit = limit),
            Command::SetQueue { ids, queue } => {
                for id in ids {
                    let pos = self.next_pos();
                    self.edit(id, |i| {
                        i.info.queue = queue;
                        i.info.queue_pos = pos;
                        i.info.status = match (&i.info.status, queue) {
                            (Status::Stopped | Status::Failed(_), Some(_)) => Status::Queued,
                            (Status::Queued, None) => Status::Stopped,
                            (s, _) => s.clone(),
                        };
                    });
                }
            }
            Command::MoveInQueue { id, new_pos } => self.move_in_queue(id, new_pos),
            Command::PutQueue(q) => {
                match self.queues.iter_mut().find(|x| x.id == q.id) {
                    Some(x) => {
                        *x = QueueInfo {
                            running: x.running,
                            ..q
                        }
                    }
                    None => self.queues.push(QueueInfo {
                        running: false,
                        ..q
                    }),
                }
                self.events.push(Event::QueuesChanged(self.queues.clone()));
            }
            Command::DeleteQueue(q) => {
                if q == QueueId(0) || !self.queues.iter().any(|x| x.id == q) {
                    let error = EngineError::InvalidState;
                    return self.events.push(Event::CommandFailed { id: None, error });
                }
                self.queues.retain(|x| x.id != q);
                let mine = |i: &&Item| i.info.queue == Some(q);
                let ids: Vec<_> = self
                    .items
                    .values()
                    .filter(mine)
                    .map(|i| i.info.id)
                    .collect();
                self.command(Command::SetQueue { ids, queue: None });
                self.events.push(Event::QueuesChanged(self.queues.clone()));
            }
            Command::StartQueue(q) => self.run_queue(q, true),
            Command::StopQueue(q) => {
                self.run_queue(q, false);
                let mine =
                    |i: &&Item| i.info.queue == Some(q) && crate::model::can_stop(&i.info.status);
                let ids: Vec<_> = self
                    .items
                    .values()
                    .filter(mine)
                    .map(|i| i.info.id)
                    .collect();
                for id in ids {
                    self.withdraw(id);
                    self.set_status(id, Status::Queued);
                }
            }
            Command::SetSettings(s) => {
                self.settings = s;
                self.events
                    .push(Event::SettingsChanged(self.settings.clone()));
            }
            Command::SetSecret { .. } => {}
            // Refused the way the engine refuses what it cannot use: the question stands.
            Command::Answer {
                prompt,
                answer: Answer::Credentials { value, .. },
            } if value.user == "refuse" => self.events.push(Event::CommandFailed {
                id: self.prompts.get(&prompt.0).copied(),
                error: EngineError::InvalidInput("user name or password".into()),
            }),
            Command::Answer { prompt, answer } => {
                let Some(id) = self.prompts.remove(&prompt.0) else {
                    return;
                };
                match answer {
                    Answer::Cancel => self.set_status(id, Status::Stopped),
                    Answer::Restart => self.command(Command::Redownload(vec![id])),
                    Answer::Credentials { value, .. } => {
                        // The user "wrong" is asked again.
                        let i = self.items.get_mut(&id);
                        if let Some(i) = i.filter(|_| value.user != "wrong") {
                            i.scenario = Scenario::Normal;
                        }
                        self.set_status(id, Status::Connecting);
                    }
                }
            }
        }
    }
    fn video_info(&self, page: &VideoPage) -> VideoInfo {
        const MB: u64 = 1 << 20;
        let title = page.title.clone().unwrap_or("Harbour at dawn".into());
        let name = urls::clean_name(&title);
        // Label, extension, megabytes, estimated.
        let all = [
            ("2160p60 MKV", "mkv", Some(1840), true),
            ("1440p60 MKV", "mkv", Some(922), true),
            ("1080p60 MP4", "mp4", Some(412), false),
            ("720p60 MP4", "mp4", Some(236), false),
            ("480p MP4", "mp4", Some(88), false),
            ("360p MP4", "mp4", None, false),
            ("Sound only M4A", "m4a", Some(12), false),
        ];
        VideoInfo {
            title,
            duration_secs: Some(12 * 60 + 34),
            choices: all
                .iter()
                .map(|(label, ext, mb, estimate)| VideoChoice {
                    key: label.to_string(),
                    label: label.to_string(),
                    file_name: format!("{name}.{ext}"),
                    size: mb.map(|n| n * MB),
                    size_is_estimate: *estimate,
                    sound_only: *ext == "m4a",
                })
                .collect(),
            default_choice: 2,
            suggested_dir: self.dir_for(Category::Video),
        }
    }
    fn next_pos(&self) -> u32 {
        self.items
            .values()
            .map(|i| i.info.queue_pos + 1)
            .max()
            .unwrap_or(0)
    }
    fn edit(&mut self, id: DownloadId, f: impl FnOnce(&mut Item)) {
        match self.items.get_mut(&id) {
            Some(i) => {
                f(i);
                self.changed(id);
            }
            None => self.events.push(Event::CommandFailed {
                id: Some(id),
                error: EngineError::NotFound,
            }),
        }
    }
    fn stop(&mut self, id: DownloadId) {
        if self
            .items
            .get(&id)
            .is_some_and(|i| crate::model::can_stop(&i.info.status))
        {
            self.withdraw(id);
            self.set_status(id, Status::Stopped);
        }
    }
    fn remove(&mut self, id: DownloadId) {
        self.withdraw(id);
        if self.items.remove(&id).is_some() {
            self.events.push(Event::Removed(id));
        }
    }
    fn run_queue(&mut self, q: QueueId, on: bool) {
        if let Some(x) = self.queues.iter_mut().find(|x| x.id == q) {
            x.running = on;
        }
        self.events.push(Event::QueuesChanged(self.queues.clone()));
    }
    fn move_in_queue(&mut self, id: DownloadId, new_pos: u32) {
        let Some(q) = self.items.get(&id).and_then(|i| i.info.queue) else {
            return;
        };
        let mut v: Vec<_> = self
            .items
            .values()
            .filter(|i| i.info.queue == Some(q) && i.info.id != id)
            .map(|i| (i.info.queue_pos, i.info.id))
            .collect();
        v.sort();
        let mut v: Vec<_> = v.into_iter().map(|x| x.1).collect();
        v.insert((new_pos as usize).min(v.len()), id);
        for (n, id) in v.into_iter().enumerate() {
            self.edit(id, |i| i.info.queue_pos = n as u32);
        }
    }
    fn add(&mut self, req: RequestId, a: AddDownload, video: Option<VideoChoice>) {
        let fail = |e| Event::AddDone {
            req,
            result: Err(e),
        };
        if urls::parse(&a.request.url).is_none() {
            return self.events.push(fail(EngineError::InvalidUrl));
        }
        let taken = |n: &str| {
            let same = |i: &Item| i.info.dir == a.dir && i.info.file_name.eq_ignore_ascii_case(n);
            self.items.values().any(same) || a.dir.join(n).exists()
        };
        let mut name = a.file_name.clone();
        if taken(&name) {
            match a.on_existing {
                OnExisting::Fail => return self.events.push(fail(EngineError::FileExists)),
                OnExisting::Overwrite => {}
                OnExisting::AutoRename => {
                    let (stem, ext) = match a.file_name.rsplit_once('.') {
                        Some((s, e)) if !s.is_empty() => (s.to_owned(), format!(".{e}")),
                        _ => (a.file_name.clone(), String::new()),
                    };
                    let free = |n: &u32| !taken(&format!("{stem} ({n}){ext}"));
                    let n = (2..).find(free).unwrap_or(2);
                    name = format!("{stem} ({n}){ext}");
                }
            }
        }
        let id = DownloadId(self.next_id);
        self.next_id += 1;
        let (status, queue) = match a.start {
            StartMode::Now => (Status::Connecting, None),
            StartMode::Later => (Status::Stopped, None),
            StartMode::Queue(q) => (Status::Queued, Some(q)),
        };
        let queue_pos = self.next_pos();
        let info = DownloadInfo {
            id,
            file_name: name,
            dir: a.dir,
            category: a.category,
            description: a.description,
            size: match &video {
                Some(c) => c.size.or(Some(41_000_000)),
                None => fake_size(&a.request.url),
            },
            status: Status::Stopped,
            resumable: None,
            queue,
            queue_pos,
            added: self.now,
            last_try: None,
            downloaded: 0,
            speed_limit: a.speed_limit,
            url: a.request.url,
            referer: a.request.referer,
            video: video.map(|c| c.label),
        };
        let scenario = match scenario(&info.url) {
            Scenario::Auth if a.request.credentials.is_some() => Scenario::Normal,
            s => s,
        };
        let it = Item {
            info,
            scenario,
            segs: vec![],
            workers: vec![],
            wait: 0,
            age: 0,
            speed: self.rng.range(3 << 20, 9 << 20),
            rate: 0,
            max: a.max_connections.unwrap_or(self.settings.max_connections),
        };
        self.items.insert(id, it);
        self.set_status(id, status);
        self.events.push(Event::AddDone {
            req,
            result: Ok(id),
        });
    }

    pub fn progress(&self, id: DownloadId) -> Option<Progress> {
        let i = self.items.get(&id)?;
        let done = if i.segs.is_empty() {
            i.info.downloaded
        } else {
            i.done()
        };
        let left = i.info.size.map(|s| s.saturating_sub(done));
        Some(Progress {
            downloaded: done,
            size: i.info.size,
            rate: i.rate,
            eta_secs: left.filter(|_| i.rate > 0).map(|l| l / i.rate),
            connections: i.segs.iter().filter(|s| s.worker.is_some()).count() as u8,
        })
    }
    pub fn details(&self, id: DownloadId) -> Option<Details> {
        let i = self.items.get(&id)?;
        if i.info.video.is_some() {
            return Some(Details {
                progress: self.progress(id)?,
                segments: vec![],
                connections: vec![],
            });
        }
        let segments = i
            .segs
            .iter()
            .map(|s| SegmentView {
                start: s.start,
                end: i.info.size.map(|_| s.end),
                done: s.pos - s.start,
                active: s.worker.is_some(),
            })
            .collect();
        let connections = i
            .workers
            .iter()
            .enumerate()
            .map(|(w, n)| ConnView {
                number: w as u8 + 1,
                downloaded: *n,
                state: match i.segs.iter().any(|s| s.worker == Some(w as u8)) {
                    _ if !crate::model::is_active(&i.info.status) => ConnState::Idle,
                    true if *n == 0 => ConnState::SendingRequest,
                    true => ConnState::Receiving,
                    false => ConnState::Idle,
                },
            })
            .collect();
        Some(Details {
            progress: self.progress(id)?,
            segments,
            connections,
        })
    }
    fn active(&self) -> Vec<(DownloadId, Progress)> {
        let on = |i: &&Item| crate::model::is_active(&i.info.status);
        self.items
            .values()
            .filter(on)
            .filter_map(|i| Some((i.info.id, self.progress(i.info.id)?)))
            .collect()
    }
}

struct MockEngine {
    sim: Arc<Mutex<Sim>>,
    waker: Waker,
    stop: Arc<AtomicBool>,
    thread: Mutex<Option<std::thread::JoinHandle<()>>>,
}
fn lock(m: &Mutex<Sim>) -> MutexGuard<'_, Sim> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}
/// Runs `f` and wakes the interface if the event queue was empty before.
fn with(m: &Mutex<Sim>, waker: &Waker, f: impl FnOnce(&mut Sim)) {
    let mut s = lock(m);
    let was = s.events.is_empty();
    f(&mut s);
    let wake = was && !s.events.is_empty();
    drop(s);
    if wake {
        waker();
    }
}

pub fn start(seed: u64, base: &Path, waker: Waker) -> Arc<dyn EngineApi> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64);
    let sim = Arc::new(Mutex::new(Sim::new(seed, now, base)));
    let stop = Arc::new(AtomicBool::new(false));
    let (s, w, q) = (sim.clone(), waker.clone(), stop.clone());
    let thread = std::thread::spawn(move || {
        while !q.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(STEP_MS as u64));
            with(&s, &w, Sim::step);
        }
    });
    Arc::new(MockEngine {
        sim,
        waker,
        stop,
        thread: Mutex::new(Some(thread)),
    })
}
impl EngineApi for MockEngine {
    fn initial_state(&self) -> InitialState {
        let s = lock(&self.sim);
        InitialState {
            downloads: s.items.values().map(|i| i.info.clone()).collect(),
            queues: s.queues.clone(),
            settings: s.settings.clone(),
        }
    }
    fn send(&self, cmd: Command) -> Result<(), EngineError> {
        if self.stop.load(Ordering::Relaxed) {
            return Err(EngineError::ShuttingDown);
        }
        with(&self.sim, &self.waker, |s| s.command(cmd));
        Ok(())
    }
    fn drain_events(&self) -> Vec<Event> {
        std::mem::take(&mut lock(&self.sim).events)
    }
    fn active_progress(&self) -> Vec<(DownloadId, Progress)> {
        lock(&self.sim).active()
    }
    fn details(&self, id: DownloadId) -> Option<Details> {
        lock(&self.sim).details(id)
    }
    fn shutdown(&self) {
        self.stop.store(true, Ordering::Relaxed);
        let t = self.thread.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(t) = t {
            let _ = t.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn sim(seed: u64) -> Sim {
        Sim::new(seed, 1_800_000_000_000, Path::new("C:\\mock"))
    }
    fn run(s: &mut Sim, n: usize) -> Vec<Event> {
        (0..n).for_each(|_| s.step());
        std::mem::take(&mut s.events)
    }
    fn status(s: &Sim, id: u64) -> Status {
        s.items[&DownloadId(id)].info.status.clone()
    }
    #[test]
    fn same_seed_same_story() {
        let (mut a, mut b, mut c) = (sim(5), sim(5), sim(6));
        let (x, y, z) = (run(&mut a, 600), run(&mut b, 600), run(&mut c, 600));
        assert_eq!(format!("{x:?}"), format!("{y:?}"));
        assert_ne!(format!("{x:?}"), format!("{z:?}"));
    }
    #[test]
    fn segments_always_cover_the_file() {
        let mut s = sim(1);
        for _ in 0..3000 {
            s.step();
            for i in s.items.values().filter(|i| !i.segs.is_empty()) {
                let mut at = 0;
                for g in &i.segs {
                    assert_eq!(g.start, at);
                    assert!(g.pos >= g.start && g.pos <= g.end);
                    at = g.end;
                }
                assert_eq!(at, i.total());
            }
        }
        assert_eq!(status(&s, 3), Status::Complete);
    }
    #[test]
    fn drop_retries_then_fails_then_can_finish() {
        let mut s = sim(1);
        let e = format!("{:?}", run(&mut s, 600));
        assert!(e.contains("WaitingRetry"));
        assert_eq!(status(&s, 4), Status::Failed(EngineError::Disconnected));
        s.command(Command::Resume(vec![DownloadId(4)]));
        run(&mut s, 600);
        assert_eq!(status(&s, 4), Status::Complete);
    }
    #[test]
    fn every_prompt_appears() {
        let mut s = sim(1);
        s.command(Command::Resume([7, 8, 9].map(DownloadId).to_vec()));
        let ev = run(&mut s, 20);
        let p: Vec<_> = ev
            .iter()
            .filter_map(|e| match e {
                Event::Prompt { prompt, kind, .. } => Some((*prompt, kind.clone())),
                _ => None,
            })
            .collect();
        assert!(matches!(
            [&p[0].1, &p[1].1, &p[2].1],
            [
                PromptKind::RemoteChanged { .. },
                PromptKind::CannotResume,
                PromptKind::AuthRequired { .. }
            ]
        ));
        s.command(Command::Answer {
            prompt: p[0].0,
            answer: Answer::Restart,
        });
        s.command(Command::Answer {
            prompt: p[1].0,
            answer: Answer::Cancel,
        });
        s.command(Command::Stop(vec![DownloadId(9)]));
        let ev = format!("{:?}", run(&mut s, 20));
        assert!(ev.contains("PromptWithdrawn"));
        assert_eq!(status(&s, 7), Status::Downloading);
        assert_eq!(status(&s, 8), Status::Stopped);
    }
    #[test]
    fn queue_respects_limit_and_ends() {
        let mut s = sim(1);
        s.queues[0].max_active = 1;
        s.command(Command::StartQueue(QueueId(0)));
        run(&mut s, 30);
        assert_eq!(status(&s, 5), Status::Downloading);
        assert_eq!(status(&s, 6), Status::Queued);
        run(&mut s, 6000);
        assert_eq!(status(&s, 6), Status::Complete);
        assert!(!s.queues[0].running);
    }
    #[test]
    fn a_video_from_question_to_file() {
        let mut s = sim(1);
        let page = |u: &str| VideoPage {
            url: format!("https://v.test/{u}"),
            ..Default::default()
        };
        let mut probe = |u| {
            s.command(Command::ProbeVideo {
                req: RequestId(7),
                page: page(u),
            });
            let e = run(&mut s, 30).into_iter().find_map(|e| match e {
                Event::VideoProbed { result, .. } => Some(result),
                _ => None,
            });
            e.unwrap()
        };
        let info = probe("a").unwrap();
        let bad = |e| Err(EngineError::Video(e));
        assert_eq!(probe("drm"), bad(VideoError::Protected));
        assert_eq!(probe("outdated"), bad(VideoError::Outdated));
        s.command(Command::UpdateVideoTool(RequestId(8)));
        assert!(format!("{:?}", run(&mut s, 30)).contains("VideoToolUpdated"));
        assert_eq!(video_problem("outdated", s.tool), None);

        s.command(Command::AddVideo {
            req: RequestId(9),
            item: AddVideo {
                page: page("a"),
                choice: info.choices[5].clone(),
                dir: info.suggested_dir.clone(),
                file_name: "x.mp4".into(),
                category: Category::Video,
                description: String::new(),
                start: StartMode::Now,
                on_existing: OnExisting::Fail,
            },
        });
        let ev = run(&mut s, 1000);
        let mut seen = vec![];
        for e in &ev {
            match e {
                Event::Changed(i) if i.id == DownloadId(14) => {
                    assert_eq!(i.video.as_deref(), Some("360p MP4"));
                    seen.push(i.status.clone());
                }
                _ => {}
            }
        }
        seen.dedup();
        use Status::*;
        assert_eq!(seen, [Connecting, Downloading, Assembling, Complete]);
        assert!(s.details(DownloadId(14)).unwrap().segments.is_empty());
    }
    #[test]
    fn existing_names() {
        let mut s = sim(1);
        let dir = s.dir_for(Category::Music);
        let mut add = |on_existing| {
            let item = AddDownload {
                request: RequestSpec {
                    url: "http://a.test/x.mp3".into(),
                    referer: None,
                    credentials: None,
                    cookies: vec![],
                    user_agent: None,
                },
                dir: dir.clone(),
                file_name: "Low Tide Mix.mp3".into(),
                category: Category::Music,
                description: String::new(),
                start: StartMode::Later,
                on_existing,
                max_connections: None,
                speed_limit: None,
            };
            s.command(Command::Add {
                req: RequestId(1),
                item,
            });
            format!("{:?}", std::mem::take(&mut s.events))
        };
        assert!(add(OnExisting::Fail).contains("FileExists"));
        assert!(add(OnExisting::AutoRename).contains("Low Tide Mix (2).mp3"));
        assert!(add(OnExisting::AutoRename).contains("Low Tide Mix (3).mp3"));
    }
}
