"""개발용: 의존 크레이트 라이선스를 훑어 GPL/AGPL/LGPL 단독·비상업·표기 없음을 찾는다.
사용: cargo metadata --format-version 1 --features tailredact/ner | python3 tools/check_licenses.py
OR 로 선택 가능한 3중 라이선스(예: r-efi)는 퍼미시브 쪽을 고를 수 있으므로 통과로 본다.
Unicode-3.0(ICU 계열)·OFL·Ubuntu-font(egui 기본 글꼴)는 퍼미시브(표기 조건)로 본다. AGPL·MuPDF는 무조건 실패."""
import json, sys, re
m = json.load(sys.stdin)
bad = []
for p in m["packages"]:
    if p["source"] is None:
        continue
    lic = p.get("license") or ""
    # OR로 이어진 선택지 중 하나라도 퍼미시브이면 통과
    alts = re.split(r"\s+OR\s+|/", lic)
    permissive = any(re.search(r"MIT|Apache|BSD|ISC|Zlib|Unlicense|0BSD|CC0|BSL|BlueOak|CDLA-Permissive|Unicode-3\.0|OFL|Ubuntu-font", a) for a in alts)
    copyleft_only = not permissive
    # 금지: AGPL이 한 글자라도 들어가거나, MuPDF 계열 크레이트
    if re.search(r"AGPL", lic) or re.search(r"mupdf", p["name"], re.I):
        copyleft_only = True
    if not lic or copyleft_only:
        bad.append((p["name"], p["version"], lic))
print(f"외부 크레이트 {sum(1 for p in m['packages'] if p['source'])}개 검사")
for b in bad:
    print("확인 필요:", b)
sys.exit(1 if bad else 0)
