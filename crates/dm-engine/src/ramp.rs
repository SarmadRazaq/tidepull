//! How many connections to use. Pure logic; the caller supplies the clock.

pub const STEP_MS: u64 = 2_000;
pub const HARD_CAP: u8 = 32;
const BYTES_PER_CONNECTION: u64 = 10_240;

#[derive(Clone, Debug)]
pub struct Ramp {
    target: u8,
    raised_at: u64,
    learned_cap: u8,
}

/// Upper bound from the settings and from the work left.
pub fn effective(limit: u8, remaining: u64) -> u8 {
    (limit as u64)
        .min(remaining / BYTES_PER_CONNECTION)
        .clamp(1, HARD_CAP as u64) as u8
}

impl Ramp {
    pub fn new(now_ms: u64) -> Self {
        Ramp {
            target: 1,
            raised_at: now_ms,
            learned_cap: HARD_CAP,
        }
    }

    /// Current target. `all_receiving`: every open connection is receiving data.
    pub fn poll(
        &mut self,
        now_ms: u64,
        open: u8,
        all_receiving: bool,
        limit: u8,
        remaining: u64,
    ) -> u8 {
        let cap = effective(limit, remaining).min(self.learned_cap);
        if self.target < cap
            && all_receiving
            && open >= self.target
            && now_ms.saturating_sub(self.raised_at) >= STEP_MS
        {
            self.target = self.target.saturating_mul(2);
            self.raised_at = now_ms;
        }
        self.target = self.target.min(cap).max(1);
        self.target
    }

    /// The server refused an extra connection while `working` others carried on.
    pub fn refused(&mut self, working: u8) {
        self.learned_cap = self.learned_cap.min(working.max(1));
        self.target = self.target.min(self.learned_cap);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::util::testutil::Rng;
    const BIG: u64 = 1 << 40;

    #[test]
    fn doubles_every_two_seconds() {
        let mut r = Ramp::new(0);
        let mut seen = vec![(0, 1)];
        for t in (0..12_000).step_by(100) {
            let open = seen.last().unwrap().1;
            let n = r.poll(t, open, true, 24, BIG);
            if n != open {
                seen.push((t, n));
            }
        }
        assert_eq!(
            seen,
            [
                (0, 1),
                (2000, 2),
                (4000, 4),
                (6000, 8),
                (8000, 16),
                (10000, 24)
            ]
        );
    }

    #[test]
    fn waits_for_every_connection() {
        let mut r = Ramp::new(0);
        assert_eq!(r.poll(5000, 1, false, 8, BIG), 1);
        assert_eq!(r.poll(5000, 1, true, 8, BIG), 2);
        assert_eq!(r.poll(9000, 1, true, 8, BIG), 2);
        assert_eq!(r.poll(9000, 2, true, 8, BIG), 4);
    }

    #[test]
    fn refusal_lowers_the_cap() {
        let mut r = Ramp::new(0);
        r.poll(2000, 1, true, 8, BIG);
        r.poll(4000, 2, true, 8, BIG);
        r.refused(3);
        assert_eq!(r.poll(60_000, 3, true, 8, BIG), 3);
        r.refused(0);
        assert_eq!(r.poll(90_000, 1, true, 8, BIG), 1);
    }

    #[test]
    fn small_remainder() {
        assert_eq!(effective(8, 0), 1);
        assert_eq!(effective(8, 10_239), 1);
        assert_eq!(effective(8, 20_480), 2);
        assert_eq!(effective(0, BIG), 1);
        assert_eq!(effective(255, BIG), 32);
    }

    #[test]
    fn random_never_over_cap_or_too_fast() {
        for seed in 0..10_000u64 {
            let mut g = Rng(seed);
            let mut r = Ramp::new(0);
            let (mut now, mut last, mut raised) = (0, 1u8, 0);
            for _ in 0..40 {
                now += g.below(1500);
                let limit = 1 + g.below(40) as u8;
                let rem = g.below(500_000);
                if g.below(10) == 0 {
                    r.refused(g.below(8) as u8);
                }
                let n = r.poll(now, last, g.below(2) == 0, limit, rem);
                assert!(n >= 1 && n <= effective(limit, rem), "seed {seed}");
                if n > last {
                    assert!(now - raised >= STEP_MS && n <= last * 2, "seed {seed}");
                    raised = now;
                }
                last = n;
            }
        }
    }
}
