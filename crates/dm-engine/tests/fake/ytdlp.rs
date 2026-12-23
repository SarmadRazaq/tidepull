//! A stand-in for yt-dlp.exe in the tests, and as ffmpeg.exe one that puts files in a row. Like the real one it starts itself a second time,
//! reads its configuration from stdin, resumes `.part` files and prints the same lines.
//! `script.json` beside it says how to behave; `calls.log` lists how it was called.
mod content;
use content::{content, HEADER};
use serde_json::{json, Value};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::{exit, Command};
use std::time::Duration;

/// Splits like Python's `shlex.split(text, comments=True)`.
fn words(text: &str) -> Vec<String> {
    let (mut out, mut word, mut quote) = (vec![], None::<String>, None);
    let mut it = text.chars();
    while let Some(c) = it.next() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some('"'), '\\') => {
                let n = it.next().unwrap_or('\\');
                let w = word.get_or_insert_default();
                if n != '"' && n != '\\' {
                    w.push('\\');
                }
                w.push(n);
            }
            (Some(_), c) => word.get_or_insert_default().push(c),
            (None, '\'' | '"') => {
                quote = Some(c);
                word.get_or_insert_default();
            }
            (None, '\\') => word.get_or_insert_default().push(it.next().unwrap_or('\\')),
            (None, '#') => {
                it.by_ref().find(|c| *c == '\n');
                out.extend(word.take());
            }
            (None, c) if c.is_whitespace() => out.extend(word.take()),
            (None, c) => word.get_or_insert_default().push(c),
        }
    }
    out.extend(word);
    out
}

fn notes_for(p: &Path, index: u64) {
    let n = json!({"downloader": {"current_fragment": {"index": index}, "extra_state": {}}});
    fs::write(p, n.to_string()).unwrap();
}

struct Fake {
    home: PathBuf,
    script: Value,
    words: Vec<String>,
}

fn say(s: String) {
    let mut o = std::io::stdout();
    let _ = writeln!(o, "{s}");
    let _ = o.flush();
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let exe = std::env::current_exe().unwrap();
    if args.first().map(String::as_str) != Some("--child") {
        let r = Command::new(&exe).arg("--child").args(&args).status();
        exit(r.map_or(1, |s| s.code().unwrap_or(1)));
    }
    let args = args[1..].to_vec();
    let mut config = String::new();
    std::io::stdin().read_to_string(&mut config).unwrap();
    let home = exe.parent().unwrap().to_path_buf();
    let script = fs::read(home.join("script.json"))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or(json!({}));
    let env: Vec<String> = std::env::vars().map(|(k, _)| k).collect();
    let cwd = std::env::current_dir().unwrap();
    let f = Fake {
        home,
        script,
        words: words(&config),
    };
    let log = json!({"args": args, "config": f.words, "env": env, "cwd": cwd});
    match exe.file_name().is_some_and(|n| n == "ffmpeg.exe") {
        true => f.log_to("ffmpeg.log", log),
        false => f.log(log),
    }
    let _guard = f.guard(&cwd);
    if exe.file_name().is_some_and(|n| n == "ffmpeg.exe") {
        exit(f.join(&args));
    }
    // Like the real one, which unpacks itself there.
    let tmp = std::env::temp_dir().join(format!("_MEI{}", std::process::id()));
    fs::create_dir_all(&tmp).unwrap();
    fs::write(tmp.join("python.dll"), "x").unwrap();
    let has = |a: &str| args.iter().any(|x| x == a);
    let code = if has("--update") {
        f.update(&exe)
    } else if has("--version") {
        say(f.text("version").unwrap_or("2026.12.12").into());
        0
    } else if has("--dump-single-json") {
        f.describe()
    } else {
        f.download()
    };
    let _ = fs::remove_dir_all(&tmp);
    exit(code);
}

impl Fake {
    fn text(&self, k: &str) -> Option<&str> {
        self.script[k].as_str()
    }
    fn number(&self, k: &str, default: u64) -> u64 {
        self.script[k].as_u64().unwrap_or(default)
    }
    fn log(&self, v: Value) {
        self.log_to("calls.log", v);
    }
    fn log_to(&self, name: &str, v: Value) {
        let mut o = OpenOptions::new();
        let mut f = o
            .create(true)
            .append(true)
            .open(self.home.join(name))
            .unwrap();
        f.write_all(format!("{v}\n").as_bytes()).unwrap();
    }
    /// Open as long as this process lives. Two in one folder must never happen.
    fn guard(&self, cwd: &Path) -> Option<File> {
        let dir = self.home.join("locks");
        fs::create_dir_all(&dir).unwrap();
        let name: String = cwd
            .to_string_lossy()
            .chars()
            .map(|c| if c.is_alphanumeric() { c } else { '_' })
            .collect();
        let mut o = OpenOptions::new();
        let f = o
            .create(true)
            .write(true)
            .truncate(false)
            .share_mode(0)
            .open(dir.join(name));
        if f.is_err() {
            self.log(json!("COLLISION"));
        }
        f.ok()
    }
    fn option(&self, name: &str) -> Option<&str> {
        let mut v = self.words.iter().filter_map(|w| w.strip_prefix(name));
        v.next_back()
    }
    fn url(&self) -> &str {
        let mut v = self.words.iter().filter(|w| w.starts_with("http"));
        v.next_back().map_or("", |s| s)
    }

    fn describe(&self) -> i32 {
        self.misbehave();
        let by_url = self.script["pages"].as_object();
        let page = by_url
            .and_then(|p| p.iter().find(|(k, _)| self.url().contains(&**k)))
            .map(|(_, v)| v)
            .or(self.script.get("info"));
        match page {
            Some(Value::String(e)) => {
                eprintln!("{e}");
                say("null".into());
                1
            }
            Some(v) => {
                say(v.to_string());
                0
            }
            None => 1,
        }
    }

    fn misbehave(&self) {
        match self.text("odd") {
            Some("hang") => std::thread::sleep(Duration::from_secs(600)),
            Some("flood") => {
                let block = [b'x'; 65536];
                let mut o = std::io::stdout();
                // Ends when nobody listens any more.
                while o.write_all(&block).is_ok() {}
            }
            Some("flood-errors") => {
                let block = b"\ny".repeat(32768);
                let mut o = std::io::stderr();
                while o.write_all(&block).is_ok() {}
            }
            _ => {}
        }
    }

    /// Counts calls down: true for the first `n` of them.
    fn first(&self, what: &str) -> bool {
        let n = self.number(what, 0);
        let p = self.home.join(format!("{what}.count"));
        let done = fs::read_to_string(&p).map_or(0, |s| s.parse().unwrap_or(0));
        if done >= n {
            return false;
        }
        fs::write(p, (done + 1).to_string()).unwrap();
        true
    }

    fn download(&self) -> i32 {
        self.misbehave();
        let format = self.option("--format=").unwrap_or("");
        let ids: Vec<&str> = format
            .split(',')
            .filter_map(|f| f.strip_prefix("b*[format_id=\"")?.strip_suffix("\"]"))
            .collect();
        let gone = |id: &&str| {
            let g = self.script["gone"].as_array();
            g.is_some_and(|g| g.iter().any(|x| x == id))
        };
        if ids.is_empty() || ids.iter().all(gone) {
            eprintln!("ERROR: [fake] x: Requested format is not available. Use --list-formats for a list of available formats");
            return 1;
        }
        std::thread::sleep(Duration::from_millis(self.number("wait_ms", 0)));
        let fail = self.first("fail_times");
        // The real one leaves out what is not there and says nothing.
        for id in ids.iter().filter(|i| !gone(i)) {
            let video = self.text("id").unwrap_or("vid");
            say(format!("ID|{}|{video}", self.number("secs", 61)));
            let name = PathBuf::from(format!("v.f{id}.mp4"));
            if let Err(c) = self.part(id, &name, fail) {
                return c;
            }
            eprintln!("PP|started|MoveFiles");
            let path = std::env::current_dir().unwrap().join(&name);
            say(format!("DONE|{id}|{}", path.display()));
        }
        0
    }

    /// As ffmpeg.
    fn join(&self, args: &[String]) -> i32 {
        let file = |s: &String| PathBuf::from(s.strip_prefix("file:").unwrap());
        let inputs = args.iter().zip(&args[1..]).filter(|(a, _)| *a == "-i");
        let mut out = File::create(file(args.last().unwrap())).unwrap();
        match self.text("ffmpeg") {
            Some("endless") => loop {
                out.write_all(&[7; 1 << 20]).unwrap();
                std::thread::sleep(Duration::from_millis(10));
            },
            Some("full") => {
                out.write_all(&[7; 5000]).unwrap();
                eprintln!("av_interleaved_write_frame(): No space left on device");
                return 1;
            }
            _ => {}
        }
        for (n, (_, i)) in inputs.enumerate() {
            let data = fs::read(file(i)).unwrap();
            std::thread::sleep(Duration::from_millis(self.number("merge_ms", 0)));
            // One packet for all of it, as the real one lists them.
            let mut secs = 60;
            match (self.text("ffmpeg"), n) {
                (Some("no-picture"), 0) | (Some("no-sound"), 1) => continue,
                (Some("empty-sound"), 1) => {
                    say(format!("#tb {n}: 1/1000"));
                    continue;
                }
                (Some("short-sound"), 1) => secs = 5,
                (Some("small"), _) => {
                    out.write_all(&data[..1000]).unwrap();
                    say(format!("#tb {n}: 1/1000\n{n}, 0, 0, 60000, 1000, 0x1"));
                    continue;
                }
                _ => {}
            }
            out.write_all(&data).unwrap();
            let size = data.len();
            say(format!(
                "#tb {n}: 1/1000\n{n}, 0, 0, {}, {size}, 0x1",
                secs * 1000
            ));
        }
        0
    }

    fn part(&self, id: &str, name: &Path, fail: bool) -> Result<(), i32> {
        let size = self.script["sizes"][id]
            .as_u64()
            .unwrap_or(self.number("size", 300_000));
        if name.exists() {
            say(format!("TP|finished|{id}|NA|{size}|NA|NA|NA"));
            return Ok(());
        }
        let mut all = content(&format!("{id}{}", self.text("film").unwrap_or("")), size);
        if let Some(t) = self.script["bytes"][id].as_str() {
            all = t.as_bytes().to_vec();
        }
        let size = all.len() as u64;
        let pieces = self.number("pieces", 0);
        let part = PathBuf::from(format!("{}.part", name.display()));
        let notes = PathBuf::from(format!("{}.ytdl", name.display()));
        let mut o = OpenOptions::new();
        let mut f = o.create(true).append(true).open(&part).unwrap();
        let mut have = f.metadata().unwrap().len();
        let mut index = 0;
        if pieces > 0 {
            // Trusts its notes and not the length, like the real one.
            let n = fs::read(&notes).ok();
            let n = n.and_then(|n| serde_json::from_slice::<Value>(&n).ok());
            index = n
                .and_then(|n| n["downloader"]["current_fragment"]["index"].as_u64())
                .unwrap_or(0);
            have = index * pieces;
            // With a header: piece 1. Going on, the real one adds it again and counts it.
            if self.script["header"] == json!(true) {
                have = index.saturating_sub(1) * pieces;
                f.write_all(HEADER).unwrap();
                index += 1;
                notes_for(&notes, index);
            }
        }
        let mut rate = self.number("rate", 100_000_000);
        if let Some(n) = self.option("--limit-rate=") {
            rate = rate.min(n.parse().unwrap());
        }
        let limit = self.number("fail_after", 50_000) + have;
        while have < size {
            let step = match pieces {
                0 => (rate / 20).clamp(1, 1 << 20),
                n => n,
            };
            let end = (have + step).min(size);
            let data = &all[have as usize..end as usize];
            let time = Duration::from_secs_f64(data.len() as f64 / rate as f64);
            let (a, b) = data.split_at(data.len() / 2);
            if pieces > 0 {
                // Fetched apart, then appended at once, then noted. Short but not nothing: a
                // kill must be able to hit the moments between.
                let gap = Duration::from_millis(5);
                std::thread::sleep(time);
                f.write_all(a).unwrap();
                std::thread::sleep(gap);
                f.write_all(b).unwrap();
                std::thread::sleep(gap);
            } else {
                f.write_all(data).unwrap();
                std::thread::sleep(time);
            }
            have = end;
            let count = match pieces {
                0 => "NA".into(),
                n => self.number("count", size.div_ceil(n)).to_string(),
            };
            let (total, guess, piece) = match pieces {
                0 => (size.to_string(), "NA".into(), "NA".into()),
                _ => {
                    index += 1;
                    notes_for(&notes, index);
                    ("NA".into(), format!("{size}.0"), index.to_string())
                }
            };
            say(format!(
                "TP|downloading|{id}|{have}|{total}|{guess}|{piece}|{count}"
            ));
            if fail && have >= limit {
                let text = self.text("fail_text");
                let usual = "ERROR: unable to download video data: HTTP Error 503: Busy";
                eprintln!("{}", text.unwrap_or(usual));
                return Err(1);
            }
        }
        drop(f);
        fs::rename(&part, name).unwrap();
        let _ = fs::remove_file(&notes);
        say(format!("TP|finished|{id}|{size}|{size}|NA|NA|NA"));
        Ok(())
    }

    /// Replaces itself in the same two steps.
    fn update(&self, exe: &Path) -> i32 {
        std::thread::sleep(Duration::from_millis(self.number("update_ms", 0)));
        if let Some(e) = self.text("update_error") {
            eprintln!("{e}");
            return 100;
        }
        let with = |s: &str| PathBuf::from(format!("{}{s}", exe.display()));
        fs::copy(exe, with(".new")).unwrap();
        fs::rename(exe, with(".old")).unwrap();
        if self.text("odd") == Some("half-update") {
            return 1;
        }
        fs::rename(with(".new"), exe).unwrap();
        let mut s = self.script.clone();
        s["version"] = json!("2027.01.05");
        fs::write(self.home.join("script.json"), s.to_string()).unwrap();
        say("Updated yt-dlp to stable@2027.01.05".into());
        0
    }
}
