//! 화면. 목록·옵션·탐지 목록·알림 창. 무거운 일은 모두 `model`의 작업 스레드에서 한다.

use crate::model::*;
use egui::{Color32, RichText};
use egui_extras::{Column, TableBuilder};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use tailredact_core::{mask_text, Kind};
use tailredact_pdf::job::DamagedPolicy;

const WARN: Color32 = Color32::from_rgb(214, 128, 0);
const BAD: Color32 = Color32::from_rgb(200, 50, 50);
const GOOD: Color32 = Color32::from_rgb(40, 140, 70);

#[derive(Clone, Copy, PartialEq)]
enum Run {
    Scan,
    Redact,
}

/// "일부를 읽지 못했습니다. 계속할까요?" 알림 창의 상태.
struct DamagedDialog {
    files: Vec<(String, String)>,
    image: bool,
}

#[cfg_attr(not(feature = "ner"), allow(dead_code))]
enum Dl {
    Progress(String, u64),
    Done(Result<(), String>),
}

pub struct App {
    pub lib: Library,
    pub opts: Options,
    scanned_opts: Options,
    pub selected: Option<usize>,
    tx: mpsc::Sender<Msg>,
    rx: mpsc::Receiver<Msg>,
    cancel: Arc<AtomicBool>,
    busy: Option<Run>,
    total: usize,
    finished: usize,
    /// 검사가 끝나면 이어서 가리기를 시작한다(검사 없이 바로 "모두 가리기"를 눌렀을 때).
    redact_after_scan: bool,
    pub notices: Vec<String>,
    pub show_about: bool,
    dialog: Option<DamagedDialog>,
    dl_rx: Option<mpsc::Receiver<Dl>>,
    dl_cancel: Arc<AtomicBool>,
    dl_status: Option<String>,
}

fn install_fonts(ctx: &egui::Context) {
    let mut fd = egui::FontDefinitions::default();
    fd.font_data.insert(
        "nanum".into(),
        Arc::new(egui::FontData::from_static(
            tailredact_pdf::raster::KOREAN_FONT,
        )),
    );
    for fam in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
        if let Some(v) = fd.families.get_mut(&fam) {
            v.insert(0, "nanum".into());
        }
    }
    ctx.set_fonts(fd);
}

/// 경고는 잘라 보여 주지 않고 접이식으로 전부 보인다(중요한 경고가 뒤에 있을 수 있다).
fn warnings_list(ui: &mut egui::Ui, ws: &[tailredact_pdf::Warning], salt: &str) {
    if ws.is_empty() {
        return;
    }
    egui::CollapsingHeader::new(format!("경고 {}건", ws.len()))
        .id_salt(salt)
        .default_open(ws.len() <= 3)
        .show(ui, |ui| {
            for w in ws {
                ui.small(format!(
                    "{}{}",
                    w.page.map_or(String::new(), |p| format!("(쪽 {p}) ")),
                    w.message
                ));
            }
        });
}

fn fmt_size(b: u64) -> String {
    if b >= 1 << 20 {
        format!("{:.1}MB", b as f64 / (1u64 << 20) as f64)
    } else {
        format!("{}KB", b.div_ceil(1 << 10))
    }
}

impl App {
    pub fn new(ctx: &egui::Context) -> App {
        install_fonts(ctx);
        let (tx, rx) = mpsc::channel();
        let opts = Options::default();
        App {
            lib: Library::default(),
            scanned_opts: opts.clone(),
            opts,
            selected: None,
            tx,
            rx,
            cancel: Arc::new(AtomicBool::new(false)),
            busy: None,
            total: 0,
            finished: 0,
            redact_after_scan: false,
            notices: Vec::new(),
            show_about: false,
            dialog: None,
            dl_rx: None,
            dl_cancel: Arc::new(AtomicBool::new(false)),
            dl_status: None,
        }
    }

    pub fn is_busy(&self) -> bool {
        self.busy.is_some()
    }

    pub fn add_paths(&mut self, paths: Vec<PathBuf>) {
        if self.dialog.take().is_some() {
            self.notices
                .push("목록이 바뀌어 확인 창을 닫았습니다. 다시 \"모두 가리기\"를 누르세요".into());
        }
        let (n, problems) = self.lib.add_paths(&paths);
        self.notices.push(format!("{n}개 파일을 목록에 더했습니다"));
        self.notices.extend(problems);
        if self.selected.is_none() {
            self.selected = self.lib.entries.first().map(|e| e.id);
        }
    }

    fn repaint_fn(ctx: &egui::Context) -> impl Fn() + Send + Sync + 'static {
        let c = ctx.clone();
        move || c.request_repaint()
    }

    /// AI 인식을 켰는데 모델이 없으면 시작하지 않는다(조용히 규칙만으로 넘어가지 않음).
    fn ai_ready(&mut self) -> bool {
        if self.opts.ai && !model_ready() {
            self.notices.push(
                "AI 인식을 쓰려면 먼저 모델을 내려받으세요(왼쪽 옵션). 끄면 규칙만으로 검사합니다."
                    .into(),
            );
            return false;
        }
        true
    }

    pub fn start_scan(&mut self, ctx: &egui::Context) {
        self.scan_targets(ctx, false);
    }

    /// `only_unscanned`: 가리기 전에 자동으로 도는 검사는 아직 검사 결과가 없는 파일만 다룬다.
    fn scan_targets(&mut self, ctx: &egui::Context, only_unscanned: bool) -> bool {
        if self.busy.is_some() || !self.ai_ready() {
            return false;
        }
        self.drop_stale_results();
        let tasks: Vec<ScanTask> = self
            .lib
            .entries
            .iter()
            .filter(|e| match &e.status {
                Status::Scanning | Status::Redacting | Status::Done => false,
                _ => !only_unscanned || e.scan.is_none(),
            })
            .map(|e| ScanTask {
                id: e.id,
                path: e.path.clone(),
            })
            .collect();
        if tasks.is_empty() {
            self.notices.push("검사할 파일이 없습니다".into());
            return false;
        }
        for t in &tasks {
            if let Some(e) = self.lib.get_mut(t.id) {
                e.status = Status::Scanning;
                e.done = None;
            }
        }
        self.begin(Run::Scan, tasks.len());
        spawn_scan(
            tasks,
            self.opts.clone(),
            self.tx.clone(),
            self.cancel.clone(),
            Self::repaint_fn(ctx),
        );
        true
    }

    fn begin(&mut self, run: Run, n: usize) {
        self.cancel.store(false, Ordering::Relaxed);
        self.busy = Some(run);
        self.total = n;
        self.finished = 0;
    }

    /// 가리기 대상: 아직 가리지 않은(대기·검사됨) 파일. 검사 전 파일이 있으면 먼저 검사한다.
    pub fn start_redact(&mut self, ctx: &egui::Context) {
        if self.busy.is_some() || !self.ai_ready() {
            return;
        }
        self.drop_stale_results();
        let targets: Vec<&Entry> = self
            .lib
            .entries
            .iter()
            .filter(|e| matches!(e.status, Status::Waiting | Status::Scanned))
            .collect();
        if targets.is_empty() {
            self.notices
                .push("가릴 파일이 없습니다(이미 완료했거나 오류인 파일은 건너뜁니다)".into());
            return;
        }
        if targets.iter().any(|e| e.scan.is_none()) {
            self.redact_after_scan = self.scan_targets(ctx, true);
            return;
        }
        let damaged: Vec<(String, String)> = targets
            .iter()
            .filter(|e| e.damaged())
            .map(|e| {
                let n = e.scan.as_ref().map_or(0, |s| s.damaged.len());
                (e.name(), format!("읽지 못한 부분 {n}곳"))
            })
            .collect();
        if !damaged.is_empty() {
            self.dialog = Some(DamagedDialog {
                files: damaged,
                image: true,
            });
            return;
        }
        self.run_redact(ctx, DamagedPolicy::Refuse);
    }

    fn run_redact(&mut self, ctx: &egui::Context, policy: DamagedPolicy) {
        self.drop_stale_results();
        let tasks: Vec<RedactTask> = self
            .lib
            .entries
            .iter()
            .filter(|e| matches!(e.status, Status::Scanned) && e.scan.is_some())
            .map(|e| RedactTask {
                exclude: e
                    .scan
                    .as_ref()
                    .map(|s| {
                        s.rows
                            .iter()
                            .filter(|r| r.excluded)
                            .map(|r| r.f.id)
                            .collect()
                    })
                    .unwrap_or_default(),
                entry: e.clone(),
            })
            .collect();
        for t in &tasks {
            if let Some(e) = self.lib.get_mut(t.entry.id) {
                e.status = Status::Redacting;
            }
        }
        self.begin(Run::Redact, tasks.len());
        spawn_redact(
            tasks,
            self.opts.clone(),
            policy,
            self.tx.clone(),
            self.cancel.clone(),
            Self::repaint_fn(ctx),
        );
    }

    /// 탐지 옵션이 바뀌었으면 이전 검사 결과(와 제외 표시)를 버린다: 번호가 달라진 결과에 낡은 제외 표시를 적용하지 않기 위해.
    fn drop_stale_results(&mut self) {
        if self.busy.is_none() && !self.opts.same_detection(&self.scanned_opts) {
            let n = self.lib.invalidate_scans();
            if n > 0 {
                self.notices.push(format!(
                    "탐지 옵션이 바뀌어 {n}개 파일의 이전 검사 결과를 지웠습니다. 다시 검사하세요"
                ));
            }
            self.scanned_opts = self.opts.clone();
        }
    }

    /// 화면 시험·캡처용: 화면을 그리지 않고 작업 결과만 받아 반영한다.
    pub fn poll_for_test(&mut self, ctx: &egui::Context) {
        self.poll(ctx);
    }

    fn poll(&mut self, ctx: &egui::Context) {
        while let Ok(m) = self.rx.try_recv() {
            match m {
                Msg::Scanned(id, r) => {
                    self.finished += 1;
                    if let Some(e) = self.lib.get_mut(id) {
                        match r {
                            Ok(s) => {
                                e.scan = Some(s);
                                e.status = Status::Scanned;
                            }
                            Err(m) => {
                                e.scan = None;
                                e.status = Status::Error(m);
                            }
                        }
                    }
                }
                Msg::Redacted(id, r) => {
                    self.finished += 1;
                    if let Some(e) = self.lib.get_mut(id) {
                        match r {
                            Ok(d) => {
                                e.done = Some(d);
                                e.status = Status::Done;
                            }
                            Err(m) => e.status = Status::Error(m),
                        }
                    }
                }
                Msg::RunEnded { cancelled, error } => {
                    let run = self.busy.take();
                    // 취소하면 시작하지 못한 파일을 되돌린다.
                    for e in &mut self.lib.entries {
                        match e.status {
                            Status::Scanning => e.status = Status::Waiting,
                            Status::Redacting => {
                                e.status = if e.scan.is_some() {
                                    Status::Scanned
                                } else {
                                    Status::Waiting
                                }
                            }
                            _ => {}
                        }
                    }
                    if let Some(m) = error {
                        self.notices.push(m);
                        self.redact_after_scan = false;
                    }
                    if cancelled {
                        self.notices.push("취소했습니다".into());
                        self.redact_after_scan = false;
                    } else if run == Some(Run::Scan) && self.redact_after_scan {
                        self.redact_after_scan = false;
                        self.scanned_opts = self.opts.clone();
                        self.start_redact(ctx);
                    } else if run == Some(Run::Scan) {
                        self.scanned_opts = self.opts.clone();
                        self.notices.push("검사를 마쳤습니다".into());
                    } else if run == Some(Run::Redact) {
                        self.notices.push("가리기를 마쳤습니다".into());
                    }
                }
            }
        }
        if let Some(rx) = &self.dl_rx {
            let mut end = false;
            while let Ok(m) = rx.try_recv() {
                match m {
                    Dl::Progress(f, b) => {
                        self.dl_status = Some(format!("내려받는 중: {f} ({})", fmt_size(b)));
                    }
                    Dl::Done(r) => {
                        end = true;
                        self.dl_status = Some(match r {
                            Ok(()) => "모델을 내려받았습니다".into(),
                            Err(e) => format!("모델 내려받기 실패: {e}"),
                        });
                    }
                }
            }
            if end {
                self.dl_rx = None;
            }
        }
    }

    fn start_download(&mut self, ctx: &egui::Context) {
        #[cfg(feature = "ner")]
        {
            use tailredact_ner::download::{download, Progress};
            use tailredact_ner::manifest::{find, DEFAULT_MODEL};
            let Some(spec) = find(DEFAULT_MODEL) else {
                return;
            };
            let (tx, rx) = mpsc::channel();
            self.dl_rx = Some(rx);
            self.dl_cancel = Arc::new(AtomicBool::new(false));
            self.dl_status = Some("내려받기를 시작합니다".into());
            let cancel = self.dl_cancel.clone();
            let repaint = Self::repaint_fn(ctx);
            std::thread::spawn(move || {
                let r = download(spec, &cancel, &mut |p| {
                    match p {
                        Progress::Start(f, i, n) => {
                            let _ = tx.send(Dl::Progress(format!("{f} ({i}/{n})"), 0));
                        }
                        Progress::Bytes(b) => {
                            let _ = tx.send(Dl::Progress("모델 파일".into(), b));
                        }
                        Progress::Skipped(_) | Progress::Done(_) => {}
                    }
                    repaint();
                });
                let _ = tx.send(Dl::Done(r.map(|_| ()).map_err(|e| e.to_string())));
                repaint();
            });
        }
        #[cfg(not(feature = "ner"))]
        let _ = ctx;
    }

    // ───────────── 그리기 ─────────────

    /// 한 프레임을 그린다(eframe 앱과 화면 시험이 같이 쓴다).
    pub fn show(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        self.poll(&ctx);
        let dropped: Vec<PathBuf> = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .map(|f| f.path().to_path_buf())
                .collect()
        });
        if !dropped.is_empty() {
            self.add_paths(dropped);
        }
        // 확인 창이 떠 있는 동안에는 작업·옵션 입력을 막는다(옵션이 바뀐 채 계속하면 낡은 검사 결과가 쓰인다).
        let busy = self.busy.is_some() || self.dialog.is_some();

        egui::Panel::top("toolbar").show(ui, |ui| self.toolbar(ui, &ctx, busy));
        egui::Panel::bottom("status").show(ui, |ui| self.status_bar(ui, busy));
        egui::Panel::left("options")
            .default_size(300.0)
            .resizable(true)
            .show(ui, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| {
                    ui.add_enabled_ui(!busy, |ui| self.options_panel(ui, &ctx));
                });
            });
        egui::Panel::bottom("detail")
            .default_size(280.0)
            .resizable(true)
            .show(ui, |ui| self.detail(ui));
        egui::CentralPanel::default().show(ui, |ui| self.file_table(ui));

        self.damaged_dialog(&ctx);
        self.about_window(&ctx);
        if ctx.input(|i| !i.raw.hovered_files.is_empty()) {
            let r = ctx.content_rect();
            let p = ctx.layer_painter(egui::LayerId::new(
                egui::Order::Foreground,
                egui::Id::unique("drop"),
            ));
            p.rect_filled(r, 0.0, Color32::from_black_alpha(160));
            p.text(
                r.center(),
                egui::Align2::CENTER_CENTER,
                "여기에 PDF 파일이나 폴더를 놓으세요",
                egui::FontId::proportional(26.0),
                Color32::WHITE,
            );
        }
    }

    fn toolbar(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, busy: bool) {
        ui.horizontal_wrapped(|ui| {
            ui.add_enabled_ui(!busy, |ui| {
                if ui.button("폴더 열기").clicked() {
                    if let Some(d) = rfd::FileDialog::new().pick_folder() {
                        self.add_paths(vec![d]);
                    }
                }
                if ui.button("파일 열기").clicked() {
                    if let Some(f) = rfd::FileDialog::new()
                        .add_filter("PDF", &["pdf"])
                        .pick_files()
                    {
                        self.add_paths(f);
                    }
                }
                if ui.button("목록 비우기").clicked() {
                    self.lib = Library::default();
                    self.selected = None;
                }
            });
            ui.separator();
            let has = !self.lib.entries.is_empty();
            if ui
                .add_enabled(!busy && has, egui::Button::new("모두 검사"))
                .clicked()
            {
                self.start_scan(ctx);
            }
            if ui
                .add_enabled(!busy && has, egui::Button::new("모두 가리기"))
                .on_hover_text("원본은 그대로 두고 새 파일(.가림.pdf)로 저장합니다")
                .clicked()
            {
                self.start_redact(ctx);
            }
            if ui.add_enabled(busy, egui::Button::new("취소")).clicked() {
                self.cancel.store(true, Ordering::Relaxed);
            }
            ui.separator();
            if ui.button("정보").clicked() {
                self.show_about = true;
            }
        });
    }

    fn status_bar(&mut self, ui: &mut egui::Ui, busy: bool) {
        ui.horizontal(|ui| {
            if busy {
                let f = if self.total == 0 {
                    0.0
                } else {
                    self.finished as f32 / self.total as f32
                };
                ui.add(
                    egui::ProgressBar::new(f)
                        .desired_width(240.0)
                        .text(format!("{}/{} 파일", self.finished, self.total)),
                );
            }
            let last = self.notices.last().cloned().unwrap_or_else(|| {
                "PDF 파일이나 폴더를 창에 끌어다 놓거나 위의 버튼으로 여세요".into()
            });
            ui.label(last);
        });
    }

    fn options_panel(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        ui.heading("옵션");
        ui.add_space(4.0);
        ui.checkbox(&mut self.opts.rasterize, "이미지로 강제 변환")
            .on_hover_text("가린 뒤 쪽을 그림으로 바꿔 글꼴·글자 층·그림 속 내용이 남지 않게 합니다. 글자 선택·검색은 안 됩니다.");
        if self.opts.rasterize {
            ui.indent("raster", |ui| {
                ui.radio_value(
                    &mut self.opts.raster_all_pages,
                    false,
                    "가린 부분이 있는 쪽만",
                );
                ui.radio_value(&mut self.opts.raster_all_pages, true, "모든 쪽");
                ui.add(egui::Slider::new(&mut self.opts.dpi, 100..=300).text("해상도(dpi)"));
            });
        }
        ui.add_space(6.0);
        self.ai_option(ui, ctx);
        ui.add_space(6.0);
        ui.checkbox(&mut self.opts.scrub, "메타데이터 정리")
            .on_hover_text(
                "문서 정보·XMP·썸네일·첨부·JavaScript 제거, 주석·북마크·양식 값의 개인정보 마스킹",
            );
        ui.add_space(6.0);
        ui.add(
            egui::Slider::new(&mut self.opts.min_confidence, 0.3..=0.95)
                .step_by(0.05)
                .fixed_decimals(2)
                .text("신뢰도 하한"),
        );
        ui.add_space(6.0);
        egui::CollapsingHeader::new(format!(
            "탐지 종류 ({}/{})",
            self.opts.kinds.len(),
            Kind::ALL.len()
        ))
        .default_open(false)
        .show(ui, |ui| {
            for k in Kind::ALL {
                let mut on = self.opts.kinds.contains(&k);
                if ui.checkbox(&mut on, k.label_ko()).changed() {
                    if on {
                        self.opts.kinds.insert(k);
                    } else {
                        self.opts.kinds.remove(&k);
                    }
                }
            }
        });
        ui.add_space(6.0);
        ui.label("저장 위치");
        let mut beside = self.opts.output == OutputDir::Beside;
        if ui
            .radio_value(&mut beside, true, "원본 옆 (이름.가림.pdf)")
            .clicked()
        {
            self.opts.output = OutputDir::Beside;
        }
        let is_folder = matches!(self.opts.output, OutputDir::Folder(_));
        if ui.radio(is_folder, "지정한 폴더").clicked() && !is_folder {
            if let Some(d) = rfd::FileDialog::new().pick_folder() {
                self.opts.output = OutputDir::Folder(d);
            }
        }
        if let OutputDir::Folder(d) = self.opts.output.clone() {
            ui.indent("outdir", |ui| {
                ui.label(d.display().to_string());
                if ui.button("폴더 바꾸기").clicked() {
                    if let Some(n) = rfd::FileDialog::new().pick_folder() {
                        self.opts.output = OutputDir::Folder(n);
                    }
                }
            });
        }
        ui.add_space(4.0);
        ui.small("원본은 절대 덮어쓰지 않습니다. 같은 이름이 있으면 (2)를 붙입니다.");
    }

    fn ai_option(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let built_in = ner_built_in();
        ui.add_enabled_ui(built_in, |ui| {
            ui.checkbox(&mut self.opts.ai, "AI 인식(이름·주소)")
                .on_hover_text("작은 언어모델로 이름·주소·기관명을 찾습니다. 기본은 끔(느린 컴퓨터에서는 켜지 않아도 모두 동작합니다).");
        });
        if !built_in {
            self.opts.ai = false;
            ui.small("이 빌드에는 AI 인식이 포함되어 있지 않습니다.");
            return;
        }
        if self.opts.ai && !model_ready() {
            egui::Frame::group(ui.style()).show(ui, |ui| {
                ui.colored_label(WARN, "AI 인식 모델이 없습니다.");
                ui.small("모델(약 57MB)을 내려받아야 켤 수 있습니다. 이 버튼만 인터넷에 접속하며 문서 내용은 전송되지 않습니다.");
                ui.small(model_attribution());
                if self.dl_rx.is_some() {
                    if ui.button("내려받기 취소").clicked() {
                        self.dl_cancel.store(true, Ordering::Relaxed);
                    }
                } else if ui.button("모델 내려받기").clicked() {
                    self.start_download(ctx);
                }
            });
        }
        if let Some(s) = &self.dl_status {
            ui.small(s);
        }
    }

    fn file_table(&mut self, ui: &mut egui::Ui) {
        if self.lib.entries.is_empty() {
            ui.centered_and_justified(|ui| {
                ui.label(
                    RichText::new("PDF 파일이나 폴더를 여기에 끌어다 놓으세요\n(하위 폴더의 PDF도 모두 불러옵니다. 바로가기·심볼릭 링크는 건너뜁니다)")
                        .size(18.0)
                        .weak(),
                );
            });
            return;
        }
        let mut pick = None;
        TableBuilder::new(ui)
            .striped(true)
            .sense(egui::Sense::click())
            .column(Column::remainder().at_least(160.0).clip(true))
            .column(Column::exact(56.0))
            .column(Column::exact(70.0))
            .column(Column::exact(230.0))
            .column(Column::remainder().at_least(140.0).clip(true))
            .header(22.0, |mut h| {
                for t in ["파일 이름", "쪽 수", "크기", "상태", "탐지 종류"] {
                    h.col(|ui| {
                        ui.strong(t);
                    });
                }
            })
            .body(|body| {
                body.rows(22.0, self.lib.entries.len(), |mut row| {
                    let e = &self.lib.entries[row.index()];
                    row.set_selected(self.selected == Some(e.id));
                    row.col(|ui| {
                        let warn = e.damaged() || matches!(e.status, Status::Error(_));
                        let t = if warn {
                            format!("▲ {}", e.name())
                        } else {
                            e.name()
                        };
                        ui.label(t).on_hover_text(e.path.display().to_string());
                    });
                    row.col(|ui| {
                        ui.label(e.pages().map_or("-".into(), |p| p.to_string()));
                    });
                    row.col(|ui| {
                        ui.label(fmt_size(e.size));
                    });
                    row.col(|ui| {
                        let t = e.status_text();
                        let c = match &e.status {
                            Status::Error(_) => BAD,
                            Status::Done if t != "완료" => WARN,
                            Status::Done => GOOD,
                            Status::Scanned if e.damaged() => WARN,
                            _ => ui.visuals().text_color(),
                        };
                        let mut r = ui.colored_label(c, t);
                        if let Status::Error(m) = &e.status {
                            r = r.on_hover_text(m);
                        }
                        let _ = r;
                    });
                    row.col(|ui| {
                        ui.label(e.kinds_summary());
                    });
                    if row.response().clicked() {
                        pick = Some(e.id);
                    }
                });
            });
        if pick.is_some() {
            self.selected = pick;
        }
    }

    fn detail(&mut self, ui: &mut egui::Ui) {
        let Some(id) = self.selected else {
            ui.label("목록에서 파일을 고르면 탐지 내용이 여기에 보입니다.");
            return;
        };
        let Some(e) = self.lib.get_mut(id) else {
            return;
        };
        ui.horizontal(|ui| {
            ui.strong(e.name());
            ui.weak(e.path.display().to_string());
        });
        if let Status::Error(m) = &e.status {
            ui.colored_label(BAD, format!("오류: {m}"));
        }
        if let Some(d) = &e.done {
            let c = if d.residual > 0 || !d.missed_pages.is_empty() {
                WARN
            } else {
                GOOD
            };
            ui.colored_label(
                c,
                format!(
                    "저장: {} — 글자 {}개 삭제, 가림 상자 {}개, 이미지로 바꾼 쪽 {}, 재검사 {}건",
                    d.out.display(),
                    d.glyphs,
                    d.rects,
                    d.rasterized,
                    d.residual
                ),
            );
            if !d.missed_pages.is_empty() {
                ui.colored_label(
                    WARN,
                    format!(
                        "▲ 손상된 부분이 있어 개인정보를 놓쳤을 수 있습니다(쪽: {}). 결과를 눈으로 확인하세요.",
                        d.missed_pages
                            .iter()
                            .map(|p| if *p == 0 { "쪽 밖".into() } else { p.to_string() })
                            .collect::<Vec<_>>()
                            .join(", ")
                    ),
                );
            }
            if d.raster_failed > 0 {
                ui.colored_label(
                    WARN,
                    format!(
                        "▲ 이미지로 바꾸지 못한 쪽이 {}개 있습니다(그 쪽은 원래 모양/텍스트 가림 상태로 남음). 아래 경고를 확인하세요.",
                        d.raster_failed
                    ),
                );
            }
            warnings_list(ui, &d.warnings, "result");
        }
        let Some(s) = &mut e.scan else {
            if matches!(e.status, Status::Waiting) {
                ui.label("아직 검사하지 않았습니다. \"모두 검사\"를 누르세요.");
            }
            return;
        };
        for d in &s.damaged {
            ui.colored_label(
                WARN,
                format!(
                    "▲ 일부를 읽지 못했습니다(쪽 {}{}): {}",
                    d.page.map_or("밖".into(), |p| p.to_string()),
                    if d.unreadable { ", 쪽 전체" } else { "" },
                    d.message
                ),
            );
        }
        warnings_list(ui, &s.warnings, "scan");
        ui.horizontal(|ui| {
            ui.label(format!(
                "탐지 {}건 — 체크한 항목만 가립니다(내용은 별표로 가려 보입니다)",
                s.rows.len()
            ));
            if ui.small_button("모두 체크").clicked() {
                s.rows.iter_mut().for_each(|r| r.excluded = false);
            }
            if ui.small_button("모두 해제").clicked() {
                s.rows
                    .iter_mut()
                    .filter(|r| r.f.page > 0)
                    .for_each(|r| r.excluded = true);
            }
        });
        TableBuilder::new(ui)
            .striped(true)
            .column(Column::exact(60.0))
            .column(Column::exact(50.0))
            .column(Column::exact(130.0))
            .column(Column::exact(60.0))
            .column(Column::remainder().clip(true))
            .header(20.0, |mut h| {
                for t in ["가림", "쪽", "종류", "신뢰도", "내용"] {
                    h.col(|ui| {
                        ui.strong(t);
                    });
                }
            })
            .body(|body| {
                body.rows(20.0, s.rows.len(), |mut row| {
                    let r = &mut s.rows[row.index()];
                    row.col(|ui| {
                        let mut on = !r.excluded;
                        // 쪽 밖(page 0)의 숨은 글자는 항상 가린다
                        if ui
                            .add_enabled(r.f.page > 0, egui::Checkbox::without_text(&mut on))
                            .changed()
                        {
                            r.excluded = !on;
                        }
                    });
                    row.col(|ui| {
                        ui.label(if r.f.page == 0 {
                            "밖".into()
                        } else {
                            r.f.page.to_string()
                        });
                    });
                    row.col(|ui| {
                        ui.label(r.f.kind.label_ko());
                    });
                    row.col(|ui| {
                        ui.label(format!("{:.2}", r.f.confidence));
                    });
                    row.col(|ui| {
                        ui.monospace(mask_text(&r.f.text));
                    });
                });
            });
    }

    fn damaged_dialog(&mut self, ctx: &egui::Context) {
        let Some(d) = &mut self.dialog else {
            return;
        };
        let mut go = None;
        egui::Window::new("▲ 일부를 읽지 못했습니다")
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                ui.label("다음 파일은 손상되어 일부를 읽지 못했습니다. 계속할까요?");
                ui.label("읽은 부분은 가리고, 못 읽은 부분의 개인정보는 놓칠 수 있습니다(결과에 경고가 남습니다).");
                ui.add_space(4.0);
                egui::ScrollArea::vertical().max_height(140.0).show(ui, |ui| {
                    for (n, m) in &d.files {
                        ui.label(format!("• {n} — {m}"));
                    }
                });
                ui.add_space(6.0);
                ui.radio_value(&mut d.image, true, "손상된 쪽을 이미지로 바꿔 계속 (권장)");
                ui.radio_value(&mut d.image, false, "그대로 계속(읽은 부분만 가림)");
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if ui.button("계속").clicked() {
                        go = Some(true);
                    }
                    if ui.button("취소").clicked() {
                        go = Some(false);
                    }
                });
            });
        if let Some(yes) = go {
            let image = self.dialog.take().is_some_and(|d| d.image);
            if yes {
                self.run_redact(
                    ctx,
                    if image {
                        DamagedPolicy::Image
                    } else {
                        DamagedPolicy::Keep
                    },
                );
            }
        }
    }

    fn about_window(&mut self, ctx: &egui::Context) {
        let mut open = self.show_about;
        egui::Window::new("꼬리가림 (TailRedact) 정보")
            .open(&mut open)
            .default_width(600.0)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                egui::ScrollArea::vertical().max_height(560.0).show(ui, |ui| {
                    ui.label(format!("버전 {} · MIT 라이선스", env!("CARGO_PKG_VERSION")));
                    ui.label("PDF에서 개인정보를 찾아 글자 코드째로 지우는 도구입니다. 문서 내용은 기기 밖으로 나가지 않으며, 인터넷에 접속하는 곳은 'AI 인식 모델 내려받기' 버튼 하나뿐입니다.");
                    ui.separator();
                    ui.strong("AI 인식 모델 출처");
                    ui.label(model_attribution());
                    ui.separator();
                    ui.strong("글꼴");
                    ui.label("나눔고딕 Regular — Copyright (c) 2010 NHN Corporation, SIL Open Font License 1.1 (화면 표시와 글꼴이 없는 PDF를 이미지로 바꿀 때 사용).");
                    ui.separator();
                    ui.strong("오픈소스");
                    ui.label("lopdf, hayro(PDF 렌더러), egui/eframe, tract, tokenizers 등 — 전체 목록과 고지는 아래를 펼쳐 보세요.");
                    // 실행 파일 하나만 배포해도 고지가 따라가도록 전문을 넣어 둔다.
                    for (title, text) in [
                        ("LICENSE", include_str!("../../../LICENSE")),
                        ("NOTICE", include_str!("../../../NOTICE")),
                        (
                            "글꼴 라이선스 전문 (SIL OFL 1.1)",
                            include_str!("../../pdf/assets/OFL-NanumGothic.txt"),
                        ),
                        (
                            "THIRD_PARTY_LICENSES",
                            include_str!("../../../THIRD_PARTY_LICENSES.txt"),
                        ),
                    ] {
                        ui.collapsing(title, |ui| ui.label(text));
                    }
                });
            });
        self.show_about = open;
    }
}
