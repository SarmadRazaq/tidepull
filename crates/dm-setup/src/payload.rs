//! The files packed into the setup program: a resource holding a short index and the bytes.
use crate::safe::valid_rel;
use crate::{Fail, Res, APP_EXE, HOST_EXE, UNINSTALL_EXE};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub const NAME: &str = "PAYLOAD";
const MAGIC: &[u8] = b"TIDEPAK1";

#[derive(Serialize, Deserialize)]
struct Entry {
    path: String,
    size: u64,
    sha256: String,
}
#[derive(Serialize, Deserialize)]
struct Index {
    version: String,
    files: Vec<Entry>,
}
pub struct Payload<'a> {
    pub version: String,
    pub files: Vec<(String, &'a [u8])>,
}

impl Payload<'_> {
    pub fn has(&self, path: &str) -> bool {
        self.files.iter().any(|f| f.0 == path)
    }
}

pub fn sha256(b: &[u8]) -> String {
    let d = Sha256::digest(b);
    d.iter().map(|b| format!("{b:02x}")).collect()
}
/// What every installation must have.
pub fn missing(paths: &[&str]) -> Option<&'static str> {
    let need = [APP_EXE, HOST_EXE, UNINSTALL_EXE, r"extension\manifest.json"];
    need.into_iter().find(|n| !paths.contains(n))
}
pub fn pack(version: &str, files: &[(String, Vec<u8>)]) -> Vec<u8> {
    let entry = |(path, b): &(String, Vec<u8>)| Entry {
        path: path.clone(),
        size: b.len() as u64,
        sha256: sha256(b),
    };
    let index = Index {
        version: version.into(),
        files: files.iter().map(entry).collect(),
    };
    let index = serde_json::to_vec(&index).expect("plain data");
    let mut out = MAGIC.to_vec();
    out.extend((index.len() as u32).to_le_bytes());
    out.extend(index);
    for (_, b) in files {
        out.extend(b);
    }
    out
}
pub fn unpack(b: &[u8]) -> Res<Payload<'_>> {
    let bad = || Fail::new(1, "The setup file is damaged. Download it again.");
    let b = b.strip_prefix(MAGIC).ok_or_else(bad)?;
    let (n, b) = b.split_at_checked(4).ok_or_else(bad)?;
    let n = u32::from_le_bytes([n[0], n[1], n[2], n[3]]) as usize;
    let (index, mut b) = b.split_at_checked(n).ok_or_else(bad)?;
    let index: Index = serde_json::from_slice(index).map_err(|_| bad())?;
    let mut files: Vec<(String, &[u8])> = vec![];
    for e in index.files {
        let n = usize::try_from(e.size).map_err(|_| bad())?;
        let (data, rest) = b.split_at_checked(n).ok_or_else(bad)?;
        let twice = files.iter().any(|f| f.0.eq_ignore_ascii_case(&e.path));
        if !valid_rel(&e.path) || twice || sha256(data) != e.sha256 {
            return Err(bad());
        }
        files.push((e.path, data));
        b = rest;
    }
    let names: Vec<&str> = files.iter().map(|f| f.0.as_str()).collect();
    if !b.is_empty() || missing(&names).is_some() {
        return Err(bad());
    }
    Ok(Payload {
        version: index.version,
        files,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn files() -> Vec<(String, Vec<u8>)> {
        let f = |n: &str| (n.to_owned(), n.as_bytes().to_vec());
        vec![
            f(APP_EXE),
            f(HOST_EXE),
            f(UNINSTALL_EXE),
            f(r"extension\manifest.json"),
        ]
    }
    #[test]
    fn round_trip_and_damage() {
        let b = pack("1.2.3", &files());
        let p = unpack(&b).unwrap();
        assert_eq!((p.version.as_str(), p.files.len()), ("1.2.3", 4));
        assert_eq!(p.files[0].1, APP_EXE.as_bytes());
        for i in (0..b.len()).step_by(7) {
            let mut c = b.clone();
            c[i] ^= 0x20;
            // The version is the one field that no checksum covers.
            assert!(unpack(&c).is_err() || unpack(&c).unwrap().files == p.files);
            assert!(unpack(&b[..i]).is_err(), "cut at {i}");
        }
    }
    #[test]
    fn paths_that_lead_out() {
        for bad in [r"..\x", r"C:\x", "EXTENSION\\MANIFEST.JSON"] {
            let mut f = files();
            f.push((bad.into(), vec![1]));
            assert!(unpack(&pack("1", &f)).is_err(), "{bad}");
        }
        assert!(unpack(&pack("1", &files()[1..])).is_err());
    }
}
