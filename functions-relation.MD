# 함수 호출 관계

이 문서는 Rust 소스의 실행 진입점과 주요 함수 호출 흐름을 모듈 단위로 정리한다. 화살표 `A --> B`는 A가 B를 호출하거나 B의 결과를 받아 다음 처리를 수행함을 뜻한다. 반복 루프와 오류 처리의 세부 분기는 핵심 흐름만 표시했다.

## 프로그램 진입점

```mermaid
flowchart TD
    subgraph Ticker[ toss-ticker · src/main.rs ]
        M[main] --> D{run_command: 명령 선택}
        D -->|기본 실시간 시세| SQ[seed_quotes]
        SQ --> HC[hub::connect]
        HC --> RS[run_session]
        RS --> AM[apply_message]
        AM --> BV[box_view]
        BV --> R[render / screen]
        D -->|doctor| DR[doctor::parse_args → doctor::run → brokers check]
        D -->|rank| RR[rank::parse_args → rank::run]
        D -->|chart| CR[chart::parse_args → chart::run]
        D -->|histo| HR[histo::parse_args → histo_toss::run]
        D -->|prob| PR[prob_toss::parse_args → prob_toss::run]
        D -->|mon| MN[montecarlo::parse_args → mon_toss::run]
        D -->|mon account| MA[montecarlo::account::parse_args → mon_account::run]
        D -->|map| MP[market_map::parse_args → map::run]
        D -->|sc| SC[scatter::parse_args → sc::run]
        D -->|beta| BT[beta::parse_args → beta::run]
        D -->|anova / ancova| AN[anova::parse_args → anova::run]
        D -->|evt| EV[evt::parse_args → evt::run]
        D -->|gap| GP[gap::parse_args → gap::run]
        D -->|prd| PD[prd::parse_args → prd::run]
        D -->|vol| VO[volatility::parse_args → vol::live / once]
        D -->|wt| WT[weight::parse_args → wt_toss::run]
        D -->|risk| RK[risk::parse_args → risk::run]
        D -->|stg| STG[strategy::parse_args → stg_toss::run]
        D -->|sml| SR[sml_toss::parse_args → sml_toss::run]
        D -->|corl map| CM[covcorl::parse_args → covcorl_toss::run → corrmap::render]
        D -->|frontier| FR[covcorl::parse_args → covcorl_toss::run → frontier::render]
        D -->|lasso| LS[lasso::parse_args → lasso_toss::run → lasso::report]
        D -->|bol| BOL[bol_toss::parse_args → bol_toss::run]
        D -->|sd| SDV[sd_toss::parse_args → sd_toss::run]
        D -->|watch| WR[watch::split_market → parse_args]
        WR --> WL[watch::run_local]
        WL -->|원격 조회 필요| W[watch::run]
        WR -->|pick| WP[watch::picks::run]
    end
    subgraph Order[ toss-order · src/bin/toss-order/main.rs ]
        OM[main] --> CP[command::Request::parse → cli::parse]
        CP --> V[명령·옵션 검증 및 요청 본문 생성]
        V --> TT[Request::needs_terminal → 터미널 확인]
        TT --> API[Api::new]
        API --> OD{Request::run}
        OD -->|buy / sell| OP[order::place]
        OD -->|take-profit| TP[cond::take_profit]
        OD -->|buy with TP| OTO[cond::build_oto → cond::place_oto]
        OD -->|sd / sdma| SIG[sd::sd / sdma::sdma]
        SIG -.->|σ 계산 공유| LSIG[analytics sigma::daily_sigma]
        SDV -.-> LSIG
        OD -->|signal / strategy / backtest| STR[strategy 모듈 함수]
        OD -->|list / cancel| OL[order::list / order::cancel]
        OD -->|조건 주문 list / cancel| CL[cond::list_cond / cond::cancel_cond]
        OD -->|status| OST[status::status: sync 조회 → board 상태 → render 화면, input 키 → 취소 전송]
    end
    subgraph Mcp[ toss-mcp · src/bin/toss-mcp/main.rs ]
        MM[main: stdin JSON-RPC 읽기] --> SP[요청별 tokio::spawn]
        SP --> H[handle_request]
        H -->|tools/call| G{도구 이름}
        G --> Q[get_quotes]
        G --> P[get_prices]
        G --> C[get_candles]
        G --> RK[get_rankings]
        G --> B[get_balance]
        Q --> RESP[ok / err 응답]
        P --> RESP
        C --> RESP
        RK --> RESP
        B --> RESP
        RESP --> OUT[stdout writer]
    end
    subgraph Kiwoom[ kiwoom-ticker · src/bin/kiwoom-ticker/ ]
        KM[main] --> KD{명령}
        KD -->|호가 시세| KR[args::parse_args → live::run: fetch → book → book::screen]
        KD -->|prob| KP[prob::parse_args → prob::run]
        KD -->|sd| KSD[sd::parse_args → sd::run]
        KD -->|ma| KMA[ma::parse_args → ma::run]
    end
    subgraph KiwoomOrder[ kiwoom-order · src/bin/kiwoom-order/ ]
        KOM[main] --> KOP[parse] --> KOL[login: 실전 서버 토큰] --> KOD{명령}
        KOD -->|status --once / balance| KOS[status::status / balance: fetch → screen::render]
        KOD -->|status| KOV[status::live::run: 국내 00·04·0B 또는 미국 F4·F5·FE 한쪽만 접속, 알림 → fetch, 체결가 → revalue → screen::render → view::frame]
        KOD -->|buy / sell| KOO[order::order: quote → screen 확인 y → send::send]
        KOD -->|sdma| KOM2[sdma::sdma: σ 계산 → 확인 y → 매수 send → 체결 대기 → 매도 send]
        KOD -->|cancel| KOC[order::cancel: 미체결 찾기 → screen 확인 y → send::send]
    end
    subgraph HantuOrder[ hantu-order · src/bin/hantu-order/ ]
        HOM[main] --> HOP[parse] --> HOL[login: 저장된 토큰, 계좌번호] --> HOD{명령}
        HOD -->|status / balance| HOS[status::status / balance: fetch → screen::render]
        HOD -->|buy / sell| HOO[order::order: Kis::stock_price → screen 확인 y → send::send → Kis::post]
        HOD -->|cancel| HOC[order::cancel: Kis::open_orders → screen 확인 y → send::send → Kis::post]
    end
```

## 공통 인증·통신 호출

대부분의 토스 REST 기능은 `TokenCache`와 `toss`·`http` 모듈을 공유한다. 시간 제한(`http::client`), 오류 분류(`http::kind`), 조회 재시도(`http::with_retry`)는 네이버·야후·키움도 같은 것을 쓴다. 주문·취소 요청에는 `with_retry`를 쓰지 않는다. 웹소켓 기능은 `hub::connect`를 거쳐 가능하면 프로세스 간 로컬 허브를 재사용한다.

```mermaid
flowchart LR
    Caller[각 명령의 run / 도구 함수] -->|REST 단건| AG[toss::api_get]
    AG --> WT[toss::with_token]
    WT --> TC[TokenCache::get]
    WT -->|401| INV[TokenCache::invalidate]
    INV --> TC
    WT --> AT[toss::api_get_token]
    AT --> WR[http::with_retry]
    Caller -->|네이버·야후| GP[http::get_public]
    GP --> WR
    Caller -->|키움 조회| KR[kiwoom_rest::read]
    KR --> WR
    KR --> RP[TokenManager::request_page]
    Order[키움 주문] -->|재시도 없음| RP
    Caller -->|REST 병렬 조회| FA[toss::fetch_all]
    FA --> TC
    FA --> AT
    FA -->|401 난 항목 재조회| TC
    Caller -->|실시간 구독| HC[hub::connect]
    HC --> LC[connect_local]
    HC -->|허브 없음 / 접속 실패| HUB[try_become_hub]
    HUB --> CU[connect_url: 토스 웹소켓]
    HC -->|최종 대체 경로| CD[connect_direct]
```

## toss-ticker 기능별 주요 흐름

| 기능 | 호출 흐름 | 결과 처리 |
| --- | --- | --- |
| 기본 실시간 시세 | `main → seed_quotes → api_get / candles::fetch_daily → hub::connect → run_session` | 웹소켓 메시지를 `apply_message`로 반영하고 `box_view → book_box::book_box → screen / render → book_box::draw`로 터미널에 표시한다. 연결이 끊기면 토큰 갱신 여부를 판단하고 재연결한다. |
| 랭킹 | `main → rank::parse_args → rank::run → api_get` | 이름 보충은 `fill_names → fetch_all`, 출력은 `render`가 맡는다. 반복 모드에서는 이전 스냅샷과 `same_snapshot`을 비교한다. |
| 차트 | `main → chart::parse_args → chart::run → fetch / fetch_name` | 초기 일봉·분봉을 불러오고, 실시간 모드에서는 웹소켓 체결을 `apply_trade`로 봉에 반영한다. REST 재동기화와 `render`로 화면을 갱신한다. |
| 수익률 히스토그램 | `main → histo::parse_args → histo_toss::run → candles::fetch_daily` | `daily_returns → render`가 수익률 표본을 요약해 표시한다. |
| 목표 수익 확률 | `main → prob_toss::parse_args → prob_toss::run → candles::fetch_daily` | `prob` 모듈의 통계·표시 함수로 계산한다. 실시간 모드에서는 `connect_ws → apply_trade → screen`을 사용한다. |
| 몬테카를로 시뮬레이션 | `main → montecarlo::parse_args → mon_toss::run → candles::fetch_daily_many` | `analytics::montecarlo::simulate`가 경로를 만들고 `tui::montecarlo::render`가 그림과 표를 그린다. `-tick`은 `mon_tick::run → candles::fetch_minutes`로 1분봉을 받고, 웹소켓 체결마다 `intraday::Minutes::trade → simulate → render_minutes`를 다시 돈다. |
| 계좌 전체 몬테카를로 | `main → montecarlo::account::parse_args → mon_account::run → my_account::load(account::fetch_balance + kiwoom_account::fetch_balance) → candles::fetch_daily_many + fx::fetch_daily` | `montecarlo::account::History::new`가 한국 날짜 하루에 국내 등락·환율과 전날 미국 등락을 묶고, `simulate`가 하루를 통째로 뽑는다. `tui::montecarlo::account::render`가 화면을 그린다. |
| 시장 지도 | `main → market_map::parse_args → map::run → public::marketcap::fetch` | 순위와 칸 크기는 네이버, 현재가는 `fetch_prices`(토스 REST, 1초), 등락 기준은 `fetch_daily`로 받아 `Board`가 합친다. 토스가 안 되면 네이버 등락률을 쓴다. 증권사 추천은 `fetch_picks → analyst::fetch`로 1시간마다 받는다. `analytics::treemap::layout`이 칸을 나누고 `tui::market_map::render`가 칠한다. |
| 시장 변동성 | `main → volatility::parse_args → vol::live(파이프나 --once면 vol::once) → public::index::fetch_daily / fetch_now` | `analytics::volatility`의 `rolling`·`Zones`가 20일 변동성과 단계를 구하고 `tui::volatility`의 `render_vix`·`render_index`가 막대와 선그래프를 그린다. 실시간 화면은 10초마다 현재값을, 30분마다와 거래일이 바뀔 때 일봉을 다시 받는다. |
| ROE·PBR 산점도 | `main → scatter::parse_args → sc::run → map::Board` | 순위·현재가는 시장 지도의 `Board`를 같이 쓰고, `public::bookvalue::fetch`가 EPS·BPS를, `fetch_past`가 고른 종목의 지난 결산을 받는다. `analytics::scatter::Fit`이 선을 맞추고 `tui::scatter::render`가 그린다. 고른 종목의 호가는 `sml_book::Books`와 `sml::panel`을 같이 쓴다. |
| 업종별 베타 | `main → tui beta::parse_args → beta::run → public::adjusted::fetch_daily` | 야후 수정 종가로 `analytics::sml::recent_beta`가 업종 ETF마다 시장 ETF 대비 베타와 R²를 구하고 `tui::beta::render`가 베타 큰 순으로 표를 그린다. `beta map`이면 `render_map`이 업종 × 기간 히트맵을 그린다(색은 `corrmap`과 공용). |
| 평균 수익률 비교 | `main → tui anova::parse_args → anova::run → public::adjusted::fetch_daily` | 야후 수정 종가를 `returns::common_returns`로 같은 날짜에 맞추고 `analytics::anova`의 `anova`·`ancova`가 분산분석표와 같은 날끼리의 검정을 계산한다. `tui::anova::render`가 표와 판정을 그린다. |
| 유난했던 구간과 이벤트 스터디 | `main → tui evt::parse_args → evt::run → public::adjusted::fetch_first, fetch_daily / public::disclosure::fetch_disclosures` | 야후 수정 종가를 `analytics::evt::align`으로 시장과 같은 날짜에 맞추고 `strongest`(구간), `relation`(상관·베타), `abnormal`·`pooled`(이벤트 스터디)를 계산한다. 국내 공시는 네이버에서 받는다. `tui::evt::screen`이 화면을 그리고, 터미널이면 `evt::browse`가 크게 움직인 날의 번호를 받아 `evt_detail::run`을 부른다. |
| 한국 시가 갭 예상 | `main → tui gap::parse_args → gap::run → public::adjusted::fetch_live, fetch_live_unadjusted` | 미국 지표 넷을 `analytics::gap::UsDays`로 같은 날짜에 맞추고, 한국이 닫힌 사이의 미국장을 `between`으로 합친다. `forecast`가 종목마다 칼만 필터(`Filter`)로 계수를 날마다 고치며 예상 갭과 80% 범위, 확률 분포(`Dist`), 지난 500거래일 설명력을 구하고 `tui::gap::render`가 표를, `gap chart`면 `tui::gap::chart::render`가 분포 그림을 그린다. 한국 장이 이미 열렸으면 `gap::build`가 그날의 예상과 실제를 견주게 한다. |
| 주가 예측 | `main → tui prd::parse_args → prd::run → public::adjusted::fetch_live` | 야후 수정 종가 250개로 `analytics::prd::forecast`가 BSTS 모형을 깁스 표본추출(8줄기를 스레드로 나눠)해 날짜별 백분위와 마지막 날의 표본을 만들고, `tui::prd::render`가 범위 그림·분포 막대·표를 그린다. 앞으로 주가 예측 기능은 이 명령에 넣는다. |
| 배당락 오차율 | `main → tui dividend::parse_args → finance::dividend → finance::ex_data → public::adjusted::fetch_unadjusted / public::disclosure::fetch_dividend_decisions` | 배당을 되돌리지 않은 야후 일봉과 배당을 종목과 시장 ETF에서 받는다. `tui::exdiv`의 `brief`(`div` 요약)와 `render`(`div ex`)가 `analytics::exdiv`의 `events`(배당락마다 이론과 실제), `overall`(합친 오차율과 95% 구간), `next`(다음 예상)로 표를 그린다. |
| 크게 움직인 날의 이슈 | `main → tui evt_detail::parse_args → evt_detail::run → public::article::fetch_reports, fetch_news / public::disclosure::fetch_disclosures / public::flow::fetch_stock_before` | 종목·날짜를 생략하면 `evt`가 `evt_detail::remember`로 저장한 마지막 화면에서 가져온다. 주가는 `analytics::evt::abnormal`로 계산하고 `tui::evt_detail::render`가 그린다. |
| 외국인·기관 수급 | `main → tui flow::parse_args → flow::run → brokers flow::fetch_days / public::flow::fetch_stock, fetch_market` | 종목은 토스의 투자자별 매매에 `candles::fetch_daily_cached`의 종가를 날짜로 맞추고, 키가 없거나 실패한 종목은 네이버에서 받는다. 시장 전체는 네이버에서 하루씩 받는다. `tui::flow::render`가 표와 합계를 그린다. |
| 공매도 | `main → tui short::parse_args → short::run → brokers short::fetch_days / Session::short_interest` | 국내는 토스의 일별 공매도에 `candles::fetch_daily_cached`의 종가를 날짜로 맞춰 `tui::short::render_kr`이 표를 그린다. 미국은 야후 공매도 잔고를 `render_us`가 한 줄씩 그리며 토스 키를 쓰지 않는다. |
| 채권 호가 | `hantu-ticker main → tui bond::parse_args → bond::run → brokers kis::fetch_bonds / Kis::book / Kis::price` | 종목 목록에서 `core::bond`의 `latest_treasuries`나 `search`로 종목을 고르고, `Kis`가 저장된 토큰으로 호가를 받는다. `tui::bond::screen`이 상자를 그린다. |
| 국고채 수익률 곡선 | `hantu-ticker main → tui bond::parse_args(yc) → yield_curve::run → brokers public::bond::fetch_treasury_yields / Kis::price` | 곡선은 네이버의 국고채 지표금리, 종목은 `Kis`의 체결 수익률이다. 없으면 `Kis::book`의 1호가 가운데, 그다음 `core::bond::treasury_yield`로 마지막 가격에서 계산한다. 조회는 `poll_curve`와 `poll_bonds` 태스크가 맡고, 번호 키(`sml::TtyKeys`)를 누르면 `poll_bonds`가 그 종목의 호가를 받아 `tui::bond::screen`으로 그린다. `tui::yield_curve::render`가 곡선과 표를 그리며 차이는 `core::bond::curve_at`으로 잰다. |
| 선물·옵션 호가 | `hantu-ticker main → tui futopt::parse_args → futopt::run → brokers kis::futopt::fetch_contracts(주식 상품은 fetch_stock_contracts) / Kis::fo_book / Kis::fo_quote → kis::live::Live` | `core::futopt`가 시각으로 주간·야간을 정하고 상품, 월물과 행사가를 고른다. 한 번 조회한 뒤 `Live`가 웹소켓으로 호가와 체결을 보내고, 장이 바뀌면 처음부터 다시 고른다. `tui::futopt::screen`이 상자를 그린다. |
| 변동성 목표 비중 | `main → weight::parse_args → wt_toss::run → candles::fetch_daily_many` | `strategy::completed`로 끝난 봉만 남기고 `analytics::weight::from_candles`가 20일 변동성과 목표 비중을 구한다. `tui::weight::render`가 표를 그린다. 주문은 하지 않는다. |
| 계좌 쏠림 점검 | `main → tui risk::parse_args → risk::run → my_account::load → candles::fetch_daily_many + public::sector::fetch` | 잔고는 `mon account`와 같은 `my_account::load`가 합친다. `analytics::concentration`이 업종별 합계와 실질 종목 수를, `montecarlo::account::History::correlation`과 `cluster::groups`가 함께 움직이는 묶음을 구한다. `tui::risk::render`가 표를 그린다. 주문은 하지 않는다. |
| 매매 전략 신호·백테스트 | `main → tui::strategy::parse_args → stg_toss::run → candles::fetch_daily_many` | `strategy::completed`로 끝난 봉만 남기고 `tui::strategy::Body::new`가 `analytics::rules::ALL`의 전략마다 `check`(신호)와 `rules::engine::run`(과거 매매)을 부른다. 주문은 하지 않는다. |
| 증권시장선 | `main → sml_toss::parse_args → sml_toss::run` | `pick_symbols → fetch_names → load_all → load_group → fetch_all`로 종목·시장 자료를 준비하고 `build / build_at → render`한다. 실시간 체결은 `parse_trade`와 `apply_live`를 거쳐 화면을 갱신한다. 기호 키로 고른 종목의 호가는 `sml_book::Books`(REST 조회 + 같은 웹소켓)가 모아 `tui sml::panel`이 오른쪽에 그린다. |
| 관심종목 | `main → split_market → parse_args → run_local` | 목록 편집·조회는 로컬 경로에서 완료할 수 있다. 화면 조회는 `watch::run → Fetcher::rows`로 자료를 모으고 `build_row → sort_rows → render_table`한다. 실시간 체결은 `apply_trade`, REST 보충은 `merge_rest`가 반영한다. `pick`은 `picks::run → analyst::fetch → core picks::merge → save`로 증권사 추천 종목을 목록에 반영한다. |

### 화면 모듈의 파일 구성

큰 화면 모듈은 책임별 하위 파일로 나눈다. 계산·그리기 파일은 통신이나 터미널 상태를 쓰지 않으므로 단위 테스트로 바로 검증할 수 있다. 바깥에서는 이전처럼 `sml::build`, `watch::Tech`, `chart::render`로 쓴다.

| 모듈 | 본체에 남는 것 | 하위 파일 |
| --- | --- | --- |
| `crates/tui/src/sml.rs` | 옵션, 조회 결과 모으기, 화면 조립 | `render` 그래프·표, `keys` 키 입력. β·알파·궤적 계산은 `crates/analytics/src/sml.rs` |
| `src/watch.rs` | 목록 파일, 옵션, 시세 조회(`Fetcher`), 실행 루프 | `row` 응답 → 행·체결 반영, `picks` 증권사 추천 반영, `pick_live` 추천 표 실시간 갱신, `pick_notify` 새 추천 알림, `crates/tui/src/watch.rs` 표 그리기. RSI·이동평균 계산은 `crates/analytics/src/tech.rs` |
| `src/chart.rs` | 옵션, 봉 조회, 체결 반영, 실행 루프 | `crates/tui/src/chart.rs` 캔들·선·거래량·시간 축 그리기 |
| `crates/tui/src/quotes.rs` | 없음 (상태 `Board`는 `crates/core/src/quotes.rs`) | `render` 상자 그리기. 네이버·야후 조회와 응답 해석은 `crates/brokers/src/public/quotes.rs` |
| `crates/tui/src/`의 `prob.rs`, `bollinger.rs` | 옵션 | `render` 표 그리기. 계산은 `crates/analytics/src/`의 `prob.rs`, `bollinger.rs` |

## toss-order 주문 흐름

```mermaid
flowchart TD
    M[main] --> P[cli::parse]
    P --> CK[주문 입력 사전 검증]
    CK --> BUILD{요청 본문 생성}
    BUILD -->|일반 매수·매도| BO[order::build_order]
    BUILD -->|매수 + 익절| BC[cond::build_oto]
    BUILD -->|전략 명령| SA[strategy_args → Strat(ma-cross / bol) / fee_rate 검증]
    CK --> AUTH[load_credentials → Api::new]
    AUTH --> DISPATCH{명령 디스패치}
    BO --> DISPATCH
    BC --> DISPATCH
    DISPATCH -->|buy / sell| PLACE[order::place]
    PLACE --> DRY[print_dry_run]
    PLACE --> SEND[확인 후 API 요청]
    DISPATCH -->|σ 익절 주문| RES[cond::resolve_oto]
    RES --> PLACEOTO[cond::place_oto]
    DISPATCH -->|익절 설정·조회·취소| COND[cond 함수]
    DISPATCH -->|sd / sdma| SIG[sigma 함수]
    DISPATCH -->|signal / strategy / backtest| STR[strategy 함수]
    STR --> CORE[strategy 공용 계산]
    DISPATCH -->|주문 조회·취소| ORD[order::list / order::cancel]
```

`order::place`와 `cond::submit_cond`는 dry-run이면 요청을 출력하고, 실제 실행이면 사용자 확인 후 API를 호출하는 경로를 둔다. 본문 생성·검증은 인증 준비 단계보다 먼저 수행된다.

## toss-mcp 요청 흐름

```mermaid
sequenceDiagram
    participant C as MCP 클라이언트
    participant M as rpc::serve
    participant H as handle_request
    participant T as 도구 함수
    participant API as 인증·REST 계층
    C->>M: stdin JSON-RPC 한 줄
    Note over C,M: notifications/cancelled를 받으면 그 요청의 태스크를 멈추고 응답하지 않는다
    M->>M: JSON 파싱 후 요청별 태스크 생성
    M->>H: method, id, params 전달
    H->>T: tools/call의 도구 이름으로 선택
    T->>API: TokenCache / REST 조회
    API-->>T: 값 또는 오류
    T-->>H: Result<Value>
    H-->>M: ok 응답(content, isError)
    M-->>C: 직렬화된 JSON 한 줄
```

## 공용 도메인 모듈 의존

```mermaid
flowchart LR
    FEAT[차트·확률·히스토그램·SML·관심종목·MCP] --> CND[candles: 일봉 조회와 캔들 파싱]
    FEAT --> Q[quotes: 네이버/Yahoo 시세·환율·보드]
    FEAT --> F[fundamentals: EPS·PER 자료]
    FEAT --> SY[symbol: 국내/해외 판별·코드 정규화]
    FEAT --> P[prob: 확률 계산·표시]
    FEAT --> TX[text: 표시 폭·채움·자르기]
    ORD --> TX
    FEAT --> VA[value: 응답 값을 숫자로]
    ORD --> VA
    CND --> FI[file: 임시 파일에 쓰고 바꿔 넣기]
    ORD[toss-order 전략] --> ST[analytics::strategy: 이동평균·볼린저 하단·백테스트]
    ORD --> CND
    TICK[src/main.rs · quote.rs · sml_book.rs] --> BB[book_box: 호가 상자·터미널 출력]
    TICK --> CLI[cli: Ctrl-C 종료·커서 되살리기]
    LIVE[실시간 기능] --> HUB[hub: 로컬 웹소켓 허브]
    LIVE --> WS[ws: 구독 선언·오류 분류]
    AUTH[auth: 자격증명·토큰] --> HTTP[http: REST·재시도]
    AUTH --> FI
    HUB --> FI
```

표시 폭 계산·채움·자르기는 `text`, 문자열 숫자 해석은 `value`, 파일 저장은 `file` 한 곳에만 둔다. 화면이나 제공자마다 따로 만들지 않는다.

## 범위와 읽는 법

- 화살표는 직접 호출뿐 아니라 호출 결과를 이어받아 수행하는 주요 단계를 나타낸다. Rust 트레이트 구현, 라이브러리 내부 호출, 테스트 전용 헬퍼는 생략했다.
- 파일 기준으로 주요 실행 진입점은 `src/main.rs`, `src/bin/toss-order/main.rs`, `src/bin/toss-mcp/main.rs`, `src/bin/kiwoom-ticker/main.rs`, `src/bin/kiwoom-order/main.rs`, `src/bin/hantu-ticker/main.rs`, `src/bin/hantu-order/main.rs`다.
- 호출 흐름은 저장소 내 정적 소스 기준이다. 런타임 조건(터미널 여부, 인증 상태, 웹소켓 연결 상태)에 따라 표시된 경로 중 일부만 실행된다.
