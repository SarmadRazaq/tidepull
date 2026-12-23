//! Everything that is said to yt-dlp and understood from it.
use crate::formats::{self, Video};
use crate::http::ProxyConf;
use crate::proc::{self, Tree};
use crate::state::Env;
use crate::util::disk_err;
use crate::{store, VideoTools};
use dm_api::{EngineError, VideoError, VideoPage};
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf, Prefix};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// YouTube's answer has about 1 MB.
const MAX_JSON: usize = 32 << 20;
const PROBE_LIMIT: Duration = Duration::from_secs(90);
const UPDATE_LIMIT: Duration = Duration::from_secs(300);
const MAX_LINE: usize = 4096;
const MAX_ERRORS: usize = 12;
const MAX_TEXT: usize = 120;
/// How long a file may still be in use by a tree that has just ended.
const FREE_WAIT: Duration = Duration::from_secs(10);

pub struct Tools {
    pub yt_dlp: PathBuf,
    pub ffmpeg: Option<PathBuf>,
    pub node: Option<PathBuf>,
}

/// Follows links and removes the `\\?\` that not every program understands.
fn real_file(p: &Path) -> Option<PathBuf> {
    let p = fs::canonicalize(p).ok().filter(|p| p.is_file())?;
    let s = p.to_str()?;
    let plain = s.strip_prefix(r"\\?\").filter(|s| !s.starts_with("UNC\\"));
    Some(plain.map_or(p.clone(), PathBuf::from))
}

/// A folder on a local drive given in full. Never the current folder in disguise.
fn local_dir(p: &Path) -> bool {
    use std::path::Component;
    let disk = |c| matches!(c, Component::Prefix(p) if matches!(p.kind(), Prefix::Disk(_)));
    p.is_absolute() && p.components().next().is_some_and(disk)
}

impl Tools {
    pub fn find(cfg: &VideoTools) -> Result<Tools, EngineError> {
        let own = std::env::current_exe().ok();
        let own = own.as_ref().and_then(|p| Some(p.parent()?.join("tools")));
        let beside = |n: &str| own.as_ref().map(|d| d.join(n));
        let yt_dlp = cfg.yt_dlp.clone().or_else(|| beside("yt-dlp.exe"));
        if let Some(p) = &yt_dlp {
            repair(p);
        }
        let yt_dlp = yt_dlp.and_then(|p| real_file(&p));
        let ffmpeg = match &cfg.ffmpeg {
            Some(p) => real_file(p),
            None => {
                let path = std::env::var_os("PATH").unwrap_or_default();
                let mut dirs: Vec<PathBuf> = std::env::split_paths(&path)
                    .filter(|p| local_dir(p))
                    .collect();
                dirs.splice(0..0, own.clone());
                dirs.iter().find_map(|d| real_file(&d.join("ffmpeg.exe")))
            }
        };
        let node = match &cfg.node {
            Some(p) => real_file(p),
            None => std::env::var_os("ProgramFiles")
                .map(PathBuf::from)
                .filter(|p| local_dir(p))
                .and_then(|p| real_file(&p.join("nodejs").join("node.exe"))),
        };
        Ok(Tools {
            yt_dlp: yt_dlp.ok_or(EngineError::Video(VideoError::ToolMissing))?,
            ffmpeg,
            node,
        })
    }
}

fn with_suffix(p: &Path, s: &str) -> PathBuf {
    let mut n = p.as_os_str().to_owned();
    n.push(s);
    n.into()
}

/// An update that was cut off between its two renames has left only the old program.
fn repair(exe: &Path) {
    let old = with_suffix(exe, ".old");
    if !exe.exists() && old.is_file() {
        let _ = crate::winfs::move_no_replace(&old, exe);
    }
}

// ---- starting ----

/// The folder one run works in. yt-dlp.exe also unpacks itself there.
pub struct Work<'a>(pub &'a Path);
impl Work<'_> {
    fn tmp(&self) -> PathBuf {
        self.0.join("tmp")
    }

    /// Waits until nothing uses the files in here any more, and clears what yt-dlp.exe unpacked.
    pub fn prepare(&self, stop: &dyn Fn() -> bool) -> Result<(), EngineError> {
        fs::create_dir_all(self.0).map_err(|e| disk_err(&e))?;
        let t0 = Instant::now();
        loop {
            match self.free() {
                Ok(()) => break,
                Err(_) if stop() => return Ok(()),
                Err(e) if t0.elapsed() > FREE_WAIT => return Err(disk_err(&e)),
                Err(_) => std::thread::sleep(Duration::from_millis(100)),
            }
        }
        fs::create_dir_all(self.tmp()).map_err(|e| disk_err(&e))
    }

    fn free(&self) -> io::Result<()> {
        use std::os::windows::fs::OpenOptionsExt;
        for e in fs::read_dir(self.0)? {
            let e = e?;
            if e.file_type()?.is_file() {
                let mut o = fs::OpenOptions::new();
                o.read(true).write(true).share_mode(0).open(e.path())?;
            }
        }
        self.clean()
    }

    pub fn clean(&self) -> io::Result<()> {
        store::remove_dir(&self.tmp())
    }
}

/// A clean one: nothing of ours, of Python's, or a proxy gets through.
pub fn environment(tmp: &Path) -> BTreeMap<&'static str, OsString> {
    let root = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
    let system = Path::new(&root).join("System32");
    let mut e = BTreeMap::from([
        ("COMSPEC", system.join("cmd.exe").into_os_string()),
        ("NoDefaultCurrentDirectoryInExePath", "1".into()),
        ("PATH", system.into_os_string()),
        ("SystemRoot", root.clone()),
        ("windir", root),
    ]);
    for k in ["TEMP", "TMP", "USERPROFILE", "APPDATA", "LOCALAPPDATA"] {
        e.insert(k, tmp.as_os_str().to_owned());
    }
    for k in [
        "SystemDrive",
        "NUMBER_OF_PROCESSORS",
        "PROCESSOR_ARCHITECTURE",
    ] {
        if let Some(v) = std::env::var_os(k) {
            e.insert(k, v);
        }
    }
    e
}

/// Always the same, so that nobody can read anything of interest from the list of processes.
fn fixed_args(t: &Tools, tmp: &Path) -> Vec<OsString> {
    let mut a: Vec<OsString> = [
        "--ignore-config",
        "--no-plugin-dirs",
        "--no-remote-components",
        "--no-playlist",
        "--no-cache-dir",
        "--no-exec",
        "--no-js-runtimes",
        "--fixup=never",
        "--encoding=utf-8",
        "--color=never",
    ]
    .map(Into::into)
    .into();
    let mut path = |option: &str, p: &Option<PathBuf>| {
        if let Some(p) = p {
            let mut s = OsString::from(option);
            s.push(p);
            a.push(s);
        }
    };
    path("--js-runtimes=node:", &t.node);
    // A name that does not exist: yt-dlp must not find any ffmpeg. That one opens whatever a
    // film refers to, and leaves holes in films. See `join.rs`.
    path("--ffmpeg-location=", &Some(tmp.join("none")));
    a
}

/// The rest goes through stdin, one quoted word per line.
#[derive(Default)]
pub struct Config(String);
impl Config {
    /// `word` as one word for Python's `shlex`, which reads the configuration.
    pub fn word(&mut self, word: &str) -> Result<&mut Self, EngineError> {
        // yt-dlp reads stdin in the system's code page, and a line break would end a comment.
        if !word.bytes().all(|b| (0x20..0x7F).contains(&b)) {
            return Err(EngineError::InvalidInput("video request".into()));
        }
        self.0.push('\'');
        self.0.push_str(&word.replace('\'', "'\"'\"'"));
        self.0.push_str("'\n");
        Ok(self)
    }

    /// What every request to a site needs. `source`: 0 = the page, else a stream.
    pub fn request(env: &Env, page: &VideoPage, source: usize) -> Result<Self, EngineError> {
        let missing = EngineError::Video(VideoError::Unsupported);
        let url = match source {
            0 => &page.url,
            n => page.streams.get(n - 1).ok_or(missing)?,
        };
        // Also turns international names into plain ones and removes the fragment, in which
        // yt-dlp passes notes to itself.
        let url = crate::http::parse_url(url)?.0;
        let mut c = Config::default();
        c.network(env)?;
        if let Some(ua) = page.user_agent.as_deref().filter(|u| u.is_ascii()) {
            c.word(&format!("--user-agent={ua}"))?;
        }
        if source > 0 {
            let from = crate::http::parse_url(&page.url)?.0;
            c.word(&format!("--referer={from}"))?;
        }
        // Not an option, whatever it says: it begins with "http".
        c.word(url.as_str())?;
        Ok(c)
    }

    fn network(&mut self, env: &Env) -> Result<(), EngineError> {
        let wait = env.read_timeout().as_secs();
        self.word(&format!("--socket-timeout={wait}"))?;
        // An empty one means none, also if Windows has one.
        let p = env.proxy().map(|p| proxy_url(&p)).unwrap_or_default();
        self.word(&format!("--proxy={p}"))?;
        Ok(())
    }
}

fn proxy_url(p: &ProxyConf) -> String {
    use percent_encoding::{utf8_percent_encode, NON_ALPHANUMERIC};
    let enc = |s: &str| utf8_percent_encode(s, NON_ALPHANUMERIC).to_string();
    let host = match p.host.contains(':') {
        true => format!("[{}]", p.host),
        false => p.host.clone(),
    };
    let login = p.credentials.as_ref();
    let login = login.map(|c| format!("{}:{}@", enc(&c.user), enc(&c.password.0)));
    format!("http://{}{host}:{}", login.unwrap_or_default(), p.port)
}

pub fn spawn(
    t: &Tools,
    more: &[&str],
    config: Config,
    work: &Work,
) -> Result<(Tree, File, File), EngineError> {
    let mut args = fixed_args(t, &work.tmp());
    args.extend(more.iter().map(Into::into));
    args.push("--config-locations=-".into());
    let env = environment(&work.tmp());
    proc::spawn(&t.yt_dlp, &args, work.0, &env, config.0.into_bytes()).map_err(|e| match e.kind() {
        io::ErrorKind::NotFound => EngineError::Video(VideoError::ToolMissing),
        _ => disk_err(&e),
    })
}

/// For a download. `docs/VIDEO.md` says why each is there.
pub const DOWNLOAD_ARGS: [&str; 17] = [
    "--no-update",
    "--newline",
    "--progress",
    "--progress-delta=0.3",
    concat!(
        "--progress-template=download:TP|%(progress.status)s|%(info.format_id)s|",
        "%(progress.downloaded_bytes)s|%(progress.total_bytes)s|",
        "%(progress.total_bytes_estimate)s|%(progress.fragment_index)s|%(progress.fragment_count)s"
    ),
    "--progress-template=postprocess:PP|%(progress.status)s|%(progress.postprocessor)s",
    "--print=before_dl:ID|%(duration)s|%(id)s",
    "--print=after_move:DONE|%(format_id)s|%(filepath)s",
    // Our own downloader for playlists can go on after a break, ffmpeg cannot.
    "--downloader=m3u8:native",
    // Otherwise a missing piece would only be a hole in the film.
    "--abort-on-unavailable-fragments",
    "--retries=3",
    "--fragment-retries=3",
    "--file-access-retries=10",
    "--playlist-items=1",
    "--abort-on-error",
    "--restrict-filenames",
    "--output=v.f%(format_id)s.%(ext)s",
];

#[derive(Debug, PartialEq)]
pub enum Line {
    Progress {
        format: String,
        /// False: this part was there already or is now complete.
        running: bool,
        have: Option<u64>,
        total: Option<u64>,
        exact: bool,
        /// Comes in many small pieces.
        pieces: bool,
        count: Option<u64>,
    },
    Id {
        secs: Option<u64>,
        id: String,
    },
    /// A format and the name of its file in our folder.
    Done(String, String),
}

pub fn read_line(l: &str) -> Option<Line> {
    if let Some(rest) = l.strip_prefix("DONE|") {
        let (format, path) = rest.split_once('|')?;
        let name = path.trim().rsplit(['\\', '/']).next()?;
        return Some(Line::Done(format.into(), name.into()));
    }
    if let Some(rest) = l.strip_prefix("ID|") {
        let (secs, id) = rest.split_once('|')?;
        let secs = secs.parse::<f64>().ok();
        return Some(Line::Id {
            secs: secs.filter(|n| (0.0..1e9).contains(n)).map(|n| n as u64),
            id: id.into(),
        });
    }
    let p: Vec<&str> = l.strip_prefix("TP|")?.split('|').collect();
    let [status, format, have, total, guess, piece, count] = p[..] else {
        return None;
    };
    let number = |s: &str| {
        let n = s.parse::<f64>().ok()?;
        (0.0..1e15).contains(&n).then_some(n as u64)
    };
    let running = match status {
        "downloading" => true,
        "finished" => false,
        _ => return None,
    };
    let exact = number(total).filter(|n| *n > 0);
    let pieces = number(piece).is_some();
    Some(Line::Progress {
        format: format.to_string(),
        running,
        have: number(have),
        total: exact.or(number(guess).filter(|n| *n > 0)),
        exact: exact.is_some(),
        pieces,
        count: number(count).filter(|n| *n > 0),
    })
}

// ---- errors ----

/// The last lines yt-dlp wrote to stderr that tell of an error.
#[derive(Default)]
pub struct Errors {
    lines: Vec<String>,
    other: String,
}
impl Errors {
    pub fn add(&mut self, l: &str) {
        if let Some(e) = l.strip_prefix("ERROR: ") {
            if self.lines.len() < MAX_ERRORS {
                self.lines.push(e.to_string());
            }
        } else if !l.starts_with("WARNING") && !l.starts_with("PP|") {
            self.other = l.to_string();
        }
    }
    pub fn fault(&self) -> Fault {
        let all: Vec<Fault> = self.lines.iter().map(|l| classify(l)).collect();
        let plain = |f: &Fault| matches!(f.error, EngineError::Video(VideoError::Failed(_)));
        let best = all.iter().find(|f| !plain(f)).or(all.last());
        best.cloned().unwrap_or_else(|| classify(&self.other))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Fault {
    pub error: EngineError,
    /// Worth another try.
    pub again: bool,
    /// The chosen formats are not offered any more.
    pub gone: bool,
}
impl From<EngineError> for Fault {
    fn from(error: EngineError) -> Self {
        Fault {
            error,
            again: false,
            gone: false,
        }
    }
}
impl From<VideoError> for Fault {
    fn from(e: VideoError) -> Self {
        EngineError::Video(e).into()
    }
}

/// The message alone: without its cause, the video's id and the advice to file a report.
fn message(l: &str) -> &str {
    let mut s = l;
    for end in ["(caused by", "; please report", ". please report"] {
        s = s.split(end).next().unwrap_or(s);
    }
    if let Some((_, rest)) = s.strip_prefix('[').and_then(|r| r.split_once("] ")) {
        // "id: message". An id has no spaces.
        s = match rest.split_once(": ") {
            Some((id, m)) if !id.contains(' ') => m,
            _ => rest,
        };
    }
    s.trim()
}

/// Short, and without anything that looks like an address or a path.
fn clean(s: &str) -> String {
    let private = |w: &&str| {
        let w = w.trim_matches(|c: char| !c.is_alphanumeric());
        let odd = w.contains(['/', '\\', '@', '=', '%']) || w.contains("://");
        let host = w.contains('.') && w.contains(|c: char| c.is_ascii_alphabetic());
        !odd && !host && w.len() < 40
    };
    let words: Vec<&str> = s.split_whitespace().filter(private).collect();
    let text = words.join(" ");
    let text: String = text.chars().filter(|c| !c.is_control()).collect();
    match text.chars().count() {
        0 => "yt-dlp ended with an error".into(),
        n if n > MAX_TEXT => text.chars().take(MAX_TEXT).chain(['…']).collect(),
        _ => text,
    }
}

/// yt-dlp has no error numbers, only these texts (version 2026.12.12).
pub fn classify(line: &str) -> Fault {
    use VideoError::*;
    let whole = line.to_lowercase();
    let msg = message(line);
    let l = msg.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| l.contains(w));
    let again = |error| Fault {
        error,
        again: true,
        gone: false,
    };
    if has(&["requested format is not available"]) {
        return Fault {
            gone: true,
            ..Failed("this quality is no longer offered".into()).into()
        };
    }
    if whole.contains("no space left") {
        return EngineError::DiskFull.into();
    }
    if has(&["drm protect", "use drm", "has drm"]) {
        return Protected.into();
    }
    // It never has one from us, and wants one only for live or oddly encrypted streams.
    if l.contains("ffmpeg") {
        return Failed("this kind of stream is not supported".into()).into();
    }
    if whole.contains("memoryerror") {
        return Failed("the page is too large".into()).into();
    }
    if has(&[
        "live event",
        "premieres in",
        "premiere will begin",
        "not currently live",
        "is offline",
        "currently offline",
        "stream offline",
        "live stream",
        "livestream",
    ]) {
        return Live.into();
    }
    if has(&[
        "sign in",
        "log in",
        "logged in",
        "login required",
        "login is required",
        "requires login",
        "requires authentication",
        "private video",
        "video is private",
        "registered users",
        "account credentials",
        "members-only",
        "members only",
        "channel's members",
        "join this channel",
        "confirm your age",
        "age-restricted",
        "age restricted",
        "subscribers",
        "requires payment",
        "--cookies",
        "--username",
        "video password",
    ]) {
        return SignIn.into();
    }
    if has(&[
        "your country",
        "your location",
        "your region",
        "your area",
        "geo restrict",
        "geo-restrict",
    ]) {
        return Unavailable.into();
    }
    // The network, before the words of the site.
    if has(&["failed to resolve", "getaddrinfo"]) {
        return again(EngineError::Dns);
    }
    if has(&["timed out", "timeout"]) {
        return again(EngineError::Timeout);
    }
    if has(&["certificate verify", "sslerror", "ssl:"]) {
        return EngineError::Tls("the site's certificate was not accepted".into()).into();
    }
    if has(&["proxy authentication", "error 407", "407 proxy"]) {
        return Failed("the proxy asks for a login".into()).into();
    }
    if has(&[
        "failed to establish",
        "unable to connect",
        "tunnel connection",
        "proxyerror",
    ]) {
        return again(EngineError::Connect);
    }
    let status = l
        .split_once("http error ")
        .and_then(|(_, r)| r.get(..3))
        .and_then(|n| n.parse::<u16>().ok());
    if let Some(status) = status {
        // Of a piece of the film, not of the page.
        let data = whole.contains("[download]") || l.contains("video data");
        return match status {
            // Links to the film expire; asking the page again gives new ones.
            403 | 404 | 410 if data => again(Outdated.into_error()),
            401 | 402 => SignIn.into(),
            404 | 410 | 451 => Unavailable.into(),
            408 | 429 | 500..=599 => again(EngineError::Http { status }),
            _ => EngineError::Http { status }.into(),
        };
    }
    if has(&[
        "connection",
        "remote end closed",
        "bytes read",
        "more expected",
        "did not get any data",
        "content too short",
        "giving up after",
    ]) {
        return again(EngineError::Disconnected);
    }
    if l.contains("fragment") && l.contains("not found") {
        return again(EngineError::Disconnected);
    }
    if whole.contains("winerror 32") || whole.contains("winerror 5]") {
        return again(EngineError::Io(
            "a file is in use by another program".into(),
        ));
    }
    if whole.contains("errno 13") {
        return EngineError::AccessDenied.into();
    }
    if has(&[
        "unsupported url",
        "no video formats",
        "no media links",
        "no media found",
        "no video could be found",
        "there's no video",
        "there is no video",
        "no video in this",
        "only images are available",
        "is not a valid url",
    ]) {
        return Unsupported.into();
    }
    if has(&[
        "video unavailable",
        "video is unavailable",
        "is not available",
        "no longer available",
        "isn't available",
        "been removed",
        "was removed",
        "been deleted",
        "been terminated",
        "does not exist",
        "doesn't exist",
        "not made this video available",
        "unavailable",
    ]) {
        return Unavailable.into();
    }
    let report = whole.contains("please report") || whole.contains("latest version");
    if report
        || has(&[
            "unable to extract",
            "failed to extract",
            "failed to parse json",
        ])
    {
        return Outdated.into();
    }
    Failed(clean(msg)).into()
}

trait IntoError {
    fn into_error(self) -> EngineError;
}
impl IntoError for VideoError {
    fn into_error(self) -> EngineError {
        EngineError::Video(self)
    }
}

// ---- short runs ----

struct Output {
    code: u32,
    stdout: Option<Vec<u8>>,
    errors: Errors,
}

/// Waits for the end of a run whose output is wanted as a whole.
fn collect(
    (tree, out, err): (Tree, File, File),
    limit: Duration,
    grace: Duration,
    cancel: &AtomicBool,
) -> Result<Output, EngineError> {
    let too_much = std::sync::Arc::new(AtomicBool::new(false));
    let io = |e: io::Error| EngineError::Io(e.to_string());
    let out = proc::read_all(out, MAX_JSON).map_err(io)?;
    let errors = std::sync::Arc::new(Mutex::new(Errors::default()));
    let (e2, t2) = (errors.clone(), too_much.clone());
    let mut lines = 0u32;
    let err = proc::read_lines(err, MAX_LINE, move |l| {
        lines += 1;
        t2.store(lines > 100_000, Ordering::Relaxed);
        crate::util::lock(&e2).add(l);
    })
    .map_err(io)?;
    let t0 = Instant::now();
    let code = loop {
        if let Some(c) = tree.exit_code() {
            break c;
        }
        if cancel.load(Ordering::Acquire) {
            tree.kill();
            return Err(EngineError::ShuttingDown);
        }
        if t0.elapsed() > limit || too_much.load(Ordering::Relaxed) {
            tree.kill();
            return Err(EngineError::Timeout);
        }
        std::thread::sleep(Duration::from_millis(25));
    };
    tree.wait_gone(grace);
    tree.kill();
    let stdout = out.finish().flatten();
    let _ = err.finish();
    let mut errors = std::mem::take(&mut *crate::util::lock(&errors));
    if code != 0 && tree.memory_spent() {
        // It says nothing itself, or only that there was an error.
        errors.lines = vec!["MemoryError".into()];
    }
    Ok(Output {
        code,
        stdout,
        errors,
    })
}

/// Asks for the formats of one source.
pub fn describe(
    env: &Env,
    t: &Tools,
    page: &VideoPage,
    source: usize,
    work: &Work,
    cancel: &AtomicBool,
) -> Result<Video, Fault> {
    let c = Config::request(env, page, source)?;
    work.prepare(&|| cancel.load(Ordering::Acquire))?;
    // Two are enough to see that it is a list.
    let args = [
        "--no-update",
        "--dump-single-json",
        "--playlist-items=1:2",
        "--retries=2",
        "--extractor-retries=2",
    ];
    let run = spawn(t, &args, c, work)?;
    let o = collect(run, PROBE_LIMIT, Duration::ZERO, cancel);
    let _ = work.clean();
    let o = o?;
    let json = o.stdout.filter(|j| !j.trim_ascii().is_empty());
    let empty = json.as_ref().is_none_or(|j| j.trim_ascii() == b"null");
    if o.code != 0 && empty {
        return Err(o.errors.fault());
    }
    let json = json.ok_or(VideoError::Failed("yt-dlp gave no usable answer".into()))?;
    let mut v = formats::read(&json, t.ffmpeg.is_some())?;
    for f in &mut v.found {
        f.choice.source = source;
    }
    Ok(v)
}

/// The page first, then the streams its player was seen to load.
pub fn probe(
    env: &Env,
    page: &VideoPage,
    work: &Work,
    cancel: &AtomicBool,
) -> Result<(Video, usize), EngineError> {
    let t = Tools::find(&env.video)?;
    let first = match describe(env, &t, page, 0, work, cancel) {
        Ok(v) => return Ok((v, 0)),
        Err(f) => f.error,
    };
    let last_word = matches!(
        first,
        EngineError::Video(
            VideoError::Protected
                | VideoError::Live
                | VideoError::SignIn
                | VideoError::ToolMissing
                | VideoError::FfmpegMissing
        ) | EngineError::ShuttingDown
    );
    if !last_word {
        for n in 1..=page.streams.len() {
            if cancel.load(Ordering::Acquire) {
                break;
            }
            if let Ok(v) = describe(env, &t, page, n, work, cancel) {
                return Ok((v, n));
            }
        }
    }
    Err(first)
}

/// Lets yt-dlp replace itself and returns the version that is there afterwards.
pub fn update(env: &Env, work: &Work, cancel: &AtomicBool) -> Result<String, EngineError> {
    let t = Tools::find(&env.video)?;
    let run = |args: &[&str], limit, grace| {
        let mut c = Config::default();
        c.network(env)?;
        work.prepare(&|| cancel.load(Ordering::Acquire))?;
        let r = spawn(&t, args, c, work).and_then(|r| collect(r, limit, grace, cancel));
        let _ = work.clean();
        r
    };
    // It leaves a command behind that deletes the old program after some seconds.
    let done = run(&["--update"], UPDATE_LIMIT, Duration::from_secs(10));
    repair(&t.yt_dlp);
    if t.yt_dlp.exists() {
        let _ = store::remove_if_there(&with_suffix(&t.yt_dlp, ".old"));
    }
    let done = done?;
    if done.code != 0 {
        return Err(done.errors.fault().error);
    }
    let v = run(&["--no-update", "--version"], PROBE_LIMIT, Duration::ZERO)?;
    let text = v.stdout.unwrap_or_default();
    let text = String::from_utf8_lossy(&text).trim().to_string();
    let ok = |c: char| c.is_ascii_alphanumeric() || ".-_@".contains(c);
    match v.code == 0 && !text.is_empty() && text.len() <= 60 && text.chars().all(ok) {
        true => Ok(text),
        false => Err(VideoError::Failed("the updated yt-dlp does not run".into()).into_error()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dm_api::{Credentials, Secret};

    #[test]
    fn real_messages() {
        use VideoError::*;
        let v = |l: &str| match classify(l).error {
            EngineError::Video(e) => e,
            e => panic!("{l}: {e:?}"),
        };
        for (l, e) in [
            ("[youtube] aqz-KE-bpKQ: This video is DRM protected", Protected),
            ("[DRM] The requested site is known to use DRM protection. It will NOT be supported.", Protected),
            ("[youtube] x: Private video. Sign in if you've been granted access to this video", SignIn),
            ("[youtube] x: Sign in to confirm your age. This video may be inappropriate for some users. Use --cookies-from-browser or --cookies for the authentication.", SignIn),
            ("[youtube] x: Join this channel to get access to members-only content like this video, and other exclusive perks.", SignIn),
            ("[vimeo] 1: This video is only available for registered users. Use --cookies, --username and --password", SignIn),
            ("[youtube] x: This live event will begin in 3 hours.", Live),
            ("[youtube] x: Premieres in 27 minutes", Live),
            ("[twitch:stream] x: The channel is not currently live", Live),
            ("[youtube] x: Video unavailable. This video has been removed by the uploader", Unavailable),
            ("[youtube] x: Video unavailable. The uploader has not made this video available in your country", Unavailable),
            ("[youtube] x: Video unavailable", Unavailable),
            ("[generic] 404: Unable to download webpage: HTTP Error 404: Not Found (caused by <HTTPError 404: Not Found>)", Unavailable),
            ("Unsupported URL: http://127.0.0.1/private/video", Unsupported),
            ("[generic] a: No video formats found!; please report this issue on  https://github.com/yt-dlp/yt-dlp/issues?q= , filling out the appropriate issue template. Confirm you are on the latest version using  yt-dlp -U", Unsupported),
            ("[x] a: Unable to extract title; please report this issue on  https://github.com/", Outdated),
            ("You have requested merging of multiple formats but ffmpeg is not installed. Aborting due to --abort-on-error", Failed("this kind of stream is not supported".into())),
            ("m3u8 download detected but ffmpeg could not be found. Please install", Failed("this kind of stream is not supported".into())),
        ] {
            assert_eq!(v(l), e, "{l}");
            assert!(!classify(l).again, "{l}");
        }
        for (l, e) in [
            ("[generic] x: Unable to download webpage: HTTPConnection(host='nope.invalid', port=80): Failed to resolve 'nope.invalid' ([Errno 11001] getaddrinfo failed) (caused by TransportError(\"x\"))", EngineError::Dns),
            ("[generic] x: Unable to download webpage: HTTPConnection(host='127.0.0.1', port=1): Failed to establish a new connection: [WinError 10061] No connection could be made", EngineError::Connect),
            ("[generic] 500: Unable to download webpage: HTTP Error 500: Internal Server Error (caused by <HTTPError 500>)", EngineError::Http { status: 500 }),
            ("unable to download video data: HTTP Error 403: Forbidden", EngineError::Video(Outdated)),
            ("[download] Got error: HTTP Error 404: Not Found. Giving up after 3 retries", EngineError::Video(Outdated)),
            ("fragment 5 not found, unable to continue", EngineError::Disconnected),
            ("[download] Got error: 100 bytes read, 900 more expected. Giving up after 3 retries", EngineError::Disconnected),
            ("Unable to download video: The read operation timed out", EngineError::Timeout),
        ] {
            let f = classify(l);
            assert_eq!((f.error, f.again), (e, true), "{l}");
        }
        assert!(classify("[generic] m: Requested format is not available. Use --list-formats for a list of available formats").gone);
        let full = classify("unable to write data: [Errno 28] No space left on device");
        assert_eq!(full.error, EngineError::DiskFull);
    }

    #[test]
    fn no_addresses_in_texts() {
        for l in [
            "Strange https://secret.example/a?token=1 at secret.example (C:\\Users\\ann\\x) user@secret.example happened",
            "[x] https://secret.example: Strange happened (caused by secret)",
            "[x] secret: Strange 'secret.example' happened; please  secret=1",
        ] {
            match classify(l).error {
                EngineError::Video(VideoError::Failed(t)) => {
                    assert!(!t.contains("secret") && !t.contains("ann"), "{t}");
                    assert!(t.contains("Strange") && t.contains("happened"), "{t}");
                }
                e => panic!("{e:?}"),
            }
        }
        let VideoError::Failed(t) = (match classify(&"word ".repeat(500)).error {
            EngineError::Video(v) => v,
            e => panic!("{e:?}"),
        }) else {
            panic!()
        };
        assert!(t.chars().count() <= MAX_TEXT + 1);
    }

    #[test]
    fn the_most_telling_error_counts() {
        let mut e = Errors::default();
        assert!(matches!(
            e.fault().error,
            EngineError::Video(VideoError::Failed(_))
        ));
        e.add("Reading options from STDIN - EOF (Ctrl+Z) to end:");
        e.add("WARNING: [youtube] Private video");
        e.add("ERROR: something odd");
        e.add("ERROR: [youtube] x: Private video");
        e.add("ERROR: something else");
        assert_eq!(e.fault(), VideoError::SignIn.into());
        (0..1000).for_each(|_| e.add("ERROR: x"));
        assert_eq!(e.lines.len(), MAX_ERRORS);
    }

    #[test]
    fn progress_lines() {
        let p = |l| read_line(l);
        assert_eq!(
            p("TP|downloading|137|1024|3146743|NA|NA|NA"),
            Some(Line::Progress {
                format: "137".into(),
                running: true,
                have: Some(1024),
                total: Some(3146743),
                exact: true,
                pieces: false,
                count: None,
            })
        );
        assert_eq!(
            p("TP|downloading|hls-1|2000|NA|2959120.0|3|20"),
            Some(Line::Progress {
                format: "hls-1".into(),
                running: true,
                have: Some(2000),
                total: Some(2959120),
                exact: false,
                pieces: true,
                count: Some(20),
            })
        );
        assert_eq!(p("PP|started|MoveFiles"), None);
        assert_eq!(
            p("DONE|137|C:\\a b\\video\\v.f137.mp4"),
            Some(Line::Done("137".into(), "v.f137.mp4".into()))
        );
        assert_eq!(p("DONE|mp4"), None);
        assert_eq!(
            p("ID|634.6|a|b"),
            Some(Line::Id {
                secs: Some(634),
                id: "a|b".into()
            })
        );
        for odd in [
            "",
            "TP|",
            "TP|error|1|1|1|1|1",
            "TP|downloading|a|b|1|1|1|1|1",
            "[download] x",
        ] {
            assert_eq!(p(odd), None);
        }
        let Some(Line::Progress { have, total, .. }) = p("TP|downloading|1|nan|-5|inf|1e99|0")
        else {
            panic!()
        };
        assert_eq!((have, total), (None, None));
    }

    #[test]
    fn quoting() {
        let mut c = Config::default();
        c.word("http://a/'\"#\\ $(x)`").unwrap();
        assert_eq!(c.0, "'http://a/'\"'\"'\"#\\ $(x)`'\n");
        for bad in ["a\nb", "a\rb", "a\0b", "é", "\u{2028}", "\t"] {
            assert!(Config::default().word(bad).is_err());
        }
    }

    #[test]
    fn proxies() {
        let p = |host: &str, c: Option<(&str, &str)>| {
            proxy_url(&ProxyConf {
                host: host.into(),
                port: 8080,
                credentials: c.map(|(u, p)| Credentials {
                    user: u.into(),
                    password: Secret(p.into()),
                }),
            })
        };
        assert_eq!(p("proxy", None), "http://proxy:8080");
        assert_eq!(p("::1", None), "http://[::1]:8080");
        let hostile = p("proxy", Some(("a@b", "p:/'\n--exec é")));
        assert!(hostile.starts_with("http://a%40b:p%3A%2F%27%0A%2D%2Dexec%20%C3%A9@"));
        assert!(Config::default().word(&hostile).is_ok());
    }

    #[test]
    fn only_full_local_folders() {
        assert!(local_dir(Path::new(r"C:\tools")));
        for p in ["", ".", "tools", r"\tools", r"C:tools", r"\\server\share\x"] {
            assert!(!local_dir(Path::new(p)), "{p}");
        }
    }
}
