//! 키움증권 실시간 호가 터미널 뷰어
//!
//! 사용법:
//!   export KIWOOM_APP_KEY=...
//!   export KIWOOM_SECRET_KEY=...
//!   export KIWOOM_MOCK=1          # 모의투자 서버 (없으면 키에 맞는 서버를 자동으로 찾음)
//!   kiwoom-ticker 005930 000660   # 종목코드 생략 시 삼성전자
//!   kiwoom-ticker 005930 -n 5     # 5호가까지만
//!   kiwoom-ticker NVDA NY:IBM     # 미국주식 (거래소는 자동으로 찾음, ND:/NY:/NA:로 지정 가능)
//!
//! 키움 웹소켓에 `0D`(주식호가잔량)와 `0B`(주식체결)를 등록해 10호가 잔량·직전대비, 총잔량, 현재가·체결을
//! 실시간으로 그린다. 시작할 때 REST로 종목명·기준가(`ka10001`)와 현재 호가(`ka10004`)를 받아 장이 쉬는
//! 동안에도 화면이 비지 않게 한다. 연결이 끊기면 알아서 다시 접속하고 등록을 복구한다 (`brokers::kiwoom`).
//! 코드 뒤에 `_NX`(넥스트레이드)·`_AL`(통합)을 붙이면 그 시장 호가를 본다.
//!
//! `kiwoom-ticker prob 005930`: 키움 일봉(`ka10081`, 미국 `usa06012`)으로 지금 사면 1거래일 안에
//! 비용 빼고 +N% 수익 낼 과거 확률을 표와 막대로 보인다 (계산·화면은 `tossinvest_tui::prob`, toss-ticker prob와 같음).
//!
//! `kiwoom-ticker sd 005930`: 같은 키움 일봉으로 최근 250거래일 수익률 표준편차(σ)와 비용 뺀 σ 익절 목표를 한 줄씩
//! 보인다 (계산·표는 `tossinvest_tui::sd`, toss-ticker sd와 같음). 주문은 `kiwoom-order sdma`.
//!
//! `kiwoom-ticker ma 30 005930`: 키움 일봉·현재가로 N일 종가 이동평균과 괴리를 한 줄씩 보인다
//! (계산·표는 `tossinvest_tui::ma`, toss-ticker ma와 같음).
//!
//! `kiwoom-ticker sml kr`: 키움 일봉·실시간 체결로 증권시장선(β 대비 수익률)을 그린다 ([`sml`],
//! 계산·그래프는 `tossinvest_tui::sml`, toss-ticker sml과 같음).
//!
//! 국내와 미국 종목을 함께 보면 한쪽만 실시간이고 다른 쪽은 [`live::POLL_EVERY`]마다 REST로 갱신한다. 키움이 앱키당
//! 웹소켓을 하나만 둬서 국내·미국 연결이 서로 끊기 때문이다. 시각으로 고르고 `m` 키로 바꾼다.
//!
//! 미국주식은 `/api/us/websocket`에 `FE`(체결)·`FT`(10호가)를 등록한다. 시작할 때 `usa20101`(10호가)을
//! 나스닥 → 뉴욕 → 아멕스 순서로 물어 거래소를 찾고, 그 응답으로 종목명·현재가·호가를 먼저 채운다.
//!
//! 모듈: [`args`] 옵션, [`fetch`] REST 조회, [`book`] 종목 상태, [`live`] 호가 화면. 다른 명령은 `<명령>.rs` 하나씩

mod args;
mod book;
mod fetch;
mod live;
mod ma;
mod prob;
mod sd;
mod sml;

use anyhow::Result;
use tossinvest_tui::cli::until_ctrl_c;

#[tokio::main]
async fn main() -> Result<()> {
    let _ = rustls::crypto::ring::default_provider().install_default();
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("prob") {
        let opts = prob::parse_args(&args[1..])?;
        return until_ctrl_c(prob::run(opts)).await;
    }
    if args.first().is_some_and(|a| sd::is_cmd(a)) {
        let Some(opts) = sd::parse_args(&args)? else {
            println!("{}", sd::usage());
            return Ok(());
        };
        return until_ctrl_c(sd::run(opts)).await;
    }
    if args.first().is_some_and(|a| ma::is_cmd(a)) {
        let Some(opts) = ma::parse_args(&args)? else {
            println!("{}", ma::usage());
            return Ok(());
        };
        return until_ctrl_c(ma::run(opts)).await;
    }
    if args.first().is_some_and(|a| sml::is_cmd(a)) {
        let Some(opts) = sml::parse_args(&args[1..])? else {
            println!("{}", sml::usage());
            return Ok(());
        };
        return sml::run(opts).await;
    }
    let Some(opts) = args::parse_args(args)? else {
        println!("{}", args::HELP);
        return Ok(());
    };
    live::run(opts).await
}
