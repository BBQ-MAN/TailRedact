use crate::common::{collect_pdfs, damaged_hint, DamagedPages, DetectArgs};
use anyhow::{bail, Context, Result};
use clap::Args;
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use tailredact_pdf::job::{inspect, redact, DamagedPolicy, JobOptions, RasterMode, Selection};
use tailredact_pdf::redact::Plan;
use tailredact_pdf::scrub::ScrubOptions;
use tailredact_pdf::{Detector, Limits, Rect};

#[derive(clap::ValueEnum, Clone, Copy, PartialEq, Eq, Debug)]
pub enum RasterArg {
    /// 가린 부분이 있는 쪽만.
    Findings,
    /// 모든 쪽.
    All,
}

#[derive(Args)]
pub struct RedactArgs {
    /// 입력 PDF 또는 폴더(하위 PDF 전부).
    pub input: PathBuf,
    /// 출력 PDF(폴더 입력이면 출력 폴더).
    #[arg(short, long)]
    pub output: PathBuf,
    /// 검토 파일(JSON): 자동 감지 대신 이 파일의 사각형만 가린다. `scan --json` 결과를 고쳐 쓴다.
    #[arg(long)]
    pub review: Option<PathBuf>,
    /// 경고가 하나라도 있으면 종료 코드 3(글자 못 읽은 쪽, 지울 글자 없는 사각형 등을 놓치지 않으려면 권장).
    #[arg(long)]
    pub strict: bool,
    /// 이미 있는 출력 파일을 덮어쓴다.
    #[arg(long)]
    pub force: bool,
    /// 무엇을 가릴지만 보고하고 파일은 쓰지 않는다.
    #[arg(long)]
    pub dry_run: bool,
    /// 메타데이터(Info·XMP·썸네일) 제거를 하지 않는다.
    #[arg(long)]
    pub keep_metadata: bool,
    /// 첨부 파일·JavaScript 제거를 하지 않는다.
    #[arg(long)]
    pub keep_attachments: bool,
    /// 주석·양식 값 정리를 하지 않는다.
    #[arg(long)]
    pub keep_annotations: bool,
    /// 북마크·구조 트리 정리를 하지 않는다.
    #[arg(long)]
    pub keep_bookmarks: bool,
    /// 가린 뒤 쪽을 이미지로 바꿔 글꼴·글자 층·이미지 속 내용까지 남기지 않는다(기본 끔). 값: findings(기본)·all.
    #[arg(long, value_enum, num_args = 0..=1, default_missing_value = "findings")]
    pub rasterize: Option<RasterArg>,
    /// 이미지 변환 해상도(36~600, 기본 150).
    #[arg(long, default_value_t = 150)]
    pub dpi: u32,
    #[command(flatten)]
    pub detect: DetectArgs,
}

#[derive(Deserialize)]
struct ReviewFile {
    findings: Vec<ReviewItem>,
}

#[derive(Deserialize)]
struct ReviewItem {
    page: u32,
    rects: Vec<Rect>,
}

fn read_review(p: &Path) -> Result<Plan> {
    let t = std::fs::read_to_string(p)
        .with_context(|| format!("검토 파일을 읽을 수 없음: {}", p.display()))?;
    let r: ReviewFile = serde_json::from_str(&t)
        .context("검토 파일 형식 오류(`scan --json` 결과 형식이어야 함)")?;
    let mut plan: Plan = BTreeMap::new();
    for it in r.findings {
        plan.entry(it.page).or_default().extend(it.rects);
    }
    Ok(plan)
}

fn process(
    a: &RedactArgs,
    det: &dyn Detector,
    input: &Path,
    output: &Path,
    warned: &std::cell::Cell<bool>,
) -> Result<usize> {
    let bytes =
        std::fs::read(input).with_context(|| format!("읽을 수 없음: {}", input.display()))?;
    let opts = JobOptions {
        password: a.detect.password.clone(),
        limits: Limits::default(),
        scrub: ScrubOptions {
            metadata: !a.keep_metadata,
            attachments: !a.keep_attachments,
            annotations: !a.keep_annotations,
            bookmarks: !a.keep_bookmarks,
            structure: !a.keep_bookmarks,
        },
        raster: match a.rasterize {
            None => RasterMode::Off,
            Some(RasterArg::Findings) => RasterMode::FindingPages,
            Some(RasterArg::All) => RasterMode::AllPages,
        },
        dpi: a.dpi,
        damaged: match (a.detect.allow_damaged, a.detect.damaged_pages) {
            (false, _) => DamagedPolicy::Refuse,
            (true, DamagedPages::Keep) => DamagedPolicy::Keep,
            (true, DamagedPages::Image) => DamagedPolicy::Image,
        },
    };
    let sel = match &a.review {
        Some(r) => Selection::Plan(read_review(r)?),
        None => Selection::Auto,
    };
    if a.dry_run {
        let rep = inspect(&bytes, det, &opts).map_err(damaged_hint)?;
        let rects: usize = match &sel {
            Selection::Plan(p) => p.values().map(Vec::len).sum(),
            Selection::Auto => rep.findings.iter().map(|f| f.rects.len()).sum(),
        };
        for w in &rep.warnings {
            eprintln!("경고(쪽 {}): {}", w.page.unwrap_or(0), w.message);
            warned.set(true);
        }
        if !rep.damaged.is_empty() {
            warned.set(true);
            eprintln!(
                "손상: {}곳(--allow-damaged가 없으면 가리기는 중단됩니다)",
                rep.damaged.len()
            );
        }
        println!("[모의] {}: 가릴 영역 {rects}곳", input.display());
        return Ok(0);
    }
    let o = redact(&bytes, det, &opts, &sel, &BTreeSet::new()).map_err(damaged_hint)?;
    for w in &o.warnings {
        eprintln!("경고(쪽 {}): {}", w.page.unwrap_or(0), w.message);
        warned.set(true);
    }
    if !o.damaged.is_empty() {
        let pages: Vec<String> = o
            .possibly_missed()
            .iter()
            .map(|p| {
                if *p == 0 {
                    "쪽 밖".into()
                } else {
                    p.to_string()
                }
            })
            .collect();
        eprintln!(
            "⚠ 손상된 부분이 있어 개인정보를 놓쳤을 수 있습니다(쪽: {}). 결과를 사람이 확인하세요.",
            pages.join(", ")
        );
    }
    write_atomic(output, &o.bytes)?;
    println!(
        "{} → {}: 글자 {}개 삭제, 가림 상자 {}개, 정리(메타데이터 제거 {}, 첨부 {}, 주석·북마크 문자열 {}), 이미지로 바꾼 쪽 {}, 재검사 {}건",
        input.display(),
        output.display(),
        o.glyphs_removed,
        o.rects_drawn,
        o.scrub.info_removed as usize + o.scrub.metadata_keys_removed,
        o.scrub.attachments_removed,
        o.scrub.strings_masked,
        o.rasterized.len(),
        o.residual
    );
    Ok(o.residual)
}

/// 임시 파일에 쓰고 이름을 바꿔 중간 상태 파일이 남지 않게 한다.
fn write_atomic(path: &Path, data: &[u8]) -> Result<()> {
    if let Some(d) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(d)?;
    }
    let tmp = path.with_extension("pdf.tmp");
    std::fs::write(&tmp, data).with_context(|| format!("쓸 수 없음: {}", tmp.display()))?;
    std::fs::rename(&tmp, path).with_context(|| format!("저장 실패: {}", path.display()))?;
    Ok(())
}

pub fn run(a: RedactArgs) -> Result<ExitCode> {
    let combined = crate::detector::build(&a.detect)?;
    let det: &dyn Detector = &combined;
    let files = collect_pdfs(&a.input)?;
    if files.is_empty() {
        bail!("PDF 파일이 없습니다: {}", a.input.display());
    }
    let batch = a.input.is_dir();
    if batch && a.review.is_some() {
        bail!("--review는 파일 하나에만 쓸 수 있습니다");
    }
    let mut failed = 0;
    let mut residual = 0;
    let warned = std::cell::Cell::new(false);
    for f in &files {
        let out = if batch {
            a.output.join(f.strip_prefix(&a.input).unwrap_or(f))
        } else {
            a.output.clone()
        };
        if !a.dry_run {
            if std::fs::canonicalize(f).ok() == std::fs::canonicalize(&out).ok() && out.exists() {
                eprintln!("건너뜀: 입력과 출력이 같은 파일입니다 ({})", f.display());
                failed += 1;
                continue;
            }
            if out.exists() && !a.force {
                eprintln!(
                    "건너뜀: 이미 있습니다(--force로 덮어쓰기): {}",
                    out.display()
                );
                failed += 1;
                continue;
            }
        }
        // 파서가 적대적 입력에서 패닉해도 다른 파일 처리는 계속한다(그 파일은 실패로 계수)
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            process(&a, det, f, &out, &warned)
        }))
        .unwrap_or_else(|_| {
            Err(anyhow::anyhow!(
                "내부 오류(패닉): 이 파일은 처리하지 못했습니다"
            ))
        });
        match r {
            Ok(r) => residual += r,
            Err(e) => {
                eprintln!("실패 {}: {e:#}", f.display());
                failed += 1;
            }
        }
    }
    if let Some(e) = combined.take_error() {
        bail!("NER 오류: {e} (결과를 신뢰하지 마세요)");
    }
    if batch {
        println!("처리 {}개 중 실패 {}개", files.len(), failed);
    }
    if residual > 0 && a.review.is_some() {
        eprintln!("참고: 재검사에서 {residual}건이 남았습니다(검토 파일에서 제외한 항목이 아니라면 확인하세요).");
    }
    Ok(if failed > 0 {
        ExitCode::from(2)
    } else if residual > 0 && a.review.is_none() {
        eprintln!("재검사에서 {residual}건이 남았습니다. 결과를 신뢰하지 마세요.");
        ExitCode::from(3)
    } else if a.strict && warned.get() {
        eprintln!("--strict: 경고가 있어 종료 코드 3");
        ExitCode::from(3)
    } else {
        ExitCode::SUCCESS
    })
}
