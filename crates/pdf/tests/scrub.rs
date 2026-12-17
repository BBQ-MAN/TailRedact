#![allow(clippy::unwrap_used, clippy::expect_used)]
use tailredact_core::Config;
use tailredact_pdf::redact::save;
use tailredact_pdf::scrub::{scrub, ScrubOptions};
use tailredact_pdf::testgen::*;
use tailredact_pdf::{load, Limits};

fn has(hay: &[u8], s: &str) -> bool {
    let hex: String = s.encode_utf16().map(|u| format!("{u:04X}")).collect();
    [
        s.as_bytes().to_vec(),
        s.encode_utf16().flat_map(|u| u.to_be_bytes()).collect(),
        hex.into_bytes(),
    ]
    .iter()
    .any(|n| hay.windows(n.len()).any(|w| w == &n[..]))
}

fn sample() -> Vec<u8> {
    let opts = Opts {
        compress: false,
        author: Some("홍길동".into()),
        xmp: Some("<x:xmpmeta>gildong.hong@example.com</x:xmpmeta>".into()),
        annots: vec![
            "<< /Type /Annot /Subtype /Text /Rect [10 10 30 30] /Contents (call 010-9999-8888) /T (memo) /AP << >> >>".into(),
            "<< /Type /Annot /Subtype /FileAttachment /Rect [10 40 30 60] /Contents (attached) >>".into(),
            "<< /Type /Annot /Subtype /Link /Rect [0 0 5 5] /A << /S /URI /URI (mailto:gildong.hong@example.com) >> >>".into(),
        ],
        outline_titles: vec!["성명: 홍길동 신청서 (010-1234-5678)".into(), "부록".into()],
        attachment: Some(("memo.txt".into(), "주민번호 900101-1234568 SECRETMEMO".as_bytes().to_vec())),
        ..Opts::default()
    };
    make_pdf(&[show_simple(12.0, 72.0, 700.0, "hello")], &opts)
}

#[test]
fn scrubs_everything_by_default() {
    let src = sample();
    for needle in [
        "홍길동",
        "gildong.hong",
        "010-9999-8888",
        "SECRETMEMO",
        "010-1234-5678",
    ] {
        assert!(has(&src, needle), "대조군: {needle}");
    }
    let mut doc = load(&src, None, &Limits::default()).unwrap();
    let st = scrub(&mut doc, &Config::default(), &ScrubOptions::default());
    assert!(
        st.info_removed && st.attachments_removed >= 2 && st.strings_masked >= 3,
        "{st:?}"
    );
    let out = save(&mut doc).unwrap();
    for needle in [
        "홍길동",
        "gildong.hong",
        "010-9999-8888",
        "SECRETMEMO",
        "010-1234-5678",
        "mailto:gildong",
    ] {
        assert!(!has(&out, needle), "남음: {needle}");
    }
    // 개인정보 아닌 북마크 제목은 유지
    assert!(has(&out, "부록") && has(&out, "신청서"));
}

#[test]
fn options_can_be_turned_off() {
    let mut doc = load(&sample(), None, &Limits::default()).unwrap();
    let opts = ScrubOptions {
        metadata: false,
        attachments: false,
        ..ScrubOptions::default()
    };
    scrub(&mut doc, &Config::default(), &opts);
    let out = save(&mut doc).unwrap();
    assert!(has(&out, "SECRETMEMO") && has(&out, "gildong.hong@example.com"));
    assert!(!has(&out, "010-9999-8888"));
}
