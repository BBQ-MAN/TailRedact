"""개발용: 번호류 평가 문장을 결정적으로(시드 고정) 만든다. 번호는 모두 가짜이며 체크섬만 맞춘다.
사용: python3 tools/make_ids_eval.py > eval/ko_ids_eval.txt
표기: [I:번호] = 개인식별번호류(주민·외국인·전화·이메일·카드·사업자·여권·면허·차량·IP·생년월일). 표기 없는 문장은 음성."""
import random
R = random.Random(20261217)

def rrn(foreign=False):
    y, m, d = R.randint(50, 99), R.randint(1, 12), R.randint(1, 28)
    g = R.choice([5, 6]) if foreign else R.choice([1, 2])
    s = [int(c) for c in f"{y:02d}{m:02d}{d:02d}{g}{R.randint(0, 99999):05d}"]
    c = (11 - sum(a * w for a, w in zip(s, [2, 3, 4, 5, 6, 7, 8, 9, 2, 3, 4, 5])) % 11) % 10
    if foreign: c = (c + 2) % 10
    return "".join(map(str, s)) + str(c)

def luhn_card(prefix):
    ds = [int(c) for c in prefix] + [R.randint(0, 9) for _ in range(15 - len(prefix))]
    t = 0
    for i, x in enumerate(reversed(ds)):
        if i % 2 == 0:
            x *= 2; x = x - 9 if x > 9 else x
        t += x
    return "".join(map(str, ds)) + str((10 - t % 10) % 10)

def brn():
    d = [R.randint(1, 9) for _ in range(3)] + [R.randint(1, 9), R.randint(0, 9)] + [R.randint(0, 9) for _ in range(4)]
    w = [1, 3, 7, 1, 3, 7, 1, 3, 5]
    s = sum(a * b for a, b in zip(d, w)) + d[8] * 5 // 10
    return "".join(map(str, d)) + str((10 - s % 10) % 10)

def mobile(): return f"010-{R.randint(2000, 9999)}-{R.randint(1000, 9999)}"
def email(): return R.choice(["minsu.kim", "jiwoo92", "hello.world", "park_sj", "test.user"]) + "@" + R.choice(["example.com", "mail.example.kr", "corp.example.org"])
def f4(s): return f"{s[:4]}-{s[4:8]}-{s[8:12]}-{s[12:]}"

pos = [
 lambda: f"주민등록번호는 [I:{(r := rrn())[:6]}-{r[6:]}]입니다.",
 lambda: f"본인 확인: 주민번호 [I:{(r := rrn())[:6]}-{r[6:]}]",
 lambda: f"[I:{(r := rrn())}] 로 가입된 계정이 있습니다. (주민)",
 lambda: f"외국인등록번호 [I:{(r := rrn(True))[:6]}-{r[6:]}] 확인 요청",
 lambda: f"연락처는 [I:{mobile()}]입니다.",
 lambda: f"휴대전화 [I:{mobile().replace('-', ' ')}]로 문자를 보내 주세요.",
 lambda: f"전화 [I:02-{R.randint(200, 999)}-{R.randint(1000, 9999)}]로 문의하세요.",
 lambda: f"이메일: [I:{email()}]",
 lambda: f"문의는 [I:{email()}] 으로 보내 주세요.",
 lambda: f"결제 카드 [I:{f4(luhn_card(R.choice(['4539', '5425', '4916', '5105'])))}] 승인 완료",
 lambda: f"카드번호 [I:{luhn_card('4532')}] 를 입력했다.",
 lambda: f"사업자등록번호 [I:{(b := brn())[:3]}-{b[3:5]}-{b[5:]}]",
 lambda: f"여권번호 [I:M{R.randint(10000000, 99999999)}] 로 예약했다.",
 lambda: f"운전면허번호 [I:{R.choice([11, 12, 13, 22, 23])}-{R.randint(10, 24)}-{R.randint(100000, 999999)}-{R.randint(10, 99)}]",
 lambda: f"차량번호 [I:{R.randint(100, 399)}{R.choice('가나다라마거너더러')} {R.randint(1000, 9999)}] 가 주차되어 있다.",
 lambda: f"접속 IP [I:203.0.113.{R.randint(1, 254)}] 에서 로그인했다.",
 lambda: f"생년월일: [I:{R.randint(1950, 2005)}년 {R.randint(1, 12)}월 {R.randint(1, 28)}일]",
]
neg = [
 lambda: f"주문번호 {R.randint(10**12, 10**13 - 1) // 1000 * 1000 + 999}",
 lambda: f"일련번호 {R.randint(1000, 9999)}-{R.randint(1000, 9999)}-{R.randint(1000, 9999)}-{R.randint(1000, 9999)}",
 lambda: f"제품코드 {R.randint(100, 999)}-{R.randint(1000, 9999)}-{R.randint(1000, 9999)}",
 lambda: f"회의는 2026-12-{R.randint(10, 28)} {R.randint(9, 17)}:{R.randint(10, 59)}에 시작한다.",
 lambda: f"합계 {R.randint(1, 999)},{R.randint(100, 999)},{R.randint(100, 999)}원을 결제했다.",
 lambda: f"우편번호 {R.randint(10000, 99999):05d} 지역으로 배송된다.",
 lambda: f"버전 {R.randint(10, 99)}.{R.randint(0, 9)}.{R.randint(0, 9)}.{R.randint(100, 999)} 이 배포되었다.",
 lambda: f"참조 번호 A{R.randint(100000, 999999)}-{R.randint(10, 99)} 를 확인하세요.",
 lambda: f"문서번호 2026-{R.randint(1000, 9999)} 호",
 lambda: f"전체 {R.randint(100, 999)}건 중 {R.randint(10, 99)}건 처리 완료",
]
rows = []
for i in range(72):
    rows.append(pos[i % len(pos)]())
for i in range(44):
    rows.append(neg[i % len(neg)]())
print("# 번호류 평가 문장(결정적 생성, 가짜 번호). tools/make_ids_eval.py 로 다시 만들 수 있다.")
print("# [I:...] = 개인식별번호류 정답. 표기 없는 문장은 음성.")
for r in rows:
    print(r)
