//! Encrypts credentials for the current Windows user (DPAPI).
use crate::util::{hex, unhex};
use dm_api::{Credentials, EngineError, Secret, SiteCookies};
use serde::{de::DeserializeOwned, Serialize};
use windows_sys::Win32::Foundation::LocalFree;
use windows_sys::Win32::Security::Cryptography::{
    CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
};

/// Copies a DPAPI output buffer, wipes it and frees it.
///
/// # Safety
/// `b` must be the output of a successful DPAPI call.
unsafe fn take(b: CRYPT_INTEGER_BLOB) -> Vec<u8> {
    let s = std::slice::from_raw_parts_mut(b.pbData, b.cbData as usize);
    let v = s.to_vec();
    s.fill(0);
    LocalFree(b.pbData as _);
    v
}

fn call(data: &[u8], protect: bool) -> Result<Vec<u8>, EngineError> {
    let input = CRYPT_INTEGER_BLOB {
        cbData: u32::try_from(data.len())
            .map_err(|_| EngineError::InvalidInput("credentials too long".into()))?,
        pbData: data.as_ptr() as *mut u8,
    };
    let mut out = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: std::ptr::null_mut(),
    };
    let null = std::ptr::null();
    // SAFETY: the input outlives the call and is not written to; `take` runs only on success.
    unsafe {
        let ok = if protect {
            CryptProtectData(
                &input,
                null,
                null as _,
                null as _,
                null as _,
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out,
            )
        } else {
            CryptUnprotectData(
                &input,
                std::ptr::null_mut(),
                null as _,
                null as _,
                null as _,
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out,
            )
        };
        if ok == 0 || out.pbData.is_null() {
            return Err(EngineError::Io("could not protect credentials".into()));
        }
        Ok(take(out))
    }
}

pub fn seal(c: &Credentials) -> Result<String, EngineError> {
    seal_json(&(&c.user, &c.password.0))
}

pub fn open(sealed: &str) -> Option<Credentials> {
    open_json(sealed).map(|(user, password)| Credentials {
        user,
        password: Secret(password),
    })
}

pub fn seal_cookies(c: &[SiteCookies]) -> Result<String, EngineError> {
    let v: Vec<_> = c.iter().map(|c| (&c.url, &c.header.0)).collect();
    seal_json(&v)
}

pub fn open_cookies(sealed: &str) -> Option<Vec<SiteCookies>> {
    let v: Vec<(String, String)> = open_json(sealed)?;
    let make = |(url, header)| SiteCookies {
        url,
        header: Secret(header),
    };
    Some(v.into_iter().map(make).collect())
}

pub fn seal_json(v: &impl Serialize) -> Result<String, EngineError> {
    let mut plain = serde_json::to_vec(v)
        .map_err(|_| EngineError::Io("could not encode credentials".into()))?;
    let out = call(&plain, true);
    plain.fill(0);
    Ok(hex(&out?))
}

pub fn open_json<T: DeserializeOwned>(sealed: &str) -> Option<T> {
    let mut plain = call(&unhex(sealed)?, false).ok()?;
    let r = serde_json::from_slice(&plain).ok();
    plain.fill(0);
    r
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn round_trip() {
        let c = Credentials {
            user: "ann".into(),
            password: Secret("s3cret-é".into()),
        };
        let s = seal(&c).unwrap();
        assert!(!s.contains(&hex(b"s3cret")));
        assert_eq!(open(&s), Some(c));
        assert_eq!(open("00ff"), None);
        assert_eq!(open("nope"), None);
        assert_eq!(open(""), None);
    }
}
