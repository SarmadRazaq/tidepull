//! Videos with the real yt-dlp and ffmpeg. Not part of the usual run:
//! `cargo test -p dm-engine --test video_real -- --ignored --test-threads=1`
//! needs tools\yt-dlp.exe in the project folder (or TIDEPULL_YTDLP) and ffmpeg/ffprobe on PATH.
//! All but the last test stay on this computer.
mod common;
use common::*;
use dm_api::*;
use dm_testserver::Resource;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command as Process;
use std::sync::Arc;
use std::time::{Duration, Instant};

const SECS: u32 = 20;
const FPS: u32 = 30;

fn on_path(name: &str) -> PathBuf {
    let path = std::env::var_os("PATH").unwrap();
    let mut all = std::env::split_paths(&path).map(|d| d.join(name));
    all.find(|p| p.is_file()).expect("ffmpeg on PATH")
}

struct Real {
    r: Rig,
}

impl Real {
    fn new() -> Real {
        let r = Rig::new();
        r.close();
        let tools = r.dir.path().join("tools");
        fs::create_dir(&tools).unwrap();
        let from = std::env::var_os("TIDEPULL_YTDLP").map_or(
            PathBuf::from(concat!(
                env!("CARGO_MANIFEST_DIR"),
                r"\..\..\tools\yt-dlp.exe"
            )),
            PathBuf::from,
        );
        // A copy, so that we can tell our processes from anybody else's.
        let exe = tools.join("yt-dlp.exe");
        fs::copy(from, &exe).unwrap();
        // ffmpeg and Node are found the way the app does it.
        r.video.borrow_mut().yt_dlp = Some(exe);
        r.open();
        r.settings(|s| s.read_timeout_secs = 20);
        Real { r }
    }
    fn exe(&self) -> PathBuf {
        self.r.dir.path().join("tools").join("yt-dlp.exe")
    }
    /// Windows does not let anyone write to a program that is running.
    fn runs(&self) -> bool {
        fs::OpenOptions::new().write(true).open(self.exe()).is_err()
    }
    fn count(&self) -> usize {
        let q = format!(
            "@(Get-CimInstance Win32_Process | ? ExecutablePath -eq '{}').Count",
            self.exe().display()
        );
        let o = Process::new("powershell")
            .args(["-NoProfile", "-Command", &q])
            .output()
            .unwrap();
        let s = String::from_utf8_lossy(&o.stdout);
        s.trim().parse().unwrap()
    }
    fn probe(&self, url: String) -> Result<VideoInfo, EngineError> {
        let from = self.r.mark();
        self.r.send(Command::ProbeVideo {
            req: RequestId(1),
            page: VideoPage {
                url,
                ..Default::default()
            },
        });
        self.r
            .wait_for(from, Duration::from_secs(100), |e| match e {
                Event::VideoProbed { result, .. } => Some(result.clone()),
                _ => None,
            })
            .unwrap()
    }
    fn add(&self, url: String, c: &VideoChoice, start: StartMode) -> DownloadId {
        let from = self.r.mark();
        self.r.send(Command::AddVideo {
            req: RequestId(2),
            item: AddVideo {
                page: VideoPage {
                    url,
                    ..Default::default()
                },
                choice: c.clone(),
                dir: self.r.out(),
                file_name: "film.mp4".into(),
                category: Category::Video,
                description: String::new(),
                start,
                on_existing: OnExisting::AutoRename,
            },
        });
        self.r.wait(from, |e| match e {
            Event::AddDone { result, .. } => Some(result.clone().unwrap()),
            _ => None,
        })
    }
    fn complete(&self, from: usize, id: DownloadId) {
        let end = self
            .r
            .wait_for(from, Duration::from_secs(300), |e| match e {
                Event::Changed(i)
                    if i.id == id && matches!(i.status, Status::Complete | Status::Failed(_)) =>
                {
                    Some(i.status.clone())
                }
                _ => None,
            });
        assert_eq!(end, Some(Status::Complete));
    }
    /// A film of `SECS` seconds as a file, and as a playlist with its sound apart.
    fn serve(&self, throttle: u64) {
        let dir = self.r.dir.path().join("media");
        fs::create_dir(&dir).unwrap();
        let run = |args: &str| {
            let ok = Process::new(on_path("ffmpeg.exe"))
                .args(["-v", "error", "-y"])
                .args(args.split(' '))
                .current_dir(&dir)
                .status()
                .unwrap();
            assert!(ok.success(), "{args}");
        };
        run(&format!(
            "-f lavfi -i testsrc=size=640x360:rate={FPS}:duration={SECS} \
             -f lavfi -i sine=frequency=440:duration={SECS} -c:v libx264 -preset ultrafast \
             -b:v 2M -g {FPS} -pix_fmt yuv420p -c:a aac plain.mp4"
        ));
        for (map, name) in [("0:v", "v"), ("0:a", "a")] {
            run(&format!(
                "-i plain.mp4 -map {map} -c copy -f hls -hls_time 1 -hls_list_size 0 \
                 -hls_segment_type fmp4 -hls_fmp4_init_filename {name}-init.mp4 \
                 -hls_segment_filename {name}%d.m4s {name}.m3u8"
            ));
        }
        fs::write(
            dir.join("film.m3u8"),
            "#EXTM3U\n#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"s\",NAME=\"en\",DEFAULT=YES,URI=\"a.m3u8\"\n\
             #EXT-X-STREAM-INF:BANDWIDTH=2000000,RESOLUTION=640x360,\
             CODECS=\"avc1.64001e,mp4a.40.2\",AUDIO=\"s\"\nv.m3u8\n",
        )
        .unwrap();
        for e in fs::read_dir(&dir).unwrap() {
            let p = e.unwrap().path();
            let name = p.file_name().unwrap().to_str().unwrap().to_string();
            let data = fs::read(&p).unwrap();
            let mut res = Resource::new(data.len() as u64, 0);
            res.bytes = Some(Arc::new(data));
            res.throttle = Some(throttle);
            let kind = match p.extension().unwrap().to_str().unwrap() {
                "m3u8" => "application/vnd.apple.mpegurl",
                _ => "video/mp4",
            };
            res.content_type = Some(kind.into());
            self.r.server.set(&format!("/{name}"), res);
        }
    }
}

impl Drop for Real {
    fn drop(&mut self) {
        if !std::thread::panicking() {
            self.r.close();
            // A virus scanner can hold the file too, so the list of processes decides.
            if let Err(e) = fs::OpenOptions::new().write(true).open(self.exe()) {
                let (n, t0) = (self.count(), Instant::now());
                println!("the program cannot be written to: {e}; {n} processes");
                assert_eq!(n, 0, "yt-dlp outlived the engine");
                while self.runs() {
                    assert!(t0.elapsed() < Duration::from_secs(20), "still in use: {e}");
                    std::thread::sleep(Duration::from_millis(50));
                }
                println!("free after {:?}", t0.elapsed());
            }
        }
    }
}

fn probe_file(p: &Path, what: &str) -> Vec<String> {
    let o = Process::new(on_path("ffprobe.exe"))
        .args(["-v", "error", "-count_packets", "-of", "csv=p=0"])
        .args(["-show_entries", what])
        .arg(p)
        .output()
        .unwrap();
    assert!(o.status.success());
    let s = String::from_utf8_lossy(&o.stdout);
    s.lines().map(|l| l.trim().to_string()).collect()
}

/// Reads the whole file and lets no fault pass.
fn decodes(p: &Path) {
    let o = Process::new(on_path("ffmpeg.exe"))
        .args(["-v", "error", "-i"])
        .arg(p)
        .args(["-f", "null", "-"])
        .output()
        .unwrap();
    let e = String::from_utf8_lossy(&o.stderr);
    assert!(o.status.success() && e.is_empty(), "{e}");
}

fn check_film(p: &Path) {
    let packets = probe_file(p, "stream=codec_name,nb_read_packets");
    println!("{packets:?}");
    assert!(packets.contains(&format!("h264,{}", SECS * FPS)));
    assert!(packets.iter().any(|l| l.starts_with("aac,")));
    let secs: f64 = probe_file(p, "format=duration")[0].parse().unwrap();
    assert!((secs - SECS as f64).abs() < 0.3, "{secs}");
    decodes(p);
}

#[test]
#[ignore = "needs the real programs"]
fn stops_and_goes_on() {
    let v = Real::new();
    v.serve(400_000);
    for path in ["/film.m3u8", "/plain.mp4"] {
        let url = v.r.server.url(path);
        let i = v.probe(url.clone()).unwrap();
        println!("{i:#?}");
        let from = v.r.mark();
        let id = v.add(url, &i.choices[i.default_choice], StartMode::Now);
        let until = |what: &str, f: &dyn Fn() -> bool| {
            let t0 = Instant::now();
            while !f() {
                assert!(t0.elapsed() < Duration::from_secs(120), "timed out: {what}");
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        // While unpacking itself, while asking, and three times while downloading.
        let mut last = 0;
        for step in 0..5 {
            until("a process", &|| v.runs());
            match step {
                0 => {}
                1 => until("the second process", &|| v.count() == 2),
                _ => until("more data", &|| v.r.downloaded(id) > last + 200_000),
            }
            let t0 = Instant::now();
            v.r.stop(id);
            assert!(!v.runs(), "still running after the stop");
            let have = v.r.downloaded(id);
            println!("stopped at {have} in {:?}", t0.elapsed());
            assert!(have >= last);
            last = have;
            v.r.send(Command::Resume(vec![id]));
        }
        assert!(last > 600_000);
        v.complete(from, id);
        let d = v.r.info(id);
        let file = v.r.out().join(&d.file_name);
        assert_eq!(d.size, Some(fs::metadata(&file).unwrap().len()));
        check_film(&file);
    }
    assert_eq!(v.r.listing(), ["film (2).mp4", "film.mp4"]);
}

#[test]
#[ignore = "needs the real programs"]
fn hostile_addresses_and_real_errors() {
    let v = Real::new();
    v.serve(u64::MAX);
    let failed = |p: &str| match v.probe(v.r.server.url(p)) {
        Err(EngineError::Video(e)) => e,
        r => panic!("{p}: {r:?}"),
    };
    let marker = v.r.dir.path().join("marker.txt");
    let evil = format!(
        "/x'\"%22 --exec=\"echo x > {}\" #--exec=y",
        marker.display()
    );
    assert_eq!(failed(&evil), VideoError::Unavailable);
    let seen = v.r.server.log().last().unwrap().path.clone();
    assert!(seen.starts_with("/x'%22%22%20--exec=%22echo%20x"), "{seen}");
    assert!(!marker.exists());
    let text = b"<html><title>t</title>nothing here</html>".to_vec();
    let mut page = Resource::new(text.len() as u64, 0);
    page.bytes = Some(Arc::new(text));
    page.content_type = Some("text/html".into());
    v.r.server.set("/page", page);
    assert_eq!(failed("/page"), VideoError::Unsupported);

    // Formats that are gone, and a film without a piece.
    let url = v.r.server.url("/film.m3u8");
    let mut c = v.probe(url.clone()).unwrap().choices.remove(0);
    let good = c.key.clone();
    c.key = "1|0|360@0|mp4|gone+also-gone".into();
    let from = v.r.mark();
    let id = v.add(url.clone(), &c, StartMode::Now);
    v.complete(from, id);
    check_film(&v.r.out().join("film.mp4"));
    c.key = good;
    v.r.server
        .edit("/v7.m4s", |r| r.errors = vec![(404, None); 1000].into());
    v.r.settings(|s| s.max_retries = 1);
    let from = v.r.mark();
    let id = v.add(url, &c, StartMode::Now);
    let e =
        v.r.wait_for(from, Duration::from_secs(90), |e| match e {
            Event::Changed(i) if i.id == id => match &i.status {
                Status::Failed(e) => Some(e.clone()),
                _ => None,
            },
            _ => None,
        })
        .unwrap();
    println!("{e:?}");
    assert_eq!(v.r.listing(), ["film.mp4"], "a film with a hole");
}

const VAR: &str = "TIDEPULL_REAL_CHILD";

/// Not a test of its own: the program that gets killed.
#[test]
fn child_process() {
    let Ok(root) = std::env::var(VAR) else { return };
    let root = Path::new(&root);
    let cfg = dm_engine::EngineConfig {
        data_dir: root.join("data"),
        video: dm_engine::VideoTools {
            yt_dlp: Some(root.join("tools").join("yt-dlp.exe")),
            ..Default::default()
        },
    };
    let e = dm_engine::start(cfg, Arc::new(|| {})).unwrap();
    let id = e.initial_state().downloads[0].id;
    e.send(Command::Resume(vec![id])).unwrap();
    std::thread::sleep(Duration::from_secs(600));
}

#[test]
#[ignore = "needs the real programs"]
fn crash() {
    let v = Real::new();
    v.serve(400_000);
    let url = v.r.server.url("/film.m3u8");
    let i = v.probe(url.clone()).unwrap();
    let id = v.add(url, &i.choices[0], StartMode::Later);
    v.r.close();
    for wait in [500, 2500, 4000, 6000] {
        let mut c = Process::new(std::env::current_exe().unwrap())
            .args(["child_process", "--exact"])
            .env(VAR, v.r.dir.path())
            .spawn()
            .unwrap();
        v.r.until("a process", || v.runs());
        std::thread::sleep(Duration::from_millis(wait));
        let ours = v.runs();
        c.kill().unwrap();
        c.wait().unwrap();
        let t0 = Instant::now();
        while v.runs() {
            assert!(t0.elapsed() < Duration::from_secs(3), "left running");
            std::thread::sleep(Duration::from_millis(5));
        }
        println!(
            "after {wait} ms, running: {ours}, gone in {:?}",
            t0.elapsed()
        );
        assert_eq!(v.count(), 0);
    }
    v.r.open();
    if v.r.status(id) != Status::Complete {
        println!("goes on at {}", v.r.downloaded(id));
        let from = v.r.mark();
        v.r.send(Command::Resume(vec![id]));
        v.complete(from, id);
    }
    check_film(&v.r.out().join("film.mp4"));
}

#[test]
#[ignore = "needs the real programs"]
fn delete_and_exit() {
    let v = Real::new();
    v.serve(400_000);
    let url = v.r.server.url("/film.m3u8");
    let i = v.probe(url.clone()).unwrap();
    for exit in [false, true] {
        let id = v.add(url.clone(), &i.choices[0], StartMode::Now);
        v.r.until("some data", || v.r.downloaded(id) > 100_000);
        assert_eq!(v.count(), 2);
        let t0 = Instant::now();
        if exit {
            v.r.close();
        } else {
            let from = v.r.mark();
            v.r.send(Command::Delete {
                ids: vec![id],
                files: DeleteFiles::TempAndFinished,
            });
            v.r.wait(from, |e| matches!(e, Event::Removed(_)).then_some(()));
        }
        assert!(!v.runs(), "still running");
        println!("exit {exit}: gone in {:?}", t0.elapsed());
        assert_eq!(v.count(), 0);
        let folder = v.r.data().join("downloads").join(id.0.to_string());
        assert_eq!(folder.exists(), exit);
    }
    v.r.open();
    let all = v.r.api().initial_state().downloads;
    assert_eq!(all.len(), 1);
    assert_eq!(all[0].status, Status::Stopped);
}

fn ffmpeg(dir: &Path, args: &[&str]) {
    let ok = Process::new(on_path("ffmpeg.exe"))
        .args(["-v", "error", "-y"])
        .args(args)
        .current_dir(dir)
        .status()
        .unwrap();
    assert!(ok.success(), "{args:?}");
}

impl Real {
    fn text(&self, path: &str, kind: &str, text: String) {
        let mut res = Resource::new(text.len() as u64, 0);
        res.bytes = Some(Arc::new(text.into_bytes()));
        res.content_type = Some(kind.into());
        self.r.server.set(path, res);
    }
    fn file(&self, path: &str, p: &Path) {
        let data = fs::read(p).unwrap();
        let mut res = Resource::new(data.len() as u64, 0);
        res.bytes = Some(Arc::new(data));
        res.content_type = Some("application/octet-stream".into());
        self.r.server.set(path, res);
    }
    /// A DASH description of one picture and one sound.
    fn pair(&self, path: &str, video: (&str, &str), sound: (&str, &str)) {
        let set = |kind: &str, id: u32, (url, codec): (&str, &str)| {
            let ext = url.rsplit('.').next().unwrap();
            let ext = if ext == "webm" { "webm" } else { "mp4" };
            format!(
                "<AdaptationSet contentType=\"{kind}\" mimeType=\"{kind}/{ext}\"><Representation \
                 id=\"{id}\" bandwidth=\"{}\" codecs=\"{codec}\" {}><BaseURL>{}</BaseURL>\
                 </Representation></AdaptationSet>",
                1_000_000 / id,
                if kind == "video" {
                    "width=\"640\" height=\"360\""
                } else {
                    "audioSamplingRate=\"44100\""
                },
                self.r.server.url(url),
            )
        };
        let text = format!(
            "<?xml version=\"1.0\"?><MPD xmlns=\"urn:mpeg:dash:schema:mpd:2011\" type=\"static\" \
             mediaPresentationDuration=\"PT20S\" \
             profiles=\"urn:mpeg:dash:profile:isoff-on-demand:2011\"><Period>{}{}</Period></MPD>",
            set("video", 1, video),
            set("audio", 2, sound)
        );
        self.text(path, "application/dash+xml", text);
    }
    fn end(&self, from: usize, id: DownloadId) -> Status {
        self.r
            .wait_for(from, Duration::from_secs(120), |e| match e {
                Event::Changed(i)
                    if i.id == id && matches!(i.status, Status::Complete | Status::Failed(_)) =>
                {
                    Some(i.status.clone())
                }
                _ => None,
            })
            .unwrap()
    }
    fn get(&self, path: &str) -> (Status, String) {
        let url = self.r.server.url(path);
        let i = self.probe(url.clone()).unwrap();
        let from = self.r.mark();
        let id = self.add(url, &i.choices[0], StartMode::Now);
        let s = self.end(from, id);
        (s, self.r.info(id).file_name)
    }
    fn media(&self) -> PathBuf {
        self.r.dir.path().join("media")
    }
}

/// A "film" that names a file of this PC or of a share must not make ffmpeg open it.
#[test]
#[ignore = "needs the real programs"]
fn films_that_refer_to_other_files() {
    let v = Real::new();
    v.serve(u64::MAX);
    let secret = v.media().join("plain.mp4");
    let secret = secret.to_str().unwrap().replace('\\', "/");
    let share = format!("//localhost/{}", secret.replacen(':', "$", 1));
    assert!(Path::new(&share).exists(), "no share to test with");
    let dash = |target: &str| {
        format!(
            "<?xml version=\"1.0\"?><MPD xmlns=\"urn:mpeg:dash:schema:mpd:2011\" type=\"static\" \
             mediaPresentationDuration=\"PT20S\" \
             profiles=\"urn:mpeg:dash:profile:isoff-on-demand:2011\"><Period><AdaptationSet \
             contentType=\"video\" mimeType=\"video/mp4\"><Representation id=\"1\" \
             bandwidth=\"1000000\" codecs=\"avc1.42c00d\" width=\"640\" height=\"360\"><BaseURL>\
             {target}</BaseURL></Representation></AdaptationSet></Period></MPD>"
        )
    };
    let m3u8 =
        |t: &str| format!("#EXTM3U\n#EXT-X-TARGETDURATION:20\n#EXTINF:20,\n{t}\n#EXT-X-ENDLIST\n");
    let concat = |t: &str| format!("ffconcat version 1.0\nfile '{t}'\n");
    let mut bad = vec![];
    for (n, text) in [
        dash(&secret),
        dash(&share),
        m3u8(&format!("file:///{secret}")),
        m3u8(&share),
        concat(&secret),
        concat(&share),
    ]
    .into_iter()
    .enumerate()
    {
        v.text("/evil.mp4", "video/mp4", text);
        v.pair(
            "/evil.mpd",
            ("/evil.mp4", "avc1.42c00d"),
            ("/a-whole.m4a", "mp4a.40.2"),
        );
        v.file("/a-whole.m4a", &v.media().join("plain.mp4"));
        let (s, _) = v.get("/evil.mpd");
        println!("{n}: {s:?}");
        if s == Status::Complete {
            bad.push(n);
        }
    }
    assert_eq!(bad, Vec::<usize>::new(), "went through");
    assert_eq!(v.r.listing(), Vec::<String>::new());
}

/// Rebuilds an MP4 with some boxes replaced.
type Change<'a> = &'a dyn Fn(&[u8], &[u8]) -> Option<Vec<u8>>;
fn mp4_box(kind: &[u8], body: &[u8]) -> Vec<u8> {
    let mut b = (body.len() as u32 + 8).to_be_bytes().to_vec();
    b.extend(kind);
    b.extend(body);
    b
}
fn change(b: &[u8], f: Change) -> Vec<u8> {
    let (mut out, mut i) = (vec![], 0);
    while i < b.len() {
        let size = u32::from_be_bytes(b[i..i + 4].try_into().unwrap()) as usize;
        let (kind, body) = (&b[i + 4..i + 8], &b[i + 8..i + size]);
        let deep: [&[u8]; 6] = [b"moov", b"trak", b"mdia", b"minf", b"stbl", b"dinf"];
        out.extend(match f(kind, body) {
            Some(new) => new,
            None if deep.contains(&kind) => mp4_box(kind, &change(body, f)),
            None => mp4_box(kind, body),
        });
        i += size;
    }
    out
}
fn numbers(n: &[u32]) -> Vec<u8> {
    n.iter().flat_map(|n| n.to_be_bytes()).collect()
}

/// An index that names the same data a million times, and a picture that lies in another file.
#[test]
#[ignore = "needs the real programs"]
fn indexes_that_lie() {
    let v = Real::new();
    v.serve(u64::MAX);
    let d = v.media();
    ffmpeg(
        &d,
        &["-i", "plain.mp4", "-map", "0:a", "-c", "copy", "snd.m4a"],
    );
    v.file("/snd.m4a", &d.join("snd.m4a"));
    let small = "-i plain.mp4 -map 0:v -c copy -frames:v 1 one.mp4";
    ffmpeg(&d, &small.split(' ').collect::<Vec<_>>());
    ffmpeg(
        &d,
        &["-i", "plain.mp4", "-map", "0:v", "-c", "copy", "v.mov"],
    );

    let one = fs::read(d.join("one.mp4")).unwrap();
    let start = one.windows(4).position(|w| w == b"mdat").unwrap() as u32 + 4;
    const SIZE: u32 = 1 << 20;
    const COUNT: u32 = 1_000_000;
    let bomb = change(&one, &|kind, body| {
        let table = |n: &[u32]| Some(mp4_box(kind, &numbers(n)));
        match kind {
            b"mdat" => {
                let mut b = body.to_vec();
                b.resize(SIZE as usize, 0);
                Some(mp4_box(kind, &b))
            }
            b"stsz" => table(&[0, SIZE, COUNT]),
            b"stts" => table(&[0, 1, COUNT, 512]),
            b"stsc" => table(&[0, 1, 1, 1, 1]),
            b"stco" => {
                let mut n = vec![0, COUNT];
                n.resize(COUNT as usize + 2, start);
                table(&n)
            }
            b"stss" | b"ctts" | b"edts" | b"sgpd" | b"sbgp" => Some(vec![]),
            _ => None,
        }
    });
    fs::write(d.join("bomb.mp4"), bomb).unwrap();
    v.file("/bomb.mp4", &d.join("bomb.mp4"));

    let secret = d.join("v.mov");
    let secret = secret.to_str().unwrap().replace('\\', "/");
    let mut alias = numbers(&[0]);
    alias.extend([0; 10]);
    alias.extend(b"\x03vol");
    alias.extend([0; 24 + 12]);
    alias.extend(b"\x01x");
    alias.extend([0; 62 + 16]);
    alias.extend([0, 1, 0, 1]);
    alias.extend([0; 16]);
    alias.extend([0, 2]);
    alias.extend((secret.len() as u16).to_be_bytes());
    alias.extend(secret.as_bytes());
    alias.resize(alias.len().next_multiple_of(2), 0);
    alias.extend([255, 255, 0, 0]);
    alias.extend([0; 20]);
    let other = change(
        &fs::read(d.join("v.mov")).unwrap(),
        &|kind, body| match kind {
            b"dref" => {
                let mut b = numbers(&[0, 1]);
                b.extend(mp4_box(b"alis", &alias));
                Some(mp4_box(kind, &b))
            }
            b"mdat" => Some(mp4_box(kind, &vec![0; body.len()])),
            _ => None,
        },
    );
    fs::write(d.join("dref.mp4"), other).unwrap();
    v.file("/dref.mp4", &d.join("dref.mp4"));

    for name in ["dref", "bomb"] {
        let path = format!("/{name}.mpd");
        v.pair(
            &path,
            (&format!("/{name}.mp4"), "avc1.42c01e"),
            ("/snd.m4a", "mp4a.40.2"),
        );
        let url = v.r.server.url(&path);
        let c = v.probe(url.clone()).unwrap().choices.remove(0);
        let from = v.r.mark();
        let id = v.add(url, &c, StartMode::Now);
        let t0 = Instant::now();
        let work =
            v.r.data()
                .join("downloads")
                .join(id.0.to_string())
                .join("video");
        let out = work.join("joined.tmp");
        let mut most = 0;
        let end = loop {
            let size = fs::File::open(&out)
                .and_then(|f| f.metadata())
                .map_or(0, |m| m.len());
            most = most.max(size);
            let tick = Duration::from_millis(5);
            let end = v.r.wait_for(from, tick, |e| match e {
                Event::Changed(i) if i.id == id => match &i.status {
                    s @ (Status::Complete | Status::Failed(_)) => Some(s.clone()),
                    _ => None,
                },
                _ => None,
            });
            if let Some(end) = end {
                break end;
            }
            if most > 600 << 20 || t0.elapsed() > Duration::from_secs(60) {
                v.r.stop(id);
                panic!("{name}: writes without end, {most} bytes");
            }
        };
        println!("{name}: {end:?}, at most {most} bytes");
        assert!(matches!(end, Status::Failed(_)), "{name}");
        assert!(!out.exists());
        assert_eq!(v.r.listing(), Vec::<String>::new());
    }
}

/// Joins that must go on working, each read to its end afterwards.
#[test]
#[ignore = "needs the real programs"]
fn honest_joins() {
    let v = Real::new();
    v.serve(u64::MAX);
    let d = v.media();
    let make = |name: &str, args: &str| {
        let all: Vec<&str> = "-i plain.mp4"
            .split(' ')
            .chain(args.split(' '))
            .chain([name])
            .collect();
        ffmpeg(&d, &all);
        v.file(&format!("/{name}"), &d.join(name));
    };
    make(
        "h264.mp4",
        "-map 0:v -c copy -movflags +frag_keyframe+empty_moov+default_base_moof",
    );
    make("aac.m4a", "-map 0:a -c copy");
    make(
        "vp9.webm",
        "-map 0:v -c:v libvpx-vp9 -deadline realtime -cpu-used 8 -b:v 500k",
    );
    make("opus.webm", "-map 0:a -c:a libopus");
    make("av1.mp4", "-map 0:v -c:v libsvtav1 -preset 12");
    make(
        "t.m3u8",
        "-c copy -f hls -hls_time 1 -hls_list_size 0 -hls_segment_filename t%d.ts",
    );
    make(
        "s.m3u8",
        "-map 0:a -c copy -f hls -hls_time 1 -hls_list_size 0 -hls_segment_filename s%d.ts",
    );
    for e in fs::read_dir(&d).unwrap() {
        let p = e.unwrap().path();
        if p.extension().is_some_and(|x| x == "ts") {
            v.file(
                &format!("/{}", p.file_name().unwrap().to_str().unwrap()),
                &p,
            );
        }
    }
    let (h264, aac) = (("/h264.mp4", "avc1.42c01e"), ("/aac.m4a", "mp4a.40.2"));
    let (vp9, opus) = (("/vp9.webm", "vp9"), ("/opus.webm", "opus"));
    v.pair("/1.mpd", h264, aac);
    v.pair("/2.mpd", vp9, opus);
    v.pair("/3.mpd", ("/av1.mp4", "av01.0.04M.08"), opus);
    v.pair("/4.mpd", ("/av1.mp4", "av01.0.04M.08"), aac);
    v.pair("/5.mpd", vp9, aac);
    v.pair("/6.mpd", h264, opus);
    for (path, ext, video, sound) in [
        ("/1.mpd", "mp4", "h264", "aac"),
        ("/2.mpd", "mkv", "vp9", "opus"),
        ("/3.mpd", "mkv", "av1", "opus"),
        ("/4.mpd", "mp4", "av1", "aac"),
        ("/5.mpd", "mkv", "vp9", "aac"),
        ("/6.mpd", "mkv", "h264", "opus"),
        ("/t.m3u8", "mp4", "h264", "aac"),
    ] {
        let (s, name) = v.get(path);
        assert_eq!(s, Status::Complete, "{path}");
        let p = v.r.out().join(&name);
        let all = probe_file(&p, "stream=codec_name,nb_read_packets");
        let kind = probe_file(&p, "format=format_name");
        println!("{path} {name} {kind:?} {all:?}");
        assert!(name.ends_with(ext), "{name}");
        assert_eq!(all[0], format!("{video},{}", SECS * FPS));
        assert!(all[1].starts_with(sound));
        assert!(
            kind[0].contains(if ext == "mp4" { "mp4" } else { "matroska" }),
            "{path}"
        );
        decodes(&p);
    }
    // Sound alone, from TV pieces.
    let (s, name) = v.get("/s.m3u8");
    let all = probe_file(&v.r.out().join(&name), "stream=codec_name");
    println!("{s:?} {name} {all:?}");
    assert_eq!((s, all), (Status::Complete, vec!["aac".to_string()]));
}

/// Encrypted in a way only ffmpeg reads, and with pieces missing.
#[test]
#[ignore = "needs the real programs"]
fn no_film_with_holes() {
    let v = Real::new();
    v.serve(u64::MAX);
    v.r.settings(|s| s.max_retries = 0);
    ffmpeg(
        &v.media(),
        &[
            "-i",
            "plain.mp4",
            "-c",
            "copy",
            "-f",
            "hls",
            "-hls_time",
            "1",
            "-hls_list_size",
            "0",
            "-hls_segment_filename",
            "t%d.ts",
            "t.m3u8",
        ],
    );
    v.text("/k", "application/octet-stream", "0123456789abcdef".into());
    let list = |method: &str| {
        let mut t = format!(
            "#EXTM3U\n#EXT-X-VERSION:5\n#EXT-X-TARGETDURATION:1\n#EXT-X-PLAYLIST-TYPE:VOD\n\
             #EXT-X-KEY:METHOD={method},URI=\"/k\",IV=0x00000000000000000000000000000000\n"
        );
        for i in 0..SECS {
            let dir = if (8..13).contains(&i) { "gone" } else { "t" };
            t += &format!("#EXTINF:1,\n/{dir}{i}.ts\n");
        }
        t + "#EXT-X-ENDLIST\n"
    };
    for i in 0..SECS {
        v.file(&format!("/t{i}.ts"), &v.media().join(format!("t{i}.ts")));
    }
    for method in ["SAMPLE-AES", "NONE"] {
        v.text("/holes.m3u8", "application/vnd.apple.mpegurl", list(method));
        let (s, _) = v.get("/holes.m3u8");
        println!("{method}: {s:?}");
        assert!(matches!(s, Status::Failed(_)), "{method}");
    }
}

/// The same address, number of pieces and length, but another film.
#[test]
#[ignore = "needs the real programs"]
fn another_film_at_the_same_address() {
    let v = Real::new();
    v.serve(u64::MAX);
    let d = v.media();
    ffmpeg(
        &d,
        &[
            "-f",
            "lavfi",
            "-i",
            "color=red:size=640x360:rate=30:duration=20",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=880:duration=20",
            "-vf",
            "noise=alls=20:allf=t",
            "-c:v",
            "libx264",
            "-preset",
            "ultrafast",
            "-b:v",
            "2M",
            "-g",
            "30",
            "-pix_fmt",
            "yuv420p",
            "-c:a",
            "aac",
            "b.mp4",
        ],
    );
    for (n, from) in [("x", "plain.mp4"), ("y", "b.mp4")] {
        ffmpeg(
            &d,
            &[
                "-i",
                from,
                "-c",
                "copy",
                "-f",
                "hls",
                "-hls_time",
                "1",
                "-hls_list_size",
                "0",
                "-hls_segment_filename",
                &format!("{n}%d.ts"),
                &format!("{n}.m3u8"),
            ],
        );
        for i in 0..SECS {
            v.file(&format!("/{n}{i}.ts"), &d.join(format!("{n}{i}.ts")));
            v.r.server
                .edit(&format!("/{n}{i}.ts"), |r| r.throttle = Some(600_000));
        }
    }
    let kind = "application/vnd.apple.mpegurl";
    let list = |n: &str| fs::read_to_string(d.join(format!("{n}.m3u8"))).unwrap();
    v.text("/latest.m3u8", kind, list("x"));
    let url = v.r.server.url("/latest.m3u8");
    let c = v.probe(url.clone()).unwrap().choices.remove(0);
    let from = v.r.mark();
    let id = v.add(url, &c, StartMode::Now);
    v.r.until("some data", || v.r.downloaded(id) > 1_200_000);
    v.r.stop(id);
    v.text("/latest.m3u8", kind, list("y"));
    v.r.send(Command::Resume(vec![id]));
    v.complete(from, id);
    let film = v.r.out().join("film.mp4");
    check_film(&film);
    let hash = |p: &Path| {
        let o = Process::new(on_path("ffmpeg.exe"))
            .args(["-v", "error", "-i"])
            .arg(p)
            .args(["-map", "0:v", "-f", "framemd5", "-"])
            .output()
            .unwrap();
        let s = String::from_utf8_lossy(&o.stdout).into_owned();
        let last = |l: &str| l.rsplit(',').next().unwrap().trim().to_string();
        s.lines()
            .filter(|l| !l.starts_with('#'))
            .map(last)
            .collect::<Vec<_>>()
    };
    let (is, b) = (hash(&film), hash(&d.join("b.mp4")));
    let same = is.iter().zip(&b).filter(|(a, b)| a == b).count();
    println!("{same} of {} frames are of the new film", is.len());
    assert!(same + 25 > b.len(), "mixed");
}

#[test]
#[ignore = "needs the real programs"]
fn endless_page_and_two_videos() {
    use std::io::{Read, Write};
    let v = Real::new();
    v.serve(u64::MAX);
    // Two videos of which the first is gone.
    let item = |p: &str| {
        let url = v.r.server.url(p);
        format!("<item><title>{}</title><link>{url}</link></item>", &p[1..])
    };
    let rss = format!(
        "<?xml version=\"1.0\"?><rss version=\"2.0\"><channel><title>T</title>{}{}</channel></rss>",
        item("/gone.mp4"),
        item("/plain.mp4")
    );
    v.text("/rss", "text/xml", rss);
    let two = v.probe(v.r.server.url("/rss"));
    println!("{two:?}");
    assert_eq!(two, Err(EngineError::Video(VideoError::Unsupported)));

    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/", l.local_addr().unwrap());
    std::thread::spawn(move || {
        while let Ok((mut c, _)) = l.accept() {
            std::thread::spawn(move || {
                let _ = c.read(&mut [0; 4096]);
                let _ = c.write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Type: text/html\r\n\r\n<html><title>x</title>",
                );
                let b = vec![b'a'; 1 << 20];
                while c.write_all(&b).is_ok() {}
            });
        }
    });
    let t0 = Instant::now();
    let e = v.probe(url);
    println!("{e:?} after {:?}", t0.elapsed());
    let text = "the page is too large".to_string();
    assert_eq!(e, Err(EngineError::Video(VideoError::Failed(text))));
    assert!(
        t0.elapsed() < Duration::from_secs(45),
        "only the clock ended it"
    );
}

/// Blender's open film, in the smallest quality. Goes to the internet: run it rarely.
#[test]
#[ignore = "asks youtube.com"]
fn youtube() {
    let v = Real::new();
    let url = "https://www.youtube.com/watch?v=aqz-KE-bpKQ".to_string();
    let t0 = Instant::now();
    let i = v.probe(url.clone()).unwrap();
    println!("asked in {:?}: {i:#?}", t0.elapsed());
    assert!(i.title.contains("Big Buck Bunny"));
    assert_eq!(i.duration_secs, Some(635));
    let c = i.choices.iter().find(|c| c.label.starts_with("144p"));
    let from = v.r.mark();
    let id = v.add(url, c.unwrap(), StartMode::Now);
    v.r.send(Command::SetSpeedLimit {
        id,
        limit: Some(700_000),
    });
    v.r.until("some data", || v.r.downloaded(id) > 1_500_000);
    v.r.stop(id);
    assert!(!v.runs());
    let have = v.r.downloaded(id);
    v.r.send(Command::SetSpeedLimit { id, limit: None });
    v.r.send(Command::Resume(vec![id]));
    v.complete(from, id);
    println!("stopped at {have}, complete after {:?}", t0.elapsed());
    let file = v.r.out().join("film.mp4");
    let streams = probe_file(&file, "stream=codec_name,height");
    println!("{streams:?}, {:?}", v.r.info(id));
    assert_eq!(streams, ["h264,144", "aac"]);
    let secs: f64 = probe_file(&file, "format=duration")[0].parse().unwrap();
    assert!((secs - 635.0).abs() < 2.0, "{secs}");
    decodes(&file);
}

/// A PC with neither ffmpeg nor Node. Goes to the internet: run it rarely.
#[test]
#[ignore = "asks youtube.com"]
fn youtube_with_nothing_installed() {
    let v = Real::new();
    v.r.close();
    let none = v.r.dir.path().join("tools").join("not-there.exe");
    v.r.video.borrow_mut().ffmpeg = Some(none.clone());
    v.r.video.borrow_mut().node = Some(none);
    v.r.open();
    let url = "https://www.youtube.com/watch?v=aqz-KE-bpKQ".to_string();
    let i = v.probe(url.clone()).unwrap();
    let labels: Vec<&str> = i.choices.iter().map(|c| &*c.label).collect();
    println!("{labels:?}");
    for q in ["2160p", "1440p", "1080p", "720p", "480p", "360p"] {
        assert!(labels.iter().any(|l| l.starts_with(q)), "{q}");
    }
    assert!(i.choices[i.default_choice].label.starts_with("1080p"));
    let c = i.choices.iter().find(|c| c.label.starts_with("480p"));
    let from = v.r.mark();
    let id = v.add(url, c.unwrap(), StartMode::Now);
    v.complete(from, id);
    let file = v.r.out().join("film.mp4");
    let streams = probe_file(&file, "stream=codec_name,height");
    assert_eq!(streams, ["h264,480", "aac"]);
    let secs: f64 = probe_file(&file, "format=duration")[0].parse().unwrap();
    assert!((secs - 635.0).abs() < 2.0, "{secs}");
    decodes(&file);
}
