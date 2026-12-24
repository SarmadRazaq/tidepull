//! Installer and uninstaller of Tidepull: per user, no administrator rights.
pub mod app;
pub mod args;
pub mod desktop;
pub mod install;
pub mod payload;
pub mod pe;
pub mod places;
pub mod reg;
pub mod resource;
pub mod safe;
pub mod shell;
pub mod uninstall;
pub mod win;
pub mod wizard;

use std::fs::File;
use std::io::Write;
use std::path::Path;
use std::sync::Mutex;

pub const PRODUCT: &str = "Tidepull";
pub const APP_EXE: &str = "Tidepull.exe";
pub const HOST_EXE: &str = "tidepull-host.exe";
/// Gets videos from streaming sites. A program of its own that also updates itself.
pub const YTDLP: &str = r"tools\yt-dlp.exe";
pub const UNINSTALL_EXE: &str = "Uninstall.exe";
pub const HOST_NAME: &str = "com.tidepull.host";
pub const EXTENSION_ID: &str = "clpjlmjhljigfionkipgjlipjngpiggg";
pub const GUIDE: &str = "browser-addon.html";
pub const HOST_FILE: &str = "com.tidepull.host.json";
pub const FIREFOX_HOST_FILE: &str = "com.tidepull.host.firefox.json";
/// The ID in the Firefox add-on's manifest.
pub const FIREFOX_ID: &str = "addon@tidepull";
/// The Firefox add-on as signed by Mozilla. Only a setup built with one has it.
pub const FIREFOX_XPI: &str = "tidepull-firefox.xpi";

/// Exit codes, also written to the log.
pub mod code {
    pub const OK: u8 = 0;
    /// Something went wrong; every change was undone (install) or the entry was kept (uninstall).
    pub const FAILED: u8 = 1;
    pub const BAD_ARGUMENTS: u8 = 2;
    /// The folder is dangerous, in use for something else, or not an installation.
    pub const FOLDER: u8 = 3;
    /// Tidepull is running and did not close.
    pub const APP_RUNNING: u8 = 4;
    pub const CANCELLED: u8 = 5;
    /// Another setup or uninstaller is at work.
    pub const BUSY: u8 = 6;
}

#[derive(Debug)]
pub struct Fail {
    pub code: u8,
    pub text: String,
    /// The user has seen it on the wizard's last page.
    pub shown: bool,
}
impl Fail {
    pub fn new(code: u8, text: impl Into<String>) -> Self {
        Fail {
            code,
            text: text.into(),
            shown: false,
        }
    }
    pub fn io(what: &str, p: &Path, e: &std::io::Error) -> Self {
        let why = match e.raw_os_error() {
            Some(32) | Some(33) => "Another program is using it".into(),
            Some(5) => "Access was denied; another program may be using it".into(),
            Some(112) => "The disk is full".into(),
            _ => e.to_string(),
        };
        Fail::new(code::FAILED, format!("{what}\n{}\n\n{why}.", p.display()))
    }
}
pub type Res<T> = Result<T, Fail>;

#[derive(Default)]
pub struct Log(Mutex<Option<File>>);
impl Log {
    pub fn to(p: Option<&Path>) -> std::io::Result<Log> {
        Ok(Log(Mutex::new(p.map(File::create).transpose()?)))
    }
    pub fn line(&self, s: impl AsRef<str>) {
        let Ok(mut f) = self.0.lock() else { return };
        if let Some(f) = f.as_mut() {
            let _ = writeln!(f, "{}", s.as_ref().replace('\n', " "));
        }
    }
}
