//! The local wall clock, for the time said under a message.

use std::time::{SystemTime, UNIX_EPOCH};

/// A moment as the clock here shows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Local {
    year: i32,
    month: i32,
    day: i32,
    hour: i32,
    minute: i32,
}

fn local(epoch: f64) -> Option<Local> {
    let seconds = epoch as libc::time_t;
    // SAFETY: all zeroes is a valid `tm`, and both calls only read `seconds` and write `tm`.
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    #[cfg(windows)]
    let read = unsafe { libc::localtime_s(&mut tm, &seconds) } == 0;
    #[cfg(not(windows))]
    let read = !unsafe { libc::localtime_r(&seconds, &mut tm) }.is_null();
    read.then_some(Local { year: tm.tm_year + 1900, month: tm.tm_mon + 1, day: tm.tm_mday, hour: tm.tm_hour, minute: tm.tm_min })
}

pub fn now() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64())
}

fn format(at: Local, today: Local) -> String {
    let time = format!("{}:{:02}", at.hour, at.minute);
    if (at.year, at.month, at.day) == (today.year, today.month, today.day) {
        time
    } else if at.year == today.year {
        format!("{}/{} {time}", at.month, at.day)
    } else {
        format!("{}/{}/{} {time}", at.year, at.month, at.day)
    }
}

/// The day of the calendar, counted from one long past.
fn day_number(at: Local) -> i64 {
    // Years begin in March here, so that a leap day is a year's last.
    let (year, month) = if at.month <= 2 { (at.year - 1, at.month + 9) } else { (at.year, at.month - 3) };
    let year = i64::from(year);
    year * 365 + year.div_euclid(4) - year.div_euclid(100) + year.div_euclid(400) + i64::from((153 * month + 2) / 5) + i64::from(at.day)
}

/// How many midnights lie between a moment and now; none for a moment that is not known.
pub fn days_ago(epoch: f64, now: f64) -> Option<i64> {
    if epoch <= 0.0 {
        return None;
    }
    Some(day_number(local(now)?) - day_number(local(epoch)?))
}

/// `9:05` today, with the date before it otherwise; nothing for a moment that is not known.
pub fn said(epoch: f64) -> Option<String> {
    if epoch <= 0.0 {
        return None;
    }
    Some(format(local(epoch)?, local(now())?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn days_are_counted_by_the_calendar() {
        let at = |year, month, day| Local { year, month, day, hour: 0, minute: 0 };
        assert_eq!(day_number(at(2027, 1, 1)) - day_number(at(2026, 12, 31)), 1);
        assert_eq!(day_number(at(2028, 3, 1)) - day_number(at(2028, 2, 28)), 2);
        assert_eq!(day_number(at(2027, 1, 1)) - day_number(at(2026, 1, 1)), 365);
        assert_eq!(days_ago(now(), now()), Some(0));
        assert_eq!(days_ago(0.0, now()), None);
    }

    #[test]
    fn the_date_is_said_only_for_another_day() {
        let today = Local { year: 2026, month: 12, day: 17, hour: 23, minute: 0 };
        assert_eq!(format(Local { hour: 9, minute: 5, ..today }, today), "9:05");
        assert_eq!(format(Local { day: 16, ..today }, today), "12/16 23:00");
        assert_eq!(format(Local { year: 2025, ..today }, today), "2025/12/17 23:00");
        assert!(said(0.0).is_none() && said(now()).is_some());
    }
}
