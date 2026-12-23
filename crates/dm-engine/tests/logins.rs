//! A login that is to be remembered is only stored once the server has accepted it.
mod common;
use common::*;
use dm_api::*;
use dm_testserver::{Resource, TestServer};

fn answer(r: &Rig, prompt: PromptId, value: Credentials) -> usize {
    let from = r.mark();
    let answer = Answer::Credentials {
        value,
        remember: true,
    };
    r.send(Command::Answer { prompt, answer });
    from
}

fn locked(size: u64, seed: u64) -> Resource {
    let mut f = Resource::new(size, seed);
    f.auth = Some(("ann".into(), "right".into()));
    f
}

/// Everything in the files with the stored logins, the backup included.
fn stored(r: &Rig) -> Vec<Vec<u8>> {
    all_files(&r.data())
        .into_iter()
        .filter(|(p, _)| p.to_string_lossy().contains("secrets"))
        .map(|(_, b)| b)
        .collect()
}

fn use_proxy(r: &Rig, proxy: &TestServer) {
    r.settings(|s| {
        s.proxy = ProxyMode::Http {
            host: "127.0.0.1".into(),
            port: proxy.port(),
        }
    });
}

#[test]
fn wrong_then_right() {
    let r = Rig::new();
    r.server.set("/a", locked(50_000, 1));
    let id = r.add(r.item("/a", "a.bin"));
    let (p, _) = r.prompt(0, id);
    let from = answer(&r, p, creds("ann", "wrong"));
    let (p, _) = r.prompt(from, id);
    assert!(stored(&r).is_empty(), "a rejected login was stored");
    let from = answer(&r, p, creds("ann", "right"));
    r.complete(from, id);
    r.check("a.bin", 1, 50_000);
    // For exactly this scheme, host and port.
    let all = stored(&r).concat();
    let text = String::from_utf8_lossy(&all);
    assert!(text.contains(&format!("site:http://127.0.0.1:{}\"", r.server.port())));
    assert!(!text.contains("https:"));
    r.close();
    r.open();
    let id = r.add(r.item("/a", "b.bin"));
    r.complete(0, id);
}

#[test]
fn wrong_over_a_good_one() {
    let r = Rig::new();
    r.server.set("/a", locked(50_000, 1));
    let id = r.add(r.item("/a", "a.bin"));
    let (p, _) = r.prompt(0, id);
    let from = answer(&r, p, creds("ann", "right"));
    r.complete(from, id);
    let before = stored(&r);
    assert!(!before.is_empty());

    // For a while the server wants something else.
    let set = |pw: &str| {
        let auth = Some(("ann".into(), pw.into()));
        r.server.edit("/a", |f| f.auth = auth);
    };
    set("other");
    let id = r.add(r.item("/a", "b.bin"));
    let (p, _) = r.prompt(0, id);
    let from = answer(&r, p, creds("ann", "wrong"));
    r.prompt(from, id);
    assert_eq!(stored(&r), before);
    set("right");
    // The good one is still in use, before and after a restart.
    let c = r.add(r.item("/a", "c.bin"));
    r.complete(0, c);
    r.close();
    r.open();
    let d = r.add(r.item("/a", "d.bin"));
    r.complete(0, d);
    let from = r.mark();
    r.send(Command::Resume(vec![id]));
    r.complete(from, id);
}

#[test]
fn stopped_or_deleted_before_acceptance() {
    let r = Rig::new();
    r.server.set("/a", locked(50_000, 1));
    for delete in [false, true] {
        let id = r.add(r.item("/a", "a.bin"));
        let (p, _) = r.prompt(0, id);
        // Neither accepted nor rejected: the server is busy.
        r.server
            .edit("/a", |f| f.errors = vec![(503, Some(60)); 9].into());
        let from = answer(&r, p, creds("ann", "right"));
        r.wait_status(from, id, |s| matches!(s, Status::WaitingRetry { .. }));
        if delete {
            r.send(Command::Delete {
                ids: vec![id],
                files: DeleteFiles::TempOnly,
            });
            r.wait(from, |e| matches!(e, Event::Removed(_)).then_some(()));
        } else {
            r.stop(id);
        }
        r.server.edit("/a", |f| f.errors.clear());
        let from = r.mark();
        if !delete {
            r.send(Command::Resume(vec![id]));
            r.prompt(from, id);
        }
        let other = r.add(r.item("/a", "x.bin"));
        r.prompt(from, other);
        assert!(stored(&r).is_empty());
    }
}

#[test]
fn proxy_login() {
    let r = Rig::new();
    let proxy = TestServer::start().unwrap();
    proxy.enable_proxy(Some(("bob".into(), "right".into())));
    r.server.set("/a", Resource::new(50_000, 1));
    use_proxy(&r, &proxy);
    let id = r.add(r.item("/a", "a.bin"));
    let (p, _) = r.prompt(0, id);
    let from = answer(&r, p, creds("bob", "wrong"));
    let (p, _) = r.prompt(from, id);
    assert!(stored(&r).is_empty(), "a rejected login was stored");
    let from = answer(&r, p, creds("bob", "right"));
    r.complete(from, id);
    let before = stored(&r);
    assert!(!before.is_empty());

    proxy.enable_proxy(Some(("bob".into(), "other".into())));
    let id = r.add(r.item("/a", "b.bin"));
    let (p, _) = r.prompt(0, id);
    let from = answer(&r, p, creds("bob", "wrong"));
    r.prompt(from, id);
    r.stop(id);
    assert_eq!(stored(&r), before);
    proxy.enable_proxy(Some(("bob".into(), "right".into())));
    r.close();
    r.open();
    let id = r.add(r.item("/a", "c.bin"));
    r.complete(0, id);
}

#[test]
fn proxy_login_stopped_before_acceptance() {
    let r = Rig::new();
    let proxy = TestServer::start().unwrap();
    proxy.enable_proxy(Some(("bob".into(), "right".into())));
    r.server.set("/a", Resource::new(50_000, 1));
    use_proxy(&r, &proxy);
    let id = r.add(r.item("/a", "a.bin"));
    let (p, _) = r.prompt(0, id);
    // The proxy is gone just then: nobody has judged the login.
    let port = proxy.port();
    drop(proxy);
    let from = answer(&r, p, creds("bob", "right"));
    r.wait_status(from, id, |s| {
        matches!(s, Status::WaitingRetry { .. } | Status::Failed(_))
    });
    r.stop(id);
    let proxy = TestServer::on_port(port).unwrap();
    proxy.enable_proxy(Some(("bob".into(), "right".into())));
    let from = r.mark();
    r.send(Command::Resume(vec![id]));
    r.prompt(from, id);
    assert!(stored(&r).is_empty());
}

/// The site answers the login with a redirect, which may as well lead to a login page. The
/// download goes on with it, but it is not remembered.
#[test]
fn a_redirect_is_not_acceptance() {
    let r = Rig::new();
    let other = TestServer::start().unwrap();
    other.set("/x", {
        let mut f = Resource::new(400_000, 1);
        f.throttle = Some(200_000);
        f
    });
    let mut f = Resource::redirect(302, other.url("/x"));
    f.auth = Some(("ann".into(), "right".into()));
    r.server.set("/a", f);
    let id = r.add(r.item("/a", "a.bin"));
    let (p, _) = r.prompt(0, id);
    answer(&r, p, creds("ann", "right"));
    r.until("data", || r.downloaded(id) > 100_000);
    r.stop(id);
    assert!(stored(&r).is_empty());
    let from = r.mark();
    r.send(Command::Resume(vec![id]));
    r.complete(from, id);
    r.check("a.bin", 1, 400_000);
    assert!(stored(&r).is_empty());
    assert!(other.log().iter().all(|l| l.authorization.is_none()));
}
