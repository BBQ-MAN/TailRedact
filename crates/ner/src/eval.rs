//! 평가: 표기된 문장 파일로 종류별 정밀도·재현율을 잰다.
//!
//! 표기: `[N:이름]` `[A:주소]` `[O:기관명]` `[I:번호류]`. 표기 없는 문장은 정답이 없는 음성 문장이다.

use std::collections::BTreeMap;
use tailredact_core::{Kind, Match};

#[derive(Debug, Clone, PartialEq)]
pub struct Sample {
    pub text: String,
    /// (종류, 시작, 끝) 글자 단위.
    pub gold: Vec<(Kind, usize, usize)>,
}

fn kind_of(tag: &str) -> Option<Kind> {
    match tag {
        "N" => Some(Kind::Name),
        "A" => Some(Kind::Address),
        "O" => Some(Kind::Org),
        // 개인식별번호류는 종류 구분 없이 한 묶음으로 채점한다(Rrn을 대표로 씀)
        "I" => Some(Kind::Rrn),
        _ => None,
    }
}

/// 표기를 벗기고 정답 구간을 계산한다. `#`로 시작하는 줄과 빈 줄은 무시한다.
pub fn parse(markup: &str) -> Vec<Sample> {
    let mut out = Vec::new();
    for line in markup.lines().map(str::trim) {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let cs: Vec<char> = line.chars().collect();
        let (mut text, mut gold) = (String::new(), Vec::new());
        let mut n = 0usize;
        let mut i = 0;
        while i < cs.len() {
            let tag = (cs[i] == '[' && cs.get(i + 2) == Some(&':'))
                .then(|| kind_of(&cs[i + 1].to_string()))
                .flatten();
            if let (Some(k), Some(close)) = (tag, cs[i..].iter().position(|c| *c == ']')) {
                let inner: String = cs[i + 3..i + close].iter().collect();
                let len = inner.chars().count();
                gold.push((k, n, n + len));
                text.push_str(&inner);
                n += len;
                i += close + 1;
            } else {
                text.push(cs[i]);
                n += 1;
                i += 1;
            }
        }
        out.push(Sample { text, gold });
    }
    out
}

#[derive(Debug, Default, Clone, Copy)]
pub struct Score {
    pub n_pred: usize,
    pub tp_pred: usize,
    pub n_gold: usize,
    pub tp_gold: usize,
}

impl Score {
    pub fn precision(&self) -> f64 {
        if self.n_pred == 0 {
            1.0
        } else {
            self.tp_pred as f64 / self.n_pred as f64
        }
    }
    pub fn recall(&self) -> f64 {
        if self.n_gold == 0 {
            1.0
        } else {
            self.tp_gold as f64 / self.n_gold as f64
        }
    }
    pub fn f1(&self) -> f64 {
        let (p, r) = (self.precision(), self.recall());
        if p + r == 0.0 {
            0.0
        } else {
            2.0 * p * r / (p + r)
        }
    }
    fn add(&mut self, o: &Score) {
        self.n_pred += o.n_pred;
        self.tp_pred += o.tp_pred;
        self.n_gold += o.n_gold;
        self.tp_gold += o.tp_gold;
    }
}

/// 일치 기준.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Mode {
    /// 종류와 경계가 모두 같아야 맞다.
    Strict,
    /// 종류가 같고 겹치면 맞다(일부만 가려도 맞다고 침).
    Overlap,
}

fn hit(mode: Mode, a: (usize, usize), b: (usize, usize)) -> bool {
    match mode {
        Mode::Strict => a == b,
        Mode::Overlap => a.0 < b.1 && b.0 < a.1,
    }
}

/// `predict(문장)`의 결과를 정답과 비교한다. `kinds`에 든 종류만 센다.
pub fn evaluate(
    samples: &[Sample],
    predict: &mut dyn FnMut(&str) -> Vec<Match>,
    kinds: &[Kind],
    mode: Mode,
) -> BTreeMap<Kind, Score> {
    let mut by: BTreeMap<Kind, Score> = kinds.iter().map(|k| (*k, Score::default())).collect();
    for s in samples {
        let preds: Vec<&Match> = Vec::new();
        let _ = preds;
        let pm = predict(&s.text);
        for k in kinds {
            let sc = by.entry(*k).or_default();
            let p: Vec<(usize, usize)> = pm
                .iter()
                .filter(|m| m.kind == *k)
                .map(|m| (m.start, m.end))
                .collect();
            let g: Vec<(usize, usize)> = s
                .gold
                .iter()
                .filter(|g| g.0 == *k)
                .map(|g| (g.1, g.2))
                .collect();
            sc.n_pred += p.len();
            sc.n_gold += g.len();
            sc.tp_pred += p
                .iter()
                .filter(|x| g.iter().any(|y| hit(mode, **x, *y)))
                .count();
            sc.tp_gold += g
                .iter()
                .filter(|y| p.iter().any(|x| hit(mode, *x, **y)))
                .count();
        }
    }
    by
}

/// 종류 전체를 합친 점수.
pub fn total(by: &BTreeMap<Kind, Score>) -> Score {
    let mut t = Score::default();
    for s in by.values() {
        t.add(s);
    }
    t
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_markup_with_hangul_offsets() {
        let s = parse("# 주석\n\n안녕 [N:홍길동]님, [A:서울시 중구 세종대로 1]에서\n음성 문장");
        assert_eq!(s.len(), 2);
        assert_eq!(s[0].text, "안녕 홍길동님, 서울시 중구 세종대로 1에서");
        let chars: Vec<char> = s[0].text.chars().collect();
        let g = &s[0].gold;
        assert_eq!(chars[g[0].1..g[0].2].iter().collect::<String>(), "홍길동");
        assert_eq!(
            chars[g[1].1..g[1].2].iter().collect::<String>(),
            "서울시 중구 세종대로 1"
        );
        assert!(s[1].gold.is_empty());
    }

    #[test]
    fn score_modes() {
        let s = parse("[N:홍길동]이다");
        let mk = |a, b| Match {
            kind: Kind::Name,
            confidence: 1.0,
            start: a,
            end: b,
            text: String::new(),
        };
        let mut exact = |_: &str| vec![mk(0, 3)];
        let mut partial = |_: &str| vec![mk(0, 2)];
        let strict = evaluate(&s, &mut exact, &[Kind::Name], Mode::Strict);
        assert_eq!(total(&strict).f1(), 1.0);
        let strict = evaluate(&s, &mut partial, &[Kind::Name], Mode::Strict);
        assert_eq!(total(&strict).tp_gold, 0);
        let lenient = evaluate(&s, &mut partial, &[Kind::Name], Mode::Overlap);
        assert_eq!(total(&lenient).tp_gold, 1);
    }

    #[test]
    fn false_positive_lowers_precision() {
        let s = parse("아무 문장");
        let mut p = |_: &str| {
            vec![Match {
                kind: Kind::Name,
                confidence: 1.0,
                start: 0,
                end: 2,
                text: String::new(),
            }]
        };
        let by = evaluate(&s, &mut p, &[Kind::Name], Mode::Strict);
        assert_eq!(total(&by).precision(), 0.0);
    }
}
