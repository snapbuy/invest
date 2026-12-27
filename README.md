
# tossinvest

토스증권·키움증권 API로 시장을 모니터링하고 주문하는 Rust 터미널 프로그램 모음입니다.

[빠른 시작](#빠른-시작) · [명령](#명령) · [문제 해결](#문제-해결) · [문서](#문서) · [개발](#개발)

<img width="100%" alt="tossinvest 실행 화면 1" src="https://github.com/user-attachments/assets/bb607e88-385d-485e-b5c1-b23438569bce" />
<img width="100%" alt="tossinvest 실행 화면 2" src="https://github.com/user-attachments/assets/871933ba-c8d6-496a-b162-23a7acd6f2ec" />
<img width="2032" height="1192" alt="Screenshot 2026-12-27 at 16 28 36" src="https://github.com/user-attachments/assets/7a18120d-50a8-4f0f-bf1a-d40463d892a5" />
<img width="2032" height="1192" alt="Screenshot 2026-12-27 at 17 43 03" src="https://github.com/user-attachments/assets/027b5f21-c3d3-4cd1-bddd-cf0adc229854" />


## 프로그램

| 바이너리 | 하는 일 | 상세 |
|---|---|---|
| `toss-ticker` | 실시간 시세·관심종목·차트와 분석 | [명령 상세](docs/toss-ticker.md) |
| `toss-order` | 토스 주문, 조건주문, 매매 전략과 백테스트 | [명령 상세](docs/toss-order.md) |
| `kiwoom-ticker` | 키움 실시간 호가와 분석 | [명령 상세](docs/kiwoom-ticker.md) |
| `kiwoom-order` | 키움 **실계좌** 조회·주문 | [명령 상세](docs/kiwoom-order.md) |
| `toss-mcp` | MCP 클라이언트용 **읽기 전용** 시세·잔고 서버 | [설정](#toss-mcp) |

> [!WARNING]
> `toss-order`와 `kiwoom-order`는 **실제 주문**을 냅니다. 처음에는 `--dry-run`을 붙여 보낼 요청만 확인하세요.

## 빠른 시작

macOS 기준이며 Rust 1.89 이상이 필요합니다. 다른 환경은 [Windows에서 빌드](docs/windows.md)나 [Docker로 실행](docs/docker.md)(Rust 불필요)을 보세요.

1. Rust를 설치합니다. 이미 rustup이 있으면 `rustup update stable`만 하면 됩니다.

   ```bash
   xcode-select --install                                            # 링커 등 빌드 도구 (이미 있으면 생략)
   curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh    # Rust 설치 (물어보면 Enter)
   source "$HOME/.cargo/env"                                         # 현재 터미널에 바로 적용
   cargo --version                                                   # 1.89 이상이면 완료
   ```

2. 저장소 폴더에서 빌드합니다. 실행 파일은 `target/release/`에 생깁니다.

   ```bash
   cargo build --release
   ```

3. `~/.zshrc`에 키와 단축 명령을 넣고 `source ~/.zshrc`를 실행합니다. 쓰는 증권사의 키만 있으면 됩니다.

   ```bash
   export TOSS_CLIENT_ID='발급받은 클라이언트 키'
   export TOSS_CLIENT_SECRET='발급받은 비밀 키'
   export KIWOOM_APP_KEY='시세용 앱키'                 # kiwoom-ticker (모의투자 키도 됨)
   export KIWOOM_SECRET_KEY='시세용 시크릿키'
   export KIWOOM_REAL_APP_KEY='실전투자 앱키'          # kiwoom-order
   export KIWOOM_REAL_SECRET_KEY='실전투자 시크릿키'

   TOSSINVEST="$HOME/tossinvest/target/release"        # 저장소 위치에 맞게 수정
   alias tt="$TOSSINVEST/toss-ticker" to="$TOSSINVEST/toss-order"
   alias ttw="$TOSSINVEST/toss-ticker watch"
   alias kt="$TOSSINVEST/kiwoom-ticker" ko="$TOSSINVEST/kiwoom-order"
   ```

4. 실행합니다.

   ```bash
   tt 005930 AAPL                             # 토스 실시간 호가
   to buy 005930 1 -p 70000 --dry-run         # 보낼 주문만 확인 (전송 안 함)
   ```

## 명령

자주 쓰는 형태만 모았습니다. 전체 옵션은 각 프로그램의 `--help`와 명령 상세 문서에 있습니다.

### toss-ticker

**시세와 관심종목**

| 명령 | 내용 |
|---|---|
| `toss-ticker 005930 AAPL` | 실시간 호가 (종목 생략 시 관심종목) |
| `toss-ticker watch [kr\|us]` | 관심종목 실시간 표 |
| `toss-ticker watch add 005930` | 관심종목 추가 (`rm`, `list`, `clear`) |
| `toss-ticker watch pick` | [증권사 추천 종목](docs/toss-ticker.md#증권사-추천-종목-자동-반영)으로 관심종목 자동 편집 (`--dry-run` 미리 보기) |
| `toss-ticker chart 005930` | 가격 차트 (`-m` 분봉) |
| `toss-ticker rank KR --gainers` | 시장 순위 |

**지표와 확률**

| 명령 | 내용 |
|---|---|
| `toss-ticker rsi 14 005930` | RSI |
| `toss-ticker ma 30 005930` | 이동평균 |
| `toss-ticker bol 005930` | 볼린저 밴드 |
| `toss-ticker sd 005930` | σ 익절 목표가 |
| `toss-ticker prob 005930` | 목표 수익 확률 |
| `toss-ticker histo 005930` | 수익률 분포 |
| `toss-ticker mon 005930` | 몬테카를로 시뮬레이션 (아래 안내) |
| `toss-ticker vol` | 시장 변동성 한 화면 (아래 안내) |

**몬테카를로 시뮬레이션** ([옵션과 결과 읽는 법](docs/toss-ticker.md#mon-몬테카를로-시뮬레이션))

최근 250거래일의 하루 등락을 무작위로 다시 뽑아 앞으로의 가격 경로 10,000개를 만듭니다. 예상 가격 범위 그림과 이익일 확률, 나쁜 5%일 때의 손실, 최대 낙폭을 보여 줍니다.

| 명령 | 내용 |
|---|---|
| `toss-ticker mon NVDA` | 앞으로 20거래일 |
| `toss-ticker mon 005930 -d 60` | 앞으로 60거래일 |
| `toss-ticker mon NVDA -t 10 -s 5` | +10% 목표와 -5% 손절 중 어디에 먼저 닿을지 |
| `toss-ticker mon NVDA --drift 10` | 1년에 10% 오르는 추세를 넣어서 (기본은 추세 없음) |

**실시간 틱 시뮬레이션** ([자세히](docs/toss-ticker.md#mon--tick-실시간-체결마다-다시-계산))

`-tick`을 붙이면 체결(틱)이 들어올 때마다 현재가부터 앞으로 몇 분을 다시 계산해 화면을 갱신합니다. 단타처럼 짧은 시간의 범위와 확률을 볼 때 씁니다.

| 명령 | 내용 |
|---|---|
| `toss-ticker mon NVDA -tick` | 앞으로 60분 |
| `toss-ticker mon NVDA -tick -m 30` | 앞으로 30분 (1~390분) |
| `toss-ticker mon NVDA -tick -m 30 -t 1 -s 1` | 30분 안에 +1% 목표와 -1% 손절 중 어디에 먼저 닿을지 |

- 토스 API가 지난 틱을 당일 최근 50건까지만 주므로, 최근 5거래일의 1분봉으로 시작하고 실행 중에 들어오는 틱으로 현재가와 1분봉을 이어 갑니다.
- 개장 직후와 점심때는 움직임이 다르므로 같은 시간대의 등락만 씁니다.
- 거래가 없는 시간에는 다음 정규장 개장 직후를 계산합니다. 종목은 한 번에 하나만 됩니다.

두 방식 모두 최근의 변동성이 이어진다는 가정의 참고치이며 예측이 아닙니다.

**시장 변동성** ([결과 읽는 법](docs/toss-ticker.md#vol-시장-변동성))

지금 시장이 평소보다 얼마나 흔들리는지 한 화면으로 보여 줍니다. 토스 키 없이도 됩니다.

| 명령 | 내용 |
|---|---|
| `toss-ticker vol` | VIX의 최근 1년 중 위치와 코스피·나스닥의 20일 변동성 추이 1년 |
| `toss-ticker vol 60` | 20일 대신 60일 변동성 (`vol -d 60`과 같음, 5거래일~3년) |
| `toss-ticker vol -m 3` | 3개월 변동성 |
| `toss-ticker vol -y 1` | 1년 변동성 |

- 초록은 평온, 노랑은 주의, 빨강은 불안입니다. VIX는 20과 30, 코스피·나스닥은 최근 3년의 상위 25%와 상위 10%를 경계로 나눕니다.
- 계산 기간이 짧으면 최근 변화에 빠르게, 길면 천천히 움직입니다. 기간은 코스피·나스닥에만 적용되고 VIX는 그대로입니다.
- 변동성은 오르내림의 크기입니다. 시장이 오를지 내릴지는 말해 주지 않습니다.

**기업 재무** ([결과 읽는 법](docs/toss-ticker.md#기업-재무-보기-fds-rev-inc-np-cash-cpx-bal))

토스 키 없이도 됩니다.

| 명령 | 내용 |
|---|---|
| `toss-ticker fds 005930` | 재무 요약: 아래 재무제표 명령의 핵심을 한 화면에 |
| `toss-ticker rev 005930` | 매출과 성장률 |
| `toss-ticker inc 005930` | 손익계산서 추이 |
| `toss-ticker np 005930` | 순이익과 순이익률 |
| `toss-ticker cash 005930` | 현금흐름과 잉여현금흐름(FCF) |
| `toss-ticker cpx 005930` | 설비투자 |
| `toss-ticker bal 005930` | 대차대조표 요약 |
| `toss-ticker per 005930` | PER |
| `toss-ticker eps 005930` | EPS |

**종목 비교와 포트폴리오**

| 명령 | 내용 |
|---|---|
| `toss-ticker sml 005930 AAPL` | 증권시장선 |
| `toss-ticker alpha kr` | 젠센 알파 |
| `toss-ticker cov 005930 000660` | 공분산 |
| `toss-ticker corl --kr --top 20` | 상관계수 (같이 움직이는 종목끼리 묶어 보여 줌) |
| `toss-ticker frontier --us --top 20` | 효율적 투자선과 비중 |
| `toss-ticker lasso 005930` | 등락을 설명하는 종목 고르기 ([사용법](docs/toss-ticker.md#lasso-종목의-등락을-설명하는-종목-고르기)) |

### toss-order

| 명령 | 내용 |
|---|---|
| `toss-order buy 005930 10 -p 70000` | 지정가 매수 (`-p` 없으면 시장가) |
| `toss-order buy AAPL --amount 100` | 미국 시장가 금액 주문 |
| `toss-order sell AAPL --amount all` | 보유수량 전부 시장가 매도 |
| `toss-order take-profit 005930 3%` | 보유분 익절 조건주문 |
| `toss-order sd 005930 10` | 지정가 매수 + 체결 후 σ 익절 |
| `toss-order sdma 005930` | 매수가능 금액 전부 시장가 매수 + σ 익절 |
| `toss-order list [--closed] [--cond]` | 주문 목록 (`--closed` 종료, `--cond` 조건주문) |
| `toss-order cancel <주문ID>` | 취소 (조건주문은 `--cond <조건주문ID>`) |
| `toss-order status` | 주문·잔고 실시간 화면 |
| `toss-order log` / `resolve <기록번호>` | 보낸 주문 기록 / 불명 주문을 증권사 내역과 견줘 보고 풀기 |
| `toss-order signal`·`backtest`·`strategy` | [매매 전략](docs/toss-order.md#매매-전략-이동평균-교차) 신호, 백테스트, 주문 |

### kiwoom-ticker

| 명령 | 내용 |
|---|---|
| `kiwoom-ticker 005930 NVDA` | 실시간 호가 (`-n 5`는 5호가까지) |
| `kiwoom-ticker sml kr` | 증권시장선 실시간 |
| `kiwoom-ticker prob 005930`, `sd 005930`, `ma 30 005930` | 목표 수익 확률, σ 익절 목표가, 이동평균 |

### kiwoom-order

| 명령 | 내용 |
|---|---|
| `kiwoom-order status` | 예수금, 보유종목, 당일 실현손익, 미체결 |
| `kiwoom-order balance` | 예수금과 보유종목만 |
| `kiwoom-order buy 005930 10 -p 70000` | 지정가 매수 (`-p` 없으면 시장가) |
| `kiwoom-order sell 005930 all` | 매도가능수량 전부 시장가 매도 |
| `kiwoom-order sdma 005930` | 살 수 있는 만큼 시장가 매수 + σ 익절 (매도는 당일만 유효) |
| `kiwoom-order cancel <주문번호>` | 미체결 잔량 취소 |
| `kiwoom-order log` / `resolve <기록번호>` | 보낸 주문 기록 / 불명 주문을 증권사 내역과 견줘 보고 풀기 |

### 주문 전에 알아둘 것

- 주문·취소는 확인 화면을 본 뒤 터미널에서 직접 `y`를 입력해야 전송됩니다. 파이프나 스크립트에서는 거부합니다.
- 결과를 확인하지 못한 주문은 다시 보내지 않고, `resolve`로 풀 때까지 같은 종목·방향의 새 주문도 막습니다. [확인 절차](docs/order-recovery.md)를 먼저 따르세요.
- 두 주문 프로그램은 같은 [실계좌 주문 안전 규칙](docs/order-safety.md)을 따릅니다.

### toss-mcp

Claude Desktop 등 MCP 클라이언트 설정에 stdio 서버로 등록합니다. 주문 기능은 없습니다.

```json
{ "mcpServers": { "toss-invest": { "command": "/path/to/toss-mcp" } } }
```

도구: `get_prices`, `get_candles`, `get_rankings`, `get_balance`(계좌번호 마스킹), `get_quotes`.
클라이언트가 요청을 취소하면 서버도 바로 멈추고, 느린 요청 하나가 다른 요청을 막지 않습니다.

## 문제 해결

| 상황 | 볼 문서 |
|---|---|
| 주문 응답이 끊겼거나 접수됐는지 모를 때 | **다시 보내기 전에** [주문 확인과 복구](docs/order-recovery.md) |
| 로그인·토큰·허용 IP 오류 | [인증과 토큰](docs/auth.md) |
| 시세가 끊기거나 "허브" 안내가 뜰 때 | [웹소켓 허브와 장애 대응](docs/websocket.md) |

## 문서

- **명령 상세**: [toss-ticker](docs/toss-ticker.md) · [toss-order](docs/toss-order.md) · [kiwoom-ticker](docs/kiwoom-ticker.md) · [kiwoom-order](docs/kiwoom-order.md)
- **설치와 설정**: [Windows](docs/windows.md) · [Docker](docs/docker.md) · [인증과 토큰](docs/auth.md)
- **운영**: [주문 안전 규칙](docs/order-safety.md) · [주문 확인과 복구](docs/order-recovery.md) · [웹소켓 허브](docs/websocket.md)
- **개발**: [구조](docs/architecture.md) · [함수 호출 관계](functions-relation.MD) · [릴리스](docs/release.md) · [보안 점검](docs/security.md) · [변경 기록](CHANGELOG.md)

## 개발

```bash
cargo test                     # 단위 테스트 + 로컬 모의 서버 통합 테스트 (외부 네트워크·실주문 없음)
```

## 커피 한 잔 후원하기 ☕

이 프로그램이 도움이 됐다면 [GitHub Sponsors](https://github.com/sponsors/snapbuy)로 커피 한 잔 사 주세요.
후원은 자유이며, 후원하지 않아도 모든 기능을 똑같이 쓸 수 있습니다.
