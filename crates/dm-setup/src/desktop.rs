//! Runs windowed programs on a desktop nobody sees, for tests and release checks.
use crate::win::{wide, Process};
use std::io::{self, Write};
use std::path::Path;
use std::ptr::{null, null_mut};
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::Storage::Xps::PrintWindow;
use windows_sys::Win32::System::StationsAndDesktops::*;
use windows_sys::Win32::System::Threading::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

pub struct Desktop {
    h: HDESK,
    name: String,
}
pub struct Child {
    process: Process,
    pub pid: u32,
}
impl Desktop {
    /// Also makes it the desktop of the calling thread, which must not have windows yet.
    pub fn new(name: &str) -> io::Result<Desktop> {
        let name = format!("tidepull-{name}-{}", std::process::id());
        unsafe {
            let all = GENERIC_ALL;
            let h = CreateDesktopW(wide(&name).as_ptr(), null(), null(), 0, all, null());
            if h.is_null() || SetThreadDesktop(h) == 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(Desktop { h, name })
        }
    }
    pub fn run(&self, exe: &Path, args: &[String]) -> io::Result<Child> {
        let mut line = quote(&exe.to_string_lossy());
        for a in args {
            line += " ";
            line += &quote(a);
        }
        let (mut line, mut desk) = (wide(&line), wide(&self.name));
        unsafe {
            let mut s: STARTUPINFOW = std::mem::zeroed();
            s.cb = size_of::<STARTUPINFOW>() as u32;
            s.lpDesktop = desk.as_mut_ptr();
            let mut p: PROCESS_INFORMATION = std::mem::zeroed();
            let line = line.as_mut_ptr();
            if CreateProcessW(
                null(),
                line,
                null(),
                null(),
                0,
                0,
                null(),
                null(),
                &s,
                &mut p,
            ) == 0
            {
                return Err(io::Error::last_os_error());
            }
            CloseHandle(p.hThread);
            Ok(Child {
                process: Process(p.hProcess),
                pid: p.dwProcessId,
            })
        }
    }
}
impl Drop for Desktop {
    fn drop(&mut self) {
        // Fails while the thread is still on it; Windows removes it with the last program.
        unsafe { CloseDesktop(self.h) };
    }
}
/// As `CommandLineToArgvW` and Rust take it apart again.
pub fn quote(a: &str) -> String {
    let mut out = String::from("\"");
    let mut slashes = 0;
    for c in a.chars() {
        match c {
            '\\' => slashes += 1,
            '"' => {
                out += &"\\".repeat(slashes + 1);
                slashes = 0;
            }
            _ => slashes = 0,
        }
        out.push(c);
    }
    out + &"\\".repeat(slashes) + "\""
}
/// A failed test must not leave a program behind that nobody can see.
impl Drop for Child {
    fn drop(&mut self) {
        self.kill();
    }
}
impl Child {
    pub fn wait(&self, limit: Duration) -> Option<u32> {
        let mut code = 0;
        let ended = self.process.ended(limit);
        (ended && unsafe { GetExitCodeProcess(self.process.0, &mut code) } != 0).then_some(code)
    }
    /// The files of all loaded DLLs, in small letters.
    pub fn modules(&self) -> Vec<String> {
        use windows_sys::Win32::System::ProcessStatus::*;
        let (mut m, mut n) = ([null_mut(); 512], 0u32);
        let size = size_of_val(&m) as u32;
        let h = self.process.0;
        unsafe { K32EnumProcessModules(h, m.as_mut_ptr(), size, &mut n) };
        let count = n as usize / size_of::<HMODULE>();
        let name = |m: &HMODULE| {
            let mut b = [0u16; 1024];
            unsafe { K32GetModuleFileNameExW(h, *m, b.as_mut_ptr(), b.len() as u32) };
            crate::win::from_wide(&b).to_lowercase()
        };
        m[..count.min(512)].iter().map(name).collect()
    }
    /// Ends this very program; for tests that went wrong.
    pub fn kill(&self) {
        unsafe { TerminateProcess(self.process.0, 99) };
    }
}
fn until<T>(limit: Duration, mut f: impl FnMut() -> Option<T>) -> Option<T> {
    let end = Instant::now() + limit;
    loop {
        match f() {
            None if Instant::now() < end => std::thread::sleep(Duration::from_millis(50)),
            r => return r,
        }
    }
}
fn title_of(h: HWND) -> String {
    let mut b = [0u16; 256];
    unsafe { GetWindowTextW(h, b.as_mut_ptr(), b.len() as i32) };
    crate::win::from_wide(&b)
}
/// A visible window of the class with the title, of any program on this desktop.
pub fn window(class: &str, title: &str, limit: Duration) -> Option<Window> {
    let class = wide(class);
    until(limit, || {
        let mut h = null_mut();
        loop {
            h = unsafe { FindWindowExW(null_mut(), h, class.as_ptr(), null()) };
            if h.is_null() {
                return None;
            }
            let seen = unsafe { IsWindowVisible(h) } != 0;
            if seen && (title.is_empty() || title_of(h) == title) {
                return Some(Window(h));
            }
        }
    })
}
#[derive(Clone, Copy)]
pub struct Window(HWND);
impl Window {
    fn send(self, id: i32, msg: u32, w: usize, l: isize) {
        unsafe { SendMessageW(GetDlgItem(self.0, id), msg, w, l) };
    }
    pub fn text(self, id: i32) -> String {
        let mut b = [0u16; 2048];
        self.send(id, WM_GETTEXT, b.len(), b.as_mut_ptr() as isize);
        crate::win::from_wide(&b)
    }
    pub fn set_text(self, id: i32, s: &str) {
        self.send(id, WM_SETTEXT, 0, wide(s).as_ptr() as isize);
    }
    pub fn press(self, id: i32) {
        unsafe { PostMessageW(self.0, WM_COMMAND, id as usize, 0) };
    }
    fn focused(self) -> HWND {
        unsafe {
            let mut g: GUITHREADINFO = std::mem::zeroed();
            g.cbSize = size_of::<GUITHREADINFO>() as u32;
            GetGUIThreadInfo(GetWindowThreadProcessId(self.0, null_mut()), &mut g);
            g.hwndFocus
        }
    }
    /// Types a key and returns which control has the focus afterwards.
    pub fn key(self, key: u16) -> i32 {
        unsafe {
            PostMessageW(self.focused(), WM_KEYDOWN, key as usize, 0);
            std::thread::sleep(Duration::from_millis(200));
            GetDlgCtrlID(self.focused())
        }
    }
    pub fn close(self) {
        unsafe { PostMessageW(self.0, WM_CLOSE, 0, 0) };
    }
    pub fn shown(self, id: i32) -> bool {
        unsafe { IsWindowVisible(GetDlgItem(self.0, id)) != 0 }
    }
    /// The message box this window has opened.
    pub fn popup(self, limit: Duration) -> Option<Window> {
        until(limit, || {
            let h = unsafe { GetWindow(self.0, GW_ENABLEDPOPUP) };
            (!h.is_null() && h != self.0).then_some(Window(h))
        })
    }
    pub fn capture(self, to: &Path) -> io::Result<()> {
        capture(self.0, to)
    }
}

/// Draws the window into a PNG file.
fn capture(h: HWND, to: &Path) -> io::Result<()> {
    unsafe {
        let mut r: RECT = std::mem::zeroed();
        GetWindowRect(h, &mut r);
        let (w, ht) = (r.right - r.left, r.bottom - r.top);
        let screen = GetDC(null_mut());
        let dc = CreateCompatibleDC(screen);
        let bmp = CreateCompatibleBitmap(screen, w, ht);
        let old = SelectObject(dc, bmp);
        const PW_RENDERFULLCONTENT: u32 = 2;
        let ok = PrintWindow(h, dc, PW_RENDERFULLCONTENT);
        SelectObject(dc, old);
        let mut bi: BITMAPINFO = std::mem::zeroed();
        bi.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
        bi.bmiHeader.biWidth = w;
        bi.bmiHeader.biHeight = -ht;
        bi.bmiHeader.biPlanes = 1;
        bi.bmiHeader.biBitCount = 32;
        let mut px = vec![0u8; (w * ht * 4) as usize];
        let p = px.as_mut_ptr() as *mut _;
        GetDIBits(dc, bmp, 0, ht as u32, p, &mut bi, DIB_RGB_COLORS);
        DeleteObject(bmp);
        DeleteDC(dc);
        ReleaseDC(null_mut(), screen);
        if ok == 0 {
            return Err(io::Error::other("PrintWindow failed"));
        }
        std::fs::write(to, png(&px, w as usize, ht as usize)?)
    }
}
/// The simplest valid PNG: no compression.
fn png(bgra: &[u8], w: usize, h: usize) -> io::Result<Vec<u8>> {
    let mut raw = Vec::with_capacity(h * (w * 3 + 1));
    for row in bgra.chunks_exact(w * 4) {
        raw.push(0);
        raw.extend(
            row.as_chunks::<4>()
                .0
                .iter()
                .flat_map(|p| [p[2], p[1], p[0]]),
        );
    }
    let mut z = vec![0x78, 1];
    let mut parts = raw.chunks(65535).peekable();
    while let Some(c) = parts.next() {
        z.push(parts.peek().is_none() as u8);
        z.extend((c.len() as u16).to_le_bytes());
        z.extend((!(c.len() as u16)).to_le_bytes());
        z.extend(c);
    }
    let (mut a, mut b) = (1u32, 0u32);
    for &v in &raw {
        a = (a + v as u32) % 65521;
        b = (b + a) % 65521;
    }
    z.extend((b << 16 | a).to_be_bytes());
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut chunk = |kind: &[u8], data: &[u8]| -> io::Result<()> {
        out.write_all(&(data.len() as u32).to_be_bytes())?;
        let at = out.len();
        out.write_all(kind)?;
        out.write_all(data)?;
        let mut crc = !0u32;
        for &v in &out[at..] {
            crc ^= v as u32;
            for _ in 0..8 {
                crc = crc >> 1 ^ (0xEDB88320 & (crc & 1).wrapping_neg());
            }
        }
        out.write_all(&(!crc).to_be_bytes())
    };
    let mut head = vec![];
    head.extend((w as u32).to_be_bytes());
    head.extend((h as u32).to_be_bytes());
    head.extend([8, 2, 0, 0, 0]);
    chunk(b"IHDR", &head)?;
    chunk(b"IDAT", &z)?;
    chunk(b"IEND", &[])?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::quote;
    #[test]
    fn quoting() {
        assert_eq!(quote(r"/D=C:\a b\"), r#""/D=C:\a b\\""#);
        assert_eq!(quote(r#"a\"b"#), r#""a\\\"b""#);
    }
}
