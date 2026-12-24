//! 종류별 감지 규칙. 정규식으로 후보를 찾고 체크섬·문맥으로 신뢰도를 매긴다.

use crate::check::{self, RrnVerdict};
use crate::{normalize_char, Config, Kind, Match};
use regex::{Captures, Regex};
use std::net::Ipv6Addr;
use std::str::FromStr;
use std::sync::LazyLock;

#[allow(clippy::expect_used)] // 정적 패턴이며 모든 규칙을 단위 테스트가 실행한다
fn re(p: &str) -> Regex {
    Regex::new(p).expect("정적 정규식")
}

/// 정규화된 텍스트와 글자↔바이트 대응표.
struct Prep {
    orig: Vec<char>,
    chars: Vec<char>,
    s: String,
    b2c: Vec<usize>,
}

impl Prep {
    fn new(text: &str) -> Prep {
        let orig: Vec<char> = text.chars().collect();
        let chars: Vec<char> = orig.iter().map(|&c| normalize_char(c)).collect();
        let s: String = chars.iter().collect();
        let mut b2c = Vec::with_capacity(s.len() + 1);
        for (i, c) in chars.iter().enumerate() {
            b2c.extend(std::iter::repeat_n(i, c.len_utf8()));
        }
        b2c.push(chars.len());
        Prep {
            orig,
            chars,
            s,
            b2c,
        }
    }

    fn digit_at(&self, i: usize) -> bool {
        self.chars.get(i).is_some_and(|c| c.is_ascii_digit())
    }

    /// 앞쪽이 숫자(또는 숫자 뒤의 하이픈/점)로 이어져 더 긴 번호의 일부인가.
    fn digit_before(&self, i: usize) -> bool {
        if i >= 1 && self.digit_at(i - 1) {
            return true;
        }
        i >= 2 && matches!(self.chars[i - 1], '-' | '.') && self.digit_at(i - 2)
    }

    fn digit_after(&self, j: usize) -> bool {
        if self.digit_at(j) {
            return true;
        }
        matches!(self.chars.get(j), Some('-')) && self.digit_at(j + 1)
    }

    fn alnum_before(&self, i: usize) -> bool {
        i >= 1 && self.chars[i - 1].is_ascii_alphanumeric()
    }

    fn alnum_after(&self, j: usize) -> bool {
        self.chars.get(j).is_some_and(|c| c.is_ascii_alphanumeric())
    }

    fn slice(&self, i: usize, j: usize) -> String {
        self.chars[i..j].iter().collect::<String>().to_lowercase()
    }

    fn before(&self, i: usize, w: usize) -> String {
        self.slice(i.saturating_sub(w), i)
    }

    fn after(&self, j: usize, w: usize) -> String {
        self.slice(j, (j + w).min(self.chars.len()))
    }

    fn digits(&self, i: usize, j: usize) -> Vec<u32> {
        self.chars[i..j]
            .iter()
            .filter_map(|c| c.to_digit(10))
            .collect()
    }

    fn has_sep(&self, i: usize, j: usize) -> bool {
        self.chars[i..j].iter().any(|c| !c.is_ascii_digit())
    }
}

fn has_any(s: &str, kws: &[&str]) -> bool {
    kws.iter().any(|k| s.contains(k))
}

/// 후보를 훑는다. `f`가 (종류, 신뢰도)를 돌려주면 채택. 캡처 그룹 `g`가 있으면 그 범위만 쓴다.
fn scan(
    p: &Prep,
    re: &Regex,
    out: &mut Vec<Match>,
    f: impl Fn(&Prep, &Captures, usize, usize) -> Option<(Kind, f32)>,
) {
    let mut pos = 0;
    while pos <= p.s.len() {
        let Some(c) = re.captures_at(&p.s, pos) else {
            break;
        };
        let whole = c.get(0);
        let Some(whole) = whole else { break };
        let m = c.name("g").unwrap_or(whole);
        let (mut i, mut j) = (p.b2c[m.start()], p.b2c[m.end()]);
        while i < j && p.chars[i].is_whitespace() {
            i += 1;
        }
        while j > i && p.chars[j - 1].is_whitespace() {
            j -= 1;
        }
        let hit = if i < j { f(p, &c, i, j) } else { None };
        if let Some((kind, confidence)) = hit {
            out.push(Match {
                kind,
                confidence,
                start: i,
                end: j,
                text: p.orig[i..j].iter().collect(),
            });
            pos = whole.end().max(pos + 1);
        } else {
            let step = p.s[whole.start()..]
                .chars()
                .next()
                .map_or(1, char::len_utf8);
            pos = whole.start() + step;
        }
    }
}

pub fn run(text: &str, cfg: &Config) -> Vec<Match> {
    let p = Prep::new(text);
    let mut out = Vec::new();
    let on = |k: Kind| cfg.enabled.contains(&k);
    if on(Kind::Rrn) || on(Kind::Arn) {
        rrn(&p, &mut out);
    }
    if on(Kind::Mobile) {
        mobile(&p, &mut out);
    }
    if on(Kind::Phone) {
        phone(&p, &mut out);
    }
    if on(Kind::Email) {
        email(&p, &mut out);
    }
    if on(Kind::Card) {
        card(&p, &mut out);
    }
    if on(Kind::Account) {
        account(&p, &mut out);
    }
    if on(Kind::Brn) {
        brn(&p, &mut out);
    }
    if on(Kind::Passport) {
        passport(&p, &mut out);
    }
    if on(Kind::License) {
        license(&p, &mut out);
    }
    if on(Kind::Health) {
        health(&p, &mut out);
    }
    if on(Kind::Vehicle) {
        vehicle(&p, &mut out);
    }
    if on(Kind::Ip) {
        ip(&p, &mut out);
    }
    if on(Kind::Birthdate) {
        birthdate(&p, &mut out);
    }
    if on(Kind::Name) {
        name(&p, &mut out);
    }
    if on(Kind::Address) {
        address(&p, &mut out);
    }
    out
}

fn rrn(p: &Prep, out: &mut Vec<Match>) {
    static R: LazyLock<Regex> = LazyLock::new(|| re(r"\d{6}[ \t\r\n\-]{0,3}\d{7}"));
    scan(p, &R, out, |p, _, i, j| {
        if p.digit_before(i) || p.digit_after(j) {
            return None;
        }
        let near = p.before(i, 12);
        let ctx = has_any(&near, &["주민", "등록번호", "외국인"]);
        match check::check_rrn(&p.digits(i, j)) {
            RrnVerdict::Valid { foreign } => Some((kind_of(foreign), 0.97)),
            // 2020-10 이후 발급분은 검증 숫자가 임의라 정상 번호도 여기에 온다.
            RrnVerdict::DateOnly { foreign } => {
                Some((kind_of(foreign), if ctx { 0.85 } else { 0.55 }))
            }
            RrnVerdict::Invalid => None,
        }
    });
}

fn kind_of(foreign: bool) -> Kind {
    if foreign {
        Kind::Arn
    } else {
        Kind::Rrn
    }
}

fn mobile(p: &Prep, out: &mut Vec<Match>) {
    static R: LazyLock<Regex> = LazyLock::new(|| {
        re(
            r"(?:(?:\+|00)82[ \-]?\(?0?\)?[ \-]?1[016789]|01[016789])[ \t\r\n\-.]{0,2}\d{3,4}[ \t\r\n\-.]{0,2}\d{4}",
        )
    });
    scan(p, &R, out, |p, _, i, j| {
        let n = p.digits(i, j).len();
        if p.digit_before(i) || p.digit_after(j) || !(10..=13).contains(&n) {
            return None;
        }
        Some((Kind::Mobile, if p.has_sep(i, j) { 0.92 } else { 0.85 }))
    });
}

fn phone(p: &Prep, out: &mut Vec<Match>) {
    static R: LazyLock<Regex> = LazyLock::new(|| {
        re(r"\(?0(?:2|[3-6][1-5]|70)\)?[ \t\r\n\-.)]{0,2}\d{3,4}[ \t\r\n\-.]{0,2}\d{4}")
    });
    scan(p, &R, out, |p, _, i, j| {
        let n = p.digits(i, j).len();
        if p.digit_before(i) || p.digit_after(j) || !(9..=11).contains(&n) {
            return None;
        }
        let ctx = has_any(
            &p.before(i, 12),
            &["전화", "tel", "연락", "팩스", "fax", "☎"],
        );
        let base = if p.has_sep(i, j) { 0.85 } else { 0.55 };
        Some((Kind::Phone, if ctx { base + 0.07 } else { base }))
    });
}

fn email(p: &Prep, out: &mut Vec<Match>) {
    static R: LazyLock<Regex> = LazyLock::new(|| {
        re(r"[A-Za-z0-9._%+\-]+@[A-Za-z0-9\-]+(?:\.[A-Za-z0-9\-]+)*\.[A-Za-z]{2,}")
    });
    // 표의 좁은 칸에서 두 줄로 나뉜 주소: `아이디⏎@도메인`, `아이디@도메인.a⏎c.kr`, `아이디@도메인⏎.ac.kr`
    static WRAP: LazyLock<Regex> = LazyLock::new(|| {
        re(
            r"[A-Za-z0-9._%+\-]+ ?\n?@ ?[A-Za-z0-9\-]+(?:\.[A-Za-z0-9\-]+)*(?:\.[A-Za-z]?\n[A-Za-z]{1,3}(?:\.[A-Za-z]{2,3})?|\n\.[A-Za-z]{2,}(?:\.[A-Za-z]{2,3})?|\.[A-Za-z]{2,})",
        )
    });
    scan(p, &R, out, |_, _, _, _| Some((Kind::Email, 0.95)));
    scan(p, &WRAP, out, |p, c, i, j| {
        let t = c.get(0).map_or("", |m| m.as_str());
        (t.contains('\n') && !p.alnum_before(i) && !p.alnum_after(j)).then_some((Kind::Email, 0.96))
    });
}

fn card(p: &Prep, out: &mut Vec<Match>) {
    static R16: LazyLock<Regex> = LazyLock::new(|| re(r"\d{4}(?:[ \-]{0,2}\d{4}){3}"));
    static R15: LazyLock<Regex> = LazyLock::new(|| re(r"\d{4}[ \-]{0,2}\d{6}[ \-]{0,2}\d{5}"));
    let f = |p: &Prep, _: &Captures, i: usize, j: usize| {
        let d = p.digits(i, j);
        if p.digit_before(i) || p.digit_after(j) || !check::luhn(&d) || !matches!(d[0], 3..=6 | 9) {
            return None;
        }
        let base = if p.has_sep(i, j) { 0.92 } else { 0.75 };
        let ctx = has_any(&p.before(i, 12), &["카드", "card"]);
        Some((Kind::Card, if ctx { base + 0.05 } else { base }))
    };
    scan(p, &R16, out, f);
    scan(p, &R15, out, f);
}

const BANKS: [&str; 20] = [
    "은행",
    "뱅크",
    "농협",
    "국민",
    "신한",
    "우리",
    "하나",
    "기업",
    "새마을",
    "우체국",
    "수협",
    "신협",
    "제일",
    "씨티",
    "ibk",
    "kb",
    "토스",
    "카카오",
    "케이",
    "부산",
];

fn account(p: &Prep, out: &mut Vec<Match>) {
    static R: LazyLock<Regex> = LazyLock::new(|| re(r"\d{2,6}(?:[ \-]\d{2,8}){1,3}|\d{10,14}"));
    scan(p, &R, out, |p, _, i, j| {
        let n = p.digits(i, j).len();
        if p.digit_before(i) || p.digit_after(j) || !(10..=16).contains(&n) {
            return None;
        }
        let near = p.before(i, 25);
        let strong = has_any(&near, &["계좌", "예금주", "입금", "송금", "이체", "통장"]);
        let bank = has_any(&near, &BANKS);
        if !strong && !bank {
            return None;
        }
        if !p.has_sep(i, j) && !strong {
            return None;
        }
        Some((Kind::Account, if strong { 0.8 } else { 0.7 }))
    });
}

fn brn(p: &Prep, out: &mut Vec<Match>) {
    static R: LazyLock<Regex> = LazyLock::new(|| re(r"\d{3}[ \-]{0,2}\d{2}[ \-]{0,2}\d{5}"));
    scan(p, &R, out, |p, _, i, j| {
        if p.digit_before(i) || p.digit_after(j) {
            return None;
        }
        let ctx = has_any(&p.before(i, 14), &["사업자", "등록번호"]);
        if !p.has_sep(i, j) && !ctx {
            return None;
        }
        if check::check_brn(&p.digits(i, j)) {
            Some((Kind::Brn, 0.9))
        } else if ctx {
            Some((Kind::Brn, 0.55))
        } else {
            None
        }
    });
}

fn passport(p: &Prep, out: &mut Vec<Match>) {
    static R: LazyLock<Regex> = LazyLock::new(|| re(r"[MSROD]\d{8}|[MSROD]\d{3}[A-Z]\d{4}"));
    scan(p, &R, out, |p, _, i, j| {
        if p.alnum_before(i) || p.alnum_after(j) {
            return None;
        }
        let ctx = has_any(&p.before(i, 20), &["여권", "passport"])
            || has_any(&p.after(j, 10), &["여권", "passport"]);
        Some((Kind::Passport, if ctx { 0.9 } else { 0.4 }))
    });
}

fn license(p: &Prep, out: &mut Vec<Match>) {
    static R: LazyLock<Regex> = LazyLock::new(|| re(r"\d{2}[ \-]\d{2}[ \-]\d{6}[ \-]\d{2}"));
    scan(p, &R, out, |p, _, i, j| {
        if p.digit_before(i) || p.digit_after(j) {
            return None;
        }
        let d = p.digits(i, j);
        if !check::valid_license_region(d[0] * 10 + d[1]) {
            return None;
        }
        let ctx = has_any(&p.before(i, 14), &["운전", "면허"]);
        Some((Kind::License, if ctx { 0.95 } else { 0.88 }))
    });
}

fn health(p: &Prep, out: &mut Vec<Match>) {
    static R: LazyLock<Regex> = LazyLock::new(|| re(r"\d(?:[ \-]?\d){9,10}"));
    scan(p, &R, out, |p, _, i, j| {
        let n = p.digits(i, j).len();
        if p.digit_before(i) || p.digit_after(j) || !(10..=11).contains(&n) {
            return None;
        }
        has_any(
            &p.before(i, 20),
            &["건강보험", "보험증", "증번호", "보험번호", "장기요양"],
        )
        .then_some((Kind::Health, 0.75))
    });
}

fn vehicle(p: &Prep, out: &mut Vec<Match>) {
    // 영업용·렌터카(하·허·호·배)는 '101호 1234' 같은 문장과 혼동돼 제외한다.
    static R: LazyLock<Regex> = LazyLock::new(|| {
        re(
            r"\d{2,3}[가나다라마거너더러머버서어저고노도로모보소오조구누두루무부수우주아바사자] ?\d{4}",
        )
    });
    scan(p, &R, out, |p, _, i, j| {
        if p.digit_before(i) || p.digit_after(j) {
            return None;
        }
        let ctx = has_any(&p.before(i, 12), &["차량", "번호판", "차번호", "자동차"]);
        Some((Kind::Vehicle, if ctx { 0.9 } else { 0.75 }))
    });
}

fn ip(p: &Prep, out: &mut Vec<Match>) {
    static V4: LazyLock<Regex> = LazyLock::new(|| re(r"\d{1,3}(?:\.\d{1,3}){3}"));
    static V6: LazyLock<Regex> = LazyLock::new(|| re(r"[0-9A-Fa-f:]{6,39}"));
    scan(p, &V4, out, |p, c, i, j| {
        if p.digit_before(i) || p.digit_after(j) || matches!(p.chars.get(j), Some('.')) {
            return None;
        }
        let t = c.get(0).map_or("", |m| m.as_str());
        let oct: Vec<&str> = t.split('.').collect();
        let ok = oct.iter().all(|o| {
            o.parse::<u32>().is_ok_and(|v| v <= 255) && (o.len() == 1 || !o.starts_with('0'))
        });
        if !ok || matches!(t, "0.0.0.0" | "127.0.0.1" | "255.255.255.255") {
            return None;
        }
        let ctx = has_any(&p.before(i, 12), &["ip", "아이피", "접속", "서버"]);
        // "5.6.1.1 취업 관련 정보" 같은 장·절 번호
        if !ctx && oct.iter().all(|o| o.len() == 1) {
            return None;
        }
        Some((Kind::Ip, if ctx { 0.9 } else { 0.6 }))
    });
    scan(p, &V6, out, |p, c, i, j| {
        let t = c.get(0).map_or("", |m| m.as_str());
        let colons = t.matches(':').count();
        if p.alnum_before(i) || p.alnum_after(j) || matches!(p.chars.get(j), Some(':')) {
            return None;
        }
        if !(t.contains("::") || colons == 7) {
            return None;
        }
        let a = Ipv6Addr::from_str(t).ok()?;
        (!a.is_loopback() && !a.is_unspecified()).then_some((Kind::Ip, 0.8))
    });
}

fn birthdate(p: &Prep, out: &mut Vec<Match>) {
    static FULL: LazyLock<Regex> = LazyLock::new(|| {
        re(r"(?P<y>(?:19|20)\d{2}) ?[년.\-/] ?(?P<m>\d{1,2}) ?[월.\-/] ?(?P<d>\d{1,2}) ?일?")
    });
    static SHORT: LazyLock<Regex> =
        LazyLock::new(|| re(r"\d{2} ?년 ?(?P<m>\d{1,2}) ?월 ?(?P<d>\d{1,2}) ?일 ?생"));
    scan(p, &FULL, out, |p, c, i, j| {
        if p.digit_before(i) || p.digit_after(j) {
            return None;
        }
        let g = |n: &str| c.name(n).and_then(|m| m.as_str().parse::<u32>().ok());
        if !check::valid_date(g("y")?, g("m")?, g("d")?) {
            return None;
        }
        let ctx = has_any(
            &p.before(i, 12),
            &["생년월일", "생일", "출생", "dob", "birth", "생 :", "생:"],
        );
        Some((Kind::Birthdate, if ctx { 0.9 } else { 0.4 }))
    });
    scan(p, &SHORT, out, |p, c, i, j| {
        if p.digit_before(i) {
            return None;
        }
        let g = |n: &str| c.name(n).and_then(|m| m.as_str().parse::<u32>().ok());
        ((1..=12).contains(&g("m")?) && (1..=31).contains(&g("d")?) && j > i)
            .then_some((Kind::Birthdate, 0.85))
    });
}

const SURNAMES: &str = "김이박최정강조윤장임한오서신권황안송류유홍전고문양손배백허남심노하곽성차주우구민나진지엄채원천방공현함변염여추도소석선설마길연위표명기반왕금옥육인맹제모탁국어은편용";
const COMPOUND: [&str; 8] = [
    "남궁", "황보", "제갈", "선우", "독고", "사공", "서문", "동방",
];
const NAME_STOP: [&str; 29] = [
    "연락처",
    "연락",
    "전화",
    "전화번호",
    "주소",
    "이메일",
    "직책",
    "부서",
    "서명",
    "날짜",
    "확인",
    "동의",
    "성별",
    "생년월일",
    "소속",
    "이상",
    "기타",
    "없음",
    "해당",
    "해당없음",
    "고객",
    "회원",
    "주민등록번호",
    "미정",
    "국가",
    "기간",
    "정부",
    "어머",
    "하나",
];

/// 이름 뒤에 붙는 직함(긴 것부터). 이것만으로는 이름이 아니다("소장님", "연교수").
const TITLES: [&str; 22] = [
    "부교수",
    "조교수",
    "교수",
    "선생",
    "소장",
    "이사장",
    "사장",
    "대표",
    "이사",
    "부장",
    "차장",
    "과장",
    "팀장",
    "실장",
    "원장",
    "학장",
    "총장",
    "회장",
    "박사",
    "기사",
    "작가",
    "강사",
];

/// 성씨로 시작하는 2~4글자 한글인가.
fn plausible_name(s: &str) -> bool {
    let cs: Vec<char> = s.chars().collect();
    if !(2..=4).contains(&cs.len())
        || NAME_STOP.contains(&s)
        || TITLES
            .iter()
            .any(|t| s.ends_with(t) && cs.len() <= t.chars().count() + 1)
    {
        return false;
    }
    if cs.len() >= 3 && COMPOUND.iter().any(|c| s.starts_with(c)) {
        return true;
    }
    cs.len() <= 3 && SURNAMES.contains(cs[0])
}

fn name(p: &Prep, out: &mut Vec<Match>) {
    static LABEL: LazyLock<Regex> = LazyLock::new(|| {
        re(
            r"(?:성 ?명|성 ?함|이 ?름|예금주|대표자|신청인|작성자|담당자|수신인|환자명|보호자|세대주|임차인|임대인|계약자|피보험자|고객명|학생명)[ \t]*[:：]?[ \t]*(?P<g>[가-힣]{2,4})",
        )
    });
    static HONOR: LazyLock<Regex> = LazyLock::new(|| {
        re(&format!(
            r"(?P<g>[가-힣]{{2,4}}) ?(?P<t>(?:{})?님|씨|귀하)",
            TITLES.join("|")
        ))
    });
    let hangul_after =
        |p: &Prep, j: usize| p.chars.get(j).is_some_and(|c| ('가'..='힣').contains(c));
    scan(p, &LABEL, out, |p, _, i, j| {
        let t: String = p.chars[i..j].iter().collect();
        (!hangul_after(p, j) && plausible_name(&t)).then_some((Kind::Name, 0.85))
    });
    scan(p, &HONOR, out, |p, c, i, j| {
        let t: String = p.chars[i..j].iter().collect();
        // "이앤씨", "정예씨출판사"처럼 낱말 속의 '씨'는 호칭이 아니다: 뒤가 글자면 조사만 인정
        if c.name("t").is_some_and(|m| m.as_str() == "씨") {
            let end = c.get(0).map_or(j, |m| p.b2c[m.end()]);
            let next = p.chars.get(end).copied().unwrap_or(' ');
            let josa = "가는은이를을의와과도께에로만나랑야".contains(next)
                && p.chars.get(end + 1) != Some(&'이');
            if t.ends_with("이앤") || (('가'..='힣').contains(&next) && !josa) {
                return None;
            }
        }
        plausible_name(&t).then_some((Kind::Name, 0.7))
    });
}

fn address(p: &Prep, out: &mut Vec<Match>) {
    const PROV: &str = "(?:서울특별시|서울시|서울|부산광역시|부산|대구광역시|대구|인천광역시|인천|광주광역시|광주|대전광역시|대전|울산광역시|울산|세종특별자치시|세종시|세종|경기도|경기|강원특별자치도|강원도|강원|충청북도|충북|충청남도|충남|전북특별자치도|전라북도|전북|전라남도|전남|경상북도|경북|경상남도|경남|제주특별자치도|제주도|제주)";
    const STREET: &str =
        r"[가-힣0-9]{1,12}(?:로|길)(?:\d{1,3}(?:번|안)길)?[ \n]?\d{1,4}(?:-\d{1,4})?(?:번지)?";
    const TAIL: &str = r"(?: ?\([가-힣0-9, ]{1,15}\))?(?: ?[가-힣A-Za-z0-9]{1,12}(?:아파트|빌라|타워|빌딩|오피스텔|맨션))?(?:[ ,] ?[A-Za-z]?\d{0,4}동)?(?:[ ,\n]{1,3}(?:지하 ?)?\d{1,3}층)?(?:[ ,]? ?\d{1,4}호)?";
    static FULL: LazyLock<Regex> = LazyLock::new(|| {
        re(&format!(
            r"{PROV} ?(?:[가-힣]{{1,6}}[시군구] ?){{1,2}}(?:{STREET}|[가-힣0-9]{{1,8}}(?:동|읍|면|리|가) ?(?:산 ?)?\d{{1,4}}(?:-\d{{1,4}}|가(?: ?\d{{1,4}}(?:-\d{{1,4}})?)?)?(?:번지)?){TAIL}"
        ))
    });
    static SHORT: LazyLock<Regex> =
        LazyLock::new(|| re(&format!(r"[가-힣]{{1,6}}[시군구] ?{STREET}{TAIL}")));
    scan(p, &FULL, out, |_, _, _, _| Some((Kind::Address, 0.8)));
    scan(p, &SHORT, out, |_, _, _, _| Some((Kind::Address, 0.55)));
}
