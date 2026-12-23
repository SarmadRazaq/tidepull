//! Manual check of the engine's own HTTPS path; saves no file.
//! `cargo run -p dm-engine --example engine_probe -- <url>`
use dm_api::{Command, Event, RequestId, RequestSpec};
use std::sync::Arc;
fn main() {
    let url = std::env::args().nth(1).expect("url");
    let dir = std::env::temp_dir().join(format!("tidepull-probe-{}", std::process::id()));
    let cfg = dm_engine::EngineConfig {
        data_dir: dir.clone(),
        video: Default::default(),
    };
    let e = dm_engine::start(cfg, Arc::new(|| {})).expect("start");
    e.send(Command::Probe {
        req: RequestId(1),
        request: RequestSpec {
            url,
            referer: None,
            credentials: None,
            cookies: vec![],
            user_agent: None,
        },
    })
    .expect("send");
    'wait: loop {
        for ev in e.drain_events() {
            if let Event::ProbeDone { result, .. } = ev {
                println!("{result:#?}");
                break 'wait;
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    e.shutdown();
    let _ = std::fs::remove_dir_all(dir);
}
