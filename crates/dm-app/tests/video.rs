//! Videos from streaming sites in the real windows, with the simulated engine.
mod rig;

use dm_api::browser::{REFUSED, TAKEN};
use rig::{until, wide, Rig};
use serde_json::json;
use std::ptr::{null, null_mut};
use std::time::Duration;
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::UI::Controls::*;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::IsWindowEnabled;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const VIDEO: &str = "Download a video";
const QUALITY: i32 = 12;
const SAVE_AS: i32 = 14;
const SIZE: i32 = 19;
const MESSAGE: i32 = 22;
const UPDATE: i32 = 23;
const RETRY: i32 = 24;
const END: usize = 0x23;
const ADD: usize = 1001;

fn rig() -> Rig {
    let mut r = Rig::new();
    r.extra = "--mock";
    r.start();
    r
}
fn send(r: &Rig, url: &str) -> isize {
    let page = json!({"url": url, "title": "Sea & sky: part 1"});
    r.message(&json!({"v": 1, "type": "video", "page": page}))
}
/// All visible windows whose title ends like this.
fn windows(r: &Rig, end: &str) -> Vec<HWND> {
    r.windows()
        .into_iter()
        .filter(|(_, t)| t.ends_with(end))
        .map(|x| x.0)
        .collect()
}
fn window(r: &Rig, end: &str) -> HWND {
    until(end, || windows(r, end).pop())
}
fn item(w: HWND, id: i32) -> HWND {
    let h = unsafe { GetDlgItem(w, id) };
    assert!(!h.is_null());
    h
}
fn shown(w: HWND, id: i32) -> bool {
    unsafe { IsWindowVisible(item(w, id)) != 0 }
}
fn tab_open(w: HWND) -> bool {
    shown(w, 10)
}
/// How many controls with this number can be seen, on the pages of tabs too.
fn visible_below(w: HWND, id: i32) -> usize {
    unsafe extern "system" fn look(h: HWND, v: LPARAM) -> BOOL {
        let v = &mut *(v as *mut (i32, usize));
        if GetDlgCtrlID(h) == v.0 && IsWindowVisible(h) != 0 {
            v.1 += 1;
        }
        1
    }
    let mut v = (id, 0);
    unsafe { EnumChildWindows(w, Some(look), &mut v as *mut _ as isize) };
    v.1
}
fn on(w: HWND, id: i32) -> bool {
    unsafe { IsWindowEnabled(item(w, id)) != 0 }
}
fn get(w: HWND, id: i32) -> String {
    let mut b = [0u16; 600];
    let n = unsafe { SendMessageW(item(w, id), WM_GETTEXT, b.len(), b.as_mut_ptr() as isize) };
    String::from_utf16_lossy(&b[..n as usize])
}
fn press(w: HWND, id: i32) {
    unsafe { PostMessageW(w, WM_COMMAND, id as usize, 0) };
}
fn key(w: HWND, k: usize) {
    unsafe {
        PostMessageW(w, WM_KEYDOWN, k, 1);
        PostMessageW(w, WM_KEYUP, k, 0xC000_0001u32 as isize);
    }
}
fn ready(w: HWND) {
    until("qualities", || shown(w, QUALITY).then_some(()));
    assert!(!shown(w, MESSAGE) && on(w, IDOK));
}

#[test]
fn from_the_browser_to_the_file() {
    let r = rig();
    assert_eq!(send(&r, "file:///c:/x"), REFUSED);
    assert_eq!(send(&r, "https://v.test/a"), TAKEN);
    let w = window(&r, VIDEO);
    // Escape and Enter that were meant for the browser.
    key(w, 27);
    key(item(w, IDCANCEL), 13);
    assert!(get(w, MESSAGE).starts_with("Looking for qualities"));
    assert!(!on(w, IDOK) && !on(w, SAVE_AS) && on(w, IDCANCEL));
    press(w, IDOK);
    // The same page again brings no second window, another page does.
    assert_eq!(send(&r, "https://v.test/a"), TAKEN);
    assert_eq!(send(&r, "https://v.test/b"), TAKEN);
    until("two windows", || {
        (windows(&r, VIDEO).len() == 2).then_some(())
    });
    ready(w);
    assert_eq!(windows(&r, VIDEO).len(), 2);

    let l = item(w, QUALITY);
    let selected =
        || unsafe { SendMessageW(l, LVM_GETNEXTITEM, usize::MAX, LVNI_SELECTED as isize) };
    assert_eq!(unsafe { SendMessageW(l, LVM_GETITEMCOUNT, 0, 0) }, 7);
    assert_eq!(selected(), 2);
    assert!(
        get(w, SAVE_AS).ends_with(r"Video\Sea & sky_ part 1.mp4"),
        "{}",
        get(w, SAVE_AS)
    );
    std::thread::sleep(Duration::from_millis(800));
    key(l, END);
    until("last row", || (selected() == 6).then_some(()));
    until("other name", || {
        get(w, SAVE_AS)
            .ends_with(r"Music\Sea & sky_ part 1.m4a")
            .then_some(())
    });
    assert_eq!(get(w, SIZE), "12.00 MB");

    press(w, IDOK);
    let p = window(&r, "Sea & sky_ part 1.m4a");
    // With everything open, the list of connections stays away: the video tool tells of none.
    if !tab_open(p) {
        press(p, 12);
    }
    until("details", || tab_open(p).then_some(()));
    assert_eq!(visible_below(p, 15), 0, "connections of a video");
    let c = window(&r, "Download complete");
    assert!(get(c, 12).starts_with("Sound only M4A, "), "{}", get(c, 12));
    assert_eq!(windows(&r, VIDEO).len(), 1);
    // The other one is still open and simply goes.
    r.sign_out();
}

#[test]
fn a_typed_name_stays() {
    let r = rig();
    send(&r, "https://v.test/a");
    let w = window(&r, VIDEO);
    ready(w);
    let mine = wide(r"C:\Mine\clip.mp4");
    unsafe { SendMessageW(item(w, SAVE_AS), WM_SETTEXT, 0, mine.as_ptr() as isize) };
    std::thread::sleep(Duration::from_millis(800));
    key(item(w, QUALITY), END);
    until("other ending", || {
        (get(w, SAVE_AS) == r"C:\Mine\clip.m4a").then_some(())
    });
}

#[test]
fn problems_and_the_update() {
    let r = rig();
    send(&r, "https://v.test/drm");
    let w = window(&r, VIDEO);
    until("problem", || {
        get(w, MESSAGE).contains("copy-protected").then_some(())
    });
    assert!(!shown(w, UPDATE) && !shown(w, RETRY) && !on(w, IDOK));
    press(w, IDCANCEL);
    until("end", || windows(&r, VIDEO).is_empty().then_some(()));

    send(&r, "https://v.test/outdated");
    let w = window(&r, VIDEO);
    until("offer", || shown(w, UPDATE).then_some(()));
    assert!(get(w, MESSAGE).contains("GitHub") && shown(w, RETRY));
    press(w, UPDATE);
    until("update", || {
        get(w, MESSAGE).starts_with("Updating").then_some(())
    });
    // After it the question is asked again by itself.
    ready(w);
}

#[test]
fn a_download_that_the_update_saves() {
    let r = rig();
    send(&r, "https://v.test/breaks");
    let w = window(&r, VIDEO);
    ready(w);
    std::thread::sleep(Duration::from_millis(800));
    key(item(w, QUALITY), END);
    until("last row", || {
        get(w, SAVE_AS).ends_with(".m4a").then_some(())
    });
    press(w, IDOK);
    let p = window(&r, "part 1.m4a");
    until("offer", || shown(p, 17).then_some(()));
    press(p, 17);
    window(&r, "Download complete");
}

#[test]
fn addresses_of_youtube_from_everywhere() {
    let r = rig();
    // A link sent like a file, by the add-on's menu.
    let v = json!({"v": 1, "type": "add", "items": [{"url": "https://youtu.be/aqz-KE-bpKQ?si=x"}]});
    assert_eq!(r.message(&v), TAKEN);
    let w = window(&r, VIDEO);
    assert_eq!(get(w, 10), "https://www.youtube.com/watch?v=aqz-KE-bpKQ");
    // The same video as an argument of a second launch.
    r.launch("https://www.youtube.com/shorts/aqz-KE-bpKQ");
    // Add URL.
    unsafe { PostMessageW(r.main(), WM_COMMAND, ADD, 0) };
    let a = window(&r, "Add a link");
    let u = wide("https://www.youtube.com/watch?v=dQw4w9WgXcQ&t=5s");
    unsafe { SendMessageW(item(a, 10), WM_SETTEXT, 0, u.as_ptr() as isize) };
    press(a, IDOK);
    until("two windows", || {
        (windows(&r, VIDEO).len() == 2).then_some(())
    });
    assert!(windows(&r, "New download").is_empty());
}

/// A page can show another video without a new address; then only the playlists differ.
#[test]
fn another_video_on_the_same_address() {
    let r = rig();
    let video = |url: &str, streams: &[&str]| {
        let page = json!({"url": url, "title": "x", "streams": streams});
        let m = json!({"v": 1, "type": "video", "page": page});
        assert_eq!(r.message(&m), TAKEN);
    };
    let (one, two) = ("https://c.test/1.m3u8", "https://c.test/2.m3u8");
    let count = |n: usize| {
        until("windows", || (windows(&r, VIDEO).len() == n).then_some(()));
        std::thread::sleep(Duration::from_millis(400));
        assert_eq!(windows(&r, VIDEO).len(), n);
    };
    video("https://v.test/p", &[one]);
    count(1);
    video("https://v.test/p", &[two, one]);
    count(2);
    // The same ones in another order are the same video.
    video("https://v.test/p", &[one, two]);
    count(2);
    // The address of a YouTube page says which video it is.
    video("https://youtu.be/aqz-KE-bpKQ", &[one]);
    count(3);
    video("https://www.youtube.com/watch?v=aqz-KE-bpKQ", &[two]);
    count(3);
}

#[test]
fn videos_among_many_links() {
    const BATCH: &str = "Add several downloads";
    let r = rig();
    let add = |v: &[&str]| r.add(v.iter().map(|u| json!({"url": u})).collect());
    let (a, b) = (
        "https://www.youtube.com/watch?v=aqz-KE-bpKQ",
        "https://www.youtube.com/watch?v=dQw4w9WgXcQ",
    );
    add(&[a, "https://f.test/1.zip", b, "https://f.test/2.zip", a]);
    let w = window(&r, BATCH);
    assert_eq!(get(w, 19), "2 of 2 ticked");
    assert!(
        get(w, 21).starts_with("2 YouTube videos left out"),
        "{}",
        get(w, 21)
    );
    press(w, IDCANCEL);
    until("end", || windows(&r, BATCH).is_empty().then_some(()));
    // One video however often: that is a wish for this video.
    add(&[a, "https://youtu.be/aqz-KE-bpKQ"]);
    let w = window(&r, VIDEO);
    press(w, IDCANCEL);
    // Only videos: says why there is nothing to choose.
    add(&[a, b]);
    window(&r, "Videos are added one at a time");
    assert!(windows(&r, BATCH).is_empty());
}

#[test]
fn later_again_and_removed() {
    let r = rig();
    send(&r, "https://v.test/a");
    let w = window(&r, VIDEO);
    ready(w);
    std::thread::sleep(Duration::from_millis(800));
    key(item(w, QUALITY), END);
    until("last row", || {
        get(w, SAVE_AS).ends_with(".m4a").then_some(())
    });
    press(w, 21);
    let q = window(&r, "Download later");
    // The second queue is empty.
    unsafe { SendMessageW(item(q, 10), CB_SETCURSEL, 1, 0) };
    press(q, IDOK);
    until("end", || windows(&r, VIDEO).is_empty().then_some(()));

    let l = unsafe { FindWindowExW(r.main(), null_mut(), wide("SysListView32").as_ptr(), null()) };
    until("row", || {
        (unsafe { SendMessageW(l, LVM_GETITEMCOUNT, 0, 0) } == 14).then_some(())
    });
    key(l, END);
    until("selection", || {
        let n = unsafe { SendMessageW(l, LVM_GETNEXTITEM, usize::MAX, LVNI_SELECTED as isize) };
        (n == 13).then_some(())
    });
    press(r.main(), 1074);
    let p = window(&r, "Properties");
    assert_eq!(get(p, 24), "Overnight");
    assert_eq!(get(p, 27), "Sound only M4A");
    let status = |s: &str| until(s, || get(p, 20).starts_with(s).then_some(()));
    status("Waiting in the queue");
    press(r.main(), 3001);
    status("Receiving data");
    status("Finishing the file");
    status("Complete");
    // Queues run unattended.
    assert!(windows(&r, "Download complete").is_empty());

    press(r.main(), 1013);
    status("Receiving data");
    assert!(!get(p, 22).contains("100.00%"));
    status("Complete");
    press(r.main(), 1013);
    status("Receiving data");
    press(r.main(), 1011);
    let d = window(&r, "Remove downloads");
    press(d, IDOK);
    until("end", || windows(&r, "Properties").is_empty().then_some(()));
    assert_eq!(unsafe { SendMessageW(l, LVM_GETITEMCOUNT, 0, 0) }, 13);
}
