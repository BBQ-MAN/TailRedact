//! 쪽을 이미지로 바꾼다(래스터화). 글꼴 파일·글자 층·이미지 속 내용까지 결과에 남기지 않기 위한 강한 옵션이다.
//!
//! 이미 가림이 끝난 문서를 순수 Rust 렌더러(hayro)로 그려 쪽마다 이미지 한 장짜리 쪽으로 바꾼다.
//! 바뀐 쪽에는 글꼴·텍스트·주석·링크가 없다(쪽 크기만 유지).

use crate::Error;
use flate2::{write::ZlibEncoder, Compression};
use hayro::hayro_interpret::font::{FontData, FontQuery};
use hayro::hayro_interpret::InterpreterSettings;
use hayro::hayro_syntax::Pdf;
use hayro::vello_cpu::color::palette::css::WHITE;
use hayro::{render, PixmapSettings, RenderCache, RenderSettings};
use lopdf::{dictionary, Document, Object, Stream};
use std::io::Write;
use std::sync::Arc;

/// 내장 한글 글꼴(나눔고딕 Regular, SIL OFL 1.1). 글꼴이 PDF에 들어 있지 않은 한글 글자를 그릴 때 쓰고 GUI도 같은 글꼴을 쓴다.
pub const KOREAN_FONT: &[u8] = include_bytes!("../assets/NanumGothic-Regular.ttf");

/// 한 쪽 그림의 픽셀 수 상한(메모리 보호). 넘으면 해상도를 낮춘다.
const MAX_PIXELS: f64 = 50_000_000.0;
/// 한 변의 픽셀 상한(렌더러가 u16 크기를 쓴다).
const MAX_SIDE: f64 = 16_000.0;

#[derive(Debug, Default)]
pub struct RasterReport {
    /// 이미지로 바꾼 쪽 번호(1부터).
    pub done: Vec<u32>,
    /// 못 바꾼 쪽과 이유. 이 쪽들은 **원래 모양 그대로** 남는다.
    pub failed: Vec<(u32, String)>,
    /// 해상도를 낮춘 쪽 등 알림.
    pub notes: Vec<String>,
}

fn settings() -> InterpreterSettings {
    let ko: FontData = Arc::new(KOREAN_FONT.to_vec());
    InterpreterSettings {
        font_resolver: Arc::new(move |q| match q {
            FontQuery::Standard(s) => Some(s.get_font_data()),
            FontQuery::Fallback(f) if f.character_collection.is_some() => Some((ko.clone(), 0)),
            FontQuery::Fallback(f) => Some(f.pick_standard_font().get_font_data()),
        }),
        ..Default::default()
    }
}

fn deflate(data: &[u8]) -> Vec<u8> {
    let mut e = ZlibEncoder::new(Vec::new(), Compression::default());
    let _ = e.write_all(data);
    e.finish().unwrap_or_default()
}

/// 지정한 쪽(1부터)을 `dpi`로 그려 이미지 쪽으로 바꾼다. 못 그린 쪽은 건드리지 않고 `failed`에 남긴다.
pub fn rasterize_pages(doc: &mut Document, pages: &[u32], dpi: u32) -> Result<RasterReport, Error> {
    let mut rep = RasterReport::default();
    if pages.is_empty() {
        return Ok(rep);
    }
    let dpi = dpi.clamp(36, 600) as f64;
    let mut bytes = Vec::new();
    doc.clone()
        .save_to(&mut bytes)
        .map_err(|e| Error::Pdf(format!("렌더링용 저장 실패: {e}")))?;
    let tree = doc.get_pages();

    // 렌더러의 패닉(손상 입력)도 쪽 단위 실패로 바꾼다. 결과는 (쪽, 폭pt, 높이pt, 픽셀 폭, 높이, RGBA, 낮춘 해상도?).
    type Shot = (u32, f64, f64, u16, u16, Vec<u8>, Option<f64>);
    let shots: Vec<Result<Shot, (u32, String)>> =
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let pdf = Pdf::new(bytes).map_err(|e| format!("렌더러가 PDF를 열지 못함: {e:?}"))?;
            let cache = RenderCache::new();
            let set = settings();
            let mut out = Vec::new();
            for &n in pages {
                let Some(page) = pdf.pages().get((n as usize).wrapping_sub(1)) else {
                    out.push(Err((n, "렌더러에 없는 쪽".to_string())));
                    continue;
                };
                let (w, h) = page.render_dimensions();
                let (w, h) = (w as f64, h as f64);
                if !(w > 0.0 && h > 0.0) {
                    out.push(Err((n, "쪽 크기가 올바르지 않음".to_string())));
                    continue;
                }
                let mut scale = dpi / 72.0;
                let mut lowered = None;
                let px = (w * scale) * (h * scale);
                if px > MAX_PIXELS || w * scale > MAX_SIDE || h * scale > MAX_SIDE {
                    scale = (MAX_PIXELS / (w * h))
                        .sqrt()
                        .min(MAX_SIDE / w)
                        .min(MAX_SIDE / h);
                    lowered = Some(scale * 72.0);
                }
                let ps = PixmapSettings {
                    x_scale: scale as f32,
                    y_scale: scale as f32,
                    bg_color: WHITE,
                };
                let pm = render(page, &cache, &set, &RenderSettings::default(), &ps);
                out.push(Ok((
                    n,
                    w,
                    h,
                    pm.width(),
                    pm.height(),
                    pm.data_as_u8_slice().to_vec(),
                    lowered,
                )));
            }
            Ok::<_, String>(out)
        }))
        .map_err(|_| Error::Pdf("렌더러 내부 오류(패닉)".into()))?
        .map_err(Error::Pdf)?;

    for shot in shots {
        let (n, w, h, pw, ph, rgba, lowered) = match shot {
            Ok(s) => s,
            Err(f) => {
                rep.failed.push(f);
                continue;
            }
        };
        let Some(&pid) = tree.get(&n) else {
            rep.failed.push((n, "쪽 객체를 찾지 못함".into()));
            continue;
        };
        if let Some(d) = lowered {
            rep.notes
                .push(format!("쪽 {n}: 너무 커서 해상도를 {d:.0}dpi로 낮췄습니다"));
        }
        // 배경이 흰색으로 채워져 알파는 255. 회색조뿐이면 1채널로 줄인다.
        let gray = rgba
            .as_chunks::<4>()
            .0
            .iter()
            .all(|p| p[0] == p[1] && p[1] == p[2]);
        let raw: Vec<u8> = if gray {
            rgba.as_chunks::<4>().0.iter().map(|p| p[0]).collect()
        } else {
            rgba.as_chunks::<4>()
                .0
                .iter()
                .flat_map(|p| [p[0], p[1], p[2]])
                .collect()
        };
        let img = doc.add_object(Stream::new(
            dictionary! {
                "Type" => "XObject", "Subtype" => "Image",
                "Width" => pw as i64, "Height" => ph as i64,
                "ColorSpace" => if gray { "DeviceGray" } else { "DeviceRGB" },
                "BitsPerComponent" => 8, "Filter" => "FlateDecode",
            },
            deflate(&raw),
        ));
        let content = doc.add_object(Stream::new(
            dictionary! { "Filter" => "FlateDecode" },
            deflate(format!("q {w:.3} 0 0 {h:.3} 0 0 cm /Im0 Do Q\n").as_bytes()),
        ));
        // 쪽 사전을 새로 만든다: 글꼴·주석·링크·썸네일·구조 정보·상속 값은 모두 버린다.
        let parent = doc
            .get_dictionary(pid)
            .ok()
            .and_then(|d| d.get(b"Parent").ok().cloned());
        let mut nd = dictionary! {
            "Type" => "Page",
            "MediaBox" => vec![0.into(), 0.into(), Object::Real(w), Object::Real(h)],
            "CropBox" => vec![0.into(), 0.into(), Object::Real(w), Object::Real(h)],
            "Rotate" => 0,
            "Contents" => content,
            "Resources" => dictionary! { "XObject" => dictionary! { "Im0" => img } },
        };
        if let Some(p) = parent {
            nd.set("Parent", p);
        }
        doc.objects.insert(pid, Object::Dictionary(nd));
        rep.done.push(n);
    }
    Ok(rep)
}

/// 모든 쪽을 이미지로 바꾼 뒤 쪽 밖에 남는 글자 운반체(북마크 제목·구조 트리·양식 필드)를 문서에서 뺀다.
pub fn strip_document_text(doc: &mut Document) {
    let root = doc
        .trailer
        .get(b"Root")
        .ok()
        .and_then(|o| o.as_reference().ok());
    if let Some(Ok(cat)) = root.map(|r| doc.get_dictionary_mut(r)) {
        for k in [
            &b"Outlines"[..],
            b"StructTreeRoot",
            b"AcroForm",
            b"MarkInfo",
        ] {
            cat.remove(k);
        }
    }
}
