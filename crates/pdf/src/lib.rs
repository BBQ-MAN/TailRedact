//! 꼬리가림 PDF: 글자 층 추출·개인정보 감지·실제 삭제(redaction).
//!
//! 순수 Rust(lopdf)로 콘텐츠 스트림을 직접 해석하므로 동적 라이브러리가 필요 없다.

pub mod font;
pub mod interp;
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
    pub max_form_depth: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            max_file_bytes: 200 << 20,
            max_pages: 2000,
            max_stream_bytes: 64 << 20,
            max_ops: 5_000_000,
            max_form_depth: 8,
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

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct ScanReport {
    #[serde(default)]
    pub pages: usize,
    pub findings: Vec<Finding>,
    #[serde(default)]
    pub warnings: Vec<Warning>,
}

/// 쪽 하나의 해석 결과와 텍스트.
pub struct PageInfo {
    pub number: u32,
    pub id: ObjectId,
    pub scan: interp::PageScan,
    pub text: text::PageText,
}

pub fn analyze_page(
    doc: &Document,
    number: u32,
    id: ObjectId,
    lim: &Limits,
) -> Result<PageInfo, Error> {
    let scan = interp::scan_page(doc, id, lim)?;
    let text = text::build(&scan.glyphs);
    Ok(PageInfo {
        number,
        id,
        scan,
        text,
    })
}

/// 쪽 하나에서 감지 결과를 사각형으로 바꾼다.
pub fn findings_for(info: &PageInfo, det: &dyn Detector, next_id: &mut usize) -> Vec<Finding> {
    let chars: Vec<char> = info.text.text.chars().collect();
    det.detect(&info.text.text)
        .into_iter()
        .filter(|m| m.end <= chars.len())
        .map(|m| {
            let mut idxs: Vec<usize> = info.text.map[m.start..m.end]
                .iter()
                .flatten()
                .copied()
                .collect();
            idxs.dedup();
            let rects = text::rects_for(&info.scan.glyphs, &idxs);
            *next_id += 1;
            Finding {
                id: *next_id - 1,
                page: info.number,
                kind: m.kind,
                confidence: m.confidence,
                text: m.text,
                rects,
            }
        })
        .filter(|f| !f.rects.is_empty())
        .collect()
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

/// 문서 전체 감지.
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
    for (number, pid) in doc.get_pages() {
        let info = analyze_page(doc, number, pid, lim)?;
        rep.warnings.extend(page_warnings(&info));
        rep.findings.extend(findings_for(&info, det, &mut id));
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
