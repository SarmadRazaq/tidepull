//! The program that fetches videos from streaming sites (docs/VIDEO.md): is it there, which
//! version, and its update. That is made only when the user asks for it.
use crate::app::{app, Reply};
use crate::win32::shell;
use dm_api::{Command, EngineError, VideoError};
use std::cell::RefCell;
use std::ffi::OsStr;
use std::path::{Component, Path, PathBuf, Prefix};

type Done = Box<dyn FnOnce(&Result<String, EngineError>)>;
thread_local! {
    /// Windows that wait for the update that is running.
    static WAITING: RefCell<Vec<Done>> = const { RefCell::new(vec![]) };
    /// As reported by the last update.
    static VERSION: RefCell<Option<String>> = const { RefCell::new(None) };
}

fn file() -> PathBuf {
    let exe = std::env::current_exe().unwrap_or_default();
    exe.with_file_name("tools").join("yt-dlp.exe")
}
pub fn installed() -> bool {
    file().is_file()
}
/// Where the engine looks: beside the tool, then in the folders of PATH on local drives.
fn ffmpeg_in(own: &Path, path: &OsStr) -> bool {
    let local = |p: &PathBuf| {
        let disk = |c| matches!(c, Component::Prefix(p) if matches!(p.kind(), Prefix::Disk(_)));
        p.is_absolute() && p.components().next().is_some_and(disk)
    };
    let dirs = std::env::split_paths(path).filter(local);
    std::iter::once(own.to_path_buf())
        .chain(dirs)
        .any(|d| d.join("ffmpeg.exe").is_file())
}
pub fn ffmpeg_state() -> &'static str {
    let own = file();
    let path = std::env::var_os("PATH").unwrap_or_default();
    if ffmpeg_in(own.parent().unwrap_or(&own), &path) {
        "ffmpeg.exe was found, so picture and sound can be joined."
    } else {
        "ffmpeg.exe was not found. Without it, qualities with separate picture and sound are missing, on YouTube most of them."
    }
}
pub fn state() -> String {
    let known = VERSION.with_borrow(|v| v.clone());
    if updating() {
        "Updating the video tool...".into()
    } else if !installed() {
        "The video tool is missing. Install Tidepull again to get it back.".into()
    } else if let Some(v) = known.or_else(|| shell::file_version(&file()).map(dated)) {
        format!("Video tool: yt-dlp, version {v}")
    } else {
        "Video tool: yt-dlp, installed".into()
    }
}
/// Its versions are dates, written with two digits for month and day.
fn dated(v: [u16; 4]) -> String {
    let [y, m, d, n] = v;
    let more = if n > 0 {
        format!(".{n}")
    } else {
        String::new()
    };
    format!("{y}.{m:02}.{d:02}{more}")
}
pub fn updating() -> bool {
    WAITING.with_borrow(|v| !v.is_empty())
}
/// Starts the update, or waits for the one that is running.
pub fn update(done: impl FnOnce(&Result<String, EngineError>) + 'static) {
    let first = WAITING.with_borrow_mut(|v| {
        v.push(Box::new(done));
        v.len() == 1
    });
    if first {
        app().request(
            Command::UpdateVideoTool,
            Box::new(|r| {
                let Reply::Tool(r) = r else { return };
                if let Ok(v) = &r {
                    VERSION.set(Some(v.clone()));
                }
                for f in WAITING.take() {
                    f(&r);
                }
            }),
        );
    }
}
/// May a newer version of the tool do better?
pub fn may_help(e: &EngineError) -> bool {
    matches!(
        e,
        EngineError::Video(VideoError::Outdated | VideoError::Failed(_))
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn where_ffmpeg_may_be() {
        let root = std::env::temp_dir().join(format!("tidepull-ffmpeg-{}", std::process::id()));
        let (a, b) = (root.join("a"), root.join("b"));
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        std::fs::write(b.join("ffmpeg.exe"), "").unwrap();
        let none = OsStr::new("");
        assert!(!ffmpeg_in(&a, none));
        assert!(ffmpeg_in(&b, none));
        assert!(ffmpeg_in(&a, b.as_os_str()));
        // Not in a folder that depends on where the program was started, nor on a share.
        assert!(!ffmpeg_in(&a, OsStr::new(r".;b;\\server\share")));
        std::fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn versions() {
        assert_eq!(dated([2026, 1, 9, 0]), "2026.01.09");
        assert_eq!(dated([2026, 12, 12, 23]), "2026.12.12.23");
    }
    #[test]
    fn when_to_offer_an_update() {
        let v = |e| may_help(&EngineError::Video(e));
        assert!(v(VideoError::Outdated) && v(VideoError::Failed(String::new())));
        assert!(!v(VideoError::Protected) && !v(VideoError::SignIn));
        assert!(!may_help(&EngineError::Timeout));
    }
}
