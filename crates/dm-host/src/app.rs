//! Finds the running program, or starts the one beside this file, and hands a message over.
use crate::Problem;
use dm_api::browser::*;
use serde::Deserialize;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::ptr::null;
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::System::DataExchange::COPYDATASTRUCT;
use windows_sys::Win32::System::Threading::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

/// The add-on gets its answer within ten seconds of asking, whatever happens. It holds the
/// browser's own download meanwhile.
const LIMIT: Duration = Duration::from_millis(9500);
const ANSWER_LIMIT: Duration = Duration::from_secs(4);
/// With less than this left, a program that is only a little slow would take the message after
/// we have given up, and the browser would download the file as well.
const LEAST: Duration = Duration::from_millis(500);

/// Test aid, never installed: `tidepull-host.dev.json` beside this file.
#[derive(Deserialize, Default)]
struct Dev {
    data_dir: Option<PathBuf>,
    /// Adds `--no-shell --no-clipboard`.
    #[serde(default)]
    quiet: bool,
}

struct Place {
    exe: PathBuf,
    dev: Dev,
}
impl Place {
    fn find() -> Option<Place> {
        let me = std::env::current_exe().ok()?;
        let dev = std::fs::read(me.with_file_name("tidepull-host.dev.json"))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        Some(Place {
            // Installed as Tidepull.exe; Windows does not mind the case.
            exe: me.with_file_name("Tidepull.exe"),
            dev,
        })
    }
    fn installed(&self) -> Result<(), Problem> {
        match self.exe.is_file() {
            true => Ok(()),
            false => Err(Problem::NotInstalled),
        }
    }
    /// The hidden window of the running program.
    fn window(&self) -> Option<HWND> {
        let dir = self.dev.data_dir.clone().unwrap_or_else(default_data_dir);
        // Asked for each time: the name can change when the folder is made.
        let (class, title) = (wide(HIDDEN_CLASS), wide(instance_name(&dir)));
        let h = unsafe { FindWindowW(class.as_ptr(), title.as_ptr()) };
        (!h.is_null()).then_some(h)
    }
}

fn wide(s: impl AsRef<std::ffi::OsStr>) -> Vec<u16> {
    s.as_ref().encode_wide().chain([0]).collect()
}

pub fn installed() -> Result<(), Problem> {
    Place::find().ok_or(Problem::NotInstalled)?.installed()
}

/// `bytes` is a message that has been checked.
pub fn forward(bytes: &[u8]) -> Result<(), Problem> {
    let p = Place::find().ok_or(Problem::NotInstalled)?;
    forward_to(p, bytes)
}
fn forward_to(p: Place, bytes: &[u8]) -> Result<(), Problem> {
    let t0 = Instant::now();
    let left = || LIMIT.saturating_sub(t0.elapsed());
    let mut started = false;
    while left() > LEAST {
        match p.window() {
            Some(h) => match send(h, bytes, left().min(ANSWER_LIMIT)) {
                Some(TAKEN) => return Ok(()),
                Some(CLOSING) => return Err(Problem::Closing),
                Some(REFUSED) => return Err(Problem::Refused),
                // It has its window but is not ready yet.
                Some(_) => {}
                // It may still take the message later, so sending it again could double it.
                None => return Err(Problem::NoAnswer),
            },
            None if !started => {
                p.installed()?;
                let (exe, line) = (p.exe.clone(), command_line(&p.exe, &p.dev));
                // A virus scanner can hold this up for long.
                let (tx, rx) = std::sync::mpsc::channel();
                std::thread::spawn(move || tx.send(start(&exe, &line)));
                rx.recv_timeout(left()).unwrap_or(Err(Problem::NoAnswer))?;
                started = true;
            }
            None => {}
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    Err(Problem::NoAnswer)
}

/// None = no answer in time, or the window has gone.
fn send(h: HWND, bytes: &[u8], limit: Duration) -> Option<isize> {
    unsafe {
        let mut pid = 0;
        GetWindowThreadProcessId(h, &mut pid);
        // The browser in front has started us; this passes the right to come to the front on.
        AllowSetForegroundWindow(pid);
        let c = COPYDATASTRUCT {
            dwData: MAGIC,
            cbData: bytes.len() as u32,
            lpData: bytes.as_ptr() as *mut _,
        };
        let mut r = 0;
        let ok = SendMessageTimeoutW(
            h,
            WM_COPYDATA,
            0,
            &c as *const _ as isize,
            SMTO_ABORTIFHUNG,
            limit.as_millis() as u32,
            &mut r,
        );
        (ok != 0).then_some(r as isize)
    }
}

/// Only fixed words and our own paths: nothing the browser said.
fn command_line(exe: &Path, dev: &Dev) -> String {
    let mut c = format!("\"{}\" --minimized", exe.display());
    if dev.quiet {
        c += " --no-shell --no-clipboard";
    }
    if let Some(d) = &dev.data_dir {
        let d = d.display().to_string();
        c += &format!(" --data-dir \"{}\"", d.trim_end_matches('\\'));
    }
    c
}

/// The program must go on when the browser closes, so it leaves the browser's job if it can.
/// It gets none of our handles, or the browser would wait for it to close them.
fn start(exe: &Path, command: &str) -> Result<(), Problem> {
    let dir = wide(exe.parent().unwrap_or(Path::new("")));
    let exe = wide(exe);
    for flags in [CREATE_BREAKAWAY_FROM_JOB, 0] {
        let mut line = wide(command);
        unsafe {
            let mut si: STARTUPINFOW = std::mem::zeroed();
            si.cb = size_of::<STARTUPINFOW>() as u32;
            let mut pi: PROCESS_INFORMATION = std::mem::zeroed();
            let ok = CreateProcessW(
                exe.as_ptr(),
                line.as_mut_ptr(),
                null(),
                null(),
                0,
                flags | CREATE_DEFAULT_ERROR_MODE,
                null(),
                dir.as_ptr(),
                &si,
                &mut pi,
            );
            if ok != 0 {
                CloseHandle(pi.hThread);
                CloseHandle(pi.hProcess);
                return Ok(());
            }
        }
    }
    Err(Problem::NoAnswer)
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::System::StationsAndDesktops::*;
    use windows_sys::Win32::System::SystemInformation::GetTickCount64;
    #[test]
    fn command_lines() {
        let exe = Path::new("C:\\Program Files\\T\\Tidepull.exe");
        assert_eq!(
            command_line(exe, &Dev::default()),
            "\"C:\\Program Files\\T\\Tidepull.exe\" --minimized"
        );
        let dev: Dev = serde_json::from_str(r#"{"data_dir":"D:\\x y\\","quiet":true}"#).unwrap();
        assert!(command_line(exe, &dev)
            .ends_with("--minimized --no-shell --no-clipboard --data-dir \"D:\\x y\""));
    }
    /// Is not ready for a long time, and hangs when it gets a message after that.
    unsafe extern "system" fn slow(h: HWND, m: u32, w: usize, l: isize) -> isize {
        if m == WM_COPYDATA {
            let born = GetWindowLongPtrW(h, GWLP_USERDATA) as u64;
            if GetTickCount64() - born > 8500 {
                std::thread::sleep(Duration::from_secs(20));
            }
            return 0;
        }
        DefWindowProcW(h, m, w, l)
    }
    #[test]
    fn answers_within_ten_seconds() {
        let dir = std::env::temp_dir().join(format!("tidepull-host-test-{}", std::process::id()));
        let desk = wide(dir.file_name().unwrap());
        let title = wide(instance_name(&dir));
        let enter = move || unsafe {
            let d = CreateDesktopW(desk.as_ptr(), null(), null(), 0, GENERIC_ALL, null());
            assert!(!d.is_null() && SetThreadDesktop(d) != 0);
        };
        let (tx, rx) = std::sync::mpsc::channel();
        let there = enter.clone();
        std::thread::spawn(move || unsafe {
            there();
            let class = wide(HIDDEN_CLASS);
            let mut c: WNDCLASSW = std::mem::zeroed();
            c.lpfnWndProc = Some(slow);
            c.lpszClassName = class.as_ptr();
            assert!(RegisterClassW(&c) != 0);
            let z = std::ptr::null_mut();
            let (c, t) = (class.as_ptr(), title.as_ptr());
            let h = CreateWindowExW(0, c, t, WS_POPUP, 0, 0, 0, 0, z, z, z, null());
            SetWindowLongPtrW(h, GWLP_USERDATA, GetTickCount64() as isize);
            tx.send(()).unwrap();
            let mut m: MSG = std::mem::zeroed();
            while GetMessageW(&mut m, z, 0, 0) > 0 {
                DispatchMessageW(&m);
            }
        });
        rx.recv().unwrap();
        // Where the first thread of a test has no window, it may change its desktop.
        let took = std::thread::spawn(move || {
            enter();
            let p = Place {
                exe: "Q:\\none\\Tidepull.exe".into(),
                dev: Dev {
                    data_dir: Some(dir),
                    quiet: true,
                },
            };
            let t0 = Instant::now();
            assert_eq!(forward_to(p, b"{}"), Err(Problem::NoAnswer));
            t0.elapsed()
        });
        let took = took.join().unwrap();
        assert!(took <= Duration::from_secs(10), "{took:?}");
        assert!(took > Duration::from_secs(8), "gave up early: {took:?}");
    }
    #[test]
    fn a_window_that_has_gone_does_not_answer() {
        assert_eq!(send(1 as HWND, b"{}", LIMIT), None);
    }
}
