#![allow(clippy::unwrap_used, clippy::expect_used)]
//! 화면 시험(화면 그리기 없이 접근성 트리로 확인).
use egui::accesskit::Toggled;
use egui_kittest::kittest::{NodeT, Queryable};
use egui_kittest::Harness;
use std::sync::Once;
use tailredact_gui::ui::App;
use tailredact_pdf::testgen::*;

fn harness() -> Harness<'static, Option<App>> {
    // 모델이 없는 환경을 흉내 낸다(이 시험들은 네트워크를 쓰지 않는다)
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let d = std::env::temp_dir().join(format!("tr-ui-nomodel-{}", std::process::id()));
        std::env::set_var("TAILREDACT_MODEL_DIR", d);
    });
    let mut h = Harness::builder()
        .with_size(egui::vec2(1100.0, 700.0))
        .build_ui_state(
            |ui, s: &mut Option<App>| {
                s.get_or_insert_with(|| App::new(ui.ctx())).show(ui);
            },
            None,
        );
    h.step();
    h
}

fn toggled(h: &Harness<'_, Option<App>>, label: &str) -> Option<Toggled> {
    h.get_by_label(label).accesskit_node().toggled()
}

#[test]
fn defaults_follow_the_user_decision() {
    let h = harness();
    assert_eq!(
        toggled(&h, "이미지로 강제 변환"),
        Some(Toggled::False),
        "이미지 변환은 기본 끔"
    );
    assert_eq!(
        toggled(&h, "AI 인식(이름·주소)"),
        Some(Toggled::False),
        "AI 인식은 기본 끔"
    );
    assert_eq!(
        toggled(&h, "메타데이터 정리"),
        Some(Toggled::True),
        "정리는 기본 켬"
    );
    h.get_by_label("폴더 열기");
    h.get_by_label("모두 검사");
    h.get_by_label("모두 가리기");
}

#[cfg(feature = "ner")]
#[test]
fn ai_checkbox_without_model_offers_explicit_download_button_only() {
    let mut h = harness();
    assert!(
        h.query_by_label("모델 내려받기").is_none(),
        "체크 전에는 안내가 없다"
    );
    h.state_mut().as_mut().unwrap().opts.ai = true;
    h.step();
    h.get_by_label("모델 내려받기"); // 모델이 없으면 명시적 버튼으로만 안내
}

#[cfg(not(feature = "ner"))]
#[test]
fn lean_build_disables_ai_checkbox_and_still_works() {
    let mut h = harness();
    h.state_mut().as_mut().unwrap().opts.ai = true;
    h.step();
    h.get_by_label_contains("이 빌드에는 AI 인식이 포함되어 있지 않습니다");
    assert!(
        !h.state().as_ref().unwrap().opts.ai,
        "모델 기능이 없으면 AI는 강제로 꺼진다"
    );
    h.get_by_label("모두 검사");
}

#[test]
fn raster_options_appear_only_when_enabled_and_info_window_names_the_model_sources() {
    let mut h = harness();
    assert!(h.query_by_label("모든 쪽").is_none());
    h.state_mut().as_mut().unwrap().opts.rasterize = true;
    h.step();
    h.get_by_label("모든 쪽");
    h.state_mut().as_mut().unwrap().show_about = true;
    h.step();
    h.run_steps(2);
    h.get_by_label_contains("나눔고딕");
    #[cfg(feature = "ner")]
    for must in [
        "atonlee/koelectra-ko-pii-ner",
        "townboy/korean-pii-dataset",
        "CC-BY-4.0",
    ] {
        assert!(
            h.query_all_by_label_contains(must).next().is_some(),
            "정보 창에 출처 표기가 없음: {must}"
        );
    }
}

#[test]
fn damaged_file_gets_warning_and_confirmation_before_redacting() {
    let d = std::env::temp_dir().join(format!("tr-ui-dmg-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    let f = d.join("손상.pdf");
    let p = show_cid("F1", 12.0, 72.0, 700.0, "전화 010-1234-5678") + "(unterminated ";
    std::fs::write(&f, make_pdf(&[p], &Opts::default())).unwrap();
    let mut h = harness();
    let ctx = h.ctx.clone();
    h.state_mut().as_mut().unwrap().add_paths(vec![f.clone()]);
    h.state_mut().as_mut().unwrap().start_scan(&ctx);
    while h.state().as_ref().unwrap().is_busy() {
        std::thread::sleep(std::time::Duration::from_millis(20));
        h.step();
    }
    h.step();
    h.get_by_label_contains("손상 경고"); // 목록의 상태 칸
    h.get_by_label("모두 가리기").click();
    h.run_steps(3);
    h.get_by_label("그대로 계속(읽은 부분만 가림)"); // 알림 창의 선택지
    assert!(
        !d.join("손상.가림.pdf").exists(),
        "확인 전에는 파일을 만들지 않는다"
    );
    h.get_by_label("계속").click();
    let t = std::time::Instant::now();
    while (h.state().as_ref().unwrap().is_busy() || !d.join("손상.가림.pdf").exists())
        && t.elapsed().as_secs() < 30
    {
        std::thread::sleep(std::time::Duration::from_millis(20));
        h.step();
    }
    assert!(d.join("손상.가림.pdf").exists());
    assert_eq!(
        std::fs::read(&f).unwrap().len(),
        make_pdf(
            &[show_cid("F1", 12.0, 72.0, 700.0, "전화 010-1234-5678") + "(unterminated "],
            &Opts::default()
        )
        .len(),
        "원본은 그대로"
    );
}

fn wait_idle(h: &mut Harness<'_, Option<App>>) {
    let t = std::time::Instant::now();
    loop {
        h.step();
        if !h.state().as_ref().unwrap().is_busy() || t.elapsed().as_secs() > 30 {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    h.run_steps(2);
}

#[test]
fn done_files_are_not_rescanned_or_reprocessed_by_later_clicks() {
    let d = std::env::temp_dir().join(format!("tr-ui-done-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    let f = d.join("정상.pdf");
    std::fs::write(
        &f,
        make_pdf(
            &[show_cid("F1", 12.0, 72.0, 700.0, "전화 010-1234-5678")],
            &Opts::default(),
        ),
    )
    .unwrap();
    let mut h = harness();
    let ctx = h.ctx.clone();
    h.state_mut().as_mut().unwrap().add_paths(vec![f.clone()]);
    h.state_mut().as_mut().unwrap().start_redact(&ctx); // 검사 없이 바로 가리기: 자동 검사 뒤 이어서 가림
    wait_idle(&mut h);
    assert!(d.join("정상.가림.pdf").exists());
    assert!(h.query_all_by_label_contains("완료").next().is_some());
    // 다시 누르면: 완료 파일은 건드리지 않는다(새 (2) 파일이 생기지 않음)
    h.state_mut().as_mut().unwrap().start_scan(&ctx);
    h.state_mut().as_mut().unwrap().start_redact(&ctx);
    wait_idle(&mut h);
    assert!(
        !d.join("정상.가림 (2).pdf").exists(),
        "완료 파일을 다시 처리함"
    );
    assert!(h.query_all_by_label_contains("완료").next().is_some());
}

#[test]
fn adding_files_closes_the_damaged_dialog() {
    let d = std::env::temp_dir().join(format!("tr-ui-dlg-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    let bad = d.join("손상2.pdf");
    let p = show_cid("F1", 12.0, 72.0, 700.0, "전화 010-1234-5678") + "(unterminated ";
    std::fs::write(&bad, make_pdf(&[p], &Opts::default())).unwrap();
    let other = d.join("다른.pdf");
    std::fs::write(
        &other,
        make_pdf(
            &[show_cid("F1", 12.0, 72.0, 700.0, "메모")],
            &Opts::default(),
        ),
    )
    .unwrap();
    let mut h = harness();
    let ctx = h.ctx.clone();
    h.state_mut().as_mut().unwrap().add_paths(vec![bad]);
    h.state_mut().as_mut().unwrap().start_scan(&ctx);
    wait_idle(&mut h);
    h.state_mut().as_mut().unwrap().start_redact(&ctx);
    h.run_steps(3);
    h.get_by_label("그대로 계속(읽은 부분만 가림)");
    // 확인 창이 떠 있는 동안 목록이 바뀌면(끌어다 놓기) 창은 닫히고, 선택하지 않은 채 가리기가 진행되지 않는다
    h.state_mut().as_mut().unwrap().add_paths(vec![other]);
    h.run_steps(3);
    assert!(h.query_by_label("그대로 계속(읽은 부분만 가림)").is_none());
    assert!(!d.join("손상2.가림.pdf").exists());
}
