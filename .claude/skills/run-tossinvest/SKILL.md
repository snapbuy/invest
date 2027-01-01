---
name: run-tossinvest
description: Build, run, start, drive, test or screenshot the tossinvest CLIs (toss-ticker/tt, toss-order/to, kiwoom-ticker/kt, kiwoom-order/ko, hantu-ticker/h2, hantu-order/h2o, toss-mcp) without broker keys or real orders. Use to see a change working in the real program - live quote screens, order/cancel/fill flows, unclear-order handling, analysis tables, MCP calls.
---

터미널 프로그램 7개를 `.claude/skills/run-tossinvest/driver.py`로 조작한다. 드라이버는 증권사 주소만
`127.0.0.1`로 바꾼 복사본을 빌드해 옆의 `mock_broker.py`(가짜 토스·키움·한국투자증권, REST+웹소켓)에 붙인다.
그래서 키 없이 실시간 화면과 주문 전송까지 돌고, 실제 주문은 나갈 수 없다. 경로는 모두 저장소 루트 기준.

**`target/release/`의 주문 프로그램으로 주문을 시험하지 말 것.** 키가 있는 컴퓨터에서는 실계좌 주문이 나간다.

## 준비

Rust 1.89 이상, Python 3.9 이상, `tmux`, `ps`. 클라우드 컨테이너에는 모두 있어 따로 설치한 것은 없다.

## 실행 (에이전트용)

```bash
d() { python3 .claude/skills/run-tossinvest/driver.py "$@"; }   # 셸을 새로 열 때마다 다시 정의
d build        # 처음 1분쯤, 그 뒤로는 바뀐 크레이트만. src/를 고칠 때마다 다시
d up           # 가짜 증권사 시작 (계좌: 005930 10주, AAPL 5주, 500만원, $3,000)
```

한 번 찍고 끝나는 명령은 `run`:

```bash
d run toss-ticker rsi 14 005930 NVDA
d run toss-order status --once
d run kiwoom-order status                   # 터미널이 아니라 한 번만 출력. 실시간 화면은 d open kiwoom-order status
```

실시간 화면과 `y/N`을 묻는 명령은 `open` → `wait` → `keys` (160×50 tmux 터미널 하나. 새로 `open`하면 앞의 것은 닫힌다):

```bash
d open toss-ticker 005930 AAPL
d wait '실시간 수신 중'                     # 나타나면 화면을 출력
d open kiwoom-ticker 005930 NVDA -n 5
d wait 'ND:NVDA'
```

주문 → 미체결 → 가격을 내려 체결:

```bash
d open toss-order buy 005930 2 -p 60000
d wait '[y/N]' && d keys y Enter && d wait '[exit 0]'
d open toss-order status
d wait 'PENDING'
d price 005930 59900                        # 지정가 아래로 → 1초쯤 뒤 체결
d wait '미체결 주문 0'
d keys q
```

응답이 끊긴 주문 (다시 보내지 않고 막는지):

```bash
d fault "POST /api/v1/orders" drop          # 접수는 되고 응답만 사라짐. 500, 429 같은 상태 코드도 됨
d open toss-order buy AAPL 1 -p 100
d wait '[y/N]' && d keys y Enter && d wait '[exit 1]'
d run toss-order log                        # [불명]
d requests '"POST /api/v1/orders"'          # 실제로 보낸 본문과 횟수
```

키움과 한국투자증권은 TR 번호로: `d fault kt10000 500`, `d fault TTTC0012U drop`. MCP 서버는 표준입력으로:

```bash
echo '{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"get_quotes","arguments":{"codes":["005930"]}}}' | d run toss-mcp
```

끝나면 `d down`. 전체 명령은 `python3 .claude/skills/run-tossinvest/driver.py help`.

## 키도 가짜 증권사도 필요 없는 명령

재무 명령(`fds`, `np`, `cash` 등)과 `watch pick`은 야후·네이버의 실제 자료를 쓴다. 평소 빌드로 바로 된다:

```bash
cargo build --release --locked --bins
target/release/toss-ticker np 005930
```

## 함수만 직접 불러 보기

내부 크레이트만 고쳤으면 예제 파일 하나가 가장 빠르다 (다 쓰면 지운다):

```bash
cat > examples/scratch.rs <<'RS'
fn main() {
    println!("{}", tossinvest_core::price::take_profit_price(70_000.0, 3.0, true));
}
RS
cargo run -q --example scratch              # 72100
rm examples/scratch.rs
```

## 테스트

```bash
cargo test --workspace --all-features --locked       # 네트워크·키 필요 없음, 처음 40초쯤
cargo test -q --bin toss-order http_tests            # 하나만
```

## 함정

- **가짜 증권사가 통과시켜도 실제 서버는 다를 수 있다.** 응답 모양은 코드가 읽는 필드에 맞춘 것이지 녹화가 아니다.
  조건주문은 등록·조회·취소만 되고 발동하지 않는다. 장 시간·호가 단위·증거금 검사도 없다.
- **새 API를 쓰면 `mock_broker.py`에도 넣어야 한다.** 모르는 요청은 `target/mock/broker.log`에 `unhandled:`로 남는다.
- **`실제 증권사 주소 …가 남아 있습니다`**: 코드에 새 주소가 생겼다. `driver.py`의 `URLS`에 넣는다. 검사를 끄지 말 것.
- **`wait`는 화면 전체에서 찾는다.** `d wait 실시간`은 데이터가 오기 전에 제목 줄에 걸린다. 데이터가 와야 나오는 글자를 쓴다.
- **파이프로 `y`를 넣어 확인을 넘길 수 없다.** 주문 확인은 터미널 입력만 받으므로 `run`이 아니라 `open`을 쓴다.
- **가짜 토스, 키움, 한국투자증권이 잔고를 함께 쓴다.** `d up`을 다시 하면 잔고·주문·주문 기록이 모두 처음으로 돌아간다.
- **가짜 키움도 앱키당 웹소켓 하나만 둔다.** 국내·미국 주소를 합쳐 하나라, 둘을 동시에 열면 먼저 붙은 쪽이 `R10001`로 끊긴다.
- **`d price`로 고정한 가격은 다시 움직이지 않는다** (`d up` 전까지).
- 지수 상자(`sml`)와 EPS는 가짜가 아니라 네이버·야후에서 온다. 그래서 `watch`의 PER은 가짜 가격 ÷ 실제 EPS라 이상하게 보인다.
- `toss-ticker`와 `toss-order`에는 전체 `--help`가 없다. `toss-order`는 인자 없이, `toss-ticker`는 `toss-ticker ma --help`처럼 명령별로 본다.
