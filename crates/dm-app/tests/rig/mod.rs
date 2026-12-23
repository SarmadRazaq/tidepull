//! The real program on a desktop of its own, with its own data folder.
#![allow(dead_code)]
use dm_api::browser::{instance_name, HIDDEN_CLASS, MAGIC, TAKEN};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::System::DataExchange::COPYDATASTRUCT;
use windows_sys::Win32::System::StationsAndDesktops::*;
use windows_sys::Win32::System::Threading::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

pub const EXIT: usize = 1005;

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}
pub fn until<T>(what: &str, mut f: impl FnMut() -> Option<T>) -> T {
    let t0 = Instant::now();
    loop {
        if let Some(v) = f() {
            return v;
        }
        assert!(t0.elapsed() < Duration::from_secs(40), "no {what}");
        std::thread::sleep(Duration::from_millis(15));
    }
}

/// By its own style: on a window station without a screen nothing counts as visible.
pub fn shown(h: HWND) -> bool {
    unsafe { GetWindowLongW(h, GWL_STYLE) as u32 & WS_VISIBLE != 0 }
}

/// One data folder and one desktop, for as many runs as a test needs.
pub struct Rig {
    pub root: PathBuf,
    desk: String,
    process: HANDLE,
    /// More arguments for the program.
    pub extra: &'static str,
    /// Window station with a clipboard of its own, which the program then may use.
    pub station: Option<String>,
}
impl Rig {
    pub fn new() -> Rig {
        static N: AtomicU32 = AtomicU32::new(0);
        let n = N.fetch_add(1, Ordering::Relaxed);
        let desk = format!("tidepull-test-{}-{n}", std::process::id());
        let root = std::env::temp_dir().join(&desk);
        let folder = |c: &str, e: &[&str]| {
            let d = root.join("out").join(c);
            std::fs::create_dir_all(&d).unwrap();
            json!({"category": c, "extensions": e, "dir": d})
        };
        let settings = json!({
            "max_connections": 4, "site_limits": [], "speed_limit": null, "proxy": "None",
            "categories": [folder("General", &[]), folder("Compressed", &["zip"]),
                folder("Documents", &["pdf"]), folder("Music", &["mp3"]),
                folder("Programs", &["exe"]), folder("Video", &["mp4"])],
            "max_retries": 0, "retry_delay_secs": 1, "read_timeout_secs": 20,
        });
        let data = root.join("data");
        std::fs::create_dir_all(&data).unwrap();
        let file = json!({"schema": 1, "settings": settings});
        std::fs::write(data.join("settings.json"), file.to_string()).unwrap();
        unsafe {
            let name = wide(&desk);
            let d = CreateDesktopW(name.as_ptr(), null(), null(), 0, GENERIC_ALL, null());
            assert!(!d.is_null() && SetThreadDesktop(d) != 0);
        }
        Rig {
            root,
            desk,
            process: null_mut(),
            extra: "",
            station: None,
        }
    }
    pub fn data(&self) -> PathBuf {
        self.root.join("data")
    }
    pub fn start(&mut self) {
        self.process = self.run("--minimized");
        until("answer", || {
            (self.message(&json!({"v": 1, "type": "ping"})) == TAKEN).then_some(())
        });
    }
    /// A second launch with an address, which hands it to the first one.
    pub fn launch(&self, url: &str) {
        let p = self.run(url);
        assert_eq!(unsafe { WaitForSingleObject(p, 30_000) }, WAIT_OBJECT_0);
    }
    fn run(&self, args: &str) -> HANDLE {
        let line = format!(
            "\"{}\" --no-shell {} {} --data-dir \"{}\" {args}",
            env!("CARGO_BIN_EXE_tidepull"),
            if self.station.is_none() {
                "--no-clipboard"
            } else {
                ""
            },
            self.extra,
            self.data().display()
        );
        unsafe {
            let mut desk = wide(&match &self.station {
                Some(s) => format!("{s}\\{}", self.desk),
                None => self.desk.clone(),
            });
            let mut si: STARTUPINFOW = std::mem::zeroed();
            si.cb = size_of::<STARTUPINFOW>() as u32;
            si.lpDesktop = desk.as_mut_ptr();
            let mut pi: PROCESS_INFORMATION = std::mem::zeroed();
            let ok = CreateProcessW(
                null(),
                wide(&line).as_mut_ptr(),
                null(),
                null(),
                0,
                CREATE_NO_WINDOW,
                null(),
                null(),
                &si,
                &mut pi,
            );
            assert!(ok != 0);
            CloseHandle(pi.hThread);
            pi.hProcess
        }
    }
    pub fn main(&self) -> HWND {
        unsafe { FindWindowW(wide("TidepullMain").as_ptr(), null()) }
    }
    /// The visible windows on this desktop with their titles.
    pub fn windows(&self) -> Vec<(HWND, String)> {
        unsafe extern "system" fn add(h: HWND, v: LPARAM) -> BOOL {
            let mut b = [0u16; 300];
            let n = GetWindowTextW(h, b.as_mut_ptr(), b.len() as i32);
            if shown(h) {
                let v = &mut *(v as *mut Vec<(HWND, String)>);
                v.push((h, String::from_utf16_lossy(&b[..n as usize])));
            }
            1
        }
        let mut v = vec![];
        unsafe { EnumWindows(Some(add), &mut v as *mut _ as isize) };
        v
    }
    pub fn hidden(&self) -> HWND {
        let name = wide(&instance_name(&self.data()));
        unsafe { FindWindowW(wide(HIDDEN_CLASS).as_ptr(), name.as_ptr()) }
    }
    pub fn message(&self, v: &Value) -> isize {
        let b = v.to_string();
        let c = COPYDATASTRUCT {
            dwData: MAGIC,
            cbData: b.len() as u32,
            lpData: b.as_ptr() as *mut _,
        };
        unsafe { SendMessageW(self.hidden(), WM_COPYDATA, 0, &c as *const _ as isize) }
    }
    pub fn add(&self, items: Vec<Value>) {
        let v = json!({"v": 1, "type": "add", "items": items});
        assert_eq!(self.message(&v), TAKEN);
    }
    pub fn find(&self, title: &str) -> Option<HWND> {
        let h = unsafe { FindWindowW(wide("#32770").as_ptr(), wide(title).as_ptr()) };
        (!h.is_null() && shown(h)).then_some(h)
    }
    pub fn dialog(&self, title: &str) -> HWND {
        until(title, || self.find(title))
    }
    /// What setup and the menus do.
    pub fn exit(&self) {
        unsafe {
            let h = FindWindowW(wide("TidepullMain").as_ptr(), null());
            assert!(PostMessageW(h, WM_COMMAND, EXIT, 0) != 0);
        }
        self.gone();
    }
    pub fn gone(&self) {
        let r = unsafe { WaitForSingleObject(self.process, 30_000) };
        assert_eq!(r, WAIT_OBJECT_0, "still running");
    }
    /// Windows ends the process as soon as the message has been answered.
    pub fn sign_out(&self) {
        unsafe {
            assert_eq!(SendMessageW(self.hidden(), WM_QUERYENDSESSION, 0, 0), 1);
            SendMessageW(self.hidden(), WM_ENDSESSION, 1, 0);
            TerminateProcess(self.process, 0);
        }
        self.gone();
    }
    /// The stored downloads by number.
    pub fn list(&self) -> Vec<Value> {
        let mut v: Vec<(u64, Value)> = std::fs::read_dir(self.data().join("downloads"))
            .unwrap()
            .map(|e| {
                let e = e.unwrap();
                let id = e.file_name().to_str().unwrap().parse().unwrap();
                let b = std::fs::read(e.path().join("state.json")).unwrap();
                (id, serde_json::from_slice(&b).unwrap())
            })
            .collect();
        v.sort_by_key(|x| x.0);
        v.into_iter().map(|x| x.1).collect()
    }
    pub fn urls(&self) -> Vec<String> {
        let mut v: Vec<String> = self.list().iter().map(|r| text(&r["url"])).collect();
        v.sort();
        v
    }
}
impl Drop for Rig {
    fn drop(&mut self) {
        unsafe {
            TerminateProcess(self.process, 1);
            WaitForSingleObject(self.process, 5000);
        }
        let _ = std::fs::remove_dir_all(&self.root);
    }
}
pub fn text(v: &Value) -> String {
    v.as_str().unwrap_or_default().into()
}
