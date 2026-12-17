#![allow(clippy::unwrap_used, clippy::expect_used)]
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use tailredact_pdf::testgen::*;

fn bin() -> Command {
    Command::new(env!("CARGO_BIN_EXE_tailredact"))
}

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("tailredact-test-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn sample(path: &Path) {
    let page = show_cid("F1", 12.0, 72.0, 700.0, "전화 010-1234-5678")
        + &show_simple(12.0, 72.0, 650.0, "mail gildong@example.com")
        + &show_cid("F1", 12.0, 600.0 - 100.0, 600.0, "문서번호 2026-0001");
    std::fs::write(
        path,
        make_pdf(
            &[page],
            &Opts {
                compress: true,
                author: Some("홍길동".into()),
                ..Opts::default()
            },
        ),
    )
    .unwrap();
}

fn run(args: &[&str]) -> Output {
    bin().args(args).output().unwrap()
}

fn s(o: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
}

#[test]
fn scan_json_masks_text_by_default_and_show_reveals() {
    let d = tmp("scan");
    let f = d.join("a.pdf");
    sample(&f);
    let o = run(&["scan", f.to_str().unwrap(), "--json"]);
    let t = s(&o);
    assert!(o.status.success(), "{t}");
    assert!(
        !t.contains("gildong@example.com") && t.contains("\"email\""),
        "{t}"
    );
    let o = run(&["scan", f.to_str().unwrap(), "--json", "--show"]);
    assert!(s(&o).contains("gildong@example.com"));
    let o = run(&["scan", f.to_str().unwrap(), "--fail-if-found"]);
    assert_eq!(o.status.code(), Some(1));
    let o = run(&[
        "scan",
        f.to_str().unwrap(),
        "--disable",
        "email,mobile",
        "--fail-if-found",
    ]);
    assert_eq!(o.status.code(), Some(0), "{}", s(&o));
}

#[test]
fn redact_then_rescan_is_clean() {
    let d = tmp("redact");
    let (f, out) = (d.join("a.pdf"), d.join("out.pdf"));
    sample(&f);
    let o = run(&["redact", f.to_str().unwrap(), "-o", out.to_str().unwrap()]);
    assert!(o.status.success(), "{}", s(&o));
    assert!(s(&o).contains("재검사 0건"));
    let o = run(&["scan", out.to_str().unwrap(), "--fail-if-found"]);
    assert_eq!(o.status.code(), Some(0), "{}", s(&o));
    let raw = std::fs::read(&out).unwrap();
    assert!(!raw.windows(7).any(|w| w == b"gildong"));
    // 덮어쓰기 거부 → --force
    let o = run(&["redact", f.to_str().unwrap(), "-o", out.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(2));
    let o = run(&[
        "redact",
        f.to_str().unwrap(),
        "-o",
        out.to_str().unwrap(),
        "--force",
    ]);
    assert!(o.status.success());
    // 입력=출력은 --force여도 거부
    let before = std::fs::read(&f).unwrap();
    let o = run(&[
        "redact",
        f.to_str().unwrap(),
        "-o",
        f.to_str().unwrap(),
        "--force",
    ]);
    assert_eq!(o.status.code(), Some(2));
    assert_eq!(std::fs::read(&f).unwrap(), before, "원본은 그대로");
}

#[test]
fn dry_run_writes_nothing() {
    let d = tmp("dry");
    let (f, out) = (d.join("a.pdf"), d.join("out.pdf"));
    sample(&f);
    let o = run(&[
        "redact",
        f.to_str().unwrap(),
        "-o",
        out.to_str().unwrap(),
        "--dry-run",
    ]);
    assert!(o.status.success() && !out.exists());
}

#[test]
fn review_flow_keeps_removed_entries_and_applies_added_rects() {
    let d = tmp("review");
    let (f, out, rv) = (d.join("a.pdf"), d.join("out.pdf"), d.join("review.json"));
    sample(&f);
    let o = run(&["scan", f.to_str().unwrap(), "--json"]);
    let mut v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    // 이메일 항목은 사람이 지워서 "가리지 않기"로 결정, 문서번호 줄은 사각형을 직접 추가
    let arr = v["findings"].as_array_mut().unwrap();
    arr.retain(|f| f["kind"] != "email");
    arr.push(serde_json::json!({"page":1,"rects":[{"x0":70.0,"y0":595.0,"x1":200.0,"y1":615.0}]}));
    std::fs::write(&rv, serde_json::to_vec(&v).unwrap()).unwrap();
    let o = run(&[
        "redact",
        f.to_str().unwrap(),
        "-o",
        out.to_str().unwrap(),
        "--review",
        rv.to_str().unwrap(),
    ]);
    assert!(o.status.success(), "{}", s(&o));
    let o = run(&["scan", out.to_str().unwrap(), "--json", "--show"]);
    let t = s(&o);
    assert!(
        t.contains("gildong@example.com"),
        "제외한 항목은 남아야 함: {t}"
    );
    assert!(!t.contains("010-1234-5678"), "{t}");
}

#[test]
fn folder_batch_and_whitelist() {
    let d = tmp("batch");
    let (inp, outp) = (d.join("in"), d.join("out"));
    std::fs::create_dir_all(inp.join("sub")).unwrap();
    sample(&inp.join("a.pdf"));
    sample(&inp.join("sub/b.PDF"));
    std::fs::write(inp.join("note.txt"), "x").unwrap();
    std::fs::write(inp.join("broken.pdf"), "not a pdf").unwrap();
    let o = run(&[
        "redact",
        inp.to_str().unwrap(),
        "-o",
        outp.to_str().unwrap(),
    ]);
    assert_eq!(o.status.code(), Some(2), "깨진 파일이 있으면 2: {}", s(&o));
    assert!(outp.join("a.pdf").exists() && outp.join("sub/b.PDF").exists());
    assert!(s(&o).contains("실패 1개"));
    // 화이트리스트: 이메일은 그대로 두기
    let wl = d.join("wl.txt");
    std::fs::write(&wl, "# 공개 연락처\ngildong@example.com\n").unwrap();
    let out2 = d.join("o2.pdf");
    let o = run(&[
        "redact",
        inp.join("a.pdf").to_str().unwrap(),
        "-o",
        out2.to_str().unwrap(),
        "--whitelist",
        wl.to_str().unwrap(),
    ]);
    assert!(o.status.success(), "{}", s(&o));
    let o = run(&["scan", out2.to_str().unwrap(), "--show"]);
    assert!(s(&o).contains("gildong@example.com") && !s(&o).contains("010-1234-5678"));
}

#[test]
fn bad_args_are_errors() {
    let o = run(&["scan", "/no/such.pdf"]);
    assert_eq!(o.status.code(), Some(2));
    let d = tmp("bad");
    let f = d.join("a.pdf");
    sample(&f);
    let o = run(&["scan", f.to_str().unwrap(), "--only", "nonsense"]);
    assert_eq!(o.status.code(), Some(2));
    assert!(s(&o).contains("알 수 없는 종류"));
}

#[test]
fn rasterize_flag_removes_text_layer() {
    let d = tmp("raster");
    let f = d.join("a.pdf");
    sample(&f);
    let out = d.join("a.out.pdf");
    let o = run(&[
        "redact",
        f.to_str().unwrap(),
        "-o",
        out.to_str().unwrap(),
        "--rasterize",
        "--dpi",
        "72",
    ]);
    assert!(o.status.success(), "{}", s(&o));
    assert!(s(&o).contains("이미지로 바꾼 쪽 1"), "{}", s(&o));
    let bytes = std::fs::read(&out).unwrap();
    assert!(!bytes.windows(5).any(|w| w == b"/Font"));
    let o = run(&["scan", out.to_str().unwrap(), "--fail-if-found"]);
    assert!(o.status.success(), "{}", s(&o));
    // 기본(옵션 없음)은 텍스트 층 유지
    let out2 = d.join("b.pdf");
    assert!(
        run(&["redact", f.to_str().unwrap(), "-o", out2.to_str().unwrap()])
            .status
            .success()
    );
    assert!(std::fs::read(&out2)
        .unwrap()
        .windows(5)
        .any(|w| w == b"/Font"));
}

#[test]
fn damaged_pdf_needs_allow_damaged_and_warns_about_missed_content() {
    let d = tmp("damaged");
    let f = d.join("bad.pdf");
    let mut p = show_cid("F1", 12.0, 72.0, 700.0, "전화 010-1234-5678");
    p += "(unterminated 900101-1234568 ";
    std::fs::write(&f, make_pdf(&[p], &Opts::default())).unwrap();
    let out = d.join("bad.out.pdf");
    let o = run(&["redact", f.to_str().unwrap(), "-o", out.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(2), "{}", s(&o));
    assert!(s(&o).contains("--allow-damaged"), "{}", s(&o));
    assert!(!out.exists(), "거부했으면 결과 파일이 없어야 함");
    let o = run(&[
        "redact",
        f.to_str().unwrap(),
        "-o",
        out.to_str().unwrap(),
        "--allow-damaged",
    ]);
    assert!(o.status.success(), "{}", s(&o));
    assert!(s(&o).contains("놓쳤을 수 있"), "{}", s(&o));
    assert!(out.exists());
    // --strict면 경고 때문에 종료 코드 3
    let out2 = d.join("bad2.pdf");
    let o = run(&[
        "redact",
        f.to_str().unwrap(),
        "-o",
        out2.to_str().unwrap(),
        "--allow-damaged",
        "--strict",
    ]);
    assert_eq!(o.status.code(), Some(3), "{}", s(&o));
}
