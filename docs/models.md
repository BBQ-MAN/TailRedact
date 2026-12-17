# NER 모델 후보 조사 (2026-12-17)

조사 방법: Hugging Face 공개 API(`/api/models`)로 "korean ner", "ko ner", "koelectra ner", "multilingual ner", "gliner", "korean pii" 등을 검색하고, 후보마다 모델 카드의 `license`·`base_model`·파일 크기를 확인했다. 베이스 모델 라이선스는 원 출처(GitHub 저장소 LICENSE)로 다시 확인했다. **측정**은 직접 만든 평가 세트(`eval/ko_ner_eval.txt`, 134문장)로 Rust(tract) 추론에서 한 것이다.

| 모델 | 라이선스(원 출처) | 크기 | 한국어 | 측정/판정 |
|---|---|---|---|---|
| **atonlee/koelectra-ko-pii-ner** (채택) | Apache-2.0 (모델 카드). 베이스 KoELECTRA-small-v3 Apache-2.0(GitHub monologg/KoELECTRA). 학습 데이터 BCCard/pii-masking-openpii-finance, townboy/korean-pii-dataset: CC-BY-4.0(출처 표기 필요) | 14M 파라미터, ONNX fp32 56.6MB | ✔ (KoELECTRA 한국어 사전학습, 59라벨 BIO) | 이름·주소·기관명 경계일치 F1 **0.902**(하한 0.5·후처리 전, 규칙 합산) → 하한 0.7+조사 떼기 후 **0.927** |
| chungryeung/korean-pii-koelectra-small-ner-komask | Apache-2.0 (모델 카드; GitHub 저장소는 라이선스 미표기 NOASSERTION) | 14M, fp32 56.5MB / int8 14.6MB | ✔ (합성 데이터로 증류) | 경계일치 F1 **0.795**(같은 조건: 하한 0.5, 후처리 전). int8은 tract가 `Cast` 연산을 해석하지 못해 로드 실패 → 탈락 |
| Jsfumato/korean-ner-onnx | Apache-2.0 | ONNX 450MB | ✔ | 미측정(크기가 '가벼움' 기준 밖) |
| CheezOne/pii-detector-chinese-japanese-korean-english-small (mmBERT-small) | Apache-2.0 | ONNX 563MB | ✔ 다국어 | 미측정(크기) |
| seungkukim/korean-pii-masking | MIT | 440MB(BERT-base) | ✔ | 미측정(크기) |
| OpenMed/OpenMed-PII-Korean-NomicMed-Large-395M-v1 | Apache-2.0 | safetensors 1.58GB | ✔ | 미측정(크기) |
| urchade/gliner_multi_pii-v1, fastino/gliner2-privacy-filter-PII-multi | Apache-2.0 | 크기 미확인 | 다국어(한국어 성능 미확인) | 미측정: 스팬 모델이라 전용 전·후처리가 필요 |
| Leo97/KoELECTRA-small-v3-modu-ner, monologg/koelectra-base-v3-naver-ner | **라이선스 미표기** | 56MB / 450MB | ✔ | 채택 불가(원 출처에서 라이선스 확인 못 함) |
| vmaca123/korean-pii-ner-v3 | CC-BY-SA-4.0 | - | ✔ | 제외(카피레프트성 조건) |
| Babelscape/wikineural-multilingual-ner | CC-BY-NC-SA-4.0 | - | 다국어 | 제외(비상업) |
| Davlan/bert-base-multilingual-cased-ner-hrl | AFL-3.0 | - | **한국어 미포함**(10개 언어) | 제외 |

고른 이유: ① 같은 14M 급 두 후보 중 우리 세트에서 점수가 높았고 ② tract(순수 Rust)로 fp32가 그대로 돌아가며 ③ 라이선스가 원 출처에서 Apache-2.0로 확인된다. 한계: 평가 세트가 작고(134문장) 직접 쓴 것이라 절대 수치는 낙관적일 수 있다. 점수 하한 0.7과 "이름 뒤 조사 떼기" 후처리는 **이 세트를 보고 정했으므로** 새 데이터에서는 이보다 낮을 수 있다.

## 생성형 소형 LLM(1~3B)과의 비교 — 측정하지 않고 구조적 이유로 기본 채택하지 않음
- 후보 예: `bbanany/qwen25-3b-korean-pii-gguf`(라이선스 other), `bbanany/qwen25-3b-korean-pii-merged`(Apache-2.0) 등. 직접 돌려 보지는 않았다.
- **위치(오프셋)**: 생성형 모델은 글자 위치가 아니라 문자열을 "써서" 돌려준다. 가려야 할 곳은 PDF 글자 상자이므로 문자열을 다시 찾아 맞춰야 하고, 같은 문자열이 여러 번 나오거나 모델이 철자를 바꿔 쓰면(환각) 못 찾거나 엉뚱한 곳을 가린다. 토큰 분류는 토큰별 오프셋이 그대로 나온다.
- **속도·메모리**: 토큰 분류(14M)는 문장당 수 ms, 프로세스 메모리 약 213MB(측정: `scan --ner`). 3B 생성형은 가중치만 수 GB이고 출력 토큰마다 순차 생성해야 한다.
- **재현성**: 같은 입력에 같은 출력이 보장되지 않으면(샘플링·양자화·프롬프트 민감) "가렸다"는 보증이 약해진다.
- 되돌리는 법: `Detector` 트레이트만 구현하면 다른 감지기를 꽂을 수 있다(`crates/pdf/src/lib.rs`).

## OCR 후보(M4: 구현하지 않음, 조사만) — 라이선스는 GitHub에서 확인
| 후보 | 라이선스 | 비고 |
|---|---|---|
| Tesseract (+ tessdata_fast `kor`) | Apache-2.0 | C++ 라이브러리 필요(동적 연동), 한국어 학습 데이터 제공 |
| PaddleOCR / RapidOCR (PP-OCR ONNX) | Apache-2.0 | ONNX라 tract/ort로 순수 추론 가능성 있음. 한국어 인식 모델 별도 확인 필요 |
| ocrs (Rust) | Apache-2.0 | **현재 라틴 문자만** 지원(한국어 계획 중) → 지금은 부적합 |
| EasyOCR | Apache-2.0 | 파이썬 의존 |
- 현재 동작: 글자 층이 없는 이미지 쪽은 `경고: 글자 층이 없는 이미지 쪽입니다(스캔 PDF 추정)…`만 낸다(개인정보를 못 찾는다는 사실을 숨기지 않기 위함).
- 다음 단계 제안: RapidOCR 한국어 모델을 tract로 돌려 `Glyph` 목록(텍스트+상자)을 만들어 같은 감지·삭제 경로에 태우고, 삭제는 이미지 픽셀 마스킹으로 처리.
