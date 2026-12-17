"""개발용: onnxruntime(공식 런타임)으로 NER 정답 스팬을 만들어 Rust(tract) 추론과의 일치를 검증하는 기준 파일을 만든다.
사용: python tools/make_golden_ner.py <모델 폴더> eval/ko_ner_eval.txt > crates/ner/tests/golden_spans.json
(Rust 본체는 파이썬에 의존하지 않는다. 이 스크립트는 검증용이다.)"""
import json, re, sys
import numpy as np
import onnxruntime as ort
from tokenizers import Tokenizer

d, evalf = sys.argv[1], sys.argv[2]
tok = Tokenizer.from_file(f"{d}/tokenizer.json")
cfg = json.load(open(f"{d}/config.json"))
labels = [cfg["id2label"][str(i)] for i in range(len(cfg["id2label"]))]
sess = ort.InferenceSession(f"{d}/model.onnx")
names = [i.name for i in sess.get_inputs()]
KIND = {"PERSON": "name", "NAME": "name", "ADDRESS": "address", "ORG": "org", "ORGANIZATION": "org"}
MIN = 0.7
COMP = ("남궁", "황보", "제갈", "선우", "독고", "사공", "서문", "동방")

def strip_markup(line):
    return re.sub(r"\[[NAO]:([^\]]*)\]", r"\1", line)

def spans(text):
    enc = tok.encode(text)
    ids = np.array([enc.ids], dtype=np.int64)
    feed = {"input_ids": ids, "attention_mask": np.ones_like(ids), "token_type_ids": np.zeros_like(ids)}
    logits = sess.run(None, {k: v for k, v in feed.items() if k in names})[0][0]
    e = np.exp(logits - logits.max(-1, keepdims=True)); p = e / e.sum(-1, keepdims=True)
    # tokenizers(파이썬)의 오프셋은 글자 단위
    out, cur = [], None
    def flush():
        nonlocal cur
        if cur:
            k, s, e_, tot, n = cur
            if tot / n >= MIN and s < e_:
                out.append([k, s, e_])
        cur = None
    for t, (s, e_) in enumerate(enc.offsets):
        if s == e_:
            continue
        li = int(p[t].argmax()); lab = labels[li]
        k = KIND.get(lab[2:]) if lab[:2] in ("B-", "I-") else None
        if k is None:
            flush(); continue
        if cur and cur[0] == k and lab.startswith("I-"):
            cur = [k, cur[1], e_, cur[3] + float(p[t][li]), cur[4] + 1]
        else:
            flush(); cur = [k, s, e_, float(p[t][li]), 1]
    flush()
    res = []
    for k, s, e_ in out:
        t = text[s:e_]
        if k == "name" and len(t) >= 4 and not t.startswith(COMP) and t[-1] in "은는가를을의와과도께":
            e_ -= 1
        res.append([k, s, e_])
    return res

lines = [l.strip() for l in open(evalf, encoding="utf-8") if l.strip() and not l.startswith("#")]
step = max(1, len(lines) // 40)
gold = [{"text": strip_markup(l), "spans": spans(strip_markup(l))} for l in lines[::step]]
print(json.dumps(gold, ensure_ascii=False, indent=1))
