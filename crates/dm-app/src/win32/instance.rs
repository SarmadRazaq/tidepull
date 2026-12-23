//! One running program per data folder; later launches hand their address to the first.
use super::*;
pub use dm_api::browser::{CLOSING, HIDDEN_CLASS, TAKEN};
use dm_api::browser::{MAGIC, MAX_MESSAGE};
use std::time::{Duration, Instant};
use windows_sys::Win32::System::DataExchange::COPYDATASTRUCT;
use windows_sys::Win32::System::Threading::*;

pub const COPY_MAGIC: usize = 0x5449_4445;
const MAX_BYTES: usize = 64 * 1024;

pub struct Guard(HANDLE);
impl Drop for Guard {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.0) };
    }
}
/// Some = we are the first. The name must already be unique to the data folder.
pub fn claim(name: &str) -> Option<Guard> {
    unsafe {
        let h = CreateMutexW(null(), 0, wide(&format!("Local\\{name}")).as_ptr());
        let exists = GetLastError() == ERROR_ALREADY_EXISTS;
        if h.is_null() {
            return None;
        }
        let g = Guard(h);
        (!exists).then_some(g)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Handed {
    Taken,
    Closing,
    NoAnswer,
}
fn outcome(delivered: bool, answer: isize) -> Handed {
    match answer {
        TAKEN if delivered => Handed::Taken,
        CLOSING if delivered => Handed::Closing,
        _ => Handed::NoAnswer,
    }
}
/// What another launch or the browser's host has to say.
#[derive(Debug, PartialEq, Eq)]
pub enum Incoming {
    /// An address, or nothing to just show the window.
    Launch(String),
    /// For `dm_api::browser::parse`.
    Browser(Vec<u8>),
}
/// Passes it to the running program.
pub fn hand_over(name: &str, what: &Incoming) -> Handed {
    let (magic, payload) = match what {
        Incoming::Launch(s) => (COPY_MAGIC, s.as_bytes()),
        Incoming::Browser(b) => (MAGIC, b.as_slice()),
    };
    let end = Instant::now() + Duration::from_secs(5);
    let (class, title) = (wide(HIDDEN_CLASS), wide(name));
    unsafe {
        loop {
            let h = FindWindowW(class.as_ptr(), title.as_ptr());
            if !h.is_null() {
                let mut pid = 0;
                GetWindowThreadProcessId(h, &mut pid);
                AllowSetForegroundWindow(pid);
                let c = COPYDATASTRUCT {
                    dwData: magic,
                    cbData: payload.len() as u32,
                    lpData: payload.as_ptr() as *mut _,
                };
                let mut r = 0;
                let ok = SendMessageTimeoutW(
                    h,
                    WM_COPYDATA,
                    0,
                    &c as *const _ as isize,
                    SMTO_ABORTIFHUNG,
                    5000,
                    &mut r,
                );
                return outcome(ok != 0, r as isize);
            }
            // The first program may still be starting.
            if Instant::now() > end {
                return Handed::NoAnswer;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}
/// Decodes WM_COPYDATA; None when it is not ours. Any program of this user can send one.
pub fn receive(lp: isize) -> Option<Incoming> {
    unsafe {
        let c = (lp as *const COPYDATASTRUCT).as_ref()?;
        let max = match c.dwData {
            COPY_MAGIC => MAX_BYTES,
            MAGIC => MAX_MESSAGE,
            _ => return None,
        };
        let n = c.cbData as usize;
        if n > max || (n > 0 && c.lpData.is_null()) {
            return None;
        }
        let b = if n == 0 {
            vec![]
        } else {
            std::slice::from_raw_parts(c.lpData as *const u8, n).to_vec()
        };
        if c.dwData == MAGIC {
            return Some(Incoming::Browser(b));
        }
        String::from_utf8(b).ok().map(Incoming::Launch)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn send(magic: usize, len: u32, data: *const u8) -> Option<Incoming> {
        let c = COPYDATASTRUCT {
            dwData: magic,
            cbData: len,
            lpData: data as *mut _,
        };
        receive(&c as *const _ as isize)
    }
    #[test]
    fn messages_from_other_programs() {
        let t = b"http://a.test/";
        let launch = |s: &str| Some(Incoming::Launch(s.into()));
        assert_eq!(send(COPY_MAGIC, 14, t.as_ptr()), launch("http://a.test/"));
        assert_eq!(send(COPY_MAGIC, 0, null()), launch(""));
        assert_eq!(
            send(MAGIC, 14, t.as_ptr()),
            Some(Incoming::Browser(t.to_vec()))
        );
        assert_eq!(send(MAGIC, 8, null()), None);
        assert_eq!(send(MAGIC, MAX_MESSAGE as u32 + 1, t.as_ptr()), None);
        assert_eq!(send(MAGIC, u32::MAX, t.as_ptr()), None);
        // A length without data once ended the program.
        assert_eq!(send(COPY_MAGIC, 8, null()), None);
        assert_eq!(send(1, 14, t.as_ptr()), None);
        assert_eq!(send(COPY_MAGIC, 1 << 20, t.as_ptr()), None);
        assert_eq!(send(COPY_MAGIC, 2, [0xffu8, 0xfe].as_ptr()), None);
        assert_eq!(receive(0), None);
    }
    #[test]
    fn a_closing_program_does_not_swallow_the_address() {
        assert_eq!(outcome(true, TAKEN), Handed::Taken);
        assert_eq!(outcome(true, CLOSING), Handed::Closing);
        assert_eq!(outcome(false, TAKEN), Handed::NoAnswer);
        assert_eq!(outcome(true, 0), Handed::NoAnswer);
    }
}
