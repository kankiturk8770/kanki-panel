use super::{civil, iso, stamp, unix_of};

/// 2026-11-03 16:15 UTC = 1405/08/12 19:45 in Tehran; a leap year's last day and the day after it
#[test]
fn a_time_is_tehrans_persian_date() {
    let at = |ts| super::fa_datetime(ts);
    assert_eq!(at(1_793_722_500), ("1405/08/12".into(), "19:45".into()));
    assert_eq!(at(1_742_416_200).0, "1403/12/30");
    assert_eq!(at(1_742_502_600).0, "1404/01/01");
}

#[test]
fn dates_match_the_calendar_both_ways() {
    assert_eq!(iso(951_782_400), "2000-02-29T00:00:00Z");
    assert_eq!(iso(1_735_689_599), "2024-12-31T23:59:59Z");
    assert_eq!(stamp(1_799_150_400), "20270105-120000");
    assert_eq!(iso(0), "");
    // every day for ~550 years either side of 1970 comes back unchanged
    for day in -200_000i64..200_000 {
        let ts = day * 86_400 + 45_296;
        let (y, m, d, h, mi, se) = civil(ts);
        assert_eq!(unix_of(y, m, d, h, mi, se), Some(ts), "day {}", day);
    }
    assert_eq!(unix_of(2023, 2, 29, 0, 0, 0), None);
    assert_eq!(unix_of(1900, 2, 29, 0, 0, 0), None);
    assert_eq!(unix_of(2026, 13, 1, 0, 0, 0), None);
    assert_eq!(unix_of(2026, 4, 31, 0, 0, 0), None);
}
