
# tossinvest

토스증권·키움증권 API로 시장을 모니터링하고 주문하는 Rust 터미널 프로그램 모음입니다.

[빠른 시작](#빠른-시작) · [처음 써 보기](#처음-써-보기) · [명령 찾기](#명령-찾기) · [문제 해결](#문제-해결) · [문서](#문서) · [개발](#개발)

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

설치가 끝났으면 아래 순서로 하나씩 써 보세요.

## 처음 써 보기

위에서 등록한 단축 명령으로 적었습니다. `tt`는 `toss-ticker`, `to`는 `toss-order`, `kt`는 `kiwoom-ticker`, `ko`는 `kiwoom-order`입니다.
단축 명령을 등록하지 않았다면 원래 이름으로 실행하세요.
1~3번은 주문을 보내지 않으니 편하게 눌러 봐도 됩니다.

| 순서 | 토스증권 | 키움증권 | 나오는 것 |
|---|---|---|---|
| **1. 시세 확인** | `tt 005930` | `kt 005930` | 삼성전자 실시간 호가 (Ctrl-C로 종료) |
| **2. 계좌 확인** | `to status` | `ko status` | 잔고, 보유종목, 미체결 주문 (`to`는 `q`로 종료) |
| **3. 모의 실행** | `to buy 005930 1 -p 가격 --dry-run` | `ko buy 005930 1 -p 가격 --dry-run` | 주문 확인 화면과 보낼 요청 (전송 안 함) |
| **4. 실주문** | `to buy 005930 1 -p 가격` | `ko buy 005930 1 -p 가격` | 확인 화면에서 `y`를 입력하면 **실제 돈으로 주문** |

- `005930`은 종목코드입니다. 미국 주식은 `AAPL`처럼 티커를 씁니다. 1은 수량입니다.
- `가격` 자리에는 1번에서 본 현재가와 가까운 값을 숫자로 넣습니다(예: `-p 70000`). **`-p`를 빼면 시장가 주문**이 됩니다.
- 3번은 가상 돈으로 사고파는 모의투자가 아니라, 주문을 보내기 직전에 멈추는 연습입니다. 체결은 일어나지 않습니다.
- 4번 전에 [주문 전에 알아둘 것](#주문-전에-알아둘-것)을 읽어 보세요. 주문 뒤에는 2번으로 상태를 보고, 미체결 주문은 `to cancel <주문ID>`나 `ko cancel <주문번호>`로 취소합니다.
- 키가 아직 없으면 `tt vol`(시장 변동성)이나 `tt fds 005930`(재무 요약)부터 해 보세요. 키 관련 오류는 [인증과 토큰](docs/auth.md#문제-해결)에 있습니다.

## 명령 찾기

하고 싶은 일을 고르면 명령과 옵션을 설명한 문서로 이어집니다.

| 하고 싶은 일 | 명령 | 문서 |
|---|---|---|
| 호가·차트·순위 보기, 관심종목 관리 | `tt`, `tt watch`, `tt chart`, `tt rank` | [시세와 관심종목](docs/toss-ticker.md#시세와-관심종목) |
| 증권사 추천 종목 받기 | `tt watch pick` | [추천 종목 자동 반영](docs/toss-ticker.md#증권사-추천-종목-자동-반영) |
| 기술 지표 보기 | `tt rsi`, `ma`, `bol`, `sd` | [지표와 확률](docs/toss-ticker.md#지표와-확률) |
| 오를 확률과 가격 범위 가늠하기 | `tt prob`, `histo`, `mon` | [지표와 확률](docs/toss-ticker.md#지표와-확률) · [몬테카를로](docs/toss-ticker.md#mon-몬테카를로-시뮬레이션) |
| 시장이 얼마나 흔들리는지 보기 | `tt vol` | [시장 변동성](docs/toss-ticker.md#vol-시장-변동성) |
| 기업 실적과 재무 보기 | `tt fds`, `rev`, `inc`, `np`, `cash`, `cpx`, `bal`, `per`, `eps` | [기업 재무](docs/toss-ticker.md#기업-재무-보기-fds-rev-inc-np-cash-cpx-bal) |
| 종목 비교, 포트폴리오 비중 정하기 | `tt sml`, `alpha`, `cov`, `corl`, `frontier`, `lasso` | [종목 비교와 포트폴리오](docs/toss-ticker.md#종목-비교와-포트폴리오) |
| 토스 계좌·주문 내역 보기 | `to status`, `list`, `log` | [계좌와 주문 조회](docs/toss-order.md#계좌와-주문-조회) |
| 토스로 사고팔기, 취소하기 | `to buy`, `sell`, `cancel` | [주문과 취소](docs/toss-order.md#주문과-취소) |
| 산 뒤 자동으로 익절하기 | `to take-profit`, `sd`, `sdma`(수량을 빼면 **매수가능 금액 전부** 매수) | [자동 익절](docs/toss-order.md#자동-익절) |
| 매매 전략 신호 보기, 백테스트, 전략 주문 | `to signal`, `backtest`, `strategy` | [매매 전략](docs/toss-order.md#매매-전략-이동평균-교차) |
| 키움으로 시세와 지표 보기 | `kt`, `kt sml`, `prob`, `sd`, `ma` | [kiwoom-ticker](docs/kiwoom-ticker.md) |
| 키움 계좌 보기, 사고팔기 | `ko status`, `balance`, `buy`, `sell`, `cancel`, `log`, `sdma`(수량을 빼면 **살 수 있는 만큼 전부** 매수) | [kiwoom-order](docs/kiwoom-order.md) |
| 결과를 모르는 주문 풀기 | `to resolve`, `ko resolve` | [주문 확인과 복구](docs/order-recovery.md) |

터미널에서는 `tt rsi --help`처럼 명령 뒤에 `--help`를 붙이면 옵션이 나옵니다. 주문 프로그램은 `to`나 `ko`만 입력하면 사용법 전체가 나옵니다.

## 주문 전에 알아둘 것

- 주문·취소는 확인 화면을 본 뒤 터미널에서 직접 `y`를 입력해야 전송됩니다. 파이프나 스크립트에서는 거부합니다.
- 결과를 확인하지 못한 주문은 다시 보내지 않고, `resolve`로 풀 때까지 같은 종목·방향의 새 주문도 막습니다. [확인 절차](docs/order-recovery.md)를 먼저 따르세요.
- 두 주문 프로그램은 같은 [실계좌 주문 안전 규칙](docs/order-safety.md)을 따릅니다.

## toss-mcp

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
