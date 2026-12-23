//! Going on with a new link, and shutting down the PC afterwards. The rig starts the program
//! with `--no-shell`, so it only says that it would shut down.
mod rig;

use dm_testserver::{content, Resource, TestServer};
use rig::{until, wide, Rig};
use serde_json::{json, Value};
use std::time::Duration;
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const MB: u64 = 1 << 20;
const INFO: &str = "New download";
const LINK: &str = "Get a new link";
const OFF: &str = "Shutting down the PC";
const SELECT_ALL: usize = 1077;
const NEW_LINK: usize = 1079;
const POWER_OFF: usize = 1080;

fn press(w: HWND, id: i32) {
    unsafe { SendMessageW(w, WM_COMMAND, id as usize, 0) };
}
fn command(r: &Rig, id: usize) {
    unsafe { SendMessageW(r.main(), WM_COMMAND, id, 0) };
}
fn type_in(w: HWND, id: i32, s: &str) {
    unsafe { SendDlgItemMessageW(w, id, WM_SETTEXT, 0, wide(s).as_ptr() as isize) };
}
fn read(w: HWND, id: i32) -> String {
    let mut b = [0u16; 500];
    let n = unsafe { SendDlgItemMessageW(w, id, WM_GETTEXT, b.len(), b.as_mut_ptr() as isize) };
    String::from_utf16_lossy(&b[..n as usize])
}
fn start(r: &Rig, item: Value) {
    r.add(vec![item]);
    let w = r.dialog(INFO);
    press(w, IDOK);
    until("added", || r.find(INFO).is_none().then_some(()));
}
fn file(seed: u64, rate: Option<u64>) -> Resource {
    let mut f = Resource::new(2 * MB, seed);
    f.etag = Some(format!("\"{seed}-{}\"", rate.is_some()));
    f.throttle = rate;
    f
}
fn failed(r: &Rig) -> bool {
    r.list()[0]["status"]["Failed"]["Http"]["status"] == 403
}
/// A download that broke off because its link has expired, and the window for a new one.
fn expired(r: &Rig, s: &TestServer) -> HWND {
    s.set("/old/a.zip", file(1, Some(400_000)));
    let page = s.url("/page");
    start(r, json!({"url": s.url("/old/a.zip"), "referer": page}));
    std::thread::sleep(Duration::from_millis(2500));
    command(r, SELECT_ALL);
    command(r, 1010);
    until("pause", || {
        (r.list()[0]["status"] == "Stopped").then_some(())
    });
    s.edit("/old/a.zip", |f| f.errors = vec![(403, None); 50].into());
    command(r, 1012);
    until("failure", || failed(r).then_some(()));
    s.clear_log();
    command(r, NEW_LINK);
    r.dialog(LINK)
}
fn finished(r: &Rig, s: &TestServer) {
    until("the file", || {
        (r.list()[0]["status"] == "Complete").then_some(())
    });
    let got = std::fs::read(r.root.join("out").join("Compressed").join("a.zip")).unwrap();
    assert!(got == content(1, 2 * MB), "wrong content");
    assert_eq!(r.list().len(), 1);
    // What was there has not been fetched again.
    let new = s.log().into_iter().filter(|l| l.path == "/new/x");
    let mut starts = new.map(|l| l.range.unwrap_or_default());
    assert!(starts.all(|x| x != "bytes=0-" || x.is_empty()));
}

#[test]
fn the_browser_brings_the_new_link() {
    let s = TestServer::start().unwrap();
    let mut r = Rig::new();
    r.start();
    let w = expired(&r, &s);
    assert_eq!(read(w, 10), "a.zip");
    // Something else that starts meanwhile gets its own window.
    r.add(vec![json!({"url": "http://127.0.0.1:9/b.zip", "size": 5})]);
    press(r.dialog(INFO), IDCANCEL);
    until("end", || r.find(INFO).is_none().then_some(()));
    assert!(r.find(LINK).is_some());

    s.set("/new/x", file(1, None));
    r.add(vec![
        json!({"url": s.url("/new/x"), "file_name": "a.zip", "size": 2 * MB}),
    ]);
    until("end", || r.find(LINK).is_none().then_some(()));
    finished(&r, &s);
    assert!(r.find(INFO).is_none());
}

#[test]
fn a_pasted_link_is_checked_first() {
    let s = TestServer::start().unwrap();
    let mut r = Rig::new();
    r.start();
    let w = expired(&r, &s);
    s.set("/small", Resource::new(7000, 3));
    type_in(w, 14, "nonsense");
    press(w, IDOK);
    assert!(read(w, 15).contains("not an http"), "{}", read(w, 15));
    type_in(w, 14, &s.url("/small"));
    press(w, IDOK);
    until("refusal", || {
        read(w, 15).contains("another file").then_some(())
    });
    assert!(failed(&r), "something was changed");

    s.set("/new/x", file(1, None));
    type_in(w, 14, &s.url("/new/x"));
    press(w, IDOK);
    finished(&r, &s);
}

/// The browser did not say how big it is, and it turns out to be something else.
#[test]
fn a_wrong_guess_becomes_a_new_download() {
    let s = TestServer::start().unwrap();
    let mut r = Rig::new();
    r.start();
    expired(&r, &s);
    s.set("/other", Resource::new(7000, 3));
    r.add(vec![json!({"url": s.url("/other"), "file_name": "a.zip"})]);
    r.dialog(INFO);
    assert!(r.find(LINK).is_some());
    assert!(failed(&r));
}

fn quick(r: &Rig, s: &TestServer, n: u32) {
    let path = format!("/q{n}.zip");
    s.set(&path, Resource::new(50_000, n as u64));
    start(r, json!({"url": s.url(&path)}));
}

#[test]
fn shuts_down_after_the_last_one() {
    let s = TestServer::start().unwrap();
    let mut r = Rig::new();
    r.start();
    // Not chosen: nothing happens.
    quick(&r, &s, 1);
    std::thread::sleep(Duration::from_millis(1500));
    assert!(r.find(OFF).is_none());
    command(&r, POWER_OFF);
    std::thread::sleep(Duration::from_millis(1200));
    assert!(r.find(OFF).is_none(), "nothing has ended since");

    s.set("/slow.zip", file(5, Some(500_000)));
    start(&r, json!({"url": s.url("/slow.zip")}));
    quick(&r, &s, 2);
    std::thread::sleep(Duration::from_millis(1200));
    assert!(r.find(OFF).is_none(), "one still runs");
    let w = r.dialog(OFF);
    assert_eq!(
        r.list()
            .iter()
            .filter(|d| d["status"] == "Complete")
            .count(),
        3
    );
    // Cancel switches it off.
    press(w, IDCANCEL);
    quick(&r, &s, 3);
    std::thread::sleep(Duration::from_millis(1500));
    assert!(r.find(OFF).is_none());

    // Pausing is not finishing.
    command(&r, POWER_OFF);
    s.set("/slow2.zip", file(6, Some(200_000)));
    start(&r, json!({"url": s.url("/slow2.zip")}));
    std::thread::sleep(Duration::from_millis(1200));
    command(&r, 1014);
    std::thread::sleep(Duration::from_millis(1500));
    assert!(r.find(OFF).is_none());

    // Left alone, it closes the program, and everything is in the list.
    quick(&r, &s, 4);
    let w = r.dialog(OFF);
    for _ in 0..59 {
        unsafe { SendMessageW(w, WM_TIMER, 1, 0) };
    }
    assert!(read(w, 11).contains("in 1 second."), "{}", read(w, 11));
    r.gone();
    assert_eq!(r.list().len(), 6);
    assert_eq!(
        r.list().iter().filter(|d| d["status"] == "Stopped").count(),
        1
    );
}
