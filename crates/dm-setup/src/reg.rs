//! Registry of the current user. Nothing here can reach another hive for writing.
use crate::win::{from_wide, wide};
use std::io;
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::System::Registry::*;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Value {
    pub kind: u32,
    pub data: Vec<u8>,
}
impl Value {
    pub fn text(s: &str) -> Value {
        let data = wide(s).iter().flat_map(|c| c.to_le_bytes()).collect();
        Value { kind: REG_SZ, data }
    }
    pub fn number(n: u32) -> Value {
        Value {
            kind: REG_DWORD,
            data: n.to_le_bytes().into(),
        }
    }
    pub fn as_text(&self) -> Option<String> {
        let units = self.data.as_chunks::<2>().0.iter();
        let units: Vec<u16> = units.map(|c| u16::from_le_bytes(*c)).collect();
        (self.kind == REG_SZ || self.kind == REG_EXPAND_SZ).then(|| from_wide(&units))
    }
}
struct Key(HKEY);
impl Drop for Key {
    fn drop(&mut self) {
        unsafe { RegCloseKey(self.0) };
    }
}
fn ok(e: u32) -> io::Result<()> {
    match e {
        ERROR_SUCCESS => Ok(()),
        e => Err(io::Error::from_raw_os_error(e as i32)),
    }
}
/// Missing counts as done.
fn gone(e: u32) -> io::Result<()> {
    ok(if e == ERROR_FILE_NOT_FOUND { 0 } else { e })
}
fn open(hive: HKEY, key: &str, access: u32) -> Option<Key> {
    let mut k = null_mut();
    let r = unsafe { RegOpenKeyExW(hive, wide(key).as_ptr(), 0, access, &mut k) };
    (r == ERROR_SUCCESS).then_some(Key(k))
}
fn read(k: &Key, name: &str) -> Option<Value> {
    let name = wide(name);
    let (mut kind, mut n) = (0, 0u32);
    unsafe {
        let r = RegQueryValueExW(k.0, name.as_ptr(), null(), &mut kind, null_mut(), &mut n);
        ok(r).ok()?;
        let mut data = vec![0u8; n as usize];
        let p = data.as_mut_ptr();
        ok(RegQueryValueExW(
            k.0,
            name.as_ptr(),
            null(),
            &mut kind,
            p,
            &mut n,
        ))
        .ok()?;
        data.truncate(n as usize);
        Some(Value { kind, data })
    }
}
pub fn get(key: &str, name: &str) -> Option<Value> {
    read(&open(HKEY_CURRENT_USER, key, KEY_QUERY_VALUE)?, name)
}
pub fn get_text(key: &str, name: &str) -> Option<String> {
    get(key, name)?.as_text()
}
/// The only look at the machine-wide part: where browsers are installed.
pub fn machine_text(key: &str, name: &str) -> Option<String> {
    let k = open(HKEY_LOCAL_MACHINE, key, KEY_QUERY_VALUE | KEY_WOW64_64KEY)?;
    read(&k, name)?.as_text()
}
pub fn exists(key: &str) -> bool {
    open(HKEY_CURRENT_USER, key, KEY_QUERY_VALUE).is_some()
}
pub fn set(key: &str, name: &str, v: &Value) -> io::Result<()> {
    unsafe {
        let mut k = null_mut();
        let path = wide(key);
        let access = KEY_SET_VALUE;
        let (hive, none) = (HKEY_CURRENT_USER, null_mut());
        ok(RegCreateKeyExW(
            hive,
            path.as_ptr(),
            0,
            null(),
            0,
            access,
            null(),
            &mut k,
            none,
        ))?;
        let k = Key(k);
        let (p, n) = (v.data.as_ptr(), v.data.len() as u32);
        ok(RegSetValueExW(k.0, wide(name).as_ptr(), 0, v.kind, p, n))
    }
}
pub fn delete_value(key: &str, name: &str) -> io::Result<()> {
    match open(HKEY_CURRENT_USER, key, KEY_SET_VALUE) {
        Some(k) => gone(unsafe { RegDeleteValueW(k.0, wide(name).as_ptr()) }),
        None => Ok(()),
    }
}
pub fn delete_key(key: &str) -> io::Result<()> {
    if key.trim_end_matches('\\').matches('\\').count() < 2 {
        return Err(io::ErrorKind::InvalidInput.into()); // never a whole branch
    }
    gone(unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, wide(key).as_ptr()) })
}
pub fn values(key: &str) -> Option<Vec<(String, Value)>> {
    let k = open(HKEY_CURRENT_USER, key, KEY_QUERY_VALUE)?;
    let mut out = vec![];
    loop {
        let mut b = vec![0u16; 16384];
        let mut n = b.len() as u32;
        let (i, none) = (out.len() as u32, null_mut());
        let r = unsafe {
            RegEnumValueW(
                k.0,
                i,
                b.as_mut_ptr(),
                &mut n,
                null(),
                none,
                none as _,
                none as _,
            )
        };
        if r != ERROR_SUCCESS {
            return Some(out);
        }
        let name = from_wide(&b);
        let v = read(&k, &name)?;
        out.push((name, v));
    }
}
/// Removes a key that holds neither values nor keys.
pub fn delete_if_empty(key: &str) {
    let (mut keys, mut vals) = (1, 1);
    if let Some(k) = open(HKEY_CURRENT_USER, key, KEY_QUERY_VALUE) {
        let n = null_mut::<u32>();
        unsafe {
            RegQueryInfoKeyW(
                k.0,
                null_mut(),
                n,
                null(),
                &mut keys,
                n,
                n,
                &mut vals,
                n,
                n,
                n,
                null_mut(),
            )
        };
    }
    if (keys, vals) == (0, 0) {
        unsafe { RegDeleteKeyW(HKEY_CURRENT_USER, wide(key).as_ptr()) };
    }
}
