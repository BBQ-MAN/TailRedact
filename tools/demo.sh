#!/usr/bin/env bash
# 시연: 샘플 PDF 생성(가짜 데이터) → scan → redact → 다시 scan(0건) → 원시 바이트·텍스트 추출 대조.
# 독립 추출 대조에는 pypdf가 필요하다(없으면 그 단계만 건너뜀): python3 -m venv /tmp/pyv && /tmp/pyv/bin/pip install pypdf
set -euo pipefail
export PATH="/opt/homebrew/opt/rustup/bin:$PATH"
cd "$(dirname "$0")/.."
mkdir -p out
cargo build -q --release --features tailredact/ner
T=target/release/tailredact
cargo run -q -p tailredact-pdf --example gen_sample -- out/sample.pdf
echo "── 1) scan (원본)"; $T scan out/sample.pdf
echo "── 2) redact"; $T redact out/sample.pdf -o out/sample.redacted.pdf --force
echo "── 3) 다시 scan (0건이어야 함, --fail-if-found로 종료 코드 확인)"
$T scan out/sample.redacted.pdf --fail-if-found && echo "종료 코드 0: 탐지 없음"
echo "── 4) 원시 바이트 검색 (원문 조각이 나오면 실패)"
python3 tools/raw_search.py out/sample.pdf out/sample.redacted.pdf
echo "── 5) 독립 추출기(pypdf)로 텍스트 대조"
if [ -x /tmp/pyv/bin/python ]; then
/tmp/pyv/bin/python - <<'PY'
from pypdf import PdfReader
for f in ["out/sample.pdf", "out/sample.redacted.pdf"]:
    r = PdfReader(f)
    print(f"[{f}] 메타데이터={dict(r.metadata or {})!r:.60}")
    for i, p in enumerate(r.pages, 1):
        print(f"  쪽{i}:", p.extract_text().replace("\n", " ⏎ ")[:200])
PY
else echo "(pypdf 없음: 건너뜀)"; fi
echo "── 6) NER 포함(--ner): 규칙이 못 잡는 북마크 속 이름까지"
if [ -f "$($T model path)/model.onnx" ]; then
  $T redact out/sample.pdf -o out/sample.redacted.ner.pdf --force --ner
  python3 tools/raw_search.py out/sample.redacted.ner.pdf
else echo "(모델 없음: \`$T model download\` 후 다시 실행)"; fi
echo "── 7) 이미지로 강제 변환(--rasterize all): 글꼴·글자 층이 결과에 남지 않는지"
$T redact out/sample.pdf -o out/sample.raster.pdf --force --rasterize all
python3 tools/raw_search.py out/sample.raster.pdf
if grep -aq "/Font" out/sample.raster.pdf; then echo "실패: /Font가 남아 있음"; exit 1; else echo "확인: 결과에 /Font 없음(글꼴·글자 층 제거)"; fi
