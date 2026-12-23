//! Runs a program together with everything it starts, and ends all of it for certain.
//!
//! The program is born inside a job object that dies with its last handle, so the tree also
//! ends when Tidepull is killed. It inherits three pipes, a short environment and no window.
use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::Path;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{sync_channel, Receiver};
use std::sync::Arc;
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{
    SetHandleInformation, HANDLE, HANDLE_FLAG_INHERIT, WAIT_OBJECT_0,
};
use windows_sys::Win32::System::JobObjects::*;
use windows_sys::Win32::System::Pipes::{CreatePipe, PeekNamedPipe};
use windows_sys::Win32::System::Threading::*;

/// For the whole tree. A page without an end would otherwise fill the memory of the PC; YouTube
/// with its scripts and films in 4K need a fraction of it.
const MEMORY: usize = 2 << 30;
const PIPE: u32 = 256 * 1024;
const POLL: Duration = Duration::from_millis(10);

/// Handles on a running tree. Dropping it ends the tree.
pub struct Tree {
    job: OwnedHandle,
    process: OwnedHandle,
}

fn check(ok: i32) -> io::Result<()> {
    match ok {
        0 => Err(io::Error::last_os_error()),
        _ => Ok(()),
    }
}

fn raw(h: &impl AsRawHandle) -> HANDLE {
    h.as_raw_handle() as HANDLE
}

fn wide(s: &OsStr) -> io::Result<Vec<u16>> {
    let mut v: Vec<u16> = s.encode_wide().collect();
    if v.contains(&0) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    v.push(0);
    Ok(v)
}

/// Appends one argument the way the C runtime splits a command line.
fn push_arg(out: &mut Vec<u16>, arg: &OsStr) -> io::Result<()> {
    const QUOTE: u16 = b'"' as u16;
    const SLASH: u16 = b'\\' as u16;
    if !out.is_empty() {
        out.push(b' ' as u16);
    }
    let plain = |c: u16| c != 0 && c != QUOTE && c != b' ' as u16 && c != b'\t' as u16;
    if !arg.is_empty() && arg.encode_wide().all(plain) {
        out.extend(arg.encode_wide());
        return Ok(());
    }
    out.push(QUOTE);
    let mut slashes = 0;
    for c in arg.encode_wide() {
        match c {
            0 => return Err(io::ErrorKind::InvalidInput.into()),
            SLASH => slashes += 1,
            QUOTE => {
                // These backslashes would otherwise escape each other or the quote.
                out.extend(std::iter::repeat_n(SLASH, slashes + 1));
                slashes = 0;
            }
            _ => slashes = 0,
        }
        out.push(c);
    }
    out.extend(std::iter::repeat_n(SLASH, slashes));
    out.push(QUOTE);
    Ok(())
}

fn env_block(env: &BTreeMap<&str, OsString>) -> io::Result<Vec<u16>> {
    let mut out = Vec::new();
    for (k, v) in env {
        let mut line = OsString::from(k);
        line.push("=");
        line.push(v);
        out.extend(wide(&line)?);
    }
    out.push(0);
    Ok(out)
}

/// (read end, write end), neither inheritable.
fn pipe() -> io::Result<(OwnedHandle, OwnedHandle)> {
    let (mut r, mut w): (HANDLE, HANDLE) = (null_mut(), null_mut());
    // SAFETY: on success both are new handles that nobody else owns.
    unsafe {
        check(CreatePipe(&mut r, &mut w, null(), PIPE))?;
        Ok((
            OwnedHandle::from_raw_handle(r as _),
            OwnedHandle::from_raw_handle(w as _),
        ))
    }
}

fn job() -> io::Result<OwnedHandle> {
    // SAFETY: plain calls; the structure is integers, so all-zero is valid.
    unsafe {
        let j = CreateJobObjectW(null(), null());
        if j.is_null() {
            return Err(io::Error::last_os_error());
        }
        let j = OwnedHandle::from_raw_handle(j as _);
        let mut l: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
        l.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
            | JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION
            | JOB_OBJECT_LIMIT_JOB_MEMORY;
        l.JobMemoryLimit = MEMORY;
        check(SetInformationJobObject(
            raw(&j),
            JobObjectExtendedLimitInformation,
            (&raw const l).cast(),
            size_of_val(&l) as u32,
        ))?;
        Ok(j)
    }
}

/// The attribute list of STARTUPINFOEXW. The values it points to must outlive it.
struct Attributes(Vec<usize>);
impl Attributes {
    fn new(count: u32) -> io::Result<Self> {
        let mut size = 0;
        // SAFETY: the first call only asks for the size; the buffer is large enough and aligned.
        unsafe {
            InitializeProcThreadAttributeList(null_mut(), count, 0, &mut size);
            let mut a = vec![0usize; size.div_ceil(size_of::<usize>()).max(1)];
            check(InitializeProcThreadAttributeList(
                a.as_mut_ptr().cast(),
                count,
                0,
                &mut size,
            ))?;
            Ok(Attributes(a))
        }
    }
    fn ptr(&mut self) -> LPPROC_THREAD_ATTRIBUTE_LIST {
        self.0.as_mut_ptr().cast()
    }
    fn set(&mut self, what: u32, handles: &[HANDLE]) -> io::Result<()> {
        // SAFETY: the list is initialised and the caller keeps `handles` alive.
        check(unsafe {
            UpdateProcThreadAttribute(
                self.ptr(),
                0,
                what as usize,
                handles.as_ptr().cast(),
                size_of_val(handles),
                null_mut(),
                null(),
            )
        })
    }
}
impl Drop for Attributes {
    fn drop(&mut self) {
        // SAFETY: initialised in `new`.
        unsafe { DeleteProcThreadAttributeList(self.ptr()) }
    }
}

/// Starts `exe` in `dir`, gives it `input` on stdin and returns its stdout and stderr.
pub fn spawn(
    exe: &Path,
    args: &[OsString],
    dir: &Path,
    env: &BTreeMap<&str, OsString>,
    input: Vec<u8>,
) -> io::Result<(Tree, File, File)> {
    let mut line = Vec::new();
    push_arg(&mut line, exe.as_os_str())?;
    for a in args {
        push_arg(&mut line, a)?;
    }
    line.push(0);
    let (exe, dir, env) = (
        wide(exe.as_os_str())?,
        wide(dir.as_os_str())?,
        env_block(env)?,
    );
    let job = job()?;
    let (in_r, in_w) = pipe()?;
    let (out_r, out_w) = pipe()?;
    let (err_r, err_w) = pipe()?;
    let theirs = [raw(&in_r), raw(&out_w), raw(&err_w)];
    let jobs = [raw(&job)];
    for h in theirs {
        // SAFETY: the handle is open.
        check(unsafe { SetHandleInformation(h, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT) })?;
    }
    let mut list = Attributes::new(2)?;
    list.set(PROC_THREAD_ATTRIBUTE_JOB_LIST, &jobs)?;
    // Only these, even if other handles in this program are inheritable.
    list.set(PROC_THREAD_ATTRIBUTE_HANDLE_LIST, &theirs)?;
    // SAFETY: every pointer is to a live, NUL-terminated or correctly sized buffer.
    let process = unsafe {
        let mut si: STARTUPINFOEXW = std::mem::zeroed();
        si.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
        si.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
        si.StartupInfo.hStdInput = theirs[0];
        si.StartupInfo.hStdOutput = theirs[1];
        si.StartupInfo.hStdError = theirs[2];
        si.lpAttributeList = list.ptr();
        let mut pi: PROCESS_INFORMATION = std::mem::zeroed();
        check(CreateProcessW(
            exe.as_ptr(),
            line.as_mut_ptr(),
            null(),
            null(),
            1,
            CREATE_NO_WINDOW | CREATE_UNICODE_ENVIRONMENT | EXTENDED_STARTUPINFO_PRESENT,
            env.as_ptr().cast(),
            dir.as_ptr(),
            (&raw const si).cast(),
            &mut pi,
        ))?;
        drop(OwnedHandle::from_raw_handle(pi.hThread as _));
        OwnedHandle::from_raw_handle(pi.hProcess as _)
    };
    let tree = Tree { job, process };
    // Our copies must go, or the pipes would never report their end.
    drop((in_r, out_w, err_w));
    let mut stdin = File::from(in_w);
    std::thread::Builder::new()
        .name("video-input".into())
        .spawn(move || {
            // Fails when the program ends without reading everything; nothing is lost then.
            let _ = stdin.write_all(&input);
        })?;
    Ok((tree, File::from(out_r), File::from(err_r)))
}

impl Tree {
    /// The exit code of the first process, once it has ended.
    pub fn exit_code(&self) -> Option<u32> {
        // SAFETY: the handle is open.
        unsafe {
            if WaitForSingleObject(raw(&self.process), 0) != WAIT_OBJECT_0 {
                return None;
            }
            let mut code = 0;
            check(GetExitCodeProcess(raw(&self.process), &mut code)).ok()?;
            Some(code)
        }
    }

    /// Processes of the tree that still exist.
    pub fn alive(&self) -> u32 {
        // SAFETY: the structure is integers and has the size we say.
        unsafe {
            let mut i: JOBOBJECT_BASIC_ACCOUNTING_INFORMATION = std::mem::zeroed();
            let ok = QueryInformationJobObject(
                raw(&self.job),
                JobObjectBasicAccountingInformation,
                (&raw mut i).cast(),
                size_of_val(&i) as u32,
                null_mut(),
            );
            match ok {
                0 => u32::MAX,
                _ => i.ActiveProcesses,
            }
        }
    }

    /// Did the tree want more memory than it may have?
    pub fn memory_spent(&self) -> bool {
        // SAFETY: the structure is integers and has the size we say.
        unsafe {
            let mut l: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
            let ok = QueryInformationJobObject(
                raw(&self.job),
                JobObjectExtendedLimitInformation,
                (&raw mut l).cast(),
                size_of_val(&l) as u32,
                null_mut(),
            );
            ok != 0 && l.PeakJobMemoryUsed > MEMORY / 4 * 3
        }
    }

    /// Waits for the end of all processes. `false` if some are left.
    pub fn wait_gone(&self, limit: Duration) -> bool {
        let t0 = Instant::now();
        while self.alive() != 0 {
            if t0.elapsed() > limit {
                return false;
            }
            std::thread::sleep(POLL);
        }
        true
    }

    /// Ends every process of the tree and waits until they are gone.
    pub fn kill(&self) -> bool {
        // SAFETY: the handle is open.
        unsafe { TerminateJobObject(raw(&self.job), 1) };
        self.wait_gone(Duration::from_secs(8))
    }
}

impl Drop for Tree {
    fn drop(&mut self) {
        self.kill();
    }
}

/// One pipe. Its end does not depend on other programs: one that this program starts at the
/// wrong moment can inherit the writing side and keep it open for as long as it runs.
struct Source {
    pipe: File,
    /// The tree is gone, so what is in the pipe now is all.
    over: Arc<AtomicBool>,
}
impl Read for Source {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        loop {
            let over = self.over.load(Ordering::Acquire);
            let mut n = 0;
            // SAFETY: the handle is open; the optional outputs may be null.
            let ok = unsafe {
                PeekNamedPipe(
                    raw(&self.pipe),
                    null_mut(),
                    0,
                    null_mut(),
                    &mut n,
                    null_mut(),
                )
            };
            match (ok, n) {
                (0, _) => return Ok(0),
                (_, 0) if over => return Ok(0),
                (_, 0) => std::thread::sleep(POLL),
                _ => return self.pipe.read(buf),
            }
        }
    }
}

/// A thread that reads one pipe to its end.
pub struct Reader<T> {
    result: Receiver<T>,
    over: Arc<AtomicBool>,
}
impl<T: Send + 'static> Reader<T> {
    fn start(pipe: File, f: impl FnOnce(Source) -> T + Send + 'static) -> io::Result<Self> {
        let (tx, result) = sync_channel(1);
        let over = Arc::new(AtomicBool::new(false));
        let source = Source {
            pipe,
            over: over.clone(),
        };
        std::thread::Builder::new()
            .name("video-output".into())
            .spawn(move || {
                let _ = tx.send(f(source));
            })?;
        Ok(Reader { result, over })
    }
    /// Only for use after the tree is gone.
    pub fn finish(self) -> Option<T> {
        self.over.store(true, Ordering::Release);
        self.result.recv_timeout(Duration::from_secs(10)).ok()
    }
}
impl<T> Drop for Reader<T> {
    fn drop(&mut self) {
        self.over.store(true, Ordering::Release);
    }
}

/// Everything up to `cap` bytes; `None` if there is more.
pub fn read_all(f: File, cap: usize) -> io::Result<Reader<Option<Vec<u8>>>> {
    Reader::start(f, move |f| {
        let mut v = Vec::new();
        let _ = f.take(cap as u64 + 1).read_to_end(&mut v);
        // Dropping the pipe here makes a program that goes on writing fail.
        (v.len() <= cap).then_some(v)
    })
}

/// Calls `on` for each line, of which at most `max` bytes are kept.
pub fn read_lines(
    f: File,
    max: usize,
    mut on: impl FnMut(&str) + Send + 'static,
) -> io::Result<Reader<()>> {
    Reader::start(f, move |mut f| {
        let mut buf = vec![0u8; 16 * 1024];
        let mut line = Vec::new();
        let mut give = |line: &mut Vec<u8>| {
            let s = String::from_utf8_lossy(line);
            let s = s.trim_end_matches('\r');
            if !s.is_empty() {
                on(s);
            }
            line.clear();
        };
        while let Ok(n @ 1..) = f.read(&mut buf) {
            for part in buf[..n].split_inclusive(|b| *b == b'\n') {
                let text = part.strip_suffix(b"\n").unwrap_or(part);
                let room = max.saturating_sub(line.len());
                line.extend_from_slice(&text[..text.len().min(room)]);
                if text.len() < part.len() {
                    give(&mut line);
                }
            }
        }
        give(&mut line);
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::util::testutil::TempDir;

    fn system(name: &str) -> std::path::PathBuf {
        let root = std::env::var_os("SystemRoot").unwrap();
        Path::new(&root).join("System32").join(name)
    }
    fn env() -> BTreeMap<&'static str, OsString> {
        let root = std::env::var_os("SystemRoot").unwrap();
        BTreeMap::from([("SystemRoot", root), ("TIDE", "pull é".into())])
    }
    fn cmd(line: &str) -> (Tree, File, File) {
        let args = ["/d", "/c", line].map(OsString::from);
        let dir = std::env::temp_dir();
        spawn(&system("cmd.exe"), &args, &dir, &env(), vec![]).unwrap()
    }

    #[test]
    fn output_code_and_environment() {
        let (t, out, err) = cmd("set & exit 7");
        assert!(t.wait_gone(Duration::from_secs(20)));
        assert_eq!(t.exit_code(), Some(7));
        let out = read_all(out, 100_000).unwrap().finish().unwrap().unwrap();
        let out = String::from_utf8_lossy(&out).to_uppercase();
        assert!(out.contains("TIDE=PULL"), "{out}");
        // Nothing of ours leaks in.
        assert!(!out.contains("CARGO"), "{out}");
        assert!(read_all(err, 10).unwrap().finish().unwrap().is_some());
    }

    #[test]
    fn the_whole_tree_ends() {
        let ping = system("PING.EXE");
        let line = format!("{} -n 60 127.0.0.1", ping.display());
        let (t, out, _err) = cmd(&line);
        let t0 = Instant::now();
        while t.alive() < 2 {
            assert!(t0.elapsed() < Duration::from_secs(20), "no second process");
            std::thread::sleep(POLL);
        }
        assert_eq!(t.exit_code(), None);
        assert!(t.kill());
        assert_eq!(t.alive(), 0);
        // The pipe ends only when the last process that has it is gone.
        assert!(read_all(out, 1 << 20).unwrap().finish().is_some());
        assert!(t0.elapsed() < Duration::from_secs(30));
    }

    #[test]
    fn memory_has_an_end() {
        let shell = r"System32\WindowsPowerShell\v1.0\powershell.exe";
        let root = std::env::var_os("SystemRoot").unwrap();
        let env = BTreeMap::from([("SystemRoot", root.clone())]);
        let run = |mb: u32| {
            let ask = format!(
                "$ErrorActionPreference='Stop';$a=@();1..{}|%{{$a+=,(New-Object byte[] 100MB)}};'had it'",
                mb / 100
            );
            let args = ["-NoProfile", "-NonInteractive", "-Command", &ask].map(OsString::from);
            let exe = Path::new(&root).join(shell);
            let (t, out, _e) = spawn(&exe, &args, &std::env::temp_dir(), &env, vec![]).unwrap();
            let out = read_all(out, 5_000).unwrap();
            t.wait_gone(Duration::from_secs(40));
            t.kill();
            let out = out.finish().flatten().unwrap();
            let had = String::from_utf8_lossy(&out).contains("had it");
            assert_eq!(t.memory_spent(), !had);
            had
        };
        assert!(run(1000));
        assert!(!run(3000));
    }

    /// Somebody else holds the writing side for much longer than the tree lives.
    #[test]
    fn a_pipe_that_stays_open() {
        let (r, w) = pipe().unwrap();
        let mut held = File::from(w);
        held.write_all(b"all of it").unwrap();
        let t0 = Instant::now();
        let v = read_all(File::from(r), 100).unwrap().finish();
        assert_eq!(v.unwrap().unwrap(), b"all of it");
        assert!(t0.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn capped_output() {
        let (t, out, _err) = cmd("for /l %i in (1,1,100000) do @echo 0123456789");
        let r = read_all(out, 5_000).unwrap();
        std::thread::sleep(Duration::from_millis(500));
        assert!(t.kill());
        assert_eq!(r.finish(), Some(None));
        let (t, out, _err) = cmd("echo 0123456789&echo ab");
        let (tx, rx) = std::sync::mpsc::channel();
        let r = read_lines(out, 4, move |l| tx.send(l.to_string()).unwrap()).unwrap();
        assert!(t.wait_gone(Duration::from_secs(20)));
        r.finish().unwrap();
        assert_eq!(rx.try_iter().collect::<Vec<_>>(), ["0123", "ab"]);
    }

    #[test]
    fn input_arrives_and_may_be_ignored() {
        let d = TempDir::new();
        let args = ["x"].map(OsString::from);
        let big = vec![b'x'; 2 << 20];
        let (t, out, _err) = spawn(&system("findstr.exe"), &args, d.path(), &env(), big).unwrap();
        let _r = read_all(out, 100).unwrap();
        assert!(t.kill() || t.alive() == 0);
        let r = spawn(&d.path().join("none.exe"), &[], d.path(), &env(), vec![]);
        assert_eq!(r.err().unwrap().kind(), io::ErrorKind::NotFound);
    }

    #[test]
    fn arguments_are_quoted() {
        let q = |s: &str| {
            let mut v = vec![];
            push_arg(&mut v, OsStr::new(s)).unwrap();
            String::from_utf16(&v).unwrap()
        };
        assert_eq!(q(r"C:\a b\"), r#""C:\a b\\""#);
        assert_eq!(q(r#"a"b\"c"#), r#""a\"b\\\"c""#);
        assert_eq!(q(r"C:\a\"), r"C:\a\");
        assert_eq!(q(""), r#""""#);
        assert!(push_arg(&mut vec![], OsStr::new("a\0b")).is_err());
    }
}
