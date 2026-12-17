//! `tailredact model ...`: NER 모델 목록·내려받기·검증. 네트워크를 쓰는 유일한 명령이다.

use anyhow::Result;
use clap::Subcommand;
use std::process::ExitCode;

#[derive(Subcommand)]
pub enum ModelCmd {
    /// 받을 수 있는 모델과 라이선스를 보여 준다.
    List,
    /// 모델을 내려받는다(이 명령만 인터넷에 접속한다. 문서 내용은 보내지 않는다).
    Download { id: Option<String> },
    /// 모델이 저장되는 폴더를 보여 준다.
    Path { id: Option<String> },
    /// 받은 파일의 해시를 확인한다.
    Verify { id: Option<String> },
}

#[cfg(not(feature = "ner"))]
pub fn run(_: ModelCmd) -> Result<ExitCode> {
    anyhow::bail!("이 빌드에는 NER이 들어 있지 않습니다. `cargo build --release --features ner`로 다시 빌드하세요")
}

#[cfg(feature = "ner")]
pub fn run(c: ModelCmd) -> Result<ExitCode> {
    use anyhow::{bail, Context};
    use tailredact_ner::download::Progress;
    use tailredact_ner::manifest::*;

    let spec_of = |id: &Option<String>| -> Result<&'static ModelSpec> {
        let id = id.as_deref().unwrap_or(DEFAULT_MODEL);
        find(id).with_context(|| format!("알 수 없는 모델: {id}"))
    };
    match c {
        ModelCmd::List => {
            for m in MODELS {
                println!(
                    "{}{}\n  {}\n  {}\n  (고정 리비전 {})",
                    m.id,
                    if m.id == DEFAULT_MODEL {
                        " (기본)"
                    } else {
                        ""
                    },
                    m.summary,
                    m.attribution(),
                    m.revision
                );
            }
        }
        ModelCmd::Path { id } => println!("{}", model_dir(spec_of(&id)?.id).display()),
        ModelCmd::Verify { id } => {
            let m = spec_of(&id)?;
            match verify(m, &model_dir(m.id)) {
                Ok(()) => println!("정상: {}", model_dir(m.id).display()),
                Err(e) => bail!("{e}"),
            }
        }
        ModelCmd::Download { id } => {
            let m = spec_of(&id)?;
            // 받기 전에 출처와 라이선스를 먼저 보여 준다.
            eprintln!("{}\n", m.attribution());
            let cancel = std::sync::atomic::AtomicBool::new(false);
            let dir = tailredact_ner::download::download(m, &cancel, &mut |p| match p {
                Progress::Start(f, i, n) => eprintln!("내려받는 중 ({i}/{n}): {f}"),
                Progress::Skipped(f) => println!("이미 있음: {f}"),
                Progress::Done(f) => println!("받음: {f}"),
                Progress::Bytes(_) => {}
            })
            .map_err(|e| anyhow::anyhow!("{e}"))?;
            println!("완료: {}", dir.display());
        }
    }
    Ok(ExitCode::SUCCESS)
}
