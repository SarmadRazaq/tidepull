//! Native messaging frames: a length in 4 bytes, native byte order, then that many bytes.
use dm_api::browser::MAX_MESSAGE;
use std::io::{self, Read, Write};

pub enum Got {
    Bytes(Vec<u8>),
    /// It has been read past, so the next one can follow.
    TooLong,
    /// The browser has closed the pipe, or it broke.
    End,
}

/// No browser sends more than this, so the stream is not what we think.
const ABSURD: u32 = 64 << 20;

pub fn read(r: &mut impl Read) -> Got {
    let mut n = [0; 4];
    // Waits for all four, however they arrive.
    if r.read_exact(&mut n).is_err() {
        return Got::End;
    }
    let n = u32::from_ne_bytes(n);
    if n as usize > MAX_MESSAGE {
        // With an absurd length the rest is read to the end of the stream.
        let rest = if n > ABSURD { u64::MAX } else { n as u64 };
        let gone = io::copy(&mut r.take(rest), &mut io::sink());
        return match gone {
            Ok(m) if m == rest || n > ABSURD => Got::TooLong,
            _ => Got::End,
        };
    }
    let mut b = vec![0; n as usize];
    match r.read_exact(&mut b) {
        Ok(()) => Got::Bytes(b),
        Err(_) => Got::End,
    }
}

pub fn write(w: &mut impl Write, b: &[u8]) -> io::Result<()> {
    let mut v = (b.len() as u32).to_ne_bytes().to_vec();
    v.extend(b);
    w.write_all(&v)?;
    w.flush()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Gives one byte at a time, as a slow pipe may.
    struct Drip<'a>(&'a [u8]);
    impl Read for Drip<'_> {
        fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
            match (self.0.split_first(), b.first_mut()) {
                (Some((x, rest)), Some(b)) => {
                    *b = *x;
                    self.0 = rest;
                    Ok(1)
                }
                _ => Ok(0),
            }
        }
    }
    #[test]
    fn partial_reads() {
        let mut v = vec![];
        write(&mut v, b"one").unwrap();
        write(&mut v, "zw\u{f6}lf".as_bytes()).unwrap();
        let mut d = Drip(&v);
        assert!(matches!(read(&mut d), Got::Bytes(b) if b == b"one"));
        assert!(matches!(read(&mut d), Got::Bytes(b) if b == "zw\u{f6}lf".as_bytes()));
        assert!(matches!(read(&mut d), Got::End));
    }
}
