//! 콘텐츠 스트림 해석기: 글자별 위치·원본 위치(스트림·연산자·바이트)를 모은다.

use crate::font::Font;
use crate::{Error, Limits};
use lopdf::content::{Content, Operation};
use lopdf::{Dictionary, Document, Object, ObjectId, Stream};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io::Read;
use std::rc::Rc;

/// 쪽 좌표계(기본 사용자 공간, 단위 pt)의 사각형.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Rect {
    pub x0: f64,
    pub y0: f64,
    pub x1: f64,
    pub y1: f64,
}

impl Rect {
    pub fn new(x0: f64, y0: f64, x1: f64, y1: f64) -> Rect {
        Rect {
            x0: x0.min(x1),
            y0: y0.min(y1),
            x1: x0.max(x1),
            y1: y0.max(y1),
        }
    }
    pub fn cx(&self) -> f64 {
        (self.x0 + self.x1) / 2.0
    }
    pub fn cy(&self) -> f64 {
        (self.y0 + self.y1) / 2.0
    }
    pub fn w(&self) -> f64 {
        self.x1 - self.x0
    }
    pub fn h(&self) -> f64 {
        self.y1 - self.y0
    }
    pub fn union(&self, o: &Rect) -> Rect {
        Rect::new(
            self.x0.min(o.x0),
            self.y0.min(o.y0),
            self.x1.max(o.x1),
            self.y1.max(o.y1),
        )
    }
    pub fn contains(&self, x: f64, y: f64) -> bool {
        x >= self.x0 && x <= self.x1 && y >= self.y0 && y <= self.y1
    }
    pub fn intersects(&self, o: &Rect) -> bool {
        self.x0 < o.x1 && o.x0 < self.x1 && self.y0 < o.y1 && o.y0 < self.y1
    }
    pub fn pad(&self, d: f64) -> Rect {
        Rect::new(self.x0 - d, self.y0 - d, self.x1 + d, self.y1 + d)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum StreamRef {
    Page,
    Form(ObjectId),
}

/// 글자가 들어 있는 문자열의 원본 위치와, 제거 시 간격 보정에 필요한 값.
#[derive(Debug, Clone, Copy)]
pub struct Src {
    pub stream: StreamRef,
    pub op: usize,
    /// TJ 배열이면 배열 안 인덱스, 아니면 0.
    pub elem: usize,
    pub byte: usize,
    pub len: usize,
}

#[derive(Debug, Clone)]
pub struct Glyph {
    pub text: String,
    pub rect: Rect,
    pub src: Src,
    pub invisible: bool,
    /// 글꼴 폭(em).
    pub w0: f64,
    /// 이 글자에 더해진 Tc + Tw (글자 공간 단위).
    pub extra: f64,
    pub font_size: f64,
    /// 글자 진행 방향(쪽 좌표의 단위 벡터), 쪽 좌표에서의 글자 폭, 글자 높이(em).
    pub dir: (f64, f64),
    pub adv: f64,
    pub em: f64,
    /// 코드를 유니코드로 못 바꿔 U+FFFD로 대체했는가.
    pub unmapped: bool,
}

#[derive(Debug, Clone)]
pub struct ImageUse {
    pub id: Option<ObjectId>,
    pub rect: Rect,
}

/// 한 쪽을 해석한 결과.
#[derive(Debug, Default)]
pub struct PageScan {
    pub ops: Vec<Operation>,
    pub forms: BTreeMap<ObjectId, Vec<Operation>>,
    pub form_uses: BTreeMap<ObjectId, usize>,
    pub glyphs: Vec<Glyph>,
    pub images: Vec<ImageUse>,
    pub warnings: Vec<String>,
    /// 해석하지 못해 건너뛴 스트림(관대한 모드에서만 채워진다). 비어 있지 않으면 그 쪽은 "놓쳤을 수 있음".
    pub damaged: Vec<String>,
    pub mediabox: Option<Rect>,
}

type M = [f64; 6];
const ID: M = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];

/// `a`를 먼저 적용하고 `b`를 적용하는 합성.
fn mul(a: &M, b: &M) -> M {
    [
        a[0] * b[0] + a[1] * b[2],
        a[0] * b[1] + a[1] * b[3],
        a[2] * b[0] + a[3] * b[2],
        a[2] * b[1] + a[3] * b[3],
        a[4] * b[0] + a[5] * b[2] + b[4],
        a[4] * b[1] + a[5] * b[3] + b[5],
    ]
}

fn apply(m: &M, x: f64, y: f64) -> (f64, f64) {
    (m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5])
}

fn bbox(m: &M, x0: f64, y0: f64, x1: f64, y1: f64) -> Rect {
    let p = [
        apply(m, x0, y0),
        apply(m, x1, y0),
        apply(m, x0, y1),
        apply(m, x1, y1),
    ];
    let xs = p.map(|q| q.0);
    let ys = p.map(|q| q.1);
    Rect::new(
        xs.iter().cloned().fold(f64::MAX, f64::min),
        ys.iter().cloned().fold(f64::MAX, f64::min),
        xs.iter().cloned().fold(f64::MIN, f64::max),
        ys.iter().cloned().fold(f64::MIN, f64::max),
    )
}

pub fn num(o: &Object) -> Option<f64> {
    match o {
        Object::Integer(i) => Some(*i as f64),
        Object::Real(r) => Some(*r),
        _ => None,
    }
}

fn nums(ops: &[Object]) -> Vec<f64> {
    ops.iter().filter_map(num).collect()
}

fn deref<'a>(doc: &'a Document, o: &'a Object) -> &'a Object {
    doc.dereference(o).map(|(_, o)| o).unwrap_or(o)
}

/// 쪽에서 상속되는 속성을 찾는다.
fn inherited<'a>(doc: &'a Document, page: ObjectId, key: &[u8]) -> Option<&'a Object> {
    let mut id = page;
    for _ in 0..32 {
        let d = doc.get_dictionary(id).ok()?;
        if let Ok(o) = d.get(key) {
            return Some(deref(doc, o));
        }
        id = d.get(b"Parent").ok()?.as_reference().ok()?;
    }
    None
}

pub fn page_mediabox(doc: &Document, page: ObjectId) -> Option<Rect> {
    let a = inherited(doc, page, b"MediaBox")?.as_array().ok()?;
    let v: Vec<f64> = a.iter().filter_map(|o| num(deref(doc, o))).collect();
    (v.len() == 4).then(|| Rect::new(v[0], v[1], v[2], v[3]))
}

#[derive(Clone)]
struct GState {
    ctm: M,
    tc: f64,
    tw: f64,
    th: f64,
    tl: f64,
    font: Option<Rc<Font>>,
    fs: f64,
    rise: f64,
    tr: i64,
}

struct Interp<'a> {
    doc: &'a Document,
    lim: &'a Limits,
    fonts: HashMap<ObjectId, Rc<Font>>,
    direct_fonts: HashMap<(usize, Vec<u8>), Rc<Font>>,
    form_cache: HashMap<ObjectId, Rc<Vec<Operation>>>,
    scan: PageScan,
    unmapped: usize,
    active_forms: BTreeSet<ObjectId>,
    ops_seen: usize,
}

/// 스트림을 푼다. lopdf는 압축이 중간에 깨져도 앞부분만 조용히 돌려주므로(개인정보를 놓치는 조용한 잘림),
/// 단일 FlateDecode는 끝까지 풀리는지 직접 확인하고 실패하면 오류로 한다. 체크섬(adler32)만 틀린 것은 뷰어처럼 허용한다.
pub(crate) fn decode_stream(st: &Stream, max: usize) -> Result<Vec<u8>, Error> {
    let single_flate = matches!(st.filters(), Ok(f) if f.len() == 1 && f[0] == b"FlateDecode")
        && st.dict.get(b"DecodeParms").is_err();
    let c = &st.content;
    // zlib 머리(CM=8, FCHECK 통과, 사전 없음)가 맞을 때만 raw deflate로 직접 푼다.
    if single_flate
        && c.len() > 2
        && c[0] & 0x0f == 8
        && (u16::from(c[0]) << 8 | u16::from(c[1])) % 31 == 0
        && c[1] & 0x20 == 0
    {
        let mut out = Vec::new();
        flate2::read::DeflateDecoder::new(&c[2..])
            .take(max as u64 + 1)
            .read_to_end(&mut out)
            .map_err(|e| Error::Pdf(format!("압축 스트림이 손상됨(끝까지 풀리지 않음): {e}")))?;
        if out.len() > max {
            return Err(Error::Limit(
                "스트림 압축해제 크기가 상한을 넘었습니다".into(),
            ));
        }
        return Ok(out);
    }
    st.decompressed_content_with_limit(max)
        .map_err(|e| Error::Pdf(format!("압축 해제 실패: {e}")))
}

/// 쪽의 콘텐츠 스트림들을 줄바꿈으로 이어 붙인다(`decode_stream`으로 푼다).
fn page_bytes(doc: &Document, page: ObjectId, lim: &Limits) -> Result<Vec<u8>, Error> {
    let mut out = Vec::new();
    for id in doc.get_page_contents(page) {
        let Ok(Object::Stream(st)) = doc.get_object(id) else {
            continue;
        };
        out.extend(decode_stream(
            st,
            lim.max_stream_bytes.saturating_sub(out.len()),
        )?);
        out.push(b'\n');
    }
    Ok(out)
}

pub fn scan_page(doc: &Document, page: ObjectId, lim: &Limits) -> Result<PageScan, Error> {
    let bytes = page_bytes(doc, page, lim).map_err(|e| match e {
        Error::Pdf(m) => Error::Pdf(format!("쪽 내용 해석 실패: {m}")),
        o => o,
    })?;
    let mut damaged = Vec::new();
    let ops = decode(&bytes, lim, &mut damaged)?;
    let res = inherited(doc, page, b"Resources").and_then(|o| o.as_dict().ok());
    let mut it = Interp {
        doc,
        lim,
        fonts: HashMap::new(),
        direct_fonts: HashMap::new(),
        form_cache: HashMap::new(),
        scan: PageScan::default(),
        unmapped: 0,
        active_forms: BTreeSet::new(),
        ops_seen: 0,
    };
    it.scan.damaged = damaged;
    it.scan.mediabox = page_mediabox(doc, page);
    it.run(StreamRef::Page, &ops, res, ID, 0)?;
    it.scan.ops = ops;
    if it.unmapped > 0 {
        it.scan.warnings.push(format!(
            "글자 {}개의 유니코드를 알 수 없어 감지에서 빠집니다(ToUnicode 없음)",
            it.unmapped
        ));
    }
    Ok(it.scan)
}

/// 기본은 엄격하다: 해석 못 하는 토큰에서 조용히 멈추면 그 뒤의 개인정보를 놓치므로 오류(fail-closed).
/// `lim.lenient`이면 읽은 앞부분만 쓰고, 못 읽은 사실을 `damaged`에 남겨 호출 쪽이 경고·처리를 결정한다.
fn decode(bytes: &[u8], lim: &Limits, damaged: &mut Vec<String>) -> Result<Vec<Operation>, Error> {
    let ops = match Content::decode_strict(bytes) {
        Ok(c) => c.operations,
        Err(e) if lim.lenient => {
            let part: Vec<Operation> = Content::decode_iter(bytes)
                .map_while(Result::ok)
                .take(lim.max_ops.saturating_add(1))
                .collect();
            damaged.push(format!(
                "콘텐츠 스트림 일부를 해석하지 못해 앞의 연산자 {}개만 읽었습니다(문법 오류: {e})",
                part.len()
            ));
            part
        }
        Err(e) => {
            return Err(Error::Pdf(format!(
            "콘텐츠 스트림에 해석할 수 없는 부분이 있어 중단합니다(뒤쪽 내용을 놓칠 수 있음): {e}"
        )))
        }
    };
    if ops.len() > lim.max_ops {
        return Err(Error::Limit("콘텐츠 연산자 수가 상한을 넘었습니다".into()));
    }
    Ok(ops)
}

impl<'a> Interp<'a> {
    fn lookup(
        &self,
        res: Option<&'a Dictionary>,
        cat: &[u8],
        name: &[u8],
    ) -> Option<(Option<ObjectId>, &'a Object)> {
        let d = deref(self.doc, res?.get(cat).ok()?).as_dict().ok()?;
        let o = d.get(name).ok()?;
        let id = o.as_reference().ok();
        Some((id, deref(self.doc, o)))
    }

    fn font_for(&mut self, res: Option<&'a Dictionary>, name: &[u8]) -> Option<Rc<Font>> {
        let (id, obj) = self.lookup(res, b"Font", name)?;
        let dkey = (
            res.map_or(0, |r| r as *const Dictionary as usize),
            name.to_vec(),
        );
        if let Some(f) = id
            .and_then(|i| self.fonts.get(&i))
            .or_else(|| self.direct_fonts.get(&dkey))
        {
            return Some(f.clone());
        }
        let f = Rc::new(Font::from_dict(self.doc, obj.as_dict().ok()?));
        if f.vertical {
            self.scan
                .warnings
                .push("세로쓰기 글꼴은 위치가 부정확할 수 있습니다".into());
        }
        match id {
            Some(i) => self.fonts.insert(i, f.clone()),
            None => self.direct_fonts.insert(dkey, f.clone()),
        };
        Some(f)
    }

    fn run(
        &mut self,
        stream: StreamRef,
        ops: &[Operation],
        res: Option<&'a Dictionary>,
        ctm0: M,
        depth: usize,
    ) -> Result<(), Error> {
        let mut gs = GState {
            ctm: ctm0,
            tc: 0.0,
            tw: 0.0,
            th: 1.0,
            tl: 0.0,
            font: None,
            fs: 0.0,
            rise: 0.0,
            tr: 0,
        };
        let mut stack: Vec<GState> = Vec::new();
        let (mut tm, mut tlm) = (ID, ID);
        for (idx, op) in ops.iter().enumerate() {
            self.ops_seen += 1;
            if self.ops_seen > self.lim.max_ops {
                return Err(Error::Limit("콘텐츠 연산자 수가 상한을 넘었습니다".into()));
            }
            let a = &op.operands;
            match op.operator.as_str() {
                "q" => {
                    if stack.len() < 256 {
                        stack.push(gs.clone());
                    }
                }
                "Q" => {
                    if let Some(s) = stack.pop() {
                        gs = s;
                    }
                }
                "cm" => {
                    if let [x0, x1, x2, x3, x4, x5] = nums(a)[..] {
                        gs.ctm = mul(&[x0, x1, x2, x3, x4, x5], &gs.ctm);
                    }
                }
                "BT" => {
                    tm = ID;
                    tlm = ID;
                }
                "Tc" => gs.tc = nums(a).first().copied().unwrap_or(0.0),
                "Tw" => gs.tw = nums(a).first().copied().unwrap_or(0.0),
                "Tz" => gs.th = nums(a).first().copied().unwrap_or(100.0) / 100.0,
                "TL" => gs.tl = nums(a).first().copied().unwrap_or(0.0),
                "Ts" => gs.rise = nums(a).first().copied().unwrap_or(0.0),
                "Tr" => gs.tr = nums(a).first().copied().unwrap_or(0.0) as i64,
                "Tf" => {
                    if let (Some(Object::Name(n)), Some(sz)) = (a.first(), a.get(1).and_then(num)) {
                        gs.font = self.font_for(res, n);
                        gs.fs = sz;
                    }
                }
                "Td" | "TD" => {
                    if let [tx, ty] = nums(a)[..] {
                        if op.operator == "TD" {
                            gs.tl = -ty;
                        }
                        tlm = mul(&[1.0, 0.0, 0.0, 1.0, tx, ty], &tlm);
                        tm = tlm;
                    }
                }
                "Tm" => {
                    if let [m0, m1, m2, m3, m4, m5] = nums(a)[..] {
                        tlm = [m0, m1, m2, m3, m4, m5];
                        tm = tlm;
                    }
                }
                "T*" => {
                    tlm = mul(&[1.0, 0.0, 0.0, 1.0, 0.0, -gs.tl], &tlm);
                    tm = tlm;
                }
                "Tj" | "'" | "\"" => {
                    if op.operator != "Tj" {
                        if op.operator == "\"" {
                            gs.tw = a.first().and_then(num).unwrap_or(gs.tw);
                            gs.tc = a.get(1).and_then(num).unwrap_or(gs.tc);
                        }
                        tlm = mul(&[1.0, 0.0, 0.0, 1.0, 0.0, -gs.tl], &tlm);
                        tm = tlm;
                    }
                    if let Some(Object::String(s, _)) = a.last() {
                        self.show(stream, idx, 0, s, &gs, &mut tm)?;
                    }
                }
                "TJ" => {
                    if let Some(Object::Array(arr)) = a.first() {
                        for (k, el) in arr.iter().enumerate() {
                            match el {
                                Object::String(s, _) => {
                                    self.show(stream, idx, k, s, &gs, &mut tm)?
                                }
                                o => {
                                    if let Some(n) = num(o) {
                                        let tx = -n / 1000.0 * gs.fs * gs.th;
                                        tm = mul(&[1.0, 0.0, 0.0, 1.0, tx, 0.0], &tm);
                                    }
                                }
                            }
                        }
                    }
                }
                "Do" => {
                    if let Some(Object::Name(n)) = a.first() {
                        self.do_xobject(n, res, &gs, depth)?;
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn do_xobject(
        &mut self,
        name: &[u8],
        res: Option<&'a Dictionary>,
        gs: &GState,
        depth: usize,
    ) -> Result<(), Error> {
        let Some((id, Object::Stream(s))) = self.lookup(res, b"XObject", name) else {
            return Ok(());
        };
        let sub = s
            .dict
            .get(b"Subtype")
            .ok()
            .and_then(|o| o.as_name().ok())
            .unwrap_or(b"");
        if sub == b"Image" {
            self.scan.images.push(ImageUse {
                id,
                rect: bbox(&gs.ctm, 0.0, 0.0, 1.0, 1.0),
            });
            return Ok(());
        }
        let (Some(fid), true) = (id, sub == b"Form") else {
            return Ok(());
        };
        if depth >= self.lim.max_form_depth {
            return Err(Error::Limit(
                "폼 XObject 중첩이 너무 깊어 그 안의 글자를 검사할 수 없습니다".into(),
            ));
        }
        if self.active_forms.contains(&fid) {
            return Err(Error::Pdf(
                "폼 XObject가 자기 자신을 다시 부릅니다(순환)".into(),
            ));
        }
        let ops = match self.form_cache.get(&fid) {
            Some(o) => o.clone(),
            None => {
                let bytes = match decode_stream(s, self.lim.max_stream_bytes) {
                    Ok(b) => b,
                    Err(Error::Pdf(m)) if self.lim.lenient => {
                        self.scan
                            .damaged
                            .push(format!("폼 XObject {} 해석 실패로 건너뜀: {m}", fid.0));
                        return Ok(());
                    }
                    Err(Error::Pdf(m)) => return Err(Error::Pdf(format!("폼 XObject {m}"))),
                    Err(e) => return Err(e),
                };
                let o = Rc::new(decode(&bytes, self.lim, &mut self.scan.damaged)?);
                self.form_cache.insert(fid, o.clone());
                o
            }
        };
        let fm: Vec<f64> = s
            .dict
            .get(b"Matrix")
            .ok()
            .and_then(|o| deref(self.doc, o).as_array().ok())
            .map(|v| v.iter().filter_map(|o| num(deref(self.doc, o))).collect())
            .unwrap_or_default();
        let m = if let [a, b, c, d, e, f] = fm[..] {
            mul(&[a, b, c, d, e, f], &gs.ctm)
        } else {
            gs.ctm
        };
        let fres = s
            .dict
            .get(b"Resources")
            .ok()
            .and_then(|o| deref(self.doc, o).as_dict().ok())
            .or(res);
        *self.scan.form_uses.entry(fid).or_insert(0) += 1;
        self.active_forms.insert(fid);
        let r = self.run(StreamRef::Form(fid), &ops, fres, m, depth + 1);
        self.active_forms.remove(&fid);
        self.scan.forms.entry(fid).or_insert_with(|| (*ops).clone());
        r
    }

    fn show(
        &mut self,
        stream: StreamRef,
        op: usize,
        elem: usize,
        s: &[u8],
        gs: &GState,
        tm: &mut M,
    ) -> Result<(), Error> {
        if self.scan.glyphs.len() + s.len() > self.lim.max_glyphs {
            return Err(Error::Limit("쪽의 글자 수가 상한을 넘었습니다".into()));
        }
        let font = match &gs.font {
            Some(f) => f.clone(),
            None => Rc::new(Font::from_dict(self.doc, &Dictionary::new())),
        };
        let mut byte = 0;
        for (code, len) in font.split(s) {
            let w0 = font.width(code) / 1000.0;
            let uni = font.unicode(code);
            let unmapped = uni.is_none();
            if unmapped {
                self.unmapped += 1;
            }
            let extra = gs.tc + if len == 1 && code == 32 { gs.tw } else { 0.0 };
            let trm = mul(
                &mul(&[gs.fs * gs.th, 0.0, 0.0, gs.fs, 0.0, gs.rise], tm),
                &gs.ctm,
            );
            let rect = bbox(&trm, 0.0, font.descent, w0.max(0.02), font.ascent);
            self.scan.glyphs.push(Glyph {
                text: uni.unwrap_or_else(|| "\u{FFFD}".to_string()),
                rect,
                src: Src {
                    stream,
                    op,
                    elem,
                    byte,
                    len,
                },
                invisible: gs.tr == 3,
                w0,
                extra,
                font_size: gs.fs,
                dir: {
                    let l = trm[0].hypot(trm[1]).max(1e-9);
                    (trm[0] / l, trm[1] / l)
                },
                adv: w0.max(0.02) * trm[0].hypot(trm[1]),
                em: (font.ascent - font.descent) * trm[2].hypot(trm[3]),
                unmapped,
            });
            let tx = (w0 * gs.fs + extra) * gs.th;
            *tm = mul(&[1.0, 0.0, 0.0, 1.0, tx, 0.0], tm);
            byte += len;
        }
        Ok(())
    }
}

/// 쪽에서 `Do`로 불리지 않는 폼 XObject·타일링 패턴·주석 겉모양 스트림을 단독으로 해석한다.
/// 좌표는 그 스트림 자신의 공간이다.
pub fn scan_form(doc: &Document, fid: ObjectId, lim: &Limits) -> Result<PageScan, Error> {
    let Ok(Object::Stream(st)) = doc.get_object(fid) else {
        return Err(Error::Pdf("스트림이 아님".into()));
    };
    let bytes = decode_stream(st, lim.max_stream_bytes)?;
    let mut damaged = Vec::new();
    let ops = decode(&bytes, lim, &mut damaged)?;
    let fm: Vec<f64> = st
        .dict
        .get(b"Matrix")
        .ok()
        .and_then(|o| deref(doc, o).as_array().ok())
        .map(|v| v.iter().filter_map(|o| num(deref(doc, o))).collect())
        .unwrap_or_default();
    let ctm = if let [a, b, c, d, e, f] = fm[..] {
        [a, b, c, d, e, f]
    } else {
        ID
    };
    let res = st
        .dict
        .get(b"Resources")
        .ok()
        .and_then(|o| deref(doc, o).as_dict().ok());
    let mut it = Interp {
        doc,
        lim,
        fonts: HashMap::new(),
        direct_fonts: HashMap::new(),
        form_cache: HashMap::new(),
        scan: PageScan::default(),
        unmapped: 0,
        active_forms: BTreeSet::from([fid]),
        ops_seen: 0,
    };
    it.scan.damaged = damaged;
    it.run(StreamRef::Form(fid), &ops, res, ctm, 1)?;
    it.scan.forms.insert(fid, ops);
    if it.unmapped > 0 {
        it.scan.warnings.push(format!(
            "글자 {}개의 유니코드를 알 수 없어 감지에서 빠집니다",
            it.unmapped
        ));
    }
    Ok(it.scan)
}
