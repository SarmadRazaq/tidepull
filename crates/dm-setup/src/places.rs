//! Every place outside the install folder, so that tests can redirect all of them at once.
use crate::args::Test;
use crate::win::{known_folder, same_path};
use crate::{reg, FIREFOX_HOST_FILE, HOST_FILE, HOST_NAME, PRODUCT};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use windows_sys::Win32::UI::Shell::*;

pub const TEST_KEY: &str = r"Software\TidepullTest";
/// Exit code of a program that `/TESTSTOP` ended.
pub const STOPPED: u32 = 99;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Browser {
    Chrome,
    Edge,
    Brave,
    Firefox,
    Chromium,
}
impl Browser {
    pub const ALL: [Browser; 5] = [
        Browser::Chrome,
        Browser::Edge,
        Browser::Brave,
        Browser::Firefox,
        Browser::Chromium,
    ];
    /// The ones setup offers. Chromium has no usual place to look for it.
    pub const OFFERED: [Browser; 4] = [
        Browser::Chrome,
        Browser::Edge,
        Browser::Brave,
        Browser::Firefox,
    ];
    pub fn name(self) -> &'static str {
        match self {
            Browser::Chrome => "Chrome",
            Browser::Edge => "Edge",
            Browser::Brave => "Brave",
            Browser::Firefox => "Firefox",
            Browser::Chromium => "Chromium",
        }
    }
    /// Opera and Vivaldi look for the host where Chrome does, so they come with it.
    pub fn label(self) -> &'static str {
        match self {
            Browser::Chrome => "Chrome, Opera, Vivaldi",
            b => b.name(),
        }
    }
    /// Firefox has an add-on and a host file of its own; all others share Chrome's.
    pub fn is_firefox(self) -> bool {
        self == Browser::Firefox
    }
    /// The file that tells the browser where the host is and which add-on may use it.
    pub fn host_file(self) -> &'static str {
        match self {
            Browser::Firefox => FIREFOX_HOST_FILE,
            _ => HOST_FILE,
        }
    }
    pub fn from_name(s: &str) -> Option<Browser> {
        let mut all = Browser::ALL.into_iter();
        all.find(|b| b.name().eq_ignore_ascii_case(s))
    }
    /// Each browser's name and what to type in its address bar for the page where add-ons are added.
    pub fn pages(self) -> &'static [(&'static str, &'static str)] {
        match self {
            Browser::Chrome => &[
                ("Chrome", "chrome://extensions"),
                ("Opera", "opera://extensions"),
                ("Vivaldi", "vivaldi://extensions"),
            ],
            Browser::Edge => &[("Edge", "edge://extensions")],
            Browser::Brave => &[("Brave", "brave://extensions")],
            Browser::Firefox => &[("Firefox", "about:addons")],
            Browser::Chromium => &[("Chromium", "chrome://extensions")],
        }
    }
    fn exes(self) -> &'static [&'static str] {
        match self {
            Browser::Chrome => &["chrome.exe", "opera.exe", "vivaldi.exe"],
            Browser::Edge => &["msedge.exe"],
            Browser::Brave => &["brave.exe"],
            Browser::Firefox => &["firefox.exe"],
            Browser::Chromium => &["chromium.exe"],
        }
    }
    fn vendor(self) -> &'static str {
        match self {
            Browser::Chrome => r"Google\Chrome",
            Browser::Edge => r"Microsoft\Edge",
            Browser::Brave => r"BraveSoftware\Brave-Browser",
            Browser::Firefox => "Mozilla",
            Browser::Chromium => "Chromium",
        }
    }
}

#[derive(Clone)]
pub struct Places {
    /// Put in front of every registry path; empty outside tests.
    reg: String,
    pub desktop: PathBuf,
    pub start_menu: PathBuf,
    /// Settings and unfinished downloads.
    pub data: PathBuf,
    pub default_dir: PathBuf,
    pub temp: PathBuf,
    pub test: Option<Test>,
}
impl Places {
    pub fn new(test: Option<&Test>) -> Option<Places> {
        Some(match test {
            Some(t) => Places {
                reg: format!("{}\\", t.reg),
                desktop: t.root.join("desktop"),
                start_menu: t.root.join("start menu"),
                data: t.root.join("local").join(PRODUCT),
                default_dir: t.root.join("programs").join(PRODUCT),
                temp: t.root.join("temp"),
                test: Some(t.clone()),
            },
            None => {
                let local = known_folder(&FOLDERID_LocalAppData)?;
                Places {
                    reg: String::new(),
                    desktop: known_folder(&FOLDERID_Desktop)?,
                    start_menu: known_folder(&FOLDERID_Programs)?,
                    data: local.join(PRODUCT),
                    default_dir: local.join("Programs").join(PRODUCT),
                    temp: std::env::temp_dir(),
                    test: None,
                }
            }
        })
    }
    fn key(&self, rest: &str) -> String {
        format!("{}Software\\{rest}", self.reg)
    }
    pub fn uninstall_key(&self) -> String {
        self.key(&format!(
            r"Microsoft\Windows\CurrentVersion\Uninstall\{PRODUCT}"
        ))
    }
    /// The same key and value name as the app's own option.
    pub fn run_key(&self) -> String {
        self.key(r"Microsoft\Windows\CurrentVersion\Run")
    }
    pub fn hosts_key(&self, b: Browser) -> String {
        self.key(&format!(r"{}\NativeMessagingHosts", b.vendor()))
    }
    pub fn host_key(&self, b: Browser) -> String {
        format!(r"{}\{HOST_NAME}", self.hosts_key(b))
    }
    pub fn present(&self, b: Browser) -> bool {
        b.exes().iter().any(|e| self.has_program(e))
    }
    fn has_program(&self, exe: &str) -> bool {
        let k = format!(r"Microsoft\Windows\CurrentVersion\App Paths\{exe}");
        let user = reg::get_text(&self.key(&k), "");
        let all = || match self.test {
            Some(_) => None,
            None => reg::machine_text(&format!("Software\\{k}"), ""),
        };
        let found = user.or_else(all);
        found.is_some_and(|p| Path::new(p.trim_matches('"')).is_file())
    }
    /// The browser is registered with the host of the installation in `dir`.
    pub fn connected(&self, b: Browser, dir: &Path) -> bool {
        let v = reg::get_text(&self.host_key(b), "");
        v.is_some_and(|v| same_path(Path::new(&v), &dir.join(b.host_file())))
    }
    /// Desktop and Start menu, each with a second name for when the first one is taken.
    pub fn shortcuts(&self) -> [[PathBuf; 2]; 2] {
        let names = [PRODUCT.to_owned(), format!("{PRODUCT} Download Manager")];
        [&self.desktop, &self.start_menu]
            .map(|d| names.each_ref().map(|n| d.join(n.clone() + ".lnk")))
    }
    /// Called after every change on disk or in the registry. Does nothing outside tests.
    pub fn step(&self) {
        static DONE: AtomicU32 = AtomicU32::new(0);
        let Some(t) = &self.test else { return };
        if t.stop == Some(DONE.fetch_add(1, Ordering::SeqCst) + 1) {
            let _ = std::fs::write(t.root.join("stopped"), "");
            crate::win::end_now(STOPPED);
        }
    }
    /// Lets a test act at an exact moment: waits until the test deletes the file made here.
    pub fn pause(&self, at: &str) {
        static ONCE: AtomicU32 = AtomicU32::new(0);
        let Some(t) = &self.test else { return };
        if t.pause.as_deref() != Some(at) || ONCE.fetch_add(1, Ordering::SeqCst) > 0 {
            return;
        }
        let f = t.root.join("paused");
        let _ = std::fs::write(&f, at);
        for _ in 0..1200 {
            if !f.exists() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    }
    pub fn mutex(&self) -> String {
        format!("Local\\TidepullSetup{}", self.reg.replace('\\', "-"))
    }
}
