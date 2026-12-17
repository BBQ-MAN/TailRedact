#![cfg(not(feature = "ner"))]
use std::process::Command;

#[test]
fn ner_flag_explains_how_to_enable_in_rules_only_build() {
    let o = Command::new(env!("CARGO_BIN_EXE_tailredact"))
        .args(["scan", "x.pdf", "--ner"])
        .output()
        .unwrap();
    assert_eq!(o.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&o.stderr).contains("--features ner"));
}
