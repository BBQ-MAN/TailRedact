//! 메타데이터·첨부·주석·양식 값·북마크·구조 트리의 개인정보 정리.

use crate::Detector;
use lopdf::{Document, Object, ObjectId};
use std::collections::BTreeSet;

#[derive(Debug, Clone)]
pub struct ScrubOptions {
    pub metadata: bool,
    pub attachments: bool,
    pub annotations: bool,
    pub bookmarks: bool,
    pub structure: bool,
}

impl Default for ScrubOptions {
    fn default() -> Self {
        ScrubOptions {
            metadata: true,
            attachments: true,
            annotations: true,
            bookmarks: true,
            structure: true,
        }
    }
}

#[derive(Debug, Default)]
pub struct ScrubStats {
    pub info_removed: bool,
    pub metadata_keys_removed: usize,
    pub attachments_removed: usize,
    pub strings_masked: usize,
}

/// PDF 텍스트 문자열(UTF-16BE/UTF-8 BOM 또는 PDFDocEncoding≈Latin-1)을 풀어 쓴다.
fn decode(b: &[u8]) -> (String, bool) {
    if let Some(r) = b.strip_prefix(&[0xFE, 0xFF]) {
        let u: Vec<u16> = r
            .chunks(2)
            .map(|c| ((c[0] as u16) << 8) | c.get(1).copied().unwrap_or(0) as u16)
            .collect();
        return (String::from_utf16_lossy(&u), true);
    }
    if let Some(r) = b.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        return (String::from_utf8_lossy(r).into_owned(), true);
    }
    (b.iter().map(|&c| c as char).collect(), false)
}

fn encode(s: &str, wide: bool) -> Vec<u8> {
    if !wide && s.chars().all(|c| (c as u32) < 256) {
        return s.chars().map(|c| c as u8).collect();
    }
    let mut o = vec![0xFE, 0xFF];
    for u in s.encode_utf16() {
        o.extend_from_slice(&u.to_be_bytes());
    }
    o
}

/// 탐지된 부분을 `*`로 바꾼 새 문자열 바이트. 탐지가 없으면 None.
fn mask_string(det: &dyn Detector, b: &[u8]) -> Option<Vec<u8>> {
    let (text, wide) = decode(b);
    let ms = det.detect(&text);
    if ms.is_empty() {
        return None;
    }
    let mut cs: Vec<char> = text.chars().collect();
    for m in &ms {
        for c in cs.iter_mut().take(m.end).skip(m.start) {
            *c = '*';
        }
    }
    Some(encode(&cs.into_iter().collect::<String>(), wide))
}

enum Edit {
    /// 이 사전의 키 값을 교체.
    Key(Vec<u8>, Object),
    /// 간접 문자열 객체를 교체.
    Obj(ObjectId, Object),
    /// 간접 사전 객체 안의 키 값을 교체(예: 간접 `/A`의 `/URI`).
    SubKey(ObjectId, Vec<u8>, Object),
}

fn mask_obj(det: &dyn Detector, o: &Object) -> Option<Object> {
    match o {
        Object::String(s, f) => mask_string(det, s).map(|n| Object::String(n, *f)),
        Object::Array(a) => {
            let mut changed = false;
            let na: Vec<Object> = a
                .iter()
                .map(|x| match mask_obj(det, x) {
                    Some(n) => {
                        changed = true;
                        n
                    }
                    None => x.clone(),
                })
                .collect();
            changed.then_some(Object::Array(na))
        }
        _ => None,
    }
}

/// 사전 하나의 지정한 키 문자열(및 문자열 배열, 간접 참조된 문자열·URI 동작)을 마스킹한다. 바뀐 개수를 돌려준다.
fn mask_keys(doc: &mut Document, id: ObjectId, keys: &[&[u8]], det: &dyn Detector) -> usize {
    let Ok(d) = doc.get_dictionary(id) else {
        return 0;
    };
    let mut edits: Vec<Edit> = Vec::new();
    for k in keys {
        match d.get(k) {
            Ok(Object::Reference(r)) => {
                if let Some(n) = doc.get_object(*r).ok().and_then(|t| mask_obj(det, t)) {
                    edits.push(Edit::Obj(*r, n));
                }
            }
            Ok(o) => {
                if let Some(n) = mask_obj(det, o) {
                    edits.push(Edit::Key(k.to_vec(), n));
                }
            }
            Err(_) => {}
        }
    }
    // 동작(/A)의 URI(mailto: 등): 직접 사전이든 간접 참조든
    match d.get(b"A") {
        Ok(Object::Dictionary(a)) => {
            if let Some(n) = a.get(b"URI").ok().and_then(|u| mask_obj(det, u)) {
                edits.push(Edit::Key(
                    b"A".to_vec(),
                    Object::Dictionary({
                        let mut na = a.clone();
                        na.set("URI", n);
                        na
                    }),
                ));
            }
        }
        Ok(Object::Reference(r)) => {
            if let Some(n) = doc
                .get_dictionary(*r)
                .ok()
                .and_then(|a| a.get(b"URI").ok())
                .and_then(|u| mask_obj(det, u))
            {
                edits.push(Edit::SubKey(*r, b"URI".to_vec(), n));
            }
        }
        _ => {}
    }
    let n = edits.len();
    if n > 0 {
        for e in edits {
            match e {
                Edit::Key(k, v) => {
                    if let Ok(d) = doc.get_dictionary_mut(id) {
                        d.set(k, v);
                    }
                }
                Edit::Obj(r, v) => {
                    doc.objects.insert(r, v);
                }
                Edit::SubKey(r, k, v) => {
                    if let Ok(d) = doc.get_dictionary_mut(r) {
                        d.set(k, v);
                    }
                }
            }
        }
        if let Ok(d) = doc.get_dictionary_mut(id) {
            d.remove(b"AP"); // 겉모양 스트림에 원문이 남아 있을 수 있어 뷰어가 다시 만들게 한다
        }
    }
    n
}

/// 중첩된 사전·배열을 돌며 `ActualText`/`Alt` 문자열을 마스킹한다(깊이 제한 64).
fn walk_mask(o: &mut Object, det: &dyn Detector, depth: usize) -> usize {
    if depth > 64 {
        return 0;
    }
    let mut n = 0;
    let dict_walk = |d: &mut lopdf::Dictionary, n: &mut usize| {
        for k in [&b"ActualText"[..], b"Alt"] {
            if let Some(nv) = d.get(k).ok().and_then(|v| mask_obj(det, v)) {
                d.set(k.to_vec(), nv);
                *n += 1;
            }
        }
        for (_, v) in d.iter_mut() {
            *n += walk_mask(v, det, depth + 1);
        }
    };
    match o {
        Object::Dictionary(d) => dict_walk(d, &mut n),
        Object::Stream(s) => dict_walk(&mut s.dict, &mut n),
        Object::Array(a) => {
            for v in a.iter_mut() {
                n += walk_mask(v, det, depth + 1);
            }
        }
        _ => {}
    }
    n
}

fn refs_of(doc: &Document, o: Option<&Object>) -> Vec<ObjectId> {
    let Some(o) = o else { return vec![] };
    match doc.dereference(o).map(|(_, o)| o) {
        Ok(Object::Array(a)) => a.iter().filter_map(|x| x.as_reference().ok()).collect(),
        _ => vec![],
    }
}

fn catalog_id(doc: &Document) -> Option<ObjectId> {
    doc.trailer.get(b"Root").ok()?.as_reference().ok()
}

/// 사전 값(참조면 따라가서) 사전의 객체 번호를 찾는다.
fn dict_ref(doc: &Document, owner: ObjectId, key: &[u8]) -> Option<ObjectId> {
    doc.get_dictionary(owner)
        .ok()?
        .get(key)
        .ok()?
        .as_reference()
        .ok()
}

pub fn scrub(doc: &mut Document, det: &dyn Detector, o: &ScrubOptions) -> ScrubStats {
    let mut st = ScrubStats::default();
    let cat = catalog_id(doc);

    if o.metadata {
        st.info_removed = doc.trailer.remove(b"Info").is_some();
        for obj in doc.objects.values_mut() {
            let d = match obj {
                Object::Dictionary(d) => d,
                Object::Stream(s) => &mut s.dict,
                _ => continue,
            };
            for k in [&b"Metadata"[..], b"PieceInfo", b"Thumb"] {
                if d.remove(k).is_some() {
                    st.metadata_keys_removed += 1;
                }
            }
        }
    }

    if o.attachments {
        if let Some(c) = cat {
            // 이름 트리의 EmbeddedFiles·JavaScript, 연관 파일(AF)
            let names = dict_ref(doc, c, b"Names");
            if let Some(n) = names {
                if let Ok(d) = doc.get_dictionary_mut(n) {
                    for k in [&b"EmbeddedFiles"[..], b"JavaScript"] {
                        st.attachments_removed += usize::from(d.remove(k).is_some());
                    }
                }
            }
            if let Ok(d) = doc.get_dictionary_mut(c) {
                if let Ok(Object::Dictionary(n)) = d.get_mut(b"Names") {
                    for k in [&b"EmbeddedFiles"[..], b"JavaScript"] {
                        st.attachments_removed += usize::from(n.remove(k).is_some());
                    }
                }
                for k in [&b"AF"[..], b"Collection", b"OpenAction", b"AA"] {
                    st.attachments_removed += usize::from(d.remove(k).is_some());
                }
            }
        }
    }

    if o.annotations || o.attachments {
        for (_, pid) in doc.get_pages() {
            let annots = refs_of(
                doc,
                doc.get_dictionary(pid)
                    .ok()
                    .and_then(|d| d.get(b"Annots").ok()),
            );
            let mut keep = Vec::new();
            for a in annots {
                let sub = doc
                    .get_dictionary(a)
                    .ok()
                    .and_then(|d| d.get(b"Subtype").ok())
                    .and_then(|s| s.as_name().ok())
                    .map(<[u8]>::to_vec)
                    .unwrap_or_default();
                if o.attachments && sub == b"FileAttachment" {
                    st.attachments_removed += 1;
                    continue;
                }
                if o.annotations {
                    st.strings_masked += mask_keys(
                        doc,
                        a,
                        &[
                            b"Contents",
                            b"T",
                            b"TU",
                            b"TM",
                            b"Subj",
                            b"RC",
                            b"DS",
                            b"V",
                            b"DV",
                        ],
                        det,
                    );
                }
                keep.push(Object::Reference(a));
            }
            if let Ok(d) = doc.get_dictionary_mut(pid) {
                if d.has(b"Annots") {
                    d.set("Annots", Object::Array(keep));
                }
            }
            if o.attachments {
                if let Ok(d) = doc.get_dictionary_mut(pid) {
                    d.remove(b"AF");
                }
            }
        }
    }

    if o.annotations {
        if let Some(af) = cat.and_then(|c| dict_ref(doc, c, b"AcroForm")) {
            let mut stack = refs_of(
                doc,
                doc.get_dictionary(af)
                    .ok()
                    .and_then(|d| d.get(b"Fields").ok()),
            );
            let mut seen = BTreeSet::new();
            while let Some(f) = stack.pop() {
                if !seen.insert(f) || seen.len() > 100_000 {
                    continue;
                }
                st.strings_masked +=
                    mask_keys(doc, f, &[b"V", b"DV", b"T", b"TU", b"TM", b"Opt"], det);
                stack.extend(refs_of(
                    doc,
                    doc.get_dictionary(f).ok().and_then(|d| d.get(b"Kids").ok()),
                ));
            }
            if let Ok(d) = doc.get_dictionary_mut(af) {
                d.remove(b"XFA"); // XFA 안의 XML에 양식 값이 그대로 들어 있다
                if st.strings_masked > 0 {
                    d.set("NeedAppearances", Object::Boolean(true));
                }
            }
        }
    }

    if o.bookmarks {
        if let Some(root) = cat.and_then(|c| dict_ref(doc, c, b"Outlines")) {
            let mut stack: Vec<ObjectId> = dict_ref(doc, root, b"First").into_iter().collect();
            let mut seen = BTreeSet::new();
            while let Some(i) = stack.pop() {
                if !seen.insert(i) || seen.len() > 100_000 {
                    continue;
                }
                st.strings_masked += mask_keys(doc, i, &[b"Title"], det);
                stack.extend(dict_ref(doc, i, b"First"));
                stack.extend(dict_ref(doc, i, b"Next"));
            }
        }
    }

    if o.structure {
        if let Some(root) = cat.and_then(|c| dict_ref(doc, c, b"StructTreeRoot")) {
            let mut stack = vec![root];
            let mut seen = BTreeSet::new();
            while let Some(i) = stack.pop() {
                if !seen.insert(i) || seen.len() > 200_000 {
                    continue;
                }
                st.strings_masked += mask_keys(doc, i, &[b"Alt", b"ActualText", b"T", b"E"], det);
                if let Ok(d) = doc.get_dictionary(i) {
                    match d.get(b"K") {
                        Ok(Object::Reference(r)) => stack.push(*r),
                        Ok(Object::Array(a)) => {
                            stack.extend(a.iter().filter_map(|x| x.as_reference().ok()))
                        }
                        _ => {}
                    }
                }
            }
        }
    }
    if o.structure {
        // 마크드 콘텐츠 속성(Resources/Properties)·구조 요소 등 어디에 있든(직접 값 포함) ActualText/Alt를 마스킹한다.
        for ob in doc.objects.values_mut() {
            st.strings_masked += walk_mask(ob, det, 0);
        }
    }
    st
}
