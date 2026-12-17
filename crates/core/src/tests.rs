use super::*;
use crate::check::{arn_check_digit, rrn_check_digit};

fn kinds(text: &str) -> Vec<(Kind, String)> {
    detect(text, &Config::default())
        .into_iter()
        .map(|m| (m.kind, m.text))
        .collect()
}

fn has(text: &str, kind: Kind) -> bool {
    kinds(text).iter().any(|(k, _)| *k == kind)
}

/// 가짜 주민번호(검증 숫자 계산 포함). 실제 번호가 아니다.
fn fake_rrn(front: &str, gender: u32, serial5: &str, foreign: bool) -> String {
    let mut d: Vec<u32> = front.chars().filter_map(|c| c.to_digit(10)).collect();
    d.push(gender);
    d.extend(serial5.chars().filter_map(|c| c.to_digit(10)));
    let c = if foreign {
        arn_check_digit(&d)
    } else {
        rrn_check_digit(&d)
    };
    format!("{front}-{gender}{serial5}{}", c.unwrap())
}

#[test]
fn rrn_valid_and_separator_variants() {
    let r = fake_rrn("900101", 1, "23456", false);
    assert_eq!(r, "900101-1234568");
    assert_eq!(
        kinds(&format!("번호 {r} 입니다")),
        vec![(Kind::Rrn, r.clone())]
    );
    assert!(has("9001011234568", Kind::Rrn));
    assert!(has("900101 - 1234568", Kind::Rrn));
    assert!(has("900101-\n1234568", Kind::Rrn), "줄바꿈으로 쪼개진 번호");
    assert!(has("９００１０１－１２３４５６８", Kind::Rrn), "전각 숫자");
}

#[test]
fn rrn_bad_checksum_needs_context() {
    // 2020년 이후 발급 번호는 검증 숫자가 임의: 문맥 없으면 낮은 신뢰도(0.55), 문맥 있으면 0.85
    let ms = detect("900101-1234567", &Config::default());
    assert_eq!(ms.len(), 1);
    assert!(ms[0].confidence < 0.6);
    let ms = detect("주민등록번호: 900101-1234567", &Config::default());
    assert!(ms[0].confidence > 0.8);
    let strict = Config {
        min_confidence: 0.7,
        ..Config::default()
    };
    assert!(detect("900101-1234567", &strict).is_empty());
}

#[test]
fn rrn_rejects_invalid_dates_and_longer_numbers() {
    assert!(!has("901301-1234568", Kind::Rrn));
    assert!(
        !has("19001011234568", Kind::Rrn),
        "앞에 숫자가 붙은 더 긴 번호"
    );
    assert!(!has("90010112345680", Kind::Rrn));
}

#[test]
fn arn_foreign() {
    let r = fake_rrn("900101", 5, "12345", true);
    assert_eq!(kinds(&r), vec![(Kind::Arn, r)]);
}

#[test]
fn mobile_variants() {
    assert!(has("연락처 010-1234-5678", Kind::Mobile));
    assert!(has("01012345678", Kind::Mobile));
    assert!(has("010 1234 5678", Kind::Mobile));
    assert!(has("+82 10-1234-5678", Kind::Mobile));
    assert!(has("010-1234-\n5678", Kind::Mobile));
    assert!(has("０１０－１２３４－５６７８", Kind::Mobile));
    assert!(!has("0101234567890", Kind::Mobile), "14자리는 아님");
}

#[test]
fn landline() {
    assert!(has("전화 02-123-4567", Kind::Phone));
    assert!(has("031) 123-4567", Kind::Phone));
    assert!(has("(02)1234-5678", Kind::Phone));
    assert!(!has("2024.02.12", Kind::Phone));
}

#[test]
fn email_basic() {
    assert_eq!(
        kinds("문의: hong.gildong+x@example.co.kr 로"),
        vec![(Kind::Email, "hong.gildong+x@example.co.kr".to_string())]
    );
    assert!(has("ｔｅｓｔ＠ｅｘａｍｐｌｅ．ｃｏｍ", Kind::Email));
    assert!(!has("a@b", Kind::Email));
}

#[test]
fn card_luhn() {
    assert!(has("카드 4539-5787-6362-1486", Kind::Card));
    assert!(has("4539 5787 6362 1486", Kind::Card));
    assert!(has("4539578763621486", Kind::Card));
    assert!(!has("4539-5787-6362-1487", Kind::Card), "Luhn 실패");
}

#[test]
fn account_needs_context() {
    assert!(has("국민은행 계좌번호 123456-01-234567", Kind::Account));
    assert!(has("입금 계좌 1002-123-456789", Kind::Account));
    assert!(
        !has("주문번호 123456-01-234567", Kind::Account),
        "문맥 없음"
    );
}

#[test]
fn brn_checksum() {
    let mut d: Vec<u32> = "123456789".chars().filter_map(|c| c.to_digit(10)).collect();
    let w = [1, 3, 7, 1, 3, 7, 1, 3, 5];
    let s: u32 = d.iter().zip(w).map(|(a, w)| a * w).sum::<u32>() + 9 * 5 / 10;
    d.push((10 - s % 10) % 10);
    let n: String = d.iter().map(|x| x.to_string()).collect();
    let good = format!("{}-{}-{}", &n[..3], &n[3..5], &n[5..]);
    assert!(has(&format!("사업자등록번호 {good}"), Kind::Brn));
    let bad = format!("{}-{}-{}", &n[..3], &n[3..5], "00000");
    assert!(!has(&bad, Kind::Brn));
}

#[test]
fn passport_needs_context() {
    assert!(has("여권번호 M12345678", Kind::Passport));
    assert!(has("passport: M123A4567", Kind::Passport));
    assert!(!has("모델 M12345678", Kind::Passport));
}

#[test]
fn driver_license_and_health_and_vehicle() {
    assert!(has("운전면허 11-22-123456-78", Kind::License));
    assert!(!has("99-22-123456-78", Kind::License), "없는 지역 코드");
    assert!(has("건강보험증 번호 1-2345678901", Kind::Health));
    assert!(!has("번호 1-2345678901", Kind::Health));
    assert!(has("차량번호 123가 4567", Kind::Vehicle));
    assert!(has("12나3456", Kind::Vehicle));
    assert!(!has("101호 1234", Kind::Vehicle));
}

#[test]
fn ip_addresses() {
    assert!(has("접속 IP 203.0.113.45", Kind::Ip));
    assert!(!has("버전 1.2.3.456", Kind::Ip));
    assert!(!has("127.0.0.1", Kind::Ip));
    assert!(has("2001:db8::1234", Kind::Ip));
    assert!(!has("회의 12:30:45 시작", Kind::Ip));
}

#[test]
fn birthdate_forms() {
    assert!(has("생년월일: 1990년 1월 5일", Kind::Birthdate));
    assert!(has("생일 1990-01-05", Kind::Birthdate));
    assert!(has("90년 1월 5일생", Kind::Birthdate));
    assert!(
        !has("계약일 2024.12.17", Kind::Birthdate),
        "문맥 없으면 낮은 신뢰도"
    );
    assert!(!has("생일 1990-02-30", Kind::Birthdate), "없는 날짜");
}

#[test]
fn name_rules() {
    assert_eq!(kinds("성명: 홍길동"), vec![(Kind::Name, "홍길동".into())]);
    assert!(has("예금주 김철수 계좌", Kind::Name));
    assert!(has("이영희 님께 안내드립니다", Kind::Name));
    assert!(!has("고객님께 안내드립니다", Kind::Name));
    assert!(!has("담당자 연락처 안내", Kind::Name));
}

#[test]
fn address_rules() {
    assert!(has(
        "주소: 서울특별시 강남구 테헤란로 152 강남파이낸스센터",
        Kind::Address
    ));
    assert!(has(
        "경기도 성남시 분당구 판교역로 235, 101동 1203호",
        Kind::Address
    ));
    assert!(has("부산광역시 해운대구 우동 1408-2", Kind::Address));
    assert!(has("강남구 테헤란로 152", Kind::Address));
    assert!(!has("서울은 대한민국의 수도입니다", Kind::Address));
}

#[test]
fn offsets_are_char_based_with_hangul() {
    let t = "가나다 010-1234-5678 끝";
    let ms = detect(t, &Config::default());
    assert_eq!(ms.len(), 1);
    let chars: Vec<char> = t.chars().collect();
    assert_eq!(
        chars[ms[0].start..ms[0].end].iter().collect::<String>(),
        "010-1234-5678"
    );
}

#[test]
fn overlap_prefers_higher_confidence() {
    // 카드(0.97)가 계좌 후보보다 우선
    let ms = detect("계좌 4539-5787-6362-1486", &Config::default());
    assert_eq!(ms.len(), 1);
    assert_eq!(ms[0].kind, Kind::Card);
}

#[test]
fn kinds_toggle_and_whitelist() {
    let mut cfg = Config::default();
    cfg.enabled.remove(&Kind::Mobile);
    assert!(detect("010-1234-5678", &cfg).is_empty());
    let cfg = Config {
        whitelist: vec!["010 1234 5678".into()],
        ..Config::default()
    };
    assert!(detect("대표번호 010-1234-5678", &cfg).is_empty());
}

#[test]
fn kind_parse_roundtrip() {
    for k in Kind::ALL {
        assert_eq!(k.key().parse::<Kind>().unwrap(), k);
    }
    assert!("없는종류".parse::<Kind>().is_err());
}
