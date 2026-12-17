#![allow(clippy::unwrap_used, clippy::expect_used)]
//! tract 추론이 onnxruntime(공식 런타임) 결과와 같은지: `tools/make_golden_ner.py`가 만든 기준과 비교한다.
//! 모델이 없으면(내려받기 전) 건너뛴다.
use tailredact_core::Kind;
use tailredact_ner::manifest::{model_dir, DEFAULT_MODEL};
use tailredact_ner::{Ner, NerConfig};

#[test]
fn tract_matches_onnxruntime_on_golden_sentences() {
    let dir = model_dir(DEFAULT_MODEL);
    if !dir.join("model.onnx").is_file() {
        eprintln!("모델 없음 → 건너뜀 (`tailredact model download`)");
        return;
    }
    let ner = Ner::load(&dir, NerConfig::default()).unwrap();
    let golden: serde_json::Value =
        serde_json::from_str(include_str!("golden_spans.json")).unwrap();
    let (mut total, mut diffs) = (0, Vec::new());
    for g in golden.as_array().unwrap() {
        let text = g["text"].as_str().unwrap();
        let want: Vec<(String, usize, usize)> = g["spans"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| {
                (
                    s[0].as_str().unwrap().to_string(),
                    s[1].as_u64().unwrap() as usize,
                    s[2].as_u64().unwrap() as usize,
                )
            })
            .collect();
        let got: Vec<(String, usize, usize)> = ner
            .detect(text)
            .unwrap()
            .into_iter()
            .map(|m| {
                let k = match m.kind {
                    Kind::Name => "name",
                    Kind::Address => "address",
                    Kind::Org => "org",
                    _ => "other",
                };
                (k.to_string(), m.start, m.end)
            })
            .collect();
        total += want.len();
        if got != want {
            diffs.push(format!("{text}\n  기준 {want:?}\n  tract {got:?}"));
        }
    }
    assert!(total >= 20, "기준 스팬이 너무 적음: {total}");
    assert!(
        diffs.is_empty(),
        "불일치 {}문장:\n{}",
        diffs.len(),
        diffs.join("\n")
    );
}
