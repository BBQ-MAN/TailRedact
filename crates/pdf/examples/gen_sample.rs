#![allow(clippy::expect_used)]
//! 시연용 샘플 PDF 생성(가짜 개인정보만). 사용: cargo run -p tailredact-pdf --example gen_sample -- out/sample.pdf
use tailredact_pdf::testgen::*;

fn main() {
    let path = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "out/sample.pdf".into());
    let mut p1 = String::new();
    let lines = [
        "가상 회원 가입 신청서 (시연용 가짜 데이터)",
        "성명: 홍길동",
        "주민등록번호: 900101-1234568",
        "휴대전화: 010-1234-5678",
        "전화: 02-123-4567",
        "이메일: gildong.hong@example.com",
        "주소: 서울특별시 강남구 테헤란로 152",
        "생년월일: 1990년 1월 1일",
        "결제 카드: 4539-5787-6362-1486",
        "입금 계좌: 국민은행 123456-01-234567",
        "차량번호: 123가 4567",
        "문서 번호: 2026-0001 (이 줄은 개인정보가 아님)",
    ];
    for (i, l) in lines.iter().enumerate() {
        p1 += &show_cid("F1", 12.0, 72.0, 760.0 - 28.0 * i as f64, l);
    }
    // 같은 번호를 다른 글꼴(영문 Helvetica)·줄바꿈으로 쪼갠 형태로도 한 번 더
    let mut p2 = show_simple(
        12.0,
        72.0,
        760.0,
        "Contact: hong@example.com / +82 10-1234-5678",
    );
    p2 += &show_cid("F3", 12.0, 72.0, 730.0, "주민번호 900101-");
    p2 += &show_cid("F3", 12.0, 72.0, 716.0, "1234568 (줄바꿈으로 쪼개짐)");
    let opts = Opts {
        compress: true,
        author: Some("홍길동".into()),
        xmp: Some("<x:xmpmeta><dc:creator>홍길동 gildong.hong@example.com</dc:creator></x:xmpmeta>".into()),
        annots: vec!["<< /Type /Annot /Subtype /Text /Rect [10 10 30 30] /Contents (call 010-9999-8888) /T (hong) >>".into()],
        outline_titles: vec!["홍길동 신청서 (010-1234-5678)".into(), "부록".into()],
        attachment: Some(("memo.txt".into(), "주민번호 900101-1234568".as_bytes().to_vec())),
        ..Opts::default()
    };
    std::fs::write(&path, make_pdf(&[p1, p2], &opts)).expect("파일 쓰기");
    println!("생성: {path}");
}
