//! `kiwoom-order sdma [기간] <종목> [수량|all]`: 시장가 매수 → 체결 확인 → 보유 전량 σ 익절 지정가 매도
//!
//! `toss-order sdma`와 같은 흐름·같은 식이다. 매도가 = 평균단가 × (1 + 왕복 비용) × (1 + k×σ), 호가 단위로 올림.
//! 다른 점은 키움 REST API에 조건주문(감시 주문)이 없어서, 목표가에 일반 지정가 매도를 바로 내 둔다는 것이다.
//! 지정가 주문은 당일만 유효하므로 그날 체결되지 않으면 다음 거래일에 다시 내야 한다.
//!
//! 확인 `y`는 매수 전에 한 번 받고 매도까지 이어서 보낸다. 매수가 거절되면 아무것도 남지 않고,
//! 매수 결과를 알 수 없거나 체결을 확인하지 못하면 매도는 내지 않고 직접 할 일을 안내한다.
//!
//! 나눈 방식: sdma/args.rs 인자, sdma/account.rs 조회와 체결 확인, sdma/screen.rs 확인 화면. 여기에는 순서만 둔다.

mod account;
mod args;
mod screen;
#[cfg(test)]
mod tests;

use anyhow::{anyhow, bail, Result};
use tossinvest_analytics::sigma::{all_in_qty, sigma_from_candles, SigmaTp, MIN_RETURNS, SDMA_BUFFER_PCT};
use tossinvest_brokers::kiwoom::{Rejected, TokenManager};
use tossinvest_brokers::kiwoom_rest::{completed_daily, quote};
use tossinvest_core::order_safety::{confirm, Action, Journal};
use tossinvest_core::price::{fmt_price, take_profit_price};
use tossinvest_tui::book_box::fmt_qty;

use self::{
    account::{cash_limit, fetch_held, wait_balance, wait_filled, WAIT},
    screen::{print_confirm, unit, Shown},
};
use crate::api::money;
use crate::order::{order_call, print_dry_run, send, Qty, Req, Side};

pub use self::{
    account::Wait,
    args::{parse, SdmaReq},
};

pub async fn sdma(t: &TokenManager, j: &Journal, r: &SdmaReq) -> Result<()> {
    run(t, j, r, &WAIT, confirm).await
}

pub async fn run(
    t: &TokenManager,
    j: &Journal,
    r: &SdmaReq,
    wait: &Wait,
    ask: impl Fn(&str) -> Result<bool>,
) -> Result<()> {
    let q = quote(t, &r.symbol).await?;
    let us = q.us.as_ref().map(|(x, s)| (x.as_str(), s.as_str()));
    let (usd, kr) = (us.is_some(), us.is_none());
    let symbol = us.map_or(r.symbol.as_str(), |(_, s)| s);
    if !r.dry_run {
        // 매수 뒤 익절 매도까지 이어서 내므로 두 방향 모두 확인한다
        j.check(None, symbol, &[Action::Buy, Action::Sell])?;
    }
    let last = q.last.ok_or_else(|| anyhow!("{symbol} 현재가를 받지 못했습니다"))?;

    let cs = completed_daily(t, &r.symbol, &q, r.days + 1).await?;
    let s: SigmaTp = sigma_from_candles(&cs, r.k, r.fee, r.days).ok_or_else(|| {
        let min = MIN_RETURNS.min(r.days);
        anyhow!("{symbol}: 일봉이 {}개뿐이라 표준편차를 계산할 수 없습니다 (수익률 {min}개 이상 필요)", cs.len())
    })?;
    println!("{}", s.detail(symbol).replace("감시가", "매도가"));

    // 체결 뒤 잔고가 늘었는지로 확인하므로, 지금 잔고를 모르면 주문하지 않는다
    let before = fetch_held(t, usd, symbol).await.map_err(|e| e.context("보유수량 조회 실패"))?;
    // 시장가가 현재가보다 조금 비싸게 체결돼도 되도록 여유를 둔 가격으로 물어본다
    let limit = cash_limit(t, &q, symbol, &take_profit_price(last, SDMA_BUFFER_PCT, kr)).await;
    let qty = match (r.qty, &limit) {
        (Some(n), _) => n,
        (None, Err(e)) => bail!("주문가능수량을 조회하지 못했습니다. 수량을 지정하세요 ({e:#})"),
        (None, Ok((cash, max))) => match all_in_qty(*cash, last, r.fee).min(*max) {
            0 => bail!(
                "주문가능 {}로는 {symbol}을(를) 1주도 살 수 없습니다 (현재가 {})",
                money(Some(*cash), usd),
                money(Some(last), usd)
            ),
            n => n,
        },
    };
    let est_tp = take_profit_price(last, s.rate(), kr);
    print_confirm(r, &Shown { q: &q, s: &s, last, qty, before, limit: &limit });

    let req = |side, price| Req {
        side,
        symbol: r.symbol.clone(),
        qty: Qty::All,
        price,
        exchange: r.exchange.clone(),
        dry_run: false,
    };
    let buy = |n| order_call(&req(Side::Buy, None), us, n);
    if r.dry_run {
        print_dry_run(&buy(qty))?;
        println!("\n(체결 후, 현재가에 체결됐을 때 예시)");
        return print_dry_run(&order_call(
            &req(Side::Sell, Some(est_tp)),
            us,
            (before.sellable + qty as f64).floor() as u64,
        ));
    }
    if !ask("실계좌로 시장가 매수 후 익절 지정가 매도까지 자동으로 보낼까요?")? {
        println!("취소했습니다. 주문을 보내지 않았습니다.");
        return Ok(());
    }

    let (no, qty) = match send(t, j, Action::Buy, symbol, format!("시장가 × {qty}주"), &buy(qty)).await {
        Ok(no) => (no, qty),
        Err(e) => {
            // 증권사가 시장가 증거금을 상한가로 잡으면 전액 수량이 거절된다. 거절은 주문이 안 들어간 것이
            // 확실하므로, 상한가로 계산한 수량으로 줄여 한 번만 더 물어본다
            let short_of_cash = e
                .downcast_ref::<Rejected>()
                .is_some_and(|x| ["증거금", "부족", "가능금액", "가능수량"].iter().any(|w| x.msg.contains(w)));
            let fewer = match (&limit, q.upper) {
                (Ok((cash, _)), Some(u)) if r.qty.is_none() && short_of_cash => all_in_qty(*cash, u, r.fee),
                _ => 0,
            };
            if fewer == 0 || fewer >= qty {
                return Err(e);
            }
            println!("\n{e:#}");
            println!("시장가 증거금을 상한가({}) 기준으로 잡으면 {fewer}주까지 살 수 있습니다.", money(q.upper, usd));
            if !ask(&format!("{fewer}주로 줄여 다시 보낼까요? (체결 후 익절 매도까지 자동)"))? {
                println!("취소했습니다. 접수된 주문은 없습니다.");
                return Ok(());
            }
            (send(t, j, Action::Buy, symbol, format!("시장가 × {fewer}주"), &buy(fewer)).await?, fewer)
        }
    };
    println!("\n매수 주문 접수됨: 주문번호 {no}");
    println!("체결을 기다립니다 (최대 {}초). 도중에 끄면 익절 매도가 나가지 않습니다.", wait.fill.as_secs());

    let filled = wait_filled(t, us, symbol, &no, qty, wait).await;
    // 잔고에 체결분이 반영될 때까지. 체결 조회가 안 됐으면 잔고가 늘었는지만 본다
    let need = before.sellable + f64::max(filled, 1.0);
    let (now, balance_err) = wait_balance(t, usd, symbol, before, need, wait).await;

    let manual = |p: &str| format!("kiwoom-order sell {} all -p {p}", r.symbol);
    let by_hand = format!(
        "체결을 `kiwoom-order status`로 확인한 뒤 직접 매도를 거세요: {}\n  (매도가 = 평균단가 +{:.2}%)",
        manual("<매도가>"),
        s.rate()
    );
    if now.sellable < need {
        if filled > 0.0 {
            bail!(
                "매수는 {}주 체결됐지만 잔고에서 확인하지 못해 익절 매도를 내지 않았습니다{}.\n  {by_hand}",
                fmt_qty(filled),
                balance_err.map_or(String::new(), |e| format!(" ({e:#})"))
            );
        }
        bail!(
            "체결이 확인되지 않아 익절 매도를 내지 않았습니다. 매수 주문이 남아 있을 수 있습니다.\n  \
             취소: kiwoom-order cancel {no}\n  {by_hand}"
        );
    }
    println!("체결 확인: 매도가능 {} → {}주", fmt_qty(before.sellable), fmt_qty(now.sellable));
    let bought = f64::max(filled, now.sellable - before.sellable);
    if bought < qty as f64 {
        println!(
            "\x1b[33m주의: {}주 중 {}주만 확인됐습니다. 나중에 체결되는 수량에는 익절 매도가 걸리지 않습니다 \
             (남은 매수 취소: kiwoom-order cancel {no})\x1b[0m",
            fmt_qty(qty as f64),
            fmt_qty(bought)
        );
    }
    let Some(avg) = now.avg else {
        bail!("매수는 체결됐지만 평균단가를 확인하지 못해 익절 매도를 내지 않았습니다.\n  {by_hand}");
    };

    let tp = take_profit_price(avg, s.rate(), kr);
    println!("  평균단가 {} → 매도가 {} ({})", unit(&fmt_price(avg, kr), usd), unit(&tp, usd), s.label());
    let n = now.sellable.floor() as u64;
    let sell = order_call(&req(Side::Sell, Some(tp.clone())), us, n);
    let summary = format!("지정가 {} × {n}주", unit(&tp, usd));
    let sell_no = send(t, j, Action::Sell, symbol, summary, &sell).await.map_err(|e| {
        e.context(format!("매수는 체결됐지만 익절 매도는 접수를 확인하지 못했습니다. 직접 매도: {}", manual(&tp)))
    })?;
    println!("익절 매도 접수됨: {}주 {} 지정가, 주문번호 {sell_no}", fmt_qty(n as f64), unit(&tp, usd));
    println!("오늘만 유효합니다. 오늘 안 팔리면 다음 거래일에 다시 내세요: {}", manual(&tp));
    Ok(())
}
