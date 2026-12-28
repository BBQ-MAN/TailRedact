//! 꼬리가림 GUI 실행 파일.
// Windows 릴리스 빌드에서 뒤에 콘솔 창이 함께 뜨지 않게 한다.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
use tailredact_gui::ui::App;

struct Shell(App);

impl eframe::App for Shell {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.0.show(ui);
    }
}

fn main() -> eframe::Result {
    // Windows에서는 DX12만 쓴다. 기본값(모든 백엔드 초기화)은 AMD OpenGL 드라이버(atio6axx.dll)에서
    // 0xC0000005로 죽는 PC가 있다. 다른 백엔드가 필요하면 WGPU_BACKEND 환경 변수로 바꾼다.
    #[cfg(windows)]
    if std::env::var_os("WGPU_BACKEND").is_none() {
        std::env::set_var("WGPU_BACKEND", "dx12");
    }
    let opts = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("꼬리가림 (TailRedact)")
            .with_inner_size([1180.0, 760.0])
            .with_min_inner_size([760.0, 480.0])
            .with_drag_and_drop(true),
        ..Default::default()
    };
    eframe::run_native(
        "꼬리가림",
        opts,
        Box::new(|cc| Ok(Box::new(Shell(App::new(&cc.egui_ctx))))),
    )
}
