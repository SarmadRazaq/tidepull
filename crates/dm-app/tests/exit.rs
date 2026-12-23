//! What the browser has handed over, and has cancelled on its side, must be in the list after any
//! kind of exit.
mod rig;

use dm_api::{Command, Event, Status};
use dm_testserver::TestServer;
use rig::{text, until, wide, Rig, EXIT};
use serde_json::{json, Value};
use std::path::Path;
use std::ptr::null;
use std::sync::Arc;
use std::time::Duration;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const INFO: &str = "New download";
const QUESTION: &str = "Address already in the list";
const SAVE_AS: i32 = 12;

/// Nothing listens there.
fn url(n: usize) -> String {
    format!("http://127.0.0.1:9/f{n}.zip")
}
fn item(url: &str) -> Value {
    json!({"url": url, "referer": "http://127.0.0.1:9/page", "user_agent": "Mozilla/5.0 Test",
        "cookies": [{"url": url, "header": "session=s3cr3t-c00kie"}]})
}
fn leaks(dir: &Path) -> bool {
    std::fs::read_dir(dir).unwrap().flatten().any(|e| {
        let p = e.path();
        if p.is_dir() {
            return leaks(&p);
        }
        let b = std::fs::read(&p).unwrap_or_default();
        b.windows(6).any(|w| w == b"s3cr3t")
    })
}

#[test]
fn everything_undecided_is_saved() {
    let mut r = Rig::new();
    r.start();
    // More than may have windows at once, one twice, and a batch.
    for n in 0..12 {
        r.add(vec![item(&url(n))]);
    }
    r.add(vec![item(&url(3))]);
    r.add((20..23).map(|n| item(&url(n))).collect());
    r.exit();
    let mut want: Vec<String> = (0..12).chain(20..23).map(url).collect();
    want.sort();
    assert_eq!(r.urls(), want);
    for d in r.list() {
        assert_eq!(d["status"], "Stopped", "{d}");
        assert_eq!(d["user_agent"], "Mozilla/5.0 Test");
        assert_eq!(d["referer"], "http://127.0.0.1:9/page");
        assert!(text(&d["cookies"]).len() > 100);
        assert!(text(&d["dir"]).ends_with("Compressed"));
    }
    assert!(!leaks(&r.data()));
}

#[test]
fn what_the_user_did_counts() {
    let mut r = Rig::new();
    r.start();
    r.add(vec![item(&url(1))]);
    let a = r.dialog(INFO);
    // Cancelled: decided.
    unsafe { SendMessageW(a, WM_COMMAND, IDCANCEL as usize, 0) };
    until("end of the window", || r.find(INFO).is_none().then_some(()));
    // Another name typed: kept.
    r.add(vec![item(&url(2))]);
    let b = r.dialog(INFO);
    let path = r.root.join("out").join("Music").join("mine.zip");
    let path = wide(path.to_str().unwrap());
    unsafe { SendDlgItemMessageW(b, SAVE_AS, WM_SETTEXT, 0, path.as_ptr() as isize) };
    r.exit();
    let v = r.list();
    assert_eq!(v.len(), 1, "{v:?}");
    assert_eq!(v[0]["file_name"], "mine.zip");
    assert!(text(&v[0]["dir"]).ends_with("Music"));
}

/// Start was pressed, but the program ends before the engine has answered that the file is there.
#[test]
fn refused_at_the_last_moment() {
    let mut r = Rig::new();
    let there = r.root.join("out").join("Compressed").join("f1.zip");
    std::fs::write(&there, "precious").unwrap();
    r.start();
    r.add(vec![item(&url(1))]);
    let w = r.dialog(INFO);
    unsafe { SendMessageW(w, WM_COMMAND, IDOK as usize, 0) };
    r.sign_out();
    let v = r.list();
    assert_eq!(v.len(), 1, "{v:?}");
    assert_eq!(v[0]["file_name"], "f1 (2).zip");
    assert_eq!(std::fs::read(there).unwrap(), b"precious");
}

/// Also: keys meant for the browser do not answer a question that was already open.
#[test]
fn signing_out_with_a_question_open() {
    let mut r = Rig::new();
    r.start();
    r.add(vec![item(&url(1))]);
    r.exit();
    assert_eq!(r.list().len(), 1);

    r.start();
    r.add(vec![item(&url(1))]);
    let q = r.dialog(QUESTION);
    // Long enough for the question's own guard to be over.
    std::thread::sleep(Duration::from_millis(1000));
    r.add(vec![item(&url(1))]);
    unsafe {
        PostMessageW(q, WM_KEYDOWN, 27, 1);
        PostMessageW(q, WM_KEYUP, 27, 0xC000_0001u32 as isize);
    }
    std::thread::sleep(Duration::from_millis(400));
    assert_eq!(unsafe { IsWindow(q) }, 1, "a stray key answered it");

    r.add(vec![item(&url(2))]);
    r.add(vec![item(&url(3))]);
    r.sign_out();
    // The first is there already and can be resumed.
    assert_eq!(r.urls(), [url(1), url(2), url(3)]);
}

/// Those of a batch that were confirmed are added once, those left out not at all.
#[test]
fn batch_confirmed_just_before() {
    let mut r = Rig::new();
    r.start();
    r.add((1..4).map(|n| item(&url(n))).collect());
    let w = r.dialog("Add several downloads");
    unsafe { SendMessageW(w, WM_COMMAND, IDOK as usize, 0) };
    r.sign_out();
    assert_eq!(r.urls(), [url(1), url(2), url(3)]);
    assert!(r.list().iter().all(|d| d["status"] == "Queued"));
}

/// The question about running downloads still comes, and stray keys do not answer it either.
#[test]
fn exit_question() {
    let s = TestServer::start().unwrap();
    let u = s.url("/slow/5m/slow.zip");
    let mut r = Rig::new();
    r.start();
    r.add(vec![item(&u)]);
    let w = r.dialog(INFO);
    unsafe { SendMessageW(w, WM_COMMAND, IDOK as usize, 0) };
    until("request", || {
        let running = s.log().iter().filter(|l| l.range.is_some()).count() > 1;
        (running && r.find(INFO).is_none()).then_some(())
    });
    r.add(vec![item(&url(1))]);
    r.dialog(INFO);
    let main = unsafe { FindWindowW(wide("TidepullMain").as_ptr(), null()) };
    unsafe { PostMessageW(main, WM_COMMAND, EXIT, 0) };
    let q = r.dialog("Exit Tidepull");
    std::thread::sleep(Duration::from_millis(1000));
    // The same address again brings the question up again.
    r.add(vec![item(&u)]);
    unsafe { PostMessageW(GetDlgItem(q, IDNO), WM_CHAR, 'y' as usize, 1) };
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(unsafe { IsWindow(q) }, 1, "a stray key answered it");
    std::thread::sleep(Duration::from_millis(500));
    unsafe { PostMessageW(GetDlgItem(q, IDNO), WM_CHAR, 'y' as usize, 1) };
    r.gone();
    let mut want = [url(1), u];
    want.sort();
    assert_eq!(r.urls(), want);
}

/// A saved one really can be downloaded afterwards.
#[test]
fn saved_ones_can_be_resumed() {
    let s = TestServer::start().unwrap();
    let u = s.url("/cookie/50k/members.zip");
    let mut r = Rig::new();
    r.start();
    r.add(vec![json!({"url": u, "file_name": "from-browser.zip",
        "cookies": [{"url": s.url("/"), "header": "session=ok"}]})]);
    r.dialog(INFO);
    r.exit();
    let cfg = dm_engine::EngineConfig {
        data_dir: r.data(),
        video: Default::default(),
    };
    let e = dm_engine::start(cfg, Arc::new(|| {})).unwrap();
    let d = e.initial_state().downloads;
    assert_eq!((d.len(), &d[0].status), (1, &Status::Stopped));
    assert_eq!(d[0].file_name, "from-browser.zip");
    e.send(Command::Resume(vec![d[0].id])).unwrap();
    until("completion", || {
        let done = |e: &Event| matches!(e, Event::Completed(_));
        e.drain_events().iter().any(done).then_some(())
    });
    e.shutdown();
}
