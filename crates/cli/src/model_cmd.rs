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
    use std::io::{Read, Write};
    use tailredact_ner::manifest::*;

    let spec_of = |id: &Option<String>| -> Result<&'static ModelSpec> {
        let id = id.as_deref().unwrap_or(DEFAULT_MODEL);
        find(id).with_context(|| format!("알 수 없는 모델: {id}"))
    };
    match c {
        ModelCmd::List => {
            for m in MODELS {
                println!(
                    "{}{}\n  출처: https://huggingface.co/{} @ {}\n  {}\n  라이선스: {}",
                    m.id,
                    if m.id == DEFAULT_MODEL {
                        " (기본)"
                    } else {
                        ""
                    },
                    m.repo,
                    m.revision,
                    m.summary,
                    m.license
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
            let dir = model_dir(m.id);
            std::fs::create_dir_all(&dir)?;
            eprintln!("모델을 내려받습니다: {} (라이선스: {})", m.repo, m.license);
            for f in m.files {
                let dest = dir.join(f.local);
                if dest.is_file() && sha256_file(&dest).ok().as_deref() == Some(f.sha256) {
                    println!("이미 있음: {}", f.local);
                    continue;
                }
                let part = dest.with_extension("part");
                let mut resp = ureq::get(&url(m, f))
                    .call()
                    .with_context(|| format!("내려받기 실패: {}", f.remote))?;
                let mut reader = resp.body_mut().as_reader().take(400 << 20);
                let mut out = std::fs::File::create(&part)?;
                let mut buf = vec![0u8; 1 << 16];
                loop {
                    let n = reader.read(&mut buf)?;
                    if n == 0 {
                        break;
                    }
                    out.write_all(&buf[..n])?;
                }
                drop(out);
                let got = sha256_file(&part)?;
                if got != f.sha256 {
                    let _ = std::fs::remove_file(&part);
                    bail!(
                        "{}: 해시가 다릅니다(기대 {}, 실제 {got}). 받은 파일을 버렸습니다",
                        f.local,
                        f.sha256
                    );
                }
                std::fs::rename(&part, &dest)?;
                println!("받음: {}", f.local);
            }
            println!("완료: {}", dir.display());
        }
    }
    Ok(ExitCode::SUCCESS)
}
