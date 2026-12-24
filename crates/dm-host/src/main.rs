#![windows_subsystem = "windows"]
//! Native messaging host: the browser add-on talks to it over stdin and stdout, and it passes
//! what it is told on to the running program. See docs/BROWSER.md.
mod app;
mod frame;

use dm_api::browser::{parse, Message};
use std::io::{Read, Write};

/// Why a message was not taken, in the words of the contract.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Problem {
    BadRequest,
    NotInstalled,
    NoAnswer,
    Closing,
    Refused,
}
impl Problem {
    fn code(self) -> &'static str {
        match self {
            Problem::BadRequest => "bad_request",
            Problem::NotInstalled => "not_installed",
            Problem::NoAnswer => "no_answer",
            Problem::Closing => "closing",
            Problem::Refused => "refused",
        }
    }
}

fn reply(r: Result<(), Problem>) -> String {
    match r {
        Ok(()) => format!(
            r#"{{"v":1,"ok":true,"version":"{}"}}"#,
            env!("CARGO_PKG_VERSION")
        ),
        Err(p) => format!(r#"{{"v":1,"ok":false,"error":"{}"}}"#, p.code()),
    }
}

/// Answers messages until the browser closes the pipe.
fn serve(
    mut input: impl Read,
    mut output: impl Write,
    handle: impl Fn(&Message, &[u8]) -> Result<(), Problem>,
) {
    loop {
        let r = match frame::read(&mut input) {
            frame::Got::End => return,
            frame::Got::TooLong => Err(Problem::BadRequest),
            frame::Got::Bytes(b) => match parse(&b) {
                Some(m) => handle(&m, &b),
                None => Err(Problem::BadRequest),
            },
        };
        if frame::write(&mut output, reply(r).as_bytes()).is_err() {
            return;
        }
    }
}

fn main() {
    // A message about a panic could quote what the browser sent.
    std::panic::set_hook(Box::new(|_| {}));
    serve(
        std::io::stdin().lock(),
        std::io::stdout().lock(),
        |m, bytes| match m {
            Message::Ping => app::installed(),
            Message::Open | Message::Add(_) | Message::Video(_) => app::forward(bytes),
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    fn framed(s: &[u8]) -> Vec<u8> {
        let mut v = (s.len() as u32).to_ne_bytes().to_vec();
        v.extend(s);
        v
    }
    /// All replies to a stream of bytes, and how many messages were handled.
    fn run(input: &[u8], r: Result<(), Problem>) -> (Vec<String>, usize) {
        let mut out = vec![];
        let n = Cell::new(0);
        serve(input, &mut out, |_, _| {
            n.set(n.get() + 1);
            r
        });
        let mut v = vec![];
        let mut o = &out[..];
        while let frame::Got::Bytes(b) = frame::read(&mut o) {
            v.push(String::from_utf8(b).unwrap());
        }
        (v, n.get())
    }
    #[test]
    fn replies() {
        let ping = framed(br#"{"v":1,"type":"ping"}"#);
        let (v, n) = run(&[ping.clone(), ping.clone()].concat(), Ok(()));
        assert_eq!(n, 2);
        assert_eq!(v, vec![r#"{"v":1,"ok":true,"version":"0.3.1"}"#; 2]);
        let page = r#"{"v":1,"type":"video","page":{"url":"https://a.test/w","streams":[]}}"#;
        let bad = page.replace("https", "file");
        let (v, n) = run(
            &[framed(page.as_bytes()), framed(bad.as_bytes())].concat(),
            Ok(()),
        );
        assert_eq!(n, 1);
        assert!(v[0].contains("true") && v[1].contains("bad_request"));
        let (v, _) = run(&ping, Err(Problem::Closing));
        assert_eq!(v, [r#"{"v":1,"ok":false,"error":"closing"}"#]);
        for r in [Ok(()), Err(Problem::NoAnswer)] {
            serde_json::from_str::<serde_json::Value>(&reply(r)).unwrap();
        }
    }
    #[test]
    fn nonsense_is_answered_and_skipped() {
        let bad = r#"{"v":1,"ok":false,"error":"bad_request"}"#;
        let ping = framed(br#"{"v":1,"type":"ping"}"#);
        let long = framed(&vec![b' '; dm_api::browser::MAX_MESSAGE + 1]);
        let all = [framed(b""), framed(b"hello"), long, ping.clone()].concat();
        let (v, n) = run(&all, Ok(()));
        assert_eq!((v.len(), n), (4, 1));
        assert!(v[..3].iter().all(|s| s == bad));
        // Cut off anywhere: nothing is handled and nothing hangs.
        for cut in 0..ping.len() {
            assert_eq!(run(&ping[..cut], Ok(())), (vec![], 0));
        }
        // An absurd length is not waited for.
        assert_eq!(run(&[0xff; 100], Ok(())), (vec![bad.to_string()], 0));
    }
}
