//! Downloads handed over by a browser: its cookies, user agent and referer.
mod common;
use common::*;
use dm_api::*;
use dm_testserver::{Resource, TestServer};

const UA: &str = "Mozilla/5.0 (Test) Browser/1";
const JAR: &str = "session=s3cret-c00kie; b=2";

fn jar(url: String, header: &str) -> SiteCookies {
    SiteCookies {
        url,
        header: Secret(header.into()),
    }
}
/// A file that needs the cookie, the user agent and the referer.
fn members(r: &Rig, size: u64) -> Resource {
    let mut f = Resource::new(size, 1);
    f.cookie = Some("session=s3cret-c00kie".into());
    f.user_agent = Some(UA.into());
    f.referer = Some(r.server.url("/page"));
    f
}
fn from_browser(r: &Rig, path: &str, name: &str) -> AddDownload {
    let mut a = r.item(path, name);
    a.request.referer = Some(r.server.url("/page"));
    a.request.user_agent = Some(UA.into());
    a.request.cookies = vec![jar(r.server.url("/"), JAR)];
    a
}
/// What the disk shows of the cookie, in the clear or merely as hex.
fn leaks(r: &Rig) -> Vec<String> {
    let plain = b"s3cret-c00kie";
    let hex: String = plain.iter().map(|b| format!("{b:02x}")).collect();
    all_files(&r.data())
        .into_iter()
        .filter(|(_, b)| {
            let has = |n: &[u8]| b.windows(n.len()).any(|w| w.eq_ignore_ascii_case(n));
            has(plain) || has(hex.as_bytes())
        })
        .map(|(p, _)| p.display().to_string())
        .collect()
}
/// Every state file and backup, as text.
fn states(r: &Rig) -> Vec<String> {
    all_files(&r.data())
        .into_iter()
        .filter(|(p, _)| p.to_string_lossy().contains("state."))
        .map(|(_, b)| String::from_utf8(b).unwrap())
        .collect()
}

#[test]
fn every_request_carries_them() {
    let r = Rig::new();
    let mut f = members(&r, 3_000_000);
    f.throttle = Some(1_000_000);
    r.server.set("/f", f);
    let a = from_browser(&r, "/f", "f.bin");
    let p = r.probe(a.request.clone()).unwrap();
    assert_eq!(p.size, Some(3_000_000));
    let id = r.add(a);
    r.complete(0, id);
    r.check("f.bin", 1, 3_000_000);
    let log = r.server.log();
    // The question, the first connection and at least one more.
    assert!(log.len() >= 3 && r.starts().iter().any(|s| *s > 0));
    for l in log {
        assert_eq!(l.cookie.as_deref(), Some(JAR));
        assert_eq!(l.user_agent.as_deref(), Some(UA));
    }
    // Without them it is refused, so the server does look.
    let e = r.probe(r.item("/f", "").request).unwrap_err();
    assert_eq!(e, EngineError::Http { status: 403 });
    let last = r.server.log().pop().unwrap();
    assert!(last.cookie.is_none());
    assert!(last.user_agent.unwrap().starts_with("Tidepull/"));
}

#[test]
fn restart_and_resume() {
    let r = Rig::new();
    let mut f = members(&r, 2_000_000);
    f.throttle = Some(300_000);
    r.server.set("/f", f);
    let id = r.add(from_browser(&r, "/f", "f.bin"));
    r.until("data", || r.downloaded(id) > 400_000);
    r.stop(id);
    r.close();
    assert!(leaks(&r).is_empty(), "{:?}", leaks(&r));
    assert!(states(&r).iter().any(|s| s.contains("\"cookies\":\"")));

    r.server.clear_log();
    r.server.edit("/f", |f| f.throttle = None);
    r.open();
    let from = r.mark();
    r.send(Command::Resume(vec![id]));
    r.complete(from, id);
    r.check("f.bin", 1, 2_000_000);
    // It went on where it was, as the same visitor.
    assert!(r.starts().iter().all(|s| *s > 0), "{:?}", r.starts());
    for l in r.server.log() {
        assert_eq!(l.cookie.as_deref(), Some(JAR));
        assert_eq!(l.user_agent.as_deref(), Some(UA));
    }
}

#[test]
fn gone_when_complete() {
    let r = Rig::new();
    r.server.set("/f", members(&r, 50_000));
    let id = r.add(from_browser(&r, "/f", "f.bin"));
    r.complete(0, id);
    r.close();
    let s = states(&r);
    assert!(!s.is_empty());
    for s in s {
        assert!(s.contains("\"cookies\":null"), "{s}");
        assert!(s.contains("\"user_agent\":null"), "{s}");
    }
    // Doing it again asks as Tidepull itself.
    r.open();
    r.server.clear_log();
    let from = r.mark();
    r.send(Command::Redownload(vec![id]));
    assert_eq!(r.failed(from, id), EngineError::Http { status: 403 });
    assert!(r.server.log().iter().all(|l| l.cookie.is_none()));
}

#[test]
fn gone_when_deleted() {
    let r = Rig::new();
    r.server.set("/f", members(&r, 50_000));
    let mut a = from_browser(&r, "/f", "f.bin");
    a.start = StartMode::Later;
    let id = r.add(a);
    assert!(states(&r).iter().any(|s| s.contains("\"cookies\":\"")));
    let from = r.mark();
    r.send(Command::Delete {
        ids: vec![id],
        files: DeleteFiles::TempOnly,
    });
    r.wait(from, |e| matches!(e, Event::Removed(_)).then_some(()));
    assert!(states(&r).is_empty());
}

/// The same host on another port is another site, before and after a redirect.
#[test]
fn redirect_to_another_port() {
    let r = Rig::new();
    let other = TestServer::start().unwrap();
    other.set("/x", Resource::new(600_000, 1));
    // And back: the first site still gets its own.
    other.set("/back", Resource::redirect(302, r.server.url("/f")));
    r.server
        .set("/away", Resource::redirect(302, other.url("/x")));
    let mut f = members(&r, 50_000);
    // After the detour only the site is named.
    f.referer = Some(r.server.url("/"));
    r.server.set("/f", f);
    let mut away = Resource::redirect(307, other.url("/back"));
    away.cookie = Some("session=s3cret-c00kie".into());
    r.server.set("/round", away);

    let id = r.add(from_browser(&r, "/away", "x.bin"));
    r.complete(0, id);
    r.check("x.bin", 1, 600_000);
    r.probe(from_browser(&r, "/away", "").request).unwrap();
    let id = r.add(from_browser(&r, "/round", "f.bin"));
    r.complete(0, id);
    let log = other.log();
    assert!(log.len() >= 3);
    for l in log {
        assert_eq!(l.cookie, None, "{}", l.path);
        assert_eq!(l.user_agent.as_deref(), Some(UA));
    }
}

/// Like browsers: other sites learn which site the link was on, but not which page.
#[test]
fn referer_for_other_sites() {
    let r = Rig::new();
    let other = TestServer::start().unwrap();
    other.set("/x", Resource::new(50_000, 1));
    other.set("/back", Resource::redirect(302, r.server.url("/f")));
    r.server.set("/f", Resource::new(50_000, 1));
    r.server
        .set("/away", Resource::redirect(302, other.url("/x")));
    r.server
        .set("/round", Resource::redirect(302, other.url("/back")));
    let (page, site) = (r.server.url("/page"), r.server.url("/"));
    let seen = |s: &TestServer, path: &str| {
        let mut v: Vec<_> = s.log().into_iter().filter(|l| l.path == path).collect();
        v.pop().unwrap().referer
    };
    for path in ["/away", "/round"] {
        r.probe(from_browser(&r, path, "").request).unwrap();
        assert_eq!(seen(&r.server, path), Some(page.clone()));
    }
    assert_eq!(seen(&other, "/x"), Some(site.clone()));
    assert_eq!(seen(&other, "/back"), Some(site.clone()));
    // Once shortened, it stays so.
    assert_eq!(seen(&r.server, "/f"), Some(site.clone()));
    // Also without a redirect, and for the download itself.
    let mut a = from_browser(&r, "/f", "x.bin");
    a.request.url = other.url("/x");
    let id = r.add(a);
    r.complete(0, id);
    assert_eq!(seen(&other, "/x"), Some(site));
}

/// The browser may give the cookies of every address on the way.
#[test]
fn each_site_gets_its_own() {
    let r = Rig::new();
    let other = TestServer::start().unwrap();
    let mut x = Resource::new(50_000, 1);
    x.cookie = Some("theirs=1".into());
    other.set("/x", x);
    r.server.set("/a", Resource::redirect(302, other.url("/x")));
    let mut a = from_browser(&r, "/a", "x.bin");
    a.request.cookies.push(jar(other.url("/"), "theirs=1"));
    let id = r.add(a);
    r.complete(0, id);
    assert!(r
        .server
        .log()
        .iter()
        .all(|l| l.cookie.as_deref() == Some(JAR)));
    let theirs = |l: &dm_testserver::Logged| l.cookie.as_deref() == Some("theirs=1");
    assert!(other.log().iter().all(theirs));
}

#[test]
fn bad_values_are_refused() {
    let r = Rig::new();
    r.server.set("/f", Resource::new(10, 1));
    let site = || r.server.url("/");
    let with = |f: &dyn Fn(&mut RequestSpec)| {
        let mut a = from_browser(&r, "/f", "f.bin");
        f(&mut a.request);
        a
    };
    let long = "x".repeat(40_000);
    let bad: Vec<AddDownload> = vec![
        with(&|q| q.cookies = vec![jar(site(), "a=b\r\nX-Evil: 1")]),
        with(&|q| q.cookies = vec![jar(site(), "a=\0")]),
        with(&|q| q.cookies = vec![jar(site(), &long)]),
        with(&|q| q.cookies = vec![jar("ftp://h/".into(), "a=b")]),
        with(&|q| q.cookies = vec![jar("nonsense".into(), "a=b")]),
        with(&|q| q.cookies = vec![jar(site(), "a=b"); 11]),
        with(&|q| q.user_agent = Some("a\r\nX-Evil: 1".into())),
        with(&|q| q.user_agent = Some(long.clone())),
        with(&|q| q.referer = Some("javascript:1".into())),
    ];
    for a in bad {
        let e = r.probe(a.request.clone()).unwrap_err();
        assert!(matches!(e, EngineError::InvalidInput(_)), "{e:?}");
        assert!(!format!("{e:?}").contains("a=b"));
        let e = r.try_add(a).unwrap_err();
        assert!(matches!(e, EngineError::InvalidInput(_)), "{e:?}");
    }
    assert!(r.server.log().is_empty());
    // Empty ones are simply not there; a long and an odd one work.
    let near = format!("a={}; c=\u{e9}", &long[..30_000]);
    for (cookie, ua) in [("  ", " "), (near.as_str(), UA)] {
        r.server.clear_log();
        let mut a = from_browser(&r, "/f", "");
        a.request.cookies = vec![jar(site(), cookie)];
        a.request.user_agent = Some(ua.into());
        r.probe(a.request).unwrap();
        let l = r.server.log().pop().unwrap();
        assert_eq!(l.cookie.as_deref().unwrap_or(""), cookie.trim());
    }
}

#[test]
fn never_in_debug_output() {
    let r = Rig::new();
    let a = from_browser(&r, "/none", "f.bin");
    let c = Command::Add {
        req: RequestId(1),
        item: a.clone(),
    };
    assert!(!format!("{c:?}").contains("s3cret"));
    let id = r.add(a);
    r.failed(0, id);
    assert!(!format!("{:?}", r.events.borrow()).contains("s3cret"));
}

/// Written by the version before these fields existed.
#[test]
fn older_state_files() {
    let r = Rig::new();
    let mut f = Resource::new(500_000, 1);
    f.throttle = Some(200_000);
    r.server.set("/f", f);
    let id = r.add(r.item("/f", "f.bin"));
    r.until("data", || r.downloaded(id) > 100_000);
    r.stop(id);
    r.close();
    let mut n = 0;
    for (p, b) in all_files(&r.data()) {
        if p.to_string_lossy().contains("state.") {
            let s = String::from_utf8(b).unwrap();
            let old = s
                .replace("\"cookies\":null,", "")
                .replace("\"user_agent\":null,", "");
            assert!(old.len() < s.len());
            std::fs::write(p, old).unwrap();
            n += 1;
        }
    }
    assert!(n > 0);
    r.open();
    assert_eq!(r.status(id), Status::Stopped);
    assert!(r.downloaded(id) > 0);
    r.server.edit("/f", |f| f.throttle = None);
    let from = r.mark();
    r.send(Command::Resume(vec![id]));
    r.complete(from, id);
    r.check("f.bin", 1, 500_000);
}
