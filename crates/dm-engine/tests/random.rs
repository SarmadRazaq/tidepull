//! Random server faults, changed files, stops and restarts. Whatever happens, a file that
//! is reported complete is exactly one version of the server's file, never a mixture.
//!
//! Every case follows from its seed, except for timing. To repeat one:
//! `TIDEPULL_SEED=17 cargo test -p dm-engine --test random`
//!
//! Left out on purpose, because without ETag and Last-Modified nobody could notice them:
//! - A change that leaves the compared 64 bytes as they were. Versions here differ in every
//!   block of 8 bytes.
//! - Single bytes damaged on the way in data that is compared with nothing. Damage in the
//!   compared bytes has its own tests (`corrupted_overlap` and others).
//! - A file that changes back to an earlier version. Every version here is new.
//! - A change in the instant between a comparison and the data request after it. That order
//!   is only used when a server refuses the two requests together; see `quiet`.
mod common;
use common::*;
use dm_api::*;
use dm_testserver::{content, Resource};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

const CASES: u64 = 32;
const AT_ONCE: usize = 8;

struct Rng(u64);
impl Rng {
    fn below(&mut self, n: u64) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        (z ^ (z >> 31)) % n
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    /// ETag and date, both honest.
    Full,
    /// The same, but If-Range is ignored.
    IgnoresIfRange,
    DateOnly,
    /// No validators at all.
    Bare,
    /// Validators at first, none from the first change on.
    Vanishing,
}

/// Version `n` of the file.
fn version(f: &mut Resource, kind: Kind, base: u64, n: u64, size: u64) {
    f.seed = base + n;
    f.size = size;
    f.etag = Some(format!("\"{base:x}-{n}\""));
    f.last_modified = Some(format!("Tue, 01 Dec 2026 12:00:{n:02} GMT"));
    match kind {
        Kind::Bare => (f.etag, f.last_modified) = (None, None),
        Kind::Vanishing if n > 0 => (f.etag, f.last_modified) = (None, None),
        Kind::DateOnly => f.etag = None,
        _ => {}
    }
}

/// Waits until no request arrived for a moment, so that none is about to follow another.
fn quiet(r: &Rig) {
    let t = Instant::now();
    while t.elapsed() < Duration::from_secs(2)
        && r.server
            .log()
            .last()
            .is_some_and(|l| l.at.elapsed() < Duration::from_millis(25))
    {
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// Gets a download going again that waits for somebody.
fn nudge(r: &Rig, id: DownloadId) {
    match r.status(id) {
        Status::Stopped | Status::Failed(_) => r.send(Command::Resume(vec![id])),
        Status::WaitingUser => {
            r.mark();
            let prompt = r.events.borrow().iter().rev().find_map(|e| match e {
                Event::Prompt { prompt, id: i, .. } if *i == id => Some(*prompt),
                _ => None,
            });
            if let Some(prompt) = prompt {
                r.send(Command::Answer {
                    prompt,
                    answer: Answer::Restart,
                });
            }
        }
        _ => {}
    }
}

fn case(seed: u64) -> String {
    let mut g = Rng(seed.wrapping_mul(0xA24B_AED4_963E_E407));
    let kind = match seed % 5 {
        0 => Kind::Bare,
        1 => Kind::Vanishing,
        2 => Kind::Full,
        3 => Kind::IgnoresIfRange,
        _ => Kind::DateOnly,
    };
    let r = Rig::new();
    let mut size = 900_000 + g.below(900_000);
    let base = 1_000_000 * (seed + 1);
    let mut f = Resource::new(size, 0);
    version(&mut f, kind, base, 0, size);
    f.if_range = match kind {
        Kind::IgnoresIfRange => false,
        Kind::Vanishing => g.below(2) == 0,
        _ => true,
    };
    f.throttle = Some(150_000 + g.below(200_000));
    r.server.set("/x", f);
    let mut versions = vec![(base, size)];
    let id = r.add(r.item("/x", "x.bin"));
    let mut did = format!("{kind:?}:");
    for _ in 0..6 + g.below(8) {
        std::thread::sleep(Duration::from_millis(100 + g.below(900)));
        if r.status(id) == Status::Complete {
            break;
        }
        let what = g.below(10);
        did += &format!(" {what}");
        match what {
            0..=2 if versions.len() < 5 => {
                if g.below(4) == 0 {
                    size += g.below(50_000);
                }
                let n = versions.len() as u64;
                quiet(&r);
                r.server.edit("/x", |f| version(f, kind, base, n, size));
                versions.push((base + n, size));
            }
            3 | 4 => {
                let at = 70 + g.below(250_000);
                let times = 1 + g.below(3) as u32;
                r.server.edit("/x", |f| f.drop_after = Some((at, times)));
            }
            5 => {
                let status = [503, 429, 500][g.below(3) as usize];
                let after = [None, Some(1)][g.below(2) as usize];
                let times = 1 + g.below(3);
                r.server.edit("/x", |f| {
                    (0..times).for_each(|_| f.errors.push_back((status, after)))
                });
            }
            6 => {
                let most = 1 + g.below(3) as usize;
                r.server
                    .edit("/x", |f| f.max_connections = Some((most, 503, Some(1))));
            }
            7 => r.server.edit("/x", |f| f.wrong_start = 1),
            8 => {
                r.close();
                r.open();
            }
            _ => r.send(Command::Stop(vec![id])),
        }
        if g.below(3) > 0 {
            std::thread::sleep(Duration::from_millis(g.below(300)));
            nudge(&r, id);
        }
    }
    // The storm is over.
    r.server.edit("/x", |f| {
        f.throttle = None;
        f.drop_after = None;
        f.max_connections = None;
        f.errors.clear();
    });
    let t = Instant::now();
    while r.status(id) != Status::Complete {
        assert!(
            t.elapsed() < Duration::from_secs(40),
            "stuck at {:?}; {did}",
            r.status(id)
        );
        nudge(&r, id);
        std::thread::sleep(Duration::from_millis(50));
    }
    let got = std::fs::read(r.out().join("x.bin")).unwrap();
    let same = |(s, n): &(u64, u64)| got.len() as u64 == *n && got == content(*s, *n);
    if !versions.iter().any(same) {
        let share: Vec<usize> = versions
            .iter()
            .map(|(s, n)| {
                let all = content(*s, *n);
                got.iter().zip(&all).filter(|(a, b)| a != b).count()
            })
            .collect();
        panic!(
            "a mixture; bytes that differ from each version of {} bytes: {share:?}; {did}",
            got.len()
        );
    }
    assert_eq!(r.listing(), ["x.bin"], "{did}");
    format!("{did} ({} versions)", versions.len())
}

#[test]
fn complete_means_one_version() {
    let one = std::env::var("TIDEPULL_SEED")
        .ok()
        .and_then(|s| s.parse::<u64>().ok());
    let (first, last) = one.map_or((0, CASES), |s| (s, s + 1));
    let next = AtomicU64::new(first);
    let bad = std::sync::Mutex::new(Vec::new());
    std::thread::scope(|t| {
        for _ in 0..AT_ONCE {
            t.spawn(|| loop {
                let seed = next.fetch_add(1, Ordering::Relaxed);
                if seed >= last {
                    return;
                }
                match catch_unwind(AssertUnwindSafe(|| case(seed))) {
                    Ok(did) => println!("seed {seed}: {did}"),
                    Err(e) => {
                        let text = e
                            .downcast_ref::<String>()
                            .cloned()
                            .or(e.downcast_ref::<&str>().map(|s| s.to_string()));
                        bad.lock().unwrap().push((seed, text));
                    }
                }
            });
        }
    });
    let bad = bad.into_inner().unwrap();
    assert!(bad.is_empty(), "failed (seed, reason): {bad:#?}");
}
