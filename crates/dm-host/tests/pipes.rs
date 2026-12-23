//! The real program over real pipes, in a folder without Tidepull.exe.
use std::io::{Read, Write};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

fn start() -> Child {
    Command::new(env!("CARGO_BIN_EXE_tidepull-host"))
        // Browsers pass who is asking and a window; neither may matter.
        .args([
            "chrome-extension://clpjlmjhljigfionkipgjlipjngpiggg/",
            "--parent-window=0",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap()
}
fn frame(s: &str) -> Vec<u8> {
    let mut v = (s.len() as u32).to_ne_bytes().to_vec();
    v.extend(s.as_bytes());
    v
}
fn reply(c: &mut Child) -> String {
    let o = c.stdout.as_mut().unwrap();
    let mut n = [0; 4];
    o.read_exact(&mut n).unwrap();
    let mut b = vec![0; u32::from_ne_bytes(n) as usize];
    o.read_exact(&mut b).unwrap();
    String::from_utf8(b).unwrap()
}
/// Closes the pipe: the program ends by itself and has said nothing else.
fn finish(mut c: Child) {
    drop(c.stdin.take());
    let t0 = Instant::now();
    while c.try_wait().unwrap().is_none() {
        assert!(t0.elapsed() < Duration::from_secs(5), "still running");
        std::thread::sleep(Duration::from_millis(10));
    }
    let mut rest = vec![];
    c.stdout.unwrap().read_to_end(&mut rest).unwrap();
    c.stderr.unwrap().read_to_end(&mut rest).unwrap();
    assert!(rest.is_empty());
}

#[test]
fn slow_and_nonsense_input() {
    let mut c = start();
    for b in frame(r#"{"v":1,"type":"add","items":[]}"#) {
        c.stdin.as_mut().unwrap().write_all(&[b]).unwrap();
    }
    assert!(reply(&mut c).contains("bad_request"));
    // Also a message as long as is allowed, and one byte more.
    for n in [1 << 20, (1 << 20) + 1] {
        let long = frame(&" ".repeat(n));
        c.stdin.as_mut().unwrap().write_all(&long).unwrap();
        assert!(reply(&mut c).contains("bad_request"));
    }
    finish(c);
}
#[test]
fn ends_with_the_pipe() {
    finish(start());
    let mut c = start();
    // In the middle of a message.
    let half = &frame(r#"{"v":1,"type":"ping"}"#)[..9];
    c.stdin.as_mut().unwrap().write_all(half).unwrap();
    finish(c);
}
