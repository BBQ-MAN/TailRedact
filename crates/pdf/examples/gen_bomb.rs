#![allow(clippy::expect_used)]
//! 개발용: 연산자 폭탄 PDF(`q` 반복)를 만든다. 사용: gen_bomb <개수> <출력>
use tailredact_pdf::testgen::*;
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let n: usize = a[1].parse().expect("개수");
    std::fs::write(
        &a[2],
        make_pdf(
            &["q\n".repeat(n)],
            &Opts {
                compress: true,
                ..Opts::default()
            },
        ),
    )
    .expect("쓰기");
}
