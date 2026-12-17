//! 체크섬·날짜 검증. PDF와 무관한 순수 함수 모음.

/// 윤년 여부.
fn is_leap(y: u32) -> bool {
    (y.is_multiple_of(4) && !y.is_multiple_of(100)) || y.is_multiple_of(400)
}

/// 실존하는 날짜인가.
pub fn valid_date(y: u32, m: u32, d: u32) -> bool {
    let dim = match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if is_leap(y) => 29,
        2 => 28,
        _ => return false,
    };
    (1..=dim).contains(&d)
}

/// 주민등록번호 앞 12자리의 검증 숫자(내국인 규칙).
pub fn rrn_check_digit(d12: &[u32]) -> Option<u32> {
    if d12.len() != 12 {
        return None;
    }
    const W: [u32; 12] = [2, 3, 4, 5, 6, 7, 8, 9, 2, 3, 4, 5];
    let s: u32 = d12.iter().zip(W).map(|(a, w)| a * w).sum();
    Some((11 - s % 11) % 10)
}

/// 외국인등록번호의 검증 숫자: 내국인 값에 2를 더해 mod 10.
pub fn arn_check_digit(d12: &[u32]) -> Option<u32> {
    rrn_check_digit(d12).map(|c| (c + 2) % 10)
}

/// 13자리 주민/외국인등록번호의 종류 판정 결과.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum RrnVerdict {
    /// 날짜·검증 숫자 모두 맞음.
    Valid {
        foreign: bool,
    },
    /// 날짜는 맞으나 검증 숫자 불일치. 2020-10 이후 발급분은 임의 번호라 정상일 수 있음.
    DateOnly {
        foreign: bool,
    },
    Invalid,
}

pub fn check_rrn(d: &[u32]) -> RrnVerdict {
    if d.len() != 13 {
        return RrnVerdict::Invalid;
    }
    let g = d[6];
    let century = match g {
        1 | 2 | 5 | 6 => 1900,
        3 | 4 | 7 | 8 => 2000,
        _ => return RrnVerdict::Invalid,
    };
    let foreign = (5..=8).contains(&g);
    let (yy, mm, dd) = (d[0] * 10 + d[1], d[2] * 10 + d[3], d[4] * 10 + d[5]);
    if !valid_date(century + yy, mm, dd) {
        return RrnVerdict::Invalid;
    }
    let ok = if foreign {
        arn_check_digit(&d[..12])
    } else {
        rrn_check_digit(&d[..12])
    } == Some(d[12]);
    if ok {
        RrnVerdict::Valid { foreign }
    } else {
        RrnVerdict::DateOnly { foreign }
    }
}

/// Luhn 검사(카드번호).
pub fn luhn(d: &[u32]) -> bool {
    if d.len() < 13 {
        return false;
    }
    let s: u32 = d
        .iter()
        .rev()
        .enumerate()
        .map(|(i, &x)| {
            if !i.is_multiple_of(2) {
                let y = x * 2;
                if y > 9 {
                    y - 9
                } else {
                    y
                }
            } else {
                x
            }
        })
        .sum();
    s.is_multiple_of(10)
}

/// 사업자등록번호 10자리 검증.
pub fn check_brn(d: &[u32]) -> bool {
    if d.len() != 10 {
        return false;
    }
    const W: [u32; 9] = [1, 3, 7, 1, 3, 7, 1, 3, 5];
    let s: u32 = d.iter().zip(W).map(|(a, w)| a * w).sum::<u32>() + d[8] * 5 / 10;
    (10 - s % 10) % 10 == d[9]
}

/// 운전면허번호 앞 두 자리(지역 코드)가 실제 쓰이는 값인가.
pub fn valid_license_region(r: u32) -> bool {
    matches!(r, 11..=26 | 28)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn digits(s: &str) -> Vec<u32> {
        s.chars().filter_map(|c| c.to_digit(10)).collect()
    }

    #[test]
    fn rrn_known_valid() {
        // 손계산한 가짜 번호: 합 124 → 검증 숫자 8
        assert_eq!(
            check_rrn(&digits("9001011234568")),
            RrnVerdict::Valid { foreign: false }
        );
    }

    #[test]
    fn rrn_bad_checksum_but_date_ok() {
        assert_eq!(
            check_rrn(&digits("9001011234567")),
            RrnVerdict::DateOnly { foreign: false }
        );
    }

    #[test]
    fn rrn_bad_date_and_gender() {
        assert_eq!(check_rrn(&digits("9013011234568")), RrnVerdict::Invalid); // 13월
        assert_eq!(check_rrn(&digits("9002301234568")), RrnVerdict::Invalid); // 2월 30일
        assert_eq!(check_rrn(&digits("9001019234568")), RrnVerdict::Invalid); // 성별 9
    }

    #[test]
    fn leap_day() {
        assert!(valid_date(2000, 2, 29));
        assert!(!valid_date(1900, 2, 29));
    }

    #[test]
    fn foreign_checksum() {
        let mut d = digits("900101512345");
        let c = arn_check_digit(&d).unwrap();
        d.push(c);
        assert_eq!(check_rrn(&d), RrnVerdict::Valid { foreign: true });
    }

    #[test]
    fn luhn_visa_test_number() {
        assert!(luhn(&digits("4539578763621486")));
        assert!(!luhn(&digits("4539578763621487")));
    }

    #[test]
    fn brn_checksum() {
        let mut d = digits("123456789");
        let w = [1, 3, 7, 1, 3, 7, 1, 3, 5];
        let s: u32 = d.iter().zip(w).map(|(a, w)| a * w).sum::<u32>() + 9 * 5 / 10;
        d.push((10 - s % 10) % 10);
        assert!(check_brn(&d));
        let last = d[9];
        d[9] = (last + 1) % 10;
        assert!(!check_brn(&d));
    }
}
