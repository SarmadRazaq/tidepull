//! Shared speed limit (token bucket).
use crate::util::lock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

pub struct Limiter {
    /// Bytes per second; 0 = no limit.
    rate: AtomicU64,
    bucket: Mutex<Bucket>,
}
struct Bucket {
    tokens: f64,
    at: Instant,
}

/// Tokens that may pile up while idle, in seconds of the rate.
const BURST_SECS: f64 = 0.2;
/// Longest sleep between checks for cancellation and rate changes.
const MAX_SLEEP: Duration = Duration::from_millis(50);

impl Limiter {
    pub fn new(rate: Option<u64>) -> Self {
        Limiter {
            rate: AtomicU64::new(rate.unwrap_or(0)),
            bucket: Mutex::new(Bucket {
                tokens: 0.0,
                at: Instant::now(),
            }),
        }
    }
    pub fn set(&self, rate: Option<u64>) {
        let mut b = lock(&self.bucket);
        self.rate.store(rate.unwrap_or(0), Ordering::Relaxed);
        b.tokens = 0.0;
        b.at = Instant::now();
    }

    /// Takes up to `want` tokens now; 0 = none available yet.
    fn take(&self, want: u64, now: Instant) -> u64 {
        let rate = self.rate.load(Ordering::Relaxed);
        if rate == 0 {
            return want;
        }
        let mut b = lock(&self.bucket);
        let burst = (rate as f64 * BURST_SECS).max(1.0);
        let dt = now.saturating_duration_since(b.at).as_secs_f64();
        b.at = b.at.max(now);
        b.tokens = (b.tokens + dt * rate as f64).min(burst);
        // Small helpings, so many connections get a similar share.
        let helping = ((burst / 4.0) as u64).max(1);
        let n = want.min(helping).min(b.tokens as u64);
        b.tokens -= n as f64;
        n
    }

    /// For bytes that somebody else has received.
    pub fn charge(&self, n: u64) {
        let rate = self.rate.load(Ordering::Relaxed);
        if n > 0 && rate != 0 {
            // A little debt is enough to share; more would only stop the others for long.
            let mut b = lock(&self.bucket);
            b.tokens = (b.tokens - n as f64).max(-(rate as f64));
        }
    }

    pub fn refund(&self, n: u64) {
        if n > 0 && self.rate.load(Ordering::Relaxed) != 0 {
            lock(&self.bucket).tokens += n as f64;
        }
    }
}

/// Waits until every limiter allows some bytes. `None` once `cancelled`.
pub fn acquire(limiters: &[&Limiter], want: u64, cancelled: &dyn Fn() -> bool) -> Option<u64> {
    loop {
        if cancelled() {
            return None;
        }
        let now = Instant::now();
        let mut n = want;
        let mut got: Vec<u64> = Vec::with_capacity(limiters.len());
        for l in limiters {
            n = l.take(n, now);
            got.push(n);
            if n == 0 {
                break;
            }
        }
        for (l, g) in limiters.iter().zip(&got) {
            l.refund(g - n);
        }
        if n > 0 {
            return Some(n);
        }
        let slowest = limiters
            .iter()
            .map(|l| l.rate.load(Ordering::Relaxed))
            .filter(|r| *r > 0)
            .min()
            .unwrap_or(1000);
        // About one helping, but never a busy loop.
        let secs = (BURST_SECS / 4.0).max(1.0 / slowest as f64);
        std::thread::sleep(Duration::from_secs_f64(secs).min(MAX_SLEEP));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(limits: &[&Limiter], secs: f64) -> f64 {
        let l = limits;
        let t0 = Instant::now();
        let total = AtomicU64::new(0);
        std::thread::scope(|s| {
            for _ in 0..4 {
                s.spawn(|| {
                    while let Some(n) = acquire(l, 65_536, &|| t0.elapsed().as_secs_f64() > secs) {
                        total.fetch_add(n, Ordering::Relaxed);
                    }
                });
            }
        });
        total.load(Ordering::Relaxed) as f64 / t0.elapsed().as_secs_f64()
    }

    #[test]
    fn shared_rate_holds() {
        let r = run(&[&Limiter::new(None), &Limiter::new(Some(1_000_000))], 1.0);
        assert!((500_000.0..1_300_000.0).contains(&r), "{r}");
    }
    #[test]
    fn lower_limit_wins() {
        let r = run(
            &[&Limiter::new(Some(200_000)), &Limiter::new(Some(1_000_000))],
            1.0,
        );
        assert!((100_000.0..260_000.0).contains(&r), "{r}");
    }
    #[test]
    fn very_low_rate_still_moves() {
        let l = Limiter::new(Some(50));
        assert!(acquire(&[&l], 1000, &|| false).is_some());
    }
    #[test]
    fn waiting_can_be_cancelled() {
        // One byte a second: the first is a whole second away.
        let l = Limiter::new(Some(1));
        let t = Instant::now();
        let cancel = || t.elapsed() > Duration::from_millis(100);
        assert_eq!(acquire(&[&l], 1000, &cancel), None);
        assert!(cancel() && t.elapsed() < Duration::from_millis(600));
    }
    #[test]
    fn unlimited_is_immediate() {
        assert_eq!(acquire(&[&Limiter::new(None)], 5, &|| false), Some(5));
    }
}
