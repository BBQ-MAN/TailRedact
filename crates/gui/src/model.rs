//! GUI 뒤쪽(화면과 무관): 파일 목록·상태·옵션·작업 실행. 화면 코드는 `ui.rs`.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use tailredact_core::{Config, Kind, Match};
use tailredact_pdf::job::{self, DamagedPolicy, JobOptions, RasterMode, Selection};
use tailredact_pdf::scrub::ScrubOptions;
use tailredact_pdf::{Damage, Detector, Finding, Warning};

/// 화면 옵션. 기본값은 사용자 확정(2026-12-17): 이미지 변환 끔, AI 인식 끔, 메타데이터 정리 켬.
#[derive(Clone, PartialEq, Debug)]
pub struct Options {
    pub rasterize: bool,
    /// true면 모든 쪽, false면 가린 부분이 있는 쪽만.
    pub raster_all_pages: bool,
    pub dpi: u32,
    pub ai: bool,
    pub scrub: bool,
    pub kinds: BTreeSet<Kind>,
    pub min_confidence: f32,
    pub output: OutputDir,
}

#[derive(Clone, PartialEq, Debug)]
pub enum OutputDir {
    /// 원본 옆에 `이름.가림.pdf`.
    Beside,
    Folder(PathBuf),
}

impl Default for Options {
    fn default() -> Self {
        Options {
            rasterize: false,
            raster_all_pages: false,
            dpi: 150,
            ai: false,
            scrub: true,
            kinds: Config::default().enabled,
            min_confidence: 0.5,
            output: OutputDir::Beside,
        }
    }
}

impl Options {
    /// 탐지 결과에 영향을 주는 옵션이 같은지(다르면 이전 검사 결과는 버려야 한다).
    pub fn same_detection(&self, o: &Options) -> bool {
        self.kinds == o.kinds && self.min_confidence == o.min_confidence && self.ai == o.ai
    }

    pub fn config(&self) -> Config {
        Config {
            enabled: self.kinds.clone(),
            min_confidence: self.min_confidence,
            whitelist: Vec::new(),
        }
    }

    fn job(&self, damaged: DamagedPolicy) -> JobOptions {
        let keep = !self.scrub;
        JobOptions {
            raster: match (self.rasterize, self.raster_all_pages) {
                (false, _) => RasterMode::Off,
                (true, false) => RasterMode::FindingPages,
                (true, true) => RasterMode::AllPages,
            },
            dpi: self.dpi,
            damaged,
            scrub: ScrubOptions {
                metadata: !keep,
                attachments: !keep,
                annotations: !keep,
                bookmarks: !keep,
                structure: !keep,
            },
            ..Default::default()
        }
    }
}

/// 규칙 + (선택) NER. 여러 작업 스레드가 같이 쓰므로 NER은 잠금으로 보호한다.
pub struct GuiDetector {
    cfg: Config,
    #[cfg(feature = "ner")]
    ner: Option<Mutex<tailredact_ner::Ner>>,
    /// NER이 중간에 실패하면 조용히 규칙만으로 넘어가지 않고 오류로 끝내기 위한 기록.
    err: Mutex<Option<String>>,
}

impl GuiDetector {
    pub fn new(o: &Options) -> Result<GuiDetector, String> {
        #[cfg(feature = "ner")]
        let ner = if o.ai {
            use tailredact_ner::manifest::{model_dir, DEFAULT_MODEL};
            let n = tailredact_ner::Ner::load(&model_dir(DEFAULT_MODEL), Default::default())
                .map_err(|e| format!("AI 인식 모델을 열 수 없습니다: {e}"))?;
            Some(Mutex::new(n))
        } else {
            None
        };
        #[cfg(not(feature = "ner"))]
        if o.ai {
            return Err("이 빌드에는 AI 인식이 들어 있지 않습니다".into());
        }
        Ok(GuiDetector {
            cfg: o.config(),
            #[cfg(feature = "ner")]
            ner,
            err: Mutex::new(None),
        })
    }

    /// NER 오류(한 번 나면 계속 유지한다: 이후 파일들도 규칙만으로 처리된 것이므로 모두 실패로 본다).
    pub fn error(&self) -> Option<String> {
        self.err.lock().ok().and_then(|e| e.clone())
    }
}

impl Detector for GuiDetector {
    fn detect(&self, text: &str) -> Vec<Match> {
        let rules = tailredact_core::detect(text, &self.cfg);
        #[cfg(feature = "ner")]
        if let Some(n) = &self.ner {
            let r = match n.lock() {
                Ok(g) => g.detect(text).map_err(|e| e.to_string()),
                Err(_) => Err("NER 잠금 오류".into()),
            };
            return match r {
                Ok(found) => tailredact_ner::merge(rules, found, &self.cfg),
                Err(e) => {
                    match self.err.lock() {
                        Ok(mut g) => {
                            g.get_or_insert(e);
                        }
                        Err(p) => {
                            p.into_inner().get_or_insert(e);
                        }
                    }
                    rules
                }
            };
        }
        rules
    }
}

/// 모델이 내려받아져 있고 해시가 맞는지.
pub fn model_ready() -> bool {
    #[cfg(feature = "ner")]
    {
        use tailredact_ner::manifest::{find, model_dir, verify, DEFAULT_MODEL};
        find(DEFAULT_MODEL).is_some_and(|m| verify(m, &model_dir(m.id)).is_ok())
    }
    #[cfg(not(feature = "ner"))]
    false
}

pub fn ner_built_in() -> bool {
    cfg!(feature = "ner")
}

/// 모델 출처 표기(정보 창·내려받기 안내 공용).
pub fn model_attribution() -> String {
    #[cfg(feature = "ner")]
    {
        use tailredact_ner::manifest::{find, DEFAULT_MODEL};
        find(DEFAULT_MODEL).map_or_else(String::new, |m| m.attribution())
    }
    #[cfg(not(feature = "ner"))]
    String::from("이 빌드에는 AI 인식(NER) 모델 기능이 들어 있지 않습니다.")
}

// ───────────────────────── 목록 ─────────────────────────

#[derive(Clone, Debug, PartialEq)]
pub enum Status {
    Waiting,
    Scanning,
    /// 검사 끝(탐지 목록은 `scan`).
    Scanned,
    Redacting,
    Done,
    Error(String),
}

#[derive(Clone, Debug)]
pub struct FindingRow {
    pub f: Finding,
    /// 사용자가 "가리지 않음"으로 뺀 항목.
    pub excluded: bool,
}

#[derive(Clone, Debug, Default)]
pub struct ScanData {
    /// 검사 때 파일의 (크기, 수정 시각). 가리기 직전에 같은지 확인한다(검사 뒤 파일이 바뀌면 탐지 번호가 어긋난다).
    pub stamp: Option<(u64, Option<std::time::SystemTime>)>,
    pub pages: usize,
    pub rows: Vec<FindingRow>,
    pub warnings: Vec<Warning>,
    pub damaged: Vec<Damage>,
}

#[derive(Clone, Debug, Default)]
pub struct DoneInfo {
    pub out: PathBuf,
    pub glyphs: usize,
    pub rects: usize,
    pub rasterized: usize,
    /// 이미지로 바꾸지 못한 쪽 수(그 쪽은 텍스트 가림 상태 또는 원래 모양으로 남음).
    pub raster_failed: usize,
    pub residual: usize,
    pub warnings: Vec<Warning>,
    pub missed_pages: Vec<u32>,
}

#[derive(Clone, Debug)]
pub struct Entry {
    pub id: usize,
    pub path: PathBuf,
    /// 폴더로 불러온 경우 그 폴더(출력 폴더에 상대 경로를 보존하는 데 쓴다).
    pub root: Option<PathBuf>,
    pub size: u64,
    pub status: Status,
    pub scan: Option<ScanData>,
    pub done: Option<DoneInfo>,
}

impl Entry {
    pub fn name(&self) -> String {
        self.path.file_name().map_or_else(
            || self.path.display().to_string(),
            |n| n.to_string_lossy().into(),
        )
    }

    pub fn pages(&self) -> Option<usize> {
        self.scan.as_ref().map(|s| s.pages)
    }

    pub fn damaged(&self) -> bool {
        self.scan.as_ref().is_some_and(|s| !s.damaged.is_empty())
    }

    pub fn finding_count(&self) -> usize {
        self.scan.as_ref().map_or(0, |s| s.rows.len())
    }

    /// 표의 상태 칸 문구.
    pub fn status_text(&self) -> String {
        match &self.status {
            Status::Waiting => "대기".into(),
            Status::Scanning => "검사 중".into(),
            Status::Scanned if self.damaged() => {
                format!("손상 경고 · 탐지 {}건", self.finding_count())
            }
            Status::Scanned => format!("탐지 {}건", self.finding_count()),
            Status::Redacting => "가리는 중".into(),
            Status::Done => {
                let d = self.done.as_ref();
                if d.is_some_and(|d| d.residual > 0) {
                    "완료 · 재검사 잔존(확인 필요)".into()
                } else if d.is_some_and(|d| !d.missed_pages.is_empty()) {
                    "완료 · 손상 경고(놓쳤을 수 있음)".into()
                } else if d.is_some_and(|d| d.raster_failed > 0) {
                    "완료 · 이미지 변환 일부 실패".into()
                } else {
                    "완료".into()
                }
            }
            Status::Error(_) => "오류".into(),
        }
    }

    /// 탐지 종류 요약("주민등록번호 2 · 이메일 1").
    pub fn kinds_summary(&self) -> String {
        let Some(s) = &self.scan else {
            return String::new();
        };
        let mut c: Vec<(Kind, usize)> = Vec::new();
        for r in &s.rows {
            match c.iter_mut().find(|(k, _)| *k == r.f.kind) {
                Some(e) => e.1 += 1,
                None => c.push((r.f.kind, 1)),
            }
        }
        c.sort();
        c.iter()
            .map(|(k, n)| format!("{} {n}", k.label_ko()))
            .collect::<Vec<_>>()
            .join(" · ")
    }
}

#[derive(Default)]
pub struct Library {
    pub entries: Vec<Entry>,
    next: usize,
}

impl Library {
    /// 파일·폴더를 목록에 더한다(하위 폴더의 PDF 포함, 이미 있는 파일은 건너뜀). 더한 개수와 문제 목록을 돌려준다.
    pub fn add_paths(&mut self, paths: &[PathBuf]) -> (usize, Vec<String>) {
        let (mut added, mut problems) = (0, Vec::new());
        for p in paths {
            let root = std::fs::symlink_metadata(p)
                .ok()
                .filter(|m| m.is_dir())
                .map(|_| p.clone());
            let files = match job::collect_pdfs(p) {
                Ok(f) => f,
                Err(e) => {
                    problems.push(format!("{}: {e}", p.display()));
                    continue;
                }
            };
            if files.is_empty() {
                problems.push(format!("{}: PDF 파일이 없습니다", p.display()));
            }
            for f in files {
                if !f.extension().is_some_and(|x| x.eq_ignore_ascii_case("pdf")) {
                    problems.push(format!("{}: PDF가 아니어서 건너뜀", f.display()));
                    continue;
                }
                let key = std::fs::canonicalize(&f).unwrap_or_else(|_| f.clone());
                if self.entries.iter().any(|e| {
                    std::fs::canonicalize(&e.path).unwrap_or_else(|_| e.path.clone()) == key
                }) {
                    continue;
                }
                let size = std::fs::metadata(&f).map_or(0, |m| m.len());
                self.entries.push(Entry {
                    id: self.next,
                    path: f,
                    root: root.clone(),
                    size,
                    status: Status::Waiting,
                    scan: None,
                    done: None,
                });
                self.next += 1;
                added += 1;
            }
        }
        (added, problems)
    }

    pub fn get_mut(&mut self, id: usize) -> Option<&mut Entry> {
        self.entries.iter_mut().find(|e| e.id == id)
    }

    pub fn get(&self, id: usize) -> Option<&Entry> {
        self.entries.iter().find(|e| e.id == id)
    }

    /// 탐지 옵션이 바뀌었을 때: 이전 검사 결과(와 제외 표시)를 버리고 대기로 돌린다.
    pub fn invalidate_scans(&mut self) -> usize {
        let mut n = 0;
        for e in &mut self.entries {
            // 이미 가리기를 마친(Done) 파일은 그대로 둔다: 결과 기록을 지우면 같은 파일을 다시 가려 (2)가 늘어난다.
            if e.scan.is_some() && e.status == Status::Scanned {
                e.scan = None;
                e.done = None;
                e.status = Status::Waiting;
                n += 1;
            }
        }
        n
    }
}

// ───────────────────────── 출력 경로 ─────────────────────────

/// 출력 경로 후보. 원본 옆이면 `이름.가림.pdf`, 폴더 지정이면 그 안에(폴더로 불러온 파일은 폴더 이름부터 상대 경로 보존).
pub fn out_candidate(e: &Entry, dir: &OutputDir) -> PathBuf {
    let stem = e
        .path
        .file_stem()
        .map_or_else(|| "문서".to_string(), |s| s.to_string_lossy().into());
    let fname = format!("{stem}.가림.pdf");
    match dir {
        OutputDir::Beside => e.path.with_file_name(fname),
        OutputDir::Folder(d) => {
            let rel = e
                .root
                .as_ref()
                .and_then(|r| {
                    let base = r.file_name().map(PathBuf::from).unwrap_or_default();
                    e.path.strip_prefix(r).ok().map(|p| base.join(p))
                })
                .and_then(|p| p.parent().map(Path::to_path_buf))
                .unwrap_or_default();
            d.join(rel).join(fname)
        }
    }
}

/// 같은 이름이 이미 있으면 ` (2)`처럼 번호를 붙여 **절대 덮어쓰지 않는** 새 파일을 만들고(자리 확보) 그 경로를 돌려준다.
pub fn claim_unique(want: &Path) -> std::io::Result<PathBuf> {
    if let Some(d) = want.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(d)?;
    }
    let stem = want
        .file_stem()
        .map_or_else(String::new, |s| s.to_string_lossy().into());
    for n in 1..10_000 {
        let p = if n == 1 {
            want.to_path_buf()
        } else {
            want.with_file_name(format!("{stem} ({n}).pdf"))
        };
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&p)
        {
            Ok(_) => return Ok(p),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(std::io::Error::other("같은 이름의 파일이 너무 많습니다"))
}

// ───────────────────────── 작업 ─────────────────────────

pub enum Msg {
    Scanned(usize, Result<ScanData, String>),
    Redacted(usize, Result<DoneInfo, String>),
    /// 작업 묶음 하나가 끝남(취소 포함).
    RunEnded {
        cancelled: bool,
        error: Option<String>,
    },
}

/// 작업 스레드 수: 코어 수, 단 메모리를 아끼려 4개까지.
pub fn worker_count() -> usize {
    std::thread::available_parallelism()
        .map_or(1, |n| n.get())
        .clamp(1, 4)
}

pub struct ScanTask {
    pub id: usize,
    pub path: PathBuf,
}

pub struct RedactTask {
    pub entry: Entry,
    pub exclude: BTreeSet<usize>,
}

fn guarded<T>(f: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(f))
        .unwrap_or_else(|_| Err("내부 오류(패닉): 이 파일은 처리하지 못했습니다".into()))
}

fn stamp_of(p: &Path) -> Option<(u64, Option<std::time::SystemTime>)> {
    std::fs::metadata(p)
        .ok()
        .map(|m| (m.len(), m.modified().ok()))
}

fn scan_one(path: &Path, det: &GuiDetector, o: &Options) -> Result<ScanData, String> {
    let stamp = stamp_of(path);
    let bytes = std::fs::read(path).map_err(|e| format!("읽을 수 없음: {e}"))?;
    let rep = job::inspect(&bytes, det, &o.job(DamagedPolicy::Keep)).map_err(|e| e.to_string())?;
    if let Some(e) = det.error() {
        return Err(format!(
            "AI 인식 오류: {e} (결과를 신뢰할 수 없어 이 파일을 실패로 처리했습니다)"
        ));
    }
    Ok(ScanData {
        stamp,
        pages: rep.pages,
        rows: rep
            .findings
            .into_iter()
            .map(|f| FindingRow { f, excluded: false })
            .collect(),
        warnings: rep.warnings,
        damaged: rep.damaged,
    })
}

fn redact_one(
    t: &RedactTask,
    det: &GuiDetector,
    o: &Options,
    policy: DamagedPolicy,
) -> Result<DoneInfo, String> {
    // 검사한 뒤 파일이 바뀌었으면 탐지 번호(제외 표시)가 어긋나므로 진행하지 않는다.
    if let Some(s) = t.entry.scan.as_ref().and_then(|s| s.stamp) {
        if stamp_of(&t.entry.path) != Some(s) {
            return Err("검사한 뒤 파일이 바뀌었습니다. 다시 검사하세요".into());
        }
    }
    let bytes = std::fs::read(&t.entry.path).map_err(|e| format!("읽을 수 없음: {e}"))?;
    let out = job::redact(&bytes, det, &o.job(policy), &Selection::Auto, &t.exclude)
        .map_err(|e| e.to_string())?;
    if let Some(e) = det.error() {
        return Err(format!(
            "AI 인식 오류: {e} (결과를 신뢰할 수 없어 저장하지 않았습니다)"
        ));
    }
    // 새 이름 자리를 확보한 뒤 임시 파일에 써서 바꿔 넣는다(원본·기존 파일은 절대 덮어쓰지 않음).
    let want = out_candidate(&t.entry, &o.output);
    let dest = claim_unique(&want).map_err(|e| format!("저장 위치를 만들 수 없음: {e}"))?;
    if let Err(e) = job::write_atomic(&dest, &out.bytes) {
        let _ = std::fs::remove_file(&dest);
        return Err(format!("저장 실패: {e}"));
    }
    Ok(DoneInfo {
        out: dest,
        glyphs: out.glyphs_removed,
        rects: out.rects_drawn,
        rasterized: out.rasterized.len(),
        raster_failed: out.raster_failed.len(),
        residual: out.residual,
        missed_pages: out.possibly_missed().into_iter().collect(),
        warnings: out.warnings,
    })
}

/// 작업 큐를 스레드 몇 개로 나눠 처리한다. 취소하면 새 파일을 더 시작하지 않는다(진행 중인 파일은 끝까지).
fn run_pool<T: Send>(tasks: Vec<T>, cancel: &AtomicBool, work: impl Fn(T) + Sync) {
    let queue = Mutex::new(tasks.into_iter());
    std::thread::scope(|s| {
        for _ in 0..worker_count() {
            s.spawn(|| loop {
                if cancel.load(Ordering::Relaxed) {
                    break;
                }
                let Some(t) = queue.lock().ok().and_then(|mut q| q.next()) else {
                    break;
                };
                work(t);
            });
        }
    });
}

fn finish(
    det: &GuiDetector,
    cancel: &AtomicBool,
    tx: &mpsc::Sender<Msg>,
    repaint: &(impl Fn() + ?Sized),
) {
    let error = det
        .error()
        .map(|e| format!("AI 인식 오류: {e} (영향받은 파일은 실패로 표시했습니다)"));
    let _ = tx.send(Msg::RunEnded {
        cancelled: cancel.load(Ordering::Relaxed),
        error,
    });
    repaint();
}

fn fail(tx: &mpsc::Sender<Msg>, repaint: &(impl Fn() + ?Sized), e: String) {
    let _ = tx.send(Msg::RunEnded {
        cancelled: false,
        error: Some(e),
    });
    repaint();
}

/// 스레드 본문 전체를 패닉에서 지킨다: 패닉해도 `RunEnded`를 보내 화면이 영원히 "작업 중"으로 남지 않게 한다.
fn spawn_guarded(
    tx: mpsc::Sender<Msg>,
    repaint: Arc<dyn Fn() + Send + Sync>,
    body: impl FnOnce(&mpsc::Sender<Msg>, &(dyn Fn() + Send + Sync)) + Send + 'static,
) {
    std::thread::spawn(move || {
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| body(&tx, &*repaint)));
        if r.is_err() {
            fail(
                &tx,
                &*repaint,
                "내부 오류(패닉): 작업이 중단되었습니다".into(),
            );
        }
    });
}

/// 검사를 별도 스레드들에서 실행한다. 결과는 `tx`로 보내고 화면은 `repaint`로 깨운다.
pub fn spawn_scan(
    tasks: Vec<ScanTask>,
    o: Options,
    tx: mpsc::Sender<Msg>,
    cancel: Arc<AtomicBool>,
    repaint: impl Fn() + Send + Sync + 'static,
) {
    spawn_guarded(tx, Arc::new(repaint), move |tx, repaint| {
        let det = match GuiDetector::new(&o) {
            Ok(d) => d,
            Err(e) => return fail(tx, repaint, e),
        };
        run_pool(tasks, &cancel, |t| {
            let r = guarded(|| scan_one(&t.path, &det, &o));
            let _ = tx.send(Msg::Scanned(t.id, r));
            repaint();
        });
        finish(&det, &cancel, tx, repaint);
    });
}

pub fn spawn_redact(
    tasks: Vec<RedactTask>,
    o: Options,
    policy: DamagedPolicy,
    tx: mpsc::Sender<Msg>,
    cancel: Arc<AtomicBool>,
    repaint: impl Fn() + Send + Sync + 'static,
) {
    spawn_guarded(tx, Arc::new(repaint), move |tx, repaint| {
        let det = match GuiDetector::new(&o) {
            Ok(d) => d,
            Err(e) => return fail(tx, repaint, e),
        };
        run_pool(tasks, &cancel, |t| {
            let r = guarded(|| redact_one(&t, &det, &o, policy));
            let _ = tx.send(Msg::Redacted(t.entry.id, r));
            repaint();
        });
        finish(&det, &cancel, tx, repaint);
    });
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use tailredact_pdf::testgen::*;

    fn tmpdir(n: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("tr-gui-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn write_pdf(p: &Path, body: &str) {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(
            p,
            make_pdf(&[show_cid("F1", 12.0, 72.0, 700.0, body)], &Opts::default()),
        )
        .unwrap();
    }

    fn drain(rx: &mpsc::Receiver<Msg>) -> Vec<Msg> {
        let mut v = Vec::new();
        loop {
            let m = rx.recv_timeout(std::time::Duration::from_secs(60)).unwrap();
            let end = matches!(m, Msg::RunEnded { .. });
            v.push(m);
            if end {
                return v;
            }
        }
    }

    #[test]
    fn defaults_follow_user_decision() {
        let o = Options::default();
        assert!(
            !o.rasterize && !o.ai && o.scrub,
            "이미지 변환 끔·AI 끔·정리 켬"
        );
        assert_eq!(o.output, OutputDir::Beside);
        assert_eq!(o.job(DamagedPolicy::Keep).raster, RasterMode::Off);
    }

    #[test]
    fn folder_add_recurses_dedupes_and_reports_non_pdf() {
        let d = tmpdir("add");
        write_pdf(&d.join("a.pdf"), "전화 010-1234-5678");
        write_pdf(&d.join("sub/deep/b.PDF"), "전화 010-1234-5678");
        std::fs::write(d.join("memo.txt"), "x").unwrap();
        let mut lib = Library::default();
        let (n, problems) = lib.add_paths(std::slice::from_ref(&d));
        assert_eq!(n, 2, "하위 폴더 포함 PDF 2개: {:?}", lib.entries);
        assert!(problems.is_empty(), "{problems:?}");
        // 같은 폴더·같은 파일을 다시 끌어다 놓아도 중복되지 않는다
        assert_eq!(lib.add_paths(&[d.clone(), d.join("a.pdf")]).0, 0);
        // PDF가 아닌 파일은 알림만
        let (n, p) = lib.add_paths(&[d.join("memo.txt")]);
        assert_eq!(n, 0);
        assert!(p.iter().any(|m| m.contains("PDF가 아니")), "{p:?}");
    }

    #[test]
    fn output_names_never_overwrite_and_keep_relative_folders() {
        let d = tmpdir("names");
        write_pdf(&d.join("in/x/a.pdf"), "전화 010-1234-5678");
        let mut lib = Library::default();
        lib.add_paths(&[d.join("in")]);
        let e = lib.entries[0].clone();
        assert_eq!(
            out_candidate(&e, &OutputDir::Beside),
            d.join("in/x/a.가림.pdf")
        );
        let out = d.join("out");
        let want = out_candidate(&e, &OutputDir::Folder(out.clone()));
        assert_eq!(
            want,
            out.join("in/x/a.가림.pdf"),
            "폴더 이름부터 상대 경로 보존"
        );
        let p1 = claim_unique(&want).unwrap();
        let p2 = claim_unique(&want).unwrap();
        assert_ne!(p1, p2);
        assert!(p2.to_string_lossy().contains("(2)"));
    }

    #[test]
    fn scan_then_redact_with_exclusion_end_to_end_without_touching_original() {
        let d = tmpdir("e2e");
        let f = d.join("a.pdf");
        write_pdf(&f, "전화 010-1234-5678 메일 a@example.com");
        let before = std::fs::read(&f).unwrap();
        let mut lib = Library::default();
        lib.add_paths(std::slice::from_ref(&f));
        let o = Options::default();
        let (tx, rx) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        spawn_scan(
            vec![ScanTask {
                id: lib.entries[0].id,
                path: f.clone(),
            }],
            o.clone(),
            tx.clone(),
            cancel.clone(),
            || {},
        );
        let mut scan = None;
        for m in drain(&rx) {
            if let Msg::Scanned(_, r) = m {
                scan = Some(r.unwrap());
            }
        }
        let scan = scan.unwrap();
        assert_eq!(scan.rows.len(), 2, "{:?}", scan.rows);
        // 이메일 항목은 가리지 않음으로 제외한다
        let ex: BTreeSet<usize> = scan
            .rows
            .iter()
            .filter(|r| r.f.kind == Kind::Email)
            .map(|r| r.f.id)
            .collect();
        let mut e = lib.entries[0].clone();
        e.scan = Some(scan);
        spawn_redact(
            vec![RedactTask {
                entry: e,
                exclude: ex,
            }],
            o,
            DamagedPolicy::Refuse,
            tx,
            cancel,
            || {},
        );
        let mut done = None;
        for m in drain(&rx) {
            if let Msg::Redacted(_, r) = m {
                done = Some(r.unwrap());
            }
        }
        let done = done.unwrap();
        assert_eq!(done.out, d.join("a.가림.pdf"));
        assert_eq!(std::fs::read(&f).unwrap(), before, "원본은 그대로");
        let out = std::fs::read(&done.out).unwrap();
        let doc = tailredact_pdf::load(&out, None, &Default::default()).unwrap();
        let text = tailredact_pdf::extract_text(&doc, &Default::default())
            .unwrap()
            .concat();
        assert!(!text.contains("010-1234-5678"), "{text}");
        assert!(
            text.contains("a@example.com"),
            "제외한 항목은 남는다: {text}"
        );
        assert_eq!(done.residual, 1, "제외한 항목 1건이 재검사에서 보인다");
    }

    #[test]
    fn damaged_file_is_flagged_and_refused_until_user_chooses() {
        let d = tmpdir("dmg");
        let f = d.join("bad.pdf");
        let p = show_cid("F1", 12.0, 72.0, 700.0, "전화 010-1234-5678") + "(unterminated ";
        std::fs::write(&f, make_pdf(&[p], &Opts::default())).unwrap();
        let mut lib = Library::default();
        lib.add_paths(std::slice::from_ref(&f));
        let o = Options::default();
        let (tx, rx) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        spawn_scan(
            vec![ScanTask {
                id: 0,
                path: f.clone(),
            }],
            o.clone(),
            tx.clone(),
            cancel.clone(),
            || {},
        );
        let scan = drain(&rx)
            .into_iter()
            .find_map(|m| {
                if let Msg::Scanned(_, r) = m {
                    r.ok()
                } else {
                    None
                }
            })
            .unwrap();
        assert_eq!(scan.damaged.len(), 1);
        let mut e = lib.entries[0].clone();
        e.scan = Some(scan);
        e.status = Status::Scanned;
        assert!(
            e.status_text().starts_with("손상 경고"),
            "{}",
            e.status_text()
        );
        // 선택 전(Refuse)에는 진행하지 않는다
        spawn_redact(
            vec![RedactTask {
                entry: e.clone(),
                exclude: BTreeSet::new(),
            }],
            o.clone(),
            DamagedPolicy::Refuse,
            tx.clone(),
            cancel.clone(),
            || {},
        );
        let r = drain(&rx)
            .into_iter()
            .find_map(|m| {
                if let Msg::Redacted(_, r) = m {
                    Some(r)
                } else {
                    None
                }
            })
            .unwrap();
        assert!(r.unwrap_err().contains("손상"));
        assert!(!d.join("bad.가림.pdf").exists());
        // 이미지로 바꿔 계속
        spawn_redact(
            vec![RedactTask {
                entry: e,
                exclude: BTreeSet::new(),
            }],
            o,
            DamagedPolicy::Image,
            tx,
            cancel,
            || {},
        );
        let done = drain(&rx)
            .into_iter()
            .find_map(|m| {
                if let Msg::Redacted(_, r) = m {
                    r.ok()
                } else {
                    None
                }
            })
            .unwrap();
        assert_eq!(done.rasterized, 1);
        assert_eq!(done.missed_pages, vec![1], "놓쳤을 수 있음 표시");
    }

    #[test]
    fn file_changed_after_scan_is_refused_so_exclusions_cannot_misapply() {
        let d = tmpdir("changed");
        let f = d.join("a.pdf");
        write_pdf(&f, "전화 010-1234-5678");
        let mut lib = Library::default();
        lib.add_paths(std::slice::from_ref(&f));
        let o = Options::default();
        let (tx, rx) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        spawn_scan(
            vec![ScanTask {
                id: 0,
                path: f.clone(),
            }],
            o.clone(),
            tx.clone(),
            cancel.clone(),
            || {},
        );
        let scan = drain(&rx)
            .into_iter()
            .find_map(|m| {
                if let Msg::Scanned(_, r) = m {
                    r.ok()
                } else {
                    None
                }
            })
            .unwrap();
        // 검사 뒤에 파일이 바뀐다(다른 내용)
        write_pdf(&f, "전화 010-9999-8888 그리고 메일 a@example.com");
        let mut e = lib.entries[0].clone();
        e.scan = Some(scan);
        spawn_redact(
            vec![RedactTask {
                entry: e,
                exclude: BTreeSet::new(),
            }],
            o,
            DamagedPolicy::Refuse,
            tx,
            cancel,
            || {},
        );
        let r = drain(&rx)
            .into_iter()
            .find_map(|m| {
                if let Msg::Redacted(_, r) = m {
                    Some(r)
                } else {
                    None
                }
            })
            .unwrap();
        assert!(r.unwrap_err().contains("바뀌었"));
        assert!(!d.join("a.가림.pdf").exists());
    }

    /// 모델이 내려받아져 있을 때만 실제로 시험한다(없으면 건너뜀: 모델이 없어도 앱은 동작해야 하므로 그 경로는 다른 시험이 본다).
    #[cfg(feature = "ner")]
    #[test]
    fn ai_recognition_finds_unlabeled_name_across_worker_threads() {
        if !model_ready() {
            eprintln!("(모델 없음: 건너뜀)");
            return;
        }
        let d = tmpdir("ai");
        let mut ids = Vec::new();
        for i in 0..6 {
            let f = d.join(format!("n{i}.pdf"));
            write_pdf(&f, "어제 김민준 씨한테 연락해서 일정을 확인했다");
            ids.push(f);
        }
        let o = Options {
            ai: true,
            ..Options::default()
        };
        let (tx, rx) = mpsc::channel();
        let tasks = ids
            .iter()
            .enumerate()
            .map(|(id, p)| ScanTask {
                id,
                path: p.clone(),
            })
            .collect();
        spawn_scan(tasks, o, tx, Arc::new(AtomicBool::new(false)), || {});
        let mut hits = 0;
        for m in drain(&rx) {
            match m {
                Msg::Scanned(_, r) => {
                    let s = r.unwrap();
                    hits += s.rows.iter().filter(|r| r.f.kind == Kind::Name).count();
                }
                Msg::RunEnded { error, .. } => assert!(error.is_none(), "{error:?}"),
                Msg::Redacted(..) => {}
            }
        }
        assert_eq!(hits, 6, "6개 파일 모두에서 이름을 찾아야 함");
    }

    #[test]
    fn cancel_before_start_processes_nothing() {
        let d = tmpdir("cancel");
        let f = d.join("a.pdf");
        write_pdf(&f, "전화 010-1234-5678");
        let (tx, rx) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(true));
        spawn_scan(
            vec![ScanTask { id: 0, path: f }],
            Options::default(),
            tx,
            cancel,
            || {},
        );
        let msgs = drain(&rx);
        assert!(msgs.iter().all(|m| !matches!(m, Msg::Scanned(..))));
        assert!(matches!(
            msgs.last(),
            Some(Msg::RunEnded {
                cancelled: true,
                ..
            })
        ));
    }
}
