//! 꼬리가림 코어: 텍스트에서 한국 개인정보를 규칙·체크섬으로 감지한다. PDF와 무관한 순수 로직.
//!
//! 오프셋은 모두 **글자(char) 단위**다. 입력의 전각 숫자·기호는 1:1로 정규화해 검사하므로
//! 정규화 전후 오프셋이 같다.

pub mod check;
mod rules;

use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::str::FromStr;

/// 개인정보 종류.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Rrn,
    Arn,
    Mobile,
    Phone,
    Email,
    Card,
    Account,
    Brn,
    Passport,
    License,
    Health,
    Vehicle,
    Ip,
    Birthdate,
    Name,
    Address,
    Org,
}

impl Kind {
    pub const ALL: [Kind; 17] = [
        Kind::Rrn,
        Kind::Arn,
        Kind::Mobile,
        Kind::Phone,
        Kind::Email,
        Kind::Card,
        Kind::Account,
        Kind::Brn,
        Kind::Passport,
        Kind::License,
        Kind::Health,
        Kind::Vehicle,
        Kind::Ip,
        Kind::Birthdate,
        Kind::Name,
        Kind::Address,
        Kind::Org,
    ];

    /// 명령행·설정에서 쓰는 짧은 이름.
    pub fn key(self) -> &'static str {
        match self {
            Kind::Rrn => "rrn",
            Kind::Arn => "arn",
            Kind::Mobile => "mobile",
            Kind::Phone => "phone",
            Kind::Email => "email",
            Kind::Card => "card",
            Kind::Account => "account",
            Kind::Brn => "brn",
            Kind::Passport => "passport",
            Kind::License => "license",
            Kind::Health => "health",
            Kind::Vehicle => "vehicle",
            Kind::Ip => "ip",
            Kind::Birthdate => "birthdate",
            Kind::Name => "name",
            Kind::Address => "address",
            Kind::Org => "org",
        }
    }

    /// 사람이 읽는 한국어 이름.
    pub fn label_ko(self) -> &'static str {
        match self {
            Kind::Rrn => "주민등록번호",
            Kind::Arn => "외국인등록번호",
            Kind::Mobile => "휴대전화",
            Kind::Phone => "전화번호",
            Kind::Email => "이메일",
            Kind::Card => "카드번호",
            Kind::Account => "계좌번호",
            Kind::Brn => "사업자등록번호",
            Kind::Passport => "여권번호",
            Kind::License => "운전면허번호",
            Kind::Health => "건강보험번호",
            Kind::Vehicle => "차량번호",
            Kind::Ip => "IP 주소",
            Kind::Birthdate => "생년월일",
            Kind::Name => "이름",
            Kind::Address => "주소",
            Kind::Org => "기관명",
        }
    }
}

impl FromStr for Kind {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, String> {
        Kind::ALL.into_iter().find(|k| k.key() == s).ok_or_else(|| {
            let all: Vec<_> = Kind::ALL.iter().map(|k| k.key()).collect();
            format!("알 수 없는 종류 '{s}'. 가능: {}", all.join(", "))
        })
    }
}

/// 감지 결과 하나. `start..end`는 글자 단위 반열린 구간.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Match {
    pub kind: Kind,
    pub confidence: f32,
    pub start: usize,
    pub end: usize,
    pub text: String,
}

/// 감지 설정.
#[derive(Debug, Clone)]
pub struct Config {
    pub enabled: BTreeSet<Kind>,
    pub min_confidence: f32,
    /// 이 값과 (숫자·글자만 비교해) 같은 탐지는 버린다.
    pub whitelist: Vec<String>,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            enabled: Kind::ALL.into_iter().collect(),
            min_confidence: 0.5,
            whitelist: Vec::new(),
        }
    }
}

/// 전각 문자 등을 같은 개수의 ASCII로 바꾼다(1글자→1글자).
pub fn normalize_char(c: char) -> char {
    match c {
        // 한글 프로그램 등이 만든 PDF는 공백 자리에 NUL·SOH 같은 제어 문자를 넣는다
        c if c.is_control() && !matches!(c, '\n' | '\r' | '\t') => ' ',
        '０'..='９' | 'Ａ'..='Ｚ' | 'ａ'..='ｚ' => {
            char::from_u32(c as u32 - 0xFF01 + 0x21).unwrap_or(c)
        }
        '＠' => '@',
        '．' => '.',
        '：' => ':',
        '（' => '(',
        '）' => ')',
        '‐' | '‑' | '‒' | '–' | '—' | '―' | '−' | '－' => '-',
        '\u{00A0}' | '\u{3000}' => ' ',
        _ => c,
    }
}

/// 규칙 감지 전체 실행. 겹치면 신뢰도 높은 것(같으면 긴 것)을 남긴다.
pub fn detect(text: &str, cfg: &Config) -> Vec<Match> {
    let mut all = rules::run(text, cfg);
    all.retain(|m| cfg.enabled.contains(&m.kind) && m.confidence >= cfg.min_confidence);
    let mut out = resolve_overlaps(all);
    out.retain(|m| !is_whitelisted(&m.text, &cfg.whitelist));
    out
}

/// 겹침 해소: 신뢰도 내림차순(동률이면 긴 것)으로 채택하고 시작 위치순으로 반환.
pub fn resolve_overlaps(mut all: Vec<Match>) -> Vec<Match> {
    all.sort_by(|a, b| {
        b.confidence
            .total_cmp(&a.confidence)
            .then((b.end - b.start).cmp(&(a.end - a.start)))
            .then(a.start.cmp(&b.start))
    });
    let mut kept: Vec<Match> = Vec::new();
    for m in all {
        if kept.iter().all(|k| m.end <= k.start || m.start >= k.end) {
            kept.push(m);
        }
    }
    kept.sort_by_key(|m| (m.start, m.end));
    kept
}

/// 화면·로그 출력용 마스킹: 앞 2글자만 남기고 나머지는 `*`. 3글자 이하는 모두 `*`.
pub fn mask_text(s: &str) -> String {
    let n = s.chars().count();
    let keep = if n <= 3 { 0 } else { 2 };
    s.chars()
        .enumerate()
        .map(|(i, c)| match c {
            '\n' | '\r' | '\t' => ' ',
            c if i < keep || c == ' ' => c,
            _ => '*',
        })
        .collect()
}

fn squash(s: &str) -> String {
    s.chars()
        .map(normalize_char)
        .filter(|c| c.is_alphanumeric() || *c == '@')
        .flat_map(char::to_lowercase)
        .collect()
}

/// 화이트리스트에 있는 값인가(구분 기호·공백·대소문자 무시).
pub fn is_whitelisted(text: &str, whitelist: &[String]) -> bool {
    let t = squash(text);
    whitelist.iter().any(|w| !w.is_empty() && squash(w) == t)
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod mask_tests {
    #[test]
    fn mask() {
        assert_eq!(super::mask_text("900101-1234568"), "90************");
        assert_eq!(super::mask_text("홍길동"), "***");
    }
}
