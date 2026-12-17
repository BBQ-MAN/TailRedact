//! 명령 공통 옵션과 설정 만들기.

use anyhow::{bail, Context, Result};
use clap::Args;
use std::collections::BTreeSet;
use std::path::Path;
use tailredact_core::{Config, Kind};

#[derive(clap::ValueEnum, Clone, Copy, PartialEq, Eq, Debug)]
pub enum DamagedPages {
    Image,
    Keep,
}

#[derive(Args, Clone)]
pub struct DetectArgs {
    /// 이 종류만 사용(쉼표 구분). 예: rrn,mobile,email
    #[arg(long, value_delimiter = ',')]
    pub only: Vec<String>,
    /// 이 종류는 끈다(쉼표 구분).
    #[arg(long, value_delimiter = ',')]
    pub disable: Vec<String>,
    /// 이 신뢰도 미만은 버린다(0~1).
    #[arg(long, default_value_t = 0.5)]
    pub min_confidence: f32,
    /// 화이트리스트 파일(한 줄에 값 하나, # 주석). 일치하는 탐지는 건너뛴다.
    #[arg(long)]
    pub whitelist: Option<std::path::PathBuf>,
    /// 손상된 PDF를 만나도 중단하지 않고 읽을 수 있는 부분만 처리한다(결과에 "놓쳤을 수 있음" 경고가 남는다).
    #[arg(long)]
    pub allow_damaged: bool,
    /// `--allow-damaged`일 때 손상된 쪽 처리: image(이미지로 바꿈, 권장) 또는 keep(그대로 둠).
    #[arg(long, value_enum, default_value_t = DamagedPages::Image)]
    pub damaged_pages: DamagedPages,
    /// 비밀번호가 걸린 PDF의 비밀번호.
    #[arg(long)]
    pub password: Option<String>,
    /// NER 모델로 이름·주소·기관명도 찾는다(`--features ner` 빌드 + `model download` 필요).
    #[arg(long)]
    pub ner: bool,
    /// NER 모델 폴더(기본: 내려받은 위치).
    #[arg(long)]
    pub model_dir: Option<std::path::PathBuf>,
    /// NER 결과 중 이 점수 미만은 버린다.
    #[arg(long, default_value_t = 0.7)]
    pub ner_min_score: f32,
}

fn parse_kinds(v: &[String]) -> Result<BTreeSet<Kind>> {
    v.iter()
        .map(|s| s.trim().parse::<Kind>().map_err(anyhow::Error::msg))
        .collect()
}

pub fn read_whitelist(p: &Path) -> Result<Vec<String>> {
    let t = std::fs::read_to_string(p)
        .with_context(|| format!("화이트리스트를 읽을 수 없음: {}", p.display()))?;
    Ok(t.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(String::from)
        .collect())
}

impl DetectArgs {
    pub fn config(&self) -> Result<Config> {
        let mut cfg = Config::default();
        if !self.only.is_empty() {
            cfg.enabled = parse_kinds(&self.only)?;
        }
        for k in parse_kinds(&self.disable)? {
            cfg.enabled.remove(&k);
        }
        if !(0.0..=1.0).contains(&self.min_confidence) {
            bail!("--min-confidence는 0~1 사이여야 합니다");
        }
        cfg.min_confidence = self.min_confidence;
        if let Some(p) = &self.whitelist {
            cfg.whitelist = read_whitelist(p)?;
        }
        Ok(cfg)
    }
}

/// 파일이면 그 파일, 폴더면 하위의 `.pdf`를 정렬해서 모은다(심볼릭 링크는 따라가지 않음).
pub fn collect_pdfs(p: &Path) -> Result<Vec<std::path::PathBuf>> {
    let md =
        std::fs::symlink_metadata(p).with_context(|| format!("읽을 수 없음: {}", p.display()))?;
    if md.is_file() {
        return Ok(vec![p.to_path_buf()]);
    }
    let mut out = Vec::new();
    let mut stack = vec![p.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d)
            .with_context(|| format!("폴더를 읽을 수 없음: {}", d.display()))?
        {
            let e = e?;
            let t = e.file_type()?;
            let path = e.path();
            if t.is_dir() {
                stack.push(path);
            } else if t.is_file()
                && path
                    .extension()
                    .is_some_and(|x| x.eq_ignore_ascii_case("pdf"))
            {
                out.push(path);
            }
        }
    }
    out.sort();
    Ok(out)
}

/// 손상 허용 여부에 따른 한도(관대한 해석).
pub fn limits(a: &DetectArgs) -> tailredact_pdf::Limits {
    tailredact_pdf::Limits {
        lenient: a.allow_damaged,
        ..Default::default()
    }
}

/// 엄격 해석 실패에 붙일 안내.
pub fn damaged_hint(e: tailredact_pdf::Error) -> anyhow::Error {
    let m = e.to_string();
    if matches!(
        e,
        tailredact_pdf::Error::Pdf(_) | tailredact_pdf::Error::Damaged(_)
    ) {
        anyhow::anyhow!("{m}\n  → 손상된 PDF일 수 있습니다. 읽을 수 있는 부분만 처리하려면 --allow-damaged를 주세요(놓친 부분은 결과에 경고로 남습니다).")
    } else {
        anyhow::Error::new(e)
    }
}
