//! `tailredact eval`: 평가 세트로 규칙만 vs 규칙+NER의 정밀도·재현율을 잰다.

use crate::common::DetectArgs;
use anyhow::Result;
use clap::Args;
use std::path::PathBuf;
use std::process::ExitCode;

#[derive(Args)]
pub struct EvalArgs {
    /// 평가 문장 파일(예: eval/ko_ner_eval.txt).
    pub file: PathBuf,
    /// 틀린 문장을 하나씩 보여 준다.
    #[arg(long)]
    pub verbose: bool,
    /// 번호류 평가 문장 파일(예: eval/ko_ids_eval.txt). 주면 번호류 표도 낸다.
    #[arg(long)]
    pub ids_file: Option<PathBuf>,
    #[command(flatten)]
    pub detect: DetectArgs,
}

#[cfg(not(feature = "ner"))]
pub fn run(_: EvalArgs) -> Result<ExitCode> {
    anyhow::bail!("이 빌드에는 NER이 들어 있지 않습니다. `cargo build --release --features ner`로 다시 빌드하세요")
}

#[cfg(feature = "ner")]
pub fn run(a: EvalArgs) -> Result<ExitCode> {
    use tailredact_core::{detect, Kind};
    use tailredact_ner::eval::{evaluate, parse, total, Mode};
    use tailredact_ner::merge;

    let samples = parse(&std::fs::read_to_string(&a.file)?);
    let ner = crate::detector::load_ner(&a.detect)?;
    let cfg = a.detect.config()?;
    let kinds = [Kind::Name, Kind::Address, Kind::Org];
    println!(
        "문장 {}개, 정답 {}개 (NER 점수 하한 {})",
        samples.len(),
        samples.iter().map(|s| s.gold.len()).sum::<usize>(),
        a.detect.ner_min_score
    );
    let mut ner_err = None;
    let mut predict = |which: &str, t: &str| {
        let rules = if which == "NER만" {
            vec![]
        } else {
            detect(t, &cfg)
        };
        let n = if which == "규칙만" {
            vec![]
        } else {
            ner.detect(t).unwrap_or_else(|e| {
                ner_err.get_or_insert(e.to_string());
                vec![]
            })
        };
        merge(rules, n, &cfg)
    };
    if a.verbose {
        for s in &samples {
            let m = predict("규칙+NER", &s.text);
            let cs: Vec<char> = s.text.chars().collect();
            let show = |v: Vec<(Kind, usize, usize)>| {
                v.iter()
                    .filter(|x| kinds.contains(&x.0))
                    .map(|x| format!("{}:{}", x.0.key(), cs[x.1..x.2].iter().collect::<String>()))
                    .collect::<Vec<_>>()
            };
            let (g, p) = (
                show(s.gold.clone()),
                show(m.iter().map(|x| (x.kind, x.start, x.end)).collect()),
            );
            if g != p {
                println!("  불일치 | {} | 정답 {g:?} | 예측 {p:?}", s.text);
            }
        }
    }
    println!(
        "{:<6} {:<9} | {:^15} | {:^15} | {:^15} | {:^20}",
        "기준", "방식", "이름", "주소", "기관명", "전체"
    );
    for (mode, mname) in [(Mode::Strict, "경계일치"), (Mode::Overlap, "겹침")] {
        for which in ["규칙만", "NER만", "규칙+NER"] {
            let mut f = |t: &str| predict(which, t);
            let by = evaluate(&samples, &mut f, &kinds, mode);
            let cell = |k: Kind| format!("P{:.2} R{:.2}", by[&k].precision(), by[&k].recall());
            let t = total(&by);
            println!(
                "{mname:<6} {which:<9} | {:^15} | {:^15} | {:^15} | P{:.3} R{:.3} F1 {:.3}",
                cell(Kind::Name),
                cell(Kind::Address),
                cell(Kind::Org),
                t.precision(),
                t.recall(),
                t.f1()
            );
        }
    }
    if let Some(f) = &a.ids_file {
        let ids = parse(&std::fs::read_to_string(f)?);
        let sner = tailredact_ner::Ner::load(
            &a.detect.model_dir.clone().unwrap_or_else(|| {
                tailredact_ner::manifest::model_dir(tailredact_ner::manifest::DEFAULT_MODEL)
            }),
            tailredact_ner::NerConfig {
                structured: true,
                min_score: a.detect.ner_min_score,
                ..Default::default()
            },
        )?;
        let is_id = |k: Kind| !matches!(k, Kind::Name | Kind::Address | Kind::Org);
        let all = tailredact_core::Config::default();
        println!(
            "\n번호류: 문장 {}개, 정답 {}개",
            ids.len(),
            ids.iter().map(|s| s.gold.len()).sum::<usize>()
        );
        if a.verbose {
            for smp in &ids {
                let cs: Vec<char> = smp.text.chars().collect();
                let p: Vec<String> = detect(&smp.text, &all)
                    .iter()
                    .filter(|x| is_id(x.kind))
                    .map(|x| {
                        format!(
                            "{}:{}",
                            x.kind.key(),
                            cs[x.start..x.end].iter().collect::<String>()
                        )
                    })
                    .collect();
                let g: Vec<String> = smp
                    .gold
                    .iter()
                    .map(|x| format!("id:{}", cs[x.1..x.2].iter().collect::<String>()))
                    .collect();
                if p.len() != g.len() {
                    println!("  규칙 불일치 | {} | 정답 {g:?} | 예측 {p:?}", smp.text);
                }
            }
        }
        println!("{:<6} {:<9} | {:^26}", "기준", "방식", "번호류 전체");
        for (mode, mname) in [(Mode::Strict, "경계일치"), (Mode::Overlap, "겹침")] {
            for which in ["규칙만", "NER만", "규칙+NER"] {
                let mut f = |t: &str| {
                    let rules = if which == "NER만" {
                        vec![]
                    } else {
                        detect(t, &all)
                    };
                    let n = if which == "규칙만" {
                        vec![]
                    } else {
                        sner.detect(t).unwrap_or_default()
                    };
                    let mut m = merge(rules, n, &all);
                    m.retain(|x| is_id(x.kind));
                    for x in &mut m {
                        x.kind = Kind::Rrn;
                    }
                    m
                };
                let by = evaluate(&ids, &mut f, &[Kind::Rrn], mode);
                let t = total(&by);
                println!(
                    "{mname:<6} {which:<9} | P{:.3} R{:.3} F1 {:.3}",
                    t.precision(),
                    t.recall(),
                    t.f1()
                );
            }
        }
    }
    if let Some(e) = ner_err {
        anyhow::bail!("NER 오류: {e}");
    }
    Ok(ExitCode::SUCCESS)
}
