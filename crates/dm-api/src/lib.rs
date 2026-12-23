//! Shared interface between the download engine and the user interface.
//! Frozen: change only by agreement, and only by adding.

pub mod browser;

use serde::{Deserialize, Serialize};
use std::{fmt, path::PathBuf, sync::Arc};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct DownloadId(pub u64);
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct QueueId(pub u32); // 0 = main queue, always exists
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct RequestId(pub u64); // chosen by UI
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PromptId(pub u64); // chosen by engine
pub type UnixMs = i64;

#[derive(Clone, PartialEq, Eq, Default)]
pub struct Secret(pub String); // deliberately not Serialize
impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("***")
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Credentials {
    pub user: String,
    pub password: Secret,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Category {
    General,
    Compressed,
    Documents,
    Music,
    Programs,
    Video,
}

#[derive(Clone, Debug, Default)]
pub struct RequestSpec {
    pub url: String, // http/https only
    pub referer: Option<String>,
    pub credentials: Option<Credentials>,
    /// From the browser. Each is sent only to the scheme, host and port of its `url`.
    pub cookies: Vec<SiteCookies>,
    /// The browser's own, for sites that tie a link to it. None = Tidepull's.
    pub user_agent: Option<String>,
}
/// The value of a Cookie header, as the browser would send it to `url`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SiteCookies {
    pub url: String,
    pub header: Secret,
}
#[derive(Clone, Debug)]
pub struct ProbeInfo {
    pub final_url: String,
    pub file_name: String, // already sanitised
    pub size: Option<u64>,
    pub resumable: bool,
    pub category: Category,
    pub suggested_dir: PathBuf,
}
/// A page with a player whose video is not one plain file. See docs/VIDEO.md.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct VideoPage {
    pub url: String, // http/https only
    /// Playlist addresses the player was seen to load, tried when the page itself gives nothing.
    pub streams: Vec<String>,
    pub title: Option<String>, // the page's, a hint only
    pub user_agent: Option<String>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VideoInfo {
    pub title: String,
    pub duration_secs: Option<u64>,
    pub choices: Vec<VideoChoice>, // best first, sound only last; never empty
    pub default_choice: usize,
    pub suggested_dir: PathBuf,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VideoChoice {
    pub key: String,       // the engine's own; opaque to the UI
    pub label: String,     // "1080p60 MP4", "Sound only M4A"
    pub file_name: String, // sanitised, with extension
    pub size: Option<u64>,
    pub size_is_estimate: bool,
    pub sound_only: bool,
}
#[derive(Clone, Debug)]
pub struct AddVideo {
    pub page: VideoPage,
    pub choice: VideoChoice,
    pub dir: PathBuf,
    pub file_name: String, // engine re-sanitises
    pub category: Category,
    pub description: String,
    pub start: StartMode,
    pub on_existing: OnExisting,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StartMode {
    Now,
    Later,
    Queue(QueueId),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OnExisting {
    AutoRename,
    Fail,
    Overwrite,
} // Overwrite only after explicit user choice
#[derive(Clone, Debug)]
pub struct AddDownload {
    pub request: RequestSpec,
    pub dir: PathBuf,
    pub file_name: String, // engine re-sanitises
    pub category: Category,
    pub description: String,
    pub start: StartMode,
    pub on_existing: OnExisting,
    pub max_connections: Option<u8>,
    pub speed_limit: Option<u64>, // bytes/s
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Status {
    Stopped,
    Queued,
    Connecting,
    Downloading,
    WaitingRetry { at: UnixMs },
    WaitingUser,
    Assembling,
    Complete,
    Failed(EngineError),
}

#[derive(Clone, Debug)]
pub struct DownloadInfo {
    // changes rarely; arrives by event
    pub id: DownloadId,
    pub url: String,
    /// The page it came from.
    pub referer: Option<String>,
    pub file_name: String,
    pub dir: PathBuf,
    pub category: Category,
    pub description: String,
    pub size: Option<u64>,
    pub status: Status,
    pub resumable: Option<bool>,
    pub queue: Option<QueueId>,
    pub queue_pos: u32,
    pub added: UnixMs,
    pub last_try: Option<UnixMs>,
    pub downloaded: u64,
    pub speed_limit: Option<u64>,
    /// The chosen quality; Some = a video, which has no segments and one connection.
    pub video: Option<String>,
}
#[derive(Clone, Copy, Debug, Default)]
pub struct Progress {
    pub downloaded: u64,
    pub size: Option<u64>,
    pub rate: u64,
    pub eta_secs: Option<u64>,
    pub connections: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConnState {
    Connecting,
    SendingRequest,
    Receiving,
    Verifying,
    Retrying,
    Idle,
}
#[derive(Clone, Debug)]
pub struct ConnView {
    pub number: u8,
    pub downloaded: u64,
    pub state: ConnState,
}
#[derive(Clone, Copy, Debug)]
pub struct SegmentView {
    pub start: u64,
    pub end: Option<u64>,
    pub done: u64,
    pub active: bool,
}
#[derive(Clone, Debug)]
pub struct Details {
    pub progress: Progress,
    pub segments: Vec<SegmentView>,
    pub connections: Vec<ConnView>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SiteLimit {
    pub pattern: String,
    pub connections: u8,
} // host, * wildcard
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub enum ProxyMode {
    #[default]
    None,
    Http {
        host: String,
        port: u16,
    },
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CategoryRule {
    pub category: Category,
    pub extensions: Vec<String>,
    pub dir: PathBuf,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Settings {
    pub max_connections: u8, // 1,2,4,8,16,24,32; default 8
    pub site_limits: Vec<SiteLimit>,
    pub speed_limit: Option<u64>,
    pub proxy: ProxyMode,
    pub categories: Vec<CategoryRule>,
    pub max_retries: u32,
    pub retry_delay_secs: u32,
    pub read_timeout_secs: u32,
}
#[derive(Clone, Debug)]
pub enum SecretSlot {
    Proxy,
    Site { host: String },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Schedule {
    pub enabled: bool,
    pub start_min: Option<u16>,
    pub stop_min: Option<u16>,
    pub days: u8,
    pub once_date: Option<(u16, u8, u8)>,
} // local minutes; bit0 = Monday
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct QueueInfo {
    pub id: QueueId,
    pub name: String,
    pub max_active: u8,
    pub running: bool,
    pub schedule: Schedule,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeleteFiles {
    TempOnly,
    TempAndFinished,
}
#[derive(Clone, Debug)]
pub enum Command {
    Probe {
        req: RequestId,
        request: RequestSpec,
    },
    CancelProbe(RequestId), // also for ProbeVideo
    ProbeVideo {
        req: RequestId,
        page: VideoPage,
    },
    /// Answered by AddDone.
    AddVideo {
        req: RequestId,
        item: AddVideo,
    },
    /// Only on the user's click: lets yt-dlp fetch its own newest release.
    UpdateVideoTool(RequestId),
    Add {
        req: RequestId,
        item: AddDownload,
    },
    /// Discard downloaded data and start again from byte 0.
    Redownload(Vec<DownloadId>),
    Resume(Vec<DownloadId>),
    /// Continue with another address for the same file, because the old one has expired. What
    /// `request` leaves out stays as it was, but a login never moves to another site. Not for
    /// finished downloads and videos.
    Refresh {
        id: DownloadId,
        request: RequestSpec,
    },
    Stop(Vec<DownloadId>),
    StopAll,
    Delete {
        ids: Vec<DownloadId>,
        files: DeleteFiles,
    },
    DeleteCompleted, // list entries only
    SetDescription {
        id: DownloadId,
        text: String,
    },
    SetSpeedLimit {
        id: DownloadId,
        limit: Option<u64>,
    },
    SetQueue {
        ids: Vec<DownloadId>,
        queue: Option<QueueId>,
    },
    MoveInQueue {
        id: DownloadId,
        new_pos: u32,
    },
    PutQueue(QueueInfo),
    DeleteQueue(QueueId),
    StartQueue(QueueId),
    StopQueue(QueueId),
    SetSettings(Settings),
    SetSecret {
        slot: SecretSlot,
        value: Option<Credentials>,
    },
    Answer {
        prompt: PromptId,
        answer: Answer,
    },
}
#[derive(Clone, Debug)]
pub enum PromptKind {
    RemoteChanged {
        old_size: Option<u64>,
        new_size: Option<u64>,
        etag_changed: bool,
        modified_changed: bool,
    },
    AuthRequired {
        host: String,
        realm: Option<String>,
        proxy: bool,
    },
    CannotResume, // server now ignores Range
}
#[derive(Clone, Debug)]
pub enum Answer {
    Restart,
    Cancel,
    Credentials { value: Credentials, remember: bool },
}

#[derive(Clone, Debug)]
pub enum Event {
    ProbeDone {
        req: RequestId,
        result: Result<ProbeInfo, EngineError>,
    },
    VideoProbed {
        req: RequestId,
        result: Result<VideoInfo, EngineError>,
    },
    /// The version now installed.
    VideoToolUpdated {
        req: RequestId,
        result: Result<String, EngineError>,
    },
    AddDone {
        req: RequestId,
        result: Result<DownloadId, EngineError>,
    },
    Changed(DownloadInfo), // insert or update
    Removed(DownloadId),
    Completed(DownloadId), // after Changed(Status::Complete)
    QueuesChanged(Vec<QueueInfo>),
    SettingsChanged(Settings),
    Prompt {
        prompt: PromptId,
        id: DownloadId,
        kind: PromptKind,
    },
    PromptWithdrawn(PromptId),
    CommandFailed {
        id: Option<DownloadId>,
        error: EngineError,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum EngineError {
    InvalidUrl,
    UnsupportedScheme,
    InvalidInput(String),
    NotFound,
    InvalidState,
    Dns,
    Connect,
    Tls(String),
    Timeout,
    Disconnected,
    TooManyRedirects,
    Http { status: u16 },
    AuthRequired,
    Protocol(String),
    RemoteChanged,
    NotResumable,
    DataMismatch,
    DiskFull,
    AccessDenied,
    FileExists,
    Io(String),
    StateCorrupt,
    ShuttingDown,
    Video(VideoError),
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum VideoError {
    ToolMissing,   // yt-dlp.exe
    FfmpegMissing, // and this choice needs it
    Unsupported,   // no video found on that page
    Protected,     // DRM; never worked around
    Live,
    SignIn,      // private, members only or age check
    Unavailable, // removed, or not in this country
    Outdated,    // the site changed; updating the tool may help
    Failed(String),
}
impl fmt::Display for EngineError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{self:?}")
    }
}
impl std::error::Error for EngineError {}

/// Called from any engine thread when the event queue goes empty -> non-empty.
/// Must not block or call back into the engine.
pub type Waker = Arc<dyn Fn() + Send + Sync>;

pub struct InitialState {
    pub downloads: Vec<DownloadInfo>,
    pub queues: Vec<QueueInfo>,
    pub settings: Settings,
}

/// Every method returns promptly without waiting on network or disk, except shutdown().
pub trait EngineApi: Send + Sync {
    fn initial_state(&self) -> InitialState;
    fn send(&self, cmd: Command) -> Result<(), EngineError>; // Err only: ShuttingDown
    fn drain_events(&self) -> Vec<Event>; // FIFO
    fn active_progress(&self) -> Vec<(DownloadId, Progress)>;
    fn details(&self, id: DownloadId) -> Option<Details>;
    fn shutdown(&self); // stops, saves, joins; ~10 s bound; idempotent
}
