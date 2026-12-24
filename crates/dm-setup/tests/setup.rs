//! Runs the packed setup program with everything redirected into a scratch folder and
//! HKCU\Software\TidepullTest. `TIDEPULL_SETUP_SCRATCH` chooses the folder; screenshots of the
//! wizard are left in `shots` there.
use dm_setup::places::{Browser, Places, TEST_KEY};
use dm_setup::{args, desktop, install, reg, resource, shell, win, *};
use std::collections::BTreeMap;
use std::fs;
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

const SETUP: &str = env!("CARGO_BIN_EXE_tidepull-setup");
const TOOLS: &str = env!("CARGO_BIN_EXE_setup-tools");

fn scratch() -> PathBuf {
    let d = std::env::var_os("TIDEPULL_SETUP_SCRATCH").map(PathBuf::from);
    let d = d.unwrap_or_else(|| std::env::temp_dir().join("tidepull-setup-tests"));
    fs::create_dir_all(&d).unwrap();
    // Short names would make the program see other paths than the tests.
    win::plain(&d.canonicalize().unwrap())
}
fn tool(args: &[&str]) {
    let o = Command::new(TOOLS).args(args).output().unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
}
fn check(exe: &str, version: &str) {
    match cfg!(debug_assertions) {
        // Debug builds keep imports of the standard library that nothing uses.
        true => tool(&["check", exe, version]),
        false => tool(&["check", exe, version, "imports"]),
    }
}
fn icon() -> Vec<u8> {
    // One 16x16 picture in plain blue.
    let mut b = vec![0, 0, 1, 0, 1, 0, 16, 16, 0, 0, 1, 0, 32, 0];
    let n = 40 + 16 * 16 * 4 + 64;
    b.extend((n as u32).to_le_bytes());
    b.extend(22u32.to_le_bytes());
    for v in [40u32, 16, 32, 1 | 32 << 16, 0, 0, 0, 0, 0, 0] {
        b.extend(v.to_le_bytes());
    }
    b.extend([200, 120, 20, 255].repeat(256));
    b.extend([0; 64]);
    b
}
/// A stand-in for yt-dlp that says it has this version.
fn video_tool(at: &Path, version: &str) {
    let ico = at.with_extension("ico");
    fs::write(&ico, icon()).unwrap();
    fs::copy(TOOLS, at).unwrap();
    let (a, i) = (at.to_str().unwrap(), ico.to_str().unwrap());
    tool(&["stamp", a, i, version, "yt-dlp", "yt-dlp.exe"]);
    fs::remove_file(&ico).unwrap();
}
/// Two versions of the setup program, made once.
fn setups() -> &'static [PathBuf; 2] {
    static S: OnceLock<[PathBuf; 2]> = OnceLock::new();
    S.get_or_init(|| {
        // What earlier runs left; one still at work is younger than this.
        for e in fs::read_dir(scratch()).unwrap().flatten() {
            let age = e.metadata().and_then(|m| m.modified()).map(|t| t.elapsed());
            let old = age.is_ok_and(|a| a.is_ok_and(|a| a > Duration::from_secs(3600)));
            if old && e.file_name().to_string_lossy().starts_with("packed-") {
                let _ = fs::remove_dir_all(e.path());
            }
        }
        let d = scratch().join(format!("packed-{}", std::process::id()));
        fs::create_dir_all(&d).unwrap();
        let ico = d.join("test.ico");
        let real = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/tidepull.ico");
        fs::write(&ico, fs::read(real).unwrap_or_else(|_| icon())).unwrap();
        let ico = ico.to_str().unwrap();
        ["1.0.0", "2.0.0"].map(|v| {
            let s = d.join(v);
            fs::create_dir_all(s.join("extension/icons")).unwrap();
            let exe = |n: &str| s.join(n);
            for n in [APP_EXE, HOST_EXE] {
                let mut b = fs::read(TOOLS).unwrap();
                fs::write(exe(n), &b).unwrap();
                let to = exe(n);
                tool(&["stamp", to.to_str().unwrap(), ico, v, "Tidepull", n]);
                b = fs::read(&to).unwrap();
                b.extend(v.bytes()); // so that the versions differ
                fs::write(&to, b).unwrap();
            }
            fs::create_dir(s.join("tools")).unwrap();
            video_tool(
                &s.join(YTDLP),
                ["2026.1.10", "2026.12.2"][(v != "1.0.0") as usize],
            );
            fs::write(s.join("tools/yt-dlp-licence.txt"), "licence").unwrap();
            let un = exe(UNINSTALL_EXE);
            fs::copy(SETUP, &un).unwrap();
            let un = un.to_str().unwrap();
            tool(&["stamp", un, ico, v, "Tidepull Uninstall", UNINSTALL_EXE]);
            check(un, v);
            fs::write(
                s.join("extension/manifest.json"),
                format!("{{\"v\":\"{v}\"}}"),
            )
            .unwrap();
            fs::write(s.join("extension/icons/a.png"), "a").unwrap();
            if v == "1.0.0" {
                fs::create_dir(s.join("extension/gone")).unwrap();
                fs::write(s.join("extension/gone/old.js"), "old").unwrap();
            } else {
                // Only the second one has the add-on for Firefox.
                fs::write(s.join(FIREFOX_XPI), "xpi").unwrap();
            }
            let out = d.join(format!("setup-{v}.exe"));
            let (dir, o) = (s.to_str().unwrap(), out.to_str().unwrap());
            tool(&["pack", un, dir, v, o]);
            check(o, v);
            out
        })
    })
}

type State = (BTreeMap<PathBuf, Vec<u8>>, String);
/// `assert_eq` would print whole programs.
fn same(a: &State, b: &State, what: &str) {
    let names = a.0.keys().chain(b.0.keys());
    let differ: Vec<_> = names.filter(|k| a.0.get(*k) != b.0.get(*k)).collect();
    assert!(differ.is_empty(), "{what}: {differ:?}");
    assert_eq!(a.1, b.1, "{what}");
}
/// Where the shortcuts are unless something else has those names.
fn links(p: &Places) -> [PathBuf; 2] {
    p.shortcuts().map(|[first, _]| first)
}

struct Env {
    root: PathBuf,
    reg: String,
    dir: PathBuf,
}
impl Env {
    fn new(name: &str) -> Env {
        shell::com_init();
        let id = format!("{name}-{}", std::process::id());
        let root = scratch().join(&id);
        fs::create_dir_all(&root).unwrap();
        let e = Env {
            dir: root.join("programs").join(PRODUCT),
            reg: format!("{TEST_KEY}\\{id}"),
            root,
        };
        // As if Chrome and Edge were installed, and Brave not.
        for b in ["chrome", "msedge"] {
            let k = format!(
                r"{}\Software\Microsoft\Windows\CurrentVersion\App Paths\{b}.exe",
                e.reg
            );
            reg::set(&k, "", &reg::Value::text(TOOLS)).unwrap();
        }
        e
    }
    fn places(&self) -> Places {
        let t = args::Test {
            reg: self.reg.clone(),
            root: self.root.clone(),
            ..args::Test::default()
        };
        Places::new(Some(&t)).unwrap()
    }
    fn args(&self, more: &[&str]) -> Vec<String> {
        let mut v = vec![
            "/TESTMODE".to_owned(),
            format!("/TESTREG={}", self.reg),
            format!("/TESTROOT={}", self.root.display()),
            format!("/LOG={}", self.root.join("log.txt").display()),
        ];
        v.extend(more.iter().map(|s| s.to_string()));
        v
    }
    fn log(&self) -> String {
        fs::read_to_string(self.root.join("log.txt")).unwrap_or_default()
    }
    /// Silent setup of version 1 or 2. Returns the exit code.
    fn setup(&self, version: usize, more: &[&str]) -> i32 {
        let _ = fs::remove_file(self.root.join("log.txt"));
        let mut c = Command::new(&setups()[version - 1]);
        c.arg("/S").args(self.args(more));
        c.status().unwrap().code().unwrap()
    }
    fn setup_here(&self, version: usize) -> i32 {
        self.setup(version, &[&format!("/D={}", self.dir.display())])
    }
    /// Silent uninstall. The program returns at once; its copy writes the result to the log.
    fn uninstall(&self, more: &[&str]) -> i32 {
        let _ = fs::remove_file(self.root.join("log.txt"));
        let mut c = Command::new(self.dir.join(UNINSTALL_EXE));
        let first = c.arg("/S").args(self.args(more)).status().unwrap().code();
        assert_eq!(first, Some(0));
        self.result()
    }
    fn result(&self) -> i32 {
        let end = Instant::now() + Duration::from_secs(60);
        loop {
            if let Some((_, c)) = self.log().rsplit_once("exit code ") {
                if c.ends_with('\n') {
                    return c.trim().parse().unwrap();
                }
            }
            assert!(Instant::now() < end, "no result: {}", self.log());
            std::thread::sleep(Duration::from_millis(100));
        }
    }
    fn copy_is_gone(&self) {
        let end = Instant::now() + Duration::from_secs(30);
        let temp = self.root.join("temp");
        while fs::read_dir(&temp).unwrap().next().is_some() {
            assert!(
                Instant::now() < end,
                "the uninstaller's copy is still there"
            );
            std::thread::sleep(Duration::from_millis(200));
        }
    }
    /// Every file and folder with its content, and every value setup may write.
    fn state(&self) -> State {
        fn walk(d: &Path, m: &mut BTreeMap<PathBuf, Vec<u8>>) {
            for e in fs::read_dir(d).unwrap().flatten() {
                let p = e.path();
                // The uninstaller's copy may vanish right now.
                let Ok(d) = fs::symlink_metadata(&p) else {
                    continue;
                };
                match d.is_dir() {
                    true => {
                        m.insert(p.clone(), vec![]);
                        walk(&p, m);
                    }
                    false => {
                        let b = fs::read(&p).unwrap_or_else(|_| b"locked".into());
                        m.insert(p, b);
                    }
                }
            }
        }
        let mut m = BTreeMap::new();
        walk(&self.root, &mut m);
        for f in ["log.txt", "stopped", "paused"] {
            m.remove(&self.root.join(f));
        }
        let p = self.places();
        let mut keys = vec![p.uninstall_key(), p.run_key()];
        keys.extend(Browser::ALL.map(|b| p.host_key(b)));
        let r = keys.iter().map(|k| format!("{k}: {:?}\n", reg::values(k)));
        (m, r.collect())
    }
    fn run_installed(&self, exe: &str, args: &[&str]) -> Running {
        let c = Command::new(self.dir.join(exe)).args(args).spawn().unwrap();
        std::thread::sleep(Duration::from_millis(700));
        Running(c)
    }
}
impl Drop for Env {
    fn drop(&mut self) {
        let _ = reg::delete_key(&self.reg);
        reg::delete_if_empty(TEST_KEY);
        if !std::thread::panicking() {
            for _ in 0..50 {
                // The uninstaller's copy needs a few seconds to disappear.
                if fs::remove_dir_all(&self.root).is_ok() || !self.root.exists() {
                    return;
                }
                std::thread::sleep(Duration::from_millis(200));
            }
        }
    }
}
struct Running(Child);
impl Running {
    fn ended(&mut self) -> bool {
        self.0.try_wait().unwrap().is_some()
    }
}
impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// The browser makes the ID from the `key` in the add-on's manifest.
fn id_of_the_add_on() -> String {
    let m = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../extension/manifest.json");
    let m: serde_json::Value = serde_json::from_slice(&fs::read(m).unwrap()).unwrap();
    let digits = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut bits = String::new();
    for c in m["key"].as_str().unwrap().trim_end_matches('=').chars() {
        bits += &format!("{:06b}", digits.find(c).unwrap());
    }
    let key: Vec<u8> = (0..bits.len() / 8)
        .map(|i| u8::from_str_radix(&bits[i * 8..i * 8 + 8], 2).unwrap())
        .collect();
    let hash = payload::sha256(&key);
    let letter = |c: char| (b'a' + c.to_digit(16).unwrap() as u8) as char;
    hash[..32].chars().map(letter).collect()
}

#[test]
fn fresh_install_and_full_uninstall_with_an_unusual_folder_name() {
    let mut e = Env::new("fresh");
    e.dir = e.root.join("Prógramme & 日本 (x)").join("Tide pull");
    let before = e.state();
    assert_eq!(e.setup_here(1), 0, "{}", e.log());
    for f in [
        APP_EXE,
        HOST_EXE,
        UNINSTALL_EXE,
        GUIDE,
        "extension/manifest.json",
        "extension/icons/a.png",
        "com.tidepull.host.json",
        "com.tidepull.host.firefox.json",
    ] {
        assert!(e.dir.join(f).is_file(), "{f}");
    }
    assert!(!e.dir.join(install::NEW).exists() && !e.dir.join(install::OLD).exists());

    let p = e.places();
    let json = e.dir.join("com.tidepull.host.json");
    for (b, on) in [
        (Browser::Chrome, true),
        (Browser::Edge, true),
        (Browser::Brave, false),
        (Browser::Firefox, false),
        (Browser::Chromium, false),
    ] {
        let v = reg::get_text(&p.host_key(b), "").map(PathBuf::from);
        assert_eq!(v, on.then(|| json.clone()), "{b:?}");
    }
    let host: serde_json::Value = serde_json::from_slice(&fs::read(&json).unwrap()).unwrap();
    assert_eq!(host["name"], "com.tidepull.host");
    assert_eq!(host["path"], e.dir.join(HOST_EXE).to_str().unwrap());
    let origin = format!("chrome-extension://{}/", id_of_the_add_on());
    assert_eq!(host["allowed_origins"], serde_json::json!([origin]));

    for l in links(&p) {
        assert_eq!(shell::shortcut_target(&l), Some(e.dir.join(APP_EXE)));
    }
    let un = |n| reg::get_text(&p.uninstall_key(), n).unwrap_or_default();
    assert_eq!(
        (un("DisplayName"), un("DisplayVersion")),
        ("Tidepull".into(), "1.0.0".into())
    );
    assert_eq!(un("Publisher"), "Tidepull");
    let quiet = format!("\"{}\" /S", e.dir.join(UNINSTALL_EXE).display());
    assert_eq!(un("QuietUninstallString"), quiet);
    assert!(reg::get(&p.uninstall_key(), "EstimatedSize").unwrap().data[1] > 0);
    assert_eq!(reg::get(&p.run_key(), PRODUCT), None);
    let guide = fs::read_to_string(e.dir.join(GUIDE)).unwrap();
    assert!(guide.contains("日本 (x)\\Tide pull\\extension") && guide.contains("Prógramme &amp; "));
    assert!(guide.contains("edge://extensions") && !guide.contains("brave://"));
    assert!(guide.contains("opera://extensions") && !guide.contains("Firefox"));

    assert_eq!(e.uninstall(&[]), 0, "{}", e.log());
    // The copy that did the work vanishes, too.
    e.copy_is_gone();
    let mut after = e.state();
    // Folders that belong to Windows or to the user are not removed.
    for d in ["temp", "desktop", "start menu", "Prógramme & 日本 (x)"] {
        assert_eq!(after.0.remove(&e.root.join(d)), Some(vec![]), "{d}");
    }
    same(&after, &before, "");
    for b in Browser::ALL {
        assert!(!reg::exists(&p.hosts_key(b)));
    }
}

/// The ID in the manifest of the add-on for Firefox.
fn id_of_the_firefox_add_on() -> String {
    let m = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../extension/manifest.firefox.json");
    let m: serde_json::Value = serde_json::from_slice(&fs::read(m).unwrap()).unwrap();
    let id = &m["browser_specific_settings"]["gecko"]["id"];
    id.as_str().unwrap().to_owned()
}

#[test]
fn firefox_has_a_host_file_and_a_key_of_its_own() {
    let e = Env::new("firefox");
    let more = format!("/D={}", e.dir.display());
    let p = e.places();
    // A setup without the add-on still connects Firefox when asked, but its guide leaves it out.
    assert_eq!(e.setup(1, &[&more, "/BROWSERS=firefox"]), 0, "{}", e.log());
    let json = e.dir.join(FIREFOX_HOST_FILE);
    let key = reg::get_text(&p.host_key(Browser::Firefox), "").map(PathBuf::from);
    assert_eq!(key, Some(json.clone()));
    assert!(p
        .host_key(Browser::Firefox)
        .contains(r"Software\Mozilla\NativeMessagingHosts\"));
    assert!(p.connected(Browser::Firefox, &e.dir) && !p.connected(Browser::Chrome, &e.dir));
    let host: serde_json::Value = serde_json::from_slice(&fs::read(&json).unwrap()).unwrap();
    assert_eq!(host["path"], e.dir.join(HOST_EXE).to_str().unwrap());
    let ids = serde_json::json!([id_of_the_firefox_add_on()]);
    assert_eq!(host["allowed_extensions"], ids);
    assert_eq!(host.get("allowed_origins"), None);
    let guide = fs::read_to_string(e.dir.join(GUIDE)).unwrap();
    assert!(guide.contains("chrome://extensions") && !guide.contains("Firefox"));

    // The update keeps the choice and has the add-on.
    assert_eq!(e.setup(2, &[]), 0, "{}", e.log());
    assert!(p.connected(Browser::Firefox, &e.dir) && !p.connected(Browser::Chrome, &e.dir));
    assert!(e.dir.join(FIREFOX_XPI).is_file());
    let guide = fs::read_to_string(e.dir.join(GUIDE)).unwrap();
    assert!(guide.contains(FIREFOX_XPI) && guide.contains("Install Add-on From File"));
    assert!(!guide.contains("chrome://extensions"));

    assert_eq!(e.setup(2, &["/BROWSERS=firefox,chrome"]), 0, "{}", e.log());
    let guide = fs::read_to_string(e.dir.join(GUIDE)).unwrap();
    assert!(guide.contains(FIREFOX_XPI) && guide.contains("vivaldi://extensions"));
    let chrome = reg::get_text(&p.host_key(Browser::Chrome), "").map(PathBuf::from);
    assert_eq!(chrome, Some(e.dir.join(HOST_FILE)));

    assert_eq!(e.uninstall(&[]), 0, "{}", e.log());
    e.copy_is_gone();
    for b in Browser::ALL {
        assert!(!reg::exists(&p.hosts_key(b)), "{b:?}");
    }
    assert!(!e.dir.exists());
}

#[test]
fn update_keeps_choices_and_removes_what_is_gone() {
    let e = Env::new("update");
    let more = format!("/D={}", e.dir.display());
    assert_eq!(
        e.setup(1, &[&more, "/NODESKTOP", "/BROWSERS=brave", "/AUTOSTART"]),
        0
    );
    let p = e.places();
    let run = format!("\"{}\" --minimized", e.dir.join(APP_EXE).display());
    assert_eq!(reg::get_text(&p.run_key(), PRODUCT), Some(run.clone()));
    // The app may have added a data folder to its entry, and the user a file to the folder.
    let run = run + " --data-dir \"D:\\x\"";
    reg::set(&p.run_key(), PRODUCT, &reg::Value::text(&run)).unwrap();
    fs::write(e.dir.join("extension/mine.txt"), "mine").unwrap();
    fs::create_dir_all(&p.data).unwrap();
    fs::write(p.data.join("settings.json"), "{}").unwrap();

    assert_eq!(e.setup(2, &[]), 0, "{}", e.log()); // finds the folder by itself
    let read = |f: &str| fs::read_to_string(e.dir.join(f)).unwrap_or_default();
    assert!(read("extension/manifest.json").contains("2.0.0"));
    assert_eq!(read("extension/mine.txt"), "mine");
    assert!(!e.dir.join("extension/gone").exists());
    assert!(!e.dir.join(install::OLD).exists());
    assert!(p.data.join("settings.json").exists());
    let [d, s] = links(&p);
    assert!(!d.exists() && s.exists());
    assert_eq!(reg::get_text(&p.run_key(), PRODUCT), Some(run));
    assert!(p.connected(Browser::Brave, &e.dir) && !p.connected(Browser::Chrome, &e.dir));
    let v = reg::get_text(&p.uninstall_key(), "DisplayVersion");
    assert_eq!(v.as_deref(), Some("2.0.0"));

    // A second place would leave the first one behind without an entry.
    let other = format!("/D={}", e.root.join("other").display());
    assert_eq!(e.setup(2, &[&other]), code::FOLDER as i32);
    assert!(!e.root.join("other").exists());
}

#[test]
fn update_while_the_app_runs() {
    let e = Env::new("running");
    assert_eq!(e.setup_here(1), 0, "{}", e.log());
    let mut a = e.run_installed(APP_EXE, &["fake-app"]);
    assert_eq!(e.setup_here(2), 0, "{}", e.log());
    assert!(a.ended() && e.log().contains("asked Tidepull"));

    let mut a = e.run_installed(APP_EXE, &["fake-app", "stubborn"]);
    let before = e.state();
    assert_eq!(e.setup(1, &["/WAIT=2"]), code::APP_RUNNING as i32);
    assert_eq!(e.uninstall(&["/WAIT=2"]), code::APP_RUNNING as i32);
    assert!(!a.ended(), "the program was ended by force");
    e.copy_is_gone();
    let mut after = e.state();
    after.0.remove(&e.root.join("temp"));
    same(&after, &before, "");

    // A copy elsewhere is not this installation's business.
    drop(a);
    let other = e.root.join("Tidepull.exe");
    fs::copy(e.dir.join(APP_EXE), &other).unwrap();
    let mut o = Running(Command::new(&other).arg("fake-app").spawn().unwrap());
    std::thread::sleep(Duration::from_millis(700));
    assert_eq!(e.setup_here(1), 0, "{}", e.log());
    assert!(!o.ended());
}

#[test]
fn a_browser_running_the_host_is_no_obstacle() {
    let e = Env::new("host");
    assert_eq!(e.setup_here(1), 0, "{}", e.log());
    let mut one = e.run_installed(HOST_EXE, &["sleep"]);
    assert_eq!(e.setup_here(2), 0, "{}", e.log());
    let mut two = e.run_installed(HOST_EXE, &["sleep"]);
    assert_eq!(e.uninstall(&[]), 0, "{}", e.log());
    assert!(!e.dir.exists(), "{}", e.log());
    assert!(!one.ended() && !two.ended());
}

#[test]
fn a_locked_file_undoes_everything() {
    let e = Env::new("locked");
    assert_eq!(e.setup_here(1), 0, "{}", e.log());
    let before = e.state();
    for f in [
        "extension/manifest.json",
        "extension/gone/old.js",
        "install-manifest.json",
    ] {
        let lock = fs::OpenOptions::new()
            .read(true)
            .share_mode(1) // others may read only
            .open(e.dir.join(f))
            .unwrap();
        let r = e.setup(2, &["/BROWSERS=brave", "/AUTOSTART", "/NODESKTOP"]);
        assert_eq!(r, code::FAILED as i32, "{f}: {}", e.log());
        assert!(e.log().contains("Everything was put back"), "{}", e.log());
        same(&e.state(), &before, f);
        drop(lock);
    }
    // The registry and shortcuts come after the files; a file in place of a folder stops them.
    let link = &links(&e.places())[1];
    fs::remove_file(link).unwrap();
    fs::create_dir(link).unwrap();
    let r = e.setup(2, &["/NOSTART", "/BROWSERS=none"]);
    assert_eq!(r, 0, "not asked for, so not in the way: {}", e.log());
    assert_eq!(e.setup_here(1), 0);
    assert_eq!(e.uninstall(&[]), 0);
    let e2 = Env::new("locked2");
    fs::write(e2.root.join("start menu"), "in the way").unwrap();
    let clean = e2.state();
    assert_eq!(e2.setup_here(1), code::FAILED as i32);
    let mut after = e2.state();
    after.0.remove(&e2.root.join("desktop"));
    same(&after, &clean, "a failed first installation leaves nothing");
}

#[test]
fn uninstall_keeps_what_is_not_ours() {
    let e = Env::new("foreign");
    assert_eq!(
        e.setup(1, &[&format!("/D={}", e.dir.display()), "/AUTOSTART"]),
        0
    );
    let p = e.places();
    fs::write(e.dir.join("extension/mine.txt"), "mine").unwrap();
    fs::write(e.dir.join("notes.txt"), "mine").unwrap();
    // Settings, one unfinished download being put together, and finished files.
    let out = e.root.join("Downloads");
    for d in [
        p.data.join("downloads/7"),
        p.data.join("Finished"),
        out.clone(),
    ] {
        fs::create_dir_all(d).unwrap();
    }
    let part = out.join("film.mkv.7.part");
    let state = serde_json::json!({"dir": out, "assembly": {"part": part}});
    let data = [
        (p.data.join("settings.json"), "{}"),
        (p.data.join("secrets.bak"), "{}"),
        (p.data.join("engine.lock"), ""),
        (p.data.join("ui.json"), "{}"),
        (p.data.join("downloads/7/state.json"), &*state.to_string()),
        (p.data.join("downloads/7/seg-1.tmp"), "x"),
        (part.clone(), "half"),
    ];
    let kept = [
        (p.data.join("Finished/a.zip"), "x"),
        (p.data.join("note.txt"), "x"),
        (out.join("done.zip"), "x"),
        (e.dir.join("extension/mine.txt"), "mine"),
        (e.dir.join("notes.txt"), "mine"),
    ];
    for (f, t) in data.iter().chain(&kept) {
        fs::write(f, t).unwrap();
    }
    // Another program took over these places after the installation.
    let other = reg::Value::text("C:\\Other\\host.json");
    reg::set(&p.host_key(Browser::Edge), "", &other).unwrap();
    reg::set(
        &p.run_key(),
        PRODUCT,
        &reg::Value::text("\"C:\\Other\\Tidepull.exe\""),
    )
    .unwrap();
    shell::write_shortcut(&links(&p)[0], Path::new(TOOLS), "other").unwrap();

    assert_eq!(e.uninstall(&[]), 0, "{}", e.log());
    assert!(data.iter().chain(&kept).all(|(f, _)| f.exists()));
    assert!(!e.dir.join(APP_EXE).exists() && !e.dir.join(install::MANIFEST).exists());
    assert_eq!(reg::get(&p.host_key(Browser::Edge), ""), Some(other));
    assert!(!reg::exists(&p.host_key(Browser::Chrome)) && !reg::exists(&p.uninstall_key()));
    assert!(reg::get(&p.run_key(), PRODUCT).is_some());
    assert!(links(&p)[0].exists() && !links(&p)[1].exists());

    fs::remove_dir_all(&e.dir).unwrap();
    assert_eq!(e.setup_here(1), 0, "{}", e.log());
    assert_eq!(e.uninstall(&["/DELETEDATA"]), 0, "{}", e.log());
    for (f, _) in &data {
        assert!(!f.exists(), "{f:?}");
    }
    assert!(kept[..3].iter().all(|(f, _)| f.exists()));
}

#[test]
fn links_and_a_changed_list_lead_nowhere() {
    let e = Env::new("links");
    assert_eq!(e.setup_here(1), 0, "{}", e.log());
    let victim = e.root.join("victim");
    fs::create_dir_all(victim.join("icons")).unwrap();
    for f in ["manifest.json", "icons/a.png", "x.txt"] {
        fs::write(victim.join(f), "precious").unwrap();
    }
    let ext = e.dir.join("extension");
    fs::remove_dir_all(&ext).unwrap();
    let ok = Command::new("cmd")
        .args(["/c", "mklink", "/J"])
        .args([&ext, &victim])
        .output()
        .unwrap();
    assert!(ok.status.success());
    assert_eq!(e.setup_here(2), code::FAILED as i32, "wrote through a link");
    let list = e.dir.join(install::MANIFEST);
    let mut m: serde_json::Value = serde_json::from_slice(&fs::read(&list).unwrap()).unwrap();
    let files = m["files"].as_array_mut().unwrap();
    for bad in [
        r"..\..\victim\x.txt".to_owned(),
        victim.join("x.txt").to_string_lossy().into_owned(),
        r"extension\x.txt".into(),
        "..".into(),
        "".into(),
    ] {
        files.push(bad.into());
    }
    fs::write(&list, m.to_string()).unwrap();
    assert_eq!(e.uninstall(&[]), code::FAILED as i32);
    assert!(e.log().contains("a link leads out"), "{}", e.log());
    for f in ["manifest.json", "icons/a.png", "x.txt"] {
        assert_eq!(fs::read(victim.join(f)).unwrap(), b"precious", "{f}");
    }
    // Without the link it can be finished.
    fs::remove_dir(&ext).unwrap();
    assert_eq!(e.uninstall(&[]), 0, "{}", e.log());
    assert!(!e.dir.exists() && victim.join("x.txt").exists());
}

#[test]
fn bad_folders_and_arguments_are_refused() {
    let e = Env::new("refused");
    let windows = win::windows_dir().join("Tidepull");
    let full = e.root.join("full");
    fs::create_dir_all(&full).unwrap();
    fs::write(full.join("a.txt"), "a").unwrap();
    let data = e.places().data;
    let before = e.state();
    for d in [
        "C:\\".to_owned(),
        "relative".into(),
        "\\\\localhost\\c$\\x".into(),
        windows.to_string_lossy().into(),
        std::env::var("USERPROFILE").unwrap(),
        std::env::var("LOCALAPPDATA").unwrap(),
        std::env::var("ProgramFiles").unwrap(),
        full.to_string_lossy().into(),
        data.join("x").to_string_lossy().into(),
        format!("{}\\a\\..\\..\\..", e.root.display()),
    ] {
        let r = e.setup(1, &[&format!("/D={d}")]);
        assert_eq!(r, code::FOLDER as i32, "{d}: {}", e.log());
    }
    for a in [
        &["/D=C:\\Program", "Files"][..],
        &["/X"],
        &["/BROWSERS=opera"],
    ] {
        assert_eq!(e.setup(1, a), code::BAD_ARGUMENTS as i32, "{a:?}");
    }
    // Test options without the switch must not fall back to the real places.
    let r = Command::new(&setups()[0])
        .args(["/S", "/D=C:\\", &format!("/TESTROOT={}", e.root.display())])
        .status();
    assert_eq!(r.unwrap().code(), Some(code::BAD_ARGUMENTS as i32));
    same(&e.state(), &before, "");
}

fn window(title: &str) -> desktop::Window {
    desktop::window("#32770", title, Duration::from_secs(60)).expect(title)
}
fn heading(w: &desktop::Window, want: &str) {
    let end = Instant::now() + Duration::from_secs(30);
    while !w.text(90).contains(want) {
        assert!(
            Instant::now() < end,
            "still {:?}, {:?}",
            w.text(90),
            w.text(150)
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}
/// Walks through both programs as a user does, at one scale.
fn wizard(dpi: u32) {
    // Before COM makes a window, or the thread cannot change its desktop.
    let desk = desktop::Desktop::new(&format!("wizard{dpi}")).unwrap();
    let e = Env::new(&format!("wizard{dpi}"));
    let shots = scratch().join("shots");
    fs::create_dir_all(&shots).unwrap();
    let shot = |w: &desktop::Window, n: &str| {
        std::thread::sleep(Duration::from_millis(400)); // the buttons fade in
        w.capture(&shots.join(format!("{n}-{dpi}.png"))).unwrap();
    };
    let scale = format!("/TESTDPI={dpi}");
    let start = |exe: &Path| desk.run(exe, &e.args(&[&scale])).unwrap();

    // DLLs lying next to the setup program, as in a Downloads folder, are not used.
    let downloads = e.root.join("Downloads");
    fs::create_dir_all(&downloads).unwrap();
    let exe = downloads.join("Tidepull-Setup.exe");
    fs::copy(&setups()[0], &exe).unwrap();
    for d in [
        "uxtheme",
        "version",
        "dwmapi",
        "propsys",
        "cryptbase",
        "profapi",
        "textshaping",
        "comctl32",
        "windows.storage",
        "bcrypt",
        "userenv",
        "winmm",
        "apphelp",
        "wintypes",
        "coremessaging",
        "kernel.appcore",
        "ntmarta",
        "bcryptprimitives",
        "secur32",
        "sspicli",
    ] {
        // Debug builds import these two for nothing; setup-tools refuses to release such a build.
        if cfg!(debug_assertions) && ["userenv", "bcryptprimitives"].contains(&d) {
            continue;
        }
        let n = format!("{d}.dll");
        let _ = fs::copy(win::system_dir().join(&n), downloads.join(&n));
    }
    let p = start(&exe);
    let w = window("Tidepull Setup");
    heading(&w, "Install Tidepull 1.0.0");
    let inside = win::plain(&downloads).to_string_lossy().to_lowercase();
    for m in p
        .modules()
        .iter()
        .filter(|m| !m.ends_with("tidepull-setup.exe"))
    {
        assert!(!m.starts_with(&inside), "{m} was loaded");
    }
    shot(&w, "setup-1-start");
    // A dangerous folder brings a question box and stays on the page.
    let folder = w.text(100);
    w.set_text(100, "C:\\Windows\\Tidepull");
    w.press(1);
    std::thread::sleep(Duration::from_millis(300));
    let b = w.popup(Duration::from_secs(10)).expect("a message box");
    shot(&b, "setup-2-refused");
    b.close();
    w.set_text(100, &folder);
    w.press(1);
    heading(&w, "is installed");
    shot(&w, "setup-3-done");
    w.press(1);
    assert_eq!(p.wait(Duration::from_secs(60)), Some(0));
    assert!(
        e.log().contains("starting ") && e.log().contains("opening "),
        "{}",
        e.log()
    );

    // By keyboard: around the page with Tab, a box with Space, out with Esc.
    let (tab, space, esc) = (9, 32, 27);
    let p = start(&setups()[1]);
    let w = window("Tidepull Setup");
    assert_eq!([w.key(tab), w.key(tab), w.key(tab)], [2, 100, 103]);
    w.key(space);
    w.key(esc);
    assert_eq!(
        p.wait(Duration::from_secs(10)),
        Some(code::CANCELLED as u32)
    );

    // Updating while the app runs: a question, then waiting, then done.
    let a = desk
        .run(
            &e.dir.join(APP_EXE),
            &["fake-app".into(), "stubborn".into()],
        )
        .unwrap();
    std::thread::sleep(Duration::from_millis(700));
    let p = start(&setups()[1]);
    let w = window("Tidepull Setup");
    heading(&w, "Update Tidepull from 1.0.0 to 2.0.0");
    shot(&w, "update-1-start");
    w.press(1);
    std::thread::sleep(Duration::from_millis(300));
    let b = w.popup(Duration::from_secs(10)).expect("a question");
    shot(&b, "update-2-running");
    b.press(1);
    std::thread::sleep(Duration::from_millis(600));
    shot(&w, "update-3-waiting");
    w.press(2); // Cancel goes back to the first page
    let end = Instant::now() + Duration::from_secs(30);
    while !w.shown(100) || w.shown(131) {
        assert!(Instant::now() < end, "Cancel did not go back");
        std::thread::sleep(Duration::from_millis(50));
    }
    a.kill();
    a.wait(Duration::from_secs(5));
    w.press(1);
    heading(&w, "is installed");
    w.press(2);
    assert_eq!(p.wait(Duration::from_secs(60)), Some(0));
    assert!(
        !e.log().contains("starting "),
        "closing the window starts nothing"
    );

    // Uninstaller, first with a file that cannot be removed.
    fs::write(e.dir.join("notes.txt"), "mine").unwrap();
    fs::create_dir_all(e.places().data).unwrap();
    let lock = fs::OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(e.dir.join("extension/icons/a.png"))
        .unwrap();
    let first = start(&e.dir.join(UNINSTALL_EXE));
    assert_eq!(first.wait(Duration::from_secs(60)), Some(0));
    let w = window("Uninstall Tidepull");
    shot(&w, "remove-1-start");
    w.press(1);
    heading(&w, "could not be removed");
    shot(&w, "remove-2-failed");
    drop(lock);
    w.press(1);
    std::thread::sleep(Duration::from_millis(300));
    w.press(1);
    heading(&w, "has been removed");
    shot(&w, "remove-3-done");
    w.press(1);
    assert_eq!(e.result(), 0);
    assert!(e.dir.join("notes.txt").exists() && !e.dir.join(APP_EXE).exists());
}
#[test]
fn wizard_at_96_dpi() {
    wizard(96);
}
#[test]
fn wizard_at_192_dpi() {
    wizard(192);
}

#[test]
fn stamping_leaves_the_program_whole() {
    let exe = &setups()[0];
    let get = |k| resource::of_file(exe, k, &resource::Id::Number(1)).unwrap();
    let plain = resource::of_file(
        SETUP.as_ref(),
        resource::RT_MANIFEST,
        &resource::Id::Number(1),
    );
    assert_eq!(get(resource::RT_MANIFEST), plain.unwrap());
    assert!(get(resource::RT_GROUP_ICON).is_some() && get(resource::RT_VERSION).is_some());
}

/// With the real program instead of the stand-in:
/// `TIDEPULL_REAL_SETUP=…\Tidepull-Setup.exe cargo test -p dm-setup -- --ignored`
#[test]
#[ignore = "needs a finished setup program"]
fn the_real_app_is_asked_and_may_refuse() {
    // Before COM makes a window, or the thread cannot change its desktop.
    let desk = desktop::Desktop::new("real").unwrap();
    let e = Env::new("real");
    let setup = PathBuf::from(std::env::var_os("TIDEPULL_REAL_SETUP").unwrap());
    let silent = |more: &str| {
        let _ = fs::remove_file(e.root.join("log.txt"));
        let p = desk.run(&setup, &e.args(&["/S", more])).unwrap();
        p.wait(Duration::from_secs(60))
    };
    assert_eq!(silent("/WAIT=5"), Some(0), "{}", e.log());
    let v = resource::file_version(&e.dir.join(YTDLP));
    assert!(v.is_some_and(|v| v[0] >= 2026), "{v:?}");
    let app = |mock: &[&str]| {
        let data = e.root.join("app data");
        let mut a = vec!["--data-dir".to_owned(), data.to_string_lossy().into()];
        a.extend(["--no-shell", "--no-clipboard"].map(String::from));
        a.extend(mock.iter().map(|s| s.to_string()));
        let a = desk.run(&e.dir.join(APP_EXE), &a).unwrap();
        desktop::window(app::MAIN_CLASS, "", Duration::from_secs(60)).expect("the app's window");
        std::thread::sleep(Duration::from_secs(1));
        a
    };
    // Idle: it closes by itself, and properly.
    let a = app(&[]);
    assert_eq!(silent("/WAIT=20"), Some(0), "{}", e.log());
    assert_eq!(a.wait(Duration::ZERO), Some(0));
    // With downloads running it asks its user, and nothing happens without a Yes.
    let a = app(&["--mock"]);
    assert_eq!(
        silent("/WAIT=4"),
        Some(code::APP_RUNNING as u32),
        "{}",
        e.log()
    );
    assert_eq!(a.wait(Duration::ZERO), None, "it was closed without asking");
    let q = desktop::window("#32770", "Exit Tidepull", Duration::from_secs(5));
    q.expect("the app's question").press(6); // Yes
    assert_eq!(a.wait(Duration::from_secs(60)), Some(0));
    assert_eq!(silent("/WAIT=4"), Some(0), "{}", e.log());
    let un = desk
        .run(&e.dir.join(UNINSTALL_EXE), &e.args(&["/S"]))
        .unwrap();
    un.wait(Duration::from_secs(60));
    fs::remove_file(e.root.join("log.txt")).ok();
    assert!((0..200).any(|_| {
        std::thread::sleep(Duration::from_millis(100));
        !e.dir.exists()
    }));
    e.copy_is_gone();
}

// ---- Interrupted runs. `/TESTSTOP=n` ends the program after its n-th change. ----

const CHOICES: [&str; 3] = ["/NODESKTOP", "/AUTOSTART", "/BROWSERS=brave"];
impl Env {
    fn stopped(&self) -> bool {
        fs::remove_file(self.root.join("stopped")).is_ok()
    }
    /// True if the step existed and setup was cut off there.
    fn cut_setup(&self, version: usize, n: u32, more: &[&str]) -> bool {
        let stop = format!("/TESTSTOP={n}");
        let more: Vec<&str> = more.iter().copied().chain([&*stop]).collect();
        let r = self.setup(version, &more);
        assert_eq!(
            r,
            if self.stopped() { 99 } else { 0 },
            "{n}: {}",
            self.log()
        );
        r != 0
    }
    fn cut_uninstall(&self, n: u32) -> bool {
        let _ = fs::remove_file(self.root.join("log.txt"));
        let mut c = Command::new(self.dir.join(UNINSTALL_EXE));
        c.arg("/S").args(self.args(&[&format!("/TESTSTOP={n}")]));
        assert_eq!(c.status().unwrap().code(), Some(0));
        let end = Instant::now() + Duration::from_secs(60);
        loop {
            if self.stopped() {
                // The copy may still be ending, and holds the only-one lock until then.
                std::thread::sleep(Duration::from_millis(300));
                return true;
            }
            if self.log().contains("exit code ") {
                assert_eq!(self.result(), 0, "{n}: {}", self.log());
                return false;
            }
            assert!(Instant::now() < end, "{n}: {}", self.log());
            std::thread::sleep(Duration::from_millis(50));
        }
    }
    /// Without what may differ although nothing is wrong: the time inside a shortcut, and
    /// folders that are Windows' own in real life.
    fn settled(&self) -> State {
        let mut s = self.state();
        let temp = self.root.join("temp");
        s.0.retain(|k, _| !k.starts_with(&temp));
        for d in ["desktop", "start menu", "programs"] {
            s.0.remove(&self.root.join(d));
        }
        for (k, v) in s.0.iter_mut() {
            if k.extension().is_some_and(|e| e == "lnk") {
                *v = format!("{:?}", shell::shortcut_target(k)).into_bytes();
            }
        }
        s.1 = s.1.replace(": Some([])", ": None");
        s
    }
    fn whole(&self) -> bool {
        self.dir.join(UNINSTALL_EXE).exists() && install::Manifest::read(&self.dir).is_some()
    }
}
/// Tries every step, several at a time, until `f` says that there is no such step.
fn every_step(name: &str, f: impl Fn(&Env, u32) -> bool + Sync) {
    const AT_ONCE: u32 = 10;
    setups();
    std::thread::scope(|s| {
        for t in 1..=AT_ONCE {
            let f = &f;
            s.spawn(move || {
                let e = Env::new(&format!("{name}{t}"));
                let mut n = t;
                while f(&e, n) {
                    n += AT_ONCE;
                }
                assert!(n > 12, "only {n} steps");
            });
        }
    });
}

#[test]
fn a_cut_off_update_can_be_repaired_and_removed() {
    every_step("cutupd", |e, n| {
        let clean = e.settled();
        assert_eq!(e.setup(1, &CHOICES), 0, "{}", e.log());
        assert_eq!(e.setup(2, &[]), 0, "{}", e.log());
        let want = e.settled();

        assert_eq!(e.setup(1, &[]), 0, "{}", e.log());
        let cut = e.cut_setup(2, n, &[]);
        assert_eq!(e.setup(2, &[]), 0, "setup after step {n}: {}", e.log());
        same(&e.settled(), &want, &format!("setup after step {n}"));

        assert_eq!(e.setup(1, &[]), 0, "{}", e.log());
        e.cut_setup(2, n, &[]);
        assert!(e.whole(), "step {n} leaves no uninstaller");
        assert_eq!(e.uninstall(&[]), 0, "uninstall after step {n}: {}", e.log());
        same(&e.settled(), &clean, &format!("uninstall after step {n}"));
        cut
    });
}
#[test]
fn a_cut_off_first_installation_can_be_repaired_and_removed() {
    every_step("cutnew", |e, n| {
        let clean = e.settled();
        assert_eq!(e.setup(1, &CHOICES), 0, "{}", e.log());
        let want = e.settled();
        assert_eq!(e.uninstall(&[]), 0, "{}", e.log());

        // Once the folder is ours, setup knows what was chosen.
        let again = || match install::Manifest::read(&e.dir) {
            Some(_) => e.setup(1, &[]),
            None => e.setup(1, &CHOICES),
        };
        let cut = e.cut_setup(1, n, &CHOICES);
        assert_eq!(again(), 0, "setup after step {n}: {}", e.log());
        same(&e.settled(), &want, &format!("setup after step {n}"));
        assert_eq!(e.uninstall(&[]), 0, "{}", e.log());

        e.cut_setup(1, n, &CHOICES);
        if !e.whole() {
            assert_eq!(again(), 0, "setup after step {n}: {}", e.log());
        }
        assert_eq!(e.uninstall(&[]), 0, "uninstall after step {n}: {}", e.log());
        same(&e.settled(), &clean, &format!("uninstall after step {n}"));
        cut
    });
}
#[test]
fn a_cut_off_uninstall_can_be_finished_and_undone() {
    every_step("cutun", |e, n| {
        let clean = e.settled();
        assert_eq!(e.setup(1, &CHOICES), 0, "{}", e.log());
        let want = e.settled();
        let cut = e.cut_uninstall(n);
        // The uninstaller goes with the last few steps; from there on setup is the way.
        if e.dir.join(UNINSTALL_EXE).exists() {
            assert!(e.whole(), "step {n} leaves an uninstaller without its list");
            assert_eq!(e.uninstall(&[]), 0, "uninstall after step {n}: {}", e.log());
            same(&e.settled(), &clean, &format!("uninstall after step {n}"));
        }
        assert_eq!(e.setup(1, &CHOICES), 0, "{}", e.log());
        e.cut_uninstall(n);
        let r = match install::Manifest::read(&e.dir) {
            Some(_) => e.setup(1, &[]),
            None => e.setup(1, &CHOICES),
        };
        assert_eq!(r, 0, "setup after step {n}: {}", e.log());
        same(&e.settled(), &want, &format!("setup after step {n}"));
        assert_eq!(e.uninstall(&[]), 0, "{}", e.log());
        same(&e.settled(), &clean, "");
        cut
    });
}

// ---- Programs that run at the wrong moment ----

impl Env {
    /// Starts an update to version 2, runs `f` while it waits at `at`, and gives its result.
    fn setup_meanwhile<T>(&self, at: &str, more: &[&str], f: impl FnOnce() -> T) -> (i32, T) {
        let _ = fs::remove_file(self.root.join("log.txt"));
        let mut c = Command::new(&setups()[1]);
        c.arg("/S").args(self.args(more));
        let mut c = c.arg(format!("/TESTPAUSE={at}")).spawn().unwrap();
        let end = Instant::now() + Duration::from_secs(60);
        while !self.root.join("paused").exists() {
            assert!(Instant::now() < end, "never came to {at}: {}", self.log());
            std::thread::sleep(Duration::from_millis(20));
        }
        let t = f();
        fs::remove_file(self.root.join("paused")).unwrap();
        (c.wait().unwrap().code().unwrap(), t)
    }
}
#[test]
fn an_app_started_during_the_update() {
    let e = Env::new("race");
    assert_eq!(e.setup_here(1), 0, "{}", e.log());
    // Before its file is replaced: closed like any other, or everything is put back.
    let (mut before, settled) = (e.state(), e.settled());
    let args = ["fake-app", "stubborn"];
    let start = || e.run_installed(APP_EXE, &args);
    for at in ["staged", "swap", "swapped"] {
        let (r, mut a) = e.setup_meanwhile(at, &["/WAIT=2"], start);
        assert_eq!(r, code::APP_RUNNING as i32, "{at}: {}", e.log());
        assert!(!a.ended(), "the program was ended by force");
        assert!(e.log().contains("Everything was put back"), "{}", e.log());
        // Its own file, if it ran from the new version, has to wait until it ends.
        let mut now = e.state();
        now.0
            .retain(|k, _| !k.starts_with(e.dir.join(install::OLD)));
        same(&now, &before, at);
        let seen = e.setup(2, &["/WAIT=1"]);
        assert_eq!(
            seen,
            code::APP_RUNNING as i32,
            "it went unseen: {}",
            e.log()
        );
        drop(a);
        let (r, mut a) = e.setup_meanwhile(at, &[], || e.run_installed(APP_EXE, &args[..1]));
        assert_eq!(r, 0, "{at}: {}", e.log());
        assert!(a.ended(), "{at}: it still runs: {}", e.log());
        // It would be kept, being newer.
        fs::remove_file(e.dir.join(YTDLP)).unwrap();
        assert_eq!(e.setup_here(1), 0, "{}", e.log());
        same(&e.settled(), &settled, at);
        before = e.state();
    }
    // After: it is the new version, and later runs still see it.
    assert_eq!(e.setup_here(1), 0, "{}", e.log());
    let (r, mut a) = e.setup_meanwhile("app", &[], || e.run_installed(APP_EXE, &args[..1]));
    assert_eq!(r, 0, "{}", e.log());
    assert_eq!(e.setup(1, &["/WAIT=9"]), 0, "{}", e.log());
    assert!(a.ended(), "it went unseen: {}", e.log());
    // One that runs from the folder for replaced files is still Tidepull.
    let old = e.dir.join(install::OLD);
    fs::create_dir(&old).unwrap();
    fs::copy(e.dir.join(APP_EXE), old.join("7.exe")).unwrap();
    let c = Command::new(old.join("7.exe")).arg("fake-app").spawn();
    let mut a = Running(c.unwrap());
    std::thread::sleep(Duration::from_millis(700));
    assert_eq!(e.uninstall(&["/WAIT=9"]), 0, "{}", e.log());
    assert!(a.ended(), "it went unseen: {}", e.log());
    assert!(!e.dir.exists());
}
#[test]
fn hosts_of_several_versions_still_run() {
    let e = Env::new("hosts");
    assert_eq!(e.setup_here(1), 0, "{}", e.log());
    let mut all = vec![];
    for v in [2, 1, 2] {
        all.push(e.run_installed(HOST_EXE, &["sleep"]));
        assert_eq!(e.setup_here(v), 0, "{}", e.log());
    }
    all.push(e.run_installed(HOST_EXE, &["sleep"]));
    assert_eq!(e.uninstall(&[]), 0, "{}", e.log());
    assert!(!e.dir.exists(), "{}", e.log());
    assert!(all.iter_mut().all(|h| !h.ended()));
    drop(all);
    // What is left behind goes with the first update after those programs ended.
    assert_eq!(e.setup_here(1), 0, "{}", e.log());
    let one = e.run_installed(HOST_EXE, &["sleep"]);
    assert_eq!(e.setup_here(2), 0, "{}", e.log());
    let left = || {
        let d = fs::read_dir(&e.dir).unwrap().flatten();
        let d = d.filter(|f| f.file_name().to_string_lossy().starts_with(".tidepull"));
        d.count()
    };
    assert_eq!(left(), 1);
    drop(one);
    assert_eq!(e.setup_here(2), 0, "{}", e.log());
    assert_eq!(left(), 0);
}

// ---- What belongs to others ----

fn junction(at: &Path, to: &Path) {
    let mut c = Command::new("cmd");
    let o = c.args(["/c", "mklink", "/J"]).args([at, to]).output();
    assert!(o.unwrap().status.success());
}
#[test]
fn a_link_in_place_of_a_work_folder_leads_nowhere() {
    let e = Env::new("oldlink");
    assert_eq!(e.setup_here(1), 0, "{}", e.log());
    let victim = e.root.join("victim");
    fs::create_dir_all(&victim).unwrap();
    let exe = victim.join("other-program.exe");
    fs::copy(TOOLS, &exe).unwrap();
    fs::write(victim.join("doc.txt"), "x").unwrap();
    let mut other = Running(Command::new(&exe).arg("sleep").spawn().unwrap());
    std::thread::sleep(Duration::from_millis(500));
    for n in [install::OLD, install::NEW] {
        junction(&e.dir.join(n), &victim);
    }
    let whole = || exe.exists() && victim.join("doc.txt").exists();
    assert_eq!(e.setup_here(2), 0, "{}", e.log());
    assert!(whole(), "{}", e.log());
    assert_eq!(e.uninstall(&[]), 0, "{}", e.log());
    assert!(whole() && !other.ended(), "{}", e.log());
    assert!(!e.dir.join(APP_EXE).exists());
}
#[test]
fn old_copies_are_swept_and_nothing_else() {
    let e = Env::new("sweep");
    assert_eq!(e.setup_here(1), 0, "{}", e.log());
    let temp = e.places().temp;
    fs::create_dir_all(&temp).unwrap();
    let hour = std::time::SystemTime::now() - Duration::from_secs(3600);
    let put = |n: &str, from: Option<&str>, old: bool| {
        let at = temp.join(n);
        match from {
            Some(f) => _ = fs::copy(e.dir.join(f), &at).unwrap(),
            None => fs::write(&at, "not ours").unwrap(),
        }
        let f = fs::OpenOptions::new().write(true).open(&at).unwrap();
        f.set_modified(if old {
            hour
        } else {
            hour + Duration::from_secs(3600)
        })
        .unwrap();
        at
    };
    let un = Some(UNINSTALL_EXE);
    let gone = |tag: &str| {
        [
            put(&format!("tidepull-uninstall-12-{tag}.exe"), un, true),
            put(&format!("tidepull-old-{tag}.exe"), Some(HOST_EXE), true),
        ]
    };
    let one = gone("18a2");
    let kept = [
        put("tidepull-uninstall-13-18a2.exe", None, true),
        put("tidepull-uninstall-14-18a2.exe", un, false),
        put("tidepull-uninstall-x-18a2.exe", un, true),
        put("tidepull-uninstall-15-18a2.exe.bak", un, true),
        put("tidepull-uninstall--18a2.exe", un, true),
        put("tidepull-old-18g2.exe", un, true),
        put("tidepull-old-.exe", un, true),
        put("my-tidepull-old-18a2.exe", un, true),
        put("Tidepull-Setup.exe", un, true),
    ];
    fs::create_dir(temp.join("tidepull-old-18a3.exe")).unwrap();
    let busy = put("tidepull-old-18a4.exe", Some(HOST_EXE), true);
    let mut b = Running(Command::new(&busy).arg("sleep").spawn().unwrap());
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(e.setup_here(2), 0, "{}", e.log());
    assert!(one.iter().all(|f| !f.exists()), "{}", e.log());
    let two = gone("18a5");
    assert_eq!(e.uninstall(&[]), 0, "{}", e.log());
    assert!(two.iter().all(|f| !f.exists()), "{}", e.log());
    assert!(kept.iter().all(|f| f.exists()), "{}", e.log());
    assert!(temp.join("tidepull-old-18a3.exe").exists() && busy.exists() && !b.ended());
}
#[test]
fn a_shortcut_of_another_program_stays() {
    let e = Env::new("lnk");
    let p = e.places();
    let [desk, menu] = links(&p);
    for l in [&desk, &menu] {
        fs::create_dir_all(l.parent().unwrap()).unwrap();
    }
    shell::write_shortcut(&desk, Path::new(TOOLS), "other").unwrap();
    fs::create_dir(&menu).unwrap(); // whatever it is, it is not ours
    let before = fs::read(&desk).unwrap();
    let other = |l: &Path| l.with_file_name("Tidepull Download Manager.lnk");
    let ours = |l: &Path| shell::shortcut_target(l) == Some(e.dir.join(APP_EXE));
    for v in [1, 2] {
        assert_eq!(e.setup_here(v), 0, "{}", e.log());
        assert_eq!(fs::read(&desk).unwrap(), before);
        assert!(menu.is_dir());
        assert!(ours(&other(&desk)) && ours(&other(&menu)), "{}", e.log());
    }
    assert!(e.log().contains("belongs to something else"), "{}", e.log());
    // With both names taken there is no shortcut, and the log says so.
    shell::write_shortcut(&other(&desk), Path::new(TOOLS), "other").unwrap();
    let r = e.setup(
        1,
        &["/D=".to_owned() + e.dir.to_str().unwrap()]
            .each_ref()
            .map(|s| &**s),
    );
    assert_eq!(r, 0, "{}", e.log());
    assert_eq!(e.uninstall(&[]), 0, "{}", e.log());
    assert_eq!(fs::read(&desk).unwrap(), before);
    assert!(menu.is_dir() && other(&desk).exists() && !other(&menu).exists());
    assert_eq!(e.setup_here(1), 0, "{}", e.log());
    assert!(e.log().contains("no shortcut"), "{}", e.log());
    assert!(!ours(&other(&desk)) && ours(&other(&menu)));
}

// ---- yt-dlp ----

#[test]
fn the_video_tool_is_never_set_back() {
    let e = Env::new("video");
    let at = e.dir.join(YTDLP);
    let version = || resource::file_version(&at);
    assert_eq!(e.setup_here(1), 0, "{}", e.log());
    assert_eq!(version(), Some([2026, 1, 10, 0]));
    assert!(e.dir.join("tools/yt-dlp-licence.txt").exists());
    assert_eq!(e.setup_here(2), 0, "{}", e.log());
    assert_eq!(version(), Some([2026, 12, 2, 0]));
    // It has updated itself.
    video_tool(&at, "2026.12.12");
    let new = fs::read(&at).unwrap();
    for v in [2, 1] {
        assert_eq!(e.setup_here(v), 0, "{}", e.log());
        assert!(fs::read(&at).unwrap() == new, "{}", e.log());
        assert!(e.log().contains("newer"), "{}", e.log());
    }
    // An older or a broken one is replaced.
    video_tool(&at, "2025.12.31");
    assert_eq!(e.setup_here(1), 0, "{}", e.log());
    assert_eq!(version(), Some([2026, 1, 10, 0]));
    fs::write(&at, "half a file").unwrap();
    assert_eq!(e.setup_here(1), 0, "{}", e.log());
    assert_eq!(version(), Some([2026, 1, 10, 0]));

    // Uninstalling takes the updated one and what its update leaves, nothing else.
    let tools = at.parent().unwrap();
    video_tool(&at, "2027.1.1");
    for n in [
        "yt-dlp.exe.old",
        "yt-dlp.exe.new",
        "yt-dlp.exe.bak",
        "ffmpeg.exe",
    ] {
        fs::write(tools.join(n), "x").unwrap();
    }
    assert_eq!(e.uninstall(&[]), 0, "{}", e.log());
    let left = fs::read_dir(tools)
        .unwrap()
        .flatten()
        .map(|f| f.file_name());
    let mut left: Vec<_> = left.collect();
    left.sort();
    assert_eq!(left, ["ffmpeg.exe", "yt-dlp.exe.bak"]);
}
#[test]
fn a_running_video_tool_counts_as_the_app() {
    let e = Env::new("videorun");
    assert_eq!(e.setup_here(1), 0, "{}", e.log());
    let before = e.state();
    let run = || e.run_installed(YTDLP, &["sleep"]);
    let mut t = run();
    let refused = code::APP_RUNNING as i32;
    assert_eq!(e.setup(2, &["/WAIT=1"]), refused, "{}", e.log());
    assert_eq!(e.uninstall(&["/WAIT=1"]), refused, "{}", e.log());
    assert!(!t.ended());
    drop(t);
    // Started while setup was at work.
    let (r, mut t) = e.setup_meanwhile("staged", &["/WAIT=1"], run);
    assert_eq!(r, refused, "{}", e.log());
    assert!(!t.ended());
    drop(t);
    e.copy_is_gone();
    let mut now = e.state();
    now.0.remove(&e.root.join("temp"));
    same(&now, &before, "");
    // While it updates itself, the running one has another name.
    let t = run();
    let at = e.dir.join(YTDLP);
    fs::rename(&at, at.with_extension("exe.old")).unwrap();
    fs::copy(TOOLS, &at).unwrap();
    assert_eq!(e.setup(2, &["/WAIT=1"]), refused, "{}", e.log());
    drop(t);
    assert_eq!(e.setup(2, &[]), 0, "{}", e.log());
    assert_eq!(e.uninstall(&[]), 0, "{}", e.log());
    assert!(!e.dir.exists());
}
