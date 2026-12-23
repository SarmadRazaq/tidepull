//! Fonts, bitmaps, icons and image lists that free themselves.
use super::*;
use windows_sys::Win32::UI::HiDpi::SystemParametersInfoForDpi;

pub struct Font(pub HFONT);
impl Drop for Font {
    fn drop(&mut self) {
        unsafe { DeleteObject(self.0) };
    }
}
pub struct Icon(pub HICON);
impl Drop for Icon {
    fn drop(&mut self) {
        unsafe { DestroyIcon(self.0) };
    }
}
pub struct ImageList(pub HIMAGELIST);
impl Drop for ImageList {
    fn drop(&mut self) {
        unsafe { ImageList_Destroy(self.0) };
    }
}
impl ImageList {
    /// One empty picture, for controls that take their sizes from pictures.
    pub fn blank(px: i32) -> Self {
        let l = ImageList(unsafe { ImageList_Create(1.max(px), px, ILC_COLOR32 | ILC_MASK, 1, 1) });
        let i = icon_from_bgra(&vec![0; (px * px) as usize], px);
        unsafe { ImageList_ReplaceIcon(l.0, -1, i.0) };
        l
    }
}

fn message_logfont(dpi: u32) -> LOGFONTW {
    unsafe {
        let mut m: NONCLIENTMETRICSW = zero();
        m.cbSize = size_of::<NONCLIENTMETRICSW>() as u32;
        SystemParametersInfoForDpi(
            SPI_GETNONCLIENTMETRICS,
            m.cbSize,
            &mut m as *mut _ as *mut _,
            0,
            dpi,
        );
        m.lfMessageFont
    }
}
pub struct FontInfo {
    pub face: String,
    pub points: u16,
}
pub fn message_font_info() -> FontInfo {
    let f = message_logfont(96);
    let face = from_wide(&f.lfFaceName);
    let points = ((f.lfHeight.unsigned_abs() * 72 + 48) / 96) as u16;
    if face.is_empty() || points == 0 {
        return FontInfo {
            face: "Segoe UI".into(),
            points: 9,
        };
    }
    FontInfo { face, points }
}
/// The system's face at `tenths` of its usual size.
pub fn message_font_sized(dpi: u32, tenths: i32, weight: i32) -> Font {
    let mut f = message_logfont(dpi);
    f.lfHeight = f.lfHeight * tenths / 10;
    f.lfWeight = weight;
    Font(unsafe { CreateFontIndirectW(&f) })
}

/// Builds an icon from straight-alpha BGRA pixels, top row first.
pub fn icon_from_bgra(px: &[u32], n: i32) -> Icon {
    unsafe {
        let mut bi: BITMAPINFO = zero();
        bi.bmiHeader = BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: n,
            biHeight: -n,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            ..zero()
        };
        let mut bits = null_mut();
        let color = CreateDIBSection(null_mut(), &bi, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
        if color.is_null() || px.len() != (n * n) as usize {
            DeleteObject(color);
            return Icon(null_mut());
        }
        std::ptr::copy_nonoverlapping(px.as_ptr(), bits as *mut u32, px.len());
        // The mask is used only where alpha is not supported.
        let stride = ((n + 15) / 16 * 2) as usize;
        let mut m = vec![0u8; stride * n as usize];
        for (i, p) in px.iter().enumerate() {
            if p >> 24 < 128 {
                let (x, y) = (i % n as usize, i / n as usize);
                m[y * stride + x / 8] |= 0x80 >> (x % 8);
            }
        }
        let mask = CreateBitmap(n, n, 1, 1, m.as_ptr() as *const _);
        let ii = ICONINFO {
            fIcon: 1,
            xHotspot: 0,
            yHotspot: 0,
            hbmMask: mask,
            hbmColor: color,
        };
        let h = CreateIconIndirect(&ii);
        DeleteObject(color);
        DeleteObject(mask);
        Icon(h)
    }
}

/// Flicker-free painting: runs `f` on a memory bitmap, then copies it to the window.
pub fn paint_buffered(w: Wnd, f: impl FnOnce(HDC, RECT)) {
    unsafe {
        let mut ps = zero::<PAINTSTRUCT>();
        let dc = BeginPaint(w.0, &mut ps);
        let r = w.client();
        let (cw, ch) = (r.right.max(1), r.bottom.max(1));
        let mem = CreateCompatibleDC(dc);
        let bmp = CreateCompatibleBitmap(dc, cw, ch);
        let old = SelectObject(mem, bmp);
        f(mem, r);
        BitBlt(dc, 0, 0, cw, ch, mem, 0, 0, SRCCOPY);
        SelectObject(mem, old);
        DeleteObject(bmp);
        DeleteDC(mem);
        EndPaint(w.0, &ps);
    }
}
pub const fn rgb(r: u8, g: u8, b: u8) -> u32 {
    r as u32 | (g as u32) << 8 | (b as u32) << 16
}
pub fn fill(dc: HDC, r: &RECT, color: u32) {
    unsafe {
        let b = CreateSolidBrush(color);
        FillRect(dc, r, b);
        DeleteObject(b);
    }
}

/// Measures text in dialog units with the font the dialogs use.
#[cfg(test)]
pub struct DialogMeasure {
    dc: HDC,
    font: Font,
    old: HGDIOBJ,
    base: (i32, i32),
}
#[cfg(test)]
impl DialogMeasure {
    pub fn new() -> Self {
        unsafe {
            let dc = CreateCompatibleDC(null_mut());
            let font = message_font_sized(96, 10, 400);
            let old = SelectObject(dc, font.0);
            let s = wide("ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz");
            let mut z = zero::<SIZE>();
            GetTextExtentPoint32W(dc, s.as_ptr(), 52, &mut z);
            DialogMeasure {
                dc,
                font,
                old,
                base: ((z.cx / 26 + 1) / 2, z.cy),
            }
        }
    }
    pub fn text(&self, s: &str, w: i16, wrap: bool) -> (i16, i16) {
        let t = wide(s);
        let mut r = RECT {
            left: 0,
            top: 0,
            right: w as i32 * self.base.0 / 4,
            bottom: 0,
        };
        let f = DT_CALCRECT | if wrap { DT_WORDBREAK } else { DT_SINGLELINE };
        unsafe { DrawTextW(self.dc, t.as_ptr(), -1, &mut r, f) };
        (
            ((r.right * 4 + self.base.0 - 1) / self.base.0) as i16,
            ((r.bottom * 8 + self.base.1 - 1) / self.base.1) as i16,
        )
    }
}
#[cfg(test)]
impl Drop for DialogMeasure {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.old);
            DeleteDC(self.dc);
            let _ = &self.font;
        }
    }
}
