/// The bytes of one format in the stand-in.
pub fn content(format: &str, size: u64) -> Vec<u8> {
    let seed = format
        .bytes()
        .fold(7u64, |a, b| a.wrapping_mul(31).wrapping_add(b as u64));
    let mut v: Vec<u8> = (0..size)
        .map(|i| (i.wrapping_mul(31) ^ (i / 251) ^ seed ^ (seed >> 8)) as u8)
        .collect();
    // Looks like a film.
    let head = b"\0\0\0\x18ftypisom\0\0\0\0isommp42";
    let n = head.len().min(v.len());
    v[..n].copy_from_slice(&head[..n]);
    v
}

pub const HEADER: &[u8] = b"\0\0\0\x1bftypHEADER OF A FILM...";
