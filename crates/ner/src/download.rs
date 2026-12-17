//! 모델 내려받기: 이 프로젝트에서 네트워크를 쓰는 유일한 코드. 사용자가 명시적으로 부를 때만 실행한다.
//! 고정 리비전의 URL에서 받고 SHA256이 맞지 않으면 파일을 버린다. 문서 내용은 보내지 않는다.

use crate::manifest::{model_dir, sha256_file, url, ModelSpec};
use crate::NerError;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// 진행 상황 알림.
pub enum Progress<'a> {
    /// 파일 하나를 시작(이름, 순번 1부터, 전체 개수).
    Start(&'a str, usize, usize),
    /// 받은 바이트(누적).
    Bytes(u64),
    /// 이미 있고 해시가 맞아 건너뜀.
    Skipped(&'a str),
    Done(&'a str),
}

const MAX_FILE: u64 = 400 << 20;

fn e(m: impl std::fmt::Display) -> NerError {
    NerError(m.to_string())
}

/// 모델을 내려받는다. `cancel`이 켜지면 중단하고 받던 파일은 지운다.
pub fn download(
    spec: &ModelSpec,
    cancel: &AtomicBool,
    on: &mut dyn FnMut(Progress),
) -> Result<PathBuf, NerError> {
    let dir = model_dir(spec.id);
    std::fs::create_dir_all(&dir).map_err(e)?;
    let total = spec.files.len();
    for (i, f) in spec.files.iter().enumerate() {
        let dest = dir.join(f.local);
        if dest.is_file() && sha256_file(&dest).ok().as_deref() == Some(f.sha256) {
            on(Progress::Skipped(f.local));
            continue;
        }
        on(Progress::Start(f.local, i + 1, total));
        let part = dest.with_extension("part");
        // 응답이 오지 않는 서버 앞에서 무기한 기다리지 않도록 시간 제한을 둔다.
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .timeout_connect(Some(Duration::from_secs(20)))
            .timeout_recv_response(Some(Duration::from_secs(60)))
            .timeout_recv_body(Some(Duration::from_secs(60)))
            .build()
            .into();
        let mut resp = agent
            .get(&url(spec, f))
            .call()
            .map_err(|x| e(format!("내려받기 실패: {}: {x}", f.remote)))?;
        let mut reader = resp.body_mut().as_reader().take(MAX_FILE);
        let mut out = std::fs::File::create(&part).map_err(e)?;
        let mut buf = vec![0u8; 1 << 16];
        let mut got = 0u64;
        // 중간에 어떤 오류로 끝나도 받던 파일은 남기지 않는다.
        let mut copy = || -> Result<(), NerError> {
            loop {
                if cancel.load(Ordering::Relaxed) {
                    return Err(e("취소했습니다"));
                }
                let n = reader.read(&mut buf).map_err(e)?;
                if n == 0 {
                    return Ok(());
                }
                out.write_all(&buf[..n]).map_err(e)?;
                got += n as u64;
                on(Progress::Bytes(got));
            }
        };
        let r = copy();
        drop(out);
        if let Err(x) = r {
            let _ = std::fs::remove_file(&part);
            return Err(x);
        }
        let sum = sha256_file(&part).map_err(e)?;
        if sum != f.sha256 {
            let _ = std::fs::remove_file(&part);
            return Err(e(format!(
                "{}: 해시가 다릅니다(기대 {}, 실제 {sum}). 받은 파일을 버렸습니다",
                f.local, f.sha256
            )));
        }
        std::fs::rename(&part, &dest).map_err(e)?;
        on(Progress::Done(f.local));
    }
    Ok(dir)
}
