//! Text shown for sizes, rates, times, states and errors.
use crate::win32::LocalTime;
use dm_api::*;

pub fn size(n: u64) -> String {
    const U: [&str; 4] = ["KB", "MB", "GB", "TB"];
    if n < 1024 {
        return format!("{n} bytes");
    }
    let mut v = n as f64 / 1024.0;
    let mut u = 0;
    // Switch units before rounding would print "1024.00".
    while v >= 1023.995 && u < 3 {
        v /= 1024.0;
        u += 1;
    }
    format!("{v:.2} {}", U[u])
}
pub fn size_opt(n: Option<u64>) -> String {
    n.map_or("Unknown".into(), size)
}
/// "1,234,567 bytes" for the detailed views.
pub fn exact(n: u64) -> String {
    let s = n.to_string();
    let mut o = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            o.push(',');
        }
        o.push(c);
    }
    format!("{o} bytes")
}
pub fn rate(n: u64) -> String {
    if n == 0 {
        String::new()
    } else {
        format!("{}/sec", size(n))
    }
}
pub fn duration(s: u64) -> String {
    let (d, h, m, sec) = (s / 86400, s / 3600 % 24, s / 60 % 60, s % 60);
    match (d, h, m) {
        (0, 0, 0) => format!("{sec} sec"),
        (0, 0, _) => format!("{m} min {sec} sec"),
        (0, _, _) => format!("{h} h {m} min"),
        (1..=99, _, _) => format!("{d} d {h} h"),
        _ => "over 99 d".into(),
    }
}
pub fn percent(done: u64, total: Option<u64>) -> Option<String> {
    let t = total.filter(|t| *t > 0)?;
    // Round down so that an unfinished file never reads 100%.
    let p = (done.min(t) as u128 * 10000 / t as u128) as u64;
    Some(format!("{}.{:02}%", p / 100, p % 100))
}
pub fn date(t: LocalTime) -> String {
    const M: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let m = M.get((t.month as usize).wrapping_sub(1)).unwrap_or(&"?");
    format!("{m} {:02}, {} {:02}:{:02}", t.day, t.year, t.hour, t.minute)
}
pub fn category(c: Category) -> &'static str {
    match c {
        Category::General => "General",
        Category::Compressed => "Compressed",
        Category::Documents => "Documents",
        Category::Music => "Music",
        Category::Programs => "Programs",
        Category::Video => "Video",
    }
}
pub const CATEGORIES: [Category; 6] = [
    Category::General,
    Category::Compressed,
    Category::Documents,
    Category::Music,
    Category::Programs,
    Category::Video,
];

/// The last step of a video.
fn joining(i: &DownloadInfo) -> Option<&'static str> {
    let q = i.video.as_ref()?;
    Some(if q.starts_with("Sound only") {
        "Finishing the file..."
    } else {
        "Joining picture and sound"
    })
}
/// Status column.
pub fn status(i: &DownloadInfo, done: u64) -> String {
    let p = percent(done, i.size).or_else(|| (done > 0).then(|| size(done)));
    match &i.status {
        Status::Complete => "Complete".into(),
        Status::Failed(_) => "Error".into(),
        Status::Queued if done == 0 => "Queued".into(),
        Status::Stopped if done == 0 => "Not started".into(),
        Status::Connecting => "Connecting...".into(),
        Status::WaitingRetry { .. } => "Waiting to retry".into(),
        Status::WaitingUser => "Needs your answer".into(),
        Status::Assembling => match i.video {
            Some(_) => "Joining...".into(),
            None => "Joining parts...".into(),
        },
        Status::Downloading | Status::Queued | Status::Stopped => p.unwrap_or_default(),
    }
}
/// Status line of the progress and properties windows.
pub fn status_long(i: &DownloadInfo, now: UnixMs) -> String {
    match &i.status {
        Status::Stopped => "Stopped".into(),
        Status::Queued => "Waiting in the queue".into(),
        Status::Connecting => "Connecting...".into(),
        Status::Downloading => "Receiving data...".into(),
        Status::WaitingRetry { at } => {
            format!("Trying again in {} sec", ((at - now).max(0) + 999) / 1000)
        }
        Status::WaitingUser => "Waiting for your answer".into(),
        Status::Assembling => joining(i)
            .unwrap_or("Joining the downloaded parts...")
            .into(),
        Status::Complete => "Complete".into(),
        // One line; the window has a button for the advice that may follow.
        Status::Failed(e) => {
            let e = error(e);
            format!(
                "Error: {}",
                e.trim_end_matches(" The link may have expired.")
            )
        }
    }
}
pub fn connection(s: ConnState) -> &'static str {
    match s {
        ConnState::Connecting => "Connecting...",
        ConnState::SendingRequest => "Sending the request...",
        ConnState::Receiving => "Receiving data...",
        ConnState::Verifying => "Checking the join...",
        ConnState::Retrying => "Waiting to retry...",
        ConnState::Idle => "Finished",
    }
}
pub fn error(e: &EngineError) -> String {
    use EngineError::*;
    match e {
        InvalidUrl => "the address is not valid.".into(),
        UnsupportedScheme => "only http and https addresses are supported.".into(),
        InvalidInput(s) => format!("a value was not accepted: {s}"),
        NotFound => "the download is no longer in the list.".into(),
        InvalidState => "that cannot be done in the download's current state.".into(),
        Dns => "the server name was not found. Check the address and your connection.".into(),
        Connect => "the server could not be reached.".into(),
        Tls(s) => format!("a secure connection could not be made ({s})."),
        Timeout => "the server took too long to answer.".into(),
        Disconnected => "the server closed the connection.".into(),
        TooManyRedirects => "the address redirects too many times.".into(),
        Http { status } => match status {
            403 => "the server refused access (403). The link may have expired.".into(),
            404 | 410 => {
                format!("the file is not on the server ({status}). The link may have expired.")
            }
            429 => "the server says there were too many requests (429). Try again later.".into(),
            500..=599 => format!("the server has a problem ({status}). Try again later."),
            _ => format!("the server answered with code {status}."),
        },
        AuthRequired => "the server asks for a user name and password.".into(),
        Protocol(s) => format!("the server sent an unexpected answer ({s})."),
        RemoteChanged => "the file on the server has changed since the download began.".into(),
        NotResumable => "the server does not allow this download to continue.".into(),
        DataMismatch => "the received parts do not match. Download the file again.".into(),
        DiskFull => "the disk is full.".into(),
        AccessDenied => "Windows denied access to the folder or file.".into(),
        FileExists => "a file with this name already exists.".into(),
        Io(s) => format!("a file could not be read or written ({s})."),
        StateCorrupt => "the saved download data is damaged. Download the file again.".into(),
        ShuttingDown => "the program is closing.".into(),
        Video(e) => video_error(e),
    }
}
fn video_error(e: &VideoError) -> String {
    use VideoError::*;
    match e {
        ToolMissing => "the video tool is missing. Install Tidepull again.".into(),
        FfmpegMissing => {
            "ffmpeg.exe is missing, and this quality needs it. Choose another one.".into()
        }
        Unsupported => "no video was found on this page.".into(),
        Protected => "this video is copy-protected, so it cannot be downloaded.".into(),
        Live => "this is a live broadcast. Try again when it is over.".into(),
        SignIn => "this video needs signing in, which Tidepull cannot do.".into(),
        Unavailable => "this video was removed or is not offered in your country.".into(),
        Outdated => "the site has changed. An update of the video tool may help.".into(),
        Failed(s) => {
            // In the tool's words, which can be many.
            let s: String = s
                .trim()
                .lines()
                .next()
                .unwrap_or("")
                .chars()
                .take(150)
                .collect();
            if s.is_empty() {
                "the video tool did not succeed. An update may help.".into()
            } else {
                format!("the video tool did not succeed ({s}). An update may help.")
            }
        }
    }
}
pub fn sentence(s: &str) -> String {
    let mut c = s.chars();
    c.next()
        .map_or(String::new(), |f| f.to_uppercase().chain(c).collect())
}

#[cfg(test)]
pub mod tests {
    use super::*;
    #[test]
    fn sizes() {
        assert_eq!(size(0), "0 bytes");
        assert_eq!(size(1023), "1023 bytes");
        assert_eq!(size(1024), "1.00 KB");
        assert_eq!(size(1024 * 1024 - 1), "1.00 MB");
        assert_eq!(size(5 * 1024 * 1024 * 1024 / 2), "2.50 GB");
        assert_eq!(size(u64::MAX), "16777216.00 TB");
        assert_eq!(exact(1234567), "1,234,567 bytes");
        assert_eq!(exact(12), "12 bytes");
        assert_eq!(rate(0), "");
        assert_eq!(rate(2048), "2.00 KB/sec");
    }
    #[test]
    fn times() {
        assert_eq!(duration(0), "0 sec");
        assert_eq!(duration(61), "1 min 1 sec");
        assert_eq!(duration(3660), "1 h 1 min");
        assert_eq!(duration(90000), "1 d 1 h");
        assert_eq!(duration(u64::MAX), "over 99 d");
        let t = LocalTime {
            year: 2026,
            month: 12,
            day: 2,
            hour: 4,
            minute: 5,
        };
        assert_eq!(date(t), "Dec 02, 2026 04:05");
        assert_eq!(date(LocalTime::default()), "? 00, 0 00:00");
    }
    #[test]
    fn percents() {
        assert_eq!(percent(999_999, Some(1_000_000)).unwrap(), "99.99%");
        assert_eq!(percent(5, Some(5)).unwrap(), "100.00%");
        assert_eq!(percent(u64::MAX, Some(u64::MAX)).unwrap(), "100.00%");
        assert_eq!(percent(5, None), None);
        assert_eq!(percent(0, Some(0)), None);
    }
    #[test]
    fn statuses() {
        let mut i = crate::model::tests::info(1, "a", Some(200), Status::Stopped);
        assert_eq!(status(&i, 0), "Not started");
        assert_eq!(status(&i, 50), "25.00%");
        i.size = None;
        assert_eq!(status(&i, 2048), "2.00 KB");
        i.status = Status::WaitingRetry { at: 2500 };
        assert_eq!(status_long(&i, 1000), "Trying again in 2 sec");
        i.status = Status::WaitingRetry { at: 0 };
        assert_eq!(status_long(&i, 1000), "Trying again in 0 sec");
        i.status = Status::Assembling;
        assert_eq!(status(&i, 0), "Joining parts...");
        i.video = Some("1080p MP4".into());
        assert_eq!(status(&i, 0), "Joining...");
        assert_eq!(status_long(&i, 0), "Joining picture and sound");
        i.video = Some("Sound only M4A".into());
        assert_eq!(status_long(&i, 0), "Finishing the file...");
        assert_eq!(sentence("the x."), "The x.");
    }
    #[test]
    fn words_of_the_video_tool() {
        let e = |s: &str| error(&EngineError::Video(VideoError::Failed(s.into())));
        assert!(e("bad\nTraceback").contains("(bad)."));
        assert!(e(" ").starts_with("the video tool did not succeed. "));
        assert!(e(&"é".repeat(5000)).chars().count() < 250);
    }
}
