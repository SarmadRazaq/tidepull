//! Queue schedules. Pure logic on local wall-clock time.
use crate::winfs::LocalTime;
use dm_api::{EngineError, QueueId, QueueInfo, Schedule};

/// A start without a stop time, and any stop time, counts for this many minutes, so it
/// is not missed when the PC wakes up a little late.
const GRACE_MIN: u16 = 5;

/// Days since 1970-01-01 (proleptic Gregorian).
fn day_number(y: u16, m: u8, d: u8) -> i64 {
    let (y, m, d) = (y as i64, m as i64, d as i64);
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// 0 = Monday. (Day 0 was a Thursday.)
fn weekday(day: i64) -> u8 {
    (day + 3).rem_euclid(7) as u8
}

fn applies(s: &Schedule, day: i64) -> bool {
    match s.once_date {
        Some((y, m, d)) => day_number(y, m, d) == day,
        None => s.days >> weekday(day) & 1 == 1,
    }
}

/// The scheduled start that should be running now, if any. The key names that one
/// occurrence, so that it is carried out only once.
pub fn due_start(s: &Schedule, now: LocalTime) -> Option<String> {
    let start = s.start_min.filter(|_| s.enabled)?;
    let today = day_number(now.year, now.month, now.day);
    let key = |day: i64| Some(format!("{day}:{start}"));
    let since = |day: i64| (today - day) * 1440 + now.minute as i64 - start as i64;
    let length = match s.stop_min {
        Some(stop) if stop > start => stop - start,
        // Past midnight, or a full day when both are equal.
        Some(stop) => stop + 1440 - start,
        None => GRACE_MIN,
    } as i64;
    [today, today - 1]
        .into_iter()
        .find(|d| applies(s, *d) && (0..length).contains(&since(*d)))
        .and_then(key)
}

/// The scheduled stop that has just been reached, if any.
pub fn due_stop(s: &Schedule, now: LocalTime) -> Option<String> {
    let stop = s.stop_min.filter(|_| s.enabled)?;
    let today = day_number(now.year, now.month, now.day);
    let late = now.minute as i64 - stop as i64;
    // A stop at or before the start belongs to the start of the day before.
    let belongs = match s.start_min {
        Some(start) if stop <= start => today - 1,
        _ => today,
    };
    ((0..GRACE_MIN as i64).contains(&late) && applies(s, belongs))
        .then(|| format!("{today}:{stop}"))
}

pub fn main_queue() -> QueueInfo {
    QueueInfo {
        id: QueueId(0),
        name: "Main download queue".into(),
        max_active: 4,
        running: false,
        schedule: Schedule {
            enabled: false,
            start_min: None,
            stop_min: None,
            days: 0x7f,
            once_date: None,
        },
    }
}

pub fn check(mut q: QueueInfo) -> Result<QueueInfo, EngineError> {
    let bad = |m: &str| Err(EngineError::InvalidInput(m.into()));
    q.name = q.name.trim().to_string();
    if q.name.is_empty() || q.name.chars().count() > 100 || q.name.chars().any(char::is_control) {
        return bad("queue name");
    }
    if !(1..=32).contains(&q.max_active) {
        return bad("downloads at the same time");
    }
    let s = &q.schedule;
    if s.start_min.is_some_and(|m| m >= 1440) || s.stop_min.is_some_and(|m| m >= 1440) {
        return bad("time");
    }
    if s.days > 0x7f {
        return bad("days");
    }
    if let Some((y, m, d)) = s.once_date {
        let leap = y % 4 == 0 && (y % 100 != 0 || y % 400 == 0);
        let last = match m {
            2 => 28 + leap as u8,
            4 | 6 | 9 | 11 => 30,
            _ => 31,
        };
        if !(1970..=9999).contains(&y) || !(1..=12).contains(&m) || !(1..=last).contains(&d) {
            return bad("date");
        }
    }
    Ok(q)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(day: u8, h: u16, m: u16) -> LocalTime {
        // 21 December 2026 is a Monday.
        LocalTime {
            year: 2026,
            month: 12,
            day,
            minute: h * 60 + m,
        }
    }
    fn plan(start: Option<u16>, stop: Option<u16>, days: u8) -> Schedule {
        Schedule {
            enabled: true,
            start_min: start,
            stop_min: stop,
            days,
            once_date: None,
        }
    }

    #[test]
    fn calendar() {
        assert_eq!(day_number(1970, 1, 1), 0);
        assert_eq!(day_number(2000, 3, 1), 11_017);
        assert_eq!(weekday(day_number(2026, 12, 21)), 0);
        assert_eq!(weekday(day_number(2024, 2, 29)), 3);
    }

    #[test]
    fn window() {
        let s = plan(Some(540), Some(600), 0b1); // Mondays 9-10
        assert!(due_start(&s, at(21, 8, 59)).is_none());
        let k = due_start(&s, at(21, 9, 0)).unwrap();
        assert_eq!(due_start(&s, at(21, 9, 59)), Some(k));
        assert!(due_start(&s, at(21, 10, 0)).is_none());
        assert!(due_start(&s, at(22, 9, 30)).is_none());
        assert!(due_stop(&s, at(21, 10, 0)).is_some());
        assert!(due_stop(&s, at(21, 10, 5)).is_none());
        assert!(due_stop(&s, at(22, 10, 0)).is_none());
        let mut off = s;
        off.enabled = false;
        assert!(due_start(&off, at(21, 9, 0)).is_none());
        assert!(due_stop(&off, at(21, 10, 0)).is_none());
    }

    #[test]
    fn across_midnight() {
        let s = plan(Some(1380), Some(120), 0b1); // Monday 23:00 to Tuesday 02:00
        let k = due_start(&s, at(21, 23, 30)).unwrap();
        assert_eq!(due_start(&s, at(22, 1, 59)), Some(k));
        assert!(due_start(&s, at(22, 2, 0)).is_none());
        assert!(due_start(&s, at(21, 1, 0)).is_none());
        assert!(due_stop(&s, at(22, 2, 0)).is_some());
        assert!(due_stop(&s, at(21, 2, 0)).is_none());
    }

    #[test]
    fn no_stop_and_single_date() {
        let s = plan(Some(540), None, 0x7f);
        assert!(due_start(&s, at(21, 9, 4)).is_some());
        assert!(due_start(&s, at(21, 9, 5)).is_none());
        let mut s = plan(Some(540), Some(600), 0);
        s.once_date = Some((2026, 12, 22));
        assert!(due_start(&s, at(22, 9, 0)).is_some());
        assert!(due_start(&s, at(21, 9, 0)).is_none());
    }

    #[test]
    fn validation() {
        assert!(check(main_queue()).is_ok());
        let t = |f: &dyn Fn(&mut QueueInfo)| {
            let mut q = main_queue();
            f(&mut q);
            check(q).is_err()
        };
        assert!(t(&|q| q.name = " ".into()));
        assert!(t(&|q| q.max_active = 0));
        assert!(t(&|q| q.schedule.start_min = Some(1440)));
        assert!(t(&|q| q.schedule.days = 0x80));
        assert!(t(&|q| q.schedule.once_date = Some((2026, 2, 29))));
        assert!(!t(&|q| q.schedule.once_date = Some((2028, 2, 29))));
    }
}
