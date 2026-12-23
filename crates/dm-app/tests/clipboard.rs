//! Copied addresses, on a window station of our own: it has its own clipboard, and the user's is
//! neither read nor changed. One test only, because the station belongs to the whole process.
mod rig;

use rig::{shown, until, wide, Rig};
use std::ptr::{null, null_mut};
use std::time::Duration;
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::System::DataExchange::*;
use windows_sys::Win32::System::Memory::*;
use windows_sys::Win32::System::StationsAndDesktops::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const VIDEO: &str = "Download a video";

fn station_name(h: HANDLE) -> String {
    let mut b = [0u16; 200];
    let size = size_of_val(&b) as u32;
    let ok =
        unsafe { GetUserObjectInformationW(h, UOI_NAME, b.as_mut_ptr().cast(), size, null_mut()) };
    assert!(ok != 0);
    let n = b.iter().position(|c| *c == 0).unwrap();
    String::from_utf16_lossy(&b[..n])
}
fn copy(s: &str) {
    unsafe {
        assert_ne!(station_name(GetProcessWindowStation()), "WinSta0");
        until("clipboard", || {
            (OpenClipboard(null_mut()) != 0).then_some(())
        });
        EmptyClipboard();
        let w = wide(s);
        let h = GlobalAlloc(GMEM_MOVEABLE, w.len() * 2);
        std::ptr::copy_nonoverlapping(w.as_ptr(), GlobalLock(h).cast(), w.len());
        GlobalUnlock(h);
        assert!(!SetClipboardData(13, h).is_null());
        CloseClipboard();
    }
}

#[test]
fn a_copied_video_address() {
    let name = unsafe {
        let s = CreateWindowStationW(null(), 0, GENERIC_ALL, null());
        assert!(!s.is_null() && SetProcessWindowStation(s) != 0);
        station_name(GetProcessWindowStation())
    };
    assert_ne!(name, "WinSta0");
    let mut r = Rig::new();
    r.station = Some(name);
    r.extra = "--mock";
    std::fs::write(
        r.data().join("ui.json"),
        r#"{"version":1,"watch_clipboard":true}"#,
    )
    .unwrap();
    r.start();
    let count = |t: &str| r.windows().iter().filter(|w| w.1 == t).count();
    copy("https://www.youtube.com/");
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(count(VIDEO), 0);
    copy("https://youtu.be/aqz-KE-bpKQ?si=1");
    let w = r.dialog(VIDEO);
    copy("https://www.youtube.com/watch?v=aqz-KE-bpKQ&t=9");
    copy("https://www.youtube.com/shorts/dQw4w9WgXcQ");
    until("two windows", || (count(VIDEO) == 2).then_some(()));
    until("qualities", || {
        shown(unsafe { GetDlgItem(w, 12) }).then_some(())
    });
    assert_eq!(count("Add a link"), 0);
    // However many are copied, there are never more than ten windows.
    for n in 10..22 {
        copy(&format!("https://youtu.be/abcdefghi{n}"));
        std::thread::sleep(Duration::from_millis(150));
    }
    assert_eq!(count(VIDEO), 10);
    // Files still go to the usual window.
    copy("https://a.test/x.zip");
    r.dialog("Add a link");
}
