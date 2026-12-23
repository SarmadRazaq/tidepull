use super::*;
use windows_sys::Win32::System::DataExchange::*;
use windows_sys::Win32::System::Memory::*;

const CF_UNICODETEXT: u32 = 13;
/// More text than this is not worth scanning for addresses.
const MAX_CHARS: usize = 1 << 20;

pub fn get_text(owner: Wnd) -> Option<String> {
    unsafe {
        if IsClipboardFormatAvailable(CF_UNICODETEXT) == 0 || !open(owner) {
            return None;
        }
        let h = GetClipboardData(CF_UNICODETEXT);
        let mut out = None;
        if !h.is_null() {
            let p = GlobalLock(h) as *const u16;
            if !p.is_null() {
                let n = (GlobalSize(h) / 2).min(MAX_CHARS);
                out = Some(from_wide(std::slice::from_raw_parts(p, n)));
                GlobalUnlock(h);
            }
        }
        CloseClipboard();
        out
    }
}
pub fn set_text(owner: Wnd, s: &str) -> bool {
    unsafe {
        if !open(owner) {
            return false;
        }
        EmptyClipboard();
        let w = wide(s);
        let h = GlobalAlloc(GMEM_MOVEABLE, w.len() * 2);
        let p = GlobalLock(h) as *mut u16;
        let mut ok = false;
        if !p.is_null() {
            std::ptr::copy_nonoverlapping(w.as_ptr(), p, w.len());
            GlobalUnlock(h);
            ok = !SetClipboardData(CF_UNICODETEXT, h).is_null();
        }
        if !ok {
            GlobalFree(h);
        }
        CloseClipboard();
        ok
    }
}
/// Another program may hold the clipboard for a moment.
unsafe fn open(owner: Wnd) -> bool {
    for _ in 0..5 {
        if OpenClipboard(owner.0) != 0 {
            return true;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    false
}
pub fn listen(w: Wnd, on: bool) {
    unsafe {
        if on {
            AddClipboardFormatListener(w.0);
        } else {
            RemoveClipboardFormatListener(w.0);
        }
    }
}
