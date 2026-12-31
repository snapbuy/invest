//! 토스증권 주문 CLI (터미널 전용)
//!
//!   toss-order buy  <종목> <수량> [-p 가격] [--tif DAY|CLS|OPG]   수량 주문 (가격 있으면 지정가, 없으면 시장가)
//!   toss-order buy  <종목> --amount <달러>                        미국 시장가 금액 주문
//!   toss-order sell <종목> <수량> [-p 가격] [--tif ...]           매도 (미국 시장가 매도만 소수점 수량 가능)
//!   toss-order sell <종목> --amount <달러>
//!   toss-order buy  <종목> --amount all                          미국: 매수가능 달러 전부로 시장가 매수
//!   toss-order sell <종목> --amount all                          보유수량 전부 시장가 매도 (국내·미국)
//!   toss-order list [--closed] [종목] [-n N]                      미체결(기본) / 종료된 주문
//!   toss-order cancel <주문ID>                                    주문 취소
//!   toss-order log [-n N] / resolve <기록번호>                     주문 기록 보기 / 증권사 내역과 견줘 보고 불명 주문 풀기
//!   toss-order status [종목] [--once] [--interval 30]             주문 상태 실시간 모니터(웹소켓 personal:order) + 계좌 잔고·보유종목,
//!                                                                 화면에서 미체결 번호 입력 → y로 취소
//!
//!   조건주문 (토스 서버가 감시 → 이 프로그램을 켜 둘 필요 없음):
//!   toss-order buy <종목> <수량> -p 가격 --take-profit 3%          OTO: 지정가 매수 체결 후 +3% 지정가 매도 감시
//!   toss-order take-profit <종목> 3% [수량|all] [--market] [--base 기준가]
//!                                                                 보유분 익절: 평균단가(또는 기준가) +3%에 매도
//!   toss-order sd <종목> <수량> [-p 가격]                          250일 일간 수익률 표준편차(σ)만큼 비용 빼고 수익 나면 자동 매도:
//!                                                                 지정가(기본 현재가) 매수 + 익절 OTO (σ 값만 보기는 toss-ticker sd)
//!   sd·sdma 앞에 숫자를 붙이면 σ 산출기간(거래일): toss-order sdma 30 <종목> (기본 250, --days N과 같음)
//!   toss-order sdma <종목> [수량|all]                              시장가 매수(기본 매수가능 금액 전부) → 체결되면 보유수량 전부를
//!                                                                 평균단가 기준 σ 익절 지정가 매도 조건주문으로 자동 등록 (확인 y 한 번)
//!   --take-profit sigma / take-profit <종목> sigma                   σ 익절을 buy·보유분·strategy에도 (1.5sigma처럼 배수 가능)
//!   toss-order list --cond [--closed] [종목]                      조건주문 목록
//!   toss-order cancel --cond <조건주문ID>                         조건주문 취소 (이미 나간 주문은 그대로)
//!
//!   매매 전략 (신호 계산은 crates/analytics/src/strategy.rs, 일봉 기준 하루 한 번 직접 실행):
//!   toss-order signal   [ma-cross] <종목> [--fast 20 --slow 60]       신호만 조회 (주문 없음)
//!   toss-order strategy [ma-cross] <종목> <수량|--amount A> [-p 가격] [--take-profit R]
//!                                                                 매수 신호면 미보유일 때만 매수, 매도 신호면 보유분 전량 시장가 매도
//!   toss-order backtest [ma-cross] <종목> [--days 500] [--fee 0.1]  과거 일봉으로 성과 확인 (주문 없음)
//!   toss-order signal|strategy|backtest bol [30] <종목> ...          볼린저 하단 매수·홀딩: 미보유면 밴드 하단에 지정가 매수, 매도 없음
//!
//!   공통: --account <accountSeq> (생략 시 첫 계좌), --dry-run (보낼 요청만 출력)
//!
//! 안전장치:
//!   - 주문·취소는 내용을 보여준 뒤 터미널에서 직접 `y`를 입력해야 전송된다.
//!     표준입력이 터미널이 아니면(파이프, 스크립트, AI 에이전트 등) 거부한다. 확인 생략 옵션은 일부러 두지 않음.
//!   - clientOrderId(멱등성 키)를 붙인다. 401 재시도는 같은 키로 보낸다.
//!   - 모든 주문·취소는 보내기 전에 기록한다(`log`). 결과가 불명확한 주문(타임아웃, 5xx 등)은 다시 보내지 않고,
//!     `resolve`로 풀 때까지 같은 종목·방향의 새 주문도 막는다. kiwoom-order와 같은 규칙 (docs/order-safety.md)
//!   - 지정가가 현재가와 10% 넘게 다르거나 예상금액이 매수가능 금액을 넘으면 확인 화면에 경고를 띄운다.
//!   - 이 기능은 MCP 서버(toss-mcp)에는 노출하지 않는다.
//!
//! 코드 구성:
//!   command.rs   명령 이름 → 검증된 명령 → 실행. 터미널·인증이 필요한지도 여기서 정한다
//!   cli.rs       인자 파싱·입력 검증(숫자, 주문ID, 만료일)·터미널 확인. 네트워크 없음
//!   api.rs       주문 API 호출(인증·계좌 헤더, 401 재시도, 에러 메시지, 응답 없는 주문 안내)
//!   order.rs     일반 주문 본문·확인 화면·전송, 주문 조회·취소
//!   cond.rs      조건주문(OTO, 보유분 익절) 본문·확인 화면·전송, 조회·취소
//!   sigma.rs     σ 익절 공통: 옵션 해석, σ 조회
//!   sd.rs        `sd`: 지정가 매수 + σ 익절 조건주문
//!   sdma.rs      `sdma`: 시장가 매수 → 체결 확인 → 매도 등록 (sdma/: args 인자, account 조회, screen 확인 화면)
//!   strategy.rs  signal / strategy / backtest 명령 (strategy/: args 인자, report 결과 문자열)
//!   candles.rs   신호·σ 계산용 일봉 조회
//!   status.rs    status 명령: 실시간 주문 이벤트·미체결·잔고 화면, 화면에서 취소
//!                (status/: board 상태, sync 조회, input 키 입력, render 화면 문자열)
//!   인증·토큰은 crates/brokers/src/auth.rs, REST 공통은 crates/brokers/src/toss.rs와 crates/core/src/http.rs에 있다.

mod api;
mod candles;
mod cli;
mod command;
mod cond;
mod lookup;
mod order;
mod sd;
mod sdma;
mod sigma;
mod status;
mod strategy;

#[cfg(test)]
mod http_tests;
#[cfg(test)]
#[path = "../../../tests/support/mock_http.rs"]
mod mock_http;
#[cfg(test)]
#[path = "../../../tests/support/order_rules.rs"]
mod order_rules;
#[cfg(test)]
mod response_tests;
#[cfg(test)]
#[path = "../../../tests/support/responses.rs"]
mod responses;
#[cfg(test)]
mod rule_tests;

use anyhow::Result;
use tossinvest_brokers::auth::load_credentials;
use tossinvest_core::order_safety::require_terminal;
use tossinvest_core::price;

use crate::{
    api::Api,
    cli::{confirm, USAGE},
    command::Request,
};

#[tokio::main]
async fn main() -> Result<()> {
    let _ = rustls::crypto::ring::default_provider().install_default();
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let Some(cmd) = argv.first().map(|s| s.to_lowercase()) else {
        println!("{USAGE}");
        return Ok(());
    };
    // 주문 기록 보기는 인증도 네트워크도 필요 없고, resolve는 조회에 실패해도 풀 수 있다
    match cmd.as_str() {
        "log" => return api::journal()?.print_log(&argv[1..]),
        "resolve" => {
            require_terminal()?;
            return api::journal()?.resolve(&argv[1..], lookup::lookup, confirm).await;
        }
        _ => {}
    }
    let req = Request::parse(&cmd, &argv[1..])?;
    // 확인을 받을 수 없으면 조회도 하기 전에 멈춘다
    if req.needs_terminal() {
        require_terminal()?;
    }
    match load_credentials() {
        Ok((id, secret)) => req.run(&mut Api::new(id, secret)?).await,
        Err(e) => req.without_credentials(e),
    }
}
