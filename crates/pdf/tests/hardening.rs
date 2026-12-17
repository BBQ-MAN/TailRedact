#![allow(clippy::unwrap_used, clippy::expect_used)]
//! 독립 점검에서 나온 구멍을 막은 것을 지키는 회귀 시험(실패는 모두 "조용히 통과"가 아니라 오류/삭제여야 한다).

use lopdf::{dictionary, Dictionary, Object, StringFormat};
use std::collections::BTreeMap;
use tailredact_core::{Config, Kind};
use tailredact_pdf::redact::{redact_pages, redact_unreached, save, Plan};
use tailredact_pdf::scrub::{scrub, ScrubOptions};
use tailredact_pdf::testgen::*;
use tailredact_pdf::{load, scan_document, Error, Limits, Rect};

fn lim() -> Limits {
    Limits::default()
}

fn contains(hay: &[u8], needle: &str) -> bool {
    let n = needle.as_bytes();
    hay.windows(n.len()).any(|w| w == n)
}

fn all_streams(pdf: &[u8]) -> Vec<Vec<u8>> {
    let doc = lopdf::Document::load_mem(pdf).unwrap();
    let mut v = vec![pdf.to_vec()];
    for o in doc.objects.values() {
        if let Object::Stream(s) = o {
            v.push(
                s.decompressed_content()
                    .unwrap_or_else(|_| s.content.clone()),
            );
        }
    }
    v
}

fn leaks(pdf: &[u8], needle: &str) -> bool {
    all_streams(pdf).iter().any(|b| contains(b, needle))
}

#[test]
fn undecodable_content_is_an_error_not_a_silent_truncation() {
    let page =
        "BT /F2 12 Tf 72 700 Td (hello) Tj ET\n) \nBT /F2 12 Tf 72 650 Td (010-1234-5678) Tj ET\n"
            .to_string();
    let doc = load(&make_pdf(&[page], &Opts::default()), None, &lim()).unwrap();
    let r = scan_document(&doc, &Config::default(), &lim());
    assert!(matches!(r, Err(Error::Pdf(_))), "{r:?}");
}

#[test]
fn too_deeply_nested_forms_fail_closed() {
    let mut b = Builder::new();
    let cat = b.reserve();
    let pages = b.reserve();
    let font = b.add("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>");
    let mut next = b.add_stream(
        &format!("/Type /XObject /Subtype /Form /BBox [0 0 1 1] /Resources << /Font << /F2 {font} 0 R >> >>"),
        b"BT /F2 12 Tf 72 700 Td (010-1234-5678) Tj ET",
        false,
    );
    for _ in 0..10 {
        next = b.add_stream(
            &format!("/Type /XObject /Subtype /Form /BBox [0 0 1 1] /Resources << /XObject << /Fm {next} 0 R >> >>"),
            b"/Fm Do",
            false,
        );
    }
    let cs = b.add_stream("", b"/Fm Do", false);
    let page = b.add(format!(
        "<< /Type /Page /Parent {pages} 0 R /MediaBox [0 0 595 842] /Resources << /XObject << /Fm {next} 0 R >> >> /Contents {cs} 0 R >>"
    ));
    b.set(
        pages,
        format!("<< /Type /Pages /Count 1 /Kids [{page} 0 R] >>"),
    );
    b.set(cat, format!("<< /Type /Catalog /Pages {pages} 0 R >>"));
    let doc = load(&b.finish(cat, ""), None, &lim()).unwrap();
    let r = scan_document(&doc, &Config::default(), &lim());
    assert!(matches!(r, Err(Error::Limit(_))), "{r:?}");
}

#[test]
fn unreached_forms_stamp_appearances_and_orphan_pages_are_scanned_and_redacted() {
    let opts = Opts {
        unused_form: Some(show_simple(12.0, 10.0, 10.0, "unused 010-1111-2222")),
        stamp_ap: Some(show_simple(12.0, 10.0, 10.0, "stamp 010-3333-4444")),
        orphan_page: Some(show_simple(12.0, 72.0, 700.0, "orphan 010-5555-6666")),
        compress: true,
        ..Opts::default()
    };
    let pdf = make_pdf(
        &[show_simple(12.0, 72.0, 700.0, "visible 010-7777-8888")],
        &opts,
    );
    for n in ["010-1111-2222", "010-3333-4444", "010-5555-6666"] {
        assert!(leaks(&pdf, n), "대조군 {n}");
    }
    let mut doc = load(&pdf, None, &lim()).unwrap();
    let rep = scan_document(&doc, &Config::default(), &lim()).unwrap();
    assert_eq!(
        rep.findings.iter().filter(|f| f.page == 0).count(),
        3,
        "{:?}",
        rep.findings
    );
    // 일반 경로(쪽 트리) + 도달 불가 경로
    let mut plan: Plan = BTreeMap::new();
    for f in rep.findings.iter().filter(|f| f.page > 0) {
        plan.entry(f.page).or_default().extend(f.rects.clone());
    }
    redact_pages(&mut doc, &plan, &lim()).unwrap();
    let st = redact_unreached(&mut doc, &Config::default(), &lim()).unwrap();
    assert!(st.glyphs_removed >= 30, "{st:?}");
    let out = save(&mut doc).unwrap();
    for n in [
        "010-1111",
        "010-3333",
        "010-5555",
        "010-7777",
        "1111-2222",
        "3333-4444",
        "5555-6666",
    ] {
        assert!(!leaks(&out, n), "남음: {n}");
    }
    let doc2 = load(&out, None, &lim()).unwrap();
    assert!(scan_document(&doc2, &Config::default(), &lim())
        .unwrap()
        .findings
        .is_empty());
}

#[test]
fn indirect_annotation_strings_and_indirect_uri_actions_are_masked() {
    let opts = Opts {
        annots: vec![
            "<< /Type /Annot /Subtype /Text /Rect [0 0 9 9] /Contents (x) >>".into(),
            "<< /Type /Annot /Subtype /Link /Rect [0 0 5 5] /A << /S /URI /URI (x) >> >>".into(),
        ],
        ..Opts::default()
    };
    let mut doc = load(&make_pdf(&[String::new()], &opts), None, &lim()).unwrap();
    let s = doc.add_object(Object::String(
        b"call 010-7777-8888".to_vec(),
        StringFormat::Literal,
    ));
    let act = doc.add_object(Object::Dictionary(dictionary! {
        "S" => "URI", "URI" => Object::string_literal("mailto:gildong@example.com")
    }));
    let ids: Vec<_> = doc
        .objects
        .iter()
        .filter(|(_, o)| matches!(o, Object::Dictionary(d) if d.get(b"Subtype").ok().and_then(|x| x.as_name().ok()) == Some(b"Text") || d.get(b"Subtype").ok().and_then(|x| x.as_name().ok()) == Some(b"Link")))
        .map(|(i, _)| *i)
        .collect();
    for id in ids {
        let d = doc.get_dictionary_mut(id).unwrap();
        if d.get(b"Subtype").unwrap().as_name().unwrap() == b"Text" {
            d.set("Contents", Object::Reference(s));
        } else {
            d.set("A", Object::Reference(act));
        }
    }
    scrub(&mut doc, &Config::default(), &ScrubOptions::default());
    let out = save(&mut doc).unwrap();
    assert!(!leaks(&out, "010-7777") && !leaks(&out, "gildong@example"));
}

#[test]
fn marked_content_properties_actual_text_is_masked() {
    let page = "/Span /MC0 BDC\nBT /F2 12 Tf 72 700 Td (010-1234-5678) Tj ET\nEMC\n".to_string();
    let mut doc = load(&make_pdf(&[page], &Opts::default()), None, &lim()).unwrap();
    let pid = *doc.get_pages().get(&1).unwrap();
    let res = doc
        .get_dictionary_mut(pid)
        .unwrap()
        .get_mut(b"Resources")
        .unwrap()
        .as_dict_mut()
        .unwrap();
    let mut props = Dictionary::new();
    props.set(
        "MC0",
        Object::Dictionary(
            dictionary! { "ActualText" => Object::string_literal("secret 010-1234-5678") },
        ),
    );
    res.set("Properties", Object::Dictionary(props));
    assert!(leaks(&save(&mut doc.clone()).unwrap(), "010-1234-5678"));
    // 본문 삭제 + 정리
    let rep = scan_document(&doc, &Config::default(), &lim()).unwrap();
    let mut plan: Plan = BTreeMap::new();
    for f in rep.findings {
        plan.entry(f.page).or_default().extend(f.rects);
    }
    redact_pages(&mut doc, &plan, &lim()).unwrap();
    scrub(&mut doc, &Config::default(), &ScrubOptions::default());
    assert!(!leaks(&save(&mut doc).unwrap(), "010-1234-5678"));
}

#[test]
fn flipped_review_rect_is_normalized_and_empty_rect_warns() {
    let page = show_simple(12.0, 72.0, 700.0, "SECRETWORD");
    let mut doc = load(&make_pdf(&[page], &Opts::default()), None, &lim()).unwrap();
    let flipped = Rect {
        x0: 200.0,
        y0: 720.0,
        x1: 60.0,
        y1: 690.0,
    };
    let empty = Rect {
        x0: 400.0,
        y0: 100.0,
        x1: 420.0,
        y1: 110.0,
    };
    let plan: Plan = BTreeMap::from([(1, vec![flipped, empty])]);
    let st = redact_pages(&mut doc, &plan, &lim()).unwrap();
    assert!(st.glyphs_removed >= 10, "{st:?}");
    assert!(
        st.warnings
            .iter()
            .any(|w| w.message.contains("지울 글자가 없습니다")),
        "{:?}",
        st.warnings
    );
    assert!(!leaks(&save(&mut doc).unwrap(), "SECRET"));
}

#[test]
fn glyph_cap_stops_giant_strings() {
    let page = format!("BT /F2 12 Tf 72 700 Td ({}) Tj ET", "a".repeat(5000));
    let doc = load(&make_pdf(&[page], &Opts::default()), None, &lim()).unwrap();
    let small = Limits {
        max_glyphs: 1000,
        ..lim()
    };
    assert!(matches!(
        scan_document(&doc, &Config::default(), &small),
        Err(Error::Limit(_))
    ));
}

#[test]
fn scrambled_stream_order_cell_by_cell_digits_and_rotation_are_detected() {
    // 뒷부분을 먼저 그림
    let a = show_simple(12.0, 150.0, 700.0, "5678") + &show_simple(12.0, 72.0, 700.0, "010-1234-");
    // 자릿수를 20pt 간격 칸마다 한 글자씩
    let digits: String = "900101-1234568"
        .chars()
        .enumerate()
        .map(|(i, c)| show_simple(12.0, 72.0 + 20.0 * i as f64, 600.0, &c.to_string()))
        .collect();
    // 90도 회전
    let rot = "BT /F2 12 Tf 0 1 -1 0 400 300 Tm (010-4321-8765) Tj ET\n".to_string();
    let doc = load(
        &make_pdf(&[a + &digits + &rot], &Opts::default()),
        None,
        &lim(),
    )
    .unwrap();
    let rep = scan_document(&doc, &Config::default(), &lim()).unwrap();
    let got: Vec<(Kind, String)> = rep
        .findings
        .iter()
        .map(|f| (f.kind, f.text.replace(' ', "")))
        .collect();
    assert!(
        got.iter()
            .any(|(k, t)| *k == Kind::Mobile && t.contains("5678") && t.contains("010")),
        "{got:?}"
    );
    assert!(
        got.iter()
            .any(|(k, t)| *k == Kind::Rrn && t.contains("1234568")),
        "{got:?}"
    );
    assert!(
        got.iter()
            .any(|(k, t)| *k == Kind::Mobile && t == "010-4321-8765"),
        "회전 글자: {got:?}"
    );
}

#[test]
fn rotated_text_is_removed_geometrically() {
    let page = "BT /F2 12 Tf 0 1 -1 0 400 300 Tm (call 010-4321-8765 now) Tj ET\n".to_string();
    let mut doc = load(&make_pdf(&[page], &Opts::default()), None, &lim()).unwrap();
    let rep = scan_document(&doc, &Config::default(), &lim()).unwrap();
    let mut plan: Plan = BTreeMap::new();
    for f in rep.findings {
        plan.entry(f.page).or_default().extend(f.rects);
    }
    redact_pages(&mut doc, &plan, &lim()).unwrap();
    assert!(!leaks(&save(&mut doc).unwrap(), "4321-8765"));
}
