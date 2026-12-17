# 진행 기록

## M1 텍스트 PDF 감지 — 완료 (2026-12-17)
- core: 17종 규칙·체크섬(주민/외국인등록번호·카드 Luhn·사업자번호·면허 지역코드·IP·생년월일 등), 전각·줄바꿈 분할 대응, 겹침 해소, 화이트리스트, 종류 on/off.
- pdf: lopdf + 자체 해석기(Tj/TJ/'/"/Td/Tm/cm/q/Q/Do, ToUnicode·UCS2·Differences, CID 폭 W/DW), 글자별 상자, 줄·공백 복원.
- cli: `tailredact scan [--json] [--show] [--only/--disable/--min-confidence/--whitelist/--password]`.
- 테스트: core 28 + pdf 10.

## M2 진짜 삭제 — 완료
- `redact`: 글자 코드 제거(+간격 보정), 검은 상자, 쪽 단위 자체 검증, 전체 다시 쓰기. 테스트: 원시 바이트·해제된 모든 스트림·텍스트 추출에서 원문 부재(UCS2/Identity-H/단순 글꼴, Tj·TJ·'·", 폼 XObject, 숨은 중복·보이지 않는 텍스트, ActualText, 증분 저장 이전 버전) + 대조군(미삭제 PDF는 유출로 판정됨).
- scrub: 메타데이터·첨부·주석·양식·북마크·구조 트리 정리.
- 독립 확인: pypdf 추출에서 원문 없음, macOS `sips` 렌더링으로 상자 위치 육안 확인.

## M5 사용성 — 완료(GUI 제외)
- `--review` 검토 흐름, `--whitelist`, `--only/--disable`, `--min-confidence`, 폴더 일괄, `--dry-run`, `--password`.

## M3 이름·주소·기관명(NER, 선택형) — 완료
- 후보 조사(표: docs/models.md) → `atonlee/koelectra-ko-pii-ner` 채택, tract로 순수 Rust 추론, onnxruntime 일치 검증, `model download/list/path/verify`, `--ner`, `eval`.
- 평가(134문장·번호류 116문장): docs/eval_result.txt. 이름·주소·기관명 경계일치 F1 규칙만 0.557 → 규칙+NER 0.927. 번호류는 규칙 0.986(NER 0.830).

## M4 스캔 PDF — 경고만(완료) + OCR 후보 조사(docs/models.md)

## 독립 보안 점검 및 조치 — 완료
- 하위 에이전트(sonnet, 읽기 전용) 점검 15건 → 결정 D19의 표대로 조치, 회귀 시험 추가(`crates/pdf/tests/hardening.rs` 9개 + font 단위 3개).

# 2회차 (2026-12-17): 사용자 결정 반영 + GUI

## FIX 계좌 가림 상자 어긋남 — 완료
- 원인: CID 폭 `W`를 글자 코드로 조회(UCS2 CMap의 ASCII는 CID 1~95). 수정·회귀 시험·시연 이미지 재생성(D26).

## 이미지 강제 변환 — 완료 (기본 끔, D20)
- `crates/pdf/src/raster.rs`(hayro + 내장 나눔고딕), CLI `--rasterize [findings|all] --dpi`, GUI 체크박스. 결과에 글꼴·글자 층 없음을 시험으로 단언.

## 손상 PDF — 완료 (D23)
- 관대 해석 + `damaged` 보고 + 정책(이미지/그대로) + "놓쳤을 수 있음" 경고. **깨진 압축 스트림이 오류 없이 잘리던 1회차부터의 구멍도 수정.**

## 모델 출처 표기 — 완료 (D22) / AI 인식 기본 끔 — 완료 (D21)
- 출처 문구 한 곳(`ModelSpec::attribution`)에서 README·`model list`·내려받기 안내·GUI 정보 창·NOTICE로. 내려받기 코드는 `tailredact-ner`의 `download` 기능으로 이전해 CLI·GUI가 공유.

## GUI — 완료 (D24, D25)
- `crates/gui`(egui/eframe): 폴더·파일 열기, 끌어다 놓기, 목록 표, 탐지 목록과 항목 제외, 옵션, 모두 검사/가리기/취소, 진행 막대, 손상 알림 창, 정보 창. 화면 캡처 6장(`docs/screenshots/`, 오프스크린), `tools/make_app.sh`(.app), Windows는 `cargo check`까지.

## 독립 코드 리뷰와 조치 — 완료 (D27)
- 15건 중 14건 조치(1건은 의도로 문서화), 회귀 시험 추가.

## 테스트 수
- `./verify.sh` 통과. 테스트 111개(NER 포함 빌드 기준; 규칙만 빌드 110개, GUI 가벼운 빌드 13개). 이미지 변환 100쪽: 0.64초, 최대 메모리 32MB(리뷰 지적 때 수정 전 904MB).
