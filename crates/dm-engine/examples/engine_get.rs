//! Manual check: downloads one file with the real engine, stopping and resuming once.
//! `cargo run --release -p dm-engine --example engine_get -- <url> <new empty folder>`
use dm_api::*;
use std::{path::PathBuf, sync::Arc, time::Duration, time::Instant};

fn main() {
    let mut args = std::env::args().skip(1);
    let url = args.next().expect("url");
    let root = PathBuf::from(args.next().expect("folder"));
    let cfg = dm_engine::EngineConfig {
        data_dir: root.join("data"),
        video: Default::default(),
    };
    let e = dm_engine::start(cfg, Arc::new(|| {})).expect("start");
    let item = AddDownload {
        request: RequestSpec {
            url,
            referer: None,
            credentials: None,
            cookies: vec![],
            user_agent: None,
        },
        dir: root.join("out"),
        file_name: "file.bin".into(),
        category: Category::General,
        description: String::new(),
        start: StartMode::Now,
        on_existing: OnExisting::AutoRename,
        max_connections: None,
        speed_limit: None,
    };
    let req = RequestId(1);
    e.send(Command::Add { req, item }).expect("send");
    let (begin, mut stopped, mut most) = (Instant::now(), false, 0);
    while begin.elapsed() < Duration::from_secs(300) {
        for (id, p) in e.active_progress() {
            most = most.max(p.connections);
            if !stopped && p.size.is_some_and(|s| p.downloaded > s / 3) {
                stopped = true;
                println!(
                    "stopping at {} of {:?}, then resuming",
                    p.downloaded, p.size
                );
                e.send(Command::Stop(vec![id])).expect("send");
                e.send(Command::Resume(vec![id])).expect("send");
            }
        }
        for ev in e.drain_events() {
            match ev {
                Event::Completed(_) => {
                    println!(
                        "complete in {:?}, up to {most} connections",
                        begin.elapsed()
                    );
                    return e.shutdown();
                }
                Event::Changed(i) if matches!(i.status, Status::Failed(_)) => {
                    println!("{:?}", i.status);
                    e.shutdown();
                    std::process::exit(1);
                }
                Event::Prompt { kind, .. } => println!("question: {kind:?}"),
                _ => {}
            }
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    println!("gave up");
    e.shutdown();
    std::process::exit(1);
}
