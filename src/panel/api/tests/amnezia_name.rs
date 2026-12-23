#[test]
fn short_visual_names_show_the_route() {
    assert_eq!(super::amnezia_name(true, "DE", "AWG"), "🇮🇷→🇩🇪 AWG");
    assert_eq!(super::amnezia_name(true, "SE", "WG"), "🇮🇷→🇸🇪 WG");
    assert_eq!(super::amnezia_name(false, "de", "AWG"), "🇩🇪 AWG");
    assert_eq!(super::amnezia_name(false, "SE", "Xray"), "🇸🇪 Xray");
    assert_eq!(super::amnezia_name(true, "", "Xray"), "🇮🇷→🌐 Xray");
    let l = super::unique_names(vec![
        ("🇩🇪 Xray".into(), "a".into()),
        ("🇩🇪 Xray".into(), "b".into()),
        ("🇩🇪 AWG".into(), "c".into()),
    ]);
    assert_eq!(
        l.iter().map(|x| x.0.as_str()).collect::<Vec<_>>(),
        vec!["🇩🇪 Xray", "🇩🇪 Xray 2", "🇩🇪 AWG"]
    );
}
