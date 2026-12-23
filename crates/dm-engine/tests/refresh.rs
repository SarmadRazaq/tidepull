//! Another address for a download whose own has expired.
mod common;
use common::*;
use dm_api::*;
use dm_testserver::Resource;

const MB: u64 = 1 << 20;
const SIZE: u64 = 4 * MB;

/// The same file as served by one server: the marks differ from server to server.
fn file(seed: u64, mark: &str, rate: Option<u64>) -> Resource {
    let mut f = Resource::new(SIZE, seed);
    f.etag = Some(format!("\"{mark}\""));
    f.last_modified = Some(match mark {
        "old" => "Mon, 05 Jan 2026 10:00:00 GMT".into(),
        _ => "Tue, 06 Jan 2026 10:00:00 GMT".into(),
    });
    f.throttle = rate;
    f
}
fn to(r: &Rig, path: &str) -> RequestSpec {
    RequestSpec {
        url: r.server.url(path),
        ..Default::default()
    }
}
fn refresh(r: &Rig, id: DownloadId, request: RequestSpec) {
    r.send(Command::Refresh { id, request });
}
/// Partly downloaded from an address that then stops working.
fn expired(r: &Rig) -> (DownloadId, u64) {
    r.server.set("/old", file(1, "old", Some(400_000)));
    let id = r.add(r.item("/old", "a.bin"));
    r.until("some data", || r.downloaded(id) > 600_000);
    r.stop(id);
    r.server
        .edit("/old", |f| f.errors = vec![(403, None); 50].into());
    let from = r.mark();
    r.send(Command::Resume(vec![id]));
    assert_eq!(r.failed(from, id), EngineError::Http { status: 403 });
    let had = r.downloaded(id);
    r.server.clear_log();
    (id, had)
}
fn refused(r: &Rig, from: usize) -> EngineError {
    r.wait(from, |e| match e {
        Event::CommandFailed { error, .. } => Some(error.clone()),
        _ => None,
    })
}

#[test]
fn goes_on_where_it_was() {
    let r = Rig::new();
    let (id, had) = expired(&r);
    assert!(had > 600_000);
    r.server.set("/new", file(1, "new", None));
    let from = r.mark();
    let mut q = to(&r, "/new");
    q.referer = Some(r.server.url("/page"));
    q.user_agent = Some("Mozilla/5.0 New".into());
    refresh(&r, id, q);
    r.complete(from, id);
    r.check("a.bin", 1, SIZE);
    // Nothing is fetched twice but the few bytes for comparing.
    assert!(!r.starts().contains(&0), "{:?}", r.starts());
    let log = r.server.log();
    assert!(log.iter().all(|l| l.path == "/new"));
    assert!(log
        .iter()
        .all(|l| l.user_agent.as_deref() == Some("Mozilla/5.0 New")));
    assert_eq!(r.info(id).url, r.server.url("/new"));
    assert_eq!(r.info(id).referer, Some(r.server.url("/page")));
}

/// Once the file has proved to be the same, the new server's marks count.
#[test]
fn new_marks_are_kept_and_survive_a_restart() {
    let r = Rig::new();
    let (id, had) = expired(&r);
    r.server.set("/new", file(1, "new", Some(400_000)));
    refresh(&r, id, to(&r, "/new"));
    r.until("more data", || r.downloaded(id) > had + 500_000);
    r.close();
    r.open();
    r.server.clear_log();
    r.server.edit("/new", |f| f.throttle = None);
    let from = r.mark();
    r.send(Command::Resume(vec![id]));
    r.complete(from, id);
    r.check("a.bin", 1, SIZE);
    let log = r.server.log();
    assert!(log.iter().any(|l| l.if_range.as_deref() == Some("\"new\"")));
    assert!(!r.starts().contains(&0));
}

#[test]
fn another_file_never_destroys_what_is_there() {
    let r = Rig::new();
    let (id, had) = expired(&r);
    // Of the same size, so only the content tells.
    r.server.set("/wrong", file(2, "wrong", None));
    let from = r.mark();
    refresh(&r, id, to(&r, "/wrong"));
    let (p, kind) = r.prompt(from, id);
    let PromptKind::RemoteChanged {
        old_size, new_size, ..
    } = kind
    else {
        panic!("{kind:?}")
    };
    assert_eq!((old_size, new_size), (Some(SIZE), Some(SIZE)));
    assert_eq!(r.downloaded(id), had);
    r.send(Command::Answer {
        prompt: p,
        answer: Answer::Cancel,
    });
    // Of another size, and this time the open question is simply passed over.
    r.server.set("/page", Resource::new(9_000, 3));
    let from = r.mark();
    refresh(&r, id, to(&r, "/page"));
    let (p, kind) = r.prompt(from, id);
    let new = matches!(
        kind,
        PromptKind::RemoteChanged {
            new_size: Some(9_000),
            ..
        }
    );
    assert!(new, "{kind:?}");
    r.server.set("/new", file(1, "new", None));
    let from = r.mark();
    refresh(&r, id, to(&r, "/new"));
    r.wait(from, |e| {
        matches!(e, Event::PromptWithdrawn(x) if *x == p).then_some(())
    });
    r.complete(from, id);
    r.check("a.bin", 1, SIZE);
    assert!(!r.starts()[r.starts().len() - 1..].contains(&0));
}

#[test]
fn while_it_runs() {
    let r = Rig::new();
    r.server.set("/old", file(1, "old", Some(300_000)));
    let id = r.add(r.item("/old", "a.bin"));
    r.until("some data", || r.downloaded(id) > 500_000);
    r.server.set("/new", file(1, "new", None));
    let from = r.mark();
    r.server.clear_log();
    refresh(&r, id, to(&r, "/new"));
    r.complete(from, id);
    r.check("a.bin", 1, SIZE);
    let late: Vec<_> = r.server.log();
    let new: Vec<_> = late.iter().filter(|l| l.path == "/new").collect();
    assert!(!new.is_empty());
    assert!(new.iter().all(|l| !l
        .range
        .as_deref()
        .unwrap_or("bytes=0-")
        .starts_with("bytes=0-")));
}

/// A login typed for one site stays there; one for the same site goes on working.
#[test]
fn logins_do_not_move() {
    let r = Rig::new();
    let mut f = file(1, "old", Some(400_000));
    f.auth = Some(("me".into(), "pw".into()));
    r.server.set("/old", f.clone());
    let mut a = r.item("/old", "a.bin");
    a.request.credentials = Some(creds("me", "pw"));
    let id = r.add(a);
    r.until("some data", || r.downloaded(id) > 500_000);
    r.stop(id);
    // Another port is another site.
    let other = dm_testserver::TestServer::start().unwrap();
    other.set("/new", file(1, "new", Some(400_000)));
    let had = r.downloaded(id);
    refresh(
        &r,
        id,
        RequestSpec {
            url: other.url("/new"),
            ..Default::default()
        },
    );
    r.until("more data", || r.downloaded(id) > had + 300_000);
    r.stop(id);
    assert!(!other.log().is_empty());
    assert!(other.log().iter().all(|l| l.authorization.is_none()));

    let mut q = to(&r, "/again");
    q.credentials = Some(creds("me", "pw"));
    r.server.set("/again", f.clone());
    let had = r.downloaded(id);
    refresh(&r, id, q);
    r.until("more data", || r.downloaded(id) > had + 300_000);
    r.stop(id);
    f.throttle = None;
    r.server.set("/third", f);
    let from = r.mark();
    refresh(&r, id, to(&r, "/third"));
    r.complete(from, id);
    r.check("a.bin", 1, SIZE);
}

/// Not even begun: the new address may lead to anything.
#[test]
fn with_nothing_received() {
    let r = Rig::new();
    r.server.set("/old", {
        let mut f = Resource::new(10, 1);
        f.errors = vec![(410, None); 9].into();
        f
    });
    let id = r.add(r.item("/old", "a.bin"));
    assert_eq!(r.failed(0, id), EngineError::Http { status: 410 });
    r.server.set("/new", file(5, "new", None));
    let from = r.mark();
    refresh(&r, id, to(&r, "/new"));
    r.complete(from, id);
    r.check("a.bin", 5, SIZE);
}

#[test]
fn what_is_refused_changes_nothing() {
    let r = Rig::new();
    let (id, _) = expired(&r);
    let from = r.mark();
    refresh(
        &r,
        id,
        RequestSpec {
            url: "ftp://a.test/x".into(),
            ..Default::default()
        },
    );
    assert_eq!(refused(&r, from), EngineError::UnsupportedScheme);
    assert_eq!(r.info(id).url, r.server.url("/old"));
    let from = r.mark();
    refresh(&r, DownloadId(999), to(&r, "/new"));
    assert_eq!(refused(&r, from), EngineError::NotFound);

    r.server.set("/new", file(1, "new", None));
    let from = r.mark();
    refresh(&r, id, to(&r, "/new"));
    r.complete(from, id);
    let from = r.mark();
    refresh(&r, id, to(&r, "/new"));
    assert_eq!(refused(&r, from), EngineError::InvalidState);
    assert_eq!(r.status(id), Status::Complete);
}
