#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! 이미지 변환·손상 PDF 처리 회귀 시험(가짜 데이터만).
use flate2::read::ZlibDecoder;
use lopdf::Object;
use std::collections::BTreeSet;
use std::io::Read;
use tailredact_core::Config;
use tailredact_pdf::job::{inspect, redact, DamagedPolicy, JobOptions, RasterMode, Selection};
use tailredact_pdf::testgen::*;
use tailredact_pdf::{extract_text, load, Limits};

const PII: &str = "900101-1234568";

fn two_pages() -> Vec<u8> {
    let p1 = show_cid("F1", 12.0, 72.0, 700.0, &format!("주민등록번호 {PII}"));
    let p2 = show_cid(
        "F1",
        12.0,
        72.0,
        700.0,
        "문서 번호 2026-0001 (개인정보 아님)",
    );
    make_pdf(
        &[p1, p2],
        &Opts {
            outline_titles: vec!["홍길동 신청서".into()],
            ..Opts::default()
        },
    )
}

fn contains(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len()).any(|w| w == needle)
}

/// 쪽의 이미지 XObject를 풀어 (폭, 높이, 채널 수, 픽셀)로 돌려준다.
fn page_image(doc: &lopdf::Document, n: u32) -> (usize, usize, usize, Vec<u8>) {
    let pid = doc.get_pages()[&n];
    let res = doc.get_dictionary(pid).unwrap().get(b"Resources").unwrap();
    let xo = res
        .as_dict()
        .unwrap()
        .get(b"XObject")
        .unwrap()
        .as_dict()
        .unwrap();
    let Object::Reference(r) = xo.get(b"Im0").unwrap() else {
        panic!("이미지 참조 없음")
    };
    let Object::Stream(st) = doc.get_object(*r).unwrap() else {
        panic!("스트림 아님")
    };
    let w = st.dict.get(b"Width").unwrap().as_i64().unwrap() as usize;
    let h = st.dict.get(b"Height").unwrap().as_i64().unwrap() as usize;
    let ch = if st.dict.get(b"ColorSpace").unwrap().as_name().unwrap() == b"DeviceGray" {
        1
    } else {
        3
    };
    let mut raw = Vec::new();
    ZlibDecoder::new(&st.content[..])
        .read_to_end(&mut raw)
        .unwrap();
    (w, h, ch, raw)
}

#[test]
fn rasterize_all_pages_leaves_no_text_layer_fonts_or_original_text() {
    let src = two_pages();
    let opts = JobOptions {
        raster: RasterMode::AllPages,
        dpi: 100,
        ..Default::default()
    };
    let o = redact(
        &src,
        &Config::default(),
        &opts,
        &Selection::Auto,
        &BTreeSet::new(),
    )
    .unwrap();
    assert_eq!(o.rasterized, vec![1, 2]);
    assert_eq!(o.residual, 0);
    let doc = load(&o.bytes, None, &Limits::default()).unwrap();
    // 텍스트 층 없음: 해석기가 글자를 하나도 못 찾는다
    for t in extract_text(&doc, &Limits::default()).unwrap() {
        assert!(t.trim().is_empty(), "글자 층이 남음: {t:?}");
    }
    // 글꼴·글자 매핑·원문이 파일 어디에도 없다(압축 해제한 스트림 포함)
    // 북마크 제목(규칙으로는 못 잡는 이름)도 모든 쪽을 이미지로 바꾸면 문서에서 빠진다
    for needle in [
        &b"/Font"[..],
        b"/ToUnicode",
        b"/Type0",
        PII.as_bytes(),
        "홍길동".as_bytes(),
        b"D64D",
    ] {
        assert!(
            !contains(&o.bytes, needle),
            "{:?}",
            String::from_utf8_lossy(needle)
        );
    }
    for obj in doc.objects.values() {
        if let Object::Stream(st) = obj {
            let data = st
                .decompressed_content()
                .unwrap_or_else(|_| st.content.clone());
            // 이미지 픽셀이 우연히 같은 바이트열을 만들 일은 없다
            assert!(!contains(&data, PII.as_bytes()));
            assert!(!contains(&data, b"BT"), "텍스트 연산자가 남음");
        }
    }
    // 그림은 실제로 그려졌고(어두운 픽셀 있음) 가림 상자는 검다
    let (w, h, ch, px) = page_image(&doc, 1);
    assert!((826..=827).contains(&w) && h == 1169, "A4 100dpi: {w}x{h}");
    assert!(px.iter().any(|&b| b < 64), "글자·상자가 그려져야 함");
    // 번호가 있던 자리: "주민등록번호 "(6자×12 + 공백 6 = 78pt) 뒤 x=150~234, 글자 중심 높이 y≈704 → 한가운데는 검정
    let (x, y) = (192.0 * 100.0 / 72.0, (842.0 - 704.0) * 100.0 / 72.0);
    let i = (y as usize * w + x as usize) * ch;
    assert!(
        px[i..i + ch].iter().all(|&b| b < 30),
        "가림 상자 자리가 검지 않음: {:?}",
        &px[i..i + ch]
    );
}

#[test]
fn rasterize_finding_pages_only_keeps_text_on_other_pages() {
    let opts = JobOptions {
        raster: RasterMode::FindingPages,
        dpi: 72,
        ..Default::default()
    };
    let o = redact(
        &two_pages(),
        &Config::default(),
        &opts,
        &Selection::Auto,
        &BTreeSet::new(),
    )
    .unwrap();
    assert_eq!(o.rasterized, vec![1]);
    let doc = load(&o.bytes, None, &Limits::default()).unwrap();
    let t = extract_text(&doc, &Limits::default()).unwrap();
    assert!(t[0].trim().is_empty());
    assert!(
        t[1].contains("2026-0001"),
        "개인정보 없는 쪽은 텍스트 그대로"
    );
}

#[test]
fn rasterize_is_off_by_default() {
    let o = redact(
        &two_pages(),
        &Config::default(),
        &JobOptions::default(),
        &Selection::Auto,
        &BTreeSet::new(),
    )
    .unwrap();
    assert!(o.rasterized.is_empty());
    let doc = load(&o.bytes, None, &Limits::default()).unwrap();
    assert!(extract_text(&doc, &Limits::default()).unwrap()[1].contains("2026-0001"));
}

/// 앞부분은 정상이고 뒤에 해석할 수 없는 토큰(닫히지 않은 문자열)이 붙은 쪽.
fn tail_garbage() -> Vec<u8> {
    let mut p = show_cid("F1", 12.0, 72.0, 700.0, &format!("주민등록번호 {PII}"));
    p += "BT /F1 12 Tf 72 660 Td <D55C> Tj ET\n(unterminated string 010-1234-5678 ";
    make_pdf(&[p], &Opts::default())
}

#[test]
fn damaged_stream_is_reported_not_silent_and_refused_by_default() {
    let src = tail_garbage();
    // 기본(엄격): 오류
    let doc = load(&src, None, &Limits::default()).unwrap();
    assert!(tailredact_pdf::scan_document(&doc, &Config::default(), &Limits::default()).is_err());
    // 검사: 읽은 부분의 탐지는 나오고 손상 목록이 따로 나온다
    let rep = inspect(&src, &Config::default(), &JobOptions::default()).unwrap();
    assert_eq!(rep.findings.len(), 1, "{:?}", rep.findings);
    assert_eq!(rep.damaged.len(), 1);
    assert_eq!(rep.damaged[0].page, Some(1));
    // 가리기: 사용자가 허용하기 전에는 진행하지 않는다
    let e = redact(
        &src,
        &Config::default(),
        &JobOptions::default(),
        &Selection::Auto,
        &BTreeSet::new(),
    )
    .unwrap_err();
    assert!(e.to_string().contains("손상"), "{e}");
}

#[test]
fn damaged_keep_masks_readable_part_and_warns_possible_miss() {
    let opts = JobOptions {
        damaged: DamagedPolicy::Keep,
        ..Default::default()
    };
    let o = redact(
        &tail_garbage(),
        &Config::default(),
        &opts,
        &Selection::Auto,
        &BTreeSet::new(),
    )
    .unwrap();
    assert!(!contains(&o.bytes, PII.as_bytes()));
    assert!(o.possibly_missed().contains(&1));
    assert!(
        o.warnings
            .iter()
            .any(|w| w.message.contains("놓쳤을 수 있")),
        "{:?}",
        o.warnings
    );
}

#[test]
fn damaged_image_policy_rasterizes_the_page_and_drops_unread_tail() {
    let opts = JobOptions {
        damaged: DamagedPolicy::Image,
        dpi: 72,
        ..Default::default()
    };
    let o = redact(
        &tail_garbage(),
        &Config::default(),
        &opts,
        &Selection::Auto,
        &BTreeSet::new(),
    )
    .unwrap();
    assert_eq!(o.rasterized, vec![1]);
    // 못 읽은 뒷부분의 전화번호는 결과에 없고, 텍스트 층도 없다
    assert!(!contains(&o.bytes, b"010-1234-5678") && !contains(&o.bytes, PII.as_bytes()));
    let doc = load(&o.bytes, None, &Limits::default()).unwrap();
    assert!(extract_text(&doc, &Limits::default()).unwrap()[0]
        .trim()
        .is_empty());
    assert!(o.damaged_after.is_empty(), "이미지 쪽은 다시 읽을 수 있다");
    assert!(o
        .warnings
        .iter()
        .any(|w| w.message.contains("놓쳤을 수 있")));
}

#[test]
fn corrupt_compressed_stream_makes_page_unreadable_but_other_pages_still_processed() {
    let p1 = show_cid("F1", 12.0, 72.0, 700.0, &format!("주민등록번호 {PII}"));
    let p2 = show_cid("F1", 12.0, 72.0, 700.0, "전화 010-1234-5678");
    let mut src = make_pdf(
        &[p1, p2],
        &Opts {
            compress: true,
            ..Opts::default()
        },
    );
    // 쪽 1의 압축 스트림 한가운데를 망가뜨린다(첫 FlateDecode 스트림)
    let at = src.windows(11).position(|w| w == b"FlateDecode").unwrap();
    let s = at + src[at..].windows(7).position(|w| w == b"stream\n").unwrap() + 7;
    for b in &mut src[s + 8..s + 16] {
        *b ^= 0xA5;
    }
    let rep = inspect(&src, &Config::default(), &JobOptions::default()).unwrap();
    assert!(
        rep.damaged
            .iter()
            .any(|d| d.page == Some(1) && d.unreadable),
        "{:?}",
        rep.damaged
    );
    assert!(
        rep.findings.iter().any(|f| f.page == 2),
        "다른 쪽은 계속 처리"
    );
    let opts = JobOptions {
        damaged: DamagedPolicy::Keep,
        ..Default::default()
    };
    let o = redact(
        &src,
        &Config::default(),
        &opts,
        &Selection::Auto,
        &BTreeSet::new(),
    )
    .unwrap();
    assert!(o
        .warnings
        .iter()
        .any(|w| w.page == Some(1) && w.message.contains("놓쳤을 수 있")));
    let doc = load(&o.bytes, None, &Limits::default()).unwrap();
    let lim = Limits {
        lenient: true,
        ..Limits::default()
    };
    let p2 = tailredact_pdf::analyze_page(&doc, 2, doc.get_pages()[&2], &lim).unwrap();
    assert!(
        !p2.text.text.contains("010-1234-5678"),
        "쪽 2는 가려져야 함"
    );
}

#[test]
fn excluded_findings_are_not_redacted() {
    let src = two_pages();
    let rep = inspect(&src, &Config::default(), &JobOptions::default()).unwrap();
    let ids: BTreeSet<usize> = rep.findings.iter().map(|f| f.id).collect();
    let o = redact(
        &src,
        &Config::default(),
        &JobOptions::default(),
        &Selection::Auto,
        &ids,
    )
    .unwrap();
    assert_eq!(o.rects_drawn, 0);
    assert!(
        contains(&o.bytes, b"D55C") || o.residual == ids.len(),
        "제외한 항목은 남는다"
    );
    assert_eq!(o.residual, ids.len());
}

fn tail_garbage_in_unused_form() -> Vec<u8> {
    let page = show_cid("F1", 12.0, 72.0, 700.0, "본문 문장");
    make_pdf(
        &[page],
        &Opts {
            unused_form: Some(format!(
                "{}(unterminated 010-1234-5678 ",
                show_cid("F1", 12.0, 72.0, 600.0, "부록 문장")
            )),
            ..Opts::default()
        },
    )
}

#[test]
fn damage_in_unused_form_is_reported_not_silent() {
    // 리뷰 지적: 쪽에서 쓰이지 않는 스트림의 부분 손상이 보고되지 않아 개인정보가 남아도 "완료"로 보였다
    let src = tail_garbage_in_unused_form();
    let rep = inspect(&src, &Config::default(), &JobOptions::default()).unwrap();
    assert!(
        rep.damaged
            .iter()
            .any(|d| d.page.is_none() && !d.unreadable),
        "{:?}",
        rep.damaged
    );
    let opts = JobOptions {
        damaged: DamagedPolicy::Keep,
        ..Default::default()
    };
    let o = redact(
        &src,
        &Config::default(),
        &opts,
        &Selection::Auto,
        &BTreeSet::new(),
    )
    .unwrap();
    assert!(o.possibly_missed().contains(&0), "쪽 밖 손상은 0으로 표시");
    assert!(o
        .warnings
        .iter()
        .any(|w| w.message.contains("놓쳤을 수 있")));
    // 기본(거부)이면 진행하지 않는다
    assert!(redact(
        &src,
        &Config::default(),
        &JobOptions::default(),
        &Selection::Auto,
        &BTreeSet::new()
    )
    .is_err());
}

#[test]
fn rasterize_all_drops_inherited_resources_unused_forms_and_orphan_pages() {
    // 리뷰 지적: Pages 노드가 가진 /Resources(글꼴)와 미사용 폼·트리 밖 쪽이 "모든 쪽 이미지 변환" 뒤에도 남았다
    let page = show_cid("F1", 12.0, 72.0, 700.0, "본문 문장 가나다");
    let src = make_pdf(
        &[page],
        &Opts {
            unused_form: Some(show_cid("F1", 12.0, 72.0, 600.0, "숨은폼문구라마바")),
            orphan_page: Some(show_cid("F1", 12.0, 72.0, 500.0, "고아쪽문구사아자")),
            ..Opts::default()
        },
    );
    // 쪽의 Resources를 Pages 노드로 옮긴다(상속)
    let mut doc = load(&src, None, &Limits::default()).unwrap();
    let pid = doc.get_pages()[&1];
    let res = doc
        .get_dictionary_mut(pid)
        .unwrap()
        .remove(b"Resources")
        .unwrap();
    let parent = doc
        .get_dictionary(pid)
        .unwrap()
        .get(b"Parent")
        .unwrap()
        .as_reference()
        .unwrap();
    doc.get_dictionary_mut(parent)
        .unwrap()
        .set("Resources", res);
    let mut moved = Vec::new();
    doc.save_to(&mut moved).unwrap();

    let opts = JobOptions {
        raster: RasterMode::AllPages,
        dpi: 50,
        ..Default::default()
    };
    let o = redact(
        &moved,
        &Config::default(),
        &opts,
        &Selection::Auto,
        &BTreeSet::new(),
    )
    .unwrap();
    assert_eq!(o.rasterized, vec![1]);
    let out = load(&o.bytes, None, &Limits::default()).unwrap();
    for obj in out.objects.values() {
        let data = match obj {
            Object::Stream(st) => st
                .decompressed_content()
                .unwrap_or_else(|_| st.content.clone()),
            Object::Dictionary(d) => format!("{d:?}").into_bytes(),
            _ => continue,
        };
        for bad in [&b"/Font"[..], b"/Type0", b"/ToUnicode", b" Tj", b"BT"] {
            assert!(
                !contains(&data, bad),
                "남음: {:?}",
                String::from_utf8_lossy(bad)
            );
        }
    }
    assert!(!contains(&o.bytes, b"/Font"));
}

#[test]
fn page_zero_findings_do_not_cause_noise_warnings() {
    let src = make_pdf(
        &[show_cid("F1", 12.0, 72.0, 700.0, "본문")],
        &Opts {
            unused_form: Some(show_cid("F1", 12.0, 72.0, 600.0, "전화 010-1234-5678")),
            ..Opts::default()
        },
    );
    let o = redact(
        &src,
        &Config::default(),
        &JobOptions::default(),
        &Selection::Auto,
        &BTreeSet::new(),
    )
    .unwrap();
    assert!(
        !o.warnings
            .iter()
            .any(|w| w.message.contains("없는 쪽 번호")),
        "{:?}",
        o.warnings
    );
    assert_eq!(o.residual, 0, "미사용 폼의 번호는 따로 지워진다");
}

#[test]
fn many_pages_rasterize_page_by_page() {
    let pages: Vec<String> = (0..40)
        .map(|i| {
            show_cid(
                "F1",
                12.0,
                72.0,
                700.0,
                &format!("전화 010-1234-56{:02}", i % 100),
            )
        })
        .collect();
    let opts = JobOptions {
        raster: RasterMode::AllPages,
        dpi: 72,
        ..Default::default()
    };
    let o = redact(
        &make_pdf(&pages, &Opts::default()),
        &Config::default(),
        &opts,
        &Selection::Auto,
        &BTreeSet::new(),
    )
    .unwrap();
    assert_eq!(o.rasterized.len(), 40);
    assert!(o.raster_failed.is_empty());
}

#[test]
fn write_atomic_never_follows_or_clobbers_existing_temp_files() {
    let d = std::env::temp_dir().join(format!("tr-atomic-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    let dest = d.join("out.pdf");
    // 같은 이름 규칙의 임시 파일이 미리 있어도(다른 데이터) 건드리지 않는다
    let victim = d.join(format!("out.pdf.{}.0.tmp", std::process::id()));
    std::fs::write(&victim, b"keep me").unwrap();
    tailredact_pdf::job::write_atomic(&dest, b"data").unwrap();
    assert_eq!(std::fs::read(&dest).unwrap(), b"data");
    assert_eq!(std::fs::read(&victim).unwrap(), b"keep me");
}
