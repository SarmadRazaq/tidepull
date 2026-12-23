//! Kills a process that runs the engine, again and again, and checks the result.
//! (This is a crash of the program, not a power failure; see the store's unit tests
//! for data that never reached the disk.)
mod common;
use common::*;
use dm_api::*;
use dm_testserver::{Resource, TestServer};
use std::io::{BufRead, BufReader};
use std::process::{Child, Command as Process, Stdio};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

const KILLS: u32 = 50;
const SIZE: u64 = 6 << 20;
const VAR: &str = "TIDEPULL_CRASH_CHILD";

/// Not a test of its own: the program that gets killed. Does nothing unless the
/// parent below started it.
#[test]
fn child_process() {
    let Ok(arg) = std::env::var(VAR) else { return };
    let (root, url) = arg.split_once('|').unwrap();
    let root = std::path::PathBuf::from(root);
    let cfg = dm_engine::EngineConfig {
        data_dir: root.join("data"),
        video: Default::default(),
    };
    let e = dm_engine::start(cfg, Arc::new(|| {})).unwrap();
    e.send(Command::SetSettings(test_settings(&root.join("out"))))
        .unwrap();
    match e.initial_state().downloads.first() {
        Some(d) if d.status == Status::Complete => {
            println!("\n@done");
            return;
        }
        Some(d) => e.send(Command::Resume(vec![d.id])).unwrap(),
        None => e
            .send(Command::Add {
                req: RequestId(1),
                item: AddDownload {
                    request: RequestSpec {
                        url: url.into(),
                        referer: None,
                        credentials: None,
                        cookies: vec![],
                        user_agent: None,
                    },
                    dir: root.join("out"),
                    file_name: "x.bin".into(),
                    category: Category::General,
                    description: String::new(),
                    start: StartMode::Now,
                    on_existing: OnExisting::AutoRename,
                    max_connections: None,
                    speed_limit: None,
                },
            })
            .unwrap(),
    }
    println!("\n@up");
    loop {
        for ev in e.drain_events() {
            match ev {
                Event::Changed(i) if i.status == Status::Assembling => println!("\n@assembling"),
                Event::Completed(_) => {
                    println!("\n@done");
                    e.shutdown();
                    return;
                }
                Event::Changed(DownloadInfo {
                    status: s @ (Status::Failed(_) | Status::WaitingUser),
                    ..
                }) => println!("\n@bad {s:?}"),
                Event::CommandFailed { error, .. } => println!("\n@bad {error:?}"),
                _ => {}
            }
        }
        std::thread::sleep(Duration::from_millis(1));
    }
}

struct Kill(Child);
impl Drop for Kill {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn spawn(dir: &TempDir, url: &str) -> (Kill, mpsc::Receiver<String>) {
    let mut c = Process::new(std::env::current_exe().unwrap())
        .args(["child_process", "--exact", "--nocapture"])
        .env(VAR, format!("{}|{url}", dir.path().display()))
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .unwrap();
    let out = c.stdout.take().unwrap();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        for l in BufReader::new(out).lines().map_while(Result::ok) {
            if l.starts_with('@') {
                let _ = tx.send(l);
            }
        }
    });
    (Kill(c), rx)
}

#[test]
fn killed_fifty_times() {
    if std::env::var(VAR).is_ok() {
        return;
    }
    let mut seed = 0xC4A5_u64;
    let mut below = |n: u64| {
        seed = seed
            .wrapping_mul(0x5851_F42D_4C95_7F2D)
            .wrapping_add(0x1405_7B7E_F767_814F);
        (seed >> 33) % n
    };
    let server = TestServer::start().unwrap();
    let mut f = Resource::new(SIZE, 77);
    f.throttle = Some(900_000);
    server.set("/x", f);
    let url = server.url("/x");
    let (mut kills, mut in_assembly, mut finished, mut round) = (0, 0, 0, 0);
    let t0 = Instant::now();
    while kills < KILLS {
        round += 1;
        let dir = TempDir::new();
        std::fs::create_dir(dir.path().join("out")).unwrap();
        let mut assembling = 0;
        loop {
            assert!(t0.elapsed() < Duration::from_secs(600), "too slow");
            let (mut child, rx) = spawn(&dir, &url);
            // Sometimes long enough for several connections, sometimes hardly started.
            let patience = Duration::from_millis(match below(3) {
                0 => below(150),
                1 => 150 + below(900),
                _ => 2_000 + below(1_800),
            });
            let mut deadline = Instant::now() + Duration::from_secs(20);
            let mut up = false;
            let ended = loop {
                let left = deadline.saturating_duration_since(Instant::now());
                match rx.recv_timeout(left) {
                    Ok(l) if l == "@up" => {
                        up = true;
                        deadline = Instant::now() + patience;
                    }
                    Ok(l) if l == "@assembling" => {
                        // A few kills in here for each file, then let it finish.
                        assembling += 1;
                        in_assembly += 1;
                        deadline = Instant::now()
                            + if assembling > 6 || kills >= KILLS {
                                Duration::from_secs(20)
                            } else {
                                Duration::from_micros(below(30_000))
                            };
                    }
                    Ok(l) if l == "@done" => break true,
                    Ok(l) => panic!("round {round}, kill {kills}: {l}"),
                    Err(mpsc::RecvTimeoutError::Timeout) => break false,
                    Err(_) => panic!("the child ended by itself: {:?}", child.0.wait()),
                }
            };
            if ended {
                child.0.wait().unwrap();
                break;
            }
            assert!(up, "the child did not start");
            child.0.kill().unwrap();
            child.0.wait().unwrap();
            kills += 1;
        }
        let out = dir.path().join("out");
        let got = std::fs::read(out.join("x.bin")).unwrap();
        assert_eq!(
            sha(&got),
            sha(&dm_testserver::content(77, SIZE)),
            "round {round}"
        );
        let names: Vec<_> = std::fs::read_dir(&out)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names, ["x.bin"], "left-overs in round {round}");
        finished += 1;
    }
    println!("{kills} kills, {in_assembly} assemblies seen, {finished} files finished");
    assert!(in_assembly >= 3, "assembly was hardly hit");
}
