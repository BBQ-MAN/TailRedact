//! 테스트·시연용 PDF를 코드로 만든다. 들어가는 개인정보는 모두 가짜다.

use flate2::{write::ZlibEncoder, Compression};
use std::io::Write;

/// 객체 번호를 직접 관리하는 아주 작은 PDF 작성기.
#[derive(Default)]
pub struct Builder {
    objs: Vec<Vec<u8>>,
}

impl Builder {
    pub fn new() -> Builder {
        Builder::default()
    }
    pub fn reserve(&mut self) -> u32 {
        self.objs.push(Vec::new());
        self.objs.len() as u32
    }
    pub fn set(&mut self, id: u32, body: impl Into<Vec<u8>>) {
        self.objs[id as usize - 1] = body.into();
    }
    pub fn add(&mut self, body: impl Into<Vec<u8>>) -> u32 {
        let id = self.reserve();
        self.set(id, body);
        id
    }
    pub fn add_stream(&mut self, dict: &str, data: &[u8], compress: bool) -> u32 {
        let id = self.reserve();
        self.set_stream(id, dict, data, compress);
        id
    }
    pub fn set_stream(&mut self, id: u32, dict: &str, data: &[u8], compress: bool) {
        let (body, filter) = if compress {
            let mut e = ZlibEncoder::new(Vec::new(), Compression::default());
            let _ = e.write_all(data);
            (e.finish().unwrap_or_default(), "/Filter /FlateDecode ")
        } else {
            (data.to_vec(), "")
        };
        let mut o = format!("<< {dict} {filter}/Length {} >>\nstream\n", body.len()).into_bytes();
        o.extend_from_slice(&body);
        o.extend_from_slice(b"\nendstream");
        self.set(id, o);
    }

    pub fn finish(&self, root: u32, trailer_extra: &str) -> Vec<u8> {
        let mut out = b"%PDF-1.7\n%\xE2\xE3\xCF\xD3\n".to_vec();
        let mut offs = Vec::new();
        for (i, o) in self.objs.iter().enumerate() {
            offs.push(out.len());
            out.extend_from_slice(format!("{} 0 obj\n", i + 1).as_bytes());
            out.extend_from_slice(o);
            out.extend_from_slice(b"\nendobj\n");
        }
        let xref = out.len();
        out.extend_from_slice(
            format!("xref\n0 {}\n0000000000 65535 f \n", self.objs.len() + 1).as_bytes(),
        );
        for o in offs {
            out.extend_from_slice(format!("{o:010} 00000 n \n").as_bytes());
        }
        out.extend_from_slice(
            format!(
                "trailer\n<< /Size {} /Root {root} 0 R {trailer_extra} >>\nstartxref\n{xref}\n%%EOF\n",
                self.objs.len() + 1
            )
            .as_bytes(),
        );
        out
    }
}

/// 증분 저장(기존 바이트 뒤에 새 객체와 xref 추가)을 흉내 낸다. 이전 객체 바이트는 파일에 남는다.
pub fn append_update(base: &[u8], objs: &[(u32, Vec<u8>)], root: u32, size: u32) -> Vec<u8> {
    let s = String::from_utf8_lossy(base);
    let prev: usize = s
        .rsplit("startxref")
        .next()
        .and_then(|t| t.split_whitespace().next())
        .and_then(|n| n.parse().ok())
        .unwrap_or(0);
    let mut out = base.to_vec();
    let mut entries = Vec::new();
    for (id, body) in objs {
        entries.push((*id, out.len()));
        out.extend_from_slice(format!("{id} 0 obj\n").as_bytes());
        out.extend_from_slice(body);
        out.extend_from_slice(b"\nendobj\n");
    }
    let xref = out.len();
    out.extend_from_slice(b"xref\n");
    for (id, off) in entries {
        out.extend_from_slice(format!("{id} 1\n{off:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(
        format!(
            "trailer\n<< /Size {size} /Root {root} 0 R /Prev {prev} >>\nstartxref\n{xref}\n%%EOF\n"
        )
        .as_bytes(),
    );
    out
}

/// UTF-16BE 16진 문자열 `<D55C...>`.
pub fn hex16(s: &str) -> String {
    let mut o = String::from("<");
    for u in s.encode_utf16() {
        o.push_str(&format!("{u:04X}"));
    }
    o.push('>');
    o
}

/// BOM이 붙은 PDF 텍스트 문자열(`<FEFF...>`): 제목·메타데이터용.
pub fn text_string(s: &str) -> String {
    format!("<FEFF{}", &hex16(s)[1..])
}

/// PDF 문자열 리터럴(괄호·역슬래시 이스케이프, ASCII만).
pub fn lit(s: &str) -> String {
    let mut o = String::from("(");
    for c in s.chars() {
        if matches!(c, '(' | ')' | '\\') {
            o.push('\\');
        }
        o.push(c);
    }
    o.push(')');
    o
}

/// 글꼴 F1(UniKS-UCS2-H) 또는 F3(Identity-H+ToUnicode)로 한 줄을 그린다. 글자 코드가 모두 2바이트.
pub fn show_cid(font: &str, size: f64, x: f64, y: f64, s: &str) -> String {
    format!("BT /{font} {size} Tf {x} {y} Td {} Tj ET\n", hex16(s))
}

/// 글꼴 F2(Helvetica, WinAnsi, 1바이트)로 ASCII 한 줄을 그린다.
pub fn show_simple(size: f64, x: f64, y: f64, s: &str) -> String {
    format!("BT /F2 {size} Tf {x} {y} Td {} Tj ET\n", lit(s))
}

#[derive(Default, Clone)]
pub struct Opts {
    pub compress: bool,
    pub author: Option<String>,
    pub xmp: Option<String>,
    /// 첫 쪽에 붙일 주석 사전 본문.
    pub annots: Vec<String>,
    pub outline_titles: Vec<String>,
    pub attachment: Option<(String, Vec<u8>)>,
    /// 첫 쪽에 이미지 XObject(Im1, 단색 2x2)를 `Do` 하도록 할 때 쓸 변환(예: "100 0 0 100 50 600").
    pub image_cm: Option<String>,
    /// 폼 XObject(Fm1)의 콘텐츠. 첫 쪽이 `Do` 한다.
    pub form: Option<String>,
    /// `Do` 되지 않고 리소스에만 있는 폼(Fm2)의 콘텐츠.
    pub unused_form: Option<String>,
    /// 도장(Stamp) 주석 겉모양(AP) 스트림의 콘텐츠.
    pub stamp_ap: Option<String>,
    /// 쪽 트리 밖에 있지만 카탈로그가 참조하는 쪽의 콘텐츠.
    pub orphan_page: Option<String>,
}

const CMAP_IDENTITY: &str = "/CIDInit /ProcSet findresource begin 12 dict begin begincmap\n\
/CMapName /Adobe-Identity-UCS def /CMapType 2 def\n1 begincodespacerange <0000> <FFFF> endcodespacerange\n\
1 beginbfrange <0000> <FFFF> <0000> endbfrange\nendcmap CMapName currentdict /CMap defineresource pop end end";

/// 쪽마다 콘텐츠 스트림 본문을 받아 PDF를 만든다. 글꼴: F1(UCS2), F2(Helvetica), F3(Identity-H).
pub fn make_pdf(pages: &[String], o: &Opts) -> Vec<u8> {
    let mut b = Builder::new();
    let catalog = b.reserve();
    let pages_id = b.reserve();
    // 폭 `W`는 CID 기준: UCS2 글꼴은 ASCII가 CID 1~95, Identity는 코드=CID.
    let cid = |b: &mut Builder, name: &str, enc: &str, w: &str, extra: &str| {
        let d = b.add(format!(
            "<< /Type /Font /Subtype /CIDFontType0 /BaseFont /{name} /CIDSystemInfo << /Registry (Adobe) /Ordering (Korea1) /Supplement 1 >> /DW 1000 /W [{w}] >>"
        ));
        b.add(format!(
            "<< /Type /Font /Subtype /Type0 /BaseFont /{name} /Encoding /{enc} /DescendantFonts [{d} 0 R] {extra} >>"
        ))
    };
    let f1 = cid(&mut b, "HYSMyeongJo-Medium", "UniKS-UCS2-H", "1 95 500", "");
    let tu = b.add_stream("", CMAP_IDENTITY.as_bytes(), false);
    let f3 = cid(
        &mut b,
        "HYGoThic-Medium",
        "Identity-H",
        "32 126 500",
        &format!("/ToUnicode {tu} 0 R"),
    );
    let f2 = b.add(format!(
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding /FirstChar 32 /LastChar 126 /Widths [{}] >>",
        vec!["556"; 95].join(" ")
    ));
    let fonts = format!("/Font << /F1 {f1} 0 R /F2 {f2} 0 R /F3 {f3} 0 R >>");
    let mut xobj = String::new();
    let mut xo = String::new();
    if let Some(fc) = &o.form {
        let fm = b.add_stream(
            &format!("/Type /XObject /Subtype /Form /BBox [0 0 595 842] /Resources << {fonts} >>"),
            fc.as_bytes(),
            o.compress,
        );
        xo.push_str(&format!("/Fm1 {fm} 0 R "));
    }
    if let Some(fc) = &o.unused_form {
        let fm = b.add_stream(
            &format!("/Type /XObject /Subtype /Form /BBox [0 0 595 842] /Resources << {fonts} >>"),
            fc.as_bytes(),
            o.compress,
        );
        xo.push_str(&format!("/Fm2 {fm} 0 R "));
    }
    if o.image_cm.is_some() {
        let im = b.add_stream(
            "/Type /XObject /Subtype /Image /Width 2 /Height 2 /ColorSpace /DeviceGray /BitsPerComponent 8",
            &[10, 200, 200, 10],
            false,
        );
        xo.push_str(&format!("/Im1 {im} 0 R "));
    }
    if !xo.is_empty() {
        xobj = format!("/XObject << {xo}>>");
    }
    let res = format!("<< {fonts} {xobj} >>");
    let mut kids = Vec::new();
    let mut annot_ids = Vec::new();
    for a in &o.annots {
        annot_ids.push(b.add(a.clone()));
    }
    if let Some(ap) = &o.stamp_ap {
        let fm = b.add_stream(
            &format!("/Type /XObject /Subtype /Form /BBox [0 0 200 40] /Resources << {fonts} >>"),
            ap.as_bytes(),
            o.compress,
        );
        annot_ids.push(b.add(format!(
            "<< /Type /Annot /Subtype /Stamp /Rect [10 10 210 50] /AP << /N {fm} 0 R >> >>"
        )));
    }
    for (i, content) in pages.iter().enumerate() {
        let mut c = content.clone();
        if i == 0 {
            if let Some(cm) = &o.image_cm {
                c = format!("q {cm} cm /Im1 Do Q\n{c}");
            }
            if o.form.is_some() {
                c = format!("/Fm1 Do\n{c}");
            }
        }
        let cs = b.add_stream("", c.as_bytes(), o.compress);
        let annots = if i == 0 && !annot_ids.is_empty() {
            format!(
                "/Annots [{}]",
                annot_ids
                    .iter()
                    .map(|a| format!("{a} 0 R"))
                    .collect::<Vec<_>>()
                    .join(" ")
            )
        } else {
            String::new()
        };
        kids.push(b.add(format!(
            "<< /Type /Page /Parent {pages_id} 0 R /MediaBox [0 0 595 842] /Resources {res} /Contents {cs} 0 R {annots} >>"
        )));
    }
    b.set(
        pages_id,
        format!(
            "<< /Type /Pages /Count {} /Kids [{}] >>",
            kids.len(),
            kids.iter()
                .map(|k| format!("{k} 0 R"))
                .collect::<Vec<_>>()
                .join(" ")
        ),
    );
    let mut cat = format!("<< /Type /Catalog /Pages {pages_id} 0 R");
    if let Some(x) = &o.xmp {
        let m = b.add_stream("/Type /Metadata /Subtype /XML", x.as_bytes(), false);
        cat.push_str(&format!(" /Metadata {m} 0 R"));
    }
    if !o.outline_titles.is_empty() {
        let root = b.reserve();
        let items: Vec<u32> = o.outline_titles.iter().map(|_| b.reserve()).collect();
        for (i, t) in o.outline_titles.iter().enumerate() {
            let prev = if i > 0 {
                format!("/Prev {} 0 R", items[i - 1])
            } else {
                String::new()
            };
            let next = items
                .get(i + 1)
                .map(|n| format!("/Next {n} 0 R"))
                .unwrap_or_default();
            b.set(
                items[i],
                format!(
                    "<< /Title {} /Parent {root} 0 R {prev} {next} /Dest [{} 0 R /Fit] >>",
                    text_string(t),
                    kids[0]
                ),
            );
        }
        b.set(
            root,
            format!(
                "<< /Type /Outlines /First {} 0 R /Last {} 0 R /Count {} >>",
                items[0],
                items[items.len() - 1],
                items.len()
            ),
        );
        cat.push_str(&format!(" /Outlines {root} 0 R"));
    }
    if let Some((name, data)) = &o.attachment {
        let ef = b.add_stream("/Type /EmbeddedFile", data, false);
        let fs = b.add(format!(
            "<< /Type /Filespec /F {} /EF << /F {ef} 0 R >> >>",
            lit(name)
        ));
        cat.push_str(&format!(
            " /Names << /EmbeddedFiles << /Names [{} {fs} 0 R] >> >>",
            lit(name)
        ));
    }
    if let Some(oc) = &o.orphan_page {
        let cs = b.add_stream("", oc.as_bytes(), o.compress);
        let op = b.add(format!(
            "<< /Type /Page /MediaBox [0 0 595 842] /Resources {res} /Contents {cs} 0 R >>"
        ));
        cat.push_str(&format!(" /OrphanRef {op} 0 R"));
    }
    cat.push_str(" >>");
    b.set(catalog, cat);
    let mut trailer = String::new();
    if let Some(a) = &o.author {
        let info = b.add(format!(
            "<< /Author {} /Producer (testgen) /Title {} >>",
            text_string(a),
            text_string("가짜 문서")
        ));
        trailer = format!("/Info {info} 0 R");
    }
    b.finish(catalog, &trailer)
}
