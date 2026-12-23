//! Tidepull's own look: colours, fonts, smooth shapes and the painting of buttons and tabs.
use super::gdi::{rgb, Font};
use super::*;
use std::cell::RefCell;
use std::collections::HashMap;
use windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute;
use windows_sys::Win32::Graphics::GdiPlus::*;
use windows_sys::Win32::UI::Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW};
use windows_sys::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pal {
    /// Side panel and what stands on it.
    pub deep: u32,
    pub deep_text: u32,
    pub deep_muted: u32,
    pub deep_pick: u32,
    pub deep_line: u32,
    pub tide: u32,
    /// Everything else.
    pub bg: u32,
    pub soft: u32,
    pub text: u32,
    pub muted: u32,
    pub line: u32,
    pub track: u32,
    pub accent: u32,
    pub accent_hot: u32,
    pub on_accent: u32,
    pub pick: u32,
    pub coral: u32,
    pub ok: u32,
    pub bad: u32,
    pub contrast: bool,
}
const OWN: Pal = Pal {
    deep: rgb(9, 43, 52),
    deep_text: rgb(232, 244, 245),
    deep_muted: rgb(152, 188, 194),
    deep_pick: rgb(22, 73, 85),
    deep_line: rgb(30, 70, 80),
    tide: rgb(64, 201, 198),
    bg: rgb(255, 255, 255),
    soft: rgb(241, 246, 247),
    text: rgb(20, 38, 43),
    muted: rgb(88, 108, 114),
    line: rgb(222, 231, 233),
    track: rgb(225, 234, 236),
    accent: rgb(10, 118, 128),
    accent_hot: rgb(8, 98, 107),
    on_accent: rgb(255, 255, 255),
    pick: rgb(225, 243, 243),
    coral: rgb(242, 107, 76),
    ok: rgb(24, 116, 72),
    bad: rgb(184, 50, 36),
    contrast: false,
};
/// The user's own colours, when they have asked Windows for strong contrast.
fn contrast() -> Pal {
    let c = |n| unsafe { GetSysColor(n) };
    let (bg, text) = (c(COLOR_WINDOW), c(COLOR_WINDOWTEXT));
    let (hi, on) = (c(COLOR_HIGHLIGHT), c(COLOR_HIGHLIGHTTEXT));
    Pal {
        deep: bg,
        deep_text: text,
        deep_muted: text,
        deep_pick: bg,
        deep_line: text,
        tide: hi,
        bg,
        soft: bg,
        text,
        muted: text,
        line: text,
        track: bg,
        accent: hi,
        accent_hot: hi,
        on_accent: on,
        pick: bg,
        coral: hi,
        ok: text,
        bad: text,
        contrast: true,
    }
}
thread_local! {
    static PAL: Cell<Pal> = const { Cell::new(OWN) };
    static FONTS: RefCell<HashMap<(u32, Face), Font>> = RefCell::new(HashMap::new());
    static BRUSHES: RefCell<HashMap<u32, isize>> = RefCell::new(HashMap::new());
}
pub fn pal() -> Pal {
    PAL.get()
}
/// Reads the system's choice of colours again.
pub fn refresh() {
    let mut h = HIGHCONTRASTW {
        cbSize: size_of::<HIGHCONTRASTW>() as u32,
        dwFlags: 0,
        lpszDefaultScheme: null_mut(),
    };
    let ok =
        unsafe { SystemParametersInfoW(SPI_GETHIGHCONTRAST, h.cbSize, &mut h as *mut _ as _, 0) };
    let on = ok != 0 && h.dwFlags & HCF_HIGHCONTRASTON != 0;
    PAL.set(if on { contrast() } else { OWN });
}
pub fn init() {
    let i = GdiplusStartupInput {
        GdiplusVersion: 1,
        DebugEventCallback: 0,
        SuppressBackgroundThread: 0,
        SuppressExternalCodecs: 0,
    };
    let mut token = 0;
    unsafe { GdiplusStartup(&mut token, &i, null_mut()) };
    refresh();
}
/// A brush kept for the life of the program.
pub fn brush(color: u32) -> isize {
    BRUSHES.with_borrow_mut(|b| {
        *b.entry(color)
            .or_insert_with(|| unsafe { CreateSolidBrush(color) } as isize)
    })
}
/// Title bar in the given colours, on Windows versions that can.
pub fn caption(w: Wnd, back: u32, text: u32) {
    if pal().contrast {
        return;
    }
    // DWMWA_CAPTION_COLOR and DWMWA_TEXT_COLOR.
    for (what, c) in [(35, back), (36, text)] {
        unsafe { DwmSetWindowAttribute(w.0, what, &c as *const _ as *const _, 4) };
    }
}

// ---- Fonts ----

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Face {
    Small,
    Body,
    Strong,
    Name,
    Title,
    Big,
}
/// Kept for the life of the program, so controls may hold on to it.
pub fn font(dpi: u32, f: Face) -> HFONT {
    FONTS.with_borrow_mut(|v| {
        v.entry((dpi, f))
            .or_insert_with(|| {
                let (tenths, weight) = match f {
                    Face::Small => (9, 400),
                    Face::Body => (10, 400),
                    Face::Strong => (10, 600),
                    Face::Name => (11, 600),
                    Face::Title => (17, 600),
                    Face::Big => (24, 600),
                };
                gdi::message_font_sized(dpi, tenths, weight)
            })
            .0
    })
}
pub fn text(dc: HDC, f: HFONT, s: &str, r: RECT, color: u32, flags: DRAW_TEXT_FORMAT) {
    unsafe {
        let old = SelectObject(dc, f);
        SetBkMode(dc, TRANSPARENT as i32);
        SetTextColor(dc, color);
        let mut r = r;
        DrawTextW(dc, wide(s).as_ptr(), -1, &mut r, flags);
        SelectObject(dc, old);
    }
}
pub fn line_text(dc: HDC, f: HFONT, s: &str, r: RECT, color: u32) {
    let how = DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS | DT_NOPREFIX;
    text(dc, f, s, r, color, how);
}
pub fn width(dc: HDC, f: HFONT, s: &str) -> i32 {
    unsafe {
        let old = SelectObject(dc, f);
        let mut z = zero::<SIZE>();
        let t = wide(s);
        GetTextExtentPoint32W(dc, t.as_ptr(), t.len() as i32 - 1, &mut z);
        SelectObject(dc, old);
        z.cx
    }
}
pub fn rect(x: i32, y: i32, w: i32, h: i32) -> RECT {
    RECT {
        left: x,
        top: y,
        right: x + w,
        bottom: y + h,
    }
}

// ---- Smooth shapes ----

fn argb(c: u32, alpha: u8) -> u32 {
    (alpha as u32) << 24 | (c & 0xff) << 16 | (c & 0xff00) | (c >> 16 & 0xff)
}
unsafe fn rounded(r: &RECT, inset: f32, radius: i32) -> *mut GpPath {
    let mut p = null_mut();
    GdipCreatePath(FillModeAlternate, &mut p);
    let (l, t) = (r.left as f32 + inset, r.top as f32 + inset);
    let w = ((r.right - r.left) as f32 - 2.0 * inset).max(1.0);
    let h = ((r.bottom - r.top) as f32 - 2.0 * inset).max(1.0);
    let d = (radius as f32 * 2.0).min(w).min(h).max(0.5);
    GdipAddPathArc(p, l, t, d, d, 180.0, 90.0);
    GdipAddPathArc(p, l + w - d, t, d, d, 270.0, 90.0);
    GdipAddPathArc(p, l + w - d, t + h - d, d, d, 0.0, 90.0);
    GdipAddPathArc(p, l, t + h - d, d, d, 90.0, 90.0);
    GdipClosePathFigure(p);
    p
}
unsafe fn smooth(dc: HDC, f: impl FnOnce(*mut GpGraphics)) {
    let mut g = null_mut();
    if GdipCreateFromHDC(dc, &mut g) == Ok {
        GdipSetSmoothingMode(g, SmoothingModeAntiAlias);
        f(g);
        GdipDeleteGraphics(g);
    }
}
pub fn round(dc: HDC, r: &RECT, radius: i32, color: u32) {
    if r.right <= r.left || r.bottom <= r.top {
        return;
    }
    unsafe {
        smooth(dc, |g| {
            let p = rounded(r, -0.0, radius);
            let mut b = null_mut();
            GdipCreateSolidFill(argb(color, 255), &mut b);
            GdipFillPath(g, b as *mut GpBrush, p);
            GdipDeleteBrush(b as *mut GpBrush);
            GdipDeletePath(p);
        })
    }
}
pub fn ring(dc: HDC, r: &RECT, radius: i32, color: u32, thick: i32) {
    unsafe {
        smooth(dc, |g| {
            let half = thick as f32 / 2.0;
            // Shapes are filled from pixel edges, lines are centred on them.
            let p = rounded(r, half, radius);
            let mut pen = null_mut();
            GdipCreatePen1(argb(color, 255), thick as f32, UnitPixel, &mut pen);
            GdipDrawPath(g, pen, p);
            GdipDeletePen(pen);
            GdipDeletePath(p);
        })
    }
}
/// A curve with everything below it tinted. `v` holds heights from 0 to 1, oldest first.
pub fn area(dc: HDC, r: &RECT, v: &[f32], color: u32, thick: f32) {
    if v.len() < 2 {
        return;
    }
    let (w, h) = ((r.right - r.left) as f32, (r.bottom - r.top) as f32);
    let step = w / (v.len() - 1) as f32;
    let mut p: Vec<PointF> = v
        .iter()
        .enumerate()
        .map(|(n, y)| PointF {
            X: r.left as f32 + n as f32 * step,
            Y: r.bottom as f32 - thick - y.clamp(0.0, 1.0) * (h - 2.0 * thick),
        })
        .collect();
    unsafe {
        smooth(dc, |g| {
            let mut pen = null_mut();
            GdipCreatePen1(argb(color, 255), thick, UnitPixel, &mut pen);
            GdipDrawLines(g, pen, p.as_ptr(), p.len() as i32);
            GdipDeletePen(pen);
            for x in [r.right, r.left] {
                p.push(PointF {
                    X: x as f32,
                    Y: r.bottom as f32,
                });
            }
            let mut b = null_mut();
            GdipCreateSolidFill(argb(color, 60), &mut b);
            GdipFillPolygon(
                g,
                b as *mut GpBrush,
                p.as_ptr(),
                p.len() as i32,
                FillModeAlternate,
            );
            GdipDeleteBrush(b as *mut GpBrush);
        })
    }
}

// ---- Controls ----

const TONE: *const u16 = windows_sys::core::w!("TidepullTone");
const PRIMARY: *const u16 = windows_sys::core::w!("TidepullPrimary");
const ON_DEEP: usize = 2;

/// How a label looks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Title = 1,
    Muted,
    Value,
    Big,
}
const TONES: [(Tone, Face); 4] = [
    (Tone::Title, Face::Name),
    (Tone::Muted, Face::Body),
    (Tone::Value, Face::Strong),
    (Tone::Big, Face::Big),
];
pub fn tone(w: Wnd, id: i32, t: Tone) {
    let c = w.item(id);
    unsafe { SetPropW(c.0, TONE, t as usize as HANDLE) };
    apply_tone(c);
}
fn tone_of(c: Wnd) -> Option<(Tone, Face)> {
    let n = unsafe { GetPropW(c.0, TONE) } as usize;
    TONES.get(n.checked_sub(1)?).copied()
}
fn apply_tone(c: Wnd) {
    if let Some((_, f)) = tone_of(c) {
        c.send(WM_SETFONT, font(c.dpi(), f) as usize, 1);
    }
}
fn children(w: Wnd) -> Vec<Wnd> {
    unsafe extern "system" fn add(h: HWND, v: LPARAM) -> BOOL {
        (*(v as *mut Vec<Wnd>)).push(Wnd(h));
        1
    }
    let mut v: Vec<Wnd> = vec![];
    unsafe { EnumChildWindows(w.0, Some(add), &mut v as *mut _ as isize) };
    v
}
/// Fonts again after a change of scale.
pub fn rescale(w: Wnd) {
    children(w).into_iter().for_each(apply_tone);
}
fn class(w: Wnd) -> String {
    let mut b = [0u16; 32];
    unsafe { GetClassNameW(w.0, b.as_mut_ptr(), b.len() as i32) };
    from_wide(&b)
}
fn style_of(w: Wnd) -> u32 {
    unsafe { GetWindowLongPtrW(w.0, GWL_STYLE) as u32 }
}
/// Marks the button that carries out what the window is for. It stays the coloured one, while
/// Windows moves the "default" style along with the focus.
pub fn dress(w: Wnd) {
    if style_of(w) & WS_CHILD == 0 {
        caption(w, pal().bg, pal().text);
    }
    for c in children(w) {
        if class(c) == "Button" && style_of(c) & 0xf == BS_DEFPUSHBUTTON as u32 {
            unsafe { SetPropW(c.0, PRIMARY, 1 as HANDLE) };
        }
    }
}
pub fn primary_on_deep(c: Wnd) {
    unsafe { SetPropW(c.0, PRIMARY, ON_DEEP as HANDLE) };
}
/// Colours for the WM_CTLCOLOR messages of a window with our background.
pub fn control_color(msg: u32, dc: HDC, control: Wnd) -> Option<isize> {
    let p = pal();
    if p.contrast {
        return None;
    }
    let (back, text) = match msg {
        WM_CTLCOLORDLG => (p.bg, p.text),
        WM_CTLCOLORSTATIC if class(control) == "Edit" => (p.soft, p.text),
        WM_CTLCOLORSTATIC => {
            let on = control.enabled();
            let t = match tone_of(control) {
                Some((Tone::Muted, _)) => p.muted,
                Some((Tone::Big, _)) => p.accent,
                _ if on => p.text,
                _ => p.muted,
            };
            (p.bg, t)
        }
        _ => return None,
    };
    unsafe {
        SetTextColor(dc, text);
        SetBkColor(dc, back);
    }
    Some(brush(back))
}
/// Paints push buttons. None for anything else, such as check boxes.
pub fn button(h: &NMHDR, lp: isize) -> Option<isize> {
    let c = Wnd(h.hwndFrom);
    if h.code != NM_CUSTOMDRAW || class(c) != "Button" {
        return None;
    }
    let kind = style_of(c) & 0xf;
    if kind != BS_PUSHBUTTON as u32 && kind != BS_DEFPUSHBUTTON as u32 {
        return None;
    }
    let d = unsafe { &*(lp as *const NMCUSTOMDRAW) };
    if d.dwDrawStage != CDDS_PREPAINT {
        return Some(CDRF_DODEFAULT as isize);
    }
    let p = pal();
    let main = unsafe { GetPropW(c.0, PRIMARY) } as usize;
    let back = if main == ON_DEEP { p.deep } else { p.bg };
    let state = c.send(BM_GETSTATE, 0, 0) as u32;
    let (down, focus) = (state & BST_PUSHED != 0, state & BST_FOCUS != 0);
    let hot = d.uItemState & CDIS_HOT != 0;
    let on = c.enabled();
    let dpi = c.dpi();
    let r = c.client();
    let rad = scale(6, dpi);
    let ui = c.send(WM_QUERYUISTATE, 0, 0) as u32;
    gdi::fill(d.hdc, &r, back);
    let ink = if main != 0 && on {
        let fill = match () {
            _ if main == ON_DEEP && !p.contrast => {
                if down || hot {
                    rgb(98, 220, 214)
                } else {
                    p.tide
                }
            }
            _ if down || hot => p.accent_hot,
            _ => p.accent,
        };
        round(d.hdc, &r, rad, fill);
        if main == ON_DEEP && !p.contrast {
            p.deep
        } else {
            p.on_accent
        }
    } else {
        let fill = match () {
            _ if !on => p.bg,
            _ if down => p.track,
            _ if hot => p.soft,
            _ => p.bg,
        };
        round(d.hdc, &r, rad, fill);
        ring(
            d.hdc,
            &r,
            rad,
            if on && !p.contrast {
                rgb(188, 203, 207)
            } else {
                p.line
            },
            1,
        );
        if on {
            p.text
        } else if p.contrast {
            unsafe { GetSysColor(COLOR_GRAYTEXT) }
        } else {
            rgb(140, 155, 160)
        }
    };
    if focus && ui & UISF_HIDEFOCUS == 0 {
        let g = scale(2, dpi);
        let i = rect(g, g, r.right - 2 * g, r.bottom - 2 * g);
        ring(d.hdc, &i, rad - g, ink, 1.max(scale(1, dpi)));
    }
    let mut how = DT_SINGLELINE | DT_VCENTER | DT_CENTER;
    if ui & UISF_HIDEACCEL != 0 {
        how |= DT_HIDEPREFIX;
    }
    let f = font(dpi, if main != 0 { Face::Strong } else { Face::Body });
    text(d.hdc, f, &c.text(), r, ink, how);
    Some(CDRF_SKIPDEFAULT as isize)
}

/// Replaces the folder tabs by words with a line under the chosen one.
pub fn tab_strip(tab: Wnd) {
    let d = tab.dpi();
    tab.send(
        TCM_SETPADDING,
        0,
        (scale(9, d) | scale(5, d) << 16) as isize,
    );
    unsafe { SetWindowSubclass(tab.0, Some(tab_proc), 1, 0) };
}
unsafe extern "system" fn tab_proc(
    h: HWND,
    msg: u32,
    wp: usize,
    lp: isize,
    _: usize,
    _: usize,
) -> isize {
    let w = Wnd(h);
    match msg {
        WM_ERASEBKGND => 1,
        WM_PAINT => {
            let (p, dpi) = (pal(), w.dpi());
            gdi::paint_buffered(w, |dc, r| {
                gdi::fill(dc, &r, p.bg);
                let cur = w.send(TCM_GETCURSEL, 0, 0);
                let focus =
                    GetFocus() == h && w.send(WM_QUERYUISTATE, 0, 0) as u32 & UISF_HIDEFOCUS == 0;
                let mut low = 0;
                for n in 0..w.send(TCM_GETITEMCOUNT, 0, 0) {
                    let mut i = zero::<RECT>();
                    w.send(TCM_GETITEMRECT, n as usize, &mut i as *mut _ as isize);
                    let mut b = [0u16; 64];
                    let mut t = TCITEMW {
                        mask: TCIF_TEXT,
                        pszText: b.as_mut_ptr(),
                        cchTextMax: b.len() as i32,
                        ..zero()
                    };
                    w.send(TCM_GETITEMW, n as usize, &mut t as *mut _ as isize);
                    let on = n == cur;
                    let f = font(dpi, if on { Face::Strong } else { Face::Body });
                    let how = DT_SINGLELINE | DT_VCENTER | DT_CENTER | DT_NOPREFIX;
                    text(
                        dc,
                        f,
                        &from_wide(&b),
                        i,
                        if on { p.accent } else { p.muted },
                        how,
                    );
                    low = low.max(i.bottom);
                    if on {
                        let z = scale(3, dpi);
                        let g = scale(4, dpi);
                        let u = rect(i.left + g, i.bottom - z, i.right - i.left - 2 * g, z);
                        round(dc, &u, z / 2, p.accent);
                        if focus {
                            ring(
                                dc,
                                &rect(i.left, i.top, i.right - i.left, i.bottom - i.top - z),
                                z,
                                p.accent,
                                1,
                            );
                        }
                    }
                }
                gdi::fill(dc, &rect(0, low, r.right, 1), p.line);
            });
            0
        }
        _ => DefSubclassProc(h, msg, wp, lp),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    /// WCAG contrast of two colours.
    fn ratio(a: u32, b: u32) -> f64 {
        let l = |c: u32| {
            let f = |v: u32| {
                let s = (v & 255) as f64 / 255.0;
                if s <= 0.03928 {
                    s / 12.92
                } else {
                    ((s + 0.055) / 1.055).powf(2.4)
                }
            };
            0.2126 * f(c) + 0.7152 * f(c >> 8) + 0.0722 * f(c >> 16)
        };
        let (a, b) = (l(a) + 0.05, l(b) + 0.05);
        a.max(b) / a.min(b)
    }
    #[test]
    fn words_can_be_read() {
        let p = OWN;
        for (n, f, b) in [
            ("text", p.text, p.pick),
            ("muted", p.muted, p.bg),
            ("muted on a chosen row", p.muted, p.pick),
            ("muted on soft", p.muted, p.soft),
            ("button", p.on_accent, p.accent),
            ("panel", p.deep_text, p.deep_pick),
            ("panel heads", p.deep_muted, p.deep),
            ("panel counts", p.deep_muted, p.deep_pick),
            ("add button", p.deep, p.tide),
            ("done", p.ok, p.pick),
            ("failed", p.bad, p.pick),
            ("accent", p.accent, p.pick),
        ] {
            assert!(ratio(f, b) >= 4.5, "{n}: {:.2}", ratio(f, b));
        }
    }
    #[test]
    fn colours_change_byte_order() {
        assert_eq!(argb(rgb(1, 2, 3), 255), 0xff01_0203);
    }
}
