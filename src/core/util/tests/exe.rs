#[test]
fn a_program_is_swapped_whole() {
    let d = std::env::temp_dir().join(format!("kanki-swap-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    let f = d.join("kanki-panel");
    std::fs::write(&f, b"old").unwrap();
    // the new file must answer `version` before it is put in place
    let new = b"#!/bin/sh\necho kanki-panel 9.9.9\n";
    super::swap_program(&f, new).unwrap();
    assert_eq!(std::fs::read(&f).unwrap(), new);
    // once more, as when the node and the agent of one server both bring the update
    super::swap_program(&f, new).unwrap();
    // the program before it stays next to it (the rollback), and nothing else
    assert_eq!(
        std::fs::read(d.join("kanki-panel.prev")).unwrap(),
        b"old".to_vec()
    );
    assert_eq!(std::fs::read_dir(&d).unwrap().count(), 2);
    let _ = std::fs::remove_dir_all(&d);
}
