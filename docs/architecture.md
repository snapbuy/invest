# 크레이트 경계

[← README](../README.md)

공용 코드는 `crates/`의 `core`, `brokers`, `analytics`, `tui`에 있고, 루트 패키지 `toss-ticker`에는 실행 파일만 있습니다.
실행 파일은 필요한 크레이트를 `tossinvest_core::…`처럼 직접 불러 씁니다.

## 경계

```
실행 파일 (toss-ticker, toss-order, kiwoom-ticker, kiwoom-order, hantu-ticker, hantu-order, toss-mcp)
   ├── tui ──────── analytics ──┐
   └── brokers ─────────────────┴── core
```

| 크레이트 | 맡는 일 | 쓸 수 있는 것 | 넣지 않는 것 |
|---|---|---|---|
| `tossinvest-core` | 공통 자료형과 규칙: 일봉, 종목코드, 호가 단위, 날짜, HTTP 공통 계층, 주문 안전 규칙, 관심종목 | 없음 | 특정 증권사 주소·응답 형식 |
| `tossinvest-brokers` | 바깥에서 데이터를 가져오고 주문을 보내는 일: 토스, 키움, 한국투자증권(채권과 선물·옵션 호가, 국내주식 계좌와 주문), 공개 시세·재무(네이버·야후) | core | 계산, 화면 |
| `tossinvest-analytics` | 입력이 같으면 결과가 같은 계산 | core | 네트워크, 터미널 |
| `tossinvest-tui` | 표·차트·호가 상자를 문자열로 만들기, 화면 갱신, 키 입력 | core, analytics | 네트워크 |

- `brokers`와 `analytics`·`tui`는 서로를 모릅니다. 가져와서 계산하고 그리는 연결은 실행 파일이 합니다.
- 규칙은 각 크레이트의 `Cargo.toml` 의존성으로 지킵니다. 어기면 컴파일되지 않습니다.
- 예외로 `tui`의 테스트만 `brokers`를 씁니다(`dev-dependencies`). 실제 응답 모양을 해석해 그린 표를 확인하기 위해서이고, 배포되는 코드에는 들어가지 않습니다.
- 네이버·야후는 증권사가 아니지만 "바깥에서 가져오기"라는 책임이 같아 `brokers::public`에 둡니다. 크레이트를 하나 더 만들 만큼 크지 않습니다.
- 이름에 `tossinvest-`를 붙이는 것은 `core`가 Rust 표준 크레이트와 겹치기 때문입니다.
- 실행 파일은 루트 패키지에 그대로 둡니다. 실행 파일 이름과 `target/release` 경로가 바뀌지 않습니다.

## 어디로 가는가

| 크레이트 | 모듈 |
|---|---|
| core | `symbol`, `price`, `value`, `file`, `date`, `http`, `watchlist`, `picks`(추천 반영 규칙), `order_safety`, `order_lookup`, `candle`, `finance`(재무 자료형), `quotes`(상태만), `flow`(투자자별 순매수 자료형), `disclosure`(공시·기사 자료형), `short`(공매도 자료형), `bond`(채권 자료형과 종목 고르기, 수익률 계산), `futopt`(선물·옵션 자료형, 장 구분, 종목 고르기) |
| brokers | `account`(토스 잔고 조회), `kiwoom_account`(키움 잔고 조회), `auth`, `ws`, `live`, `hub`, `toss`, `candles`, `check`(연결 진단), `flow`(종목별 투자자 순매수), `short`(국내 일별 공매도), `kiwoom`, `kiwoom_rest`, `kis`(한국투자증권 인증과 채권 호가, `kis::futopt` 선물·옵션 조회, `kis::live` 선물·옵션 웹소켓, `kis::account` 국내주식 계좌 조회), `public::{naver, yahoo, adjusted, index, marketcap, analyst, quotes, fx, flow, disclosure, article, industry, sector, bond}` |
| analytics | `sigma`, `strategy`, `rules`(매매 전략 모음, 전략 하나가 파일 하나), `bollinger`, `prob`, `sml`, `returns`(공통 거래일 수익률·상관), `cluster`, `anova`(평균 수익률 비교), `evt`(유난했던 구간과 이벤트 스터디), `expected`(사건이 없었을 때의 예상 수익률), `exdiv`(배당락 오차율), `gap`(한국 시가 갭 예상), `prd`(주가 예측), `lasso`, `frontier`, `histo`, `montecarlo`, `volatility`, `weight`(목표 비중), `concentration`(계좌 쏠림), `treemap`(시장 지도 배치), `scatter`(ROE·PBR 회귀선), `tech`(RSI·이동평균) |
| tui | `text`, `cli`, `braille`, `book_box`, `quotes`(그리기), `sml`, `chart`(그리기), `watch`(표), `picks`(추천 표), `finance`(재무 명령), `columns`(세로 막대), `dividend`(배당 표와 그래프), `exdiv`(배당락 오차율 표), `valuation_chart`(EPS·PER 추이), `market_map`(시장 지도), `scatter`(ROE·PBR 산점도), 그리고 `prob`·`ma`·`bollinger`·`sd`·`covcorl`·`corrmap`·`frontier`·`cluster`·`lasso`·`histo`·`rsi`·`alpha`·`beta`(업종별 베타)·`evt`(유난했던 구간)·`evt_detail`(그날의 이슈)·`gap`(한국 시가 갭 표와 `gap::chart` 확률 분포)·`prd`(주가 예측)·`valuation`·`shares`·`flow`(외국인·기관 수급)·`short`(공매도)·`bond`(채권 호가 상자)·`yield_curve`(국고채 수익률 곡선)·`futopt`(선물·옵션 호가 상자)·`volatility`·`weight`·`risk`(계좌 쏠림)·`strategy`(`stg`)의 옵션과 표 |
| 실행 파일 | 가져와서 계산하고 출력하는 실행 흐름: `*_toss.rs`, `finance.rs`, `vol.rs`, `map.rs`, `alpha`, `beta`, `anova`, `evt`, `evt_detail`, `gap`, `prd`, `chart`, `watch`, `rank`, `doctor`, 그리고 `toss-order`·`kiwoom-order`·`toss-mcp`·`kiwoom-ticker`·`hantu-ticker`·`hantu-order` |

## 주문 CLI 안의 모듈

`toss-order`, `kiwoom-order`, `hantu-order`는 명령마다 파일 하나가 순서(조회 → 안전 확인 → 확인 화면 → `y` → 전송)를 맡고,
나머지 책임은 같은 이름의 폴더에 나눠 둡니다. 세 CLI에서 같은 일은 같은 이름을 씁니다.

| 모듈 | 맡는 일 | 넣지 않는 것 |
|---|---|---|
| `<명령>.rs` | 실행 순서, 안전 확인(`journal.check`), 전송 호출 | 긴 화면 문자열, 인자 해석 |
| `args` | 인자 해석과 입력 검증 | 네트워크 |
| `account`, `sync` | 시세·잔고·체결 조회 | 전송, 출력 |
| `send` | 요청 본문과 전송 (toss-order는 `api.rs`) | 출력 |
| `screen`, `render`, `report` | 화면 문자열과 확인 화면 | 네트워크, 전송 |

- `toss-order`의 명령 이름 해석은 `command.rs`에 모여 있습니다. 새 명령은 `Command`에 더하고, 주문을 보내면 `needs_terminal`에도 넣습니다.
- `status` 화면의 키 입력은 `status/input.rs`가 할 일(`Key`)로만 바꿉니다. 취소를 보내는 곳은 `status.rs` 하나입니다.
- `toss-order`의 `order.rs`와 `cond.rs`는 아직 나누지 않았습니다. 그 기능을 고칠 때 같은 모양으로 나눕니다.

## 명령을 고칠 때 문서 맞추기

`cargo test --test docs_cli`가 문서와 실행 파일을 견줍니다(CI의 `cargo test`에도 들어 있음). 키 없이 빈 홈 폴더에서 돌리므로 외부 요청이나 주문은 나가지 않습니다.

- 새 명령은 도움말, `docs/<프로그램>.md`, README의 "명령 찾기" 표에 모두 있어야 합니다. `toss-ticker`는 `src/main.rs`의 "알 수 없는 종목코드·옵션" 안내에도 적습니다.
- 문서에 적은 옵션은 그 명령의 도움말에 있어야 하고, 도움말의 옵션은 프로그램이 받아야 합니다. 문서의 예시는 실제로 실행해 인자 오류가 없는지 봅니다.
- 도움말에만 있고 문서에 없는 옵션은 잡지 않습니다. 문서는 자주 쓰는 옵션만 적고 나머지는 `--help`에 맡깁니다. 기본값이나 설명 문장이 맞는지도 보지 않습니다.

## 키움 모듈

`brokers::kiwoom`은 책임마다 파일 하나이고, 밖에서는 계속 `kiwoom::…`으로만 부릅니다.

| 모듈 | 맡는 일 |
|---|---|
| `kiwoom/config.rs` | 환경변수의 앱키, 실전·모의투자 서버 주소 |
| `kiwoom/token.rs` | 토큰 발급, 만료 전 갱신, 무효 처리, 폐기 |
| `kiwoom/request.rs` | REST 요청 한 번(연속조회 포함), 응답 코드와 거절 해석. 조회 재시도는 `kiwoom_rest` |
| `kiwoom/realtime.rs` | 실시간 핸들(`Realtime`)과 이벤트(`Event`) |
| `kiwoom/realtime/message.rs` | 등록 상태, 등록·수신 메시지 모양 (네트워크 없음) |
| `kiwoom/realtime/session.rs` | 연결 하나: 접속, 로그인, 등록 복구, 수신. 다시 접속하지 않음 |
| `kiwoom/realtime/reconnect.rs` | 연결 복구: 백오프, 밀려났을 때 멈춤, 쉬기 |
| `kiwoom/seat.rs` | 같은 앱키의 웹소켓을 서로 끊지 않게 하는 잠금 파일 |
| `kiwoom/symbol.rs` | 국내·미국 종목코드 구분 |

`kiwoom-ticker`의 `main.rs`는 명령만 고르고, 명령마다 파일 하나(`prob`, `sd`, `ma`)를 둡니다.
호가 화면은 `args`(옵션), `fetch`(REST 조회), `book`(종목 상태, 네트워크 없음), `live`(실행 흐름)로 나눴습니다.

## 응답 형식 테스트

증권사 응답을 읽는 코드를 더하거나 고치면 [`tests/fixtures`](../tests/fixtures/README.md)의 예시와 고정된 결과도 함께 고칩니다.

## 먼저 푼 것

크레이트끼리는 서로 의존할 수 없으므로, 파일을 옮기기 전에 지금 모듈 안에서 물린 곳을 끊었습니다.

- 네트워크: `http`는 토스·키움을 모릅니다. 토스 조회는 `toss`, 날짜와 장 시간은 `date`로 나눴습니다.
- 시세 상자: `quotes`는 상태, `public::quotes`(`brokers`)는 조회, `quotes::render`는 그리기입니다. 조회와 그리기는 서로를 모릅니다.
- 계산과 표: `prob`과 `bollinger`의 계산과 그리기를 나눴고, `ma`와 `sd`에는 옵션과 표만 남기고 계산을 `strategy`와 `sigma`로 옮겼습니다.

`kiwoom` ↔ `kiwoom_rest`, `live` ↔ `hub`, `auth`·`toss`는 서로 부르지만 같은 크레이트에 들어가므로 그대로 둡니다.
`toss-ticker`만 쓰는 `covcorl`·`lasso`·`frontier`·`rsi`·`histo`·`alpha`는 공용 모듈이 이들에 기대지 않으므로 4단계에서 계산을, 5단계에서 표를 옮겼습니다.

## 순서

한 단계를 PR 하나로 나눠 진행했고, 모두 마쳤습니다. 옮기는 PR에서는 동작을 바꾸지 않았습니다.

1. [x] 서로 물린 모듈 끊기 (파일 이동 없음)
2. [x] 워크스페이스로 바꾸고 `core` 분리
3. [x] `brokers` 분리
4. [x] `analytics` 분리
5. [x] `tui` 분리
6. [x] 루트 `src/lib.rs`의 재내보내기 제거

크레이트를 추가할 때는 루트 `Cargo.toml`의 `[workspace.dependencies]`와 `default-members`에도 넣습니다. `default-members`에 있어야
옵션 없는 `cargo test`가 그 크레이트까지 검사합니다. 배포 버전은 루트 `[package]`에만 둡니다(`release.yml`이 거기서 읽음).
