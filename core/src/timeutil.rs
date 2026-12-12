//! Lightweight UTC/local date & time helpers without extra crates.

use std::time::{SystemTime, UNIX_EPOCH};

/// Seconds between Unix epoch (1970-01-01) and Apple reference date (2001-01-01).
pub const APPLE_EPOCH_OFFSET: f64 = 978_307_200.0;

pub fn now_unix() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

pub fn now_unix_secs() -> i64 {
    now_unix() as i64
}

/// Howard Hinnant's civil_from_days: days since 1970-01-01 -> (year, month 1..=12, day 1..=31).
pub fn civil_from_days(z: i64) -> (i32, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64; // [0, 146096]
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365; // [0, 399]
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100); // [0, 365]
    let mp = (5 * doy + 2) / 153; // [0, 11]
    let d = doy - (153 * mp + 2) / 5 + 1; // [1, 31]
    let m = if mp < 10 { mp + 3 } else { mp - 9 }; // [1, 12]
    let y = y + if m <= 2 { 1 } else { 0 };
    (y as i32, m as u32, d as u32)
}

/// Howard Hinnant's days_from_civil: (year, month 1..=12, day 1..=31) -> days since 1970-01-01.
pub fn days_from_civil(y: i32, m: u32, d: u32) -> i64 {
    let y = y as i64 - if m <= 2 { 1 } else { 0 };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = (y - era * 400) as u64; // [0, 399]
    let m = m as u64;
    let d = d as u64;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1; // [0, 365]
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy; // [0, 146096]
    era * 146_097 + doe as i64 - 719_468
}

/// Formats a Unix timestamp as ISO 8601 UTC (`YYYY-MM-DDTHH:MM:SSZ`).
pub fn format_iso8601_utc(unix_secs: f64) -> String {
    let secs = unix_secs.floor() as i64;
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let (y, m, d) = civil_from_days(days);
    let h = rem / 3600;
    let min = (rem % 3600) / 60;
    let s = rem % 60;
    format!("{y:04}-{m:02}-{d:02}T{h:02}:{min:02}:{s:02}Z")
}

/// Parses an ISO 8601 date-time string (`YYYY-MM-DDTHH:MM:SS[.fff][Z|±HH:MM]`) into Unix seconds.
pub fn parse_iso8601(raw: &str) -> Option<f64> {
    let s = raw.trim();
    if s.len() < 10 || s.starts_with("0001") {
        return None;
    }
    let y: i32 = s.get(0..4)?.parse().ok()?;
    let m: u32 = s.get(5..7)?.parse().ok()?;
    let d: u32 = s.get(8..10)?.parse().ok()?;
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    let days = days_from_civil(y, m, d);
    if s.len() < 19 {
        return Some((days * 86_400) as f64);
    }
    let h: i64 = s.get(11..13)?.parse().ok()?;
    let min: i64 = s.get(14..16)?.parse().ok()?;
    let sec: i64 = s.get(17..19)?.parse().ok()?;
    let rest = &s[19..];
    let mut frac = 0.0f64;
    let mut tz_part = rest;
    if let Some(after_dot) = rest.strip_prefix('.') {
        let digits_len = after_dot.bytes().take_while(|b| b.is_ascii_digit()).count();
        if digits_len > 0 {
            let digits = &after_dot[..digits_len];
            if let Ok(v) = digits.parse::<f64>() {
                frac = v / 10f64.powi(digits_len as i32);
            }
        }
        tz_part = &after_dot[digits_len..];
    }
    let mut offset_secs = 0i64;
    if let Some(sign_ch) = tz_part.chars().next() {
        if sign_ch == '+' || sign_ch == '-' {
            let sign = if sign_ch == '+' { 1 } else { -1 };
            let off = &tz_part[1..];
            let (oh, om) = if let Some((a, b)) = off.split_once(':') {
                (a.parse::<i64>().ok()?, b.get(0..2)?.parse::<i64>().ok()?)
            } else if off.len() >= 4 {
                (off[0..2].parse::<i64>().ok()?, off[2..4].parse::<i64>().ok()?)
            } else {
                (off.get(0..2).and_then(|x| x.parse::<i64>().ok()).unwrap_or(0), 0)
            };
            offset_secs = sign * (oh * 3600 + om * 60);
        }
    }
    let base = days * 86_400 + h * 3600 + min * 60 + sec - offset_secs;
    Some(base as f64 + frac)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LocalParts {
    pub year: i32,
    pub month: u32, // 1..=12
    pub day: u32,   // 1..=31
    pub hour: u32,  // 0..=23
    pub min: u32,
    pub sec: u32,
}

/// Converts a Unix timestamp to local calendar components via `localtime_r`.
pub fn local_parts(unix_secs: i64) -> LocalParts {
    unsafe {
        let t = unix_secs as libc::time_t;
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&t, &mut tm);
        LocalParts {
            year: tm.tm_year + 1900,
            month: (tm.tm_mon + 1).clamp(1, 12) as u32,
            day: tm.tm_mday.clamp(1, 31) as u32,
            hour: tm.tm_hour.clamp(0, 23) as u32,
            min: tm.tm_min.clamp(0, 59) as u32,
            sec: tm.tm_sec.clamp(0, 59) as u32,
        }
    }
}

/// Converts local calendar components to a Unix timestamp via `mktime`.
pub fn local_to_unix(year: i32, month: u32, day: u32, hour: u32, min: u32, sec: u32) -> i64 {
    unsafe {
        let mut tm: libc::tm = std::mem::zeroed();
        tm.tm_year = year - 1900;
        tm.tm_mon = month as i32 - 1;
        tm.tm_mday = day as i32;
        tm.tm_hour = hour as i32;
        tm.tm_min = min as i32;
        tm.tm_sec = sec as i32;
        tm.tm_isdst = -1;
        libc::mktime(&mut tm) as i64
    }
}

/// Parses `"YYYY-MM-DD HH:MM:SS"` in local time (Playback Reporting plugin format).
pub fn parse_local_sql(raw: &str) -> Option<i64> {
    let s = raw.trim();
    if s.len() < 19 {
        return None;
    }
    let y: i32 = s.get(0..4)?.parse().ok()?;
    let m: u32 = s.get(5..7)?.parse().ok()?;
    let d: u32 = s.get(8..10)?.parse().ok()?;
    let h: u32 = s.get(11..13)?.parse().ok()?;
    let min: u32 = s.get(14..16)?.parse().ok()?;
    let sec: u32 = s.get(17..19)?.parse().ok()?;
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    Some(local_to_unix(y, m, d, h, min, sec))
}

/// Local `YYYY-MM-DD` string.
pub fn local_iso_day(unix_secs: i64) -> String {
    let p = local_parts(unix_secs);
    format!("{:04}-{:02}-{:02}", p.year, p.month, p.day)
}

/// Local `YYYY-MM-DD HH:MM:SS` string.
pub fn local_sql_datetime(unix_secs: i64) -> String {
    let p = local_parts(unix_secs);
    format!("{:04}-{:02}-{:02} {:02}:{:02}:{:02}", p.year, p.month, p.day, p.hour, p.min, p.sec)
}

/// Local `YYYY-MM-DD HH:MM:SS.mmm` string (for playback log).
pub fn local_log_timestamp(unix: f64) -> String {
    let secs = unix.floor() as i64;
    let ms = ((unix - secs as f64) * 1000.0).clamp(0.0, 999.0) as u32;
    let p = local_parts(secs);
    format!("{:04}-{:02}-{:02} {:02}:{:02}:{:02}.{ms:03}", p.year, p.month, p.day, p.hour, p.min, p.sec)
}

/// Start of local day (00:00:00) for `unix_secs`.
pub fn start_of_local_day(unix_secs: i64) -> i64 {
    let p = local_parts(unix_secs);
    local_to_unix(p.year, p.month, p.day, 0, 0, 0)
}

/// Local day index (days since 1970-01-01 of local calendar date).
pub fn local_day_index(unix_secs: i64) -> i64 {
    let p = local_parts(unix_secs);
    days_from_civil(p.year, p.month, p.day)
}

/// Adds `delta_days` calendar days to a local-day start timestamp.
pub fn add_local_days(unix_secs: i64, delta_days: i64) -> i64 {
    let p = local_parts(unix_secs);
    let days = days_from_civil(p.year, p.month, p.day) + delta_days;
    let (y, m, d) = civil_from_days(days);
    local_to_unix(y, m, d, 0, 0, 0)
}

/// Adds `delta_months` calendar months to the first of the local month.
pub fn add_local_months_start(unix_secs: i64, delta_months: i32) -> i64 {
    let p = local_parts(unix_secs);
    let total = p.year * 12 + (p.month as i32 - 1) + delta_months;
    let y = total.div_euclid(12);
    let m = total.rem_euclid(12) as u32 + 1;
    local_to_unix(y, m, 1, 0, 0, 0)
}

pub fn italian_month_name(month: u32) -> &'static str {
    match month {
        1 => "Gennaio",
        2 => "Febbraio",
        3 => "Marzo",
        4 => "Aprile",
        5 => "Maggio",
        6 => "Giugno",
        7 => "Luglio",
        8 => "Agosto",
        9 => "Settembre",
        10 => "Ottobre",
        11 => "Novembre",
        12 => "Dicembre",
        _ => "",
    }
}

pub fn italian_month_year(unix_secs: i64) -> String {
    let p = local_parts(unix_secs);
    format!("{} {}", italian_month_name(p.month), p.year)
}

pub fn italian_date_long(unix_secs: i64) -> String {
    let p = local_parts(unix_secs);
    format!("{} {} {}", p.day, italian_month_name(p.month).to_lowercase(), p.year)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn iso_roundtrip() {
        let s = "2026-10-14T18:14:43Z";
        let ts = parse_iso8601(s).unwrap();
        assert_eq!(format_iso8601_utc(ts), s);
        let ts_frac = parse_iso8601("2026-10-14T18:14:43.5000000Z").unwrap();
        assert!((ts_frac - (ts + 0.5)).abs() < 1e-6);
    }
}
