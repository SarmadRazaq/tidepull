//! Restart, queues, limits, deleting, and input validation.
mod common;
use common::*;
use dm_api::*;
use dm_testserver::Resource;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

const MB: u64 = 1 << 20;

fn slow(size: u64, seed: u64, rate: u64) -> Resource {
    let mut f = Resource::new(size, seed);
    f.throttle = Some(rate);
    f
}

fn queue(id: u32, max_active: u8) -> QueueInfo {
    QueueInfo {
        id: QueueId(id),
        name: format!("Q{id}"),
        max_active,
        running: false,
        schedule: Schedule {
            enabled: false,
            start_min: None,
            stop_min: None,
            days: 0x7f,
            once_date: None,
        },
    }
}

fn queued(r: &Rig, path: &str, name: &str, q: u32) -> DownloadId {
    let mut a = r.item(path, name);
    a.start = StartMode::Queue(QueueId(q));
    r.add(a)
}

fn failure(r: &Rig, from: usize) -> EngineError {
    r.wait(from, |e| match e {
        Event::CommandFailed { error, .. } => Some(error.clone()),
        _ => None,
    })
}

#[test]
fn restart_keeps_everything_and_starts_nothing() {
    let r = Rig::new();
    r.server.set("/a", slow(3 * MB, 1, 300_000));
    r.send(Command::PutQueue(queue(5, 2)));
    let mut a = r.item("/a", "a.bin");
    a.description = "my file".into();
    a.speed_limit = Some(10_000_000);
    let id = r.add(a);
    let q = queued(&r, "/a", "q.bin", 5);
    let mut later = r.item("/a", "later.bin");
    later.start = StartMode::Later;
    let later = r.add(later);
    r.until("two segments", || {
        r.api().details(id).unwrap().segments.len() >= 2 && r.downloaded(id) > 700_000
    });
    r.close();
    let had = {
        r.server.clear_log();
        r.open();
        let i = r.info(id);
        assert_eq!(i.status, Status::Stopped);
        assert_eq!(i.description, "my file");
        assert_eq!(i.speed_limit, Some(10_000_000));
        assert_eq!(i.size, Some(3 * MB));
        assert!(i.downloaded > 700_000);
        assert!(r.api().details(id).unwrap().segments.len() >= 2);
        i.downloaded
    };
    assert_eq!(r.status(q), Status::Queued);
    assert_eq!(r.info(q).queue, Some(QueueId(5)));
    assert_eq!(r.status(later), Status::Stopped);
    std::thread::sleep(Duration::from_millis(600));
    assert!(r.server.log().is_empty(), "something started by itself");
    let s = r.api().initial_state();
    assert_eq!(s.settings.max_retries, 5);
    assert_eq!(s.queues.len(), 2);
    r.server.edit("/a", |f| f.throttle = None);
    let from = r.mark();
    r.send(Command::Resume(vec![id]));
    r.complete(from, id);
    r.check("a.bin", 1, 3 * MB);
    assert!(!r.starts().contains(&0) || had < 700_000);
    // Finished downloads stay finished.
    r.close();
    r.open();
    assert_eq!(r.status(id), Status::Complete);
    assert_eq!(r.info(id).downloaded, 3 * MB);
}

#[test]
fn queue_runs_in_order_with_its_limit() {
    queue_order(1);
    queue_order(2);
}

fn queue_order(places: u8) {
    let r = Rig::new();
    r.server.set("/a", slow(60_000, 2, 200_000));
    r.send(Command::PutQueue(queue(1, places)));
    let ids: Vec<_> = (0..5)
        .map(|i| queued(&r, "/a", &format!("{i}.bin"), 1))
        .collect();
    r.send(Command::MoveInQueue {
        id: ids[4],
        new_pos: 0,
    });
    r.until("moved", || {
        let pos = [4, 0, 1, 2, 3].map(|i| r.info(ids[i]).queue_pos);
        pos == [0, 1, 2, 3, 4]
    });
    assert!(r.api().active_progress().is_empty());
    let from = r.mark();
    r.send(Command::StartQueue(QueueId(1)));
    let mut most = 0;
    r.until("queue finished", || {
        ids.iter().all(|i| r.status(*i) == Status::Complete)
    });
    r.wait(from, |e| match e {
        Event::QueuesChanged(q) => q.iter().any(|q| q.id.0 == 1 && !q.running).then_some(()),
        _ => None,
    });
    let mut active = 0;
    let mut order = vec![];
    let mut on = std::collections::HashSet::new();
    for e in r.events.borrow().iter().skip(from) {
        if let Event::Changed(i) = e {
            match i.status {
                Status::Connecting => {
                    if on.insert(i.id) {
                        order.push(i.id);
                        active += 1;
                    }
                }
                Status::Complete if on.remove(&i.id) => active -= 1,
                _ => {}
            }
            most = most.max(active);
        }
    }
    // Those started at the same moment report from their own threads, in any order.
    order.chunks_mut(places as usize).for_each(|c| c.sort());
    let mut expected = [4, 0, 1, 2, 3].map(|i| ids[i]);
    expected.chunks_mut(places as usize).for_each(|c| c.sort());
    assert_eq!(order, expected);
    assert_eq!(most, places as i32);
    for (i, id) in ids.iter().enumerate() {
        r.check(&format!("{i}.bin"), 2, 60_000);
        assert_eq!(r.info(*id).queue, None);
    }
}

#[test]
fn stopping_a_queue_keeps_its_members() {
    let r = Rig::new();
    r.server.set("/a", slow(MB, 3, 200_000));
    let a = queued(&r, "/a", "a.bin", 0);
    let b = queued(&r, "/a", "b.bin", 0);
    let mut main = queue(0, 1);
    main.name = "Main".into();
    r.send(Command::PutQueue(main));
    let from = r.mark();
    r.send(Command::StartQueue(QueueId(0)));
    r.wait_status(from, a, |s| *s == Status::Downloading);
    assert_eq!(r.status(b), Status::Queued);
    r.send(Command::StopQueue(QueueId(0)));
    r.wait_status(from + 3, a, |s| *s == Status::Queued);
    std::thread::sleep(Duration::from_millis(400));
    assert!(r.api().active_progress().is_empty());
    // Leaving the queue makes it an ordinary stopped download.
    r.send(Command::SetQueue {
        ids: vec![b],
        queue: None,
    });
    r.until("left", || r.status(b) == Status::Stopped);
    let from = r.mark();
    r.send(Command::DeleteQueue(QueueId(0)));
    assert_eq!(failure(&r, from), EngineError::InvalidState);
}

#[test]
fn schedule_starts_a_due_queue_even_after_restart() {
    let r = Rig::new();
    r.server.set("/a", Resource::new(50_000, 4));
    // Any time of the day: the window is 24 hours long.
    let mut q = queue(3, 1);
    q.schedule.enabled = true;
    q.schedule.start_min = Some(0);
    q.schedule.stop_min = Some(0);
    let id = queued(&r, "/a", "a.bin", 0);
    r.send(Command::PutQueue(queue(3, 1)));
    r.send(Command::SetQueue {
        ids: vec![id],
        queue: Some(QueueId(3)),
    });
    r.until("in queue 3", || r.info(id).queue == Some(QueueId(3)));
    r.close();
    // As if the schedule became due while the program was closed.
    let f = r.data().join("queues.json");
    let mut v: serde_json::Value = serde_json::from_slice(&std::fs::read(&f).unwrap()).unwrap();
    for e in v["queues"].as_array_mut().unwrap() {
        if e["info"]["id"] == 3 {
            e["info"]["schedule"] = serde_json::to_value(&q.schedule).unwrap();
        }
    }
    std::fs::write(&f, v.to_string()).unwrap();
    let from = r.mark();
    r.open();
    r.complete(from, id);
    r.check("a.bin", 4, 50_000);
    // The same occurrence does not start it a second time.
    let again = queued(&r, "/a", "b.bin", 3);
    r.close();
    r.open();
    std::thread::sleep(Duration::from_millis(700));
    assert_eq!(r.status(again), Status::Queued);
}

#[test]
fn speed_limits() {
    let r = Rig::new();
    let size = 600_000;
    r.server.set("/a", Resource::new(size, 5));
    r.settings(|s| s.speed_limit = Some(300_000));
    let t = Instant::now();
    // Two downloads share the global limit.
    let a = r.add(r.item("/a", "a.bin"));
    let b = r.add(r.item("/a", "b.bin"));
    r.complete(0, a);
    r.complete(0, b);
    let secs = t.elapsed().as_secs_f64();
    assert!((3.3..7.0).contains(&secs), "global: {secs:.1} s");
    r.settings(|_| {});
    let t = Instant::now();
    let mut c = r.item("/a", "c.bin");
    c.speed_limit = Some(300_000);
    let c = r.add(c);
    r.complete(0, c);
    let secs = t.elapsed().as_secs_f64();
    assert!((1.6..4.0).contains(&secs), "own: {secs:.1} s");
    // Lifting the limit takes effect at once.
    let mut d = r.item("/a", "d.bin");
    d.speed_limit = Some(1_000);
    let d = r.add(d);
    r.until("started", || r.downloaded(d) > 0);
    let t = Instant::now();
    r.send(Command::SetSpeedLimit { id: d, limit: None });
    r.complete(0, d);
    assert!(t.elapsed() < Duration::from_secs(2));
    for n in ["a.bin", "b.bin", "c.bin", "d.bin"] {
        r.check(n, 5, size);
    }
}

#[test]
fn deleting() {
    let r = Rig::new();
    r.server.set("/a", Resource::new(50_000, 6));
    r.server.set("/slow", slow(MB, 6, 100_000));
    std::fs::write(r.out().join("other.txt"), "keep").unwrap();
    let ids: Vec<_> = ["a.bin", "b.bin", "c.bin"]
        .iter()
        .map(|n| {
            let id = r.add(r.item("/a", n));
            r.complete(0, id);
            id
        })
        .collect();
    let running = r.add(r.item("/slow", "s.bin"));
    r.until("data", || r.downloaded(running) > 0);
    let from = r.mark();
    let removed = |id| {
        r.wait(from, |e| {
            matches!(e, Event::Removed(i) if *i == id).then_some(())
        })
    };
    r.send(Command::Delete {
        ids: vec![ids[0]],
        files: DeleteFiles::TempOnly,
    });
    r.send(Command::Delete {
        ids: vec![ids[1], running],
        files: DeleteFiles::TempAndFinished,
    });
    removed(ids[0]);
    removed(ids[1]);
    removed(running);
    assert_eq!(r.listing(), ["a.bin", "c.bin", "other.txt"]);
    r.send(Command::DeleteCompleted);
    removed(ids[2]);
    assert_eq!(r.listing(), ["a.bin", "c.bin", "other.txt"]);
    assert_eq!(
        std::fs::read_dir(r.data().join("downloads"))
            .unwrap()
            .count(),
        0
    );
    assert!(r.api().initial_state().downloads.is_empty());
    assert!(r.api().details(running).is_none());
    // Numbers are not used twice, even after a restart.
    r.close();
    r.open();
    assert!(r.add(r.item("/a", "d.bin")) > running);
}

#[test]
fn redownload() {
    let r = Rig::new();
    r.server.set("/a", Resource::new(80_000, 7));
    let id = r.add(r.item("/a", "a.bin"));
    r.complete(0, id);
    r.server.set("/a", Resource::new(90_000, 8));
    let from = r.mark();
    r.send(Command::Redownload(vec![id]));
    r.complete(from, id);
    // The first file is still there.
    r.check("a.bin", 7, 80_000);
    r.check("a (2).bin", 8, 90_000);
    // While running, and with data from an older version.
    r.server.set("/a", slow(MB, 9, 200_000));
    let id = r.add(r.item("/a", "b.bin"));
    r.until("data", || r.downloaded(id) > 100_000);
    r.server.set("/a", Resource::new(MB, 10));
    let from = r.mark();
    r.send(Command::Redownload(vec![id]));
    r.complete(from, id);
    r.check("b.bin", 10, MB);
    // Resuming something finished is an error, not a second copy.
    let from = r.mark();
    r.send(Command::Resume(vec![id]));
    assert_eq!(failure(&r, from), EngineError::InvalidState);
}

#[test]
fn stop_then_resume_at_once() {
    let r = Rig::new();
    r.server.set("/a", slow(500_000, 11, 400_000));
    let id = r.add(r.item("/a", "a.bin"));
    for _ in 0..5 {
        std::thread::sleep(Duration::from_millis(60));
        r.send(Command::Stop(vec![id]));
        r.send(Command::Resume(vec![id]));
    }
    r.complete(0, id);
    r.check("a.bin", 11, 500_000);
}

#[test]
fn stop_all() {
    let r = Rig::new();
    r.server.set("/a", slow(MB, 12, 100_000));
    let a = r.add(r.item("/a", "a.bin"));
    let b = queued(&r, "/a", "b.bin", 0);
    r.send(Command::StartQueue(QueueId(0)));
    r.until("both", || r.api().active_progress().len() == 2);
    let from = r.mark();
    r.send(Command::StopAll);
    r.wait_status(from, a, |s| *s == Status::Stopped);
    r.wait_status(from, b, |s| *s == Status::Queued);
    std::thread::sleep(Duration::from_millis(500));
    assert!(r.api().active_progress().is_empty());
}

/// More at once than there are places: the rest waits and everything finishes.
#[test]
fn many_downloads_at_once() {
    let r = Rig::new();
    let mut f = Resource::new(20_000, 13);
    f.throttle = Some(40_000);
    r.server.set("/a", f);
    let ids: Vec<_> = (0..50)
        .map(|i| r.add(r.item("/a", &format!("{i}.bin"))))
        .collect();
    r.until("all done", || {
        assert!(r.api().active_progress().len() <= 32);
        ids.iter().all(|i| r.status(*i) == Status::Complete)
    });
    for i in 0..50 {
        r.check(&format!("{i}.bin"), 13, 20_000);
    }
}

#[test]
fn bad_input_is_refused() {
    let r = Rig::new();
    let t = |f: &dyn Fn(&mut AddDownload)| {
        let mut a = r.item("/a", "a.bin");
        a.start = StartMode::Later;
        f(&mut a);
        r.try_add(a)
    };
    assert!(t(&|_| {}).is_ok());
    assert_eq!(
        t(&|a| a.request.url = "ftp://h/x".into()),
        Err(EngineError::UnsupportedScheme)
    );
    assert_eq!(
        t(&|a| a.request.url = "nonsense".into()),
        Err(EngineError::InvalidUrl)
    );
    assert_eq!(
        t(&|a| a.start = StartMode::Queue(QueueId(77))),
        Err(EngineError::NotFound)
    );
    for dir in ["rel", "", "\\\\.\\C:\\x", "C:\\a\\..\\b"] {
        assert!(
            matches!(
                t(&|a| a.dir = dir.into()),
                Err(EngineError::InvalidInput(_))
            ),
            "{dir}"
        );
    }
    assert!(t(&|a| a.max_connections = Some(0)).is_err());
    assert!(t(&|a| a.max_connections = Some(33)).is_err());
    assert!(t(&|a| a.request.referer = Some("x\r\nEvil: 1".into())).is_err());
    assert!(t(&|a| a.request.credentials = Some(creds("a\r\nb", "c"))).is_err());

    let bad: Vec<Command> = vec![
        Command::Resume(vec![DownloadId(999)]),
        Command::Stop(vec![DownloadId(999)]),
        Command::Redownload(vec![DownloadId(999)]),
        Command::Delete {
            ids: vec![DownloadId(999)],
            files: DeleteFiles::TempAndFinished,
        },
        Command::SetDescription {
            id: DownloadId(999),
            text: String::new(),
        },
        Command::MoveInQueue {
            id: DownloadId(999),
            new_pos: 0,
        },
        Command::StartQueue(QueueId(9)),
        Command::StopQueue(QueueId(9)),
        Command::DeleteQueue(QueueId(9)),
        Command::PutQueue(queue(1, 0)),
        Command::SetQueue {
            ids: vec![],
            queue: Some(QueueId(9)),
        },
        Command::Answer {
            prompt: PromptId(5),
            answer: Answer::Restart,
        },
        Command::SetSecret {
            slot: SecretSlot::Site { host: "a/b".into() },
            value: None,
        },
        Command::SetSettings(Settings {
            max_connections: 200,
            ..test_settings(&r.out())
        }),
    ];
    for c in bad {
        let from = r.mark();
        let shown = format!("{c:?}");
        r.send(c);
        let e = failure(&r, from);
        assert!(!format!("{e:?}").contains("internal"), "{shown}: {e:?}");
    }
    assert_eq!(r.api().initial_state().settings.max_connections, 8);
}

#[test]
fn damaged_files_do_not_stop_the_engine() {
    let r = Rig::new();
    r.server.set("/a", Resource::new(50_000, 14));
    let mut a = r.item("/a", "a.bin");
    a.start = StartMode::Later;
    let good = r.add(a.clone());
    let bad = r.add(a);
    r.close();
    let folder = r.data().join("downloads").join(bad.0.to_string());
    for n in ["state.json", "state.bak"] {
        std::fs::write(folder.join(n), "\0\0\0").unwrap();
    }
    for n in [
        "settings.json",
        "settings.bak",
        "queues.json",
        "secrets.json",
    ] {
        std::fs::write(r.data().join(n), "{\"schema\":1").unwrap();
    }
    std::fs::remove_file(r.data().join("queues.bak")).ok();
    let from = r.mark();
    r.open();
    r.wait(from, |e| {
        matches!(
            e,
            Event::CommandFailed { id: Some(i), error: EngineError::StateCorrupt } if *i == bad
        )
        .then_some(())
    });
    assert_eq!(r.api().initial_state().downloads.len(), 1);
    assert_eq!(r.api().initial_state().queues.len(), 1);
    // The unreadable folder is left for the user, and its number stays taken.
    assert!(folder.join("state.json").exists());
    r.settings(|_| {});
    let from = r.mark();
    r.send(Command::Resume(vec![good]));
    r.complete(from, good);
    r.check("a.bin", 14, 50_000);
    assert!(r.add(r.item("/a", "b.bin")) > bad);
}

#[test]
fn segment_files_changed_behind_our_back() {
    let r = Rig::new();
    r.server.set("/a", slow(600_000, 15, 300_000));
    let id = r.add(one(r.item("/a", "a.bin")));
    r.until("data", || r.downloaded(id) > 200_000);
    r.close();
    let folder = r.data().join("downloads").join(id.0.to_string());
    let seg = folder.join("seg-0.tmp");
    let n = std::fs::metadata(&seg).unwrap().len();
    let f = std::fs::OpenOptions::new().write(true).open(&seg).unwrap();
    f.set_len(n / 2).unwrap();
    drop(f);
    std::fs::write(folder.join("seg-99.tmp"), "stray").unwrap();
    r.open();
    assert_eq!(r.info(id).downloaded, n / 2);
    let from = r.mark();
    r.send(Command::Resume(vec![id]));
    r.complete(from, id);
    r.check("a.bin", 15, 600_000);
}

fn one(mut a: AddDownload) -> AddDownload {
    a.max_connections = Some(1);
    a
}

#[test]
fn one_engine_per_folder_and_quiet_shutdown() {
    let r = Rig::new();
    let start = || {
        let cfg = dm_engine::EngineConfig {
            data_dir: r.data(),
            video: Default::default(),
        };
        dm_engine::start(cfg, Arc::new(|| {}))
    };
    assert!(start().is_err());
    let api = r.api();
    api.shutdown();
    api.shutdown();
    assert_eq!(
        api.send(Command::StopAll).unwrap_err(),
        EngineError::ShuttingDown
    );
    drop(api);
    r.engine.borrow_mut().take();
    assert!(start().is_ok());
}

#[test]
fn waker_fires_once_per_batch() {
    let dir = TempDir::new();
    let n = Arc::new(AtomicUsize::new(0));
    let m = n.clone();
    let cfg = dm_engine::EngineConfig {
        data_dir: dir.path().join("data"),
        video: Default::default(),
    };
    let e = dm_engine::start(
        cfg,
        Arc::new(move || {
            m.fetch_add(1, Ordering::SeqCst);
        }),
    )
    .unwrap();
    // Default settings name the real Downloads folder but must not touch it.
    assert_eq!(e.initial_state().settings.categories.len(), 6);
    for i in 0..5 {
        e.send(Command::Stop(vec![DownloadId(100 + i)])).unwrap();
    }
    std::thread::sleep(Duration::from_millis(400));
    assert_eq!(n.load(Ordering::SeqCst), 1);
    assert_eq!(e.drain_events().len(), 5);
    e.send(Command::Stop(vec![DownloadId(1)])).unwrap();
    std::thread::sleep(Duration::from_millis(400));
    assert_eq!(n.load(Ordering::SeqCst), 2);
}
