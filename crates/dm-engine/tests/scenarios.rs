//! The engine against a server that misbehaves in one way at a time.
mod common;
use common::*;
use dm_api::*;
use dm_testserver::{Length, Resource, TestServer};
use std::time::{Duration, Instant};

const MB: u64 = 1 << 20;

fn one(mut a: AddDownload) -> AddDownload {
    a.max_connections = Some(1);
    a
}

#[test]
fn many_connections_ramp_up_and_are_faster() {
    let r = Rig::new();
    let size = 3 * MB;
    let mut f = Resource::new(size, 11);
    f.throttle = Some(300_000);
    r.server.set("/a", f);
    let t0 = Instant::now();
    let id = r.add(r.item("/a", "a.bin"));
    r.until("4 connections", || {
        r.api()
            .active_progress()
            .iter()
            .any(|(i, p)| *i == id && p.connections >= 4)
    });
    let d = r.api().details(id).unwrap();
    assert!(d.segments.len() >= 4 && d.connections.len() >= 4);
    assert!(d.progress.rate > 0 && d.progress.eta_secs.is_some());
    r.complete(0, id);
    let took = t0.elapsed().as_secs_f64();
    r.check("a.bin", 11, size);
    assert!(took < 0.85 * size as f64 / 300_000.0, "took {took:.1} s");
    assert!(r.server.peak() >= 4);
    // 1, then 2 after two seconds, then 4 after two more.
    let at: Vec<f64> = r
        .server
        .log()
        .iter()
        .map(|l| l.at.duration_since(t0).as_secs_f64())
        .collect();
    assert!(at[0] < 1.5 && at[1] - at[0] >= 1.8, "{at:?}");
    assert!(at[2] - at[1] >= 1.8, "{at:?}");
}

#[test]
fn small_files() {
    let r = Rig::new();
    for size in [0u64, 1, 63, 64, 65, 23_363] {
        let path = format!("/s{size}");
        r.server.set(&path, Resource::new(size, size));
        let mut f = Resource::new(size, size);
        f.ranges = false;
        r.server.set(&format!("{path}n"), f);
        let id = r.add(r.item(&path, &format!("{size}.bin")));
        r.complete(0, id);
        r.check(&format!("{size}.bin"), size, size);
        let id = r.add(r.item(&format!("{path}n"), &format!("{size}n.bin")));
        r.complete(0, id);
        r.check(&format!("{size}n.bin"), size, size);
    }
}

#[test]
fn range_ignored_uses_one_connection() {
    let r = Rig::new();
    let mut f = Resource::new(2 * MB, 2);
    f.ranges = false;
    f.throttle = Some(700_000);
    r.server.set("/a", f);
    let id = r.add(r.item("/a", "a.bin"));
    r.complete(0, id);
    r.check("a.bin", 2, 2 * MB);
    assert_eq!(r.server.log().len(), 1);
    assert_eq!(r.info(id).resumable, Some(false));
}

#[test]
fn no_content_length() {
    let r = Rig::new();
    for (i, l) in [Length::Chunked, Length::Close].into_iter().enumerate() {
        let mut f = Resource::new(500_000, 3);
        f.ranges = false;
        f.length = l;
        f.throttle = Some(1_000_000);
        r.server.set("/a", f);
        r.server.clear_log();
        let name = format!("{i}.bin");
        let id = r.add(r.item("/a", &name));
        r.complete(0, id);
        r.check(&name, 3, 500_000);
        assert_eq!(r.server.log().len(), 1);
        assert_eq!(r.info(id).size, Some(500_000));
    }
}

/// A chunked body that is cut off must not pass for a complete file.
#[test]
fn cut_chunked_body_is_not_complete() {
    let r = Rig::new();
    let mut f = Resource::new(500_000, 4);
    f.ranges = false;
    f.length = Length::Chunked;
    f.drop_after = Some((200_000, 2));
    r.server.set("/a", f);
    let id = r.add(r.item("/a", "a.bin"));
    r.complete(0, id);
    r.check("a.bin", 4, 500_000);
    assert_eq!(r.server.log().len(), 3);
}

#[test]
fn dropped_connections_resume_with_overlap() {
    let r = Rig::new();
    let mut f = Resource::new(MB, 5);
    f.drop_after = Some((200_000, 4));
    f.throttle = Some(4_000_000);
    r.server.set("/a", f);
    let id = r.add(one(r.item("/a", "a.bin")));
    r.complete(0, id);
    r.check("a.bin", 5, MB);
    let s = r.starts();
    assert_eq!(s.len(), 5, "{s:?}");
    assert_eq!(s[0], 0);
    for w in s.windows(2) {
        // Each continues 64 bytes before what it had, never from the beginning.
        assert!(w[1] > w[0] && w[1] <= w[0] + 200_000 - 64, "{s:?}");
    }
    assert!(r.server.log()[1..]
        .iter()
        .all(|l| l.if_range.as_deref() == Some("\"5-100000\"")));
}

#[test]
fn drops_with_many_connections() {
    let r = Rig::new();
    let mut f = Resource::new(3 * MB, 6);
    f.throttle = Some(250_000);
    f.drop_after = Some((300_000, 6));
    r.server.set("/a", f);
    let id = r.add(r.item("/a", "a.bin"));
    r.complete(0, id);
    r.check("a.bin", 6, 3 * MB);
    assert!(r.server.peak() > 1);
}

/// Starts `/a`, stops it with some data, applies `change`, resumes.
fn stop_change_resume(r: &Rig, change: impl FnOnce(&mut Resource)) -> (DownloadId, usize) {
    let mut f = Resource::new(MB, 7);
    f.throttle = Some(400_000);
    r.server.set("/a", f);
    let id = r.add(one(r.item("/a", "a.bin")));
    r.until("some data", || r.downloaded(id) > 150_000);
    r.stop(id);
    assert!(r.info(id).downloaded > 150_000);
    r.server.edit("/a", |f| {
        f.throttle = None;
        change(f)
    });
    r.server.clear_log();
    let from = r.mark();
    r.send(Command::Resume(vec![id]));
    (id, from)
}

#[test]
fn stop_and_resume() {
    let r = Rig::new();
    let (id, from) = stop_change_resume(&r, |_| {});
    r.complete(from, id);
    r.check("a.bin", 7, MB);
    assert!(r.starts()[0] > 150_000 - 64);
}

#[test]
fn changed_remote_file_asks_then_restarts() {
    type Change = fn(&mut Resource);
    let cases: [(Change, bool, bool, Option<u64>); 3] = [
        (|f| f.etag = Some("\"new\"".into()), true, false, Some(MB)),
        (
            |f| {
                f.etag = None;
                f.last_modified = Some("Wed, 02 Dec 2026 12:00:00 GMT".into());
            },
            false,
            true,
            Some(MB),
        ),
        (
            |f| {
                f.size = MB + 5;
                f.if_range = false;
            },
            false,
            false,
            Some(MB + 5),
        ),
    ];
    for (change, etag, modified, size) in cases {
        let r = Rig::new();
        let (id, from) = stop_change_resume(&r, |f| {
            change(f);
            f.seed = 99;
        });
        let (p, kind) = r.prompt(from, id);
        match kind {
            PromptKind::RemoteChanged {
                old_size,
                new_size,
                etag_changed,
                modified_changed,
            } => {
                assert_eq!(old_size, Some(MB));
                assert_eq!(new_size, size);
                assert_eq!((etag_changed, modified_changed), (etag, modified));
            }
            k => panic!("{k:?}"),
        }
        assert_eq!(r.status(id), Status::WaitingUser);
        let from = r.mark();
        r.send(Command::Answer {
            prompt: p,
            answer: Answer::Restart,
        });
        r.complete(from, id);
        r.check("a.bin", 99, size.unwrap());
    }
}

#[test]
fn changed_remote_file_cancel_keeps_data() {
    let r = Rig::new();
    let (id, from) = stop_change_resume(&r, |f| f.etag = Some("\"new\"".into()));
    let (p, _) = r.prompt(from, id);
    let from = r.mark();
    r.send(Command::Answer {
        prompt: p,
        answer: Answer::Cancel,
    });
    r.wait_status(from, id, |s| *s == Status::Stopped);
    assert!(r.info(id).downloaded > 150_000);
    assert!(r.listing().is_empty());
    // The old version came back: the kept data is still good.
    r.server.edit("/a", |f| f.etag = Resource::new(MB, 7).etag);
    let from = r.mark();
    r.send(Command::Resume(vec![id]));
    r.complete(from, id);
    r.check("a.bin", 7, MB);
}

#[test]
fn server_stopped_supporting_ranges() {
    let r = Rig::new();
    let (id, from) = stop_change_resume(&r, |f| f.ranges = false);
    let (p, kind) = r.prompt(from, id);
    assert!(matches!(kind, PromptKind::CannotResume), "{kind:?}");
    // The wrong kind of answer changes nothing.
    let from = r.mark();
    r.send(Command::Answer {
        prompt: p,
        answer: Answer::Credentials {
            value: creds("a", "b"),
            remember: true,
        },
    });
    r.wait(from, |e| {
        matches!(
            e,
            Event::CommandFailed {
                error: EngineError::InvalidState,
                ..
            }
        )
        .then_some(())
    });
    r.send(Command::Answer {
        prompt: p,
        answer: Answer::Restart,
    });
    r.complete(from, id);
    r.check("a.bin", 7, MB);
}

#[test]
fn prompt_is_withdrawn() {
    let r = Rig::new();
    let (id, from) = stop_change_resume(&r, |f| f.etag = Some("\"new\"".into()));
    let (p, _) = r.prompt(from, id);
    r.stop(id);
    r.wait(from, |e| {
        matches!(e, Event::PromptWithdrawn(x) if *x == p).then_some(())
    });
}

#[test]
fn corrupted_overlap() {
    // (damaged resumes, requests from byte 0 expected, success)
    for (n, zeros, ok) in [(1, 2, true), (3, 4, true), (u32::MAX, 6, false)] {
        let r = Rig::new();
        r.settings(|s| s.max_retries = 50);
        let mut f = Resource::new(300_000, 8);
        f.drop_after = Some((100_000, u32::MAX));
        f.corrupt = n;
        r.server.set("/a", f);
        let id = r.add(one(r.item("/a", "a.bin")));
        if ok {
            r.complete(0, id);
            r.check("a.bin", 8, 300_000);
        } else {
            assert_eq!(r.failed(0, id), EngineError::DataMismatch);
            assert!(r.listing().is_empty());
        }
        let from_zero = r.starts().iter().filter(|s| **s == 0).count();
        assert_eq!(from_zero, zeros, "{n} times: {:?}", r.starts());
    }
}

#[test]
fn wrong_content_range() {
    let r = Rig::new();
    let mut f = Resource::new(200_000, 9);
    f.wrong_range = 2;
    r.server.set("/a", f);
    let id = r.add(r.item("/a", "a.bin"));
    r.complete(0, id);
    r.check("a.bin", 9, 200_000);
    let mut f = Resource::new(200_000, 9);
    f.wrong_range = u32::MAX;
    r.server.set("/b", f);
    let id = r.add(r.item("/b", "b.bin"));
    assert!(matches!(r.failed(0, id), EngineError::Protocol(_)));
    assert_eq!(r.listing(), ["a.bin"]);
}

/// Every resume names the wrong bytes: nothing of it may reach the file.
#[test]
fn wrong_content_range_while_resuming() {
    let r = Rig::new();
    let (id, from) = stop_change_resume(&r, |f| f.wrong_range = 2);
    let s = r.wait_status(from, id, |s| {
        matches!(
            s,
            Status::WaitingUser | Status::Complete | Status::Failed(_)
        )
    });
    // The total is off by one too, which looks like another file.
    assert_eq!(s, Status::WaitingUser);
    let from = r.mark();
    r.server.edit("/a", |f| f.wrong_range = 0);
    r.send(Command::Resume(vec![id]));
    r.complete(from, id);
    r.check("a.bin", 7, MB);
}

#[test]
fn ranges_refused_with_416() {
    let r = Rig::new();
    let mut f = Resource::new(200_000, 10);
    f.refuse_ranges = true;
    f.ranges = false;
    r.server.set("/a", f);
    let id = r.add(r.item("/a", "a.bin"));
    r.complete(0, id);
    r.check("a.bin", 10, 200_000);
}

#[test]
fn busy_server_is_retried_after_the_given_time() {
    let r = Rig::new();
    let mut f = Resource::new(200_000, 12);
    f.errors = [(429, Some(1)), (503, None), (500, None)].into();
    r.server.set("/a", f);
    let id = r.add(r.item("/a", "a.bin"));
    r.wait_status(0, id, |s| matches!(s, Status::WaitingRetry { .. }));
    r.complete(0, id);
    r.check("a.bin", 12, 200_000);
    let log = r.server.log();
    assert_eq!(log.len(), 4);
    assert!(log[1].at.duration_since(log[0].at) >= Duration::from_millis(950));
}

#[test]
fn final_and_exhausted_errors() {
    let r = Rig::new();
    let id = r.add(r.item("/missing", "a.bin"));
    assert_eq!(r.failed(0, id), EngineError::Http { status: 404 });
    assert_eq!(r.server.log().len(), 1);
    let mut f = Resource::new(10, 1);
    f.errors = std::iter::repeat_n((503, None), 100).collect();
    r.server.set("/b", f);
    r.server.clear_log();
    let id = r.add(r.item("/b", "b.bin"));
    assert_eq!(r.failed(0, id), EngineError::Http { status: 503 });
    assert_eq!(r.server.log().len(), 6, "one try and five retries");
    // Nothing listens there.
    let mut a = r.item("/", "c.bin");
    let port = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    };
    a.request.url = format!("http://127.0.0.1:{port}/x");
    r.settings(|s| s.max_retries = 0);
    let id = r.add(a);
    let e = r.failed(0, id);
    assert!(
        matches!(e, EngineError::Connect | EngineError::Timeout),
        "{e:?}"
    );
    assert!(r.listing().is_empty());
}

#[test]
fn refused_extra_connections_lower_the_cap() {
    let r = Rig::new();
    let mut f = Resource::new(4 * MB, 13);
    f.throttle = Some(300_000);
    f.max_connections = Some((2, 503, Some(1)));
    r.server.set("/a", f);
    let id = r.add(r.item("/a", "a.bin"));
    r.complete(0, id);
    r.check("a.bin", 13, 4 * MB);
    assert_eq!(r.server.peak(), 2);
    // One attempt at more, then it stays at two.
    assert!(r.server.log().len() <= 8, "{}", r.server.log().len());
}

#[test]
fn site_limit_applies() {
    let r = Rig::new();
    r.settings(|s| {
        s.site_limits = vec![SiteLimit {
            pattern: "127.0.*".into(),
            connections: 1,
        }]
    });
    let mut f = Resource::new(MB, 14);
    f.throttle = Some(350_000);
    r.server.set("/a", f);
    let id = r.add(r.item("/a", "a.bin"));
    r.complete(0, id);
    r.check("a.bin", 14, MB);
    assert_eq!(r.server.log().len(), 1);
}

#[test]
fn redirects() {
    let r = Rig::new();
    let other = TestServer::start().unwrap();
    other.set("/final.bin", Resource::new(100_000, 15));
    r.server.set("/1", Resource::redirect(301, "/2?x=y"));
    r.server.set("/2", Resource::redirect(302, "3"));
    r.server
        .set("/3", Resource::redirect(307, other.url("/final.bin")));
    let mut a = r.item("/1", "a.bin");
    a.request.credentials = Some(creds("ann", "secret"));
    a.request.referer = Some("http://127.0.0.1/page".into());
    let spec = a.request.clone();
    let id = r.add(a);
    r.complete(0, id);
    r.check("a.bin", 15, 100_000);
    // The first site gets the credentials, the other one never does.
    assert!(r.server.log().iter().all(|l| l.authorization.is_some()));
    assert!(other.log().iter().all(|l| l.authorization.is_none()));
    assert_eq!(other.log()[0].referer.as_deref(), Some("http://127.0.0.1/"));
    let p = r.probe(spec).unwrap();
    assert_eq!(p.final_url, other.url("/final.bin"));
    assert_eq!(p.file_name, "final.bin");
    assert_eq!((p.size, p.resumable), (Some(100_000), true));

    r.server.set("/loop", Resource::redirect(302, "/loop"));
    r.server.clear_log();
    let id = r.add(r.item("/loop", "l.bin"));
    assert_eq!(r.failed(0, id), EngineError::TooManyRedirects);
    assert_eq!(r.server.log().len(), 11);
    r.server.set(
        "/file",
        Resource::redirect(302, "file:///C:/Windows/win.ini"),
    );
    let id = r.add(r.item("/file", "f.bin"));
    assert_eq!(r.failed(0, id), EngineError::UnsupportedScheme);
    assert_eq!(r.listing(), ["a.bin"]);
}

#[test]
fn authentication() {
    let r = Rig::new();
    let mut f = Resource::new(100_000, 16);
    f.auth = Some(("ann".into(), "s3cret-pw".into()));
    r.server.set("/a", f.clone());
    let id = r.add(r.item("/a", "a.bin"));
    let (p, kind) = r.prompt(0, id);
    match kind {
        PromptKind::AuthRequired { host, realm, proxy } => {
            assert_eq!(host, format!("127.0.0.1:{}", r.server.port()));
            assert_eq!(realm.as_deref(), Some("test realm"));
            assert!(!proxy);
        }
        k => panic!("{k:?}"),
    }
    assert_eq!(
        r.probe(r.item("/a", "").request).unwrap_err(),
        EngineError::AuthRequired
    );
    let answer = |p, pw: &str| {
        let from = r.mark();
        r.send(Command::Answer {
            prompt: p,
            answer: Answer::Credentials {
                value: creds("ann", pw),
                remember: pw.starts_with("s3"),
            },
        });
        from
    };
    let from = answer(p, "wrong-pw");
    let (p, _) = r.prompt(from, id);
    let from = answer(p, "s3cret-pw");
    r.complete(from, id);
    r.check("a.bin", 16, 100_000);

    // Remembered, also after a restart, and never readable on disk.
    r.close();
    r.open();
    let id = r.add(r.item("/a", "b.bin"));
    r.complete(0, id);
    let mut c = r.item("/a", "c.bin");
    c.request.url = c.request.url.replace("//", "//ann:s3cret-pw@");
    let id = r.add(c);
    r.complete(0, id);
    assert!(!r.info(id).url.contains("ann"));
    r.close();
    for (p, b) in all_files(&r.data()) {
        for needle in ["s3cret-pw", "wrong-pw", "YW5uOnMz"] {
            let found = b.windows(needle.len()).any(|w| w == needle.as_bytes());
            assert!(!found, "{needle} in {p:?}");
        }
    }
    let shown = format!("{:?}", r.events.borrow());
    assert!(!shown.contains("s3cret") && !shown.contains("wrong-pw"));

    // Forgetting works.
    r.open();
    r.send(Command::SetSecret {
        slot: SecretSlot::Site {
            host: format!("127.0.0.1:{}", r.server.port()),
        },
        value: None,
    });
    let from = r.mark();
    let id = r.add(r.item("/a", "d.bin"));
    let (p, _) = r.prompt(from, id);
    r.send(Command::Answer {
        prompt: p,
        answer: Answer::Cancel,
    });
    assert_eq!(r.failed(from, id), EngineError::AuthRequired);
    // Digest is not supported: no endless questions.
    f.digest_only = true;
    r.server.set("/d", f);
    let id = r.add(r.item("/d", "e.bin"));
    assert_eq!(r.failed(0, id), EngineError::AuthRequired);
}

#[test]
fn authenticated_proxy() {
    let r = Rig::new();
    let proxy = TestServer::start().unwrap();
    proxy.enable_proxy(Some(("bob".into(), "pr0xy".into())));
    r.server.set("/a", Resource::new(300_000, 17));
    r.settings(|s| {
        s.proxy = ProxyMode::Http {
            host: "127.0.0.1".into(),
            port: proxy.port(),
        }
    });
    let id = r.add(r.item("/a", "a.bin"));
    let (p, kind) = r.prompt(0, id);
    assert!(
        matches!(&kind, PromptKind::AuthRequired { proxy: true, host, .. } if host == "127.0.0.1"),
        "{kind:?}"
    );
    assert!(r.server.log().is_empty(), "went around the proxy");
    let from = r.mark();
    r.send(Command::Answer {
        prompt: p,
        answer: Answer::Credentials {
            value: creds("bob", "pr0xy"),
            remember: false,
        },
    });
    r.complete(from, id);
    r.check("a.bin", 17, 300_000);
    // The site never sees the proxy's credentials.
    assert!(r.server.log().iter().all(|l| l.authorization.is_none()));
}

#[test]
fn hostile_names_stay_in_the_folder() {
    let r = Rig::new();
    let mut f = Resource::new(1000, 18);
    f.disposition = Some(b"attachment; filename=\"..\\..\\evil.exe\"".to_vec());
    r.server.set("/a", f);
    let p = r.probe(r.item("/a", "").request).unwrap();
    assert_eq!(p.file_name, "evil.exe");
    assert_eq!(p.category, Category::Programs);
    assert_eq!(p.suggested_dir, r.out().join("programs"));
    assert!(!p.suggested_dir.exists(), "a probe must not create folders");
    for (name, expect) in [
        ("..\\..\\up.bin", "up.bin"),
        ("C:\\abs.bin", "abs.bin"),
        ("nul", "_nul"),
        ("a.txt:ads", "a.txt_ads"),
        ("..", "a"),
    ] {
        let id = r.add(r.item("/a", name));
        r.complete(0, id);
        r.check(expect, 18, 1000);
        assert_eq!(r.info(id).file_name, expect);
    }
    assert_eq!(r.listing().len(), 5);
    let mut around: Vec<_> = std::fs::read_dir(r.dir.path())
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    around.sort();
    assert_eq!(around, ["data", "out"]);
}

#[test]
fn existing_files_are_safe() {
    let r = Rig::new();
    r.server.set("/a", Resource::new(50_000, 19));
    let mine = r.out().join("a.bin");
    std::fs::write(&mine, "mine").unwrap();
    let id = r.add(r.item("/a", "a.bin"));
    r.complete(0, id);
    r.check("a (2).bin", 19, 50_000);
    let mut a = r.item("/a", "A.BIN");
    a.on_existing = OnExisting::Fail;
    assert_eq!(r.try_add(a.clone()).unwrap_err(), EngineError::FileExists);

    // Appears while the download is running.
    r.server.edit("/a", |f| f.throttle = Some(50_000));
    for (policy, name) in [
        (OnExisting::Fail, "f.bin"),
        (OnExisting::AutoRename, "g.bin"),
    ] {
        let mut a = r.item("/a", name);
        a.on_existing = policy;
        let from = r.mark();
        let id = r.add(a);
        r.wait_status(from, id, |s| *s == Status::Downloading);
        std::fs::write(r.out().join(name), "late").unwrap();
        if policy == OnExisting::Fail {
            assert_eq!(r.failed(from, id), EngineError::FileExists);
            r.send(Command::Delete {
                ids: vec![id],
                files: DeleteFiles::TempAndFinished,
            });
            r.wait(from, |e| matches!(e, Event::Removed(_)).then_some(()));
        } else {
            r.complete(from, id);
            r.check("g (2).bin", 19, 50_000);
        }
        assert_eq!(std::fs::read(r.out().join(name)).unwrap(), b"late");
    }
    assert_eq!(std::fs::read(&mine).unwrap(), b"mine");
    r.server.edit("/a", |f| f.throttle = None);
    let mut a = r.item("/a", "a.bin");
    a.on_existing = OnExisting::Overwrite;
    let from = r.mark();
    let id = r.add(a);
    r.complete(from, id);
    assert_eq!(std::fs::read(&mine).unwrap().len(), 50_000);
}

#[test]
fn two_downloads_of_one_name() {
    let r = Rig::new();
    let mut f = Resource::new(100_000, 20);
    f.throttle = Some(200_000);
    r.server.set("/a", f);
    let a = r.add(r.item("/a", "a.bin"));
    let b = r.add(r.item("/a", "a.bin"));
    r.complete(0, a);
    r.complete(0, b);
    r.check("a.bin", 20, 100_000);
    r.check("a (2).bin", 20, 100_000);
}

#[test]
fn silent_server_times_out_and_continues() {
    let r = Rig::new();
    r.settings(|s| s.read_timeout_secs = 1);
    let mut f = Resource::new(200_000, 21);
    f.stall_after = Some(120_000);
    r.server.set("/a", f);
    let id = r.add(one(r.item("/a", "a.bin")));
    r.complete(0, id);
    r.check("a.bin", 21, 200_000);
    assert!(r.starts()[1] >= 60_000);
}

#[test]
fn stop_and_shutdown_are_quick_when_stalled() {
    let r = Rig::new();
    r.settings(|s| s.read_timeout_secs = 60);
    let mut f = Resource::new(200_000, 22);
    f.stall_after = Some(100_000);
    r.server.set("/a", f.clone());
    f.stall_after = Some(0);
    r.server.set("/b", f);
    let id = r.add(r.item("/a", "a.bin"));
    let id2 = r.add(r.item("/b", "b.bin"));
    r.until("data", || r.downloaded(id) == 100_000);
    let t = Instant::now();
    r.stop(id);
    r.stop(id2);
    assert!(
        t.elapsed() < Duration::from_millis(1000),
        "{:?}",
        t.elapsed()
    );
    let from = r.mark();
    r.send(Command::Resume(vec![id, id2]));
    r.wait_status(from, id, |s| *s == Status::Downloading);
    std::thread::sleep(Duration::from_millis(200));
    let t = Instant::now();
    r.close();
    assert!(
        t.elapsed() < Duration::from_millis(1500),
        "{:?}",
        t.elapsed()
    );
}

/// Windows tries a closed port for about two seconds, and that cannot be interrupted.
#[test]
fn stop_is_quick_while_connecting() {
    let r = Rig::new();
    let addr = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap()
    };
    let mut a = r.item("/", "a.bin");
    a.request.url = format!("http://{addr}/x");
    let id = r.add(a);
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(r.status(id), Status::Connecting);
    let t = Instant::now();
    r.stop(id);
    let took = t.elapsed();
    assert!(took < Duration::from_millis(1100), "{took:?}");
    // The attempt really was still going on: stopping had to give up on it.
    assert!(took > Duration::from_millis(500), "{took:?}");
}

/// A server that accepts and never answers.
#[test]
fn stop_is_quick_while_waiting_for_an_answer() {
    let r = Rig::new();
    r.settings(|s| s.read_timeout_secs = 60);
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let mut a = r.item("/", "a.bin");
    a.request.url = format!("http://{}/x", l.local_addr().unwrap());
    let id = r.add(a);
    std::thread::sleep(Duration::from_millis(300));
    let t = Instant::now();
    r.stop(id);
    assert!(t.elapsed() < Duration::from_secs(1), "{:?}", t.elapsed());
}

#[test]
fn probe_can_be_cancelled() {
    let r = Rig::new();
    let mut f = Resource::new(10, 1);
    f.errors = [(503, None)].into();
    r.server.set("/e", f);
    assert_eq!(
        r.probe(r.item("/e", "").request).unwrap_err(),
        EngineError::Http { status: 503 }
    );
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let from = r.mark();
    r.send(Command::Probe {
        req: RequestId(900),
        request: RequestSpec {
            url: format!("http://{}/x", l.local_addr().unwrap()),
            ..Default::default()
        },
    });
    r.send(Command::CancelProbe(RequestId(900)));
    let answer = r.wait_for(from, Duration::from_millis(700), |e| {
        matches!(e, Event::ProbeDone { .. }).then_some(())
    });
    assert!(answer.is_none());
}

/// Whatever bytes a server sends, the engine neither panics nor finishes a file.
#[test]
fn garbage_responses() {
    use std::io::{Read, Write};
    let r = Rig::new();
    r.settings(|s| {
        s.max_retries = 0;
        s.read_timeout_secs = 1
    });
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = l.local_addr().unwrap();
    let answers: Vec<Vec<u8>> = vec![
        b"".to_vec(),
        b"\0\0\0\0\r\n\r\n".to_vec(),
        b"HTTP/1.1 999999 X\r\n\r\n".to_vec(),
        b"HTTP/1.1 206 X\r\nContent-Range: bytes 0-18446744073709551615/18446744073709551615\r\nContent-Length: 5\r\n\r\nhello".to_vec(),
        b"HTTP/1.1 206 X\r\nContent-Range: bytes 0-4/9223372036854775807\r\nContent-Length: 5\r\n\r\nhello".to_vec(),
        b"HTTP/1.1 206 X\r\nContent-Type: multipart/byteranges; boundary=x\r\nContent-Length: 1\r\n\r\nx".to_vec(),
        b"HTTP/1.1 200 X\r\nContent-Length: 18446744073709551615\r\n\r\nhello".to_vec(),
        b"HTTP/1.1 200 X\r\nContent-Length: -1\r\n\r\nhello".to_vec(),
        b"HTTP/1.1 200 X\r\nTransfer-Encoding: chunked\r\n\r\nzz\r\nhello".to_vec(),
        b"HTTP/1.1 200 X\r\nTransfer-Encoding: chunked\r\n\r\nffffffffffffffffff\r\nhello".to_vec(),
        b"HTTP/1.1 302 X\r\nLocation: http://[::bad/\r\nContent-Length: 0\r\n\r\n".to_vec(),
        b"HTTP/1.1 302 X\r\nLocation: \xff\xfe\r\nContent-Length: 0\r\n\r\n".to_vec(),
        [b"HTTP/1.1 200 X\r\nA: ".to_vec(), vec![b'a'; 200_000]].concat(),
    ];
    let n = answers.len();
    std::thread::spawn(move || {
        // Enough for redirects that come back here.
        for (i, c) in l.incoming().enumerate() {
            let Ok(mut c) = c else { return };
            let mut b = [0u8; 4096];
            let _ = c.read(&mut b);
            let _ = c.write_all(&answers[i.min(answers.len() - 1)]);
        }
    });
    for i in 0..n {
        let mut a = r.item("/", &format!("{i}.bin"));
        a.request.url = format!("http://{addr}/{i}");
        let from = r.mark();
        let id = r.add(a);
        let e = r.failed(from, id);
        assert!(!format!("{e:?}").contains("internal error"), "{i}: {e:?}");
    }
    assert!(r.listing().is_empty(), "{:?}", r.listing());
}
