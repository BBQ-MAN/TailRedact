//! 글꼴 해석: 글자 코드 → 유니코드, 코드 → 폭. 글꼴 파일 자체는 읽지 않는다.

use crate::interp::num;
use lopdf::{Dictionary, Document, Object};
use std::collections::HashMap;

/// ToUnicode/CMap 해석 결과.
#[derive(Debug, Default, Clone)]
pub struct CMap {
    pub code_len: Option<usize>,
    /// (바이트 수, 하한, 상한) — 가변 길이 코드 분리에 쓴다.
    pub codespaces: Vec<(usize, u32, u32)>,
    singles: HashMap<u32, String>,
    ranges: Vec<(u32, u32, Dst)>,
}

#[derive(Debug, Clone)]
enum Dst {
    Start(Vec<u16>),
    List(Vec<String>),
}

#[derive(Debug, PartialEq)]
enum Tok {
    Hex(Vec<u8>),
    Word(String),
    Open,
    Close,
}

fn tokenize(data: &[u8]) -> Vec<Tok> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < data.len() {
        let c = data[i];
        match c {
            b'<' if data.get(i + 1) != Some(&b'<') => {
                let mut j = i + 1;
                let mut hex = Vec::new();
                while j < data.len() && data[j] != b'>' {
                    if let Some(d) = (data[j] as char).to_digit(16) {
                        hex.push(d as u8);
                    }
                    j += 1;
                }
                let bytes = hex
                    .chunks(2)
                    .map(|p| (p[0] << 4) | p.get(1).copied().unwrap_or(0))
                    .collect();
                out.push(Tok::Hex(bytes));
                i = j + 1;
            }
            b'[' => {
                out.push(Tok::Open);
                i += 1;
            }
            b']' => {
                out.push(Tok::Close);
                i += 1;
            }
            b'%' => {
                while i < data.len() && data[i] != b'\n' && data[i] != b'\r' {
                    i += 1;
                }
            }
            c if c.is_ascii_whitespace() => i += 1,
            _ => {
                let mut j = i;
                while j < data.len()
                    && !data[j].is_ascii_whitespace()
                    && !matches!(data[j], b'<' | b'[' | b']' | b'%')
                {
                    j += 1;
                }
                out.push(Tok::Word(String::from_utf8_lossy(&data[i..j]).into_owned()));
                i = j.max(i + 1);
            }
        }
    }
    out
}

fn be_num(b: &[u8]) -> u32 {
    b.iter().take(4).fold(0, |a, &x| (a << 8) | x as u32)
}

fn utf16_units(b: &[u8]) -> Vec<u16> {
    b.chunks(2)
        .map(|p| ((p[0] as u16) << 8) | p.get(1).copied().unwrap_or(0) as u16)
        .collect()
}

fn units_to_string(u: &[u16]) -> String {
    String::from_utf16_lossy(u)
}

impl CMap {
    pub fn parse(data: &[u8]) -> CMap {
        let toks = tokenize(data);
        let mut cm = CMap::default();
        let mut i = 0;
        while i < toks.len() {
            let Tok::Word(w) = &toks[i] else {
                i += 1;
                continue;
            };
            match w.as_str() {
                "begincodespacerange" => {
                    i += 1;
                    while let (Some(Tok::Hex(lo)), Some(Tok::Hex(hi))) =
                        (toks.get(i), toks.get(i + 1))
                    {
                        cm.code_len.get_or_insert(lo.len());
                        if cm.codespaces.len() < 1000 {
                            cm.codespaces
                                .push((lo.len().clamp(1, 4), be_num(lo), be_num(hi)));
                        }
                        i += 2;
                    }
                }
                "beginbfchar" => {
                    i += 1;
                    while let (Some(Tok::Hex(s)), Some(Tok::Hex(d))) =
                        (toks.get(i), toks.get(i + 1))
                    {
                        cm.singles
                            .insert(be_num(s), units_to_string(&utf16_units(d)));
                        i += 2;
                    }
                }
                "beginbfrange" => {
                    i += 1;
                    while let (Some(Tok::Hex(lo)), Some(Tok::Hex(hi))) =
                        (toks.get(i), toks.get(i + 1))
                    {
                        let (lo, hi) = (be_num(lo), be_num(hi));
                        match toks.get(i + 2) {
                            Some(Tok::Hex(d)) => {
                                if cm.ranges.len() < 400_000 {
                                    cm.ranges.push((lo, hi, Dst::Start(utf16_units(d))));
                                }
                                i += 3;
                            }
                            Some(Tok::Open) => {
                                let mut j = i + 3;
                                let mut list = Vec::new();
                                while let Some(Tok::Hex(d)) = toks.get(j) {
                                    list.push(units_to_string(&utf16_units(d)));
                                    j += 1;
                                }
                                if cm.ranges.len() < 400_000 {
                                    cm.ranges.push((lo, hi, Dst::List(list)));
                                }
                                i = j + 1; // 닫는 ]
                            }
                            _ => break,
                        }
                    }
                }
                _ => {}
            }
            i += 1;
        }
        cm.ranges.sort_by_key(|r| r.0);
        cm
    }

    pub fn lookup(&self, code: u32) -> Option<String> {
        if let Some(s) = self.singles.get(&code) {
            return Some(s.clone());
        }
        // 하한 기준으로 정렬돼 있으므로 이분 탐색(겹치는 범위는 드물어 직전 후보만 본다)
        let idx = self.ranges.partition_point(|r| r.0 <= code);
        for (lo, hi, dst) in idx
            .checked_sub(1)
            .and_then(|k| self.ranges.get(k))
            .into_iter()
        {
            if (*lo..=*hi).contains(&code) {
                let off = code - lo;
                return match dst {
                    Dst::Start(u) => {
                        let mut u = u.clone();
                        let last = u.last_mut()?;
                        *last = last.wrapping_add(off as u16);
                        Some(units_to_string(&u))
                    }
                    Dst::List(l) => l.get(off as usize).cloned(),
                };
            }
        }
        None
    }
}

/// 글꼴 하나의 해석에 필요한 정보.
#[derive(Debug, Clone)]
pub struct Font {
    /// 글자 코드가 2바이트(CID 글꼴)인가.
    pub two_byte: bool,
    to_unicode: Option<CMap>,
    /// CID 코드가 곧 UCS-2/UTF-16 유니코드인 CMap(예: UniKS-UCS2-H).
    ucs2: bool,
    enc: Vec<Option<char>>,
    first_char: u32,
    widths: Vec<f64>,
    missing_width: f64,
    dw: f64,
    cid_w: HashMap<u32, f64>,
    cid_ranges: Vec<(u32, u32, f64)>,
    /// 인코딩 CMap의 코드 공간(가변 길이 분리용). 비어 있으면 `two_byte`로 판단.
    codespaces: Vec<(usize, u32, u32)>,
    /// KSC/UHC 계열 이름 CMap: 0x80 미만 1바이트, 이상 2바이트.
    mixed_uhc: bool,
    /// 사전 정의 유니코드 CMap(Uni*-UCS2/UTF16, Adobe 한·중·일 컬렉션): ASCII 0x20~0x7E는 CID 1~95. `W`는 CID 기준이라 코드를 옮겨 조회한다.
    ascii_cid_shift: bool,
    pub ascent: f64,
    pub descent: f64,
    /// 가로쓰기가 아닌 글꼴(미지원 경고용).
    pub vertical: bool,
    default_width: f64,
}

fn deref<'a>(doc: &'a Document, o: &'a Object) -> &'a Object {
    doc.dereference(o).map(|(_, o)| o).unwrap_or(o)
}

fn stream_bytes(doc: &Document, o: &Object, cap: usize) -> Option<Vec<u8>> {
    match deref(doc, o) {
        Object::Stream(s) => s.decompressed_content_with_limit(cap).ok(),
        _ => None,
    }
}

const CP1252_HI: [char; 32] = [
    '€', '\u{81}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{8d}', 'Ž', '\u{8f}',
    '\u{90}', '‘', '’', '“', '”', '•', '–', '—', '˜', '™', 'š', '›', 'œ', '\u{9d}', 'ž', 'Ÿ',
];

fn glyph_name_to_char(n: &str) -> Option<char> {
    if let Some(h) = n.strip_prefix("uni").and_then(|h| h.get(..4)) {
        return u32::from_str_radix(h, 16).ok().and_then(char::from_u32);
    }
    let digits = [
        "zero", "one", "two", "three", "four", "five", "six", "seven", "eight", "nine",
    ];
    if let Some(d) = digits.iter().position(|x| *x == n) {
        return char::from_digit(d as u32, 10);
    }
    if n.chars().count() == 1 {
        return n.chars().next();
    }
    Some(match n {
        "space" => ' ',
        "hyphen" | "minus" | "endash" => '-',
        "period" => '.',
        "comma" => ',',
        "colon" => ':',
        "semicolon" => ';',
        "slash" => '/',
        "at" => '@',
        "underscore" => '_',
        "plus" => '+',
        "equal" => '=',
        "parenleft" => '(',
        "parenright" => ')',
        "bracketleft" => '[',
        "bracketright" => ']',
        "numbersign" => '#',
        "percent" => '%',
        "ampersand" => '&',
        "asterisk" => '*',
        "exclam" => '!',
        "question" => '?',
        "quotesingle" => '\'',
        "quotedbl" => '"',
        "dollar" => '$',
        _ => return None,
    })
}

impl Font {
    pub fn from_dict(doc: &Document, d: &Dictionary) -> Font {
        const CAP: usize = 8 << 20;
        let subtype = d
            .get(b"Subtype")
            .ok()
            .and_then(|o| o.as_name().ok())
            .unwrap_or(b"");
        let to_unicode = d
            .get(b"ToUnicode")
            .ok()
            .and_then(|o| stream_bytes(doc, o, CAP))
            .map(|b| CMap::parse(&b));
        let mut f = Font {
            two_byte: false,
            to_unicode,
            ucs2: false,
            enc: vec![None; 256],
            first_char: 0,
            widths: Vec::new(),
            missing_width: 0.0,
            dw: 1000.0,
            cid_w: HashMap::new(),
            cid_ranges: Vec::new(),
            codespaces: Vec::new(),
            mixed_uhc: false,
            ascii_cid_shift: false,
            ascent: 0.8,
            descent: -0.2,
            vertical: false,
            default_width: 500.0,
        };
        if subtype == b"Type0" {
            f.two_byte = true;
            match d.get(b"Encoding").map(|o| deref(doc, o)) {
                Ok(Object::Name(n)) => {
                    let n = String::from_utf8_lossy(n);
                    f.ucs2 = n.contains("UCS2") || n.contains("UTF16");
                    f.mixed_uhc = n.contains("UHC") || n.starts_with("KSC");
                    f.vertical = n.ends_with("-V");
                    // HW(반각) 변형은 ASCII가 다른 CID 구간이라 옮기지 않는다.
                    f.ascii_cid_shift = n.starts_with("Uni") && f.ucs2 && !n.contains("HW");
                }
                Ok(Object::Stream(s)) => {
                    if let Ok(b) = s.decompressed_content_with_limit(CAP) {
                        let cm = CMap::parse(&b);
                        f.two_byte = cm.code_len.unwrap_or(2) >= 2;
                        f.codespaces = cm.codespaces;
                    }
                }
                _ => {}
            }
            let desc = d
                .get(b"DescendantFonts")
                .ok()
                .map(|o| deref(doc, o))
                .and_then(|o| o.as_array().ok())
                .and_then(|a| a.first())
                .map(|o| deref(doc, o))
                .and_then(|o| o.as_dict().ok());
            if let Some(desc) = desc {
                // 컬렉션이 Adobe 한·중·일이 아니면(임의 Ordering) CID를 알 수 없으므로 옮기지 않는다.
                let ordering = desc
                    .get(b"CIDSystemInfo")
                    .ok()
                    .map(|o| deref(doc, o))
                    .and_then(|o| o.as_dict().ok())
                    .and_then(|d| d.get(b"Ordering").ok())
                    .and_then(|o| o.as_str().ok());
                f.ascii_cid_shift &= matches!(
                    ordering,
                    Some(b"Korea1" | b"Japan1" | b"GB1" | b"CNS1" | b"KR")
                );
                f.dw = desc.get(b"DW").ok().and_then(num).unwrap_or(1000.0);
                if let Ok(w) = desc.get(b"W").map(|o| deref(doc, o)) {
                    if let Ok(arr) = w.as_array() {
                        f.parse_cid_widths(doc, arr);
                    }
                }
                f.read_descriptor(doc, desc);
                f.finish_widths();
            }
        } else {
            f.first_char = d.get(b"FirstChar").ok().and_then(num).unwrap_or(0.0) as u32;
            if let Ok(Ok(arr)) = d.get(b"Widths").map(|o| deref(doc, o).as_array()) {
                f.widths = arr
                    .iter()
                    .map(|o| num(deref(doc, o)).unwrap_or(0.0))
                    .collect();
            }
            f.read_descriptor(doc, d);
            let base = d
                .get(b"BaseFont")
                .ok()
                .and_then(|o| o.as_name().ok())
                .unwrap_or(b"");
            if String::from_utf8_lossy(base).contains("Courier") {
                f.default_width = 600.0;
            }
            f.build_simple_encoding(doc, d);
        }
        f
    }

    fn read_descriptor(&mut self, doc: &Document, d: &Dictionary) {
        let Some(fd) = d
            .get(b"FontDescriptor")
            .ok()
            .map(|o| deref(doc, o))
            .and_then(|o| o.as_dict().ok())
        else {
            return;
        };
        self.missing_width = fd.get(b"MissingWidth").ok().and_then(num).unwrap_or(0.0);
        if let Some(a) = fd.get(b"Ascent").ok().and_then(num).filter(|a| *a > 0.0) {
            self.ascent = (a / 1000.0).clamp(0.3, 1.2);
        }
        if let Some(a) = fd.get(b"Descent").ok().and_then(num).filter(|a| *a < 0.0) {
            self.descent = (a / 1000.0).clamp(-0.6, -0.05);
        }
    }

    fn parse_cid_widths(&mut self, doc: &Document, arr: &[Object]) {
        let mut i = 0;
        while i < arr.len() {
            let Some(c) = num(deref(doc, &arr[i])) else {
                break;
            };
            match arr.get(i + 1).map(|o| deref(doc, o)) {
                Some(Object::Array(ws)) => {
                    for (k, w) in ws.iter().enumerate() {
                        if let Some(w) = num(deref(doc, w)) {
                            if self.cid_w.len() < 200_000 {
                                self.cid_w.insert((c as u32).saturating_add(k as u32), w);
                            }
                        }
                    }
                    i += 2;
                }
                Some(hi) => {
                    let (Some(hi), Some(w)) =
                        (num(hi), arr.get(i + 2).and_then(|o| num(deref(doc, o))))
                    else {
                        break;
                    };
                    if self.cid_ranges.len() < 100_000 {
                        self.cid_ranges.push((c as u32, hi as u32, w));
                    }
                    i += 3;
                }
                None => break,
            }
        }
    }

    fn finish_widths(&mut self) {
        self.cid_ranges.sort_by_key(|r| r.0);
    }

    fn build_simple_encoding(&mut self, doc: &Document, d: &Dictionary) {
        for c in 0u32..256 {
            self.enc[c as usize] = match c {
                0x80..=0x9F => Some(CP1252_HI[(c - 0x80) as usize]),
                _ => char::from_u32(c),
            };
        }
        let Ok(e) = d.get(b"Encoding").map(|o| deref(doc, o)) else {
            return;
        };
        let diffs = match e {
            Object::Dictionary(ed) => ed.get(b"Differences").ok().map(|o| deref(doc, o)),
            _ => None,
        };
        if let Some(Object::Array(a)) = diffs {
            let mut code = 0u32;
            for o in a {
                match deref(doc, o) {
                    Object::Integer(i) => code = *i as u32,
                    Object::Name(n) => {
                        if code < 256 {
                            self.enc[code as usize] =
                                glyph_name_to_char(&String::from_utf8_lossy(n));
                        }
                        code += 1;
                    }
                    _ => {}
                }
            }
        }
    }

    /// 문자열 바이트를 (코드, 바이트 수) 목록으로 나눈다.
    pub fn split(&self, bytes: &[u8]) -> Vec<(u32, usize)> {
        if self.mixed_uhc {
            let (mut out, mut i) = (Vec::new(), 0);
            while i < bytes.len() {
                let n = if bytes[i] < 0x80 {
                    1
                } else {
                    2.min(bytes.len() - i)
                };
                out.push((be_num(&bytes[i..i + n]), n));
                i += n;
            }
            out
        } else if self.two_byte && self.codespaces.iter().any(|c| c.0 != 2) {
            let (mut out, mut i) = (Vec::new(), 0);
            while i < bytes.len() {
                let rest = &bytes[i..];
                let n = (1..=4usize.min(rest.len()))
                    .find(|&n| {
                        let v = be_num(&rest[..n]);
                        self.codespaces
                            .iter()
                            .any(|&(l, lo, hi)| l == n && (lo..=hi).contains(&v))
                    })
                    .unwrap_or_else(|| {
                        self.codespaces
                            .iter()
                            .map(|c| c.0)
                            .min()
                            .unwrap_or(1)
                            .min(rest.len())
                    });
                out.push((be_num(&rest[..n]), n));
                i += n;
            }
            out
        } else if self.two_byte {
            bytes.chunks(2).map(|c| (be_num(c), c.len())).collect()
        } else {
            bytes.iter().map(|&b| (b as u32, 1)).collect()
        }
    }

    /// 글자 폭(1/1000 em).
    pub fn width(&self, code: u32) -> f64 {
        if self.two_byte {
            let code = if self.ascii_cid_shift && (0x20..=0x7E).contains(&code) {
                code - 31
            } else {
                code
            };
            if let Some(w) = self.cid_w.get(&code) {
                return *w;
            }
            let idx = self.cid_ranges.partition_point(|r| r.0 <= code);
            return idx
                .checked_sub(1)
                .and_then(|k| self.cid_ranges.get(k))
                .filter(|r| code <= r.1)
                .map_or(self.dw, |r| r.2);
        }
        let idx = code.checked_sub(self.first_char).map(|i| i as usize);
        match idx.and_then(|i| self.widths.get(i)) {
            Some(w) if *w > 0.0 => *w,
            _ if !self.widths.is_empty() && self.missing_width > 0.0 => self.missing_width,
            _ => self.default_width,
        }
    }

    /// 코드의 유니코드 텍스트. 알 수 없으면 None.
    pub fn unicode(&self, code: u32) -> Option<String> {
        if let Some(s) = self.to_unicode.as_ref().and_then(|c| c.lookup(code)) {
            return Some(s);
        }
        if self.two_byte {
            return self
                .ucs2
                .then(|| char::from_u32(code).map(String::from))
                .flatten();
        }
        self.enc
            .get(code as usize)
            .copied()
            .flatten()
            .map(String::from)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cmap_bfchar_and_bfrange() {
        let src = b"begincodespacerange <0000> <FFFF> endcodespacerange\n\
            2 beginbfchar <0001> <D55C> <0002> <AE00> endbfchar\n\
            1 beginbfrange <0010> <0012> <0030> endbfrange\n\
            1 beginbfrange <0020> <0021> [<0041> <0042>] endbfrange";
        let cm = CMap::parse(src);
        assert_eq!(cm.code_len, Some(2));
        assert_eq!(cm.lookup(1).as_deref(), Some("한"));
        assert_eq!(cm.lookup(2).as_deref(), Some("글"));
        assert_eq!(cm.lookup(0x11).as_deref(), Some("1"));
        assert_eq!(cm.lookup(0x21).as_deref(), Some("B"));
        assert_eq!(cm.lookup(0x99), None);
    }

    #[test]
    fn glyph_names() {
        assert_eq!(glyph_name_to_char("uniD55C"), Some('한'));
        assert_eq!(glyph_name_to_char("three"), Some('3'));
        assert_eq!(glyph_name_to_char("hyphen"), Some('-'));
        assert_eq!(glyph_name_to_char("A"), Some('A'));
    }
}

#[cfg(test)]
mod hardening_tests {
    use super::*;
    use lopdf::dictionary;

    fn type0(encoding: &str, w: Vec<Object>) -> (Document, Dictionary) {
        let desc = dictionary! { "Type" => "Font", "Subtype" => "CIDFontType0", "DW" => 1000, "W" => Object::Array(w) };
        let font = dictionary! {
            "Type" => "Font", "Subtype" => "Type0", "Encoding" => Object::Name(encoding.as_bytes().to_vec()),
            "DescendantFonts" => Object::Array(vec![Object::Dictionary(desc)]),
        };
        (Document::new(), font)
    }

    #[test]
    fn glyph_name_with_multibyte_does_not_panic() {
        assert_eq!(glyph_name_to_char("uniAB\u{FFFD}"), None);
        assert_eq!(glyph_name_to_char("uni"), None);
    }

    #[test]
    fn huge_cid_widths_do_not_overflow_or_blow_up() {
        let w = vec![
            Object::Integer(4_294_967_295),
            Object::Integer(4_294_967_295),
            Object::Integer(5),
            Object::Integer(4_294_967_290),
            Object::Array(vec![Object::Integer(7); 10]),
            Object::Integer(0),
            Object::Integer(4_000_000_000),
            Object::Integer(9),
        ];
        let (doc, d) = type0("Identity-H", w);
        let f = Font::from_dict(&doc, &d);
        assert!(matches!(f.width(4_294_967_295), 5.0 | 7.0));
        assert_eq!(f.width(100), 9.0, "범위 폭은 범위 저장으로 조회");
        assert_eq!(f.width(4_294_967_291), 7.0);
    }

    #[test]
    fn mixed_width_uhc_splits_ascii_and_hangul() {
        let (doc, d) = type0("KSCms-UHC-H", vec![]);
        let f = Font::from_dict(&doc, &d);
        assert_eq!(f.split(b"A\xB0\xA10"), vec![(65, 1), (0xB0A1, 2), (48, 1)]);
        assert_eq!(f.split(b"\xB0"), vec![(0xB0, 1)], "홀수 끝 바이트도 안전");
    }
}
