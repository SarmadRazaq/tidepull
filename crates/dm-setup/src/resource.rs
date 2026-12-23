//! Reading resources of this program and writing them into others (build time only).
use crate::win::{patient, wide_path};
use std::io;
use std::path::Path;
use std::ptr::null_mut;
use std::time::Duration;
use windows_sys::core::PCWSTR;
use windows_sys::Win32::Foundation::{FreeLibrary, HMODULE};
use windows_sys::Win32::System::LibraryLoader::*;

pub const RT_ICON: u16 = 3;
pub const RT_RCDATA: u16 = 10;
pub const RT_GROUP_ICON: u16 = 14;
pub const RT_VERSION: u16 = 16;
pub const RT_MANIFEST: u16 = 24;
const ENGLISH_US: u16 = 0x409;

/// A resource type or name: a number or a text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Id {
    Number(u16),
    Text(Vec<u16>),
}
impl Id {
    pub fn text(s: &str) -> Id {
        Id::Text(crate::win::wide(s))
    }
    fn ptr(&self) -> PCWSTR {
        match self {
            Id::Number(n) => *n as usize as PCWSTR,
            Id::Text(t) => t.as_ptr(),
        }
    }
}
unsafe fn find(m: HMODULE, kind: u16, name: &Id) -> Option<&'static [u8]> {
    let r = FindResourceW(m, name.ptr(), kind as usize as PCWSTR);
    if r.is_null() {
        return None;
    }
    let (n, g) = (SizeofResource(m, r) as usize, LoadResource(m, r));
    let p = (!g.is_null()).then(|| LockResource(g) as *const u8)?;
    (!p.is_null()).then(|| std::slice::from_raw_parts(p, n))
}
/// A resource of the running program; it stays in memory as long as the program runs.
pub fn own(kind: u16, name: &Id) -> Option<&'static [u8]> {
    unsafe { find(null_mut(), kind, name) }
}
/// A resource of another program, which is not run.
pub fn of_file(exe: &Path, kind: u16, name: &Id) -> io::Result<Option<Vec<u8>>> {
    unsafe {
        let flags = LOAD_LIBRARY_AS_DATAFILE | LOAD_LIBRARY_AS_IMAGE_RESOURCE;
        let m = LoadLibraryExW(wide_path(exe).as_ptr(), null_mut(), flags);
        if m.is_null() {
            return Err(io::Error::last_os_error());
        }
        let r = find(m, kind, name).map(<[u8]>::to_vec);
        FreeLibrary(m);
        Ok(r)
    }
}
/// The four numbers of the version a program says it has.
pub fn file_version(exe: &Path) -> Option<[u16; 4]> {
    let v = of_file(exe, RT_VERSION, &Id::Number(1)).ok()??;
    let sign = 0xFEEF04BDu32.to_le_bytes();
    let at = v.windows(4).position(|w| w == sign)? + 8;
    let n = |i: usize| {
        Some(u16::from_le_bytes(
            v.get(at + i..at + i + 2)?.try_into().ok()?,
        ))
    };
    Some([n(2)?, n(0)?, n(6)?, n(4)?])
}
/// Adds or replaces resources and leaves all others, the manifest above all, as they are.
pub fn update(exe: &Path, items: &[(u16, Id, Vec<u8>)]) -> io::Result<()> {
    let all = || unsafe {
        let h = BeginUpdateResourceW(wide_path(exe).as_ptr(), 0);
        if h.is_null() {
            return Err(io::Error::last_os_error());
        }
        for (kind, name, data) in items {
            let (k, d) = (*kind as usize as PCWSTR, data.as_ptr() as *const _);
            if UpdateResourceW(h, k, name.ptr(), ENGLISH_US, d, data.len() as u32) == 0 {
                let e = io::Error::last_os_error();
                EndUpdateResourceW(h, 1);
                return Err(e);
            }
        }
        match EndUpdateResourceW(h, 0) {
            // A virus scanner holding the file shows as "cannot open" here.
            0 => Err(match io::Error::last_os_error() {
                e if e.raw_os_error() == Some(110) => io::Error::from_raw_os_error(32),
                e => e,
            }),
            _ => Ok(()),
        }
    };
    patient(Duration::from_secs(10), all)
}

/// Turns an .ico file into the resources Windows expects: the pictures and a directory.
pub fn icon_resources(ico: &[u8]) -> Option<Vec<(u16, Id, Vec<u8>)>> {
    let u16_at = |i: usize| Some(u16::from_le_bytes(ico.get(i..i + 2)?.try_into().ok()?));
    let u32_at = |i: usize| Some(u32::from_le_bytes(ico.get(i..i + 4)?.try_into().ok()?) as usize);
    let n = u16_at(4)?;
    if (u16_at(0)?, u16_at(2)?) != (0, 1) || n == 0 || n > 64 {
        return None;
    }
    let mut group = ico.get(..6)?.to_vec();
    let mut out = vec![];
    for i in 0..n {
        let e = 6 + 16 * i as usize;
        let (len, at) = (u32_at(e + 8)?, u32_at(e + 12)?);
        let id = i + 1;
        group.extend(ico.get(e..e + 12)?);
        group.extend(id.to_le_bytes());
        out.push((
            RT_ICON,
            Id::Number(id),
            ico.get(at..at.checked_add(len)?)?.to_vec(),
        ));
    }
    out.push((RT_GROUP_ICON, Id::Number(1), group));
    Some(out)
}

/// The VS_VERSIONINFO structure.
pub fn version_info(version: &str, about: &str, file: &str) -> Vec<u8> {
    let mut n = version
        .split(['.', '-', '+'])
        .map(|p| p.parse::<u16>().unwrap_or(0));
    let mut next = || n.next().unwrap_or(0) as u32;
    let (ms, ls) = (next() << 16 | next(), next() << 16 | next());
    let fixed: Vec<u8> = [
        0xFEEF04BD, 0x10000, ms, ls, ms, ls, 0x3F, 0, 0x40004, 1, 0, 0, 0,
    ]
    .iter()
    .flat_map(|v: &u32| v.to_le_bytes())
    .collect();
    let text = |k: &str, v: &str| {
        let b: Vec<u8> = crate::win::wide(v)
            .iter()
            .flat_map(|c| c.to_le_bytes())
            .collect();
        node(k, b.len() / 2, 1, &b, &[])
    };
    let strings = [
        text("CompanyName", "Tidepull"),
        text("FileDescription", about),
        text("FileVersion", version),
        text("InternalName", file),
        text("OriginalFilename", file),
        text("ProductName", "Tidepull"),
        text("ProductVersion", version),
    ];
    let table = node("040904B0", 0, 1, &[], &strings);
    let lang = node("Translation", 4, 0, &0x04B0_0409u32.to_le_bytes(), &[]);
    let kids = [
        node("StringFileInfo", 0, 1, &[], &[table]),
        node("VarFileInfo", 0, 1, &[], &[lang]),
    ];
    node("VS_VERSION_INFO", fixed.len(), 0, &fixed, &kids)
}
fn node(key: &str, value_len: usize, kind: u16, value: &[u8], kids: &[Vec<u8>]) -> Vec<u8> {
    fn pad(b: &mut Vec<u8>) {
        b.resize(b.len().next_multiple_of(4), 0);
    }
    let mut b = vec![0, 0];
    b.extend((value_len as u16).to_le_bytes());
    b.extend(kind.to_le_bytes());
    b.extend(crate::win::wide(key).iter().flat_map(|c| c.to_le_bytes()));
    pad(&mut b);
    b.extend(value);
    for k in kids {
        pad(&mut b);
        b.extend(k);
    }
    let n = (b.len() as u16).to_le_bytes();
    b[..2].copy_from_slice(&n);
    b
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn icons() {
        let mut ico = vec![
            0, 0, 1, 0, 1, 0, 16, 16, 0, 0, 1, 0, 32, 0, 3, 0, 0, 0, 22, 0, 0, 0,
        ];
        ico.extend([7, 8, 9]);
        let r = icon_resources(&ico).unwrap();
        assert_eq!(r[0], (RT_ICON, Id::Number(1), vec![7, 8, 9]));
        assert_eq!(r[1].2.len(), 6 + 14);
        assert!(icon_resources(&ico[..24]).is_none());
        assert!(icon_resources(b"MZ").is_none());
    }
}
