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

/// 한 쪽을 그린 결과(이미 압축한 픽셀).
struct Shot {
    /// 쪽 크기(pt, 회전 반영).
    w: f64,
    h: f64,
    /// 그림 크기(px).
    pw: u16,
    ph: u16,
    gray: bool,
    data: Vec<u8>,
    /// 해상도를 낮췄다면 그 dpi.
    lowered: Option<f64>,
}

/// 이보다 낮은 해상도로 내려가야 하는 쪽은 글자를 알아볼 수 없는 그림이 되므로 실패로 본다.
const MIN_DPI: f64 = 24.0;

/// 지정한 쪽(1부터)을 `dpi`로 그려 이미지 쪽으로 바꾼다. 못 그린 쪽은 건드리지 않고 `failed`에 남긴다.
/// 쪽을 하나 그릴 때마다 바로 압축해 넣으므로 메모리는 쪽 수에 비례하지 않는다(한 번에 한 쪽의 픽셀).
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
    let guard = |f: &mut dyn FnMut() -> Result<Shot, String>| {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(f))
            .unwrap_or_else(|_| Err("렌더러 내부 오류(패닉)".to_string()))
    };
    let pdf = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| Pdf::new(bytes)))
        .map_err(|_| Error::Pdf("렌더러 내부 오류(패닉)".into()))?
        .map_err(|e| Error::Pdf(format!("렌더러가 PDF를 열지 못함: {e:?}")))?;
    let cache = RenderCache::new();
    let set = settings();

    for &n in pages {
        let shot = guard(&mut || {
            let page = pdf
                .pages()
                .get((n as usize).wrapping_sub(1))
                .ok_or("렌더러에 없는 쪽")?;
            let (w, h) = page.render_dimensions();
            let (w, h) = (w as f64, h as f64);
            if !(w > 0.0 && h > 0.0) {
                return Err("쪽 크기가 올바르지 않음".to_string());
            }
            let mut scale = dpi / 72.0;
            let mut lowered = None;
            if (w * scale) * (h * scale) > MAX_PIXELS
                || w * scale > MAX_SIDE
                || h * scale > MAX_SIDE
            {
                scale = (MAX_PIXELS / (w * h))
                    .sqrt()
                    .min(MAX_SIDE / w)
                    .min(MAX_SIDE / h);
                lowered = Some(scale * 72.0);
                if scale * 72.0 < MIN_DPI {
                    return Err(format!(
                        "쪽이 너무 커서({w:.0}x{h:.0}pt) 알아볼 수 있는 해상도로 바꿀 수 없음"
                    ));
                }
            }
            let ps = PixmapSettings {
                x_scale: scale as f32,
                y_scale: scale as f32,
                bg_color: WHITE,
            };
            let pm = render(page, &cache, &set, &RenderSettings::default(), &ps);
            let rgba = pm.data_as_u8_slice();
            // 배경이 흰색으로 채워져 알파는 255. 회색조뿐이면 1채널로 줄인다.
            let px = rgba.as_chunks::<4>().0;
            let gray = px.iter().all(|p| p[0] == p[1] && p[1] == p[2]);
            let raw: Vec<u8> = if gray {
                px.iter().map(|p| p[0]).collect()
            } else {
                px.iter().flat_map(|p| [p[0], p[1], p[2]]).collect()
            };
            Ok(Shot {
                w,
                h,
                pw: pm.width(),
                ph: pm.height(),
                gray,
                data: deflate(&raw),
                lowered,
            })
        });
        let shot = match shot {
            Ok(s) => s,
            Err(why) => {
                rep.failed.push((n, why));
                continue;
            }
        };
        let Some(&pid) = tree.get(&n) else {
            rep.failed.push((n, "쪽 객체를 찾지 못함".into()));
            continue;
        };
        if let Some(d) = shot.lowered {
            rep.notes
                .push(format!("쪽 {n}: 너무 커서 해상도를 {d:.0}dpi로 낮췄습니다"));
        }
        let (w, h) = (shot.w, shot.h);
        let img = doc.add_object(Stream::new(
            dictionary! {
                "Type" => "XObject", "Subtype" => "Image",
                "Width" => shot.pw as i64, "Height" => shot.ph as i64,
                "ColorSpace" => if shot.gray { "DeviceGray" } else { "DeviceRGB" },
                "BitsPerComponent" => 8, "Filter" => "FlateDecode",
            },
            shot.data,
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

/// 모든 쪽을 이미지로 바꾼 뒤, 쪽 밖에 남는 글자 운반체를 문서에서 뺀다:
/// 북마크 제목·구조 트리·양식 필드, 쪽 트리 노드가 상속하던 `Resources`(글꼴), 쓰이지 않는 폼·패턴·주석 겉모양, 트리 밖 쪽.
pub fn strip_document_text(doc: &mut Document) {
    let root = doc
        .trailer
        .get(b"Root")
        .ok()
        .and_then(|o| o.as_reference().ok());
    let Some(root) = root else {
        return;
    };
    let mut pages_root = None;
    if let Ok(cat) = doc.get_dictionary_mut(root) {
        for k in [
            &b"Outlines"[..],
            b"StructTreeRoot",
            b"AcroForm",
            b"MarkInfo",
        ] {
            cat.remove(k);
        }
        pages_root = cat.get(b"Pages").ok().and_then(|o| o.as_reference().ok());
    }
    // 쪽 트리 노드의 상속 Resources 제거(모든 쪽이 자기 Resources를 가지므로 안전)
    let mut stack: Vec<lopdf::ObjectId> = pages_root.into_iter().collect();
    let mut seen = std::collections::BTreeSet::new();
    while let Some(id) = stack.pop() {
        if !seen.insert(id) {
            continue;
        }
        let Ok(d) = doc.get_dictionary_mut(id) else {
            continue;
        };
        if d.get(b"Type").ok().and_then(|t| t.as_name().ok()) == Some(b"Pages") {
            d.remove(b"Resources");
            if let Ok(kids) = d.get(b"Kids").and_then(|k| k.as_array()) {
                stack.extend(kids.iter().filter_map(|k| k.as_reference().ok()));
            }
        }
    }
    // 이제 어떤 쪽도 폼을 쓰지 않는다: 폼·패턴·트리 밖 쪽은 모두 버린다.
    let un = crate::unreached_with(doc, &std::collections::BTreeSet::new());
    for id in un.forms.into_iter().chain(un.pages) {
        doc.objects.remove(&id);
    }
}
