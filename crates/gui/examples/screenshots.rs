#![allow(clippy::unwrap_used, clippy::expect_used)]
//! 오프스크린 화면 캡처: 가짜 PDF를 만들어 실제 검사·가리기를 돌린 화면을 PNG로 저장한다.
//! 사용: cargo run -p tailredact-gui --example screenshots --release -- docs/screenshots
use egui_kittest::Harness;
use std::path::{Path, PathBuf};
use tailredact_gui::model::OutputDir;
use tailredact_gui::ui::App;
use tailredact_pdf::testgen::*;

fn page(lines: &[&str]) -> String {
    lines
        .iter()
        .enumerate()
        .map(|(i, l)| show_cid("F1", 12.0, 72.0, 760.0 - 28.0 * i as f64, l))
        .collect()
}

/// 가짜 개인정보가 든 샘플 폴더를 만든다.
fn make_samples(root: &Path) -> PathBuf {
    let d = root.join("2026-12 접수서류");
    std::fs::create_dir_all(d.join("하위폴더")).unwrap();
    let w = |p: PathBuf, body: Vec<u8>| std::fs::write(p, body).unwrap();
    w(
        d.join("가입신청서_홍길동.pdf"),
        make_pdf(
            &[page(&[
                "가상 회원 가입 신청서 (시연용 가짜 데이터)",
                "성명: 홍길동",
                "주민등록번호: 900101-1234568",
                "휴대전화: 010-1234-5678",
                "이메일: gildong.hong@example.com",
                "주소: 서울특별시 강남구 테헤란로 152",
                "입금 계좌: 국민은행 123456-01-234567",
            ])],
            &Opts {
                author: Some("홍길동".into()),
                ..Opts::default()
            },
        ),
    );
    w(
        d.join("하위폴더/문의접수_2026-0412.pdf"),
        make_pdf(
            &[page(&[
                "문의 접수",
                "연락처: 02-123-4567",
                "메일: kim@example.org",
                "문서 번호: 2026-0412",
            ])],
            &Opts::default(),
        ),
    );
    w(
        d.join("하위폴더/회의록.pdf"),
        make_pdf(
            &[page(&[
                "주간 회의록",
                "안건: 일정 점검",
                "다음 회의: 12월 24일",
            ])],
            &Opts::default(),
        ),
    );
    w(
        d.join("손상된_양식.pdf"),
        make_pdf(
            &[page(&["손상 시험용 양식", "휴대전화: 010-9999-8888"])
                + "(unterminated string 900101-1234568 "],
            &Opts::default(),
        ),
    );
    d
}

fn shot(out: &Path, name: &str, size: [f32; 2], setup: impl FnOnce(&mut App, &egui::Context)) {
    let mut h = Harness::builder()
        .with_size(egui::vec2(size[0], size[1]))
        .with_pixels_per_point(1.0)
        .wgpu()
        .build_ui_state(
            |ui, s: &mut Option<App>| {
                let app = s.get_or_insert_with(|| App::new(ui.ctx()));
                app.show(ui);
            },
            None,
        );
    h.step();
    let ctx = h.ctx.clone();
    setup(h.state_mut().as_mut().unwrap(), &ctx);
    let t = std::time::Instant::now();
    loop {
        h.step();
        if !h.state().as_ref().unwrap().is_busy() || t.elapsed().as_secs() > 60 {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(40));
    }
    h.run_steps(4);
    let img = h.render().unwrap();
    img.save(out.join(name)).unwrap();
    println!("저장: {}", out.join(name).display());
}

fn main() {
    let out = PathBuf::from(
        std::env::args()
            .nth(1)
            .unwrap_or_else(|| "docs/screenshots".into()),
    );
    std::fs::create_dir_all(&out).unwrap();
    let work = std::env::temp_dir().join(format!("tr-shots-{}", std::process::id()));
    let samples = make_samples(&work);
    // 모델이 없는 상태를 보이기 위해 빈 모델 폴더를 쓴다
    std::env::set_var("TAILREDACT_MODEL_DIR", work.join("no-model"));
    let size = [1180.0, 760.0];

    // 1) 폴더를 불러와 검사한 목록
    shot(&out, "01-목록과-옵션.png", size, |a, c| {
        a.add_paths(vec![samples.clone()]);
        a.selected = a.lib.entries.first().map(|e| e.id);
        a.start_scan(c);
    });
    // 2) 항목별 제외: 이메일 한 줄을 "가리지 않음"으로
    shot(&out, "02-탐지-목록과-제외.png", size, |a, c| {
        a.add_paths(vec![samples.clone()]);
        a.start_scan(c);
        while a.is_busy() {
            std::thread::sleep(std::time::Duration::from_millis(30));
            a.poll_for_test(c);
        }
        if let Some(e) = a
            .lib
            .entries
            .iter_mut()
            .find(|e| e.name().contains("홍길동"))
        {
            if let Some(s) = e.scan.as_mut() {
                if let Some(r) = s
                    .rows
                    .iter_mut()
                    .find(|r| r.f.kind == tailredact_core::Kind::Email)
                {
                    r.excluded = true;
                }
            }
            a.selected = Some(e.id);
        }
    });
    // 3) 손상된 PDF: "모두 가리기" → 알림 창
    shot(&out, "03-손상-PDF-알림.png", size, |a, c| {
        a.add_paths(vec![samples.clone()]);
        a.start_scan(c);
        while a.is_busy() {
            std::thread::sleep(std::time::Duration::from_millis(30));
            a.poll_for_test(c);
        }
        a.selected = a
            .lib
            .entries
            .iter()
            .find(|e| e.name().contains("손상"))
            .map(|e| e.id);
        a.start_redact(c);
    });
    // 4) 정보 창(모델 출처 표기)
    shot(&out, "04-정보-모델-출처.png", size, |a, _| {
        a.show_about = true;
    });
    // 5) 이미지 강제 변환을 켜고 가린 결과(손상 파일 제외)
    let save = work.join("결과");
    shot(&out, "05-이미지-변환-결과.png", size, |a, c| {
        a.add_paths(vec![
            samples.join("가입신청서_홍길동.pdf"),
            samples.join("하위폴더"),
        ]);
        a.opts.rasterize = true;
        a.opts.raster_all_pages = true;
        a.opts.output = OutputDir::Folder(save.clone());
        a.selected = a.lib.entries.first().map(|e| e.id);
        a.start_redact(c);
    });
    // 6) AI 인식을 켰지만 모델이 없을 때의 안내
    shot(&out, "06-AI-인식-모델-없음.png", size, |a, _| {
        a.add_paths(vec![samples.clone()]);
        a.opts.ai = true;
    });
    let _ = std::fs::remove_dir_all(&work);
}
