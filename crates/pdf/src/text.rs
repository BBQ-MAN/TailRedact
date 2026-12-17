//! 글자 목록 → 쪽 텍스트(줄바꿈·공백 삽입)와 글자↔텍스트 대응.

use crate::interp::{Glyph, Rect};

pub struct PageText {
    pub text: String,
    /// 텍스트의 각 글자(char)가 가리키는 글자(glyph) 번호. 삽입한 공백·줄바꿈은 None.
    pub map: Vec<Option<usize>>,
}

/// 같은 줄인지, 줄이 바뀌었는지, 칸이 벌어졌는지로 구분자를 정한다.
fn separator(prev: &Glyph, cur: &Glyph) -> Option<char> {
    let h = prev.rect.h().min(cur.rect.h()).max(1.0);
    if (cur.rect.cy() - prev.rect.cy()).abs() > 0.5 * h {
        return Some('\n');
    }
    let gap = cur.rect.x0 - prev.rect.x1;
    (gap > 0.3 * h || gap < -2.0 * h).then_some(' ')
}

pub fn build(glyphs: &[Glyph]) -> PageText {
    let mut text = String::new();
    let mut map = Vec::new();
    for (i, g) in glyphs.iter().enumerate() {
        if let Some(sep) = i.checked_sub(1).and_then(|p| separator(&glyphs[p], g)) {
            text.push(sep);
            map.push(None);
        }
        for c in g.text.chars() {
            text.push(c);
            map.push(Some(i));
        }
    }
    PageText { text, map }
}

/// 글자 번호들을 줄 단위로 묶어 사각형으로 만든다.
pub fn rects_for(glyphs: &[Glyph], idxs: &[usize]) -> Vec<Rect> {
    let mut out: Vec<Rect> = Vec::new();
    let mut last: Option<&Glyph> = None;
    for &i in idxs {
        let g = &glyphs[i];
        let same_line = last.is_some_and(|p| separator(p, g) != Some('\n'));
        match out.last_mut() {
            Some(r) if same_line => *r = r.union(&g.rect),
            _ => out.push(g.rect),
        }
        last = Some(g);
    }
    out
}
