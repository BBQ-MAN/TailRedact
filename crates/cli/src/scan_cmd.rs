use crate::common::{damaged_hint, limits, DetectArgs};
use anyhow::{Context, Result};
use clap::Args;
use std::path::PathBuf;
use std::process::ExitCode;
use tailredact_core::mask_text;
use tailredact_pdf::{load, scan_document};

#[derive(Args)]
pub struct ScanArgs {
    /// 검사할 PDF.
    pub input: PathBuf,
    /// 표 대신 JSON 출력(검토 파일로 쓸 수 있음). 내용은 기본적으로 마스킹된다.
    #[arg(long)]
    pub json: bool,
    /// 원문을 그대로 출력(화면에 개인정보가 보임).
    #[arg(long)]
    pub show: bool,
    /// 하나라도 찾으면 종료 코드 1.
    #[arg(long)]
    pub fail_if_found: bool,
    #[command(flatten)]
    pub detect: DetectArgs,
}

pub fn run(a: ScanArgs) -> Result<ExitCode> {
    let det = crate::detector::build(&a.detect)?;
    let bytes =
        std::fs::read(&a.input).with_context(|| format!("읽을 수 없음: {}", a.input.display()))?;
    let lim = limits(&a.detect);
    let doc = load(&bytes, a.detect.password.as_deref(), &lim).map_err(damaged_hint)?;
    let mut rep = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        scan_document(&doc, &det, &lim)
    }))
    .map_err(|_| anyhow::anyhow!("내부 오류(패닉): 이 파일은 검사하지 못했습니다"))?
    .map_err(damaged_hint)?;
    if let Some(e) = det.take_error() {
        anyhow::bail!("NER 오류: {e}");
    }
    if !a.show {
        for f in &mut rep.findings {
            f.text = mask_text(&f.text);
        }
    }
    if a.json {
        println!("{}", serde_json::to_string_pretty(&rep)?);
    } else {
        print_table(&rep);
    }
    for w in &rep.warnings {
        match w.page {
            Some(p) => eprintln!("경고(쪽 {p}): {}", w.message),
            None => eprintln!("경고: {}", w.message),
        }
    }
    for d in &rep.damaged {
        eprintln!(
            "손상(쪽 {}): {}{} → 이 쪽의 개인정보를 놓쳤을 수 있습니다",
            d.page.map_or("밖".into(), |p| p.to_string()),
            if d.unreadable {
                "쪽 전체를 읽지 못함: "
            } else {
                ""
            },
            d.message
        );
    }
    Ok(if a.fail_if_found && !rep.findings.is_empty() {
        ExitCode::from(1)
    } else {
        ExitCode::SUCCESS
    })
}

fn print_table(rep: &tailredact_pdf::ScanReport) {
    println!(
        "{:>3}  {} {:>6}  {} 위치(pt)",
        "쪽",
        pad("종류", 14),
        "신뢰도",
        pad("내용", 24)
    );
    for f in &rep.findings {
        let r = f.rects.first();
        let pos = r.map_or(String::new(), |r| {
            format!("[{:.0},{:.0},{:.0},{:.0}]", r.x0, r.y0, r.x1, r.y1)
        });
        let more = if f.rects.len() > 1 {
            format!(" 외 {}줄", f.rects.len() - 1)
        } else {
            String::new()
        };
        println!(
            "{:>3}  {} {:>6.2}  {} {pos}{more}",
            f.page,
            pad(f.kind.label_ko(), 14),
            f.confidence,
            pad(&f.text, 24)
        );
    }
    println!("총 {}건 ({}쪽)", rep.findings.len(), rep.pages);
}

/// 한글은 터미널에서 2칸이라 폭을 맞추기 위해 보정한다.
fn pad(s: &str, width: usize) -> String {
    let w: usize = s.chars().map(|c| if c.is_ascii() { 1 } else { 2 }).sum();
    format!("{s}{}", " ".repeat(width.saturating_sub(w)))
}
