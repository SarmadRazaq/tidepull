//! One connection working on one segment.
use crate::headers::{is_strong_etag, same_etag, ContentRange};
use crate::http::{self, Head, HttpError};
use crate::limiter::acquire;
use crate::splitter::Table;
use crate::state::{proxy_key, site_key, site_name, Env, Shared};
use crate::store::{prune_segments, seg_path};
use crate::util::{disk_err, lock};
use crate::winfs;
use dm_api::{ConnState, Credentials, EngineError, PromptKind};
use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use url::Url;

pub const OVERLAP: u64 = 64;
/// Time from one flush to the next. A new connection starts at one second and doubles up
/// to this, so that even a program that keeps crashing early gets ahead.
const SYNC_EVERY: Duration = Duration::from_secs(5);

#[derive(Debug)]
pub struct Failure {
    pub error: EngineError,
    /// Trying again would not help.
    pub fatal: bool,
    /// Our own disk or system, not the server.
    pub local: bool,
    /// New data arrived on this connection first.
    pub progressed: bool,
    pub retry_after: Option<Duration>,
}

/// How a connection ended.
#[derive(Debug)]
pub enum End {
    Done,
    Cancelled,
    /// 64 bytes of ours differ from the server's. `vouched`: by its validators it is still
    /// the same file, so only this segment is suspect.
    Mismatch {
        seg: u32,
        vouched: bool,
    },
    /// The extra request that compares 64 bytes did not get through.
    CheckFailed(Failure),
    /// Try again at once: the server objected to the Range header.
    WithoutRange,
    Failed(Failure),
    /// With the site that wants the login, see `state::site_key`.
    Ask(PromptKind, Option<String>),
}

/// Something on this PC is in the way.
fn fatal(error: EngineError) -> End {
    End::Failed(Failure {
        error,
        fatal: true,
        local: true,
        progressed: false,
        retry_after: None,
    })
}

/// The server gave an answer that will not get better.
fn hopeless(error: EngineError) -> End {
    End::Failed(Failure {
        error,
        fatal: true,
        local: false,
        progressed: false,
        retry_after: None,
    })
}

fn transient(error: EngineError, progressed: bool) -> End {
    End::Failed(Failure {
        error,
        fatal: false,
        local: false,
        progressed,
        retry_after: None,
    })
}

/// What we asked for and what we already know about the file.
#[derive(Clone, Debug, Default)]
pub struct Asked {
    /// Nothing downloaded yet: the response defines the file.
    pub fresh: bool,
    pub range: Option<(u64, Option<u64>)>,
    pub size: Option<u64>,
    pub etag: Option<String>,
    pub last_modified: Option<String>,
}

#[derive(Debug, PartialEq)]
pub enum Verdict {
    /// Fresh download of this size.
    Begin {
        size: Option<u64>,
        resumable: bool,
    },
    /// The requested bytes of the same file.
    Continue,
    Changed {
        new_size: Option<u64>,
        etag: bool,
        modified: bool,
    },
    /// Whole file sent although a range was requested; nothing suggests it changed.
    RangeIgnored,
    /// Ask again without a Range header.
    WithoutRange,
    Auth(Option<String>),
    Status,
    /// Compressed for the transfer, although we asked for it not to be.
    Encoded,
    Bad(&'static str),
}

/// Interprets a response. Pure, so every odd server can be a unit test.
pub fn judge(a: &Asked, h: &Head) -> Verdict {
    if h.status == 206 && h.multipart {
        return Verdict::Bad("multipart range");
    }
    match h.status {
        401 if h.basic.is_some() => return Verdict::Auth(h.basic.clone().flatten()),
        200 | 203 | 206 | 416 => {}
        _ => return Verdict::Status,
    }
    if h.encoded && h.status != 416 {
        return Verdict::Encoded;
    }
    if a.fresh {
        return match (h.status, h.range) {
            (206, _) if a.range.is_none() => Verdict::Bad("unexpected partial response"),
            (
                206,
                Some(ContentRange::Range {
                    first: 0, total, ..
                }),
            ) => match total {
                Some(t) => Verdict::Begin {
                    size: Some(t),
                    resumable: true,
                },
                None => Verdict::WithoutRange,
            },
            (206, _) => Verdict::Bad("wrong Content-Range"),
            (416, Some(ContentRange::Unsatisfied { total: 0 })) => Verdict::Begin {
                size: Some(0),
                resumable: true,
            },
            (416, _) if a.range.is_some() => Verdict::WithoutRange,
            (416, _) => Verdict::Status,
            _ => Verdict::Begin {
                size: h.length,
                resumable: false,
            },
        };
    }
    let new_size = match (h.status, h.range) {
        (206, Some(ContentRange::Range { total, .. })) => total,
        (416, Some(ContentRange::Unsatisfied { total })) => Some(total),
        (200 | 203, _) => h.length,
        _ => None,
    };
    let both = |x: &Option<String>, y: &Option<String>, same: fn(&str, &str) -> bool| {
        x.as_deref().zip(y.as_deref()).map(|(x, y)| same(x, y))
    };
    let etag = both(&a.etag, &h.etag, same_etag);
    let modified = both(&a.last_modified, &h.last_modified, |x, y| {
        httpdate::parse_http_date(x).ok() == httpdate::parse_http_date(y).ok()
    });
    let resized = a.size.zip(new_size).is_some_and(|(x, y)| x != y);
    // An equal ETag outweighs a differing date (mirrors often disagree on dates).
    let modified_changed = modified == Some(false) && etag != Some(true);
    if resized || etag == Some(false) || modified_changed {
        return Verdict::Changed {
            new_size,
            etag: etag == Some(false),
            modified: modified_changed,
        };
    }
    match (h.status, h.range) {
        (206, Some(ContentRange::Range { first, last, total })) => {
            let (from, to) = a.range.unwrap_or((0, None));
            if first != from || to.is_some_and(|t| last > t) || total.is_none() {
                Verdict::Bad("wrong Content-Range")
            } else {
                Verdict::Continue
            }
        }
        (206, _) => Verdict::Bad("missing Content-Range"),
        (416, _) => Verdict::Bad("range refused"),
        _ => Verdict::RangeIgnored,
    }
}

/// Does the response carry the validator we know, unchanged? One that is missing now does
/// not count, and a weak ETag never promises equal bytes.
pub fn vouched(a: &Asked, h: &Head) -> bool {
    match &a.etag {
        Some(e) if is_strong_etag(e) => h.etag.as_ref() == Some(e),
        _ => a
            .last_modified
            .as_deref()
            .zip(h.last_modified.as_deref())
            .is_some_and(|(x, y)| {
                let (x, y) = (httpdate::parse_http_date(x), httpdate::parse_http_date(y));
                x.is_ok() && x.ok() == y.ok()
            }),
    }
}

/// What a response means that gives us no data.
fn unusable(v: Verdict, asked: &Asked, r: &http::Response) -> End {
    match v {
        Verdict::Changed {
            new_size,
            etag,
            modified,
        } => End::Ask(
            PromptKind::RemoteChanged {
                old_size: asked.size,
                new_size,
                etag_changed: etag,
                modified_changed: modified,
            },
            None,
        ),
        // Over a connection that lost its encryption on the way nothing would be sent.
        Verdict::Auth(_) if r.downgraded => hopeless(EngineError::AuthRequired),
        Verdict::Auth(realm) => End::Ask(
            PromptKind::AuthRequired {
                host: site_name(&r.url),
                realm,
                proxy: false,
            },
            Some(site_key(&r.url)),
        ),
        Verdict::Status => {
            let s = r.head.status;
            End::Failed(Failure {
                error: if s == 401 {
                    EngineError::AuthRequired
                } else {
                    EngineError::Http { status: s }
                },
                fatal: !http::retryable_status(s),
                local: false,
                progressed: false,
                retry_after: r.head.retry_after,
            })
        }
        Verdict::Encoded => hopeless(EngineError::Protocol("unexpected Content-Encoding".into())),
        Verdict::Bad(m) => transient(EngineError::Protocol(m.into()), false),
        _ => transient(EngineError::Protocol("unexpected response".into()), false),
    }
}

/// Everything about a request that stays the same for one connection.
struct Link<'a> {
    agent: &'a ureq::Agent,
    url: &'a Url,
    browser: &'a http::Browser,
    referer: Option<&'a str>,
    own: Option<&'a Credentials>,
    saved: &'a dyn Fn(&Url) -> Option<Credentials>,
    proxy: Option<&'a http::ProxyConf>,
}

pub struct Job {
    pub shared: Arc<Shared>,
    pub env: Arc<Env>,
    pub token: u64,
    pub number: u8,
    pub seg: u32,
    pub fresh: bool,
    /// Compare 64 bytes before asking for data, not while the response waits.
    pub check_first: bool,
    pub cancel: Arc<AtomicBool>,
}

impl Job {
    fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Acquire)
    }

    fn set_state(&self, s: ConnState) {
        if let Some(c) = lock(&self.shared.core).conn(self.token) {
            c.state = s;
        }
    }

    pub fn run(&self) -> End {
        let end = self.connect();
        let mut core = lock(&self.shared.core);
        if let Some(c) = core.conn(self.token) {
            c.file_open = false;
        }
        if self.cancelled() {
            End::Cancelled
        } else {
            end
        }
    }

    fn connect(&self) -> End {
        let mut proxy = self.env.proxy();
        if let Some(p) = &mut proxy {
            let typed = lock(&self.shared.core).trial(&proxy_key(p));
            p.credentials = typed.or(p.credentials.take());
        }
        let agent =
            match http::make_agent(proxy.as_ref(), self.env.read_timeout(), self.cancel.clone()) {
                Ok(a) => a,
                Err(e) => return fatal(e),
            };
        let (url, referer, browser, own, asked, overlap) = {
            let mut core = lock(&self.shared.core);
            let Some(seg) = core.table.get(self.seg).cloned() else {
                return End::Cancelled;
            };
            let have = seg.done();
            if have < OVERLAP {
                core.table.reset(self.seg);
            }
            let overlap = if have < OVERLAP { 0 } else { OVERLAP };
            let from = if overlap > 0 {
                seg.pos - overlap
            } else {
                seg.start
            };
            let r = &core.rec;
            let range = if self.fresh {
                (!r.no_range).then_some((0, None))
            } else {
                Some((from, seg.end.map(|e| e.saturating_sub(1))))
            };
            let asked = Asked {
                fresh: self.fresh,
                range,
                size: core.table.size(),
                etag: r.etag.clone(),
                last_modified: r.last_modified.clone(),
            };
            let url = match http::parse_url(&r.url) {
                Ok((u, _)) => u,
                Err(e) => return fatal(e),
            };
            (
                url,
                r.referer.clone(),
                core.browser.clone(),
                core.credentials.clone(),
                asked,
                overlap,
            )
        };
        if self.cancelled() {
            return End::Cancelled;
        }
        let saved = |u: &Url| {
            let typed = lock(&self.shared.core).trial(&site_key(u));
            typed.or_else(|| self.env.saved(u))
        };
        let link = Link {
            agent: &agent,
            url: &url,
            referer: referer.as_deref(),
            browser: &browser,
            own: own.as_ref(),
            saved: &saved,
            proxy: proxy.as_ref(),
        };
        // New territory next to data we already have: is it still the same file?
        let new_ground = !self.fresh && overlap == 0;
        let mut checked = false;
        if new_ground && self.check_first {
            if let Err(e) = self.check(&link, &asked) {
                return e;
            }
            checked = true;
        }
        let mut if_range = if self.fresh {
            None
        } else {
            asked
                .etag
                .clone()
                .filter(|e| is_strong_etag(e))
                .or_else(|| asked.last_modified.clone())
        };
        let resp = loop {
            let r = match self.send(&link, asked.range, if_range.as_deref()) {
                Ok(r) => r,
                Err(e) => return e,
            };
            match judge(&asked, &r.head) {
                Verdict::Begin { size, resumable } => match self.begin(&r.head, size, resumable) {
                    Ok(true) => break r,
                    Ok(false) => return End::Done,
                    Err(e) => return e,
                },
                Verdict::Continue => break r,
                Verdict::RangeIgnored if if_range.is_some() => {
                    if !vouched(&asked, &r.head) {
                        // The answer to If-Range is: not the file you know.
                        let etag = asked.etag.as_deref().is_some_and(is_strong_etag);
                        return End::Ask(
                            PromptKind::RemoteChanged {
                                old_size: asked.size,
                                new_size: r.head.length,
                                etag_changed: etag,
                                modified_changed: !etag,
                            },
                            None,
                        );
                    }
                    // The same file by its own account: only our If-Range confused it.
                    if_range = None;
                }
                Verdict::RangeIgnored => return End::Ask(PromptKind::CannotResume, None),
                Verdict::WithoutRange => {
                    lock(&self.shared.core).rec.no_range = true;
                    return End::WithoutRange;
                }
                v => return unusable(v, &asked, &r),
            }
        };
        let vouched = vouched(&asked, &resp.head);
        if new_ground && !vouched && !checked {
            // With the response already open, a change before it was sent is noticed too.
            if let Err(e) = self.check(&link, &asked) {
                return e;
            }
        }
        if new_ground {
            self.settle(&resp.head);
        }
        self.receive(resp.body, &resp.head, overlap, vouched)
    }

    fn send(
        &self,
        link: &Link,
        range: Option<(u64, Option<u64>)>,
        if_range: Option<&str>,
    ) -> Result<http::Response, End> {
        let r = http::send(
            link.agent,
            &http::Request {
                url: link.url,
                referer: link.referer,
                browser: link.browser,
                range,
                if_range,
                own: link.own,
                saved: link.saved,
            },
        );
        if self.cancelled() {
            return Err(End::Cancelled);
        }
        if let Ok(r) = &r {
            let mut core = lock(&self.shared.core);
            // Every site is reached through a tunnel, which the proxy opens with a 2xx.
            if let Some((p, c)) = link.proxy.and_then(|p| Some((p, p.credentials.as_ref()?))) {
                core.accept(&proxy_key(p), c);
            }
            if (200..300).contains(&r.head.status) {
                if let Some(c) = &r.login {
                    core.accept(&site_key(&r.url), c);
                }
                // A redirect may as well lead to a login page, so it does not count as
                // accepted. This download goes on with the login all the same.
                for (u, c) in &r.passed {
                    core.adopt(&site_key(u), c);
                }
            }
        }
        r.map_err(|e| match e {
            HttpError::Transient(e) => transient(e, false),
            HttpError::Fatal(e) => hopeless(e),
            HttpError::ProxyAuth => End::Ask(
                PromptKind::AuthRequired {
                    host: link.proxy.map(|p| p.host.clone()).unwrap_or_default(),
                    realm: None,
                    proxy: true,
                },
                link.proxy.map(proxy_key),
            ),
        })
    }

    /// Compares 64 bytes we have with the server's. For servers without validators this
    /// is the only sign of a changed file, so a change that leaves these bytes alone
    /// goes unnoticed. So does one that happens between a check sent *before* the data
    /// request (`check_first`, for servers that allow a single connection) and that request.
    fn check(&self, link: &Link, known: &Asked) -> Result<(), End> {
        self.set_state(ConnState::Verifying);
        let failed = |e: End| match e {
            End::Failed(f) => End::CheckFailed(f),
            e => e,
        };
        let Some((at, ours)) = self.sample() else {
            return Err(transient(
                EngineError::Protocol("nothing to compare yet".into()),
                false,
            ));
        };
        let asked = Asked {
            range: Some((at, Some(at + OVERLAP - 1))),
            ..known.clone()
        };
        let mut r = self.send(link, asked.range, None).map_err(failed)?;
        match judge(&asked, &r.head) {
            Verdict::Continue => {}
            v => return Err(failed(unusable(v, &asked, &r))),
        }
        let mut theirs = [0u8; OVERLAP as usize];
        r.body
            .read_exact(&mut theirs)
            .map_err(|e| failed(transient(http::body_error(e), false)))?;
        if ours != theirs {
            return Err(End::Mismatch {
                seg: self.seg,
                vouched: false,
            });
        }
        Ok(())
    }

    /// The last 64 bytes on disk of the segment with the most data, and their position.
    fn sample(&self) -> Option<(u64, [u8; OVERLAP as usize])> {
        let mut found: Vec<(u64, u64, PathBuf, u64)> = {
            let core = lock(&self.shared.core);
            let joined = core.rec.assembly.as_ref();
            let segs = core.table.segs().iter().enumerate();
            segs.map(|(i, s)| match joined {
                Some(a) if i < a.done_segs => (s.done(), s.start, a.part.clone(), s.start),
                _ => (s.done(), s.start, seg_path(&self.shared.folder, s.id), 0),
            })
            .collect()
        };
        found.sort_by_key(|(done, ..)| std::cmp::Reverse(*done));
        found.into_iter().find_map(|(done, start, path, base)| {
            let mut f = File::open(path).ok()?;
            // Bytes are counted just before they are written.
            let have = done.min(f.metadata().ok()?.len().checked_sub(base)?);
            let off = have.checked_sub(OVERLAP)?;
            f.seek(SeekFrom::Start(base + off)).ok()?;
            let mut b = [0u8; OVERLAP as usize];
            f.read_exact(&mut b).ok()?;
            Some((start + off, b))
        })
    }

    /// First response of a new file: note what it is. `Ok(false)` if it is empty.
    fn begin(&self, h: &Head, size: Option<u64>, resumable: bool) -> Result<bool, End> {
        if let (Some(need), Some(free)) = (size, winfs::free_space(&self.shared.folder)) {
            if need > free {
                return Err(fatal(EngineError::DiskFull));
            }
        }
        prune_segments(&self.shared.folder, &|_| false).map_err(|e| fatal(disk_err(&e)))?;
        {
            let mut core = lock(&self.shared.core);
            if !core.table.owns(self.seg, self.token) || self.cancelled() {
                return Err(End::Cancelled);
            }
            let mut t = Table::new(size);
            t.assign(self.token);
            core.table = t;
            core.rec.resumable = Some(resumable);
            core.rec.refreshed = false;
            core.rec.etag = h.etag.clone();
            core.rec.last_modified = h.last_modified.clone();
        }
        self.shared.save().map_err(fatal)?;
        Ok(size != Some(0))
    }

    /// Data from a replaced address has proved to be the same file: from now on this
    /// server's own marks tell whether it changes.
    fn settle(&self, h: &Head) {
        let mut core = lock(&self.shared.core);
        if core.rec.refreshed && !self.cancelled() {
            core.rec.refreshed = false;
            core.rec.etag = h.etag.clone();
            core.rec.last_modified = h.last_modified.clone();
            core.unsaved = true;
        }
    }

    fn receive(
        &self,
        mut body: Box<dyn Read + Send>,
        head: &Head,
        overlap: u64,
        vouched: bool,
    ) -> End {
        let seg = if self.fresh { 0 } else { self.seg };
        let path = seg_path(&self.shared.folder, seg);
        let mismatch = End::Mismatch { seg, vouched };
        let have = {
            let mut core = lock(&self.shared.core);
            if !core.table.owns(seg, self.token) || self.cancelled() {
                return End::Cancelled;
            }
            if !self.fresh {
                core.rec.resumable = Some(true);
            }
            let have = core.table.get(seg).map_or(0, |s| s.done());
            if let Some(c) = core.conn(self.token) {
                c.file_open = true;
                c.state = if overlap > 0 {
                    ConnState::Verifying
                } else {
                    ConnState::Receiving
                };
            }
            have
        };
        let opened = OpenOptions::new()
            .read(true)
            .write(true)
            .create(have == 0)
            .truncate(have == 0)
            .open(&path);
        let mut file = match opened {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return mismatch,
            Err(e) => return fatal(disk_err(&e)),
        };
        if overlap > 0 {
            let mut theirs = [0u8; OVERLAP as usize];
            if let Err(e) = body.read_exact(&mut theirs) {
                return transient(http::body_error(e), false);
            }
            let mut ours = [0u8; OVERLAP as usize];
            let same = file
                .seek(SeekFrom::Start(have - overlap))
                .and_then(|_| file.read_exact(&mut ours));
            // A file shorter than recorded was tampered with: same cure as a mismatch.
            if same.is_err() || ours != theirs {
                return mismatch;
            }
            self.settle(head);
            self.set_state(ConnState::Receiving);
        }
        if let Err(e) = file
            .set_len(have)
            .and_then(|_| file.seek(SeekFrom::Start(have)))
        {
            return fatal(disk_err(&e));
        }
        let mut written = have;
        let end = self.copy(&mut *body, &mut file, seg, &mut written);
        if written > have {
            self.sync(&file, seg, written);
        }
        end
    }

    fn sync(&self, file: &File, seg: u32, len: u64) {
        if file.sync_data().is_ok() {
            let mut core = lock(&self.shared.core);
            core.table.set_synced(seg, self.token, len);
            core.unsaved = true;
        }
    }

    fn copy(&self, body: &mut dyn Read, file: &mut File, seg: u32, written: &mut u64) -> End {
        let first = *written;
        let limiters = [&self.env.global, &self.shared.limiter];
        let mut buf = vec![0u8; 64 * 1024];
        let mut synced_at = Instant::now();
        let mut pause = Duration::from_secs(1);
        loop {
            let Some(want) = acquire(&limiters, buf.len() as u64, &|| self.cancelled()) else {
                return End::Cancelled;
            };
            let got = loop {
                match body.read(&mut buf[..want as usize]) {
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                    r => break r,
                }
            };
            let n = *got.as_ref().unwrap_or(&0) as u64;
            limiters.iter().for_each(|l| l.refund(want - n));
            if self.cancelled() {
                return End::Cancelled;
            }
            let progressed = *written > first;
            match got {
                Err(e) => return transient(http::body_error(e), progressed),
                Ok(0) => {
                    // A clean end is only believable when the length was unknown.
                    let mut core = lock(&self.shared.core);
                    return match core.table.finish_open(seg, self.token) {
                        Some(_) => End::Done,
                        None => transient(EngineError::Disconnected, progressed),
                    };
                }
                Ok(_) => {}
            }
            let claimed = {
                let mut core = lock(&self.shared.core);
                let Some(k) = core.table.claim(seg, self.token, n) else {
                    return End::Cancelled;
                };
                core.received += k;
                *core.by_number.entry(self.number).or_insert(0) += k;
                k
            };
            if let Err(e) = file.write_all(&buf[..claimed as usize]) {
                lock(&self.shared.core)
                    .table
                    .unclaim(seg, self.token, claimed);
                let _ = file.set_len(*written);
                return fatal(disk_err(&e));
            }
            *written += claimed;
            let finished = lock(&self.shared.core)
                .table
                .get(seg)
                .is_none_or(|s| s.finished());
            if finished {
                return End::Done;
            }
            if synced_at.elapsed() >= pause {
                self.sync(file, seg, *written);
                synced_at = Instant::now();
                pause = (pause * 2).min(SYNC_EVERY);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asked() -> Asked {
        Asked {
            fresh: false,
            range: Some((100, Some(999))),
            size: Some(1000),
            etag: Some("\"a\"".into()),
            last_modified: Some("Tue, 22 Dec 2026 10:00:00 GMT".into()),
        }
    }
    fn head(status: u16, range: &str) -> Head {
        Head {
            status,
            range: crate::headers::parse_content_range(range),
            ..Head::default()
        }
    }

    #[test]
    fn partial_responses() {
        let j = |r: &str| judge(&asked(), &head(206, r));
        assert_eq!(j("bytes 100-999/1000"), Verdict::Continue);
        assert_eq!(j("bytes 100-500/1000"), Verdict::Continue);
        for bad in [
            "bytes 99-999/1000",
            "bytes 101-999/1000",
            "bytes 100-999/*",
            "junk",
        ] {
            assert!(matches!(j(bad), Verdict::Bad(_)), "{bad}");
        }
        assert!(matches!(
            j("bytes 100-999/2000"),
            Verdict::Changed {
                new_size: Some(2000),
                ..
            }
        ));
        let mut h = head(206, "bytes 100-999/1000");
        h.multipart = true;
        assert!(matches!(judge(&asked(), &h), Verdict::Bad(_)));
        let mut a = asked();
        a.range = Some((100, Some(500)));
        assert!(matches!(
            judge(&a, &head(206, "bytes 100-999/1000")),
            Verdict::Bad(_)
        ));
    }

    #[test]
    fn changed_or_ignored() {
        let mut h = Head {
            status: 200,
            length: Some(1000),
            etag: Some("W/\"a\"".into()),
            last_modified: Some("Tue, 22 Dec 2026 11:00:00 GMT".into()),
            ..Head::default()
        };
        assert_eq!(judge(&asked(), &h), Verdict::RangeIgnored);
        h.etag = None;
        assert_eq!(
            judge(&asked(), &h),
            Verdict::Changed {
                new_size: Some(1000),
                etag: false,
                modified: true
            }
        );
        h.last_modified = None;
        assert_eq!(judge(&asked(), &h), Verdict::RangeIgnored);
        h.etag = Some("\"b\"".into());
        assert!(matches!(
            judge(&asked(), &h),
            Verdict::Changed { etag: true, .. }
        ));
        // A 206 that ignored If-Range is caught as well.
        let mut h = head(206, "bytes 100-999/1000");
        h.etag = Some("\"b\"".into());
        assert!(matches!(
            judge(&asked(), &h),
            Verdict::Changed { etag: true, .. }
        ));
        assert!(matches!(
            judge(&asked(), &head(416, "bytes */50")),
            Verdict::Changed {
                new_size: Some(50),
                ..
            }
        ));
        assert!(matches!(judge(&asked(), &head(416, "")), Verdict::Bad(_)));
    }

    #[test]
    fn who_vouches_for_the_file() {
        let h = |etag: &str, date: &str| Head {
            etag: Some(etag.to_string()).filter(|s| !s.is_empty()),
            last_modified: Some(date.to_string()).filter(|s| !s.is_empty()),
            ..Head::default()
        };
        let same = "Tue, 22 Dec 2026 10:00:00 GMT";
        let mut a = asked();
        assert!(vouched(&a, &h("\"a\"", "")));
        // Gone, weak or different.
        for x in [h("", same), h("W/\"a\"", same), h("\"b\"", same), h("", "")] {
            assert!(!vouched(&a, &x), "{x:?}");
        }
        a.etag = Some("W/\"a\"".into());
        assert!(vouched(&a, &h("W/\"a\"", same)));
        assert!(!vouched(&a, &h("W/\"a\"", "")));
        a.etag = None;
        a.last_modified = None;
        assert!(!vouched(&a, &h("\"a\"", same)));
        let mut x = head(200, "");
        x.encoded = true;
        assert_eq!(judge(&a, &x), Verdict::Encoded);
    }

    #[test]
    fn fresh_responses() {
        let a = Asked {
            fresh: true,
            range: Some((0, None)),
            ..Asked::default()
        };
        let begin = |size, resumable| Verdict::Begin { size, resumable };
        assert_eq!(judge(&a, &head(206, "bytes 0-9/10")), begin(Some(10), true));
        assert_eq!(judge(&a, &head(206, "bytes 0-9/*")), Verdict::WithoutRange);
        assert!(matches!(
            judge(&a, &head(206, "bytes 5-9/10")),
            Verdict::Bad(_)
        ));
        assert_eq!(judge(&a, &head(200, "")), begin(None, false));
        assert_eq!(judge(&a, &head(416, "bytes */0")), begin(Some(0), true));
        assert_eq!(judge(&a, &head(416, "")), Verdict::WithoutRange);
        for s in [204, 304, 404, 500] {
            assert_eq!(judge(&a, &head(s, "")), Verdict::Status);
        }
        let mut h = head(401, "");
        assert_eq!(judge(&a, &h), Verdict::Status);
        h.basic = Some(Some("r".into()));
        assert_eq!(judge(&a, &h), Verdict::Auth(Some("r".into())));
    }
}
