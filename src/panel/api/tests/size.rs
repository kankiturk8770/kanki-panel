#[test]
fn huge_days_and_gb_are_capped() {
    assert_eq!(super::days_of(1e300), 36500);
    assert_eq!(super::days_of(-1e300), -36500);
    assert_eq!(super::days_of(30.0), 30);
    assert_eq!(super::days_of(f64::NAN), 0);
    assert_eq!(super::gb_of(f64::INFINITY), 1_000_000.0);
    assert_eq!(super::gb_of(f64::NAN), 0.0);
    assert_eq!(super::gb_of(10.5), 10.5);
    // the biggest expiry still fits
    assert!(crate::util::now()
        .checked_add(super::days_of(1e300) * 86400)
        .is_some());
}
