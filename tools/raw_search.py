"""개발용: PDF 원시 바이트와 해제한 모든 스트림에서 원문 조각(ASCII·UTF-16BE 원시·16진)을 찾는다.
사용: python3 tools/raw_search.py a.pdf [b.pdf ...]"""
import re, zlib
def blobs(path):
    raw = open(path, 'rb').read()
    out = [raw]
    for m in re.finditer(rb'stream\r?\n(.*?)\r?\nendstream', raw, re.S):
        try: out.append(zlib.decompress(m.group(1)))
        except Exception: out.append(m.group(1))
    return out
secrets = ["900101", "1234568", "010-1234-5678", "gildong", "4539", "테헤란", "홍길동"]
def forms(s):
    h = ''.join(f'{u:04X}' for u in [int.from_bytes(c, 'big') for c in [s.encode('utf-16-be')[i:i+2] for i in range(0, len(s.encode('utf-16-be')), 2)]])
    return [s.encode(), s.encode('utf-16-be'), h.encode(), h.lower().encode()]
import sys
for name in sys.argv[1:]:
    bs = blobs(name)
    hit = [s for s in secrets if any(f in b for b in bs for f in forms(s))]
    print(f"{name}: 원문 조각 발견 {len(hit)}종 {hit}")
