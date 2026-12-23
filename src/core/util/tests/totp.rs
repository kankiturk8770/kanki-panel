use super::*;

#[test]
fn totp_step_names_the_step_of_the_code() {
    let secret = totp_secret();
    let key = base32_decode(&secret);
    let at = 1_800_000_000;
    let step = (at / 30) as u64;
    assert_eq!(
        totp_step(&secret, &format!("{:06}", hotp(&key, step)), at),
        Some(step)
    );
    assert_eq!(
        totp_step(&secret, &format!("{:06}", hotp(&key, step - 1)), at),
        Some(step - 1)
    );
    assert_eq!(
        totp_step(&secret, &format!("{:06}", hotp(&key, step + 5)), at),
        None
    );
    assert_eq!(totp_step(&secret, "12345", at), None);
}
