#![allow(clippy::expect_used)]
//! 라벨 없는 이름·주소가 든 시연용 PDF(가짜 데이터). 사용: cargo run -p tailredact-pdf --example gen_sample_names -- out/names.pdf
use tailredact_pdf::testgen::*;

fn main() {
    let path = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "out/names.pdf".into());
    let lines = [
        "어제 김태양과 점심을 먹었다.",
        "이지후 대리가 보고서를 제출했다.",
        "저는 서울시 은평구 통일로 684에 살고 있어요.",
        "한빛상사 영업부 김서윤 과장이 방문했다.",
        "오늘 점심 메뉴는 전골과 공기밥이다.",
    ];
    let page: String = lines
        .iter()
        .enumerate()
        .map(|(i, l)| show_cid("F1", 12.0, 72.0, 760.0 - 28.0 * i as f64, l))
        .collect();
    std::fs::write(&path, make_pdf(&[page], &Opts::default())).expect("파일 쓰기");
    println!("생성: {path}");
}
