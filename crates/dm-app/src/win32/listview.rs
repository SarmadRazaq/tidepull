//! List-view and tree-view helpers.
use super::*;

pub fn style(w: Wnd, ex: u32) {
    w.send(LVM_SETEXTENDEDLISTVIEWSTYLE, 0, ex as isize);
    unsafe { SetWindowTheme(w.0, windows_sys::core::w!("Explorer"), null()) };
}
pub fn column(w: Wnd, i: usize, text: &str, width: i32, right: bool) {
    let t = wide(text);
    let c = LVCOLUMNW {
        mask: LVCF_TEXT | LVCF_WIDTH | LVCF_FMT | LVCF_SUBITEM,
        fmt: if right { LVCFMT_RIGHT } else { LVCFMT_LEFT },
        cx: width,
        pszText: t.as_ptr() as *mut u16,
        iSubItem: i as i32,
        ..zero()
    };
    w.send(LVM_INSERTCOLUMNW, i, &c as *const _ as isize);
}
fn item(row: i32, col: i32) -> LVITEMW {
    LVITEMW {
        iItem: row,
        iSubItem: col,
        ..zero()
    }
}
pub fn get_text(w: Wnd, row: i32, col: i32) -> String {
    let mut b = [0u16; 1024];
    let mut i = item(row, col);
    i.pszText = b.as_mut_ptr();
    i.cchTextMax = b.len() as i32;
    w.send(LVM_GETITEMTEXTW, row as usize, &mut i as *mut _ as isize);
    from_wide(&b)
}
/// Sets one cell, creating the row when needed; unchanged cells are left alone.
pub fn set_cell(w: Wnd, row: i32, col: i32, text: &str) {
    let t = wide(text);
    let mut i = item(row, col);
    i.pszText = t.as_ptr() as *mut u16;
    if row >= count(w) {
        i.mask = LVIF_TEXT;
        i.iSubItem = 0;
        if col != 0 {
            i.pszText = windows_sys::core::w!("") as *mut u16;
        }
        w.send(LVM_INSERTITEMW, 0, &i as *const _ as isize);
        if col == 0 {
            return;
        }
        i.iSubItem = col;
        i.pszText = t.as_ptr() as *mut u16;
    } else if get_text(w, row, col) == text {
        return;
    }
    w.send(LVM_SETITEMTEXTW, row as usize, &i as *const _ as isize);
}
/// Makes the list show exactly `rows`, touching only what differs.
pub fn sync(w: Wnd, rows: &[Vec<String>]) {
    while count(w) > rows.len() as i32 {
        w.send(LVM_DELETEITEM, count(w) as usize - 1, 0);
    }
    for (r, row) in rows.iter().enumerate() {
        for (c, t) in row.iter().enumerate() {
            set_cell(w, r as i32, c as i32, t);
        }
    }
}
pub fn count(w: Wnd) -> i32 {
    w.send(LVM_GETITEMCOUNT, 0, 0) as i32
}
pub fn next(w: Wnd, from: i32, flags: u32) -> Option<i32> {
    let r = w.send(LVM_GETNEXTITEM, from as isize as usize, flags as isize) as i32;
    (r >= 0).then_some(r)
}
pub fn selected(w: Wnd) -> Option<i32> {
    next(w, -1, LVNI_SELECTED)
}
pub fn set_state(w: Wnd, row: i32, state: u32, mask: u32) {
    let mut i = item(0, 0);
    i.state = state;
    i.stateMask = mask;
    w.send(
        LVM_SETITEMSTATE,
        row as isize as usize,
        &i as *const _ as isize,
    );
}
pub fn select(w: Wnd, row: i32) {
    let s = LVIS_SELECTED | LVIS_FOCUSED;
    set_state(w, -1, 0, LVIS_SELECTED);
    set_state(w, row, s, s);
    w.send(LVM_ENSUREVISIBLE, row as usize, 0);
}
pub fn is_checked(w: Wnd, row: i32) -> bool {
    w.send(LVM_GETITEMSTATE, row as usize, LVIS_STATEIMAGEMASK as isize) >> 12 == 2
}
pub fn set_checked(w: Wnd, row: i32, on: bool) {
    set_state(
        w,
        row,
        if on { 2 << 12 } else { 1 << 12 },
        LVIS_STATEIMAGEMASK,
    );
}
/// Adds a line to a flat tree. `tall` makes it two lines high.
pub fn tree_insert(w: Wnd, text: &str, data: isize, tall: bool) -> isize {
    let t = wide(text);
    let mut s: TVINSERTSTRUCTW = zero();
    s.hInsertAfter = TVI_LAST;
    s.Anonymous.itemex = TVITEMEXW {
        mask: TVIF_TEXT | TVIF_PARAM | TVIF_INTEGRAL,
        pszText: t.as_ptr() as *mut u16,
        lParam: data,
        iIntegral: 1 + tall as i32,
        ..zero()
    };
    w.send(TVM_INSERTITEMW, 0, &s as *const _ as isize)
}
