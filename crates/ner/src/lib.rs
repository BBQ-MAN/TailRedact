//! 꼬리가림 NER: 가벼운 토큰 분류 모델(ONNX)로 규칙이 못 잡는 이름·주소·기관명을 찾는다.
//!
//! 추론은 순수 Rust `tract`, 토큰화는 `tokenizers`라 동적 라이브러리가 필요 없다.
//! 모델 파일은 저장소에 넣지 않고 `tailredact model download`로 받는다([`manifest`]).

#[cfg(feature = "download")]
pub mod download;
pub mod eval;
pub mod manifest;

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use tailredact_core::{Kind, Match};
use tokenizers::Tokenizer;
use tract_onnx::prelude::*;

#[cfg(test)]
mod tests {
    use super::*;

    fn name(t: &str) -> Match {
        Match {
            kind: Kind::Name,
            confidence: 0.9,
            start: 0,
            end: t.chars().count(),
            text: t.into(),
        }
    }

    #[test]
    fn particle_stripped_only_when_long_and_not_compound_surname() {
        let mut a = name("박준서는");
        strip_particle(&mut a);
        assert_eq!((a.text.as_str(), a.end), ("박준서", 3));
        let mut b = name("김지은"); // 3글자: 그대로
        strip_particle(&mut b);
        assert_eq!(b.text, "김지은");
        let mut c = name("남궁지은"); // 겹성씨: 그대로
        strip_particle(&mut c);
        assert_eq!(c.text, "남궁지은");
    }

    #[test]
    fn label_mapping() {
        assert_eq!(kind_for_label("B-NAME"), Some(Kind::Name));
        assert_eq!(kind_for_label("I-ORGANIZATION"), Some(Kind::Org));
        assert_eq!(kind_for_label("B-PLACE"), None);
        assert_eq!(kind_for_label("O"), None);
    }
}

#[derive(Debug, thiserror::Error)]
#[error("NER 오류: {0}")]
pub struct NerError(pub String);

fn err(e: impl std::fmt::Display) -> NerError {
    NerError(e.to_string())
}

type Plan = Arc<TypedSimplePlan>;

/// 모델이 내는 라벨 이름 → 꼬리가림 종류. 구조화된 번호류(전화·주민번호 등)는 규칙이 더 정확해 쓰지 않는다.
pub fn kind_for_label(label: &str) -> Option<Kind> {
    let name = label
        .strip_prefix("B-")
        .or_else(|| label.strip_prefix("I-"))?;
    match name {
        "PERSON" | "NAME" => Some(Kind::Name),
        "ADDRESS" => Some(Kind::Address),
        "ORG" | "ORGANIZATION" => Some(Kind::Org),
        _ => None,
    }
}

/// 번호류까지 포함한 대응(평가용). 운영에서는 체크섬을 보는 규칙이 더 정확해 쓰지 않는다.
pub fn kind_for_label_all(label: &str) -> Option<Kind> {
    if let Some(k) = kind_for_label(label) {
        return Some(k);
    }
    let name = label
        .strip_prefix("B-")
        .or_else(|| label.strip_prefix("I-"))?;
    match name {
        "RRN" => Some(Kind::Rrn),
        "ALIEN_ID" => Some(Kind::Arn),
        "PHONE" => Some(Kind::Mobile),
        "EMAIL" => Some(Kind::Email),
        "CARD_NUMBER" => Some(Kind::Card),
        "ACCOUNT_NUMBER" => Some(Kind::Account),
        "PASSPORT" => Some(Kind::Passport),
        "DRIVER_LICENSE" => Some(Kind::License),
        "IP_ADDRESS" => Some(Kind::Ip),
        "VEHICLE_NUMBER" => Some(Kind::Vehicle),
        "BIRTHDATE" => Some(Kind::Birthdate),
        _ => None,
    }
}

pub struct NerConfig {
    /// true면 번호류 라벨도 내보낸다(평가용).
    pub structured: bool,
    /// 이 점수 미만의 개체는 버린다.
    pub min_score: f32,
    /// 한 번에 모델에 넣는 최대 글자 수(긴 줄은 공백에서 자른다).
    pub max_chunk_chars: usize,
}

impl Default for NerConfig {
    fn default() -> Self {
        NerConfig {
            structured: false,
            min_score: 0.7,
            max_chunk_chars: 200,
        }
    }
}

pub struct Ner {
    tok: Tokenizer,
    labels: Vec<String>,
    onnx: PathBuf,
    n_inputs: usize,
    plans: RefCell<HashMap<usize, Plan>>,
    pub cfg: NerConfig,
}

const BUCKETS: [usize; 5] = [32, 64, 128, 256, 512];

fn find_onnx(dir: &Path) -> Option<PathBuf> {
    ["model.onnx", "model_int8.onnx", "model_fp32.onnx"]
        .iter()
        .map(|n| dir.join(n))
        .find(|p| p.is_file())
}

impl Ner {
    /// 모델 폴더(`model.onnx`, `tokenizer.json`, `config.json`)를 읽는다.
    pub fn load(dir: &Path, cfg: NerConfig) -> Result<Ner, NerError> {
        let onnx = find_onnx(dir).ok_or_else(|| {
            NerError(format!(
                "{}에 model.onnx가 없습니다. `tailredact model download`로 받으세요",
                dir.display()
            ))
        })?;
        let tok = Tokenizer::from_file(dir.join("tokenizer.json")).map_err(err)?;
        let conf: serde_json::Value =
            serde_json::from_slice(&std::fs::read(dir.join("config.json")).map_err(err)?)
                .map_err(err)?;
        let id2label = conf
            .get("id2label")
            .and_then(|v| v.as_object())
            .ok_or_else(|| NerError("config.json에 id2label이 없습니다".into()))?;
        let mut labels = vec![String::new(); id2label.len()];
        for (k, v) in id2label {
            let i: usize = k.parse().map_err(err)?;
            *labels
                .get_mut(i)
                .ok_or_else(|| NerError("id2label 번호가 이상합니다".into()))? =
                v.as_str().unwrap_or("O").to_string();
        }
        let model = tract_onnx::onnx().model_for_path(&onnx).map_err(err)?;
        let n_inputs = model.input_outlets().map_err(err)?.len();
        let ner = Ner {
            tok,
            labels,
            onnx,
            n_inputs,
            plans: RefCell::new(HashMap::new()),
            cfg,
        };
        ner.run_bucket(&[1, 2], 32).map(|_| ())?; // 시험 추론: 모델이 깨졌으면 여기서 드러난다
        Ok(ner)
    }

    fn plan(&self, bucket: usize) -> Result<(), NerError> {
        if self.plans.borrow().contains_key(&bucket) {
            return Ok(());
        }
        let mut m = tract_onnx::onnx().model_for_path(&self.onnx).map_err(err)?;
        for i in 0..self.n_inputs {
            m.set_input_fact(
                i,
                InferenceFact::dt_shape(i64::datum_type(), tvec![1, bucket]),
            )
            .map_err(err)?;
        }
        let plan = m
            .into_optimized()
            .map_err(err)?
            .into_runnable()
            .map_err(err)?;
        self.plans.borrow_mut().insert(bucket, plan);
        Ok(())
    }

    /// 토큰 번호열을 버킷 길이로 채워 돌리고 (토큰별 라벨 번호, 확률)을 돌려준다.
    fn run_bucket(&self, ids: &[u32], bucket: usize) -> Result<Vec<(usize, f32)>, NerError> {
        self.plan(bucket)?;
        let plans = self.plans.borrow();
        let plan = plans
            .get(&bucket)
            .ok_or_else(|| NerError("계획 없음".into()))?;
        let mk = |f: &dyn Fn(usize) -> i64| -> Result<TValue, NerError> {
            let v: Vec<i64> = (0..bucket).map(f).collect();
            Ok(Tensor::from_shape(&[1, bucket], &v).map_err(err)?.into())
        };
        let ids_t = mk(&|i| ids.get(i).map_or(0, |&x| x as i64))?;
        let mask_t = mk(&|i| i64::from(i < ids.len()))?;
        let type_t = mk(&|_| 0)?;
        let inputs: TVec<TValue> = match self.n_inputs {
            1 => tvec![ids_t],
            2 => tvec![ids_t, mask_t],
            _ => tvec![ids_t, mask_t, type_t],
        };
        let out = plan.run(inputs).map_err(err)?;
        let logits = out[0].to_plain_array_view::<f32>().map_err(err)?;
        let c = logits.shape()[2];
        let mut res = Vec::with_capacity(ids.len());
        for t in 0..ids.len().min(bucket) {
            let row: Vec<f32> = (0..c).map(|j| logits[[0, t, j]]).collect();
            let max = row.iter().cloned().fold(f32::MIN, f32::max);
            let sum: f32 = row.iter().map(|x| (x - max).exp()).sum();
            let (best, _) =
                row.iter()
                    .enumerate()
                    .fold((0, f32::MIN), |a, (i, &x)| if x > a.1 { (i, x) } else { a });
            res.push((best, 1.0 / sum)); // exp(max-max)/sum
        }
        Ok(res)
    }

    /// 텍스트 한 조각(보통 한 줄)의 개체를 찾는다. 오프셋은 조각 안 글자 단위.
    fn spans_in_chunk(&self, text: &str) -> Result<Vec<Match>, NerError> {
        let enc = self.tok.encode(text, true).map_err(err)?;
        let n = enc.get_ids().len().min(*BUCKETS.last().unwrap_or(&512));
        let bucket = BUCKETS.iter().copied().find(|&b| b >= n).unwrap_or(512);
        let preds = self.run_bucket(&enc.get_ids()[..n], bucket)?;
        let offsets = enc.get_offsets();
        // 바이트 오프셋 → 글자 오프셋
        let b2c: Vec<usize> = {
            let mut v = Vec::with_capacity(text.len() + 1);
            for (i, c) in text.chars().enumerate() {
                v.extend(std::iter::repeat_n(i, c.len_utf8()));
            }
            v.push(text.chars().count());
            v
        };
        let mut out: Vec<Match> = Vec::new();
        let mut cur: Option<(Kind, usize, usize, f32, usize)> = None; // 종류, 시작, 끝, 점수합, 토큰수
        let flush = |cur: &mut Option<(Kind, usize, usize, f32, usize)>, out: &mut Vec<Match>| {
            if let Some((k, s, e, sum, cnt)) = cur.take() {
                let score = sum / cnt.max(1) as f32;
                if score >= self.cfg.min_score && s < e {
                    out.push(Match {
                        kind: k,
                        confidence: score,
                        start: s,
                        end: e,
                        text: text.chars().skip(s).take(e - s).collect(),
                    });
                }
            }
        };
        for (t, &(li, p)) in preds.iter().enumerate() {
            let (bs, be) = offsets[t];
            if bs == be {
                continue; // [CLS]/[SEP] 등 특수 토큰
            }
            let (cs, ce) = (b2c[bs.min(b2c.len() - 1)], b2c[be.min(b2c.len() - 1)]);
            let label = self.labels.get(li).map_or("O", String::as_str);
            match if self.cfg.structured {
                kind_for_label_all(label)
            } else {
                kind_for_label(label)
            } {
                Some(k) => {
                    let begins = label.starts_with("B-");
                    match cur {
                        Some((ck, _, ref mut e, ref mut sum, ref mut cnt))
                            if ck == k && !begins =>
                        {
                            *e = ce;
                            *sum += p;
                            *cnt += 1;
                        }
                        _ => {
                            flush(&mut cur, &mut out);
                            cur = Some((k, cs, ce, p, 1));
                        }
                    }
                }
                None => flush(&mut cur, &mut out),
            }
        }
        flush(&mut cur, &mut out);
        for m in &mut out {
            strip_particle(m);
        }
        Ok(out)
    }

    /// 쪽 텍스트 전체에서 이름·주소·기관명을 찾는다. 줄 단위로 나눠 넣고 오프셋을 되돌린다.
    pub fn detect(&self, text: &str) -> Result<Vec<Match>, NerError> {
        let mut out = Vec::new();
        let mut base = 0usize;
        for line in text.split('\n') {
            let chars: Vec<char> = line.chars().collect();
            let mut i = 0;
            while i < chars.len() {
                let mut j = (i + self.cfg.max_chunk_chars).min(chars.len());
                if j < chars.len() {
                    if let Some(sp) = chars[i..j].iter().rposition(|c| *c == ' ') {
                        if sp > 0 {
                            j = i + sp;
                        }
                    }
                }
                let piece: String = chars[i..j].iter().collect();
                if piece.chars().any(|c| !c.is_whitespace()) {
                    for mut m in self.spans_in_chunk(&piece)? {
                        m.start += base + i;
                        m.end += base + i;
                        out.push(m);
                    }
                }
                i = j.max(i + 1);
            }
            base += chars.len() + 1;
        }
        Ok(out)
    }
}

/// 이름 끝에 붙은 조사 한 글자(은·는·가·를·을·의·와·과·도·께)를 뗀다.
/// 4글자 이상일 때만(3글자 이름의 끝 글자가 '은'·'도'인 경우를 지키려고), 겹성씨로 시작하는 이름은 건드리지 않는다.
fn strip_particle(m: &mut Match) {
    const COMPOUND: [&str; 8] = [
        "남궁", "황보", "제갈", "선우", "독고", "사공", "서문", "동방",
    ];
    let n = m.text.chars().count();
    if m.kind != Kind::Name || n < 4 || COMPOUND.iter().any(|c| m.text.starts_with(c)) {
        return;
    }
    if m.text
        .chars()
        .last()
        .is_some_and(|c| "은는가를을의와과도께".contains(c))
    {
        m.text = m.text.chars().take(n - 1).collect();
        m.end -= 1;
    }
}

/// 규칙 결과와 NER 결과를 합친다: 겹치면 신뢰도가 높은 쪽(같으면 긴 쪽)을 남기고, 하한·화이트리스트를 적용한다.
pub fn merge(mut rules: Vec<Match>, ner: Vec<Match>, cfg: &tailredact_core::Config) -> Vec<Match> {
    rules.extend(
        ner.into_iter()
            .filter(|m| cfg.enabled.contains(&m.kind) && m.confidence >= cfg.min_confidence),
    );
    let mut out = tailredact_core::resolve_overlaps(rules);
    out.retain(|m| !tailredact_core::is_whitelisted(&m.text, &cfg.whitelist));
    out
}
