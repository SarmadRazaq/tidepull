//! Finding a running Tidepull of one installation and asking it to close.
use crate::win::{self, same_place, wide, Process};
use crate::{code, Fail, Log, Res, APP_EXE, YTDLP};
use std::path::Path;
use std::ptr::{null, null_mut};
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

// The app's side of this is in dm-api (browser.rs) and dm-app (ui/main_window.rs). A test
// compares these with the source there.
pub const HIDDEN_CLASS: &str = "TidepullMessages";
pub const MAIN_CLASS: &str = "TidepullMain";
/// File > Exit. The app itself asks when downloads are running, and saves its state.
pub const CMD_EXIT: usize = 1005;

fn windows(class: &str) -> Vec<(HWND, u32)> {
    let (class, mut out) = (wide(class), vec![]);
    let mut h = null_mut();
    loop {
        h = unsafe { FindWindowExW(null_mut(), h, class.as_ptr(), null()) };
        if h.is_null() || out.len() > 1000 {
            return out;
        }
        let mut pid = 0;
        unsafe { GetWindowThreadProcessId(h, &mut pid) };
        out.push((h, pid));
    }
}
fn running(dir: &Path) -> Vec<(u32, Process)> {
    let exe = dir.join(APP_EXE);
    let open = |(_, pid)| Some((pid, Process::open(pid)?));
    let all = windows(HIDDEN_CLASS).into_iter().filter_map(open);
    all.filter(|(_, p)| {
        p.exe()
            .is_some_and(|e| same_place(&e, &exe) || replaced(&e, dir))
    })
    .collect()
}
/// A program that kept running while its file was moved to the folder for old files.
fn replaced(exe: &Path, dir: &Path) -> bool {
    exe.parent().is_some_and(|w| {
        let name = w.file_name().and_then(|n| n.to_str());
        name.is_some_and(crate::install::is_work) && w.parent().is_some_and(|d| same_place(d, dir))
    })
}
pub fn is_running(dir: &Path) -> bool {
    !running(dir).is_empty() || files_in_use(dir)
}
/// The app's file, or the video tool's: that one works for the app and ends with it. While it
/// updates itself, the running one is called `.old`.
fn files_in_use(dir: &Path) -> bool {
    let tool = ["", ".old", ".new"].map(|e| format!("{YTDLP}{e}"));
    win::in_use(&dir.join(APP_EXE)) || tool.iter().any(|t| win::in_use(&dir.join(t)))
}
/// False while the program is still starting and has no window yet.
pub fn ask(pid: u32) -> bool {
    let mut done = false;
    for (h, p) in windows(MAIN_CLASS) {
        if p == pid {
            unsafe {
                // So that its question about running downloads comes to the front.
                AllowSetForegroundWindow(pid);
                done |= PostMessageW(h, WM_COMMAND, CMD_EXIT, 0) != 0;
            }
        }
    }
    done
}
/// Asks every running copy once and waits. Never ends a program by force: the user may
/// answer No to its question, and then this gives up when `go_on` or the time says so.
pub fn close(dir: &Path, wait: Duration, log: &Log, go_on: &dyn Fn() -> bool) -> Res<()> {
    let end = Instant::now() + wait;
    let mut asked: Vec<u32> = vec![];
    loop {
        let now = running(dir);
        if now.is_empty() && !files_in_use(dir) {
            return Ok(());
        }
        for (pid, _) in &now {
            if !asked.contains(pid) && ask(*pid) {
                log.line(format!("asked Tidepull (process {pid}) to close"));
                asked.push(*pid);
            }
        }
        if !go_on() || Instant::now() >= end {
            log.line("Tidepull did not close");
            return Err(Fail::new(
                code::APP_RUNNING,
                "Tidepull is still running. Close it with File > Exit, then try again.",
            ));
        }
        match now.first() {
            Some((_, p)) => _ = p.ended(Duration::from_millis(200)),
            None => std::thread::sleep(Duration::from_millis(200)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    /// The app is a program, not a library, so its source is the only thing to compare with.
    #[test]
    fn the_app_still_understands_us() {
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("../dm-app/src");
        let has = |f: &str, t: String| {
            let s = std::fs::read_to_string(src.join(f)).unwrap();
            assert!(s.contains(&t), "{f} no longer has: {t}");
        };
        let main = "ui/main_window.rs";
        has(main, format!("const EXIT: u16 = {CMD_EXIT};"));
        has(main, format!("const CLASS: &str = \"{MAIN_CLASS}\";"));
        has(main, "cmd::EXIT => tray::quit()".into());
        has(
            "../../dm-api/src/browser.rs",
            format!("const HIDDEN_CLASS: &str = \"{HIDDEN_CLASS}\";"),
        );
        has(
            "ui/options.rs",
            "const RUN_NAME: &str = \"Tidepull\";".into(),
        );
        has("ui/options.rs", "\\\"{}\\\" --minimized".into());
    }
}
