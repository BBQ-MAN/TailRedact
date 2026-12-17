//! 꼬리가림 PDF: 글자 층 추출·개인정보 감지·실제 삭제(redaction).
//!
//! 순수 Rust(lopdf)로 콘텐츠 스트림을 직접 해석하므로 동적 라이브러리가 필요 없다.

pub mod font;
pub mod interp;
pub mod job;
#[cfg(feature = "raster")]
pub mod raster;
pub mod redact;
pub mod scrub;
pub mod testgen;
pub mod text;

pub use interp::Rect;
use lopdf::{Document, LoadOptions, ObjectId};
use serde::{Deserialize, Serialize};
use tailredact_core::{Config, Kind, Match};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("PDF 오류: {0}")]
    Pdf(String),
    #[error("상한 초과: {0}")]
    Limit(String),
    #[error("손상된 부분이 있습니다: {0}")]
    Damaged(String),
    #[error("암호화된 PDF를 열 수 없습니다(비밀번호 확인): {0}")]
    Encrypted(String),
}

/// 적대적 입력에 대비한 상한.
#[derive(Debug, Clone)]
pub struct Limits {
    pub max_file_bytes: usize,
    pub max_pages: usize,
    pub max_stream_bytes: usize,
    pub max_ops: usize,
    pub max_glyphs: usize,
    pub max_form_depth: usize,
    /// 손상된 스트림을 만나도 읽은 만큼으로 진행한다(결과에 `damaged`로 표시). 기본은 엄격(오류).
    pub lenient: bool,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            max_file_bytes: 200 << 20,
            max_pages: 2000,
            max_stream_bytes: 32 << 20,
            max_ops: 1_000_000,
            max_glyphs: 1_000_000,
            max_form_depth: 8,
            lenient: false,
        }
    }
}

/// 텍스트에서 개인정보를 찾는 것. 규칙(core)과 NER을 같은 모양으로 쓰기 위한 접점.
pub trait Detector {
    fn detect(&self, text: &str) -> Vec<Match>;
}

impl Detector for Config {
    fn detect(&self, text: &str) -> Vec<Match> {
        tailredact_core::detect(text, self)
    }
}

/// PDF 바이트를 열어 문서로 만든다. 파서 패닉도 오류로 바꾼다.
pub fn load(bytes: &[u8], password: Option<&str>, lim: &Limits) -> Result<Document, Error> {
    if bytes.len() > lim.max_file_bytes {
        return Err(Error::Limit(format!(
            "파일이 {}MB를 넘습니다",
            lim.max_file_bytes >> 20
        )));
    }
    let opts = LoadOptions::with_password(password.unwrap_or(""));
    let doc = std::panic::catch_unwind(|| Document::load_mem_with_options(bytes, opts))
        .map_err(|_| Error::Pdf("PDF 해석 중 내부 오류".into()))?
        .map_err(|e| {
            let m = e.to_string();
            if m.to_lowercase().contains("password") || m.to_lowercase().contains("encrypt") {
                Error::Encrypted(m)
            } else {
                Error::Pdf(m)
            }
        })?;
    if doc.get_pages().len() > lim.max_pages {
        return Err(Error::Limit(format!(
            "쪽 수가 {}을(를) 넘습니다",
            lim.max_pages
        )));
    }
    Ok(doc)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Finding {
    pub id: usize,
    /// 1부터 시작하는 쪽 번호.
    pub page: u32,
    pub kind: Kind,
    pub confidence: f32,
    pub text: String,
    pub rects: Vec<Rect>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Warning {
    pub page: Option<u32>,
    pub message: String,
}

/// 해석하지 못한 부분. 관대한 모드(`Limits::lenient`)에서만 생긴다.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Damage {
    /// 쪽 번호(1부터). 쪽 밖(미사용 폼 등)이면 None.
    pub page: Option<u32>,
    /// true면 쪽을 통째로 읽지 못함, false면 일부 스트림만 못 읽음.
    pub unreadable: bool,
    pub message: String,
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct ScanReport {
    #[serde(default)]
    pub pages: usize,
    pub findings: Vec<Finding>,
    #[serde(default)]
    pub warnings: Vec<Warning>,
    /// 못 읽은 부분 목록. 비어 있지 않으면 그 쪽의 개인정보를 **놓쳤을 수 있다**.
    #[serde(default)]
    pub damaged: Vec<Damage>,
}

/// 쪽 하나의 해석 결과와 텍스트.
pub struct PageInfo {
    pub number: u32,
    pub id: ObjectId,
    pub scan: interp::PageScan,
    pub text: text::PageText,
    /// 읽기 순서로 정렬한 보조 텍스트(스트림 순서가 뒤섞인 번호 대응).
    pub visual: text::PageText,
}

pub fn analyze_page(
    doc: &Document,
    number: u32,
    id: ObjectId,
    lim: &Limits,
) -> Result<PageInfo, Error> {
    let scan = interp::scan_page(doc, id, lim)?;
    let text = text::build(&scan.glyphs);
    let visual = text::build_visual(&scan.glyphs);
    Ok(PageInfo {
        number,
        id,
        scan,
        text,
        visual,
    })
}

/// 두 가지 텍스트(스트림 순서·읽기 순서)에서 감지해 글자 집합이 겹치지 않게 합친다.
fn findings_from(
    glyphs: &[interp::Glyph],
    texts: [&text::PageText; 2],
    det: &dyn Detector,
    page: u32,
    next_id: &mut usize,
) -> Vec<Finding> {
    let mut taken: std::collections::BTreeSet<usize> = std::collections::BTreeSet::new();
    let mut out = Vec::new();
    for t in texts {
        let n = t.map.len();
        let mut batch = Vec::new();
        for m in det.detect(&t.text).into_iter().filter(|m| m.end <= n) {
            let mut idxs: Vec<usize> = t.map[m.start..m.end].iter().flatten().copied().collect();
            idxs.dedup();
            if idxs.is_empty() || idxs.iter().any(|i| taken.contains(i)) {
                continue;
            }
            batch.push((idxs, m));
        }
        for (idxs, m) in batch {
            taken.extend(idxs.iter().copied());
            let rects = text::rects_for(glyphs, &idxs);
            *next_id += 1;
            out.push(Finding {
                id: *next_id - 1,
                page,
                kind: m.kind,
                confidence: m.confidence,
                text: m.text,
                rects,
            });
        }
    }
    out.retain(|f| !f.rects.is_empty());
    out
}

/// 쪽 하나에서 감지 결과를 사각형으로 바꾼다.
pub fn findings_for(info: &PageInfo, det: &dyn Detector, next_id: &mut usize) -> Vec<Finding> {
    findings_from(
        &info.scan.glyphs,
        [&info.text, &info.visual],
        det,
        info.number,
        next_id,
    )
}

/// 쪽별 경고(글자 층 없음 등).
pub fn page_warnings(info: &PageInfo) -> Vec<Warning> {
    let mut w: Vec<Warning> = info
        .scan
        .warnings
        .iter()
        .map(|m| Warning {
            page: Some(info.number),
            message: m.clone(),
        })
        .collect();
    if info.scan.glyphs.is_empty() && !info.scan.images.is_empty() {
        w.push(Warning {
            page: Some(info.number),
            message: "글자 층이 없는 이미지 쪽입니다(스캔 PDF 추정). 개인정보를 감지할 수 없습니다(OCR 미지원)".into(),
        });
    }
    w
}

/// 쪽 트리에서 실행되지 않는데 파일에 남아 있는 글자 담는 스트림들.
#[derive(Debug, Default)]
pub struct Unreached {
    /// `Do`로 불리지 않는 폼 XObject·타일링 패턴·주석 겉모양(AP) 스트림.
    pub forms: Vec<ObjectId>,
    /// 쪽 트리 밖에 있는 쪽 객체(예: 북마크가 가리키는 옛 쪽).
    pub pages: Vec<ObjectId>,
}

/// 쪽 트리의 쪽들이 실제로 쓰는 폼을 모아 두고, 나머지 글자 담는 객체를 찾는다.
pub fn unreached_with(doc: &Document, visited: &std::collections::BTreeSet<ObjectId>) -> Unreached {
    use lopdf::Object;
    let in_tree: std::collections::BTreeSet<ObjectId> = doc.get_pages().into_values().collect();
    let mut u = Unreached::default();
    for (&id, o) in &doc.objects {
        let name = |d: &lopdf::Dictionary, k: &[u8]| {
            d.get(k)
                .ok()
                .and_then(|x| x.as_name().ok())
                .map(<[u8]>::to_vec)
        };
        match o {
            Object::Stream(st) => {
                let is_form = name(&st.dict, b"Subtype").as_deref() == Some(b"Form");
                let is_pat = st
                    .dict
                    .get(b"PatternType")
                    .ok()
                    .and_then(|x| x.as_i64().ok())
                    == Some(1);
                if (is_form || is_pat) && !visited.contains(&id) {
                    u.forms.push(id);
                }
            }
            Object::Dictionary(d)
                if name(d, b"Type").as_deref() == Some(b"Page") && !in_tree.contains(&id) =>
            {
                u.pages.push(id);
            }
            _ => {}
        }
    }
    u
}

/// 쪽 트리 전체를 해석해 쓰이는 폼을 모은 뒤 도달 불가 객체를 찾는다.
pub fn unreached(doc: &Document, lim: &Limits) -> Result<Unreached, Error> {
    let mut visited = std::collections::BTreeSet::new();
    for (_, pid) in doc.get_pages() {
        match interp::scan_page(doc, pid, lim) {
            Ok(sc) => visited.extend(sc.forms.into_keys()),
            // 못 읽은 쪽이 쓰는 폼은 알 수 없으므로 전부 "쓰이지 않는 폼"으로 보고 따로 훑는다(과하게 훑는 쪽이 안전).
            Err(Error::Pdf(_)) if lim.lenient => {}
            Err(e) => return Err(e),
        }
    }
    Ok(unreached_with(doc, &visited))
}

/// 문서 전체 감지. 쪽 트리 밖에서 도달 불가한 스트림의 탐지는 `page: 0`으로 보고한다.
pub fn scan_document(
    doc: &Document,
    det: &dyn Detector,
    lim: &Limits,
) -> Result<ScanReport, Error> {
    let mut rep = ScanReport {
        pages: doc.get_pages().len(),
        ..Default::default()
    };
    let mut id = 0;
    let mut visited = std::collections::BTreeSet::new();
    for (number, pid) in doc.get_pages() {
        let info = match analyze_page(doc, number, pid, lim) {
            Ok(i) => i,
            // 한도 초과는 손상이 아니라 자원 보호이므로 관대한 모드에서도 오류로 끝낸다.
            Err(Error::Pdf(m)) if lim.lenient => {
                rep.damaged.push(Damage {
                    page: Some(number),
                    unreadable: true,
                    message: m,
                });
                continue;
            }
            Err(e) => return Err(e),
        };
        visited.extend(info.scan.forms.keys().copied());
        rep.warnings.extend(page_warnings(&info));
        rep.damaged.extend(info.scan.damaged.iter().map(|m| Damage {
            page: Some(number),
            unreadable: false,
            message: m.clone(),
        }));
        rep.findings.extend(findings_for(&info, det, &mut id));
    }
    let un = unreached_with(doc, &visited);
    for fid in un.forms {
        match interp::scan_form(doc, fid, lim) {
            Ok(sc) => {
                rep.damaged.extend(sc.damaged.iter().map(|m| Damage {
                    page: None,
                    unreadable: false,
                    message: format!("쪽에 쓰이지 않는 스트림 {}: {m}", fid.0),
                }));
                let (t, v) = (text::build(&sc.glyphs), text::build_visual(&sc.glyphs));
                rep.findings
                    .extend(findings_from(&sc.glyphs, [&t, &v], det, 0, &mut id));
            }
            Err(Error::Pdf(m)) if lim.lenient => rep.damaged.push(Damage {
                page: None,
                unreadable: true,
                message: format!("쪽에 쓰이지 않는 스트림 {}: {m}", fid.0),
            }),
            Err(e) => return Err(e),
        }
    }
    for pid in un.pages {
        match analyze_page(doc, 0, pid, lim) {
            Ok(info) => {
                rep.damaged.extend(info.scan.damaged.iter().map(|m| Damage {
                    page: None,
                    unreadable: false,
                    message: format!("쪽 트리 밖의 쪽 {}: {m}", pid.0),
                }));
                rep.findings.extend(findings_for(&info, det, &mut id));
            }
            Err(Error::Pdf(m)) if lim.lenient => rep.damaged.push(Damage {
                page: None,
                unreadable: true,
                message: format!("쪽 트리 밖의 쪽 {}: {m}", pid.0),
            }),
            Err(e) => return Err(e),
        }
    }
    rep.warnings
        .dedup_by(|a, b| a.page == b.page && a.message == b.message);
    Ok(rep)
}

/// 쪽별 추출 텍스트(검증용).
pub fn extract_text(doc: &Document, lim: &Limits) -> Result<Vec<String>, Error> {
    doc.get_pages()
        .into_iter()
        .map(|(n, id)| analyze_page(doc, n, id, lim).map(|i| i.text.text))
        .collect()
}
