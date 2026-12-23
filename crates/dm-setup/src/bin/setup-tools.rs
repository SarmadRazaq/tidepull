//! Release helper, used by scripts/build-release.sh. Never shipped.
use dm_setup::resource::*;
use dm_setup::{app, desktop, payload, pe, win};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

const HELP: &str = "\
stamp <exe> <icon.ico> <version> <description> <file name>
    put the icon and version information into a program
check <exe> <version> [imports]
    manifest, icon and version are there; with `imports`, no DLL can be planted next to it
pack <setup stub> <folder> <version> <out.exe>
    put all files of a folder into a copy of the setup program
try <tidepull.exe> <scratch folder>
    start the app on a hidden desktop with an empty data folder and close it again
sums <out.txt> <file>...
    write SHA-256 sums";

type Out = Result<(), String>;

fn main() -> ExitCode {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let v: Vec<&str> = a.iter().map(String::as_str).collect();
    let r = match v[..] {
        ["stamp", exe, ico, version, about, name] => {
            stamp(exe.as_ref(), ico.as_ref(), version, about, name)
        }
        ["check", exe, version] => check(exe.as_ref(), version, false),
        ["check", exe, version, "imports"] => check(exe.as_ref(), version, true),
        ["pack", stub, dir, version, out] => {
            pack(stub.as_ref(), dir.as_ref(), version, out.as_ref())
        }
        ["try", exe, dir] => try_app(exe.as_ref(), dir.as_ref()),
        ["sums", out, ref files @ ..] => sums(out.as_ref(), files),
        // What the tests install in place of the app and the browser host.
        ["fake-app"] => fake_app(true),
        ["fake-app", "stubborn"] => fake_app(false),
        ["sleep"] => {
            std::thread::sleep(Duration::from_secs(900));
            Ok(())
        }
        _ => Err(HELP.into()),
    };
    match r {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}
fn read(p: &Path) -> Result<Vec<u8>, String> {
    std::fs::read(p).map_err(|e| format!("{}: {e}", p.display()))
}
fn stamp(exe: &Path, ico: &Path, version: &str, about: &str, name: &str) -> Out {
    let mut r = icon_resources(&read(ico)?).ok_or("not an .ico file")?;
    let info = version_info(version, about, name);
    r.push((RT_VERSION, Id::Number(1), info));
    update(exe, &r).map_err(|e| format!("{}: {e}", exe.display()))
}
fn check(exe: &Path, version: &str, imports: bool) -> Out {
    let get = |kind| {
        let r = of_file(exe, kind, &Id::Number(1));
        let r = r.map_err(|e| format!("{}: {e}", exe.display()))?;
        r.ok_or(format!(
            "{}: resource type {kind} is missing",
            exe.display()
        ))
    };
    let m = String::from_utf8_lossy(&get(RT_MANIFEST)?).to_lowercase();
    for need in [
        "PerMonitorV2",
        "Microsoft.Windows.Common-Controls",
        "asInvoker",
    ] {
        if !m.contains(&need.to_lowercase()) {
            return Err(format!("{}: the manifest lacks {need}", exe.display()));
        }
    }
    get(RT_GROUP_ICON)?;
    let v: Vec<u8> = version.encode_utf16().flat_map(u16::to_le_bytes).collect();
    if !get(RT_VERSION)?.windows(v.len()).any(|w| w == v) {
        return Err(format!("{}: not version {version}", exe.display()));
    }
    if imports {
        let all = pe::imports(&read(exe)?).ok_or("not a 64-bit program")?;
        let bad: Vec<_> = all.iter().filter(|d| !pe::is_safe(d)).collect();
        if all.is_empty() || !bad.is_empty() {
            return Err(format!("{} could be given a false {bad:?}", exe.display()));
        }
    }
    Ok(())
}
fn pack(stub: &Path, dir: &Path, version: &str, out: &Path) -> Out {
    fn walk(d: &Path, at: &str, v: &mut Vec<(String, Vec<u8>)>) -> Out {
        let bad = |e: std::io::Error| format!("{}: {e}", d.display());
        let mut all: Vec<_> = std::fs::read_dir(d).map_err(bad)?.flatten().collect();
        all.sort_by_key(|e| e.file_name());
        for e in all {
            let name = e.file_name().into_string();
            let rel = format!("{at}{}", name.map_err(|_| "a file name is not valid")?);
            let m = std::fs::symlink_metadata(e.path()).map_err(bad)?;
            if win::is_link(&m) {
                return Err(format!("{rel} is a link"));
            }
            match m.is_dir() {
                true => walk(&e.path(), &format!("{rel}\\"), v)?,
                false => v.push((rel, read(&e.path())?)),
            }
        }
        Ok(())
    }
    let mut files = vec![];
    walk(dir, "", &mut files)?;
    let b = payload::pack(version, &files);
    // Setup itself decides what is acceptable.
    payload::unpack(&b).map_err(|_| "the folder lacks a needed file or has a bad name")?;
    std::fs::copy(stub, out).map_err(|e| format!("{}: {e}", out.display()))?;
    let r = [(RT_RCDATA, Id::text(payload::NAME), b)];
    update(out, &r).map_err(|e| format!("{}: {e}", out.display()))?;
    println!("packed {} files", files.len());
    Ok(())
}
fn try_app(exe: &Path, dir: &Path) -> Out {
    let exe = std::path::absolute(exe).map_err(|e| e.to_string())?;
    let d = desktop::Desktop::new("try").map_err(|e| e.to_string())?;
    let data: PathBuf = std::path::absolute(dir).map_err(|e| e.to_string())?;
    let args = [
        "--data-dir",
        &data.to_string_lossy(),
        "--no-shell",
        "--no-clipboard",
    ];
    let child = d
        .run(&exe, &args.map(String::from))
        .map_err(|e| e.to_string())?;
    let shown = desktop::window(app::MAIN_CLASS, "", Duration::from_secs(20)).is_some();
    let code = shown.then(|| {
        app::ask(child.pid);
        child.wait(Duration::from_secs(20))
    });
    match code.flatten() {
        Some(0) => Ok(()),
        r => {
            child.kill();
            Err(format!("{}: shown {shown}, ended {r:?}", exe.display()))
        }
    }
}
fn sums(out: &Path, files: &[&str]) -> Out {
    let mut t = String::new();
    for f in files {
        let name = Path::new(f).file_name().ok_or("not a file")?;
        let sum = payload::sha256(&read(f.as_ref())?);
        t += &format!("{sum}  {}\n", name.to_string_lossy());
    }
    std::fs::write(out, t).map_err(|e| format!("{}: {e}", out.display()))
}

/// Has the windows of the app and leaves on File > Exit, or does not.
fn fake_app(polite: bool) -> Out {
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::Foundation::*;
    use windows_sys::Win32::UI::WindowsAndMessaging::*;
    unsafe extern "system" fn proc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
        if m == WM_COMMAND && w & 0xffff == app::CMD_EXIT {
            PostQuitMessage(0);
        }
        DefWindowProcW(h, m, w, l)
    }
    for (class, style) in [
        (app::HIDDEN_CLASS, WS_POPUP),
        (app::MAIN_CLASS, WS_OVERLAPPED),
    ] {
        let name = win::wide(class);
        unsafe {
            let mut c: WNDCLASSW = std::mem::zeroed();
            c.lpfnWndProc = Some(proc);
            c.lpszClassName = name.as_ptr();
            RegisterClassW(&c);
            let (n, z) = (name.as_ptr(), null_mut());
            CreateWindowExW(0, n, n, style, 0, 0, 9, 9, z, z, z, null());
        }
    }
    unsafe {
        let mut m: MSG = std::mem::zeroed();
        while GetMessageW(&mut m, null_mut(), 0, 0) > 0 || !polite {
            DispatchMessageW(&m);
        }
    }
    // The real one needs a moment to save its state.
    std::thread::sleep(Duration::from_millis(700));
    Ok(())
}
