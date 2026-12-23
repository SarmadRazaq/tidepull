//! Segment table: who downloads which bytes. Pure logic, no I/O.

/// Smallest remainder worth splitting.
pub const MIN_SPLIT: u64 = 23_363;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Seg {
    pub id: u32,
    pub start: u64,
    /// Exclusive. `None` while the size is unknown.
    pub end: Option<u64>,
    /// Next byte to write; everything in `start..pos` is claimed.
    pub pos: u64,
    /// Bytes from `start` known to be flushed to the disk.
    pub synced: u64,
    /// Token of the connection working on it.
    pub owner: Option<u64>,
}

impl Seg {
    pub fn finished(&self) -> bool {
        self.end == Some(self.pos)
    }
    pub fn done(&self) -> u64 {
        self.pos - self.start
    }
    fn remaining(&self) -> Option<u64> {
        self.end.map(|e| e - self.pos)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NewSeg {
    pub id: u32,
    pub start: u64,
    pub end: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Assigned {
    pub id: u32,
    /// The table changed shape and must be saved before the connection starts.
    pub split: bool,
}

#[derive(Clone, Debug)]
pub struct Table {
    size: Option<u64>,
    segs: Vec<Seg>,
    next_id: u32,
}

impl Table {
    pub fn new(size: Option<u64>) -> Self {
        Table {
            size,
            segs: vec![Seg {
                id: 0,
                start: 0,
                end: size,
                pos: 0,
                synced: 0,
                owner: None,
            }],
            next_id: 1,
        }
    }

    /// Rebuilds a stored table. `None` if it does not cover the file exactly once.
    pub fn from_parts(size: Option<u64>, segs: Vec<Seg>, next_id: u32) -> Option<Self> {
        let mut at = 0;
        let last = segs.len().checked_sub(1)?;
        let mut ids = std::collections::HashSet::new();
        for (i, s) in segs.iter().enumerate() {
            if s.start != at || s.pos < s.start || s.id >= next_id || !ids.insert(s.id) {
                return None;
            }
            match s.end {
                Some(e) => {
                    // Only a zero-byte file may have an empty segment.
                    if e < s.pos || (e == s.start && size != Some(0)) {
                        return None;
                    }
                    at = e;
                }
                None if i == last && size.is_none() && i == 0 => {
                    return Some(Table {
                        size,
                        segs,
                        next_id,
                    })
                }
                None => return None,
            }
        }
        (size == Some(at)).then_some(Table {
            size,
            segs,
            next_id,
        })
    }

    pub fn size(&self) -> Option<u64> {
        self.size
    }
    pub fn segs(&self) -> &[Seg] {
        &self.segs
    }
    pub fn next_id(&self) -> u32 {
        self.next_id
    }
    pub fn get(&self, id: u32) -> Option<&Seg> {
        self.segs.iter().find(|s| s.id == id)
    }
    fn get_mut(&mut self, id: u32) -> Option<&mut Seg> {
        self.segs.iter_mut().find(|s| s.id == id)
    }
    fn owned(&mut self, id: u32, owner: u64) -> Option<&mut Seg> {
        self.get_mut(id).filter(|s| s.owner == Some(owner))
    }
    pub fn owns(&self, id: u32, owner: u64) -> bool {
        self.get(id).is_some_and(|s| s.owner == Some(owner))
    }
    pub fn downloaded(&self) -> u64 {
        self.segs.iter().map(Seg::done).sum()
    }
    pub fn remaining(&self) -> Option<u64> {
        self.size.map(|s| s.saturating_sub(self.downloaded()))
    }
    pub fn complete(&self) -> bool {
        self.segs.iter().all(Seg::finished)
    }

    /// Halves the segment with the most left to do (lowest start on ties).
    pub fn split(&mut self) -> Option<NewSeg> {
        let mut best: Option<(usize, u64)> = None;
        for (i, s) in self.segs.iter().enumerate() {
            if let Some(r) = s.remaining() {
                if r >= MIN_SPLIT && best.is_none_or(|(_, b)| r > b) {
                    best = Some((i, r));
                }
            }
        }
        let (i, r) = best?;
        let id = self.next_id;
        self.next_id = self.next_id.checked_add(1)?;
        let old = &mut self.segs[i];
        let mid = old.pos + r.div_ceil(2);
        let end = old.end?;
        old.end = Some(mid);
        self.segs.insert(
            i + 1,
            Seg {
                id,
                start: mid,
                end: Some(end),
                pos: mid,
                synced: 0,
                owner: None,
            },
        );
        Some(NewSeg {
            id,
            start: mid,
            end,
        })
    }

    /// Work for a connection: an unfinished segment nobody has, otherwise a split.
    pub fn assign(&mut self, owner: u64) -> Option<Assigned> {
        let free = self
            .segs
            .iter()
            .find(|s| s.owner.is_none() && !s.finished())
            .map(|s| s.id);
        let a = match free {
            Some(id) => Assigned { id, split: false },
            None => Assigned {
                id: self.split()?.id,
                split: true,
            },
        };
        self.get_mut(a.id)?.owner = Some(owner);
        Some(a)
    }

    /// Reserves up to `n` bytes at the segment's position. `None` if `owner` lost the
    /// segment; less than `n` if the segment was shortened by a split.
    pub fn claim(&mut self, id: u32, owner: u64, n: u64) -> Option<u64> {
        let s = self.owned(id, owner)?;
        let n = s.remaining().map_or(n, |r| r.min(n));
        s.pos = s.pos.checked_add(n)?;
        Some(n)
    }

    /// Gives back the last `n` claimed bytes (they could not be written).
    pub fn unclaim(&mut self, id: u32, owner: u64, n: u64) {
        if let Some(s) = self.owned(id, owner) {
            s.pos = s.pos.saturating_sub(n).max(s.start);
            s.synced = s.synced.min(s.pos - s.start);
        }
    }

    pub fn set_synced(&mut self, id: u32, owner: u64, len: u64) {
        if let Some(s) = self.owned(id, owner) {
            s.synced = len.min(s.pos - s.start);
        }
    }

    pub fn release(&mut self, owner: u64) {
        for s in &mut self.segs {
            if s.owner == Some(owner) {
                s.owner = None;
            }
        }
    }

    /// Forgets a segment's data.
    pub fn reset(&mut self, id: u32) {
        if let Some(s) = self.get_mut(id) {
            s.pos = s.start;
            s.synced = 0;
        }
    }

    /// A segment of unknown length ended: that is the size of the file.
    pub fn finish_open(&mut self, id: u32, owner: u64) -> Option<u64> {
        let s = self.owned(id, owner).filter(|s| s.end.is_none())?;
        s.end = Some(s.pos);
        self.size = Some(s.pos);
        self.size
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::util::testutil::Rng;

    fn check(t: &Table, size: u64, seed: u64) {
        let mut at = 0;
        for s in t.segs() {
            assert_eq!(s.start, at, "gap or overlap, seed {seed}");
            assert!(s.start <= s.pos && Some(s.pos) <= s.end, "seed {seed}");
            at = s.end.unwrap();
        }
        assert_eq!(at, size, "coverage, seed {seed}");
    }

    #[test]
    fn split_threshold() {
        assert_eq!(Table::new(Some(23_362)).split(), None);
        let mut t = Table::new(Some(23_363));
        assert_eq!(
            t.split(),
            Some(NewSeg {
                id: 1,
                start: 11_682,
                end: 23_363
            })
        );
        assert_eq!(t.split(), None);
    }

    #[test]
    fn split_prefers_largest_then_lowest() {
        let mut t = Table::new(Some(100_000));
        assert_eq!(t.split().unwrap().start, 50_000);
        assert_eq!(t.split().unwrap().start, 25_000); // tie: lowest
        assert_eq!(t.split().unwrap().start, 75_000); // now the largest
    }

    #[test]
    fn tiny_files() {
        let mut t = Table::new(Some(0));
        assert!(t.complete());
        assert_eq!(t.assign(1), None);
        let mut t = Table::new(Some(1));
        let a = t.assign(1).unwrap();
        assert!(!a.split);
        assert_eq!(t.assign(2), None);
        assert_eq!(t.claim(a.id, 1, 10), Some(1));
        assert!(t.complete());
    }

    #[test]
    fn unknown_size() {
        let mut t = Table::new(None);
        let a = t.assign(7).unwrap();
        assert_eq!(t.assign(8), None);
        assert_eq!(t.claim(a.id, 7, 1000), Some(1000));
        assert!(!t.complete());
        assert_eq!(t.finish_open(a.id, 7), Some(1000));
        assert!(t.complete());
        assert_eq!(t.size(), Some(1000));
    }

    #[test]
    fn lost_owner_cannot_claim() {
        let mut t = Table::new(Some(10));
        let a = t.assign(1).unwrap();
        t.release(1);
        assert_eq!(t.claim(a.id, 1, 5), None);
        assert_eq!(t.claim(99, 1, 5), None);
    }

    #[test]
    fn from_parts_rejects_bad_tables() {
        let s = |id, start, end: u64, pos| Seg {
            id,
            start,
            end: Some(end),
            pos,
            synced: 0,
            owner: None,
        };
        let ok = |size, v: Vec<Seg>| Table::from_parts(size, v, 10).is_some();
        assert!(ok(Some(10), vec![s(0, 0, 5, 1), s(1, 5, 10, 5)]));
        assert!(ok(Some(0), vec![s(0, 0, 0, 0)]));
        assert!(!ok(Some(10), vec![]));
        assert!(!ok(Some(10), vec![s(0, 0, 5, 1)]));
        assert!(!ok(Some(10), vec![s(0, 0, 5, 1), s(1, 6, 10, 6)]));
        assert!(!ok(Some(10), vec![s(0, 0, 5, 1), s(1, 4, 10, 4)]));
        assert!(!ok(Some(10), vec![s(0, 0, 5, 1), s(0, 5, 10, 5)]));
        assert!(!ok(Some(10), vec![s(0, 0, 10, 11)]));
        assert!(!ok(Some(10), vec![s(10, 0, 10, 0)]));
        assert!(!ok(None, vec![s(0, 0, 10, 0)]));
    }

    /// 10,000 random claim / split / fail / finish sequences.
    #[test]
    fn random_sequences() {
        let base = 0x71DE_9011_u64;
        for round in 0..10_000u64 {
            let seed = base.wrapping_add(round);
            let mut r = Rng(seed);
            let size = match r.below(8) {
                0 => r.below(3),
                1 => 23_360 + r.below(8),
                _ => 1 + r.below(400_000),
            };
            let cap = 1 + r.below(32) as usize;
            let mut t = Table::new(Some(size));
            let mut written = vec![(0u64, 0u64); 0];
            let mut live: Vec<(u64, u32)> = Vec::new();
            let mut token = 0u64;
            let mut steps = 0;
            while !t.complete() {
                steps += 1;
                assert!(steps < 100_000, "does not terminate, seed {seed}");
                // Randomness may only slow things down for a while.
                let op = if steps > 2_000 { 9 } else { r.below(10) };
                if live.is_empty() || (op < 3 && live.len() < cap) {
                    token += 1;
                    let before = t.clone();
                    if let Some(a) = t.assign(token) {
                        if a.split {
                            let new = t.get(a.id).unwrap().clone();
                            let old = before
                                .segs()
                                .iter()
                                .find(|s| s.start < new.start && s.end == new.end)
                                .unwrap();
                            let total = old.end.unwrap() - old.pos;
                            assert!(total >= MIN_SPLIT, "small split, seed {seed}");
                            let left = new.start - old.pos;
                            let right = new.end.unwrap() - new.start;
                            assert!(left - right <= 1, "uneven halves, seed {seed}");
                        }
                        live.push((token, a.id));
                    }
                    assert!(live.len() <= cap, "seed {seed}");
                } else if op == 3 {
                    let i = r.below(live.len() as u64) as usize;
                    let (tok, id) = live.swap_remove(i);
                    t.release(tok);
                    if r.below(4) == 0 {
                        let s = t.get(id).unwrap().clone();
                        written.retain(|w| w.0 < s.start || w.0 >= s.pos);
                        t.reset(id);
                    }
                    assert_eq!(t.claim(id, tok, 1), None, "seed {seed}");
                } else {
                    let i = r.below(live.len() as u64) as usize;
                    let (tok, id) = live[i];
                    let at = t.get(id).unwrap().pos;
                    let want = 1 + r.below(if steps > 2_000 { 1 << 20 } else { 30_000 });
                    let got = t.claim(id, tok, want).unwrap();
                    assert!(got <= want);
                    if got > 0 {
                        written.push((at, at + got));
                    }
                    if t.get(id).unwrap().finished() {
                        t.release(tok);
                        live.swap_remove(i);
                    }
                }
                check(&t, size, seed);
            }
            written.sort_unstable();
            let mut at = 0;
            for (a, b) in written {
                assert_eq!(a, at, "written twice or missed, seed {seed}");
                at = b;
            }
            assert_eq!(at, size, "seed {seed}");
        }
    }
}
