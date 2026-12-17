//! 규칙 + (선택) NER을 하나의 감지기로 합친다.

use crate::common::DetectArgs;
use anyhow::Result;
use std::cell::RefCell;
use tailredact_core::{Config, Match};
use tailredact_pdf::Detector;

pub struct Combined {
    cfg: Config,
    #[cfg(feature = "ner")]
    ner: Option<tailredact_ner::Ner>,
    err: RefCell<Option<String>>,
}

impl Combined {
    /// NER이 중간에 실패했으면 그 오류. 조용히 규칙만으로 넘어가면 개인정보를 놓치므로 호출 쪽이 반드시 확인한다.
    pub fn take_error(&self) -> Option<String> {
        self.err.borrow_mut().take()
    }
}

#[cfg(feature = "ner")]
pub fn load_ner(a: &DetectArgs) -> Result<tailredact_ner::Ner> {
    use tailredact_ner::manifest::{model_dir, DEFAULT_MODEL};
    let dir = a
        .model_dir
        .clone()
        .unwrap_or_else(|| model_dir(DEFAULT_MODEL));
    let cfg = tailredact_ner::NerConfig {
        min_score: a.ner_min_score,
        ..Default::default()
    };
    Ok(tailredact_ner::Ner::load(&dir, cfg)?)
}

pub fn build(a: &DetectArgs) -> Result<Combined> {
    let cfg = a.config()?;
    #[cfg(feature = "ner")]
    {
        let ner = if a.ner { Some(load_ner(a)?) } else { None };
        Ok(Combined {
            cfg,
            ner,
            err: RefCell::new(None),
        })
    }
    #[cfg(not(feature = "ner"))]
    {
        if a.ner {
            anyhow::bail!("이 빌드에는 NER이 들어 있지 않습니다. `cargo build --release --features ner`로 다시 빌드하세요");
        }
        Ok(Combined {
            cfg,
            err: RefCell::new(None),
        })
    }
}

impl Detector for Combined {
    fn detect(&self, text: &str) -> Vec<Match> {
        let rules = tailredact_core::detect(text, &self.cfg);
        #[cfg(feature = "ner")]
        if let Some(n) = &self.ner {
            return match n.detect(text) {
                Ok(found) => tailredact_ner::merge(rules, found, &self.cfg),
                Err(e) => {
                    self.err.borrow_mut().get_or_insert(e.to_string());
                    rules
                }
            };
        }
        rules
    }
}
