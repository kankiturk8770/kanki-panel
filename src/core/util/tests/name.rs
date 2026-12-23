use super::*;

#[test]
fn config_names() {
    assert!(valid_cfg_name("mahtab87"));
    assert!(valid_cfg_name("Erfan456"));
    assert!(!valid_cfg_name("ab"));
    assert!(!valid_cfg_name("87mahtab"));
    assert!(!valid_cfg_name("mah_tab"));
    assert!(!valid_cfg_name("mahtab 87"));
    assert!(!valid_cfg_name("مهتاب"));
    assert!(!valid_cfg_name("abcdefghijklm"));
    assert_eq!(cfg_name_from("✨Mahtab 87🌙"), Some("mahtab87".into()));
    assert_eq!(cfg_name_from("𝓜𝓪𝓱𝓽𝓪𝓫"), None);
    assert_eq!(cfg_name_from("علی ali"), Some("ali".into()));
    assert_eq!(
        cfg_name_from("2024_erfan_dev_account"),
        Some("erfandevacco".into())
    );
    assert_eq!(cfg_name_from("محمد"), None);
}
