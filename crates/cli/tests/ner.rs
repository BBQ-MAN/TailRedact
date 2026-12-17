#![cfg(feature = "ner")]
#![allow(clippy::unwrap_used, clippy::expect_used)]
//! NER 포함 빌드에서만 도는 시험. 모델을 아직 안 받았으면 건너뛴다.
use std::process::Command;
use tailredact_ner::manifest::{model_dir, DEFAULT_MODEL};
use tailredact_pdf::testgen::*;

fn have_model() -> bool {
    model_dir(DEFAULT_MODEL).join("model.onnx").is_file()
}

fn pdf(name: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("tailredact-ner-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    let p = d.join(name);
    let page = show_cid("F1", 12.0, 72.0, 700.0, "어제 김태양과 점심을 먹었다.")
        + &show_cid(
            "F1",
            12.0,
            72.0,
            660.0,
            "저는 서울시 은평구 통일로 684에 살고 있어요.",
        );
    std::fs::write(&p, make_pdf(&[page], &Opts::default())).unwrap();
    p
}

fn run(args: &[&str]) -> (i32, String) {
    let o = Command::new(env!("CARGO_BIN_EXE_tailredact"))
        .args(args)
        .output()
        .unwrap();
    (
        o.status.code().unwrap_or(-1),
        format!(
            "{}{}",
            String::from_utf8_lossy(&o.stdout),
            String::from_utf8_lossy(&o.stderr)
        ),
    )
}

#[test]
fn ner_finds_unlabeled_name_that_rules_miss_and_redact_removes_it() {
    if !have_model() {
        eprintln!("모델 없음 → 건너뜀");
        return;
    }
    let f = pdf("a.pdf");
    let f = f.to_str().unwrap();
    let (_, rules_only) = run(&["scan", f, "--show", "--json"]);
    assert!(
        !rules_only.contains("김태양"),
        "규칙만으로는 라벨 없는 이름을 못 잡는다"
    );
    let (code, with_ner) = run(&["scan", f, "--show", "--json", "--ner"]);
    assert_eq!(code, 0, "{with_ner}");
    assert!(
        with_ner.contains("김태양") && with_ner.contains("\"name\""),
        "{with_ner}"
    );
    let out = format!("{f}.out.pdf");
    let (code, msg) = run(&["redact", f, "-o", &out, "--ner", "--force"]);
    assert_eq!(code, 0, "{msg}");
    let (code, msg) = run(&["scan", &out, "--ner", "--fail-if-found"]);
    assert_eq!(code, 0, "{msg}");
}

#[test]
fn missing_model_is_a_clear_error() {
    let f = pdf("b.pdf");
    let o = Command::new(env!("CARGO_BIN_EXE_tailredact"))
        .args([
            "scan",
            f.to_str().unwrap(),
            "--ner",
            "--model-dir",
            "/no/such/dir",
        ])
        .output()
        .unwrap();
    assert_eq!(o.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&o.stderr).contains("model download"));
}
