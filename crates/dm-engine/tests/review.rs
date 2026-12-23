//! Regression tests for faults found in reviews of the engine; the numbers are the findings.
mod common;
use common::*;
use dm_api::*;
use dm_testserver::{content, Resource, TestServer};
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener};
use std::os::windows::fs::OpenOptionsExt;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

const MB: u64 = 1 << 20;

fn slow(size: u64, seed: u64, rate: u64) -> Resource {
    let mut f = Resource::new(size, seed);
    f.throttle = Some(rate);
    f
}

fn one(mut a: AddDownload) -> AddDownload {
    a.max_connections = Some(1);
    a
}

fn end(r: &Rig, from: usize, id: DownloadId) -> Status {
    r.wait_status(from, id, |s| {
        matches!(
            s,
            Status::Complete | Status::Failed(_) | Status::WaitingUser
        )
    })
}

fn bytes(r: &Rig, name: &str) -> Vec<u8> {
    std::fs::read(r.out().join(name)).unwrap()
}

/// Answers every connection with `f(number of the connection, stream)`.
fn raw(f: impl Fn(usize, &str, &mut std::net::TcpStream) + Send + Sync + 'static) -> SocketAddr {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = l.local_addr().unwrap();
    let f = Arc::new(f);
    std::thread::spawn(move || {
        for (i, c) in l.incoming().enumerate() {
            let Ok(mut c) = c else { return };
            let f = f.clone();
            std::thread::spawn(move || {
                let mut b = [0u8; 4096];
                let n = c.read(&mut b).unwrap_or(0);
                f(i, &String::from_utf8_lossy(&b[..n]), &mut c);
            });
        }
    });
    addr
}

const SIZE: u64 = 1_500_000;

fn strip(f: &mut Resource) {
    f.etag = None;
    f.last_modified = None;
}

/// A finished segment and a partial one, then the file changes behind our back.
fn half_done(r: &Rig, validators: bool, breaks: bool) -> DownloadId {
    let mut f = slow(SIZE, 1, 300_000);
    if !validators {
        strip(&mut f);
    }
    r.server.set("/a", f);
    let mut a = r.item("/a", "a.bin");
    a.max_connections = Some(2);
    let id = r.add(a);
    r.until("data", || r.downloaded(id) > 200_000);
    // Only later responses are slower, so the first segment finishes early.
    r.server.edit("/a", |f| {
        f.throttle = Some(50_000);
        if breaks {
            f.drop_after = Some((120_000, 1));
        }
    });
    r.until("a finished and a partial segment", || {
        let d = r.api().details(id).unwrap();
        let full = |s: &SegmentView| s.end == Some(s.start + s.done);
        d.segments.iter().any(full) && d.segments.iter().any(|s| s.done > 1000 && !full(s))
    });
    id
}

fn change(f: &mut Resource) {
    f.seed = 2;
    f.throttle = None;
    strip(f);
}

#[test]
fn f1_change_without_validators_after_stop() {
    let r = Rig::new();
    let id = half_done(&r, false, false);
    r.stop(id);
    r.server.edit("/a", change);
    let from = r.mark();
    r.send(Command::Resume(vec![id]));
    r.complete(from, id);
    r.check("a.bin", 2, SIZE);
}

#[test]
fn f1_change_without_validators_after_a_drop() {
    let r = Rig::new();
    let id = half_done(&r, false, true);
    r.server.edit("/a", change);
    r.complete(0, id);
    r.check("a.bin", 2, SIZE);
}

#[test]
fn f1_validators_disappear() {
    let r = Rig::new();
    let id = half_done(&r, true, false);
    r.stop(id);
    r.server.edit("/a", change);
    r.server.clear_log();
    let from = r.mark();
    r.send(Command::Resume(vec![id]));
    // The server said "changed" by answering If-Range with 200.
    let (p, kind) = r.prompt(from, id);
    assert!(matches!(kind, PromptKind::RemoteChanged { .. }), "{kind:?}");
    assert!(r.server.log().iter().all(|l| l.if_range.is_some()));
    let from = r.mark();
    r.send(Command::Answer {
        prompt: p,
        answer: Answer::Restart,
    });
    r.complete(from, id);
    r.check("a.bin", 2, SIZE);
}

/// Like the last one, but the server ignores If-Range and simply sends new bytes.
#[test]
fn f1_validators_disappear_and_if_range_is_ignored() {
    let r = Rig::new();
    let id = half_done(&r, true, false);
    r.stop(id);
    r.server.edit("/a", |f| {
        change(f);
        f.if_range = false;
    });
    let from = r.mark();
    r.send(Command::Resume(vec![id]));
    r.complete(from, id);
    r.check("a.bin", 2, SIZE);
}

/// Only finished and unstarted segments: nothing would be compared by itself.
#[test]
fn f1_unstarted_segment_is_checked_against_a_finished_one() {
    let r = Rig::new();
    let id = half_done(&r, false, false);
    r.close();
    // The partial segment loses its data, as after a crash before its first flush.
    let folder = r.data().join("downloads").join(id.0.to_string());
    std::fs::remove_file(folder.join("seg-1.tmp")).unwrap();
    r.server.edit("/a", change);
    r.open();
    assert!(r.info(id).downloaded > 0);
    let from = r.mark();
    r.send(Command::Resume(vec![id]));
    r.complete(from, id);
    r.check("a.bin", 2, SIZE);
}

/// The file changes while the first connection is still receiving the old version.
#[test]
fn f1_change_before_the_second_connection() {
    let r = Rig::new();
    let mut f = slow(SIZE, 1, 250_000);
    strip(&mut f);
    r.server.set("/a", f);
    let id = r.add(r.item("/a", "a.bin"));
    r.until("data", || r.downloaded(id) > 100_000);
    r.server.edit("/a", change);
    r.complete(0, id);
    let got = bytes(&r, "a.bin");
    assert!(
        got == content(1, SIZE) || got == content(2, SIZE),
        "mixture"
    );
}

/// Without validators nothing is wrong either, and the finished part is not fetched again.
#[test]
fn f1_unchanged_file_without_validators_resumes() {
    let r = Rig::new();
    let id = half_done(&r, false, false);
    r.stop(id);
    r.server.edit("/a", |f| f.throttle = None);
    r.server.clear_log();
    let from = r.mark();
    r.send(Command::Resume(vec![id]));
    r.complete(from, id);
    r.check("a.bin", 1, SIZE);
    assert!(!r.starts().contains(&0), "{:?}", r.starts());
}

#[test]
fn f1_endless_changes_end_in_an_error() {
    let r = Rig::new();
    r.settings(|s| s.max_retries = 50);
    let mut f = Resource::new(300_000, 8);
    strip(&mut f);
    f.drop_after = Some((100_000, u32::MAX));
    f.corrupt = u32::MAX;
    r.server.set("/a", f);
    let id = r.add(one(r.item("/a", "a.bin")));
    assert_eq!(r.failed(0, id), EngineError::DataMismatch);
    assert!(r.server.log().len() < 20);
    assert!(r.listing().is_empty());
}

fn shutdown_with_pending(commands: impl Fn(DownloadId) -> Vec<Command>) {
    let r = Rig::new();
    r.server.set("/a", slow(20 * MB, 4, 300_000));
    let id = r.add(one(r.item("/a", "a.bin")));
    r.until("data", || r.downloaded(id) > 100_000);
    let api = r.api();
    for c in commands(id) {
        r.send(c);
    }
    let t = Instant::now();
    api.shutdown();
    assert!(
        t.elapsed() < Duration::from_millis(1500),
        "{:?}",
        t.elapsed()
    );
    let seg = r.data().join(format!("downloads/{}/seg-0.tmp", id.0));
    let len = || std::fs::metadata(&seg).map_or(0, |m| m.len());
    let before = len();
    let requests = r.server.log().len();
    std::thread::sleep(Duration::from_millis(700));
    assert_eq!(len(), before, "still writing after shutdown");
    assert_eq!(r.server.log().len(), requests);
    drop(api);
    r.engine.borrow_mut().take();
    r.open();
    assert_eq!(r.status(id), Status::Stopped);
}

#[test]
fn f2_shutdown_with_a_pending_resume() {
    shutdown_with_pending(|i| vec![Command::Stop(vec![i]), Command::Resume(vec![i])]);
}
#[test]
fn f2_shutdown_with_a_pending_redownload() {
    shutdown_with_pending(|i| vec![Command::Redownload(vec![i])]);
}

#[test]
fn f3_fatal_error_on_an_extra_connection() {
    // A healthy server, except that the second request gets a redirect nobody can follow.
    let size = 1_000_000usize;
    let all = content(3, size as u64);
    let addr = raw(move |i, request, c| {
        if i == 1 {
            let _ = c.write_all(
                b"HTTP/1.1 302 X\r\nLocation: http://[::bad/\r\nContent-Length: 0\r\n\r\n",
            );
            return;
        }
        let range = request.split("bytes=").nth(1).unwrap();
        let from: usize = range.split('-').next().unwrap().parse().unwrap();
        let _ = write!(
            c,
            "HTTP/1.1 206 X\r\nETag: \"e\"\r\nContent-Range: bytes {from}-{}/{size}\r\n\
             Content-Length: {}\r\n\r\n",
            size - 1,
            size - from
        );
        for part in all[from..].chunks(25_000) {
            if c.write_all(part).is_err() {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    });
    let r = Rig::new();
    let mut a = r.item("/", "a.bin");
    a.request.url = format!("http://{addr}/x");
    let id = r.add(a);
    r.complete(0, id);
    r.check("a.bin", 3, size as u64);
}

#[test]
fn f3_broken_handshake_is_retried() {
    let r = Rig::new();
    r.settings(|s| s.max_retries = 2);
    let n = Arc::new(AtomicUsize::new(0));
    let m = n.clone();
    let addr = raw(move |_, _, _| {
        m.fetch_add(1, Ordering::SeqCst);
    });
    let mut a = r.item("/", "a.bin");
    a.request.url = format!("https://{addr}/x");
    let id = r.add(a);
    let e = r.failed(0, id);
    assert_eq!(n.load(Ordering::SeqCst), 3, "{e:?}");
}

#[test]
fn f4_long_retry_after_on_an_extra_connection() {
    let r = Rig::new();
    let mut f = slow(MB, 3, 250_000);
    f.max_connections = Some((1, 503, Some(20)));
    r.server.set("/a", f);
    let t = Instant::now();
    let id = r.add(r.item("/a", "a.bin"));
    r.complete(0, id);
    assert!(t.elapsed() < Duration::from_secs(12), "{:?}", t.elapsed());
    r.check("a.bin", 3, MB);
    assert!(
        r.server.log().len() <= 4,
        "the extra connection must respect Retry-After"
    );
}

#[test]
fn f5_redownload_never_touches_the_finished_file() {
    for p in [
        OnExisting::Overwrite,
        OnExisting::Fail,
        OnExisting::AutoRename,
    ] {
        let r = Rig::new();
        r.server.set("/a", Resource::new(50_000, 5));
        let mut a = r.item("/a", "a.bin");
        a.on_existing = p;
        let id = r.add(a);
        r.complete(0, id);
        std::fs::write(r.out().join("a.bin"), "edited").unwrap();
        // While the new copy is not there yet, the old one stays on record.
        r.server.edit("/a", |f| f.throttle = Some(20_000));
        let from = r.mark();
        r.send(Command::Redownload(vec![id]));
        r.wait_status(from, id, |s| *s == Status::Downloading);
        r.stop(id);
        let state = r.data().join(format!("downloads/{}/state.json", id.0));
        let v: serde_json::Value = serde_json::from_slice(&std::fs::read(state).unwrap()).unwrap();
        let old = v["finished"].as_str().map(std::path::PathBuf::from);
        assert_eq!(old, Some(r.out().join("a.bin")), "{p:?}");
        r.server.edit("/a", |f| f.throttle = None);
        let from = r.mark();
        r.send(Command::Resume(vec![id]));
        r.complete(from, id);
        assert_eq!(bytes(&r, "a.bin"), b"edited", "{p:?}");
        r.check("a (2).bin", 5, 50_000);
    }
}

#[test]
fn f6_stop_all_cancels_pending_restarts() {
    for resume in [false, true] {
        let r = Rig::new();
        r.server.set("/a", slow(20 * MB, 4, 300_000));
        let id = r.add(one(r.item("/a", "a.bin")));
        r.until("data", || r.downloaded(id) > 100_000);
        if resume {
            r.send(Command::Stop(vec![id]));
            r.send(Command::Resume(vec![id]));
        } else {
            r.send(Command::Redownload(vec![id]));
        }
        r.send(Command::StopAll);
        std::thread::sleep(Duration::from_millis(1200));
        assert_eq!(r.status(id), Status::Stopped);
        assert!(r.api().active_progress().is_empty());
    }
}

fn login(p: PromptId, password: &str, remember: bool) -> Command {
    Command::Answer {
        prompt: p,
        answer: Answer::Credentials {
            value: creds("ann", password),
            remember,
        },
    }
}

/// A redirect to another port of the same host, which wants a login of its own.
#[test]
fn f7_login_for_another_port() {
    let r = Rig::new();
    let other = TestServer::start().unwrap();
    let mut f = Resource::new(1000, 6);
    f.auth = Some(("ann".into(), "right".into()));
    other.set("/f", f);
    r.server.set("/a", Resource::redirect(302, other.url("/f")));
    let mut a = r.item("/a", "a.bin");
    a.request.credentials = Some(creds("ann", "origin-only"));
    let id = r.add(a);
    let (p, kind) = r.prompt(0, id);
    let port = other.port();
    assert!(
        matches!(&kind, PromptKind::AuthRequired { host, .. } if *host == format!("127.0.0.1:{port}")),
        "{kind:?}"
    );
    let from = r.mark();
    r.send(login(p, "wrong", false));
    let (p, _) = r.prompt(from, id);
    let from = r.mark();
    r.send(login(p, "right", false));
    assert_eq!(end(&r, from, id), Status::Complete);
    r.check("a.bin", 6, 1000);
    // The origin keeps getting its own login and never sees the other one.
    let mut sent: Vec<_> = r
        .server
        .log()
        .iter()
        .map(|l| l.authorization.clone())
        .collect();
    sent.dedup();
    assert_eq!(sent.len(), 1);
}

#[test]
fn f8_saved_logins_stay_with_their_port() {
    let r = Rig::new();
    let other = TestServer::start().unwrap();
    other.set("/f", Resource::new(1000, 6));
    r.server.set("/a", Resource::redirect(302, other.url("/f")));
    let site = |host: String, value| Command::SetSecret {
        slot: SecretSlot::Site { host },
        value,
    };
    // Without a port only the default ports are meant.
    r.send(site("127.0.0.1".into(), Some(creds("ann", "pw"))));
    let id = r.add(r.item("/a", "a.bin"));
    r.complete(0, id);
    let seen = |s: &TestServer| s.log().iter().any(|l| l.authorization.is_some());
    assert!(!seen(&r.server) && !seen(&other));
    // With a port, that port only.
    let here = format!("127.0.0.1:{}", r.server.port());
    r.send(site(here.clone(), Some(creds("ann", "pw"))));
    let from = r.mark();
    let id = r.add(r.item("/a", "b.bin"));
    r.complete(from, id);
    assert!(seen(&r.server) && !seen(&other));
    // And it can be forgotten the same way.
    r.send(site(here, None));
    r.server.clear_log();
    let from = r.mark();
    let id = r.add(r.item("/a", "c.bin"));
    r.complete(from, id);
    assert!(!seen(&r.server));
}

#[test]
fn f9_foreign_file_is_not_adopted() {
    let r = Rig::new();
    r.server.set("/a", Resource::new(50_000, 11));
    let target = r.out().join("a.bin");
    std::fs::write(&target, vec![b'o'; 50_000]).unwrap();
    let open = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(&target)
        .unwrap();
    let mut a = r.item("/a", "a.bin");
    a.on_existing = OnExisting::Overwrite;
    let id = r.add(a);
    let e = r.failed(0, id);
    assert!(
        matches!(e, EngineError::AccessDenied | EngineError::Io(_)),
        "{e:?}"
    );
    drop(open);
    for n in r.listing().iter().filter(|n| n.ends_with(".part")) {
        std::fs::remove_file(r.out().join(n)).unwrap();
    }
    let from = r.mark();
    r.send(Command::Resume(vec![id]));
    r.complete(from, id);
    r.check("a.bin", 11, 50_000);
}

/// A target that is open only for a moment does not fail the download.
#[test]
fn f9_open_target_is_waited_for() {
    let r = Rig::new();
    r.server.set("/a", Resource::new(50_000, 11));
    let target = r.out().join("a.bin");
    std::fs::write(&target, "old").unwrap();
    let open = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(&target)
        .unwrap();
    let mut a = r.item("/a", "a.bin");
    a.on_existing = OnExisting::Overwrite;
    let id = r.add(a);
    r.wait_status(0, id, |s| *s == Status::Assembling);
    std::thread::sleep(Duration::from_millis(800));
    drop(open);
    r.complete(0, id);
    r.check("a.bin", 11, 50_000);
}

#[test]
fn f10_leaving_the_queue_while_stopping() {
    let r = Rig::new();
    r.server.set("/a", slow(20 * MB, 4, 300_000));
    let mut a = r.item("/a", "a.bin");
    a.start = StartMode::Queue(QueueId(0));
    let id = r.add(a);
    r.send(Command::StartQueue(QueueId(0)));
    r.until("data", || r.downloaded(id) > 50_000);
    r.send(Command::StopQueue(QueueId(0)));
    r.send(Command::SetQueue {
        ids: vec![id],
        queue: None,
    });
    r.until("ended", || r.api().active_progress().is_empty());
    std::thread::sleep(Duration::from_millis(300));
    let i = r.info(id);
    assert_eq!((i.status, i.queue), (Status::Stopped, None));
}

#[test]
fn f11_content_encoding() {
    let r = Rig::new();
    let mut f = Resource::new(5000, 1);
    f.encoding = Some("gzip".into());
    r.server.set("/page", f.clone());
    r.server.set("/data.tar.gz", f.clone());
    f.content_type = Some("application/gzip".into());
    r.server.set("/typed", f.clone());
    f.content_type = None;
    f.encoding = Some("identity".into());
    r.server.set("/plain", f);
    let id = r.add(r.item("/page", "page.bin"));
    assert!(matches!(r.failed(0, id), EngineError::Protocol(_)));
    assert_eq!(r.server.log().len(), 1, "no point in trying again");
    assert!(matches!(
        r.probe(r.item("/page", "").request),
        Err(EngineError::Protocol(_))
    ));
    assert_eq!(r.listing(), Vec::<String>::new());
    for p in ["/data.tar.gz", "/typed", "/plain"] {
        let from = r.mark();
        let name = p.trim_start_matches('/');
        let id = r.add(r.item(p, name));
        assert_eq!(end(&r, from, id), Status::Complete, "{p}");
        r.check(name, 1, 5000);
    }
}

#[test]
fn f12_forgotten_login_is_not_used_even_if_the_backup_is_stuck() {
    let r = Rig::new();
    r.server.set("/a", Resource::new(1000, 1));
    let site = |value| Command::SetSecret {
        slot: SecretSlot::Site {
            host: format!("127.0.0.1:{}", r.server.port()),
        },
        value,
    };
    r.send(site(Some(creds("ann", "1"))));
    r.send(site(Some(creds("ann", "2"))));
    let bak = r.data().join("secrets.bak");
    r.until("backup", || bak.exists());
    let id = r.add(r.item("/a", "a.bin"));
    r.complete(0, id);
    assert!(r.server.log()[0].authorization.is_some());
    // Readable and writable by others, but not deletable.
    let stuck = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(3)
        .open(&bak)
        .unwrap();
    let from = r.mark();
    r.send(site(None));
    r.wait(from, |e| {
        matches!(e, Event::CommandFailed { .. }).then_some(())
    });
    r.server.clear_log();
    let id = r.add(r.item("/a", "b.bin"));
    r.complete(0, id);
    drop(stuck);
    assert!(r.server.log()[0].authorization.is_none());
}

/// Weak test in the first version: there the total was wrong as well.
#[test]
fn wrong_start_with_the_right_total() {
    let r = Rig::new();
    r.server.set("/a", slow(500_000, 7, 400_000));
    let id = r.add(one(r.item("/a", "a.bin")));
    r.until("data", || r.downloaded(id) > 150_000);
    r.stop(id);
    r.server.edit("/a", |f| {
        f.throttle = None;
        f.wrong_start = 2;
    });
    r.server.clear_log();
    let from = r.mark();
    r.send(Command::Resume(vec![id]));
    r.complete(from, id);
    r.check("a.bin", 7, 500_000);
    assert_eq!(r.server.log().len(), 3);
}

/// Several connections, and only one overlap is damaged once: nothing else is lost.
#[test]
fn damaged_overlap_with_several_connections() {
    let r = Rig::new();
    let id = half_done(&r, true, false);
    r.stop(id);
    r.server.edit("/a", |f| {
        f.throttle = None;
        f.corrupt = 1;
    });
    r.server.clear_log();
    let from = r.mark();
    r.send(Command::Resume(vec![id]));
    r.complete(from, id);
    r.check("a.bin", 1, SIZE);
    assert!(!r.starts().contains(&0), "the finished segment was kept");
}
