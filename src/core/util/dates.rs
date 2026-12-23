//! Time: seconds, dates for people (Iran's calendar and clock), and back
use super::*;

pub fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

// ---------------------------------------------------------------- formatting
pub fn iso(ts: i64) -> String {
    if ts <= 0 {
        return String::new();
    }
    let (y, mo, d, h, mi, se) = civil(ts);
    format!("{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z", y, mo, d, h, mi, se)
}

pub fn stamp(ts: i64) -> String {
    let (y, mo, d, h, mi, se) = civil(ts);
    format!("{:04}{:02}{:02}-{:02}{:02}{:02}", y, mo, d, h, mi, se)
}

/// Tehran is UTC+3:30 all year (no daylight saving since 2022)
pub(super) const TEHRAN: i64 = 12_600;

/// A day of the Gregorian calendar as (year, month, day) of the Persian one
pub(super) fn jalali(gy: i64, gm: i64, gd: i64) -> (i64, i64, i64) {
    const BEFORE: [i64; 12] = [0, 31, 59, 90, 120, 151, 181, 212, 243, 273, 304, 334];
    let gy2 = if gm > 2 { gy + 1 } else { gy };
    let mut days = 355_666 + 365 * gy + (gy2 + 3) / 4 - (gy2 + 99) / 100
        + (gy2 + 399) / 400
        + gd
        + BEFORE[(gm - 1).clamp(0, 11) as usize];
    let mut jy = -1595 + 33 * (days / 12_053);
    days %= 12_053;
    jy += 4 * (days / 1461);
    days %= 1461;
    if days > 365 {
        jy += (days - 1) / 365;
        days = (days - 1) % 365;
    }
    if days < 186 {
        (jy, 1 + days / 31, 1 + days % 31)
    } else {
        (jy, 7 + (days - 186) / 30, 1 + (days - 186) % 30)
    }
}

/// Unix time as Tehran's Persian date and time: ("1405/08/12", "19:45")
pub fn fa_datetime(ts: i64) -> (String, String) {
    let (gy, gm, gd, h, m, _) = civil(ts + TEHRAN);
    let (y, mo, d) = jalali(gy, i64::from(gm), i64::from(gd));
    (
        format!("{}/{:02}/{:02}", y, mo, d),
        format!("{:02}:{:02}", h, m),
    )
}

/// Unix time -> UTC (year, month, day, hour, minute, second); Howard Hinnant's civil-from-days, exact for every
/// date of the proleptic Gregorian calendar
pub fn civil(ts: i64) -> (i64, u32, u32, u32, u32, u32) {
    let (days, secs) = (ts.div_euclid(86_400), ts.rem_euclid(86_400));
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = yoe + era * 400 + i64::from(m <= 2);
    (
        y,
        m,
        d,
        (secs / 3600) as u32,
        (secs % 3600 / 60) as u32,
        (secs % 60) as u32,
    )
}

/// UTC date and time -> unix time (days-from-civil); None for a day or time that does not exist
pub fn unix_of(y: i64, m: u32, d: u32, h: u32, mi: u32, se: u32) -> Option<i64> {
    let leap = (y % 4 == 0 && y % 100 != 0) || y % 400 == 0;
    let len = [
        31,
        if leap { 29 } else { 28 },
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ];
    if !(1..=12).contains(&m) || d == 0 || d > len[(m - 1) as usize] || h > 23 || mi > 59 || se > 60
    {
        return None;
    }
    let y2 = if m <= 2 { y - 1 } else { y };
    let era = y2.div_euclid(400);
    let yoe = y2.rem_euclid(400);
    let mp = i64::from(if m > 2 { m - 3 } else { m + 9 });
    let doy = (153 * mp + 2) / 5 + i64::from(d) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some(days * 86_400 + i64::from(h) * 3600 + i64::from(mi) * 60 + i64::from(se))
}
