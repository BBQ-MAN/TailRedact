#![allow(clippy::unwrap_used, clippy::expect_used)]
//! 삭제 검증: 결과 PDF의 원시 바이트·해제된 모든 스트림·텍스트 추출 어디에도 원문이 없어야 한다.

use lopdf::Object;
use std::collections::BTreeMap;
use tailredact_core::Config;
use tailredact_pdf::redact::{redact_pages, save, Plan};
use tailredact_pdf::testgen::*;
use tailredact_pdf::{analyze_page, extract_text, findings_for, load, scan_document, Limits};

fn lim() -> Limits {
    Limits::default()
}

/// 모든 쪽의 탐지를 사각형 계획으로 바꿔 삭제하고 직렬화한다.
fn redact_all(pdf: &[u8]) -> Vec<u8> {
    let mut doc = load(pdf, None, &lim()).unwrap();
    let rep = scan_document(&doc, &Config::default(), &lim()).unwrap();
    let mut plan: Plan = BTreeMap::new();
    for f in rep.findings {
        plan.entry(f.page).or_default().extend(f.rects);
    }
    redact_pages(&mut doc, &plan, &lim()).unwrap();
    save(&mut doc).unwrap()
}

fn contains(hay: &[u8], needle: &[u8]) -> bool {
    !needle.is_empty() && hay.windows(needle.len()).any(|w| w == needle)
}

/// 원문 조각의 여러 표현(ASCII, UTF-8, UTF-16BE 원시/16진 대·소문자).
fn forms(secret: &str) -> Vec<Vec<u8>> {
    let u16be: Vec<u8> = secret
        .encode_utf16()
        .flat_map(|u| u.to_be_bytes())
        .collect();
    let hex: String = secret.encode_utf16().map(|u| format!("{u:04X}")).collect();
    vec![
        secret.as_bytes().to_vec(),
        u16be,
        hex.clone().into_bytes(),
        hex.to_lowercase().into_bytes(),
    ]
}

/// 파일 원시 바이트와 해제된 모든 스트림에서 조각을 찾는다.
fn leaks(pdf: &[u8], secrets: &[&str]) -> Vec<String> {
    let mut blobs: Vec<Vec<u8>> = vec![pdf.to_vec()];
    let doc = lopdf::Document::load_mem(pdf).unwrap();
    for o in doc.objects.values() {
        if let Object::Stream(s) = o {
            blobs.push(
                s.decompressed_content()
                    .unwrap_or_else(|_| s.content.clone()),
            );
        }
    }
    let mut found = Vec::new();
    for s in secrets {
        for f in forms(s) {
            if blobs.iter().any(|b| contains(b, &f)) {
                found.push(s.to_string());
            }
        }
    }
    found
}

const SECRETS: &[&str] = &[
    "900101",
    "1234568",
    "010-1234-5678",
    "1234-5678",
    "gildong",
    "example.com",
    "4539-5787",
];

fn assert_clean(out: &[u8]) {
    assert_eq!(
        leaks(out, SECRETS),
        Vec::<String>::new(),
        "원문이 남아 있음"
    );
    let doc = load(out, None, &lim()).unwrap();
    let rep = scan_document(&doc, &Config::default(), &lim()).unwrap();
    assert!(
        rep.findings.is_empty(),
        "재스캔에서 탐지됨: {:?}",
        rep.findings
    );
    for t in extract_text(&doc, &lim()).unwrap() {
        assert!(
            !t.contains("1234568") && !t.contains("5678") && !t.contains("gildong"),
            "추출 텍스트에 남음: {t}"
        );
    }
}

#[test]
fn removes_text_in_ucs2_font_and_keeps_following_text_in_place() {
    let page = show_cid("F1", 12.0, 72.0, 700.0, "전화 010-1234-5678 끝")
        + &show_cid("F1", 12.0, 72.0, 650.0, "주민번호 900101-1234568 입니다");
    let pdf = make_pdf(
        &[page],
        &Opts {
            compress: true,
            ..Opts::default()
        },
    );
    let before = load(&pdf, None, &lim()).unwrap();
    let pid = *before.get_pages().get(&1).unwrap();
    let kkeut_x = analyze_page(&before, 1, pid, &lim())
        .unwrap()
        .scan
        .glyphs
        .iter()
        .find(|g| g.text == "끝")
        .unwrap()
        .rect
        .x0;
    let out = redact_all(&pdf);
    assert_clean(&out);
    let doc = load(&out, None, &lim()).unwrap();
    let pid = *doc.get_pages().get(&1).unwrap();
    let info = analyze_page(&doc, 1, pid, &lim()).unwrap();
    let after_x = info
        .scan
        .glyphs
        .iter()
        .find(|g| g.text == "끝")
        .unwrap()
        .rect
        .x0;
    assert!(
        (after_x - kkeut_x).abs() < 0.01,
        "뒤 글자 위치가 바뀜: {kkeut_x} → {after_x}"
    );
    assert!(info.text.text.contains("전화") && info.text.text.contains("입니다"));
}

#[test]
fn removes_in_simple_font_with_all_show_operators() {
    let page = "BT /F2 12 Tf 14 TL 72 700 Td (a hong gildong@example.com b) Tj\n\
        T* (call gildong@example.com now) '\n\
        3 1 (x gildong@example.com y) \"\n\
        [(mail ) -50 (gildong@example.com) 100 ( end)] TJ ET\n"
        .to_string();
    let out = redact_all(&make_pdf(&[page], &Opts::default()));
    assert_clean(&out);
    let t = extract_text(&load(&out, None, &lim()).unwrap(), &lim())
        .unwrap()
        .join(" ");
    for w in ["call", "now", "mail", "end"] {
        assert!(t.contains(w), "{w} 가 사라짐: {t}");
    }
}

#[test]
fn removes_in_identity_h_font() {
    let page = show_cid("F3", 12.0, 72.0, 700.0, "주민등록번호: 900101-1234568");
    assert_clean(&redact_all(&make_pdf(&[page], &Opts::default())));
}

#[test]
fn old_versions_from_incremental_save_are_gone() {
    // 원래 내용 → 증분 저장으로 쪽 내용을 새것으로 교체. 옛 바이트는 파일 앞부분에 남아 있다.
    let secret_page = show_simple(12.0, 72.0, 700.0, "id 900101-1234568");
    let base = make_pdf(&[secret_page], &Opts::default());
    assert!(leaks(&base, &["1234568"]).len() == 1);
    let doc = load(&base, None, &lim()).unwrap();
    let pid = *doc.get_pages().get(&1).unwrap();
    let cid = doc
        .get_dictionary(pid)
        .unwrap()
        .get(b"Contents")
        .unwrap()
        .as_reference()
        .unwrap()
        .0;
    let body = b"<< /Length 25 >>\nstream\nBT /F2 12 Tf (clean) Tj ET\nendstream".to_vec();
    let updated = append_update(&base, &[(cid, body)], 1, doc.max_id + 1);
    assert!(
        contains(&updated, b"1234568"),
        "증분 저장 파일엔 옛 바이트가 남는다"
    );
    let mut doc = load(&updated, None, &lim()).unwrap();
    let out = save(&mut doc).unwrap();
    assert!(
        !contains(&out, b"1234568"),
        "전체 다시 쓰기 후에도 옛 버전이 남음"
    );
}

#[test]
fn hidden_duplicate_and_invisible_text_is_removed_too() {
    let page = show_simple(12.0, 72.0, 700.0, "mail gildong@example.com")
        + "BT 3 Tr /F2 12 Tf 72 700 Td (mail gildong@example.com) Tj ET\n"; // 보이지 않는 OCR 층
    assert_clean(&redact_all(&make_pdf(&[page], &Opts::default())));
}

#[test]
fn form_xobject_text_is_removed() {
    let form = show_simple(12.0, 72.0, 500.0, "tel 010-1234-5678");
    let page = show_simple(12.0, 72.0, 700.0, "plain text");
    let out = redact_all(&make_pdf(
        &[page],
        &Opts {
            form: Some(form),
            compress: true,
            ..Opts::default()
        },
    ));
    assert_clean(&out);
}

#[test]
fn marked_content_actual_text_is_stripped() {
    let page = "/Span << /ActualText (gildong@example.com) >> BDC\n".to_string()
        + &show_simple(12.0, 72.0, 700.0, "gildong@example.com")
        + "EMC\n";
    assert_clean(&redact_all(&make_pdf(&[page], &Opts::default())));
}

#[test]
fn manual_rect_removes_glyphs_geometrically() {
    // 감지와 무관하게 사용자가 준 사각형만으로도 지워진다(검토 흐름).
    let page = show_simple(12.0, 72.0, 700.0, "SECRETWORD visible");
    let mut doc = load(&make_pdf(&[page], &Opts::default()), None, &lim()).unwrap();
    let plan: Plan = BTreeMap::from([(
        1,
        vec![tailredact_pdf::Rect::new(70.0, 695.0, 140.0, 715.0)],
    )]);
    let st = redact_pages(&mut doc, &plan, &lim()).unwrap();
    assert!(st.glyphs_removed >= 10);
    let out = save(&mut doc).unwrap();
    assert!(!contains(&out, b"SECRET"));
    let t = extract_text(&load(&out, None, &lim()).unwrap(), &lim())
        .unwrap()
        .join("");
    assert!(t.contains("visible"));
}

#[test]
fn black_box_is_drawn() {
    let page = show_simple(12.0, 72.0, 700.0, "x gildong@example.com y");
    let out = redact_all(&make_pdf(&[page], &Opts::default()));
    let doc = load(&out, None, &lim()).unwrap();
    let pid = *doc.get_pages().get(&1).unwrap();
    let content = String::from_utf8_lossy(&doc.get_page_content(pid)).to_string();
    assert!(
        content.contains(" re") && content.contains("0 g"),
        "{content}"
    );
}

#[test]
fn unchanged_pages_are_untouched_and_findings_empty_on_clean_doc() {
    let page = show_simple(12.0, 72.0, 700.0, "nothing here");
    let pdf = make_pdf(&[page], &Opts::default());
    let doc = load(&pdf, None, &lim()).unwrap();
    let info = analyze_page(&doc, 1, *doc.get_pages().get(&1).unwrap(), &lim()).unwrap();
    assert!(findings_for(&info, &Config::default(), &mut 0).is_empty());
}

#[test]
fn control_unredacted_pdf_is_detected_as_leaking() {
    // 검사 장치 자체가 유출을 잡아내는지 확인하는 대조군
    let page = show_cid("F1", 12.0, 72.0, 700.0, "주민번호 900101-1234568")
        + &show_simple(12.0, 72.0, 650.0, "gildong@example.com");
    for compress in [false, true] {
        let pdf = make_pdf(
            std::slice::from_ref(&page),
            &Opts {
                compress,
                ..Opts::default()
            },
        );
        let l = leaks(&pdf, SECRETS);
        assert!(
            l.contains(&"900101".to_string()) && l.contains(&"gildong".to_string()),
            "{l:?}"
        );
    }
}
