//! Small HTTP server that misbehaves on request. Listens on 127.0.0.1 only.
//! For tests and hand testing; not for real use.
use std::collections::{HashMap, VecDeque};
use std::io::{self, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// Fills `buf` with the test content of `seed` starting at `offset`.
pub fn fill(seed: u64, offset: u64, buf: &mut [u8]) {
    let mut at = offset;
    let mut i = 0;
    while i < buf.len() {
        let mut z = seed
            .wrapping_add((at / 8).wrapping_mul(0x9E37_79B9_7F4A_7C15))
            .wrapping_add(0x9E37_79B9_7F4A_7C15);
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        let word = (z ^ (z >> 31)).to_le_bytes();
        let skip = (at % 8) as usize;
        let n = (8 - skip).min(buf.len() - i);
        buf[i..i + n].copy_from_slice(&word[skip..skip + n]);
        i += n;
        at += n as u64;
    }
}

/// The whole test content.
pub fn content(seed: u64, size: u64) -> Vec<u8> {
    let mut v = vec![0; size as usize];
    fill(seed, 0, &mut v);
    v
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Length {
    /// Content-Length.
    Known,
    /// Transfer-Encoding: chunked.
    Chunked,
    /// Neither: the end of the connection ends the body.
    Close,
}

/// How one path behaves.
#[derive(Clone, Debug)]
pub struct Resource {
    pub size: u64,
    pub seed: u64,
    pub etag: Option<String>,
    pub last_modified: Option<String>,
    /// Honour Range.
    pub ranges: bool,
    /// Honour If-Range.
    pub if_range: bool,
    pub length: Length,
    /// Bytes per second for each connection.
    pub throttle: Option<u64>,
    /// Raw Content-Disposition value.
    pub disposition: Option<Vec<u8>>,
    /// Cut the connection after this many body bytes, this many times.
    pub drop_after: Option<(u64, u32)>,
    /// Send nothing more after this many body bytes, but keep the connection open.
    pub stall_after: Option<u64>,
    /// Basic credentials.
    pub auth: Option<(String, String)>,
    /// Answer 401 without offering Basic.
    pub digest_only: bool,
    /// 403 unless the Cookie header has this pair.
    pub cookie: Option<String>,
    /// 403 unless the User-Agent starts like this.
    pub user_agent: Option<String>,
    /// 403 unless the Referer starts like this.
    pub referer: Option<String>,
    /// Raw Set-Cookie value.
    pub set_cookie: Option<String>,
    /// Answer 405 to anything else.
    pub method: Option<&'static str>,
    /// These bytes instead of generated ones; `size` must agree.
    pub bytes: Option<Arc<Vec<u8>>>,
    pub redirect: Option<(u16, String)>,
    /// Damage the first bytes of this many responses that start beyond byte 0.
    pub corrupt: u32,
    /// Send a Content-Range that is off by one, this many times.
    pub wrong_range: u32,
    /// Send bytes from one position later than asked and say so, this many times.
    pub wrong_start: u32,
    /// Content-Encoding to claim; the bytes stay as they are.
    pub encoding: Option<String>,
    pub content_type: Option<String>,
    /// Refuse every request that has a Range header with 416.
    pub refuse_ranges: bool,
    /// Error statuses (with Retry-After) to send first.
    pub errors: VecDeque<(u16, Option<u32>)>,
    /// Above this many connections at once: this status and Retry-After.
    pub max_connections: Option<(usize, u16, Option<u32>)>,
}

impl Resource {
    pub fn new(size: u64, seed: u64) -> Self {
        Resource {
            size,
            seed,
            etag: Some(format!("\"{seed:x}-{size:x}\"")),
            last_modified: Some("Tue, 01 Dec 2026 12:00:00 GMT".into()),
            ranges: true,
            if_range: true,
            length: Length::Known,
            throttle: None,
            disposition: None,
            drop_after: None,
            stall_after: None,
            auth: None,
            digest_only: false,
            cookie: None,
            user_agent: None,
            referer: None,
            set_cookie: None,
            method: None,
            bytes: None,
            redirect: None,
            corrupt: 0,
            wrong_range: 0,
            wrong_start: 0,
            encoding: None,
            content_type: None,
            refuse_ranges: false,
            errors: VecDeque::new(),
            max_connections: None,
        }
    }
    pub fn redirect(status: u16, to: impl Into<String>) -> Self {
        Resource {
            redirect: Some((status, to.into())),
            ..Resource::new(0, 0)
        }
    }
}

#[derive(Clone, Debug)]
pub struct Logged {
    pub at: Instant,
    pub method: String,
    pub path: String,
    pub range: Option<String>,
    pub if_range: Option<String>,
    pub referer: Option<String>,
    pub authorization: Option<String>,
    pub cookie: Option<String>,
    pub user_agent: Option<String>,
}

#[derive(Default)]
struct Shared {
    port: AtomicU64,
    stop: AtomicBool,
    resources: Mutex<HashMap<String, Resource>>,
    log: Mutex<Vec<Logged>>,
    active: Mutex<HashMap<String, usize>>,
    peak: AtomicUsize,
    /// `Some(None)`: a proxy for everyone; `Some(Some(..))`: with credentials.
    proxy: Mutex<Option<Option<(String, String)>>>,
    generation: AtomicU64,
}

pub struct TestServer {
    shared: Arc<Shared>,
    addr: SocketAddr,
    thread: Option<std::thread::JoinHandle<()>>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

impl TestServer {
    pub fn start() -> io::Result<Self> {
        Self::on_port(0)
    }

    /// Port 0 picks a free one.
    pub fn on_port(port: u16) -> io::Result<Self> {
        let listener = TcpListener::bind(("127.0.0.1", port))?;
        let addr = listener.local_addr()?;
        let shared = Arc::new(Shared::default());
        shared.port.store(addr.port() as u64, Ordering::Relaxed);
        let s = shared.clone();
        let thread = std::thread::spawn(move || {
            for c in listener.incoming() {
                if s.stop.load(Ordering::Acquire) {
                    break;
                }
                let Ok(c) = c else { continue };
                let s = s.clone();
                std::thread::spawn(move || {
                    let _ = serve(&s, c);
                });
            }
        });
        Ok(TestServer {
            shared,
            addr,
            thread: Some(thread),
        })
    }

    pub fn port(&self) -> u16 {
        self.addr.port()
    }
    pub fn base(&self) -> String {
        format!("http://{}", self.addr)
    }
    pub fn url(&self, path: &str) -> String {
        format!("http://{}{path}", self.addr)
    }
    pub fn set(&self, path: &str, r: Resource) {
        lock(&self.shared.resources).insert(path.into(), r);
    }
    pub fn edit(&self, path: &str, f: impl FnOnce(&mut Resource)) {
        if let Some(r) = lock(&self.shared.resources).get_mut(path) {
            f(r);
        }
    }
    pub fn log(&self) -> Vec<Logged> {
        lock(&self.shared.log).clone()
    }
    pub fn clear_log(&self) {
        lock(&self.shared.log).clear();
        self.shared.peak.store(0, Ordering::Relaxed);
    }
    /// Most connections to one path that were receiving a body at the same time.
    pub fn peak(&self) -> usize {
        self.shared.peak.load(Ordering::Relaxed)
    }
    /// Also act as a CONNECT proxy (to this PC only).
    pub fn enable_proxy(&self, credentials: Option<(String, String)>) {
        *lock(&self.shared.proxy) = Some(credentials);
    }
}

impl Drop for TestServer {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Release);
        // Wakes the accept call.
        let _ = TcpStream::connect(self.addr);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

struct Req {
    method: String,
    target: String,
    headers: Vec<(String, String)>,
}
impl Req {
    fn get(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

fn read_request(c: &mut TcpStream) -> io::Result<Option<Req>> {
    let mut head = Vec::new();
    let mut b = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        if c.read(&mut b)? == 0 || head.len() > 65_536 {
            return Ok(None);
        }
        head.push(b[0]);
    }
    let text = String::from_utf8_lossy(&head);
    let mut lines = text.split("\r\n");
    let mut first = lines.next().unwrap_or("").split(' ');
    let (Some(m), Some(t)) = (first.next(), first.next()) else {
        return Ok(None);
    };
    Ok(Some(Req {
        method: m.into(),
        target: t.into(),
        headers: lines
            .filter_map(|l| l.split_once(':'))
            .map(|(k, v)| (k.trim().into(), v.trim().into()))
            .collect(),
    }))
}

fn base64(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for c in data.chunks(3) {
        let n = (c[0] as u32) << 16
            | (*c.get(1).unwrap_or(&0) as u32) << 8
            | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            out.push(match i <= c.len() {
                true => T[(n >> (18 - 6 * i)) as usize & 63] as char,
                false => '=',
            });
        }
    }
    out
}

fn basic(u: &str, p: &str) -> String {
    format!("Basic {}", base64(format!("{u}:{p}").as_bytes()))
}

fn serve(s: &Shared, mut c: TcpStream) -> io::Result<()> {
    c.set_nodelay(true)?;
    c.set_read_timeout(Some(Duration::from_secs(30)))?;
    c.set_write_timeout(Some(Duration::from_secs(60)))?;
    let Some(r) = read_request(&mut c)? else {
        return Ok(());
    };
    let is_connect = r.method == "CONNECT";
    lock(&s.log).push(Logged {
        at: Instant::now(),
        method: r.method.clone(),
        path: r.target.clone(),
        range: r.get("range").map(Into::into),
        if_range: r.get("if-range").map(Into::into),
        referer: r.get("referer").map(Into::into),
        cookie: r.get("cookie").map(Into::into),
        user_agent: r.get("user-agent").map(Into::into),
        authorization: r
            .get(if is_connect {
                "proxy-authorization"
            } else {
                "authorization"
            })
            .map(Into::into),
    });
    if is_connect {
        return tunnel(s, c, &r);
    }
    respond(s, &mut c, &r)?;
    // Let the client read everything before the connection goes away.
    let _ = c.shutdown(Shutdown::Write);
    c.set_read_timeout(Some(Duration::from_millis(500)))?;
    let mut sink = [0u8; 1024];
    while c.read(&mut sink).is_ok_and(|n| n > 0) {}
    Ok(())
}

fn tunnel(s: &Shared, mut c: TcpStream, r: &Req) -> io::Result<()> {
    let conf = lock(&s.proxy).clone();
    let refuse = |c: &mut TcpStream, line: &str| {
        write!(
            c,
            "HTTP/1.1 {line}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        )
    };
    let Some(conf) = conf else {
        return refuse(&mut c, "405 Method Not Allowed");
    };
    if let Some((u, p)) = conf {
        if r.get("proxy-authorization") != Some(&*basic(&u, &p)) {
            return refuse(
                &mut c,
                "407 Proxy Authentication Required\r\nProxy-Authenticate: Basic realm=\"proxy\"",
            );
        }
    }
    let port = match r.target.rsplit_once(':') {
        Some(("127.0.0.1" | "localhost", p)) => p.parse::<u16>().ok(),
        _ => None,
    };
    let Some(port) = port else {
        return refuse(&mut c, "403 Forbidden");
    };
    let up = TcpStream::connect(("127.0.0.1", port))?;
    write!(c, "HTTP/1.1 200 Connection established\r\n\r\n")?;
    c.set_read_timeout(None)?;
    let (mut c2, mut up2) = (c.try_clone()?, up.try_clone()?);
    let back = std::thread::spawn(move || {
        let _ = io::copy(&mut up2, &mut c2);
        let _ = c2.shutdown(Shutdown::Both);
    });
    let mut up = up;
    let _ = io::copy(&mut c, &mut up);
    let _ = up.shutdown(Shutdown::Both);
    let _ = back.join();
    Ok(())
}

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        206 => "Partial Content",
        301 => "Moved Permanently",
        302 => "Found",
        401 => "Unauthorized",
        403 => "Forbidden",
        405 => "Method Not Allowed",
        404 => "Not Found",
        416 => "Range Not Satisfiable",
        429 => "Too Many Requests",
        503 => "Service Unavailable",
        _ => "Status",
    }
}

fn simple(c: &mut TcpStream, status: u16, extra: &str, body: &str) -> io::Result<()> {
    write!(
        c,
        "HTTP/1.1 {status} {}\r\n{extra}Content-Type: text/plain; charset=utf-8\r\n\
         Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        reason(status),
        body.len()
    )
}

fn starts(v: &str, want: Option<&str>) -> bool {
    want.is_none_or(|w| v.starts_with(w))
}

fn html(c: &mut TcpStream, body: &str) -> io::Result<()> {
    write!(
        c,
        "HTTP/1.1 200 OK\r\nSet-Cookie: session=ok; Path=/; HttpOnly\r\nCache-Control: no-store\r\n\
         Referrer-Policy: no-referrer-when-downgrade\r\nContent-Type: text/html; charset=utf-8\r\n\
         Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
}

/// `bytes=a-b`, `bytes=a-`, `bytes=-n` as first and exclusive end.
fn parse_range(v: &str, size: u64) -> Option<Result<(u64, u64), ()>> {
    let v = v.strip_prefix("bytes=")?;
    if v.contains(',') {
        return None;
    }
    let (a, b) = v.split_once('-')?;
    let r = match (a.parse::<u64>().ok(), b.parse::<u64>().ok()) {
        (Some(a), b) if b.is_some() || v.ends_with('-') => {
            (a, b.map_or(size, |b| b.saturating_add(1).min(size)))
        }
        (None, Some(n)) if a.is_empty() => (size.saturating_sub(n), size),
        _ => return None,
    };
    Some(if r.0 < r.1 { Ok(r) } else { Err(()) })
}

struct Counted<'a>(&'a Shared, String);
impl Drop for Counted<'_> {
    fn drop(&mut self) {
        if let Some(n) = lock(&self.0.active).get_mut(&self.1) {
            *n -= 1;
        }
    }
}

fn respond(s: &Shared, c: &mut TcpStream, r: &Req) -> io::Result<()> {
    let path = r.target.split(['?', '#']).next().unwrap_or("").to_string();
    // Decide everything under one lock, so counted misbehaviour is exact.
    let mut res = {
        let mut all = lock(&s.resources);
        match all.get_mut(&path) {
            Some(x) => {
                let view = x.clone();
                x.errors.pop_front();
                view
            }
            None => {
                drop(all);
                match by_path(s, &r.target) {
                    Some(Built::File(f)) => *f,
                    Some(Built::Text(t)) => return simple(c, 200, "", &t),
                    Some(Built::Html(t)) => return html(c, &t),
                    None => return simple(c, 404, "", "not found\n"),
                }
            }
        }
    };
    let retry = |n: Option<u32>| n.map_or(String::new(), |n| format!("Retry-After: {n}\r\n"));
    if let Some((status, after)) = res.errors.front() {
        return simple(c, *status, &retry(*after), "error\n");
    }
    if let Some((u, p)) = &res.auth {
        if r.get("authorization") != Some(&*basic(u, p)) {
            let kind = match res.digest_only {
                true => "Digest realm=\"test realm\", nonce=\"1\"",
                false => "Basic realm=\"test realm\"",
            };
            return simple(c, 401, &format!("WWW-Authenticate: {kind}\r\n"), "who?\n");
        }
    }
    if res.method.is_some_and(|m| m != r.method) {
        return simple(c, 405, "", "not this way\n");
    }
    let sent = |n: &str| r.get(n).unwrap_or("").to_string();
    let pair = |c: &String| sent("cookie").split(';').any(|x| x.trim() == c);
    let refused = [
        ("cookie", res.cookie.as_ref().is_none_or(pair)),
        (
            "user agent",
            starts(&sent("user-agent"), res.user_agent.as_deref()),
        ),
        ("referer", starts(&sent("referer"), res.referer.as_deref())),
    ];
    if let Some((what, _)) = refused.iter().find(|x| !x.1) {
        return simple(c, 403, "", &format!("no: {what}\n"));
    }
    if let Some((status, to)) = &res.redirect {
        return simple(c, *status, &format!("Location: {to}\r\n"), "moved\n");
    }
    let now = {
        let mut a = lock(&s.active);
        let n = a.entry(path.clone()).or_insert(0);
        *n += 1;
        *n
    };
    let _counted = Counted(s, path.clone());
    if let Some((max, status, after)) = res.max_connections {
        if now > max {
            return simple(c, status, &retry(after), "too many\n");
        }
    }

    let mut range = None;
    if let Some(v) = r.get("range") {
        if res.refuse_ranges {
            return simple(c, 416, "", "no ranges\n");
        }
        let same = r.get("if-range").is_none_or(|v| {
            !res.if_range
                || Some(v) == res.etag.as_deref()
                || Some(v) == res.last_modified.as_deref()
        });
        if res.ranges && same {
            match parse_range(v, res.size) {
                Some(Ok(x)) => range = Some(x),
                Some(Err(())) => {
                    let h = format!("Content-Range: bytes */{}\r\n", res.size);
                    return simple(c, 416, &h, "outside\n");
                }
                None => {}
            }
        }
    }
    let (mut from, to) = range.unwrap_or((0, res.size));
    let mut wrong = 0;
    if range.is_some() {
        let mut all = lock(&s.resources);
        if let Some(x) = all.get_mut(&path) {
            if x.wrong_range > 0 {
                x.wrong_range -= 1;
                wrong = 1;
            }
            if from > 0 && to - from > 1 && x.wrong_start > 0 {
                x.wrong_start -= 1;
                from += 1;
            }
            if from > 0 && x.corrupt > 0 {
                x.corrupt -= 1;
            } else {
                res.corrupt = 0;
            }
        }
    }
    let corrupt = from > 0 && res.corrupt > 0;

    let mut h = Vec::new();
    let status = if range.is_some() { 206 } else { 200 };
    write!(h, "HTTP/1.1 {status} {}\r\n", reason(status))?;
    write!(
        h,
        "Content-Type: {}\r\nConnection: close\r\n",
        res.content_type
            .as_deref()
            .unwrap_or("application/octet-stream")
    )?;
    if range.is_some() {
        let (a, b) = (from + wrong, to - 1 + wrong);
        write!(h, "Content-Range: bytes {a}-{b}/{}\r\n", res.size + wrong)?;
    }
    if let Some(e) = &res.encoding {
        write!(h, "Content-Encoding: {e}\r\n")?;
    }
    if res.ranges {
        write!(h, "Accept-Ranges: bytes\r\n")?;
    }
    match res.length {
        Length::Known => write!(h, "Content-Length: {}\r\n", to - from)?,
        Length::Chunked => write!(h, "Transfer-Encoding: chunked\r\n")?,
        Length::Close => {}
    }
    if let Some(e) = &res.etag {
        write!(h, "ETag: {e}\r\n")?;
    }
    if let Some(e) = &res.last_modified {
        write!(h, "Last-Modified: {e}\r\n")?;
    }
    if let Some(v) = &res.set_cookie {
        write!(h, "Set-Cookie: {v}\r\n")?;
    }
    if let Some(d) = &res.disposition {
        h.extend_from_slice(b"Content-Disposition: ");
        h.extend_from_slice(d);
        h.extend_from_slice(b"\r\n");
    }
    h.extend_from_slice(b"\r\n");
    c.write_all(&h)?;
    if r.method == "HEAD" {
        return Ok(());
    }
    s.peak.fetch_max(now, Ordering::Relaxed);

    let cut = match res.drop_after {
        Some((n, times)) if times > 0 && n < to - from => Some(n),
        _ => None,
    };
    if cut.is_some() {
        if let Some((_, times)) = lock(&s.resources)
            .get_mut(&path)
            .and_then(|x| x.drop_after.as_mut())
        {
            *times = times.saturating_sub(1);
        }
    }
    let t0 = Instant::now();
    let piece = match res.throttle {
        Some(t) => (t / 50).clamp(1, 65_536) as usize,
        None => 65_536,
    };
    let mut buf = vec![0u8; piece];
    let mut sent = 0;
    while from + sent < to {
        if s.stop.load(Ordering::Acquire) {
            return Err(io::ErrorKind::ConnectionAborted.into());
        }
        if cut == Some(sent) {
            c.shutdown(Shutdown::Both)?;
            return Err(io::ErrorKind::ConnectionAborted.into());
        }
        if res.stall_after.is_some_and(|n| sent >= n) {
            std::thread::sleep(Duration::from_millis(20));
            continue;
        }
        let mut n = (to - from - sent).min(piece as u64);
        for edge in [cut, res.stall_after].into_iter().flatten() {
            if edge > sent {
                n = n.min(edge - sent);
            }
        }
        let part = &mut buf[..n as usize];
        match &res.bytes {
            Some(b) => {
                let at = (from + sent) as usize;
                part.copy_from_slice(&b[at..at + part.len()]);
            }
            None => fill(res.seed, from + sent, part),
        }
        if corrupt && sent == 0 {
            part[0] ^= 0xff;
        }
        if res.length == Length::Chunked {
            write!(c, "{n:x}\r\n")?;
            c.write_all(part)?;
            c.write_all(b"\r\n")?;
        } else {
            c.write_all(part)?;
        }
        sent += n;
        if let Some(t) = res.throttle {
            let due = Duration::from_secs_f64(sent as f64 / t as f64);
            while let Some(w) = due.checked_sub(t0.elapsed()).filter(|w| !w.is_zero()) {
                if s.stop.load(Ordering::Acquire) {
                    break;
                }
                std::thread::sleep(w.min(Duration::from_millis(100)));
            }
        }
    }
    if res.length == Length::Chunked {
        c.write_all(b"0\r\n\r\n")?;
    }
    Ok(())
}

enum Built {
    File(Box<Resource>),
    Text(String),
    Html(String),
}

fn page() -> &'static str {
    include_str!("page.html")
}

/// Half a second of 440 Hz: 8000 samples a second, 8 bits, one channel.
fn tone() -> Vec<u8> {
    const N: u32 = 4000;
    let mut v = b"RIFF".to_vec();
    v.extend((36 + N).to_le_bytes());
    v.extend(b"WAVEfmt \x10\0\0\0\x01\0\x01\0");
    v.extend(8000u32.to_le_bytes());
    v.extend(8000u32.to_le_bytes());
    v.extend(b"\x01\0\x08\0data");
    v.extend(N.to_le_bytes());
    v.extend((0..N).map(|i| {
        let t = i as f32 / 8000.0;
        (128.0 + 60.0 * (t * 440.0 * std::f32::consts::TAU).sin()) as u8
    }));
    v
}

fn media_type(name: &str) -> Option<&'static str> {
    let (_, e) = name.rsplit_once('.')?;
    Some(match e {
        "zip" => "application/zip",
        "exe" => "application/x-msdownload",
        "pdf" => "application/pdf",
        "mp3" => "audio/mpeg",
        "mp4" => "video/mp4",
        "txt" => "text/plain",
        _ => return None,
    })
}

/// `10`, `10k`, `10m`, `2g`
pub fn parse_size(s: &str) -> Option<u64> {
    let s = s.to_ascii_lowercase();
    let (n, unit) = match s.char_indices().last()? {
        (i, 'k') => (&s[..i], 1 << 10),
        (i, 'm') => (&s[..i], 1 << 20),
        (i, 'g') => (&s[..i], 1 << 30),
        _ => (&*s, 1),
    };
    n.parse::<u64>().ok()?.checked_mul(unit)
}

/// The fixed paths of the standalone server; see README.md.
fn by_path(s: &Shared, target: &str) -> Option<Built> {
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let mut p = path.trim_start_matches('/').split('/');
    let kind = p.next()?;
    let generation = s.generation.load(Ordering::Relaxed);
    if kind.is_empty() {
        return Some(Built::Text(index(s.port.load(Ordering::Relaxed))));
    }
    if kind == "page" {
        return Some(Built::Html(page().into()));
    }
    if kind == "tone.wav" {
        let b = tone();
        let mut r = Resource::new(b.len() as u64, 1);
        r.bytes = Some(Arc::new(b));
        r.content_type = Some("audio/wav".into());
        return Some(Built::File(Box::new(r)));
    }
    if kind == "change" {
        let n = s.generation.fetch_add(1, Ordering::Relaxed) + 1;
        return Some(Built::Text(format!(
            "/changing files are now version {n}\n"
        )));
    }
    if kind == "redirect-loop" {
        return Some(Built::File(Box::new(Resource::redirect(
            302,
            "/redirect-loop",
        ))));
    }
    if kind == "redirect" {
        let hops: u32 = p.next()?.parse().ok()?;
        let rest: Vec<&str> = p.collect();
        let rest = rest.join("/");
        let to = match hops {
            0 | 1 => format!("/file/{rest}"),
            n => format!("/redirect/{}/{rest}", n - 1),
        };
        return Some(Built::File(Box::new(Resource::redirect(302, to))));
    }
    if let "status" = kind {
        let mut r = Resource::new(0, 0);
        r.errors.push_back((p.next()?.parse().ok()?, None));
        return Some(Built::File(Box::new(r)));
    }
    let size = parse_size(p.next()?)?;
    let mut r = Resource::new(size, 1);
    r.content_type = p.next_back().and_then(media_type).map(Into::into);
    match kind {
        "file" => {}
        "slow" => r.throttle = Some(200 << 10),
        "norange" => r.ranges = false,
        "nolength" => {
            r.ranges = false;
            r.length = Length::Chunked;
        }
        "drops" => r.drop_after = Some(((size / 4).clamp(1, 1 << 20), 1)),
        "stall" => r.stall_after = Some(size / 2),
        "changing" => {
            r = Resource::new(size, 100 + generation);
            r.throttle = Some(200 << 10);
        }
        "cookie" => r.cookie = Some("session=ok".into()),
        "agent" => r.user_agent = Some("Mozilla/".into()),
        "referer" => {
            r.referer = Some(format!(
                "http://127.0.0.1:{}/page",
                s.port.load(Ordering::Relaxed)
            ))
        }
        "attachment" | "form" => {
            r.disposition = Some(b"attachment; filename=\"from-server.zip\"".to_vec());
            r.content_type = Some("application/octet-stream".into());
            r.method = (kind == "form").then_some("POST");
        }
        "auth" => r.auth = Some(("test".into(), "test".into())),
        "hostile" => {
            r.disposition =
                Some(b"attachment; filename=\"..\\..\\..\\Windows\\CON.evil:x?.exe\"".to_vec())
        }
        "limited" => r.max_connections = Some((2, 503, Some(5))),
        _ => return None,
    }
    for kv in query.split('&').filter(|x| !x.is_empty()) {
        let (k, v) = kv.split_once('=').unwrap_or((kv, ""));
        match k {
            "throttle" => r.throttle = Some(parse_size(v)?.max(1)),
            "seed" => r.seed = v.parse().ok()?,
            "drop" => r.drop_after = Some((parse_size(v)?.max(1), 1)),
            "limit" => r.max_connections = Some((v.parse().ok()?, 503, Some(5))),
            _ => {}
        }
    }
    Some(Built::File(Box::new(r)))
}

pub fn index(port: u64) -> String {
    let b = format!("http://127.0.0.1:{port}");
    format!(
        "Tidepull test server. SIZE is a number with optional k, m or g.\n\
         \n\
         {b}/file/SIZE/name.bin        normal file with ranges\n\
         {b}/slow/SIZE/name.bin        200 KB/s for each connection\n\
         {b}/norange/SIZE/name.bin     ignores Range\n\
         {b}/nolength/SIZE/name.bin    no Content-Length, no ranges\n\
         {b}/drops/SIZE/name.bin       every connection breaks after a while\n\
         {b}/stall/SIZE/name.bin       every connection falls silent half-way\n\
         {b}/changing/SIZE/name.bin    changes whenever {b}/change is opened\n\
         {b}/auth/SIZE/name.bin        user name test, password test\n\
         {b}/cookie/SIZE/name.bin      only with the cookie that {b}/page sets\n\
         {b}/agent/SIZE/name.bin       only for a browser's User-Agent\n\
         {b}/referer/SIZE/name.bin     only when linked from {b}/page\n\
         {b}/attachment/SIZE/x         Content-Disposition: from-server.zip\n\
         {b}/form/SIZE/x               the same, but only for POST\n\
         {b}/tone.wav                  half a second of sound\n\
         {b}/page                      links and media for trying a browser add-on\n\
         {b}/redirect/N/SIZE/name.bin  N redirects, then the file\n\
         {b}/redirect-loop\n\
         {b}/hostile/SIZE              dangerous Content-Disposition\n\
         {b}/limited/SIZE/name.bin     503 above two connections\n\
         {b}/status/CODE               that status\n\
         \n\
         Options: ?throttle=SIZE  ?drop=SIZE  ?limit=N  ?seed=N\n\
         The same address also works as an HTTP proxy for this PC.\n"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn get(s: &TestServer, path: &str, extra: &str) -> (String, Vec<u8>) {
        let mut c = TcpStream::connect(s.addr).unwrap();
        write!(c, "GET {path} HTTP/1.1\r\nHost: x\r\n{extra}\r\n").unwrap();
        let mut all = Vec::new();
        let _ = c.read_to_end(&mut all);
        let i = all.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
        (
            String::from_utf8_lossy(&all[..i]).into_owned(),
            all[i + 4..].to_vec(),
        )
    }

    #[test]
    fn content_is_random_access() {
        let all = content(7, 1000);
        for (a, n) in [(0, 9), (3, 1), (13, 500), (992, 8)] {
            let mut b = vec![0; n];
            fill(7, a as u64, &mut b);
            assert_eq!(b, all[a..a + n]);
        }
        assert_ne!(content(8, 1000), all);
    }

    #[test]
    fn ranges() {
        let s = TestServer::start().unwrap();
        let all = content(1, 1000);
        let (h, b) = get(&s, "/file/1000/a", "");
        assert!(h.starts_with("HTTP/1.1 200"));
        assert_eq!(b, all);
        let (h, b) = get(&s, "/file/1000/a", "Range: bytes=10-19\r\n");
        assert!(h.contains("206") && h.contains("bytes 10-19/1000"));
        assert_eq!(b, all[10..20]);
        let (_, b) = get(&s, "/file/1000/a", "Range: bytes=990-\r\n");
        assert_eq!(b, all[990..]);
        let (h, _) = get(&s, "/file/1000/a", "Range: bytes=1000-\r\n");
        assert!(h.contains("416") && h.contains("bytes */1000"));
        let (h, _) = get(&s, "/file/9/a", "Range: bytes=1-\r\nIf-Range: \"no\"\r\n");
        assert!(h.starts_with("HTTP/1.1 200"));
        let (h, _) = get(&s, "/norange/1000/a", "Range: bytes=10-19\r\n");
        assert!(h.starts_with("HTTP/1.1 200"));
    }

    #[test]
    fn documented_paths_answer() {
        let s = TestServer::start().unwrap();
        let status = |p: &str| get(&s, p, "").0[9..12].to_string();
        assert_eq!(status("/"), "200");
        assert_eq!(status("/slow/1k/a"), "200");
        assert_eq!(status("/auth/1k/a"), "401");
        assert_eq!(status("/redirect/2/1k/a"), "302");
        assert_eq!(status("/redirect-loop"), "302");
        assert_eq!(status("/status/404"), "404");
        assert_eq!(status("/nothing"), "404");
        assert_eq!(get(&s, "/drops/1k/a", "").1.len(), 256);
        assert!(get(&s, "/hostile/10", "").0.contains("Windows\\CON"));
        assert!(get(&s, "/nolength/10/a", "").0.contains("chunked"));
        let tag = || get(&s, "/changing/10/a", "").0;
        let before = tag();
        assert_eq!(status("/change"), "200");
        assert_ne!(tag(), before);
    }

    #[test]
    fn what_a_browser_must_send() {
        let s = TestServer::start().unwrap();
        let status = |p: &str, h: &str| get(&s, p, h).0[9..12].to_string();
        assert_eq!(status("/cookie/1k/a", ""), "403");
        assert_eq!(status("/cookie/1k/a", "Cookie: xsession=ok\r\n"), "403");
        assert_eq!(status("/cookie/1k/a", "Cookie: a=b; session=ok\r\n"), "200");
        assert_eq!(status("/agent/1k/a", "User-Agent: curl\r\n"), "403");
        assert_eq!(status("/agent/1k/a", "User-Agent: Mozilla/5\r\n"), "200");
        assert_eq!(status("/referer/1k/a", ""), "403");
        let h = format!("Referer: {}\r\n", s.url("/page"));
        assert_eq!(status("/referer/1k/a", &h), "200");
        assert_eq!(status("/form/1k/a", ""), "405");
        assert!(get(&s, "/attachment/1k/a", "")
            .0
            .contains("from-server.zip"));
        assert!(get(&s, "/file/1k/a.mp4", "").0.contains("video/mp4"));
    }

    #[test]
    fn page_links_work() {
        let s = TestServer::start().unwrap();
        let (head, body) = get(&s, "/page", "");
        assert!(head.contains("text/html") && head.contains("session=ok"));
        let body = String::from_utf8(body).unwrap();
        let mut n = 0;
        for part in body.replace("src=", "href=").split("href=\"").skip(1) {
            let to = part.split('"').next().unwrap();
            if to.starts_with('/') {
                n += 1;
                let h = "Cookie: session=ok\r\nUser-Agent: Mozilla/5\r\nRange: bytes=0-1\r\n";
                let h = format!("{h}Referer: {}\r\n", s.url("/page"));
                let code = get(&s, to, &h).0[9..12].to_string();
                let want = match to {
                    "/status/404" => "404",
                    x if x.starts_with("/redirect") => "302",
                    _ => "206",
                };
                assert_eq!(code, want, "{to}");
            }
        }
        assert!(n >= 15, "{n}");
        let (_, wav) = get(&s, "/tone.wav", "");
        assert_eq!(wav.len(), 4044);
        assert_eq!(&wav[8..16], b"WAVEfmt ");
        assert_eq!(wav[40..44], 4000u32.to_le_bytes());
    }

    #[test]
    fn sizes() {
        assert_eq!(parse_size("5"), Some(5));
        assert_eq!(parse_size("2K"), Some(2048));
        assert_eq!(parse_size("1g"), Some(1 << 30));
        assert_eq!(parse_size(""), None);
        assert_eq!(parse_size("x"), None);
        assert_eq!(parse_size("99999999999g"), None);
    }
}
