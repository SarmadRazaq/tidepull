//! In-memory DLGTEMPLATEEX builder. Coordinates are dialog units.
use super::{from_wide, gdi, wide};
use windows_sys::Win32::System::SystemServices::*;
use windows_sys::Win32::UI::Controls::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

#[derive(Clone, Debug)]
pub struct Item {
    pub id: i32,
    pub class: &'static str,
    pub text: String,
    pub style: u32,
    pub ex: u32,
    pub x: i16,
    pub y: i16,
    pub w: i16,
    pub h: i16,
}
#[derive(Clone, Debug)]
pub struct Template {
    pub title: String,
    pub w: i16,
    pub h: i16,
    pub style: u32,
    pub ex: u32,
    pub items: Vec<Item>,
}

const DS_SHELLFONT: i32 = DS_SETFONT | DS_FIXEDSYS;
pub const TAB: u32 = WS_TABSTOP;
pub const GROUP: u32 = WS_GROUP;
type R = (i16, i16, i16, i16);

impl Template {
    pub fn new(title: &str, w: i16, h: i16) -> Self {
        Template {
            title: title.into(),
            w,
            h,
            style: WS_POPUP | WS_CAPTION | WS_SYSMENU | DS_MODALFRAME as u32 | DS_SHELLFONT as u32,
            ex: 0,
            items: vec![],
        }
    }
    /// A borderless page hosted inside another dialog.
    pub fn page(w: i16, h: i16) -> Self {
        let mut t = Self::new("", w, h);
        t.style = WS_CHILD | DS_CONTROL as u32 | DS_SHELLFONT as u32;
        t.ex = WS_EX_CONTROLPARENT;
        t
    }
    /// A free-standing window with its own task bar button and minimise box.
    pub fn standalone(mut self) -> Self {
        self.style = (self.style & !(DS_MODALFRAME as u32)) | WS_MINIMIZEBOX;
        self.ex |= WS_EX_APPWINDOW;
        self
    }
    pub fn add(mut self, class: &'static str, id: i32, text: &str, style: u32, r: R) -> Self {
        self.items.push(Item {
            id,
            class,
            text: text.into(),
            style: style | WS_CHILD | WS_VISIBLE,
            ex: 0,
            x: r.0,
            y: r.1,
            w: r.2,
            h: r.3,
        });
        self
    }
    fn ex(mut self, ex: u32) -> Self {
        if let Some(i) = self.items.last_mut() {
            i.ex |= ex;
        }
        self
    }
    /// Hides the last control until code shows it.
    pub fn hidden(mut self) -> Self {
        if let Some(i) = self.items.last_mut() {
            i.style &= !WS_VISIBLE;
        }
        self
    }
    pub fn disabled(mut self) -> Self {
        if let Some(i) = self.items.last_mut() {
            i.style |= WS_DISABLED;
        }
        self
    }
    /// Single-line labels end in "…" when too long; taller ones wrap.
    pub fn label(self, id: i32, text: &str, r: R) -> Self {
        let s = if r.3 <= 12 {
            SS_LEFTNOWORDWRAP
        } else {
            SS_LEFT
        };
        self.add("Static", id, text, s, r)
    }
    /// Label for run-time values such as paths and addresses.
    pub fn value(self, id: i32, r: R) -> Self {
        self.add(
            "Static",
            id,
            "",
            SS_LEFTNOWORDWRAP | SS_ENDELLIPSIS | SS_NOPREFIX,
            r,
        )
    }
    pub fn path(self, id: i32, r: R) -> Self {
        self.add(
            "Static",
            id,
            "",
            SS_LEFTNOWORDWRAP | SS_PATHELLIPSIS | SS_NOPREFIX,
            r,
        )
    }
    /// Wrapping run-time text without mnemonics.
    pub fn para(self, id: i32, r: R) -> Self {
        self.add("Static", id, "", SS_LEFT | SS_NOPREFIX, r)
    }
    pub fn icon(self, id: i32, r: R) -> Self {
        self.add("Static", id, "", SS_ICON | SS_CENTERIMAGE, r)
    }
    pub fn line(self, r: R) -> Self {
        self.add("Static", -1, "", SS_ETCHEDHORZ, r)
    }
    pub fn edit(self, id: i32, style: u32, mut r: R) -> Self {
        // An edit box draws its text at the top, so it is 12 units high, centred in a 14-unit row.
        if r.3 == 14 {
            (r.1, r.3) = (r.1 + 1, 12);
        }
        self.add("Edit", id, "", ES_AUTOHSCROLL as u32 | TAB | style, r)
            .ex(WS_EX_CLIENTEDGE)
    }
    pub fn multiline(self, id: i32, style: u32, r: R) -> Self {
        let s = (ES_MULTILINE | ES_AUTOVSCROLL) as u32 | WS_VSCROLL | TAB | style;
        self.add("Edit", id, "", s, r).ex(WS_EX_CLIENTEDGE)
    }
    pub fn button(self, id: i32, text: &str, r: R) -> Self {
        self.add("Button", id, text, BS_PUSHBUTTON as u32 | TAB, r)
    }
    pub fn default(self, id: i32, text: &str, r: R) -> Self {
        self.add("Button", id, text, BS_DEFPUSHBUTTON as u32 | TAB, r)
    }
    pub fn check(self, id: i32, text: &str, r: R) -> Self {
        let m = if r.3 > 12 { BS_MULTILINE as u32 } else { 0 };
        self.add("Button", id, text, BS_AUTOCHECKBOX as u32 | TAB | m, r)
    }
    /// `first` starts a new radio group; the control after the group must be `GROUP` or a button.
    pub fn radio(self, id: i32, text: &str, first: bool, r: R) -> Self {
        let g = if first { GROUP | TAB } else { 0 };
        self.add("Button", id, text, BS_AUTORADIOBUTTON as u32 | g, r)
    }
    pub fn group(self, text: &str, r: R) -> Self {
        self.add("Button", -1, text, BS_GROUPBOX as u32 | GROUP, r)
    }
    pub fn combo(self, id: i32, r: R) -> Self {
        // Height counts the closed control; the drop-down part is added when building.
        self.add(
            "ComboBox",
            id,
            "",
            CBS_DROPDOWNLIST as u32 | WS_VSCROLL | TAB,
            r,
        )
    }
    pub fn list(self, id: i32, style: u32, r: R) -> Self {
        let s = LVS_REPORT | LVS_SHOWSELALWAYS | TAB | style;
        self.add("SysListView32", id, "", s, r).ex(WS_EX_CLIENTEDGE)
    }
    pub fn tabs(self, id: i32, r: R) -> Self {
        self.add("SysTabControl32", id, "", TAB | WS_CLIPSIBLINGS, r)
    }
    pub fn date(self, id: i32, time: bool, r: R) -> Self {
        let s = if time {
            DTS_TIMEFORMAT | DTS_UPDOWN
        } else {
            DTS_SHORTDATEFORMAT
        };
        self.add("SysDateTimePick32", id, "", s | TAB, r)
    }

    pub fn build(&self) -> Vec<u32> {
        let mut o: Vec<u16> = Vec::with_capacity(1024);
        fn d(o: &mut Vec<u16>, v: u32) {
            o.push(v as u16);
            o.push((v >> 16) as u16);
        }
        o.extend([1, 0xffff]);
        d(&mut o, 0);
        d(&mut o, self.ex);
        d(&mut o, self.style);
        o.push(self.items.len() as u16);
        o.extend([0, 0, self.w as u16, self.h as u16, 0, 0]);
        o.extend(wide(&self.title));
        let f = gdi::message_font_info();
        o.extend([f.points, 400, 0x0100]); // DEFAULT_CHARSET in the high byte, not italic
        o.extend(wide(&f.face));
        for i in &self.items {
            if !o.len().is_multiple_of(2) {
                o.push(0);
            }
            d(&mut o, 0);
            d(&mut o, i.ex);
            d(&mut o, i.style);
            let h = if i.class == "ComboBox" { 130 } else { i.h };
            o.extend([i.x as u16, i.y as u16, i.w as u16, h as u16]);
            d(&mut o, i.id as u32);
            o.extend(wide(i.class));
            o.extend(wide(&i.text));
            o.push(0);
        }
        if !o.len().is_multiple_of(2) {
            o.push(0);
        }
        o.chunks(2)
            .map(|c| c[0] as u32 | (c[1] as u32) << 16)
            .collect()
    }
}

/// Reads the id, class and text of every control back out of a built template.
#[cfg(test)]
pub fn parse(t: &[u32]) -> (String, Vec<(i32, String, String)>) {
    let w: Vec<u16> = t
        .iter()
        .flat_map(|v| [*v as u16, (*v >> 16) as u16])
        .collect();
    let sz = |p: &mut usize| {
        let s = from_wide(&w[*p..]);
        *p += s.encode_utf16().count() + 1;
        s
    };
    assert_eq!((w[0], w[1]), (1, 0xffff));
    let n = w[8] as usize;
    let mut p = 15;
    let title = sz(&mut p);
    p += 3;
    sz(&mut p);
    let mut out = vec![];
    for _ in 0..n {
        p += p % 2;
        p += 10;
        let id = (w[p] as u32 | (w[p + 1] as u32) << 16) as i32;
        p += 2;
        let class = sz(&mut p);
        let text = sz(&mut p);
        assert_eq!(w[p], 0);
        p += 1;
        out.push((id, class, text));
    }
    (title, out)
}
#[cfg(not(test))]
#[allow(dead_code)]
fn _keep(b: &[u16]) -> String {
    from_wide(b)
}

/// Layout faults: controls outside the dialog, overlapping, or too small for their text.
#[cfg(test)]
pub fn layout_faults(t: &Template) -> Vec<String> {
    let mut out = vec![];
    let m = gdi::DialogMeasure::new();
    for (n, i) in t.items.iter().enumerate() {
        if i.x < 0 || i.y < 0 || i.x + i.w > t.w || i.y + i.h > t.h {
            out.push(format!("{} '{}' leaves the dialog", i.id, i.text));
        }
        let container = |i: &Item| {
            i.class == "SysTabControl32"
                || (i.class == "Button" && i.style & 0xf == BS_GROUPBOX as u32)
        };
        let vis = |i: &Item| i.style & WS_VISIBLE != 0;
        for j in &t.items[n + 1..] {
            if container(i) || container(j) || !vis(i) || !vis(j) {
                continue;
            }
            if i.x < j.x + j.w && j.x < i.x + i.w && i.y < j.y + j.h && j.y < i.y + i.h {
                out.push(format!(
                    "{} '{}' overlaps {} '{}'",
                    i.id, i.text, j.id, j.text
                ));
            }
        }
        if i.text.is_empty() || !matches!(i.class, "Static" | "Button") {
            continue;
        }
        let kind = i.style & 0xf;
        let pad = match i.class {
            "Button" if kind == BS_AUTOCHECKBOX as u32 || kind == BS_AUTORADIOBUTTON as u32 => 12,
            "Button" => 6,
            _ => 0,
        };
        let (tw, th) = m.text(&i.text, i.w - pad, i.h > 12);
        if tw > i.w - pad || (th > i.h && i.h > 12) || i.h < 8 {
            out.push(format!(
                "{} '{}' needs {tw}x{th}, has {}x{}",
                i.id,
                i.text,
                i.w - pad,
                i.h
            ));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn round_trip_and_alignment() {
        let t = Template::new("Título", 100, 50)
            .label(-1, "a", (0, 0, 10, 8))
            .edit(5, 0, (0, 10, 50, 14))
            .default(1, "O&K", (0, 30, 50, 14));
        let (title, items) = parse(&t.build());
        assert_eq!(title, "Título");
        assert_eq!(items.len(), 3);
        assert_eq!(items[0], (-1, "Static".into(), "a".into()));
        assert_eq!(items[1].0, 5);
        assert_eq!(items[2], (1, "Button".into(), "O&K".into()));
    }
    #[test]
    fn faults_are_found() {
        let t = Template::new("", 60, 40)
            .button(1, "A very long caption indeed", (0, 0, 30, 14))
            .button(2, "B", (10, 5, 80, 14));
        assert_eq!(layout_faults(&t).len(), 3);
    }
}
