//! Puts picture and sound into one MP4 without any other program.
//!
//! It reads what the big sites send: MP4, in one piece or in many (DASH), and VP9 in WebM. The
//! pictures and sounds are copied as they are. Everything else is `Unsupported`, and then
//! ffmpeg may try, if there is one. The files come from the site: every number in them is checked
//! before use, and nothing they refer to is ever opened.
use std::fs::File;
use std::io::{self, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::Path;

/// Headers of a film of many hours have a few MB.
const MAX_HEADER: u64 = 128 << 20;
/// More than a day at 120 pictures per second.
const MAX_SAMPLES: usize = 12_000_000;
const MAX_FRAGMENTS: usize = 1_000_000;
/// The clock of the whole film.
const CLOCK: u32 = 1000;

#[derive(Debug)]
pub enum Fault {
    /// Nothing wrong with it, but not for us.
    Unsupported,
    Damaged,
    Stopped,
    Io(io::Error),
}
impl From<io::Error> for Fault {
    fn from(e: io::Error) -> Self {
        match e.kind() {
            io::ErrorKind::UnexpectedEof => Fault::Damaged,
            _ => Fault::Io(e),
        }
    }
}
type Res<T> = Result<T, Fault>;

#[derive(Clone, Copy, Debug, PartialEq)]
struct Sample {
    at: u64,
    size: u32,
    long: u32,
    /// Shown this much after its turn.
    shift: i32,
    key: bool,
}

#[derive(Debug)]
struct Track {
    video: bool,
    scale: u32,
    language: u16,
    /// Matrix, width and height of `tkhd`.
    shape: [u8; 44],
    /// The one entry of `stsd`.
    entry: Vec<u8>,
    samples: Vec<Sample>,
    /// Where in the track the film begins.
    start: i64,
    /// Seconds before the track begins.
    delay: f64,
}

impl Track {
    fn units(&self) -> u64 {
        self.samples.iter().map(|s| s.long as u64).sum()
    }
    /// The end of the last picture on the screen, which is not the last one in the file.
    fn shown_until(&self) -> i64 {
        let mut at = 0i64;
        let end = |s: &Sample| {
            let shown = at + s.shift as i64 + s.long as i64;
            at += s.long as i64;
            shown
        };
        self.samples.iter().map(end).max().unwrap_or(0)
    }
}

// ---- reading bytes ----

struct Bytes<'a>(&'a [u8]);
impl<'a> Bytes<'a> {
    fn take(&mut self, n: usize) -> Res<&'a [u8]> {
        let (a, b) = self.0.split_at_checked(n).ok_or(Fault::Damaged)?;
        self.0 = b;
        Ok(a)
    }
    fn array<const N: usize>(&mut self) -> Res<[u8; N]> {
        self.take(N)?.try_into().map_err(|_| Fault::Damaged)
    }
    fn u16(&mut self) -> Res<u16> {
        Ok(u16::from_be_bytes(self.array()?))
    }
    fn u32(&mut self) -> Res<u32> {
        Ok(u32::from_be_bytes(self.array()?))
    }
    fn u64(&mut self) -> Res<u64> {
        Ok(u64::from_be_bytes(self.array()?))
    }
    /// 4 or 8 bytes, as the version of a box says.
    fn wide(&mut self, version: u8) -> Res<u64> {
        match version {
            0 => Ok(self.u32()? as u64),
            _ => self.u64(),
        }
    }
    /// Version and flags.
    fn full(&mut self) -> Res<(u8, u32)> {
        let v = self.u32()?;
        Ok(((v >> 24) as u8, v & 0xFF_FFFF))
    }
    /// How many entries of `size` bytes follow. No more than there is room for.
    fn count(&mut self, size: usize) -> Res<usize> {
        let n = self.u32()? as usize;
        if n > MAX_SAMPLES || n.checked_mul(size).is_none_or(|l| l > self.0.len()) {
            return Err(Fault::Damaged);
        }
        Ok(n)
    }
    /// The next box: its type and what is in it.
    fn next(&mut self) -> Res<Option<([u8; 4], Bytes<'a>)>> {
        if self.0.len() < 8 {
            return Ok(None);
        }
        let all = self.0.len() as u64;
        let (size, kind) = (self.u32()? as u64, self.array()?);
        let (size, head) = match size {
            0 => (all, 8),
            1 => (self.u64()?, 16),
            n => (n, 8),
        };
        let n = size.checked_sub(head).ok_or(Fault::Damaged)?;
        let n = usize::try_from(n).map_err(|_| Fault::Damaged)?;
        Ok(Some((kind, Bytes(self.take(n)?))))
    }
    fn find(&self, kind: &[u8; 4]) -> Res<Option<Bytes<'a>>> {
        let mut b = Bytes(self.0);
        while let Some((k, inner)) = b.next()? {
            if &k == kind {
                return Ok(Some(inner));
            }
        }
        Ok(None)
    }
    fn must(&self, kind: &[u8; 4]) -> Res<Bytes<'a>> {
        self.find(kind)?.ok_or(Fault::Damaged)
    }
}

fn load(f: &mut File, at: u64, n: u64) -> Res<Vec<u8>> {
    if n > MAX_HEADER {
        return Err(Fault::Damaged);
    }
    f.seek(SeekFrom::Start(at))?;
    let mut v = vec![];
    f.take(n).read_to_end(&mut v)?;
    if v.len() as u64 != n {
        return Err(Fault::Damaged);
    }
    Ok(v)
}

// ---- MP4 ----

/// What the pieces of a track leave out.
#[derive(Clone, Copy, Default)]
struct Defaults {
    long: u32,
    size: u32,
    flags: u32,
}

fn is_key(flags: u32) -> bool {
    flags & 0x1_0000 == 0
}

fn read_mp4(p: &Path, video: bool, stop: &dyn Fn() -> bool) -> Res<Track> {
    let mut f = File::open(p)?;
    let len = f.metadata()?.len();
    let mut found: Option<(Track, u32, Defaults)> = None;
    let mut next = None;
    let (mut at, mut fragments) = (0u64, 0usize);
    while len - at >= 8 {
        let mut head = [0u8; 16];
        f.seek(SeekFrom::Start(at))?;
        f.read_exact(&mut head[..8])?;
        let mut b = Bytes(&head);
        let (size, kind): (u32, [u8; 4]) = (b.u32()?, b.array()?);
        let (size, skip) = match size {
            0 => (len - at, 8),
            1 => {
                f.read_exact(&mut head[8..])?;
                (Bytes(&head[8..]).u64()?, 16)
            }
            n => (n as u64, 8),
        };
        if size < skip || size > len - at {
            return Err(Fault::Damaged);
        }
        match &kind {
            // Playlists repeat it; the first one counts.
            b"moov" if found.is_none() => {
                let v = load(&mut f, at + skip, size - skip)?;
                found = Some(read_moov(Bytes(&v), video)?);
            }
            b"moof" => {
                let (t, id, d) = found.as_mut().ok_or(Fault::Damaged)?;
                let v = load(&mut f, at + skip, size - skip)?;
                read_moof(Bytes(&v), at, t, *id, *d, &mut next)?;
                fragments += 1;
                if fragments > MAX_FRAGMENTS {
                    return Err(Fault::Unsupported);
                }
                if stop() {
                    return Err(Fault::Stopped);
                }
            }
            _ => {}
        }
        at += size;
    }
    let t = found.ok_or(Fault::Damaged)?.0;
    check(t, len)
}

/// Nothing may lie outside the file, and there must be something.
fn check(t: Track, len: u64) -> Res<Track> {
    let inside = |s: &Sample| s.at.checked_add(s.size as u64).is_some_and(|e| e <= len);
    if t.samples.is_empty() || !t.samples.iter().all(inside) {
        return Err(Fault::Damaged);
    }
    Ok(t)
}

fn read_moov(moov: Bytes, video: bool) -> Res<(Track, u32, Defaults)> {
    let mut b = moov.must(b"mvhd")?;
    let version = b.full()?.0;
    b.take(if version == 0 { 8 } else { 16 })?;
    let clock = b.u32()?;
    let want: &[u8; 4] = if video { b"vide" } else { b"soun" };
    let mut all = Bytes(moov.0);
    while let Some((kind, trak)) = all.next()? {
        if &kind != b"trak" {
            continue;
        }
        let mdia = trak.must(b"mdia")?;
        let mut hdlr = mdia.must(b"hdlr")?;
        hdlr.take(8)?;
        if &hdlr.array::<4>()? != want {
            continue;
        }
        let (track, id) = read_trak(&trak, &mdia, video, clock)?;
        let mut d = Defaults::default();
        if let Some(mvex) = moov.find(b"mvex")? {
            let mut all = mvex;
            while let Some((kind, mut b)) = all.next()? {
                if &kind == b"trex" {
                    b.full()?;
                    if b.u32()? == id {
                        b.u32()?;
                        d = Defaults {
                            long: b.u32()?,
                            size: b.u32()?,
                            flags: b.u32()?,
                        };
                    }
                }
            }
        }
        return Ok((track, id, d));
    }
    Err(Fault::Unsupported)
}

fn read_trak(trak: &Bytes, mdia: &Bytes, video: bool, clock: u32) -> Res<(Track, u32)> {
    let mut b = trak.must(b"tkhd")?;
    let version = b.full()?.0;
    b.take(if version == 0 { 8 } else { 16 })?;
    let id = b.u32()?;
    // Reserved, length, reserved, layer, group, volume, reserved.
    b.take(if version == 0 { 8 } else { 12 } + 16)?;
    let shape = b.array()?;

    let mut b = mdia.must(b"mdhd")?;
    let version = b.full()?.0;
    b.take(if version == 0 { 8 } else { 16 })?;
    let scale = b.u32()?;
    b.wide(version)?;
    let language = b.u16()?;
    if scale == 0 {
        return Err(Fault::Damaged);
    }

    let stbl = mdia.must(b"minf")?.must(b"stbl")?;
    let mut b = stbl.must(b"stsd")?;
    b.full()?;
    if b.u32()? != 1 {
        return Err(Fault::Unsupported);
    }
    let size = Bytes(b.0).u32()? as usize;
    let mut entry = b.take(size)?.to_vec();
    if entry.len() < 16 {
        return Err(Fault::Damaged);
    }
    // Encrypted.
    if [b"encv", b"enca"].iter().any(|k| &entry[4..8] == *k) {
        return Err(Fault::Unsupported);
    }
    // The content lies in our own file, whatever this one said.
    entry[14..16].copy_from_slice(&[0, 1]);

    let (mut start, mut delay) = (0i64, 0.0);
    if let Some(mut b) = match trak.find(b"edts")? {
        Some(e) => e.find(b"elst")?,
        None => None,
    } {
        let version = b.full()?.0;
        let n = b.count(if version == 0 { 12 } else { 20 })?;
        let mut real = 0;
        for _ in 0..n {
            let long = b.wide(version)?;
            let from = match version {
                0 => b.u32()? as i32 as i64,
                _ => b.u64()? as i64,
            };
            let rate = b.u32()?;
            match from {
                -1 if real == 0 && clock > 0 => delay += long as f64 / clock as f64,
                0.. if rate == 0x1_0000 => {
                    real += 1;
                    start = from;
                }
                _ => return Err(Fault::Unsupported),
            }
        }
        if real > 1 {
            return Err(Fault::Unsupported);
        }
    }
    let samples = read_tables(&stbl)?;
    let t = Track {
        video,
        scale,
        language,
        shape,
        entry,
        samples,
        start,
        delay,
    };
    Ok((t, id))
}

/// The samples of a file in one piece. In many pieces, the tables are there but empty.
fn read_tables(stbl: &Bytes) -> Res<Vec<Sample>> {
    let mut b = stbl.must(b"stsz")?;
    b.full()?;
    let same = b.u32()?;
    let n = match same {
        0 => b.count(4)?,
        _ => b.u32()? as usize,
    };
    if n > MAX_SAMPLES {
        return Err(Fault::Damaged);
    }
    if n == 0 {
        return Ok(vec![]);
    }
    let mut v = Vec::with_capacity(n);
    for _ in 0..n {
        v.push(Sample {
            at: 0,
            size: if same == 0 { b.u32()? } else { same },
            long: 0,
            shift: 0,
            key: true,
        });
    }

    let mut b = stbl.must(b"stts")?;
    b.full()?;
    let mut i = 0;
    for _ in 0..b.count(8)? {
        let (k, long) = (b.u32()? as usize, b.u32()?);
        let end = i + k.min(n - i);
        v[i..end].iter_mut().for_each(|s| s.long = long);
        i = end;
    }
    if i < n {
        return Err(Fault::Damaged);
    }
    if let Some(mut b) = stbl.find(b"ctts")? {
        b.full()?;
        let mut i = 0;
        for _ in 0..b.count(8)? {
            // Version 0 is not negative by the book, but writers put such numbers there.
            let (k, shift) = (b.u32()? as usize, b.u32()? as i32);
            let end = i + k.min(n - i);
            v[i..end].iter_mut().for_each(|s| s.shift = shift);
            i = end;
        }
    }
    if let Some(mut b) = stbl.find(b"stss")? {
        b.full()?;
        v.iter_mut().for_each(|s| s.key = false);
        for _ in 0..b.count(4)? {
            let i = (b.u32()? as usize).checked_sub(1).ok_or(Fault::Damaged)?;
            v.get_mut(i).ok_or(Fault::Damaged)?.key = true;
        }
    }

    let mut chunks = vec![];
    if let Some(mut b) = stbl.find(b"stco")? {
        b.full()?;
        for _ in 0..b.count(4)? {
            chunks.push(b.u32()? as u64);
        }
    } else {
        let mut b = stbl.must(b"co64")?;
        b.full()?;
        for _ in 0..b.count(8)? {
            chunks.push(b.u64()?);
        }
    }
    let mut b = stbl.must(b"stsc")?;
    b.full()?;
    let mut runs = vec![];
    for _ in 0..b.count(12)? {
        runs.push((b.u32()? as usize, b.u32()? as usize));
        if b.u32()? != 1 {
            return Err(Fault::Unsupported);
        }
    }
    let (mut i, mut run) = (0, 0);
    for (c, at) in chunks.iter().enumerate() {
        while runs.get(run + 1).is_some_and(|r| r.0 <= c + 1) {
            run += 1;
        }
        let k = runs.get(run).filter(|r| r.0 <= c + 1);
        let k = k.ok_or(Fault::Damaged)?.1;
        let mut at = *at;
        let end = i + k.min(n - i);
        for s in &mut v[i..end] {
            s.at = at;
            at = at.checked_add(s.size as u64).ok_or(Fault::Damaged)?;
        }
        i = end;
    }
    if i < n {
        return Err(Fault::Damaged);
    }
    Ok(v)
}

/// Adds the samples of one piece. `next`: the time at which the last one ended.
fn read_moof(
    moof: Bytes,
    moof_at: u64,
    t: &mut Track,
    id: u32,
    d: Defaults,
    next: &mut Option<u64>,
) -> Res<()> {
    let mut all = moof;
    let mut end_of_last = moof_at;
    while let Some((kind, traf)) = all.next()? {
        if &kind != b"traf" {
            continue;
        }
        let mut b = traf.must(b"tfhd")?;
        let flags = b.full()?.1;
        let ours = b.u32()? == id;
        let base = match flags {
            f if f & 1 != 0 => b.u64()?,
            f if f & 0x2_0000 != 0 => moof_at,
            _ => end_of_last,
        };
        if flags & 2 != 0 && b.u32()? != 1 && ours {
            return Err(Fault::Unsupported);
        }
        let mut d = d;
        if flags & 8 != 0 {
            d.long = b.u32()?;
        }
        if flags & 0x10 != 0 {
            d.size = b.u32()?;
        }
        if flags & 0x20 != 0 {
            d.flags = b.u32()?;
        }
        if ours {
            if let Some(mut b) = traf.find(b"tfdt")? {
                let version = b.full()?.0;
                let begin = b.wide(version)?;
                begin_at(t, begin, next)?;
            }
        }
        let mut at = base;
        let mut runs = traf;
        while let Some((kind, mut b)) = runs.next()? {
            if &kind != b"trun" {
                continue;
            }
            let (_, flags) = b.full()?;
            let has = |bit: u32| flags & bit != 0;
            let per = [0x100, 0x200, 0x400, 0x800].iter().filter(|f| has(**f));
            let per = per.count() * 4;
            let n = b.u32()? as usize;
            if has(1) {
                let by = b.u32()? as i32 as i64;
                at = base.checked_add_signed(by).ok_or(Fault::Damaged)?;
            }
            let first = if has(4) { Some(b.u32()?) } else { None };
            let room = MAX_SAMPLES.saturating_sub(t.samples.len());
            if n > room || n * per > b.0.len() {
                return Err(Fault::Damaged);
            }
            for i in 0..n {
                let long = if has(0x100) { b.u32()? } else { d.long };
                let size = if has(0x200) { b.u32()? } else { d.size };
                let own = if has(0x400) { b.u32()? } else { d.flags };
                let shift = if has(0x800) { b.u32()? as i32 } else { 0 };
                if ours {
                    let flags = first.filter(|_| i == 0).unwrap_or(own);
                    t.samples.push(Sample {
                        at,
                        size,
                        long,
                        shift,
                        key: !t.video || is_key(flags),
                    });
                    *next = Some(next.unwrap_or(0).saturating_add(long as u64));
                }
                at = at.checked_add(size as u64).ok_or(Fault::Damaged)?;
            }
        }
        end_of_last = at;
    }
    Ok(())
}

/// A piece says when it begins. The sample before it lasts until then.
fn begin_at(t: &mut Track, begin: u64, next: &mut Option<u64>) -> Res<()> {
    match (*next, t.samples.last_mut()) {
        (Some(was), Some(last)) if was != begin => {
            let from = was.saturating_sub(last.long as u64);
            // Before the last one began: the pieces are out of order.
            let long = begin.checked_sub(from).ok_or(Fault::Damaged)?;
            last.long = u32::try_from(long).map_err(|_| Fault::Damaged)?;
        }
        (None, None) => t.delay += begin as f64 / t.scale as f64,
        _ => {}
    }
    *next = Some(begin);
    Ok(())
}

// ---- WebM ----

/// A number of 1 to 8 bytes, as EBML writes it. `None` for "unknown".
fn vint(b: &mut Bytes, keep_mark: bool) -> Res<Option<u64>> {
    let first = b.take(1)?[0];
    let more = first.leading_zeros() as usize;
    if more > 7 {
        return Err(Fault::Damaged);
    }
    let mut v = match keep_mark {
        true => first as u64,
        false => first as u64 & (0x7F >> more),
    };
    for x in b.take(more)? {
        v = v << 8 | *x as u64;
    }
    let unknown = !keep_mark && v == (1u64 << (7 * (more + 1))) - 1;
    Ok((!unknown).then_some(v))
}

fn element<'a>(b: &mut Bytes<'a>) -> Res<Option<(u64, Bytes<'a>)>> {
    if b.0.is_empty() {
        return Ok(None);
    }
    let id = vint(b, true)?.ok_or(Fault::Damaged)?;
    let n = vint(b, false)?.ok_or(Fault::Unsupported)?;
    let n = usize::try_from(n).map_err(|_| Fault::Damaged)?;
    Ok(Some((id, Bytes(b.take(n)?))))
}

fn uint(b: Bytes) -> Res<u64> {
    if b.0.len() > 8 {
        return Err(Fault::Damaged);
    }
    Ok(b.0.iter().fold(0, |v, x| v << 8 | *x as u64))
}

/// The one track of a WebM file, if it is VP9.
fn read_webm(p: &Path, stop: &dyn Fn() -> bool) -> Res<Track> {
    let mut f = File::open(p)?;
    let len = f.metadata()?.len();
    let mut at = 0u64;
    let mut scale = 1_000_000;
    let mut track: Option<(u64, u16, u16, [u8; 3])> = None;
    // Time, place, size, whether it stands alone.
    let mut blocks: Vec<(i64, u64, u32, bool)> = vec![];
    while at < len {
        let mut head = vec![];
        f.seek(SeekFrom::Start(at))?;
        (&mut f).take(12).read_to_end(&mut head)?;
        let mut b = Bytes(&head);
        let id = vint(&mut b, true)?.ok_or(Fault::Damaged)?;
        let size = vint(&mut b, false)?;
        let body = at + (head.len() - b.0.len()) as u64;
        // What is in it follows at once; its length is of no interest.
        if id == 0x1853_8067 {
            at = body;
            continue;
        }
        let size = size.ok_or(Fault::Unsupported)?;
        let end = body.checked_add(size).filter(|e| *e <= len);
        let end = end.ok_or(Fault::Damaged)?;
        match id {
            0x1549_A966 => {
                let v = load(&mut f, body, size)?;
                let mut b = Bytes(&v);
                while let Some((id, b)) = element(&mut b)? {
                    if id == 0x2A_D7B1 {
                        scale = uint(b)?;
                    }
                }
            }
            0x1654_AE6B if track.is_none() => {
                let v = load(&mut f, body, size)?;
                track = Some(webm_track(Bytes(&v))?);
            }
            0x1F43_B675 => {
                let number = track.ok_or(Fault::Damaged)?.0;
                let v = load(&mut f, body, size)?;
                cluster(&v, body, number, &mut blocks)?;
                if stop() {
                    return Err(Fault::Stopped);
                }
            }
            _ => {}
        }
        at = end;
    }
    let (_, w, h, colour) = track.ok_or(Fault::Damaged)?;
    // Whole units per second, or the clock would run wrong.
    if scale == 0 || 1_000_000_000 % scale != 0 {
        return Err(Fault::Unsupported);
    }
    let scale = u32::try_from(1_000_000_000 / scale).map_err(|_| Fault::Unsupported)?;
    let first = *blocks.first().ok_or(Fault::Damaged)?;
    let begin = load(&mut f, first.1, (first.2 as u64).min(16))?;
    let secs = (blocks.last().map_or(0, |b| b.0) - first.0).max(1) as f64 / scale as f64;
    let entry = vp9_entry(&begin, w, h, colour, (blocks.len() - 1) as f64 / secs)?;
    let mut samples = Vec::with_capacity(blocks.len());
    let mut usual = scale / 30;
    for (i, (time, at, size, key)) in blocks.iter().enumerate() {
        if let Some(n) = blocks.get(i + 1) {
            usual = u32::try_from(n.0 - time).map_err(|_| Fault::Damaged)?;
        }
        samples.push(Sample {
            at: *at,
            size: *size,
            long: usual,
            shift: 0,
            key: *key,
        });
    }
    let mut shape = [0u8; 44];
    // The matrix that changes nothing.
    for (i, v) in [(0, 0x1_0000u32), (16, 0x1_0000), (32, 0x4000_0000)] {
        shape[i..i + 4].copy_from_slice(&v.to_be_bytes());
    }
    shape[36..38].copy_from_slice(&w.to_be_bytes());
    shape[40..42].copy_from_slice(&h.to_be_bytes());
    let t = Track {
        video: true,
        scale,
        language: UNKNOWN_LANGUAGE,
        shape,
        entry,
        samples,
        start: 0,
        delay: first.0.max(0) as f64 / scale as f64,
    };
    check(t, len)
}

/// "und"
const UNKNOWN_LANGUAGE: u16 = 0x55C4;

/// Number, width, height, and primaries, transfer and matrix of the colours.
fn webm_track(mut all: Bytes) -> Res<(u64, u16, u16, [u8; 3])> {
    let mut found = None;
    while let Some((id, mut b)) = element(&mut all)? {
        if id != 0xAE {
            continue;
        }
        let (mut number, mut codec, mut w, mut h) = (0, vec![], 0, 0);
        // 2: "not said".
        let mut colour = [2u8; 3];
        while let Some((id, b)) = element(&mut b)? {
            match id {
                0xD7 => number = uint(b)?,
                0x86 => codec = b.0.to_vec(),
                // Compressed or encrypted.
                0x6D80 => return Err(Fault::Unsupported),
                0xE0 => {
                    let mut b = b;
                    while let Some((id, b)) = element(&mut b)? {
                        match id {
                            0xB0 => w = uint(b)?,
                            0xBA => h = uint(b)?,
                            0x55B0 => {
                                let mut b = b;
                                while let Some((id, b)) = element(&mut b)? {
                                    let i = match id {
                                        0x55BB => 0,
                                        0x55BA => 1,
                                        0x55B1 => 2,
                                        _ => continue,
                                    };
                                    colour[i] = u8::try_from(uint(b)?).unwrap_or(2);
                                }
                            }
                            _ => {}
                        }
                    }
                }
                _ => {}
            }
        }
        let codec = codec.strip_suffix(b"\0").unwrap_or(&codec);
        if codec != b"V_VP9" || found.is_some() {
            return Err(Fault::Unsupported);
        }
        let side = |n: u64| u16::try_from(n).ok().filter(|n| *n > 0);
        let (w, h) = side(w).zip(side(h)).ok_or(Fault::Damaged)?;
        found = Some((number, w, h, colour));
    }
    found.ok_or(Fault::Unsupported)
}

fn cluster(v: &[u8], at: u64, number: u64, out: &mut Vec<(i64, u64, u32, bool)>) -> Res<()> {
    let mut time = 0i64;
    let place = |b: &Bytes| at + (b.0.as_ptr() as usize - v.as_ptr() as usize) as u64;
    let mut block = |mut b: Bytes, time: i64, alone: Option<bool>| -> Res<()> {
        if vint(&mut b, false)? != Some(number) {
            return Ok(());
        }
        let after = b.u16()? as i16 as i64;
        let flags = b.take(1)?[0];
        // Several in one block, which nobody does with pictures.
        if flags & 6 != 0 {
            return Err(Fault::Unsupported);
        }
        let when = time.checked_add(after).ok_or(Fault::Damaged)?;
        if b.0.is_empty() || out.last().is_some_and(|l| l.0 > when) || out.len() >= MAX_SAMPLES {
            return Err(Fault::Damaged);
        }
        let size = u32::try_from(b.0.len()).map_err(|_| Fault::Damaged)?;
        out.push((when, place(&b), size, alone.unwrap_or(flags & 0x80 != 0)));
        Ok(())
    };
    let mut all = Bytes(v);
    while let Some((id, b)) = element(&mut all)? {
        match id {
            0xE7 => time = i64::try_from(uint(b)?).map_err(|_| Fault::Damaged)?,
            0xA3 => block(b, time, None)?,
            0xA0 => {
                let (mut b, mut inner, mut alone) = (b, None, true);
                while let Some((id, b)) = element(&mut b)? {
                    match id {
                        0xA1 => inner = Some(b),
                        0xFB => alone = false,
                        _ => {}
                    }
                }
                block(inner.ok_or(Fault::Damaged)?, time, Some(alone))?;
            }
            _ => {}
        }
    }
    Ok(())
}

/// Describes VP9 for MP4. What WebM does not say is in the first picture.
fn vp9_entry(first: &[u8], w: u16, h: u16, colour: [u8; 3], fps: f64) -> Res<Vec<u8>> {
    let mut at = 0;
    let mut bits = |n: usize| -> Res<u32> {
        let mut v = 0;
        for _ in 0..n {
            let b = first.get(at / 8).ok_or(Fault::Damaged)?;
            v = v << 1 | (b >> (7 - at % 8) & 1) as u32;
            at += 1;
        }
        Ok(v)
    };
    if bits(2)? != 2 {
        return Err(Fault::Damaged);
    }
    let profile = bits(1)? | bits(1)? << 1;
    if profile == 3 {
        bits(1)?;
    }
    // Shows an older picture; or not a whole one.
    if bits(1)? != 0 || bits(1)? != 0 {
        return Err(Fault::Unsupported);
    }
    bits(2)?;
    if bits(24)? != 0x49_8342 {
        return Err(Fault::Damaged);
    }
    let depth = match profile {
        2.. => 10 + 2 * bits(1)?,
        _ => 8,
    };
    let rgb = bits(3)? == 7;
    let full = rgb || bits(1)? == 1;
    let odd = profile & 1 == 1;
    let chroma = match (rgb, odd) {
        (true, _) => 3,
        (false, false) => 1,
        // 4:4:4, 4:2:2, 4:4:0
        (false, true) => match (bits(1)?, bits(1)?) {
            (0, 0) => 3,
            (1, 0) => 2,
            _ => return Err(Fault::Unsupported),
        },
    };
    // Smallest level for this many points in a picture and a second.
    const LEVELS: [(u8, u64, u64); 14] = [
        (10, 36_864, 829_440),
        (11, 73_728, 2_764_800),
        (20, 122_880, 4_608_000),
        (21, 245_760, 9_216_000),
        (30, 552_960, 20_736_000),
        (31, 983_040, 36_864_000),
        (40, 2_228_224, 83_558_400),
        (41, 2_228_224, 160_432_128),
        (50, 8_912_896, 311_951_360),
        (51, 8_912_896, 588_251_136),
        (52, 8_912_896, 1_176_502_272),
        (60, 35_651_584, 1_176_502_272),
        (61, 35_651_584, 2_353_004_544),
        (62, 35_651_584, 4_706_009_088),
    ];
    let points = w as u64 * h as u64;
    let rate = points as f64 * fps;
    let fits = |l: &&(u8, u64, u64)| points <= l.1 && rate <= l.2 as f64;
    let level = LEVELS.iter().find(fits).map_or(62, |l| l.0);

    let mut o = Out::default();
    o.put(b"vp09", |o| {
        o.0.extend([0, 0, 0, 0, 0, 0, 0, 1]);
        o.0.extend([0; 16]);
        o.0.extend(w.to_be_bytes());
        o.0.extend(h.to_be_bytes());
        // 72 dots per inch, one picture per sample, no name, 24 bits.
        o.u32(0x48_0000);
        o.u32(0x48_0000);
        o.u32(0);
        o.0.extend([0, 1]);
        o.0.extend([0; 32]);
        o.0.extend([0, 0x18, 0xFF, 0xFF]);
        o.put(b"vpcC", |o| {
            o.u32(1 << 24);
            let how = (depth as u8) << 4 | chroma << 1 | full as u8;
            o.0.extend([profile as u8, level, how]);
            o.0.extend(colour);
            o.0.extend([0, 0]);
        });
    });
    Ok(o.0)
}

// ---- writing ----

#[derive(Default)]
struct Out(Vec<u8>);
impl Out {
    fn u32(&mut self, v: u32) {
        self.0.extend(v.to_be_bytes());
    }
    fn u64(&mut self, v: u64) {
        self.0.extend(v.to_be_bytes());
    }
    fn all(&mut self, v: &[u32]) {
        v.iter().for_each(|v| self.u32(*v));
    }
    fn put(&mut self, kind: &[u8; 4], inner: impl FnOnce(&mut Out)) {
        let at = self.0.len();
        self.u32(0);
        self.0.extend(kind);
        inner(self);
        // Headers are far below 4 GB: `MAX_SAMPLES` sees to that.
        let n = (self.0.len() - at) as u32;
        self.0[at..at + 4].copy_from_slice(&n.to_be_bytes());
    }
    /// Runs of equal values.
    fn runs(&mut self, all: impl Iterator<Item = u32>) {
        let at = self.0.len();
        self.u32(0);
        let (mut n, mut run) = (0u32, None::<(u32, u32)>);
        for v in all {
            match &mut run {
                Some((k, x)) if *x == v => *k += 1,
                _ => {
                    if let Some((k, x)) = run.replace((1, v)) {
                        self.u32(k);
                        self.u32(x);
                        n += 1;
                    }
                }
            }
        }
        if let Some((k, x)) = run {
            self.u32(k);
            self.u32(x);
            n += 1;
        }
        self.0[at..at + 4].copy_from_slice(&n.to_be_bytes());
    }
}

/// Samples of one track that follow each other in the finished file.
struct Chunk {
    track: usize,
    from: usize,
    to: usize,
    bytes: u64,
    /// Seconds.
    time: f64,
}

/// Half a second of each in turn, so that a player never has to look far.
fn plan(tracks: &[Track]) -> Vec<Chunk> {
    let mut all = vec![];
    for (track, t) in tracks.iter().enumerate() {
        let most = (t.scale as u64 / 2).max(1);
        let (mut from, mut long, mut bytes, mut time) = (0, 0u64, 0u64, 0u64);
        for (i, s) in t.samples.iter().enumerate() {
            long += s.long as u64;
            bytes += s.size as u64;
            if long >= most || i + 1 == t.samples.len() {
                all.push(Chunk {
                    track,
                    from,
                    to: i + 1,
                    bytes,
                    time: t.delay + time as f64 / t.scale as f64,
                });
                time += long;
                (from, long, bytes) = (i + 1, 0, 0);
            }
        }
    }
    // Keeps the order of equal ones, so the picture comes first.
    all.sort_by(|a, b| a.time.total_cmp(&b.time));
    all
}

fn header(tracks: &[Track], chunks: &[Chunk], first: u64, large: bool) -> Res<Vec<u8>> {
    // Upwards, or the last sound would be cut.
    let clock =
        |units: u64, scale: u32| (units as u128 * CLOCK as u128).div_ceil(scale as u128) as u64;
    let shown: Vec<(u64, u64)> = tracks
        .iter()
        .map(|t| {
            let units = t.shown_until().saturating_sub(t.start).max(0) as u64;
            let delay = (t.delay * CLOCK as f64).round() as u64;
            (delay, clock(units, t.scale))
        })
        .collect();
    let long = shown.iter().map(|(a, b)| a + b).max().unwrap_or(0);
    if u32::try_from(long).is_err() {
        return Err(Fault::Unsupported);
    }
    let mut o = Out::default();
    o.put(b"ftyp", |o| {
        o.0.extend(b"isom\0\0\x02\0isomiso2mp41");
    });
    o.put(b"moov", |o| {
        o.put(b"mvhd", |o| {
            o.all(&[0, 0, 0, CLOCK, long as u32, 0x1_0000]);
            o.0.extend([1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
            o.all(&[0x1_0000, 0, 0, 0, 0x1_0000, 0, 0, 0, 0x4000_0000]);
            o.0.extend([0; 24]);
            o.u32(tracks.len() as u32 + 1);
        });
        for (i, t) in tracks.iter().enumerate() {
            o.put(b"trak", |o| {
                trak(o, t, i, shown[i], chunks, first, large);
            });
        }
    });
    Ok(o.0)
}

fn trak(
    o: &mut Out,
    t: &Track,
    i: usize,
    (delay, long): (u64, u64),
    chunks: &[Chunk],
    first: u64,
    large: bool,
) {
    o.put(b"tkhd", |o| {
        let all = (delay + long) as u32;
        o.all(&[3, 0, 0, i as u32 + 1, 0, all, 0, 0]);
        // Layer, group, volume.
        o.0.extend([0, 0, 0, 0]);
        o.0.extend(if t.video { [0; 4] } else { [1, 0, 0, 0] });
        o.0.extend(t.shape);
    });
    o.put(b"edts", |o| {
        o.put(b"elst", |o| {
            o.u32(1 << 24);
            o.u32(1 + (delay > 0) as u32);
            if delay > 0 {
                o.u64(delay);
                o.u64(u64::MAX);
                o.u32(0x1_0000);
            }
            o.u64(long);
            o.u64(t.start as u64);
            o.u32(0x1_0000);
        });
    });
    o.put(b"mdia", |o| {
        o.put(b"mdhd", |o| {
            o.u32(1 << 24);
            o.u64(0);
            o.u64(0);
            o.u32(t.scale);
            o.u64(t.units());
            o.0.extend(t.language.to_be_bytes());
            o.0.extend([0, 0]);
        });
        o.put(b"hdlr", |o| {
            o.u64(0);
            o.0.extend(if t.video { b"vide" } else { b"soun" });
            o.0.extend([0; 13]);
        });
        o.put(b"minf", |o| {
            match t.video {
                true => o.put(b"vmhd", |o| {
                    o.0.extend([0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0])
                }),
                false => o.put(b"smhd", |o| o.0.extend([0; 8])),
            }
            o.put(b"dinf", |o| {
                o.put(b"dref", |o| {
                    o.u32(0);
                    o.u32(1);
                    // "In this file."
                    o.put(b"url ", |o| o.u32(1));
                });
            });
            o.put(b"stbl", |o| tables(o, t, i, chunks, first, large));
        });
    });
}

fn tables(o: &mut Out, t: &Track, i: usize, chunks: &[Chunk], first: u64, large: bool) {
    let all = &t.samples;
    o.put(b"stsd", |o| {
        o.u32(0);
        o.u32(1);
        o.0.extend(&t.entry);
    });
    o.put(b"stts", |o| {
        o.u32(0);
        o.runs(all.iter().map(|s| s.long));
    });
    if all.iter().any(|s| s.shift != 0) {
        o.put(b"ctts", |o| {
            o.u32((all.iter().any(|s| s.shift < 0) as u32) << 24);
            o.runs(all.iter().map(|s| s.shift as u32));
        });
    }
    if !all.iter().all(|s| s.key) {
        o.put(b"stss", |o| {
            o.u32(0);
            o.u32(all.iter().filter(|s| s.key).count() as u32);
            for (i, _) in all.iter().enumerate().filter(|(_, s)| s.key) {
                o.u32(i as u32 + 1);
            }
        });
    }
    o.put(b"stsc", |o| {
        o.u32(0);
        let mut v: Vec<(u32, u32)> = vec![];
        for (n, c) in chunks.iter().filter(|c| c.track == i).enumerate() {
            let k = (c.to - c.from) as u32;
            if v.last().is_none_or(|l| l.1 != k) {
                v.push((n as u32 + 1, k));
            }
        }
        o.u32(v.len() as u32);
        for (n, k) in v {
            o.all(&[n, k, 1]);
        }
    });
    o.put(b"stsz", |o| {
        o.all(&[0, 0, all.len() as u32]);
        all.iter().for_each(|s| o.u32(s.size));
    });
    o.put(if large { b"co64" } else { b"stco" }, |o| {
        o.u32(0);
        o.u32(chunks.iter().filter(|c| c.track == i).count() as u32);
        let mut at = first;
        for c in chunks {
            if c.track == i {
                match large {
                    true => o.u64(at),
                    false => o.u32(at as u32),
                }
            }
            at += c.bytes;
        }
    });
}

/// One input: a file, whether its picture (else its sound) is wanted, and whether it is WebM.
pub struct Part<'a> {
    pub path: &'a Path,
    pub video: bool,
    pub webm: bool,
}

/// Writes `out`, which must not exist. Returns the seconds each track lasts.
pub fn mux(parts: &[Part], out: &Path, stop: &dyn Fn() -> bool) -> Res<Vec<f64>> {
    let mut tracks = vec![];
    for p in parts {
        tracks.push(match (p.webm, p.video) {
            (true, true) => read_webm(p.path, stop)?,
            (true, false) => return Err(Fault::Unsupported),
            (false, video) => read_mp4(p.path, video, stop)?,
        });
    }
    // A film may be cut from a longer one, whose clock went on.
    let first = tracks.iter().map(|t| t.delay).fold(f64::MAX, f64::min);
    tracks.iter_mut().for_each(|t| t.delay -= first);

    let chunks = plan(&tracks);
    let content: u64 = chunks.iter().map(|c| c.bytes).sum();
    // The places do not change the length of the header, only how they are written.
    let small = header(&tracks, &chunks, 0, false)?.len() as u64;
    let large = small + 16 + content > u32::MAX as u64;
    let len = match large {
        true => header(&tracks, &chunks, 0, true)?.len() as u64,
        false => small,
    };
    let head = header(&tracks, &chunks, len + 16, large)?;

    let mut inputs = vec![];
    for p in parts {
        inputs.push(File::open(p.path)?);
    }
    let file = File::options().write(true).create_new(true).open(out)?;
    let mut w = BufWriter::with_capacity(1 << 20, file);
    w.write_all(&head)?;
    w.write_all(&1u32.to_be_bytes())?;
    w.write_all(b"mdat")?;
    w.write_all(&(content + 16).to_be_bytes())?;
    let mut buf = vec![0u8; 1 << 20];
    for c in &chunks {
        if stop() {
            return Err(Fault::Stopped);
        }
        let all = &tracks[c.track].samples[c.from..c.to];
        let mut rest = all.iter().peekable();
        while let Some(s) = rest.next() {
            let mut n = s.size as u64;
            while let Some(more) = rest.next_if(|m| m.at == s.at + n) {
                n += more.size as u64;
            }
            let f = &mut inputs[c.track];
            f.seek(SeekFrom::Start(s.at))?;
            while n > 0 {
                let k = n.min(buf.len() as u64) as usize;
                f.read_exact(&mut buf[..k])?;
                w.write_all(&buf[..k])?;
                n -= k as u64;
            }
        }
    }
    w.into_inner().map_err(|e| e.into_error())?;
    let secs = |t: &Track| t.units() as f64 / t.scale as f64;
    Ok(tracks.iter().map(secs).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::util::testutil::TempDir;
    use std::fs;

    const GO: fn() -> bool = || false;

    /// A track with `n` samples of growing size, as DASH sends it.
    fn dash(video: bool, n: u32, begin: u64, more: impl FnOnce(&mut Out)) -> (Vec<u8>, Vec<u8>) {
        let mut o = Out::default();
        o.put(b"ftyp", |o| o.0.extend(b"dash\0\0\0\0iso6"));
        o.put(b"moov", |o| {
            o.put(b"mvhd", |o| {
                o.all(&[0, 0, 0, 1000, 0, 0x1_0000]);
                o.0.extend([0; 76]);
            });
            o.put(b"trak", |o| {
                o.put(b"tkhd", |o| {
                    o.all(&[3, 0, 0, 7, 0, 0, 0, 0, 0, 0]);
                    o.0.extend([9; 44]);
                });
                more(o);
                o.put(b"mdia", |o| {
                    o.put(b"mdhd", |o| o.all(&[0, 0, 0, 100, 0, 0x55C4_0000]));
                    o.put(b"hdlr", |o| {
                        o.u64(0);
                        o.0.extend(if video { b"vide" } else { b"soun" });
                        o.0.extend([0; 13]);
                    });
                    o.put(b"minf", |o| {
                        o.put(b"stbl", |o| {
                            o.put(b"stsd", |o| {
                                o.u32(0);
                                o.u32(1);
                                o.put(b"test", |o| o.0.extend([0, 0, 0, 0, 0, 0, 0, 9, 1, 2]));
                            });
                            o.put(b"stsz", |o| o.all(&[0, 0, 0]));
                        });
                    });
                });
            });
            o.put(b"mvex", |o| {
                o.put(b"trex", |o| {
                    o.all(&[0, 7, 1, 10, 0, 0x1_0000]);
                })
            });
        });
        let mut content = vec![];
        for (piece, ids) in (0..n).collect::<Vec<_>>().chunks(4).enumerate() {
            let data: Vec<Vec<u8>> = ids
                .iter()
                .map(|i| vec![*i as u8; *i as usize + 1])
                .collect();
            let at = o.0.len();
            let mut place = 0;
            o.put(b"moof", |o| {
                o.put(b"mfhd", |o| o.u64(piece as u64));
                o.put(b"traf", |o| {
                    o.put(b"tfhd", |o| o.all(&[0x2_0000, 7]));
                    o.put(b"tfdt", |o| {
                        o.u32(1 << 24);
                        o.u64(begin + piece as u64 * 40);
                    });
                    o.put(b"trun", |o| {
                        // Place, first flags, size, shift.
                        o.u32(1 << 24 | 0xA05);
                        o.u32(ids.len() as u32);
                        place = o.0.len();
                        o.u32(0);
                        o.u32(0x200_0000);
                        for (i, d) in data.iter().enumerate() {
                            o.u32(d.len() as u32);
                            o.u32(if i % 2 == 1 { -10i32 as u32 } else { 0 });
                        }
                    });
                });
            });
            let by = (o.0.len() + 8 - at) as u32;
            o.0[place..place + 4].copy_from_slice(&by.to_be_bytes());
            o.put(b"mdat", |o| data.iter().for_each(|d| o.0.extend(d)));
            content.extend(data.concat());
        }
        (o.0, content)
    }

    fn part(path: &Path, video: bool) -> Part<'_> {
        Part {
            path,
            video,
            webm: false,
        }
    }

    fn content(p: &Path, t: &Track) -> Vec<u8> {
        let b = fs::read(p).unwrap();
        let of = |s: &Sample| b[s.at as usize..][..s.size as usize].to_vec();
        t.samples.iter().flat_map(of).collect()
    }

    #[test]
    fn pieces_become_one_film() {
        let d = TempDir::new();
        let at = |n: &str| d.path().join(n);
        let edit = |o: &mut Out| {
            o.put(b"edts", |o| {
                o.put(b"elst", |o| o.all(&[0, 1, 0, 10, 0x1_0000]));
            })
        };
        let (v, v_all) = dash(true, 23, 500, edit);
        let (a, a_all) = dash(false, 30, 540, |_| ());
        fs::write(at("v"), &v).unwrap();
        fs::write(at("a"), &a).unwrap();
        let (vp, ap) = (at("v"), at("a"));
        let both = [part(&vp, true), part(&ap, false)];
        let secs = mux(&both, &at("o"), &GO).unwrap();
        assert_eq!(secs, [2.3, 3.0]);

        let o = at("o");
        for (video, all, p, delay) in [(true, v_all, &vp, 0.0), (false, a_all, &ap, 0.4)] {
            let old = read_mp4(p, video, &GO).unwrap();
            let new = read_mp4(&o, video, &GO).unwrap();
            assert_eq!(content(&o, &new), all);
            let bare = |t: &Track| -> Vec<Sample> {
                t.samples.iter().map(|s| Sample { at: 0, ..*s }).collect()
            };
            assert_eq!(bare(&new), bare(&old));
            assert_eq!(new.samples.iter().filter(|s| s.key).count() < 23, video);
            assert_eq!((new.start, new.delay), (old.start, delay));
            assert_eq!((new.shape, new.scale), (old.shape, 100));
            assert_eq!(new.entry[..14], old.entry[..14]);
            assert_eq!(new.entry[14..], [0, 1, 1, 2]);
        }
        // The film header comes first, so a player can begin at once.
        assert_eq!(&fs::read(&o).unwrap()[28 + 4..28 + 8], b"moov");
        // And what we wrote can go in again.
        let again = [part(&o, true), part(&o, false)];
        mux(&again, &at("o2"), &GO).unwrap();
        assert_eq!(fs::read(&o).unwrap(), fs::read(at("o2")).unwrap());

        assert!(matches!(
            mux(&both, &at("o3"), &|| true),
            Err(Fault::Stopped)
        ));
        let none = [part(&ap, true)];
        assert!(matches!(
            mux(&none, &at("o4"), &GO),
            Err(Fault::Unsupported)
        ));
    }

    /// Whatever a site sends: an answer, no panic and no endless work.
    #[test]
    fn damaged_files() {
        let (mp4, _) = dash(true, 9, 0, |_| ());
        let webm = webm(&[(0, true), (33, false), (66, false)]);
        let mut all = vec![];
        for (b, webm) in [(mp4, false), (webm, true)] {
            for i in 0..b.len() {
                for v in [0, 0x7F, 0xFF] {
                    let mut b = b.clone();
                    b[i] = v;
                    all.push((b, webm));
                }
                if i % 3 == 0 {
                    all.push((b[..i].to_vec(), webm));
                }
            }
            all.push((b, webm));
        }
        let run = |all: &[(Vec<u8>, bool)]| {
            let d = TempDir::new();
            let (p, o) = (d.path().join("x"), d.path().join("o"));
            let mut good = 0;
            for (b, webm) in all {
                fs::write(&p, b).unwrap();
                let _ = fs::remove_file(&o);
                let part = Part {
                    path: &p,
                    video: true,
                    webm: *webm,
                };
                match mux(&[part], &o, &GO) {
                    Ok(_) => good += 1,
                    Err(Fault::Io(e)) => panic!("{e}"),
                    Err(_) => {}
                }
            }
            good
        };
        let good: usize = std::thread::scope(|s| {
            let parts = all.chunks(all.len() / 8 + 1);
            let v: Vec<_> = parts.map(|c| s.spawn(|| run(c))).collect();
            v.into_iter().map(|t| t.join().unwrap()).sum()
        });
        assert!(good > 0 && good < all.len(), "{good}");
    }

    /// For films from outside: `TIDEPULL_MUX=picture;sound;result`. How they compare with what
    /// ffmpeg makes of them is told in docs/VIDEO.md.
    #[test]
    #[ignore = "needs files"]
    fn given_files() {
        let v = std::env::var("TIDEPULL_MUX").unwrap();
        let [v, a, o] = v.split(';').map(Path::new).collect::<Vec<_>>()[..] else {
            panic!("three names");
        };
        let mut both = [part(v, true), part(a, false)];
        both[0].webm = v.extension().is_some_and(|e| e == "webm");
        let t0 = std::time::Instant::now();
        println!("{:?} in {:?}", mux(&both, o, &GO).unwrap(), t0.elapsed());
    }

    fn webm(blocks: &[(i16, bool)]) -> Vec<u8> {
        fn el(id: &[u8], b: &[u8]) -> Vec<u8> {
            let mut v = id.to_vec();
            v.push(0x40 | (b.len() >> 8) as u8);
            v.push(b.len() as u8);
            v.extend(b);
            v
        }
        let video = [
            el(&[0xB0], &[2, 128]),
            el(&[0xBA], &[1, 104]),
            el(&[0x55, 0xB0], &el(&[0x55, 0xBB], &[9])),
        ];
        let entry = [
            el(&[0xD7], &[1]),
            el(&[0x86], b"V_VP9"),
            el(&[0xE0], &video.concat()),
        ];
        let mut cluster = el(&[0xE7], &[0]);
        for (t, key) in blocks {
            let mut b = vec![0x81];
            b.extend(t.to_be_bytes());
            b.push(if *key { 0x80 } else { 0 });
            b.extend([0x82, 0x49, 0x83, 0x42, 0x40, 0, 0, 0, 0, *t as u8]);
            cluster.extend(el(&[0xA3], &b));
        }
        let mut v = el(&[0x1A, 0x45, 0xDF, 0xA3], b"");
        // Of unknown length, as live writers leave it.
        v.extend([0x18, 0x53, 0x80, 0x67, 0xFF]);
        let info = el(&[0x2A, 0xD7, 0xB1], &[0x0F, 0x42, 0x40]);
        v.extend(el(&[0x15, 0x49, 0xA9, 0x66], &info));
        v.extend(el(&[0x16, 0x54, 0xAE, 0x6B], &el(&[0xAE], &entry.concat())));
        v.extend(el(&[0x1F, 0x43, 0xB6, 0x75], &cluster));
        v
    }

    #[test]
    fn vp9_from_webm() {
        let d = TempDir::new();
        let (p, o) = (d.path().join("x"), d.path().join("o"));
        fs::write(&p, webm(&[(0, true), (33, false), (66, false)])).unwrap();
        let part = Part {
            path: &p,
            video: true,
            webm: true,
        };
        mux(&[part], &o, &GO).unwrap();
        let t = read_mp4(&o, true, &GO).unwrap();
        let v: Vec<_> = t.samples.iter().map(|s| (s.size, s.long, s.key)).collect();
        assert_eq!(v, [(10, 33, true), (10, 33, false), (10, 33, false)]);
        assert_eq!(&t.entry[4..8], b"vp09");
        assert_eq!(t.entry[32..36], [2, 128, 1, 104]);
        // Profile 0, level 3, 8 bits, 4:2:0, limited range, wide colours.
        let c = &t.entry[t.entry.len() - 8..];
        assert_eq!(c, [0, 21, 0x82, 9, 2, 2, 0, 0]);
    }
}
