//! 글자 목록 → 쪽 텍스트(줄바꿈·공백 삽입)와 글자↔텍스트 대응.
//! 글자 진행 방향을 쓰므로 회전된 글자도 같은 줄로 이어 붙는다.

use crate::interp::{Glyph, Rect};

pub struct PageText {
    pub text: String,
    /// 텍스트의 각 글자(char)가 가리키는 글자(glyph) 번호. 삽입한 공백·줄바꿈은 None.
    pub map: Vec<Option<usize>>,
}

/// 같은 줄인지, 줄이 바뀌었는지, 칸이 벌어졌는지로 구분자를 정한다. `gap_factor`는 공백으로 칠 간격(em 배수).
fn separator(prev: &Glyph, cur: &Glyph, gap_factor: f64) -> Option<char> {
    let h = prev.em.min(cur.em).max(1.0);
    let (dx, dy) = (
        cur.rect.cx() - prev.rect.cx(),
        cur.rect.cy() - prev.rect.cy(),
    );
    let (ux, uy) = prev.dir;
    let along = dx * ux + dy * uy;
    let across = -dx * uy + dy * ux;
    if across.abs() > 0.5 * h {
        return Some('\n');
    }
    let gap = along - (prev.adv + cur.adv) / 2.0;
    (gap > gap_factor * h || gap < -2.0 * h).then_some(' ')
}

fn build_in_order(glyphs: &[Glyph], order: &[usize], gap_factor: f64) -> PageText {
    let mut text = String::new();
    let mut map = Vec::new();
    for (n, &i) in order.iter().enumerate() {
        let g = &glyphs[i];
        if let Some(sep) = n
            .checked_sub(1)
            .and_then(|p| separator(&glyphs[order[p]], g, gap_factor))
        {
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

/// 콘텐츠 스트림에 나온 순서대로.
pub fn build(glyphs: &[Glyph]) -> PageText {
    let order: Vec<usize> = (0..glyphs.len()).collect();
    build_in_order(glyphs, &order, 0.3)
}

/// 눈에 보이는 읽기 순서(위→아래, 왼→오)로 정렬하고 간격을 넉넉히 봐서 이어 붙인다.
/// 스트림 순서가 뒤섞여 있거나 자릿수를 한 칸씩 띄워 그린 번호를 잡기 위한 보조 텍스트다.
pub fn build_visual(glyphs: &[Glyph]) -> PageText {
    let mut idx: Vec<usize> = (0..glyphs.len())
        .filter(|&i| glyphs[i].dir.0 > 0.7)
        .collect();
    idx.sort_by(|&a, &b| glyphs[b].rect.cy().total_cmp(&glyphs[a].rect.cy()));
    let mut order = Vec::with_capacity(idx.len());
    let mut line: Vec<usize> = Vec::new();
    let mut line_y = f64::NAN;
    let flush = |line: &mut Vec<usize>, order: &mut Vec<usize>| {
        line.sort_by(|&a, &b| glyphs[a].rect.x0.total_cmp(&glyphs[b].rect.x0));
        order.append(line);
    };
    for i in idx {
        let g = &glyphs[i];
        if line_y.is_nan() || (g.rect.cy() - line_y).abs() > 0.5 * g.em.max(1.0) {
            flush(&mut line, &mut order);
            line_y = g.rect.cy();
        }
        line.push(i);
    }
    flush(&mut line, &mut order);
    build_in_order(glyphs, &order, 1.5)
}

/// 글자 번호들을 줄 단위로 묶어 사각형으로 만든다.
pub fn rects_for(glyphs: &[Glyph], idxs: &[usize]) -> Vec<Rect> {
    let mut out: Vec<Rect> = Vec::new();
    let mut last: Option<&Glyph> = None;
    for &i in idxs {
        let g = &glyphs[i];
        let same_line = last.is_some_and(|p| separator(p, g, f64::MAX) != Some('\n'));
        match out.last_mut() {
            Some(r) if same_line => *r = r.union(&g.rect),
            _ => out.push(g.rect),
        }
        last = Some(g);
    }
    out
}
