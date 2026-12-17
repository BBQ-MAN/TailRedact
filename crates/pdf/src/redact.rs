//! 실제 삭제(redaction). 검은 상자만 덮지 않고, 글자 코드를 콘텐츠 스트림에서 제거한다.
//!
//! 순서: 쪽 해석 → 사각형 안에 중심이 든 글자 선별 → 해당 문자열에서 코드 바이트 제거
//! (뒤따르는 글자는 TJ 간격으로 제자리 유지) → 검은 사각형 추가 → 같은 쪽을 다시 해석해 검증.

use crate::interp::{scan_page, Glyph, Rect, StreamRef};
use crate::{Error, Limits, Warning};
use lopdf::content::{Content, Operation};
use lopdf::{Dictionary, Document, Object, ObjectId, Stream, StringFormat};
use std::collections::BTreeMap;

#[derive(Debug, Default)]
pub struct RedactStats {
    pub glyphs_removed: usize,
    pub rects_drawn: usize,
    pub pages_changed: usize,
    pub warnings: Vec<Warning>,
}

/// 쪽 번호(1부터) → 가릴 사각형들.
pub type Plan = BTreeMap<u32, Vec<Rect>>;

/// 한 글자의 제거 정보(간격 보정용).
#[derive(Clone, Copy)]
struct Hit {
    byte: usize,
    len: usize,
    w0: f64,
    extra: f64,
    fs: f64,
}

type Key = (usize, usize); // (연산자 번호, TJ 안 요소 번호)

fn group(glyphs: &[&Glyph]) -> BTreeMap<StreamRef, BTreeMap<Key, Vec<Hit>>> {
    let mut m: BTreeMap<StreamRef, BTreeMap<Key, Vec<Hit>>> = BTreeMap::new();
    for g in glyphs {
        m.entry(g.src.stream)
            .or_default()
            .entry((g.src.op, g.src.elem))
            .or_default()
            .push(Hit {
                byte: g.src.byte,
                len: g.src.len,
                w0: g.w0,
                extra: g.extra,
                fs: g.font_size,
            });
    }
    for km in m.values_mut() {
        for v in km.values_mut() {
            v.sort_by_key(|h| h.byte);
        }
    }
    m
}

/// 문자열에서 `hits`의 바이트를 빼고, 빠진 폭만큼 TJ 간격 숫자를 끼운 요소 목록을 만든다.
fn rebuild(s: &[u8], fmt: StringFormat, hits: &[Hit]) -> Vec<Object> {
    let mut out = Vec::new();
    let mut cursor = 0;
    let mut i = 0;
    while i < hits.len() {
        let start = hits[i].byte;
        let mut end = start;
        let mut shift = 0.0;
        while i < hits.len() && hits[i].byte == end {
            let h = hits[i];
            shift += 1000.0 * h.w0;
            if h.fs.abs() > f64::EPSILON {
                shift += 1000.0 * h.extra / h.fs;
            }
            end += h.len;
            i += 1;
        }
        if start > cursor {
            out.push(Object::String(s[cursor..start.min(s.len())].to_vec(), fmt));
        }
        if shift != 0.0 {
            out.push(Object::Real(-shift));
        }
        cursor = end.min(s.len());
    }
    if cursor < s.len() {
        out.push(Object::String(s[cursor..].to_vec(), fmt));
    }
    out
}

fn tj(items: Vec<Object>) -> Operation {
    Operation::new("TJ", vec![Object::Array(items)])
}

/// 연산자 목록에서 지정한 글자들을 지운다. 지운 연산자가 `'`/`"`이면 같은 효과의 연산자들로 풀어 쓴다.
fn rewrite(ops: &[Operation], hits: &BTreeMap<Key, Vec<Hit>>) -> Vec<Operation> {
    let mut out = Vec::with_capacity(ops.len());
    for (idx, op) in ops.iter().enumerate() {
        let touched = hits.range((idx, 0)..(idx + 1, 0)).next().is_some();
        if !touched {
            out.push(op.clone());
            continue;
        }
        let get = |elem: usize| hits.get(&(idx, elem));
        match (op.operator.as_str(), op.operands.last()) {
            ("Tj", Some(Object::String(s, f))) => {
                out.push(tj(rebuild(s, *f, get(0).map_or(&[][..], |v| v))));
            }
            ("'", Some(Object::String(s, f))) => {
                out.push(Operation::new("T*", vec![]));
                out.push(tj(rebuild(s, *f, get(0).map_or(&[][..], |v| v))));
            }
            ("\"", Some(Object::String(s, f))) if op.operands.len() == 3 => {
                out.push(Operation::new("Tw", vec![op.operands[0].clone()]));
                out.push(Operation::new("Tc", vec![op.operands[1].clone()]));
                out.push(Operation::new("T*", vec![]));
                out.push(tj(rebuild(s, *f, get(0).map_or(&[][..], |v| v))));
            }
            ("TJ", Some(Object::Array(arr))) => {
                let mut items = Vec::new();
                for (k, el) in arr.iter().enumerate() {
                    match (el, get(k)) {
                        (Object::String(s, f), Some(h)) => items.extend(rebuild(s, *f, h)),
                        _ => items.push(el.clone()),
                    }
                }
                out.push(tj(items));
            }
            _ => out.push(op.clone()),
        }
    }
    out
}

/// 마크된 콘텐츠의 `ActualText`/`Alt`/`E`에는 원문이 그대로 들어 있을 수 있어 지운다.
fn strip_marked_text(ops: &mut [Operation]) {
    for op in ops {
        if matches!(op.operator.as_str(), "BDC" | "DP") {
            for o in &mut op.operands {
                if let Object::Dictionary(d) = o {
                    for k in [&b"ActualText"[..], b"Alt", b"E", b"TU"] {
                        d.remove(k);
                    }
                }
            }
        }
    }
}

fn encode(ops: Vec<Operation>) -> Result<Vec<u8>, Error> {
    Content { operations: ops }
        .encode()
        .map_err(|e| Error::Pdf(format!("콘텐츠 인코딩 실패: {e}")))
}

fn rect_ops(rects: &[Rect]) -> Vec<u8> {
    let mut s = String::from("q 0 g 0 G\n");
    for r in rects {
        let r = r.pad(0.6);
        s.push_str(&format!(
            "{:.3} {:.3} {:.3} {:.3} re f\n",
            r.x0,
            r.y0,
            r.w(),
            r.h()
        ));
    }
    s.push_str("Q\n");
    s.into_bytes()
}

fn in_any(rects: &[Rect], g: &Glyph) -> bool {
    rects.iter().any(|r| r.contains(g.rect.cx(), g.rect.cy()))
}

/// 사각형 수 × 글자 수가 너무 크면 중단(적대적 입력의 시간 폭주 방지).
const MAX_WORK: usize = 2_000_000_000;

/// 계획대로 삭제를 적용한다.
pub fn redact_pages(doc: &mut Document, plan: &Plan, lim: &Limits) -> Result<RedactStats, Error> {
    let mut stats = RedactStats::default();
    let pages = doc.get_pages();
    for (&number, rects) in plan {
        if rects.is_empty() {
            continue;
        }
        let Some(&pid) = pages.get(&number) else {
            stats.warnings.push(Warning {
                page: Some(number),
                message: "없는 쪽 번호라 건너뜀".into(),
            });
            continue;
        };
        // 검토 파일에서 온 사각형은 x0>x1처럼 뒤집혀 있을 수 있다.
        let rects: Vec<Rect> = rects
            .iter()
            .map(|r| Rect::new(r.x0, r.y0, r.x1, r.y1))
            .collect();
        redact_page(doc, number, pid, &rects, lim, &mut stats)?;
    }
    Ok(stats)
}

/// 폼 XObject에 속한 글자 삭제를 제자리에 적용한다. `wrap`이 있으면 그 폼 끝에 가림 상자도 그린다.
fn apply_form_rewrites(
    doc: &mut Document,
    scan: &crate::interp::PageScan,
    groups: &BTreeMap<StreamRef, BTreeMap<Key, Vec<Hit>>>,
    wrap: Option<(ObjectId, &[Rect])>,
    number: u32,
    stats: &mut RedactStats,
) -> Result<(), Error> {
    for (stream, hits) in groups {
        let StreamRef::Form(fid) = stream else {
            continue;
        };
        if scan.form_uses.get(fid).copied().unwrap_or(0) > 1 {
            stats.warnings.push(Warning {
                page: Some(number),
                message: "여러 번 쓰이는 폼 XObject 안의 글자를 지워 같은 폼을 쓰는 다른 위치의 글자도 함께 지워집니다".into(),
            });
        }
        let Some(ops) = scan.forms.get(fid) else {
            continue;
        };
        let mut new_ops = rewrite(ops, hits);
        strip_marked_text(&mut new_ops);
        let mut bytes = encode(new_ops)?;
        if let Some((wid, rects)) = wrap.filter(|w| w.0 == *fid) {
            let _ = wid;
            let mut b = b"q\n".to_vec();
            b.extend(bytes);
            b.extend_from_slice(b"\nQ\n");
            b.extend(rect_ops(rects));
            bytes = b;
        }
        if let Ok(Object::Stream(st)) = doc.get_object_mut(*fid) {
            st.set_plain_content(bytes);
            let _ = st.compress();
        }
    }
    Ok(())
}

fn hit_glyphs<'a>(
    scan: &'a crate::interp::PageScan,
    rects: &[Rect],
    number: u32,
    stats: &mut RedactStats,
) -> Result<Vec<&'a Glyph>, Error> {
    if rects.len().saturating_mul(scan.glyphs.len()) > MAX_WORK {
        return Err(Error::Limit(
            "가릴 영역과 글자 수의 곱이 너무 큽니다".into(),
        ));
    }
    let hits: Vec<&Glyph> = scan.glyphs.iter().filter(|g| in_any(rects, g)).collect();
    for r in rects {
        if !scan
            .glyphs
            .iter()
            .any(|g| r.contains(g.rect.cx(), g.rect.cy()))
        {
            stats.warnings.push(Warning {
                page: Some(number),
                message: format!(
                    "사각형 [{:.0},{:.0},{:.0},{:.0}] 안에 지울 글자가 없습니다(이미지·빈 영역이면 정상, 좌표를 확인하세요)",
                    r.x0, r.y0, r.x1, r.y1
                ),
            });
        }
    }
    Ok(hits)
}

pub(crate) fn redact_page(
    doc: &mut Document,
    number: u32,
    pid: ObjectId,
    rects: &[Rect],
    lim: &Limits,
    stats: &mut RedactStats,
) -> Result<(), Error> {
    let mut scan = scan_page(doc, pid, lim)?;
    let hits = hit_glyphs(&scan, rects, number, stats)?;
    stats.glyphs_removed += hits.len();
    let groups = group(&hits);
    apply_form_rewrites(doc, &scan, &groups, None, number, stats)?;

    let mut ops = match groups.get(&StreamRef::Page) {
        Some(h) => rewrite(&scan.ops, h),
        None => std::mem::take(&mut scan.ops),
    };
    strip_marked_text(&mut ops);
    let mut bytes = b"q\n".to_vec();
    bytes.extend(encode(ops)?);
    bytes.extend_from_slice(b"\nQ\n");
    bytes.extend(rect_ops(rects));
    let mut stream = Stream::new(Dictionary::new(), bytes);
    let _ = stream.compress();
    let new_id = doc.add_object(Object::Stream(stream));
    doc.get_dictionary_mut(pid)
        .map_err(|e| Error::Pdf(e.to_string()))?
        .set("Contents", Object::Reference(new_id));
    stats.rects_drawn += rects.len();
    stats.pages_changed += 1;

    // 검증: 같은 쪽을 다시 해석해 사각형 안에 글자가 하나도 남지 않았는지 본다.
    let after = scan_page(doc, pid, lim)?;
    if let Some(g) = after.glyphs.iter().find(|g| in_any(rects, g)) {
        return Err(Error::Pdf(format!(
            "삭제 검증 실패: 쪽 {number}에 글자가 남음(위치 {:.0},{:.0})",
            g.rect.cx(),
            g.rect.cy()
        )));
    }
    Ok(())
}

/// 쪽 트리에서 실행되지 않지만 파일에 남은 글자 담는 스트림(미사용 폼·패턴·주석 겉모양·트리 밖 쪽)에서
/// 탐지된 개인정보를 지운다. 이런 곳은 일반 삭제 경로가 보지 못해 따로 훑는다.
pub fn redact_unreached(
    doc: &mut Document,
    det: &dyn crate::Detector,
    lim: &Limits,
) -> Result<RedactStats, Error> {
    let mut stats = RedactStats::default();
    let un = crate::unreached(doc, lim)?;
    let mut next = 0usize;
    for fid in un.forms {
        let scan = match crate::interp::scan_form(doc, fid, lim) {
            Ok(s) => s,
            // 관대한 모드: 못 읽는 미사용 스트림은 건너뛴다(scan 보고의 `damaged`에 이미 올라 있다).
            Err(Error::Pdf(_)) if lim.lenient => continue,
            Err(e) => return Err(e),
        };
        let (t, v) = (
            crate::text::build(&scan.glyphs),
            crate::text::build_visual(&scan.glyphs),
        );
        let found = crate::findings_from(&scan.glyphs, [&t, &v], det, 0, &mut next);
        let rects: Vec<Rect> = found.into_iter().flat_map(|f| f.rects).collect();
        if rects.is_empty() {
            continue;
        }
        let hits = hit_glyphs(&scan, &rects, 0, &mut stats)?;
        stats.glyphs_removed += hits.len();
        let groups = group(&hits);
        apply_form_rewrites(doc, &scan, &groups, Some((fid, &rects)), 0, &mut stats)?;
        stats.rects_drawn += rects.len();
        stats.pages_changed += 1;
        let after = crate::interp::scan_form(doc, fid, lim)?;
        if after.glyphs.iter().any(|g| in_any(&rects, g)) {
            return Err(Error::Pdf(format!(
                "삭제 검증 실패: 미사용 스트림 {} {}에 글자가 남음",
                fid.0, fid.1
            )));
        }
    }
    for pid in un.pages {
        let info = match crate::analyze_page(doc, 0, pid, lim) {
            Ok(i) => i,
            Err(Error::Pdf(_)) if lim.lenient => continue,
            Err(e) => return Err(e),
        };
        let found = crate::findings_for(&info, det, &mut next);
        let rects: Vec<Rect> = found.into_iter().flat_map(|f| f.rects).collect();
        if !rects.is_empty() {
            redact_page(doc, 0, pid, &rects, lim, &mut stats)?;
        }
    }
    Ok(stats)
}

/// 저장 전 정리 후 바이트로 직렬화(전체 다시 쓰기: 증분 저장 이전 버전·고아 객체 제거).
pub fn save(doc: &mut Document) -> Result<Vec<u8>, Error> {
    doc.prune_objects();
    let mut out = Vec::new();
    doc.save_to(&mut out)
        .map_err(|e| Error::Pdf(format!("저장 실패: {e}")))?;
    Ok(out)
}
