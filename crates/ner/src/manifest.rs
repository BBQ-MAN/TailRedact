//! 내려받을 수 있는 모델 목록(원 출처·고정 리비전·해시·라이선스). 모델 파일은 저장소에 넣지 않는다.

use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

pub struct FileSpec {
    /// 저장소 안 경로.
    pub remote: &'static str,
    /// 내려받아 저장할 이름.
    pub local: &'static str,
    pub sha256: &'static str,
}

pub struct ModelSpec {
    pub id: &'static str,
    pub repo: &'static str,
    /// 고정한 커밋 해시(원 출처의 `main` 시점).
    pub revision: &'static str,
    pub files: &'static [FileSpec],
    pub license: &'static str,
    pub summary: &'static str,
}

pub const DEFAULT_MODEL: &str = "koelectra-ko-pii";

pub const MODELS: &[ModelSpec] = &[ModelSpec {
    id: DEFAULT_MODEL,
    repo: "atonlee/koelectra-ko-pii-ner",
    revision: "1e75c01e707232401883cf364151bbe2e560c708",
    files: &[
        FileSpec { remote: "onnx/model.onnx", local: "model.onnx", sha256: "7794bdaa2daaa524d1e7f5e4f80e6b62c6fe3bf36d7a9175f4cd4c011837ddc3" },
        FileSpec { remote: "tokenizer.json", local: "tokenizer.json", sha256: "9bc85a2412ae3694bffac69cb152a9aafd59fd0357e540a343fa9daa62099c38" },
        FileSpec { remote: "config.json", local: "config.json", sha256: "65b1c2e17c4eb6d4f5be29e4374784a03c7b886229af948757e55f3b79444a23" },
    ],
    license: "Apache-2.0 (모델 카드). 베이스 KoELECTRA-small-v3: Apache-2.0(GitHub monologg/KoELECTRA). 학습 데이터: BCCard/pii-masking-openpii-finance·townboy/korean-pii-dataset(CC-BY-4.0 표기)",
    summary: "KoELECTRA-small 14M 파라미터, 59라벨 BIO, ONNX fp32 약 57MB",
}];

pub fn find(id: &str) -> Option<&'static ModelSpec> {
    MODELS.iter().find(|m| m.id == id)
}

/// 모델 저장 폴더: `TAILREDACT_MODEL_DIR` → `$XDG_CACHE_HOME/tailredact/models` → `$HOME/.cache/tailredact/models`.
pub fn models_root() -> PathBuf {
    if let Some(d) = std::env::var_os("TAILREDACT_MODEL_DIR") {
        return PathBuf::from(d);
    }
    let base = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))
        .unwrap_or_else(|| PathBuf::from(".cache"));
    base.join("tailredact").join("models")
}

pub fn model_dir(id: &str) -> PathBuf {
    models_root().join(id)
}

pub fn url(spec: &ModelSpec, f: &FileSpec) -> String {
    format!(
        "https://huggingface.co/{}/resolve/{}/{}",
        spec.repo, spec.revision, f.remote
    )
}

pub fn sha256_file(p: &Path) -> std::io::Result<String> {
    let mut h = Sha256::new();
    let mut f = std::fs::File::open(p)?;
    std::io::copy(&mut f, &mut h)?;
    Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// 폴더의 파일이 모두 있고 해시가 맞는지.
pub fn verify(spec: &ModelSpec, dir: &Path) -> Result<(), String> {
    for f in spec.files {
        let p = dir.join(f.local);
        let got = sha256_file(&p).map_err(|e| format!("{}: {e}", p.display()))?;
        if got != f.sha256 {
            return Err(format!(
                "{}: 해시 불일치(받은 파일이 손상됐거나 바뀜)",
                p.display()
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_model_is_listed_and_pinned() {
        let m = find(DEFAULT_MODEL).unwrap();
        assert_eq!(m.revision.len(), 40);
        assert!(
            m.files.iter().all(|f| f.sha256.len() == 64),
            "해시 자리표시자가 남아 있음"
        );
        assert!(url(m, &m.files[0]).contains(m.revision));
    }

    #[test]
    fn verify_detects_missing_and_bad_files() {
        let d = std::env::temp_dir().join(format!("tr-manifest-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let m = find(DEFAULT_MODEL).unwrap();
        assert!(verify(m, &d).is_err());
        for f in m.files {
            std::fs::write(d.join(f.local), "x").unwrap();
        }
        assert!(verify(m, &d).unwrap_err().contains("해시 불일치"));
    }
}
