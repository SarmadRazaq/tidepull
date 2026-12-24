//! Puts picture and sound into one file: with ffmpeg if there is one, else with `mux.rs`, which
//! knows the usual kinds. ffmpeg never sees anything but the parts.
//!
//! ffmpeg guesses what a file is from its content, and some kinds (DASH, HLS, concat lists)
//! name other files or addresses that it then opens. What a site sends must not get that far.
//! Two independent layers: the first bytes decide here what a part is, and anything that is not
//! a plain film or sound is refused; ffmpeg is then told that kind and may use no other.
//!
//! Nor is the result taken on trust: it may not grow far beyond its parts, and ffmpeg lists
//! every packet it writes, so that a missing picture or sound does not go unnoticed.
use crate::formats::{known_ext, Choice, Kind};
use crate::mux;
use crate::proc;
use crate::store::{remove_if_there, Ready};
use crate::util::{disk_err, lock};
use crate::ytdlp::{environment, Work};
use dm_api::{EngineError, VideoError};
use std::ffi::OsString;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const OUT: &str = "joined.tmp";
/// What a container may add to its content: a tenth, and this much for small ones.
const MARGIN: u64 = 16 << 20;
/// Copying never pauses this long.
const STALL: Duration = Duration::from_secs(120);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Container {
    Mp4,
    Matroska,
    Ts,
    Flv,
    Avi,
    Wav,
    Ogg,
    Flac,
    Mp3,
    Aac,
}

impl Container {
    /// The only reader ffmpeg may use, and its full name for the white list.
    fn reader(self) -> (&'static str, &'static str) {
        match self {
            Container::Mp4 => ("mov", "mov,mp4,m4a,3gp,3g2,mj2"),
            Container::Matroska => ("matroska", "matroska,webm"),
            Container::Ts => ("mpegts", "mpegts"),
            Container::Flv => ("flv", "flv"),
            Container::Avi => ("avi", "avi"),
            Container::Wav => ("wav", "wav"),
            Container::Ogg => ("ogg", "ogg"),
            Container::Flac => ("flac", "flac"),
            Container::Mp3 => ("mp3", "mp3"),
            Container::Aac => ("aac", "aac"),
        }
    }
}

/// As much as there is.
fn read_at(f: &mut File, at: u64, buf: &mut [u8]) -> io::Result<usize> {
    f.seek(SeekFrom::Start(at))?;
    let mut n = 0;
    while n < buf.len() {
        match f.read(&mut buf[n..])? {
            0 => break,
            k => n += k,
        }
    }
    Ok(n)
}

/// Size and type of the MP4 box at `at`.
fn mp4_box(f: &mut File, at: u64) -> io::Result<Option<(u64, [u8; 4])>> {
    let mut b = [0u8; 16];
    let n = read_at(f, at, &mut b)?;
    if n < 8 {
        return Ok(None);
    }
    let size = match u32::from_be_bytes([b[0], b[1], b[2], b[3]]) {
        1 if n == 16 => u64::from_be_bytes([b[8], b[9], b[10], b[11], b[12], b[13], b[14], b[15]]),
        n => n as u64,
    };
    Ok(Some((size, [b[4], b[5], b[6], b[7]])))
}

/// What a file is, by its first bytes. `None`: nothing we would touch.
pub fn container(p: &Path) -> io::Result<Option<Container>> {
    let mut f = File::open(p)?;
    let mut b = [0u8; 600];
    let n = read_at(&mut f, 0, &mut b)?;
    let b = &b[..n];
    let at = |i: usize, s: &[u8]| b.get(i..i + s.len()) == Some(s);
    let boxes: [&[u8]; 10] = [
        b"ftyp", b"styp", b"moov", b"mdat", b"free", b"skip", b"wide", b"sidx", b"moof", b"pnot",
    ];
    if boxes.iter().any(|t| at(4, t)) {
        let size = u32::from_be_bytes([b[0], b[1], b[2], b[3]]);
        return Ok((!(2..8).contains(&size)).then_some(Container::Mp4));
    }
    let packets = |first: usize, size: usize| {
        let all = [first, first + size, first + 2 * size];
        n > first && all.iter().all(|i| *i >= n || b[*i] == 0x47)
    };
    let sound = |b: &[u8]| match b {
        [0xFF, s, ..] if s & 0xF6 == 0xF0 => Some(Container::Aac),
        [0xFF, s, ..] if s & 0xE0 == 0xE0 && s & 0x06 != 0 => Some(Container::Mp3),
        _ => None,
    };
    Ok(match () {
        _ if at(0, &[0x1A, 0x45, 0xDF, 0xA3]) => Some(Container::Matroska),
        _ if n >= 188 && (packets(0, 188) || packets(4, 192)) => Some(Container::Ts),
        _ if at(0, b"FLV\x01") => Some(Container::Flv),
        _ if at(0, b"RIFF") && at(8, b"AVI ") => Some(Container::Avi),
        _ if at(0, b"RIFF") && at(8, b"WAVE") => Some(Container::Wav),
        _ if at(0, b"OggS") => Some(Container::Ogg),
        _ if at(0, b"fLaC") => Some(Container::Flac),
        _ if at(0, b"ID3") && n >= 10 => {
            let size = b[6..10]
                .iter()
                .fold(0u64, |a, x| a << 7 | (x & 0x7F) as u64);
            let mut b = vec![0u8; 8192];
            let n = read_at(&mut f, size + 10, &mut b)?;
            // Some writers leave stray bytes behind the tag. Then two frames in a row must fit.
            let two = |i: usize| {
                let next = i + mp3_frame(&b[i..n])?;
                mp3_frame(b.get(next..n)?).map(|_| Container::Mp3)
            };
            sound(&b[..n]).or_else(|| (0..n.min(4096)).find_map(two))
        }
        _ => sound(b),
    })
}

/// Length of the MP3 frame that begins here.
fn mp3_frame(b: &[u8]) -> Option<usize> {
    const NEW: [usize; 14] = [
        32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320,
    ];
    const OLD: [usize; 14] = [8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160];
    let [0xFF, kind, how, ..] = *b else {
        return None;
    };
    // Layer 3 of version 1, 2 or 2.5.
    let (rates, samples, slow) = match kind & 0xFE {
        0xFA => (NEW, 144_000, 1),
        0xF2 => (OLD, 72_000, 2),
        0xE2 => (OLD, 72_000, 4),
        _ => return None,
    };
    let rate = rates.get((how as usize >> 4).checked_sub(1)?)?;
    let hertz = [44_100, 48_000, 32_000].get(how as usize >> 2 & 3)? / slow;
    Some(samples * rate / hertz + (how as usize >> 1 & 1))
}

/// An MP4 made of many small ones, in which many players cannot seek.
fn fragmented(p: &Path) -> io::Result<bool> {
    let mut f = File::open(p)?;
    let mut at = 0u64;
    for _ in 0..64 {
        match mp4_box(&mut f, at)? {
            Some((_, t)) if &t == b"moof" => return Ok(true),
            Some((size, t)) if size >= 8 && &t != b"mdat" => at = at.saturating_add(size),
            _ => break,
        }
    }
    Ok(false)
}

/// The length of the film header (`ftyp`, `moov`) that begins at `at`; 0 if there is none.
/// `None`: the file ends too early to say.
pub fn header_len(f: &mut File, at: u64) -> io::Result<Option<u64>> {
    let mut pos = at;
    for _ in 0..16 {
        let Some((size, t)) = mp4_box(f, pos)? else {
            return Ok(None);
        };
        let first = pos == at;
        let header = &t == b"ftyp" || !first && [b"moov", b"free", b"skip"].contains(&&t);
        if !header || !(8..1 << 26).contains(&size) {
            break;
        }
        pos += size;
    }
    Ok(Some(pos - at))
}

fn failed(text: &str) -> EngineError {
    EngineError::Video(VideoError::Failed(text.into()))
}

pub enum Joined {
    Done(Ready),
    Stopped,
    /// The parts are of no use, and why.
    Refused(&'static str),
}

const NO_FILM: &str = "the site sent something that is not a video";
const DAMAGED: &str = "the site sent a damaged video";

/// What ffmpeg did.
enum Ran {
    Done(Vec<Stream>),
    Stopped,
    TooLarge,
    Damaged,
}

/// Packets written for one stream, from ffmpeg's "framecrc" list.
#[derive(Clone, Default)]
struct Stream {
    /// Seconds for one unit of time.
    unit: f64,
    bytes: u64,
    first: Option<i64>,
    last: i64,
}
impl Stream {
    fn lasting(secs: f64) -> Stream {
        Stream {
            unit: 0.001,
            bytes: 1,
            first: Some(0),
            last: (secs * 1000.0) as i64,
        }
    }
    fn secs(&self) -> f64 {
        let first = self.first.unwrap_or(self.last);
        self.last.saturating_sub(first) as f64 * self.unit
    }
}

/// "#tb 0: 1/90000" or "0, dts, pts, duration, size, checksum".
fn listed(all: &mut Vec<Stream>, l: &str) -> Option<()> {
    let of = |all: &mut Vec<Stream>, n: &str| {
        let n = n.trim().parse::<usize>().ok().filter(|n| *n < 2)?;
        all.resize(all.len().max(n + 1), Stream::default());
        Some(n)
    };
    if let Some(l) = l.strip_prefix("#tb ") {
        let (n, unit) = l.split_once(':')?;
        let (a, b) = unit.trim().split_once('/')?;
        let unit = a.parse::<f64>().ok()? / b.parse::<f64>().ok()?;
        let n = of(all, n)?;
        all.get_mut(n)?.unit = if unit.is_finite() { unit } else { 0.0 };
        return Some(());
    }
    let mut p = l.split(',').map(str::trim);
    let n = of(all, p.next().filter(|n| !n.starts_with('#'))?)?;
    let (_, pts, long, size) = (p.next()?, p.next()?, p.next()?, p.next()?);
    let s = all.get_mut(n)?;
    s.bytes = s.bytes.saturating_add(size.parse().ok()?);
    let (pts, long) = (pts.parse::<i64>().ok()?, long.parse::<i64>().unwrap_or(0));
    s.first = Some(s.first.map_or(pts, |f| f.min(pts)));
    s.last = s.last.max(pts.saturating_add(long));
    Some(())
}

/// Is all there that the parts should bring?
fn whole_film(parts: &[(&Ready, Container)], streams: &[Stream], len: u64) -> bool {
    // Broadcast packets are up to half filling at low rates.
    let least = |(r, c): &(&Ready, Container)| match c {
        Container::Ts => r.len / 4,
        _ => r.len / 2,
    };
    if len < parts.iter().map(least).sum() {
        return false;
    }
    let [a, b] = streams else {
        return parts.len() == 1 && streams.iter().any(|s| s.bytes > 0);
    };
    let (short, long) = (a.secs().min(b.secs()), a.secs().max(b.secs()));
    a.bytes > 0 && b.bytes > 0 && (long < 10.0 || short * 2.0 >= long)
}

/// Removes the unfinished file unless told that it is needed.
struct Unfinished<'a>(&'a Path);
impl Drop for Unfinished<'_> {
    fn drop(&mut self) {
        // The next start tries again.
        let _ = remove_if_there(self.0);
    }
}

fn arguments(
    parts: &[(&Ready, Container)],
    sound_only: bool,
    format: &str,
    limit: u64,
) -> Vec<OsString> {
    let mut a: Vec<String> = ["-nostdin", "-hide_banner", "-loglevel", "error", "-y"]
        .map(Into::into)
        .into();
    for (p, c) in parts {
        let (reader, names) = c.reader();
        a.extend(["-protocol_whitelist", "file", "-format_whitelist", names].map(Into::into));
        if *c == Container::Mp4 {
            // Parts of an MP4 may lie in other files.
            a.extend(["-enable_drefs", "0", "-use_absolute_path", "0"].map(Into::into));
        }
        a.extend(["-f", reader, "-i"].map(Into::into));
        a.push(format!("file:{}", p.name));
    }
    let maps: &[&str] = match (parts.len(), sound_only) {
        (1, true) => &["0:a:0"],
        (1, false) => &["0:V:0?", "0:a:0?"],
        _ => &["0:V:0", "1:a:0"],
    };
    let mut output = |more: &[&str]| {
        for m in maps {
            a.extend(["-map".into(), m.to_string()]);
        }
        a.extend(["-c", "copy"].iter().chain(more).map(|s| s.to_string()));
    };
    output(&["-f", "framecrc", "pipe:1"]);
    // Above our own limit, so that what it cuts off is seen to be too large.
    output(&[
        "-fs",
        &limit.saturating_add(4 * MARGIN).to_string(),
        "-f",
        format,
    ]);
    a.push(format!("file:{OUT}"));
    a.into_iter().map(Into::into).collect()
}

/// Makes the finished file of `parts`, which are complete and in the order of the choice.
pub fn join(
    dir: &Path,
    parts: &[Ready],
    choice: &Choice,
    ffmpeg: Option<&Path>,
    stop: &dyn Fn() -> bool,
) -> Result<Joined, EngineError> {
    let out = dir.join(OUT);
    remove_if_there(&out).map_err(|e| disk_err(&e))?;
    let mut known = vec![];
    for p in parts {
        match container(&dir.join(&p.name)).map_err(|e| disk_err(&e))? {
            Some(c) => known.push((p, c)),
            None => return Ok(Joined::Refused(NO_FILM)),
        }
    }
    let [(first, kind), rest @ ..] = &known[..] else {
        return Err(EngineError::StateCorrupt);
    };
    let own_ext = crate::filename::split_ext(&first.name)
        .1
        .trim_start_matches('.');
    let ext = if rest.is_empty() {
        own_ext
    } else {
        &choice.ext
    };
    let format = match ext {
        "mp4" | "m4a" | "m4v" => "mp4",
        "mov" => "mov",
        "mkv" => "matroska",
        "webm" => "webm",
        _ if rest.is_empty() => "",
        _ => return Err(EngineError::InvalidInput("video format".into())),
    };
    let whole = |r: &Ready| Ok(Joined::Done(r.clone()));
    if rest.is_empty() {
        // Playlists give a row of small films, or a TV stream under the name of an MP4.
        let odd = match kind {
            Container::Ts => true,
            Container::Mp4 => fragmented(&dir.join(&first.name)).unwrap_or(false),
            _ => false,
        };
        if !odd || !matches!(format, "mp4" | "mov") {
            return whole(first);
        }
    }
    let total: u64 = parts.iter().map(|p| p.len).sum();
    let limit = total.saturating_add(total / 10).saturating_add(MARGIN);
    if crate::winfs::free_space(dir).is_some_and(|f| f < limit) {
        return Err(EngineError::DiskFull);
    }
    let sound_only = choice.kind == Kind::Sound;
    // Dropped after ffmpeg is gone, whatever happens.
    let _unfinished = Unfinished(&out);
    let ran = match ffmpeg {
        Some(exe) => {
            let args = arguments(&known, sound_only, format, limit);
            run(dir, exe, &args, limit, stop)
        }
        None => own(dir, &known, sound_only, format, stop),
    };
    let streams = match ran {
        Ok(Ran::Done(s)) => s,
        Ok(Ran::Stopped) => return Ok(Joined::Stopped),
        Ok(Ran::Damaged) if !rest.is_empty() => return Ok(Joined::Refused(DAMAGED)),
        // It can be played as it is.
        Ok(Ran::Damaged) => return whole(first),
        Ok(Ran::TooLarge) | Err(EngineError::Video(_)) if rest.is_empty() => return whole(first),
        Ok(Ran::TooLarge) => return Ok(Joined::Refused(DAMAGED)),
        Err(e) => return Err(e),
    };
    let len = std::fs::metadata(&out).map_or(0, |m| m.len());
    if !whole_film(&known, &streams, len) {
        return match rest.is_empty() {
            true => whole(first),
            false => Ok(Joined::Refused(DAMAGED)),
        };
    }
    debug_assert!(known_ext(ext));
    let name = format!("v.{ext}");
    let end = || -> io::Result<u64> {
        let f = std::fs::OpenOptions::new().write(true).open(&out)?;
        f.sync_all()?;
        let len = f.metadata()?.len();
        drop(f);
        remove_if_there(&dir.join(&name))?;
        crate::winfs::move_no_replace(&out, &dir.join(&name))?;
        Ok(len)
    };
    match end().map_err(|e| disk_err(&e))? {
        0 => Err(failed("ffmpeg left an empty file")),
        len => Ok(Joined::Done(Ready { name, len })),
    }
}

/// Without ffmpeg.
fn own(
    dir: &Path,
    parts: &[(&Ready, Container)],
    sound_only: bool,
    format: &str,
    stop: &dyn Fn() -> bool,
) -> Result<Ran, EngineError> {
    let missing = Err(EngineError::Video(VideoError::FfmpegMissing));
    let known = |c: &Container| matches!(c, Container::Mp4 | Container::Matroska);
    if format != "mp4" || !parts.iter().all(|(_, c)| known(c)) {
        return missing;
    }
    // One part alone may have both in it, and one of them would get lost.
    if parts.len() == 1 && !sound_only {
        return missing;
    }
    let paths: Vec<_> = parts.iter().map(|(r, _)| dir.join(&r.name)).collect();
    let all: Vec<mux::Part> = (parts.iter().zip(&paths).enumerate())
        .map(|(i, ((_, c), path))| mux::Part {
            path,
            video: i == 0 && !sound_only,
            webm: *c == Container::Matroska,
        })
        .collect();
    match mux::mux(&all, &dir.join(OUT), stop) {
        // Every sample is known to be there; `whole_film` compares the lengths.
        Ok(secs) => Ok(Ran::Done(secs.into_iter().map(Stream::lasting).collect())),
        Err(mux::Fault::Stopped) => Ok(Ran::Stopped),
        Err(mux::Fault::Damaged) => Ok(Ran::Damaged),
        Err(mux::Fault::Unsupported) => missing,
        Err(mux::Fault::Io(e)) => Err(disk_err(&e)),
    }
}

fn run(
    dir: &Path,
    exe: &Path,
    args: &[OsString],
    limit: u64,
    stop: &dyn Fn() -> bool,
) -> Result<Ran, EngineError> {
    let work = Work(dir);
    work.prepare(stop)?;
    let out = dir.join(OUT);
    if stop() {
        return Ok(Ran::Stopped);
    }
    let env = environment(&dir.join("tmp"));
    let (tree, o, e) = proc::spawn(exe, args, dir, &env, vec![]).map_err(|e| disk_err(&e))?;
    let io = |e: io::Error| EngineError::Io(e.to_string());
    let streams = Arc::new(Mutex::new(vec![]));
    let s2 = streams.clone();
    let o = proc::read_lines(o, 256, move |l| {
        listed(&mut lock(&s2), l);
    })
    .map_err(io)?;
    let full = Arc::new(Mutex::new(false));
    let f2 = full.clone();
    let e = proc::read_lines(e, 1024, move |l| {
        *lock(&f2) |= l.to_lowercase().contains("no space left");
    })
    .map_err(io)?;
    // Through a handle, because the folder's own entry lags behind.
    let length = || {
        let m = File::open(&out).and_then(|f| f.metadata());
        m.map_or(0, |m| m.len())
    };
    let (mut size, mut alive) = (0, Instant::now());
    let code = loop {
        if let Some(c) = tree.exit_code() {
            break Some(c);
        }
        if stop() {
            break None;
        }
        let now = length();
        if now > limit {
            break None;
        }
        if now != size {
            (size, alive) = (now, Instant::now());
        }
        if alive.elapsed() > STALL {
            tree.kill();
            return Err(EngineError::Timeout);
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let gone = tree.kill();
    let read = o.finish().and(e.finish()).is_some();
    let _ = work.clean();
    match code {
        _ if length() > limit => Ok(Ran::TooLarge),
        None => Ok(Ran::Stopped),
        Some(0) if gone && read => Ok(Ran::Done(std::mem::take(&mut *lock(&streams)))),
        _ if *lock(&full) => Err(EngineError::DiskFull),
        _ => Err(failed("picture and sound could not be joined")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::util::testutil::TempDir;
    use std::fs;

    fn of(b: &[u8]) -> Option<Container> {
        let d = TempDir::new();
        let p = d.path().join("x");
        fs::write(&p, b).unwrap();
        container(&p).unwrap()
    }

    #[test]
    fn films() {
        let mut ts = vec![0u8; 188 * 4];
        (0..4).for_each(|i| ts[i * 188] = 0x47);
        let mut m2ts = vec![0u8; 192 * 4];
        (0..4).for_each(|i| m2ts[i * 192 + 4] = 0x47);
        // 128 kbit/s at 44.1 kHz: 417 bytes.
        let mut stray = b"ID3\x04\0\0\0\0\0\x02..\0\0junk".to_vec();
        for _ in 0..2 {
            stray.extend(b"\xFF\xFB\x90\x64");
            stray.resize(stray.len() + 413, 0x55);
        }
        for (b, c) in [
            (&b"\0\0\0\x18ftypisom\0\0\0\0isommp42"[..], Container::Mp4),
            (b"\0\0\0\x18stypmsdh\0\0\0\0msdhmsix", Container::Mp4),
            (b"\x1A\x45\xDF\xA3\x9Fwebm", Container::Matroska),
            (&ts, Container::Ts),
            (&m2ts, Container::Ts),
            (b"FLV\x01\x05\0\0\0\x09", Container::Flv),
            (b"OggS\0\x02", Container::Ogg),
            (b"\xFF\xF1\x50\x80\x43", Container::Aac),
            (b"\xFF\xFB\x90\x64", Container::Mp3),
            (b"ID3\x04\0\0\0\0\0\x02..\xFF\xF1\x50", Container::Aac),
            (b"ID3\x04\0\0\0\0\0\x02..\xFF\xFB\x50", Container::Mp3),
            (&stray, Container::Mp3),
        ] {
            assert_eq!(of(b), Some(c), "{b:?}");
        }
    }

    #[test]
    fn lists_and_texts_are_refused() {
        let long = [b'G'; 1000];
        for b in [
            &b""[..],
            b"\0",
            b"#EXTM3U\n#EXT-X-TARGETDURATION:1\nfile:///c:/x.ts\n",
            b"\n\n#EXTM3U",
            b"ffconcat version 1.0\nfile c:/x.mp4\n",
            b"<?xml version=\"1.0\"?><MPD xmlns=\"urn:mpeg:dash:schema:mpd:2011\">",
            b"\xEF\xBB\xBF<?xml version=\"1.0\"?><MPD>",
            b"<SmoothStreamingMedia>",
            b"[playlist]\nFile1=x",
            b"v=0\no=- 0 0 IN IP4 1.2.3.4",
            b"<html>",
            b"GIF89a",
            b"ID3\x04\0\0\0\0\0\x02..#EXTM3U",
            b"\0\0\0\x03ftyp#EXTM3U",
            b"\0\0\0\x18moox",
            b"RIFF....WEBP",
        ] {
            assert_eq!(of(b), None, "{b:?}");
        }
        // Text cannot pass as a TV stream by chance, but one of only "G" does: harmless, as
        // ffmpeg may then only read it as such.
        assert_eq!(of(&long), Some(Container::Ts));
    }

    #[test]
    fn headers() {
        let d = TempDir::new();
        let p = d.path().join("x");
        let head = b"\0\0\0\x0Cftypisom\0\0\0\x0Amoov..";
        let mut b = b"TSTSTSTS".to_vec();
        b.extend(head);
        b.extend(b"\0\0\0\x08moof");
        fs::write(&p, &b).unwrap();
        let mut f = File::open(&p).unwrap();
        assert_eq!(header_len(&mut f, 0).unwrap(), Some(0));
        assert_eq!(header_len(&mut f, 8).unwrap(), Some(22));
        assert_eq!(header_len(&mut f, 30).unwrap(), Some(0));
        fs::write(&p, &b[..30]).unwrap();
        let mut f = File::open(&p).unwrap();
        assert_eq!(header_len(&mut f, 8).unwrap(), None);
        fs::write(&p, &b[8..]).unwrap();
        assert!(fragmented(&p).unwrap());
        fs::write(&p, b"\0\0\0\x08ftyp\0\0\0\x08mdat\0\0\0\x08moof").unwrap();
        assert!(!fragmented(&p).unwrap());
    }

    #[test]
    fn packets_are_counted() {
        let mut v = vec![];
        for l in [
            "#format: frame checksums",
            "#tb 0: 1/1000",
            "#tb 1: 1/0",
            "#extradata 0:       39, 0x9b9b0ab4",
            "0,       -40,          0,       40,    46080, 0xe2ee6e32",
            "0,         0,         40,       40,        5, 0xe2ee6e32, F=0x0",
            "1,         0,     NOPTS,       40,        7, 0xe2ee6e32",
            "7,         0,         40,       40,        5, 0xe2ee6e32",
            "rubbish",
        ] {
            listed(&mut v, l);
        }
        assert_eq!(v.len(), 2);
        assert_eq!((v[0].bytes, v[1].bytes), (46085, 7));
        assert_eq!((v[0].secs(), v[1].secs()), (0.08, 0.0));
    }

    #[test]
    fn every_input_is_bound_to_its_kind() {
        let r = |n: &str| Ready {
            name: n.into(),
            len: 1,
        };
        let (a, b) = (r("v.f1.mp4"), r("v.f2.webm"));
        let v = arguments(
            &[(&a, Container::Mp4), (&b, Container::Matroska)],
            false,
            "matroska",
            1000,
        );
        let v: Vec<&str> = v.iter().map(|s| s.to_str().unwrap()).collect();
        let inputs: Vec<usize> = (0..v.len()).filter(|i| v[*i] == "-i").collect();
        assert_eq!(inputs.len(), 2);
        let mut from = 0;
        for i in inputs {
            for must in ["-f", "-format_whitelist", "-protocol_whitelist"] {
                assert!(v[from..i].contains(&must), "{must}");
            }
            assert!(v[i + 1].starts_with("file:v.f"));
            from = i;
        }
    }
}
