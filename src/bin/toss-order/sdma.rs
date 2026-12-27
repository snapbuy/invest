//! `sdma [기간] <종목> [수량|all]`: 시장가 매수 → 체결 확인 → 보유 전량 σ 익절 매도 조건주문
//!
//! 나눈 방식: sdma/args.rs 인자와 매수 방법, sdma/account.rs 조회와 체결 확인, sdma/screen.rs 확인 화면.
//! 여기에는 순서만 둔다: 검증 → σ → 안전 확인 → 조회 → 확인 화면 → `y` → 매수 → 체결 확인 → 매도 등록.
//! kiwoom-order의 sdma도 같은 모양으로 나뉘어 있다.

mod account;
mod args;
mod screen;

use std::time::Duration;

use anyhow::Result;
use reqwest::Method;
use tossinvest_analytics::sigma::SDMA_FILL_WAIT;
use tossinvest_core::order_safety::{Action, Intent};

use self::{
    account::{before_buy, position, wait_done},
    args::{buy_as, buy_body, parse, split_qty, SdmaReq},
    screen::print_confirm,
};
use crate::{
    api::{client_order_id, Api, COND_PATH},
    cli::{confirm, Args},
    cond::{build_take_profit, print_cond_dry_run, send_cond},
    order::print_dry_run,
    price::{fmt_price, take_profit_price},
    sigma::{fetch_sigma, sigma_days, SigmaTp},
};

/// `sdma <종목> [수량|all]`: 시장가로 (기본 매수가능 금액 전부) 사고, 체결되면 보유수량 전부를
/// 평균단가 × (1+비용) × (1+σ) 지정가 매도 조건주문으로 자동 등록한다. 확인(`y`)은 한 번에 받는다.
pub async fn sdma(api: &mut Api, a: &Args) -> Result<()> {
    sdma_with(api, a, None, SDMA_FILL_WAIT, Duration::from_secs(1), confirm).await
}

/// `sigma`를 주면 일봉을 받지 않고 그 값을 쓴다. `fill_wait`는 체결을 기다리는 시간, `gap`은 조회 간격.
/// 실제 명령은 항상 [`sdma`]를 거치고 테스트만 값을 바꾼다
pub async fn sdma_with(
    api: &mut Api,
    a: &Args,
    sigma: Option<SigmaTp>,
    fill_wait: Duration,
    gap: Duration,
    ask: impl Fn(&str) -> Result<bool>,
) -> Result<()> {
    let r = parse(a)?;
    let symbol = &r.symbol;
    let s = match sigma {
        Some(s) => s,
        None => fetch_sigma(api, symbol, r.k, r.fee, sigma_days(a)?).await?,
    };
    println!("{}", s.detail(symbol));

    let account = api.account(a.account).await?;
    if !a.dry_run {
        // 매수 뒤 익절 매도까지 이어서 내므로 두 방향 모두 확인한다
        api.journal.check(Some(account), symbol, &[Action::Buy, Action::Sell])?;
    }
    let before = before_buy(api, account, symbol, r.currency).await?;
    let order = buy_as(&r, &before)?;
    let (buy, what, est) = buy_body(&r, &order, before.last);
    print_confirm(&r, &s, &before, &order, &what, est, account);

    if a.dry_run {
        print_dry_run(&buy)?;
        println!("(체결 후) POST {COND_PATH}: 보유수량 전부, 평균단가 +{:.2}%에 매도", s.rate());
        return Ok(());
    }
    if !ask("\n시장가 매수 후 익절 매도 조건주문까지 자동으로 등록할까요?")? {
        println!("취소했습니다. 주문을 보내지 않았습니다.");
        return Ok(());
    }

    let intent =
        Intent { action: Action::Buy, symbol: symbol.clone(), account: Some(account), summary: what, body: buy };
    let order_id = api.order(Method::POST, "/api/v1/orders", &intent).await?;
    println!("\n매수 주문 접수됨  orderId {order_id}");

    wait_done(api, account, &order_id, fill_wait, gap).await;
    let manual = format!("toss-order take-profit {symbol} {}sigma all", r.k);
    let (held, avg) = position(api, account, symbol).await?;
    let held_before = before.held;
    if held <= held_before + 1e-9 {
        println!(
            "\x1b[33m{}초 안에 체결이 확인되지 않아 익절 조건주문은 등록하지 않았습니다 (장 시작 전이면 장 시작 후 체결됩니다).\x1b[0m\n  체결 확인 후 직접 등록하세요: {manual}",
            fill_wait.as_secs()
        );
        return Ok(());
    }
    println!("체결 확인: 보유 {held_before} → {held}주");
    let Some(avg) = avg else {
        println!(
            "\x1b[33m평균단가를 확인하지 못해 익절 조건주문을 등록하지 않았습니다.\x1b[0m\n  직접 등록하세요: {manual}"
        );
        return Ok(());
    };
    register_sell(api, account, &r, &s, held, avg, &manual).await
}

/// 보유 전량의 익절 매도 조건주문을 낸다. 정수 부분은 지정가, 소수점 부분은 시장가로 나눠 등록한다
async fn register_sell(
    api: &mut Api,
    account: i64,
    r: &SdmaReq,
    s: &SigmaTp,
    held: f64,
    avg: f64,
    manual: &str,
) -> Result<()> {
    let SdmaReq { symbol, kr, currency, expire, .. } = r;
    let (whole, frac) = split_qty(held);
    let tp = take_profit_price(avg, s.rate(), *kr);
    println!("  평균단가 {} → 감시가 {tp} {currency} ({})", fmt_price(avg, *kr), s.label());
    let mut failed = None;
    if let Some(q) = &whole {
        let body = build_take_profit(symbol, q, avg, s.rate(), false, expire, &client_order_id());
        match send_cond(api, account, Action::Sell, &body, format!("{tp} {currency} × {q}주")).await {
            Ok(id) => println!("익절 조건주문 등록됨: {q}주 {tp} {currency} 지정가 매도, ~{expire}  ({id})"),
            Err(e) => {
                let _ = print_cond_dry_run(&body);
                failed = Some(e.context(format!(
                    "매수는 체결됐지만 익절 조건주문은 접수를 확인하지 못했습니다. 등록되지 않았으면 직접 등록하세요: {manual}"
                )));
            }
        }
    }
    if let Some(q) = &frac {
        let body = build_take_profit(symbol, q, avg, s.rate(), true, expire, &client_order_id());
        match send_cond(api, account, Action::Sell, &body, format!("{tp} {currency} × {q}주")).await {
            Ok(id) => println!(
                "익절 조건주문 등록됨: 소수점 {q}주 {tp} {currency} 도달 시 시장가 매도, ~{expire}  ({id})"
            ),
            Err(e) => println!(
                "\x1b[33m소수점 {q}주는 조건주문이 등록되지 않았거나 확인되지 않았습니다 ({e:#}).\n  등록되지 않았으면 {tp} {currency} 이상이 되면 정규장(종료 1시간 전까지)에 직접 파세요: toss-order sell {symbol} {q}\x1b[0m"
            ),
        }
    }
    match failed {
        Some(e) => Err(e),
        None => Ok(()),
    }
}
