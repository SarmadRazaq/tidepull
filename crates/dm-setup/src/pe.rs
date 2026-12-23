//! Reads which DLLs a program needs before it starts.
//!
//! Windows looks for those in the program's own folder first, unless they are "known DLLs".
//! A setup program runs from the Downloads folder, where anything may lie, so its imports
//! must all be known ones. comctl32 comes from the side-by-side store named in the manifest.
const SAFE: &[&str] = &[
    "advapi32.dll",
    "combase.dll",
    "comdlg32.dll",
    "gdi32.dll",
    "kernel32.dll",
    "msvcrt.dll",
    "ole32.dll",
    "oleaut32.dll",
    "rpcrt4.dll",
    "sechost.dll",
    "shell32.dll",
    "shlwapi.dll",
    "user32.dll",
    "ws2_32.dll",
    // Mapped into every process before anything else.
    "ntdll.dll",
    "comctl32.dll",
];
pub fn is_safe(dll: &str) -> bool {
    let d = dll.to_ascii_lowercase();
    // API sets are names for parts of system DLLs, resolved without looking at the disk.
    SAFE.contains(&&*d) || d.starts_with("api-ms-win-")
}
pub fn imports(b: &[u8]) -> Option<Vec<String>> {
    let u16_at = |i: usize| Some(u16::from_le_bytes(b.get(i..i + 2)?.try_into().ok()?) as usize);
    let u32_at = |i: usize| Some(u32::from_le_bytes(b.get(i..i + 4)?.try_into().ok()?) as usize);
    let pe = u32_at(0x3c)?;
    if b.get(pe..pe + 4)? != b"PE\0\0" || u16_at(pe + 24)? != 0x20b {
        return None; // only 64-bit programs
    }
    let (count, opt) = (u16_at(pe + 6)?, u16_at(pe + 20)?);
    let sections = pe + 24 + opt;
    let offset = |rva: usize| {
        (0..count).find_map(|i| {
            let s = sections + 40 * i;
            let (size, va, at) = (u32_at(s + 16)?, u32_at(s + 12)?, u32_at(s + 20)?);
            (va..va + size).contains(&rva).then(|| rva - va + at)
        })
    };
    let name = |rva| {
        let s = b.get(offset(rva)?..)?;
        let n = s.iter().position(|&c| c == 0)?;
        String::from_utf8(s[..n].to_vec()).ok()
    };
    let mut out = vec![];
    // Directory 1 is imports, 13 delay-loaded imports.
    for (dir, step, at) in [(1, 20, 12), (13, 32, 4)] {
        let rva = u32_at(pe + 24 + 112 + 8 * dir)?;
        if rva == 0 {
            continue;
        }
        let mut e = offset(rva)?;
        while u32_at(e + at)? != 0 {
            out.push(name(u32_at(e + at)?)?);
            e += step;
        }
    }
    Some(out)
}
