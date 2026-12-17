#![allow(clippy::unwrap_used, clippy::expect_used)]
use tailredact_core::{Config, Kind};
use tailredact_pdf::testgen::*;
use tailredact_pdf::{extract_text, load, scan_document, Limits};

fn scan(pdf: &[u8]) -> tailredact_pdf::ScanReport {
    let doc = load(pdf, None, &Limits::default()).unwrap();
    scan_document(&doc, &Config::default(), &Limits::default()).unwrap()
}

#[test]
fn finds_phone_with_accurate_box_in_cid_font() {
    let page = show_cid("F1", 12.0, 72.0, 700.0, "전화 010-1234-5678");
    let rep = scan(&make_pdf(&[page], &Opts::default()));
    assert_eq!(rep.findings.len(), 1, "{:?}", rep.findings);
    let f = &rep.findings[0];
    assert_eq!((f.kind, f.page), (Kind::Mobile, 1));
    assert_eq!(f.text, "010-1234-5678");
    let r = f.rects[0];
    // 한글 2자(1000) + 공백(500) = 30pt → 시작 x=102, 13자 × 6pt = 78pt
    assert!(
        (r.x0 - 102.0).abs() < 0.1 && (r.x1 - 180.0).abs() < 0.1,
        "{r:?}"
    );
    assert!(r.y0 < 700.0 && r.y1 > 700.0, "{r:?}");
}

#[test]
fn simple_font_and_identity_tounicode_and_compression() {
    let mut page = show_simple(11.0, 50.0, 600.0, "mail: hong@example.com");
    page += &show_cid("F3", 10.0, 50.0, 500.0, "주민등록번호 900101-1234568");
    let rep = scan(&make_pdf(
        &[page],
        &Opts {
            compress: true,
            ..Opts::default()
        },
    ));
    let kinds: Vec<_> = rep.findings.iter().map(|f| f.kind).collect();
    assert_eq!(kinds, vec![Kind::Email, Kind::Rrn], "{:?}", rep.findings);
}

#[test]
fn number_split_across_text_operators_and_lines() {
    // 같은 줄에 따로 놓인 조각 + 줄바꿈으로 쪼개진 주민번호
    let mut page = String::new();
    page += "BT /F2 12 Tf 72 700 Td (010-) Tj 0 0 Td ET\n";
    page += "BT /F2 12 Tf 100 700 Td (1234-5678) Tj ET\n";
    page += "BT /F2 12 Tf 72 650 Td (900101-) Tj 0 -14 Td (1234568) Tj ET\n";
    let rep = scan(&make_pdf(&[page], &Opts::default()));
    let kinds: Vec<_> = rep.findings.iter().map(|f| f.kind).collect();
    assert!(kinds.contains(&Kind::Mobile), "{:?}", rep.findings);
    let rrn = rep
        .findings
        .iter()
        .find(|f| f.kind == Kind::Rrn)
        .expect("주민번호");
    assert_eq!(rrn.rects.len(), 2, "두 줄에 걸친 사각형 둘");
}

#[test]
fn tj_kerning_and_spacing_operators() {
    let page =
        "BT /F2 12 Tf 14 TL 72 700 Td [(010) -20 (-1234) 30 (-5678)] TJ T* (x) ' ET\n".to_string();
    let rep = scan(&make_pdf(&[page], &Opts::default()));
    assert_eq!(rep.findings.len(), 1);
    assert_eq!(rep.findings[0].text, "010-1234-5678");
}

#[test]
fn text_extraction_matches() {
    let page = show_cid("F1", 12.0, 72.0, 700.0, "안녕하세요 세계");
    let doc = load(
        &make_pdf(&[page], &Opts::default()),
        None,
        &Limits::default(),
    )
    .unwrap();
    assert_eq!(
        extract_text(&doc, &Limits::default()).unwrap(),
        vec!["안녕하세요 세계".to_string()]
    );
}

#[test]
fn image_only_page_warns() {
    let opts = Opts {
        image_cm: Some("100 0 0 100 50 600".into()),
        ..Opts::default()
    };
    let rep = scan(&make_pdf(&["".to_string()], &opts));
    assert!(rep.findings.is_empty());
    assert!(
        rep.warnings
            .iter()
            .any(|w| w.message.contains("글자 층이 없는")),
        "{:?}",
        rep.warnings
    );
}

#[test]
fn garbage_and_truncated_inputs_are_errors_not_panics() {
    assert!(load(b"", None, &Limits::default()).is_err());
    assert!(load(b"%PDF-1.7\n1 0 obj << /Foo", None, &Limits::default()).is_err());
    let good = make_pdf(&[show_simple(12.0, 10.0, 10.0, "abc")], &Opts::default());
    for cut in [10, 100, good.len() / 2, good.len() - 20] {
        let _ = load(&good[..cut], None, &Limits::default()); // 패닉만 없으면 됨
    }
    let lim = Limits {
        max_file_bytes: 10,
        ..Limits::default()
    };
    assert!(load(&good, None, &lim).is_err());
}

#[test]
fn page_limit_enforced() {
    let pages: Vec<String> = (0..3).map(|_| String::new()).collect();
    let lim = Limits {
        max_pages: 2,
        ..Limits::default()
    };
    assert!(load(&make_pdf(&pages, &Opts::default()), None, &lim).is_err());
}

#[test]
fn ascii_width_in_ucs2_font_follows_cid_not_code() {
    // UniKS-UCS2-H에서 ASCII 'a'(0x61)는 CID 30이라 W(CID 1~95=500)에 속한다.
    // 코드로 조회하면 폭이 어긋나(실제 렌더러는 CID로 조회) 상자가 앞 글자를 덮거나 뒤로 밀린다.
    let page = show_cid("F1", 12.0, 72.0, 700.0, "전화 abc 010-1234-5678");
    let rep = scan(&make_pdf(&[page], &Opts::default()));
    let r = rep.findings[0].rects[0];
    // 한글 2자 24 + 공백 6 + abc 18 + 공백 6 = 54 → x0 = 126
    assert!(
        (r.x0 - 126.0).abs() < 0.1 && (r.x1 - 204.0).abs() < 0.1,
        "{r:?}"
    );
}

#[test]
fn account_box_covers_only_the_number_not_the_bank_name() {
    // 시연 파일의 결함: 계좌번호 상자가 앞 글자 "국민은행"의 "행"을 덮었다.
    let page = show_cid(
        "F1",
        12.0,
        72.0,
        700.0,
        "입금 계좌: 국민은행 123456-01-234567",
    );
    let rep = scan(&make_pdf(&[page], &Opts::default()));
    let f = rep
        .findings
        .iter()
        .find(|f| f.kind == Kind::Account)
        .expect("계좌");
    let r = f.rects[0];
    // 입금 24 + 공백 6 + 계좌 24 + ':' 6 + 공백 6 → 국민은행은 [138,186], 공백 [186,192]
    assert!(
        r.x0 >= 186.0 - 0.1 && (r.x0 - 192.0).abs() < 0.1,
        "행(174~186)을 덮으면 안 됨: {r:?}"
    );
    assert!((r.x1 - (192.0 + 16.0 * 6.0)).abs() < 0.1, "{r:?}");
}
