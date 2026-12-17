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
