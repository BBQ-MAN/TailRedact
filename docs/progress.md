# 진행 기록

## M1 텍스트 PDF 감지 — 완료 (2026-12-17)
- core: 17종 규칙·체크섬(주민/외국인등록번호·카드 Luhn·사업자번호·면허 지역코드·IP·생년월일 등), 전각·줄바꿈 분할 대응, 겹침 해소, 화이트리스트, 종류 on/off.
- pdf: lopdf + 자체 해석기(Tj/TJ/'/"/Td/Tm/cm/q/Q/Do, ToUnicode·UCS2·Differences, CID 폭 W/DW), 글자별 상자, 줄·공백 복원.
- cli: `tailredact scan [--json] [--show] [--only/--disable/--min-confidence/--whitelist/--password]`.
- 테스트: core 28 + pdf 10.
