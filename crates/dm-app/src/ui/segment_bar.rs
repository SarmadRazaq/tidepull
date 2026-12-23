//! Shows which parts of a file have arrived and where each connection is working.
use crate::win32::gdi::{fill, paint_buffered};
use crate::win32::*;
use dm_api::SegmentView;
use std::cell::RefCell;
use std::collections::HashMap;
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Gdi::{CreateRoundRectRgn, DeleteObject, SelectClipRgn};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

pub const CLASS: &str = "TidepullSegments";
type Data = (Option<u64>, Vec<SegmentView>);
thread_local! {
    static DATA: RefCell<HashMap<isize, Data>> = RefCell::new(HashMap::new());
}

pub fn register() {
    register_class(
        CLASS,
        Some(proc),
        std::ptr::null_mut(),
        CS_HREDRAW | CS_VREDRAW,
    );
}
pub fn set(w: Wnd, size: Option<u64>, segs: Vec<SegmentView>) {
    if !w.is_null() {
        DATA.with_borrow_mut(|d| d.insert(w.0 as isize, (size, segs)));
        w.invalidate();
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct Span {
    pub from: i32,
    pub to: i32,
    /// Where an active connection is writing.
    pub head: Option<i32>,
}
/// Pixel positions of every segment for a bar `width` pixels wide.
pub fn spans(size: Option<u64>, segs: &[SegmentView], width: i32) -> Vec<Span> {
    let Some(total) = size.filter(|s| *s > 0) else {
        return vec![];
    };
    let px = |v: u64| (v.min(total) as u128 * width.max(0) as u128 / total as u128) as i32;
    segs.iter()
        .map(|s| {
            let at = s.start.saturating_add(s.done);
            let from = px(s.start);
            // Something received is always visible, even in a huge file.
            let to = if s.done > 0 {
                px(at).max(from + 1).min(width)
            } else {
                from
            };
            Span {
                from,
                to,
                head: s.active.then(|| to.min(width - 1)),
            }
        })
        .collect()
}

unsafe extern "system" fn proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let w = Wnd(h);
    match msg {
        WM_PAINT => {
            let (size, segs) = DATA
                .with_borrow(|d| d.get(&(h as isize)).cloned())
                .unwrap_or_default();
            let line = scale(3, w.dpi()).max(2);
            paint_buffered(w, |dc, r| {
                let p = theme::pal();
                fill(dc, &r, p.bg);
                let rad = (r.bottom - r.top) / 2;
                theme::round(dc, &r, rad, p.track);
                // The parts keep to the rounded shape of the bar.
                let clip = CreateRoundRectRgn(0, 0, r.right + 1, r.bottom + 1, 2 * rad, 2 * rad);
                SelectClipRgn(dc, clip);
                DeleteObject(clip);
                let v = spans(size, &segs, r.right);
                for s in &v {
                    let part = theme::rect(s.from, 0, s.to - s.from, r.bottom);
                    fill(dc, &part, p.accent);
                }
                for x in v.iter().filter_map(|s| s.head) {
                    fill(
                        dc,
                        &theme::rect(x.min(r.right - line), 0, line, r.bottom),
                        p.coral,
                    );
                }
                SelectClipRgn(dc, std::ptr::null_mut());
                if p.contrast {
                    theme::ring(dc, &r, rad, p.line, 1);
                }
            });
            0
        }
        WM_ERASEBKGND => 1,
        WM_NCDESTROY => {
            DATA.with_borrow_mut(|d| d.remove(&(h as isize)));
            DefWindowProcW(h, msg, wp, lp)
        }
        _ => DefWindowProcW(h, msg, wp, lp),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn s(start: u64, done: u64, active: bool) -> SegmentView {
        SegmentView {
            start,
            end: None,
            done,
            active,
        }
    }
    #[test]
    fn positions() {
        let v = spans(
            Some(1000),
            &[s(0, 250, true), s(500, 500, false), s(250, 0, true)],
            100,
        );
        assert_eq!(
            v[0],
            Span {
                from: 0,
                to: 25,
                head: Some(25)
            }
        );
        assert_eq!(
            v[1],
            Span {
                from: 50,
                to: 100,
                head: None
            }
        );
        assert_eq!(
            v[2],
            Span {
                from: 25,
                to: 25,
                head: Some(25)
            }
        );
    }
    #[test]
    fn odd_values_stay_inside() {
        assert!(spans(None, &[s(0, 5, true)], 100).is_empty());
        assert!(spans(Some(0), &[s(0, 5, true)], 100).is_empty());
        for x in spans(
            Some(10),
            &[s(u64::MAX, 9, true), s(9, 90, true), s(0, 1, true)],
            50,
        ) {
            assert!(x.from >= 0 && x.to <= 50 && x.head.is_some_and(|h| (0..50).contains(&h)));
        }
        assert_eq!(spans(Some(u64::MAX), &[s(0, 1, false)], 100)[0].to, 1);
    }
}
