"""THIRD_PARTY_LICENSES.txt 생성: 의존 크레이트의 이름·버전·라이선스 표기 목록.
사용: cargo metadata --format-version 1 --features tailredact/ner | python3 tools/gen_third_party.py > THIRD_PARTY_LICENSES.txt"""
import json, sys
m = json.load(sys.stdin)
rows = sorted({(p["name"], p["version"], p.get("license") or "(표기 없음)", p.get("repository") or "")
               for p in m["packages"] if p["source"] is not None})
print("꼬리가림 의존 크레이트 목록 (cargo metadata 기준, GUI·CLI·NER 포함 빌드)")
print("형식: 이름 버전 — 라이선스 [저장소]\n")
for n, v, l, r in rows:
    print(f"{n} {v} — {l}" + (f" [{r}]" if r else ""))
print(f"\n합계 {len(rows)}개")
