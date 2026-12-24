//! Download engine. No user-interface dependency.
#![cfg_attr(
    not(test),
    warn(clippy::unwrap_used, clippy::expect_used, clippy::panic)
)]

mod assemble;
mod download;
mod dpapi;
mod filename;
mod formats;
mod headers;
mod http;
mod join;
mod limiter;
mod manager;
mod mux;
mod probe;
mod proc;
mod queue;
mod ramp;
mod settings;
mod splitter;
mod state;
mod store;
mod transport;
mod util;
mod video;
mod winfs;
mod worker;
mod ytdlp;

use dm_api::{EngineApi, EngineError, Waker};
use std::{path::PathBuf, sync::Arc};

/// Programs for videos (docs/VIDEO.md). None = looked for in the usual places.
#[derive(Clone, Debug, Default)]
pub struct VideoTools {
    pub yt_dlp: Option<PathBuf>,
    pub ffmpeg: Option<PathBuf>,
    pub node: Option<PathBuf>,
}
pub struct EngineConfig {
    pub data_dir: PathBuf,
    pub video: VideoTools,
}

/// Loads the saved state from `data_dir` and starts the engine. Only one engine can use
/// a data folder at a time.
pub fn start(cfg: EngineConfig, waker: Waker) -> Result<Arc<dyn EngineApi>, EngineError> {
    manager::start(cfg.data_dir, cfg.video, waker)
}
