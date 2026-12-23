//! What the main list shows: filtering, sorting and which commands apply.
use crate::format;
use dm_api::*;
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;
use std::collections::{BTreeMap, HashMap};

pub type Downloads = BTreeMap<DownloadId, DownloadInfo>;
pub type Rates = HashMap<DownloadId, Progress>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Scope {
    #[default]
    All,
    Unfinished,
    Finished,
    Queue(QueueId),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Filter {
    pub scope: Scope,
    pub category: Option<Category>,
}
impl Filter {
    pub fn accepts(&self, i: &DownloadInfo) -> bool {
        let done = i.status == Status::Complete;
        (match self.scope {
            Scope::All => true,
            Scope::Unfinished => !done,
            Scope::Finished => done,
            Scope::Queue(q) => i.queue == Some(q) && !done,
        }) && self.category.is_none_or(|c| c == i.category)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum SortBy {
    #[default]
    Added,
    Name,
    Queue,
    Size,
    Status,
    TimeLeft,
    Rate,
    LastTry,
    Description,
    Folder,
}
pub fn downloaded(i: &DownloadInfo, r: &Rates) -> u64 {
    r.get(&i.id).map_or(i.downloaded, |p| p.downloaded)
}
/// How far something is, in the colour that goes with it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mood {
    Calm,
    Busy,
    Done,
    Bad,
}
/// What the list shows about one download.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub name: String,
    pub detail: String,
    /// Short word at the right.
    pub badge: String,
    pub mood: Mood,
    /// Thousandths received, when there is a bar to show.
    pub part: Option<u32>,
}
/// `queue` names the queue it waits in.
pub fn row(i: &DownloadInfo, r: &Rates, queue: Option<&str>) -> Row {
    let done = downloaded(i, r);
    let p = r.get(&i.id).filter(|_| is_active(&i.status));
    let mut d: Vec<String> = vec![];
    if let Status::Failed(e) = &i.status {
        d.push(format::sentence(&format::error(e)));
    }
    if i.status == Status::Complete {
        d.push(format::size(i.size.unwrap_or(done)));
    } else {
        match i.size {
            Some(s) if done > 0 => d.push(format!("{} of {}", format::size(done), format::size(s))),
            Some(s) => d.push(format::size(s)),
            None if done > 0 => d.push(format::size(done)),
            None if !matches!(i.status, Status::Failed(_)) => d.push("Size unknown".into()),
            None => {}
        }
    }
    if let Some(p) = p {
        d.extend(Some(format::rate(p.rate)).filter(|s| !s.is_empty()));
        d.extend(p.eta_secs.map(|e| format!("{} left", format::duration(e))));
    } else if let Some(q) = queue.filter(|_| i.status != Status::Complete) {
        d.push(format!("In {q}"));
    }
    if let (Status::Complete, Some(t)) = (&i.status, i.last_try) {
        d.push(format::date(crate::win32::local_time(t)));
    }
    if !i.description.is_empty() {
        d.push(i.description.clone());
    }
    let part = i
        .size
        .filter(|s| *s > 0 && i.status != Status::Complete)
        .filter(|_| done > 0 || is_active(&i.status))
        .map(|s| (done.min(s) as u128 * 1000 / s as u128) as u32);
    let (badge, mood) = match &i.status {
        Status::Complete => ("Done".into(), Mood::Done),
        Status::Failed(_) => ("Failed".into(), Mood::Bad),
        Status::Queued => ("Queued".into(), Mood::Calm),
        Status::Stopped if done == 0 => ("Not started".into(), Mood::Calm),
        Status::Stopped => match part {
            Some(p) => (format!("Paused at {}%", p / 10), Mood::Calm),
            None => ("Paused".into(), Mood::Calm),
        },
        Status::WaitingUser => ("Needs your answer".into(), Mood::Bad),
        Status::Downloading => match part {
            Some(p) => (format!("{}%", p / 10), Mood::Busy),
            None => ("Downloading".into(), Mood::Busy),
        },
        _ => (format::status(i, done), Mood::Busy),
    };
    Row {
        name: i.file_name.clone(),
        detail: d.join("  \u{00b7}  "),
        badge,
        mood,
        part,
    }
}
/// Whether every word typed occurs in the name, address or note.
pub fn matches(i: &DownloadInfo, search: &str) -> bool {
    let hay = format!("{}\n{}\n{}", i.file_name, i.url, i.description).to_lowercase();
    search
        .to_lowercase()
        .split_whitespace()
        .all(|w| hay.contains(w))
}
fn status_rank(i: &DownloadInfo, r: &Rates) -> (u8, u64) {
    let pct = i.size.filter(|s| *s > 0).map_or(0, |s| {
        (downloaded(i, r) as u128 * 1_000_000 / s as u128) as u64
    });
    match i.status {
        Status::Failed(_) => (0, pct),
        Status::Complete => (2, 0),
        _ => (1, pct),
    }
}
fn compare(a: &DownloadInfo, b: &DownloadInfo, r: &Rates, by: SortBy) -> Ordering {
    let text = |a: &str, b: &str| a.to_lowercase().cmp(&b.to_lowercase());
    // Unknown values go after known ones.
    let opt = |a: Option<u64>, b: Option<u64>| a.unwrap_or(u64::MAX).cmp(&b.unwrap_or(u64::MAX));
    let rate = |i: &DownloadInfo| r.get(&i.id).map_or(0, |p| p.rate);
    let eta = |i: &DownloadInfo| r.get(&i.id).and_then(|p| p.eta_secs);
    match by {
        SortBy::Added => a.added.cmp(&b.added),
        SortBy::Name => text(&a.file_name, &b.file_name),
        SortBy::Queue => {
            let k = |i: &DownloadInfo| (i.queue.map_or(u32::MAX, |q| q.0), i.queue_pos);
            k(a).cmp(&k(b))
        }
        SortBy::Size => opt(a.size, b.size),
        SortBy::Status => status_rank(a, r).cmp(&status_rank(b, r)),
        SortBy::TimeLeft => opt(eta(a), eta(b)),
        SortBy::Rate => rate(a).cmp(&rate(b)),
        SortBy::LastTry => a.last_try.cmp(&b.last_try),
        SortBy::Description => text(&a.description, &b.description),
        SortBy::Folder => text(&a.dir.to_string_lossy(), &b.dir.to_string_lossy()),
    }
}
pub fn view(
    d: &Downloads,
    r: &Rates,
    f: Filter,
    search: &str,
    by: SortBy,
    desc: bool,
) -> Vec<DownloadId> {
    let mut v: Vec<&DownloadInfo> = d
        .values()
        .filter(|i| f.accepts(i) && matches(i, search))
        .collect();
    v.sort_by(|a, b| {
        let o = compare(a, b, r, by);
        // The id breaks ties so equal rows never swap places.
        (if desc { o.reverse() } else { o }).then(a.id.cmp(&b.id))
    });
    v.into_iter().map(|i| i.id).collect()
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Caps {
    pub resume: bool,
    pub stop: bool,
    pub delete: bool,
    pub redownload: bool,
    pub refresh: bool,
    pub open: bool,
    pub one: bool,
    pub enqueue: bool,
    pub dequeue: bool,
}
pub fn is_active(s: &Status) -> bool {
    use Status::*;
    matches!(
        s,
        Connecting | Downloading | WaitingRetry { .. } | WaitingUser | Assembling
    )
}
/// Something is being done for it, or will be without the user. `running` = the queues that are.
pub fn is_working(i: &DownloadInfo, running: &[QueueId]) -> bool {
    match i.status {
        Status::WaitingUser => false,
        Status::Queued => i.queue.is_none_or(|q| running.contains(&q)),
        _ => is_active(&i.status),
    }
}
pub fn can_stop(s: &Status) -> bool {
    is_active(s) && *s != Status::Assembling
}
pub fn can_resume(s: &Status) -> bool {
    matches!(s, Status::Stopped | Status::Queued | Status::Failed(_))
}
/// Whether it can go on from another address.
pub fn can_refresh(i: &DownloadInfo) -> bool {
    i.video.is_none() && !matches!(i.status, Status::Complete | Status::Assembling)
}
/// Whether the likely cause is a link that worked only for a while.
pub fn expired(e: &EngineError) -> bool {
    matches!(
        e,
        EngineError::Http {
            status: 400 | 401 | 403 | 404 | 410
        }
    )
}
/// Names of the downloads whose received part is lost for good if they are stopped now.
pub fn lost_by_stopping<'a>(affected: impl Iterator<Item = &'a DownloadInfo>) -> Vec<String> {
    use Status::*;
    affected
        .filter(|i| i.resumable == Some(false))
        .filter(|i| matches!(i.status, Connecting | Downloading | WaitingRetry { .. }))
        .map(|i| i.file_name.clone())
        .collect()
}
/// The warning about them, or None when nothing would be lost.
pub fn loss_warning(names: &[String]) -> Option<String> {
    const MOST: usize = 10;
    if names.is_empty() {
        return None;
    }
    let mut list = names[..names.len().min(MOST)].join("\n");
    if names.len() > MOST {
        list += &format!("\n...and {} more", names.len() - MOST);
    }
    Some(if names.len() == 1 {
        format!(
            "The server cannot continue this download later, so the part already received \
             would be lost:\n\n{list}"
        )
    } else {
        format!(
            "The server cannot continue these downloads later, so the parts already received \
             would be lost:\n\n{list}"
        )
    })
}
/// The question before exiting with `active` downloads running, `lost` of which cannot go on.
pub fn exit_question(active: usize, lost: &[String]) -> String {
    let one = active == 1;
    let head = format!(
        "{active} download{} still running. Exit and stop {}?",
        if one { " is" } else { "s are" },
        if one { "it" } else { "them" },
    );
    let tail = match loss_warning(lost) {
        None if one => "You can continue later from where it stopped.".into(),
        None => "You can continue later from where they stopped.".into(),
        Some(w) if lost.len() >= active => w,
        Some(w) => format!("{w}\n\nYou can continue the others later from where they stopped."),
    };
    format!("{head}\n\n{tail}")
}
pub fn caps(sel: &[&DownloadInfo]) -> Caps {
    let any = |f: &dyn Fn(&DownloadInfo) -> bool| sel.iter().any(|i| f(i));
    let done = |i: &DownloadInfo| i.status == Status::Complete;
    Caps {
        resume: any(&|i| can_resume(&i.status) || i.status == Status::WaitingUser),
        stop: any(&|i| can_stop(&i.status)),
        delete: !sel.is_empty(),
        refresh: sel.len() == 1 && can_refresh(sel[0]),
        redownload: any(&|i| i.status != Status::Assembling),
        open: sel.len() == 1 && done(sel[0]),
        one: sel.len() == 1,
        enqueue: any(&|i| !done(i)),
        dequeue: any(&|i| !done(i) && i.queue.is_some()),
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    pub fn info(id: u64, name: &str, size: Option<u64>, status: Status) -> DownloadInfo {
        DownloadInfo {
            id: DownloadId(id),
            url: format!("http://h.test/{name}"),
            referer: None,
            file_name: name.into(),
            dir: "C:\\d".into(),
            category: Category::General,
            description: String::new(),
            size,
            status,
            resumable: Some(true),
            queue: None,
            queue_pos: 0,
            added: id as i64,
            last_try: None,
            downloaded: 0,
            speed_limit: None,
            video: None,
        }
    }
    fn set() -> Downloads {
        let mut a = info(1, "beta.zip", Some(30), Status::Complete);
        a.category = Category::Compressed;
        let mut b = info(2, "Alpha.mp3", None, Status::Stopped);
        b.queue = Some(QueueId(0));
        b.downloaded = 5;
        let c = info(3, "gamma", Some(10), Status::Failed(EngineError::Timeout));
        [a, b, c].into_iter().map(|i| (i.id, i)).collect()
    }
    fn ids(by: SortBy, desc: bool) -> Vec<u64> {
        view(&set(), &Rates::new(), Filter::default(), "", by, desc)
            .iter()
            .map(|i| i.0)
            .collect()
    }
    #[test]
    fn sorting() {
        assert_eq!(ids(SortBy::Name, false), [2, 1, 3]);
        assert_eq!(ids(SortBy::Name, true), [3, 1, 2]);
        assert_eq!(ids(SortBy::Size, false), [3, 1, 2]);
        assert_eq!(ids(SortBy::Status, false), [3, 2, 1]);
        assert_eq!(ids(SortBy::Queue, false), [2, 1, 3]);
        // Equal keys keep the order of addition both ways.
        assert_eq!(ids(SortBy::Folder, false), [1, 2, 3]);
        assert_eq!(ids(SortBy::Folder, true), [1, 2, 3]);
    }
    #[test]
    fn sorting_live_values() {
        let p = |rate, eta| Progress {
            rate,
            eta_secs: eta,
            ..Default::default()
        };
        let r: Rates = [
            (DownloadId(3), p(9, Some(4))),
            (DownloadId(1), p(5, Some(1))),
        ]
        .into();
        let v = |by, d| view(&set(), &r, Filter::default(), "", by, d)[0].0;
        assert_eq!(v(SortBy::Rate, true), 3);
        assert_eq!(v(SortBy::TimeLeft, false), 1);
    }
    #[test]
    fn filtering() {
        let f = |scope, category| {
            view(
                &set(),
                &Rates::new(),
                Filter { scope, category },
                "",
                SortBy::Added,
                false,
            )
            .len()
        };
        assert_eq!(f(Scope::All, None), 3);
        assert_eq!(f(Scope::Unfinished, None), 2);
        assert_eq!(f(Scope::Finished, Some(Category::Compressed)), 1);
        assert_eq!(f(Scope::Finished, Some(Category::Video)), 0);
        assert_eq!(f(Scope::Queue(QueueId(0)), None), 1);
        assert_eq!(f(Scope::Queue(QueueId(4)), None), 0);
    }
    #[test]
    fn commands() {
        assert_eq!(caps(&[]), Caps::default());
        let d = set();
        let g = |i| &d[&DownloadId(i)];
        let c = caps(&[g(1)]);
        assert!(c.open && !c.resume && !c.stop && c.delete && c.redownload && !c.enqueue);
        let c = caps(&[g(1), g(2)]);
        assert!(!c.open && c.resume && !c.one && c.enqueue && c.dequeue);
        assert!(!can_stop(&Status::Assembling) && can_stop(&Status::WaitingUser));
    }
    #[test]
    fn searching() {
        let find = |s| {
            let (d, r) = (set(), Rates::new());
            view(&d, &r, Filter::default(), s, SortBy::Added, false).len()
        };
        assert_eq!(find(""), 3);
        assert_eq!(find("ALPHA"), 1);
        assert_eq!(find(" zip  beta "), 1);
        assert_eq!(find("h.test"), 3);
        assert_eq!(find("beta gamma"), 0);
    }
    #[test]
    fn rows() {
        let none = Rates::new();
        let mut i = info(1, "a.zip", Some(1000 << 20), Status::Stopped);
        let r = row(&i, &none, Some("Main queue"));
        assert_eq!((r.badge.as_str(), r.part), ("Not started", None));
        assert_eq!(r.detail, "1000.00 MB  \u{00b7}  In Main queue");
        i.downloaded = 999 << 20;
        assert_eq!(row(&i, &none, None).badge, "Paused at 99%");
        i.status = Status::Downloading;
        let p = Progress {
            downloaded: 500 << 20,
            rate: 1 << 20,
            eta_secs: Some(500),
            ..Default::default()
        };
        let r = row(&i, &[(i.id, p)].into(), Some("Main queue"));
        assert_eq!((r.badge.as_str(), r.part), ("50%", Some(500)));
        assert_eq!(
            r.detail,
            "500.00 MB of 1000.00 MB  \u{00b7}  1.00 MB/sec  \u{00b7}  8 min 20 sec left"
        );
        i.status = Status::Complete;
        i.description = "Note".into();
        let r = row(&i, &none, Some("Main queue"));
        assert_eq!((r.part, r.mood), (None, Mood::Done));
        assert_eq!(r.detail, "1000.00 MB  \u{00b7}  Note");
        let i = info(2, "b", None, Status::Failed(EngineError::Timeout));
        let r = row(&i, &none, None);
        assert!(r.mood == Mood::Bad && !r.detail.contains("Size unknown"));
    }
    #[test]
    fn many_rows_sort_quickly() {
        let d: Downloads = (0..5000)
            .map(|n| {
                (
                    DownloadId(n),
                    info(
                        n,
                        &format!("f{}", n * 7919 % 5000),
                        Some(n),
                        Status::Stopped,
                    ),
                )
            })
            .collect();
        let t = std::time::Instant::now();
        assert_eq!(
            view(&d, &Rates::new(), Filter::default(), "", SortBy::Name, true).len(),
            5000
        );
        assert!(t.elapsed().as_millis() < 500);
    }
    #[test]
    fn stopping_warns_only_about_real_losses() {
        let mut a = info(1, "a.bin", Some(9), Status::Downloading);
        let mut b = info(2, "b.bin", Some(9), Status::Connecting);
        let mut c = info(3, "c.bin", Some(9), Status::Downloading);
        let mut d = info(4, "d.bin", Some(9), Status::Stopped);
        a.resumable = Some(false);
        b.resumable = Some(true);
        c.resumable = None;
        d.resumable = Some(false);
        assert_eq!(lost_by_stopping([&a, &b, &c, &d].into_iter()), ["a.bin"]);
        assert_eq!(loss_warning(&[]), None);
        let names: Vec<_> = (0..12).map(|n| format!("f{n}")).collect();
        let t = loss_warning(&names).unwrap();
        assert!(t.contains("f9\n...and 2 more") && !t.contains("f10"));
    }
    #[test]
    fn exit_promises_only_what_is_true() {
        let a = ["a.bin".to_owned()];
        let t = exit_question(1, &a);
        assert!(t.contains("a.bin") && !t.contains("You can continue"));
        let t = exit_question(3, &a);
        assert!(t.contains("a.bin") && t.contains("continue the others later"));
        assert!(exit_question(2, &[]).contains("You can continue later"));
    }
}
