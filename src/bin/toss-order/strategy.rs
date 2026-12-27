//! 매매 전략 명령 (signal / strategy / backtest)
//!
//! 신호 계산은 crates/analytics/src/strategy.rs에 있다. 여기서는 일봉을 받아 신호를 보여 주고,
//! 신호가 있으면 기존 주문 흐름(place / place_oto)에 넘긴다. 확인 화면과 `y` 입력은 그대로 거친다.
//! 반복 실행·확인 생략 옵션은 두지 않는다 (하루 한 번 사람이 실행하는 용도).
//!
//! 나눈 방식: strategy/args.rs 인자 해석, strategy/report.rs 결과 문자열. 여기에는 조회 → 신호 → 주문 흐름만 둔다.

mod args;
mod report;

use anyhow::{anyhow, bail, Context, Result};
use serde_json::Value;
use tossinvest_analytics::strategy::{
    backtest_bol_hold, backtest_ma_cross, bol_band, ma_cross, MaCross, Signal, DEFAULT_BACKTEST_DAYS,
};
use tossinvest_core::symbol::{is_kr, normalize_code};
use tossinvest_tui::bollinger::Band;

use self::{
    args::{bol_buy_args, build_strategy_buy, Kind, MAX_DAYS},
    report::{backtest_report, bol_report, signal_report},
};
use crate::{
    api::{client_order_id, Api},
    candles::signal_candles,
    cli::Args,
    cond::{place_oto, resolve_oto},
    order::{build_order, held_quantity, order_line, place},
    price::{floor_price, fmt_price},
};

pub use self::args::{fee_rate, strategy_args, Strat};

/// 마지막 끝난 봉 기준 이동평균 교차 신호 계산 + 출력
async fn compute_signal(api: &mut Api, a: &Args, fast: usize, slow: usize) -> Result<(String, MaCross)> {
    let symbol = normalize_code(&a.positional[0]);
    let cs = signal_candles(api, &symbol, slow + 2, a.include_today).await?;
    let closes: Vec<f64> = cs.iter().map(|c| c.c).collect();
    let m = ma_cross(&closes, fast, slow)
        .ok_or_else(|| anyhow!("{symbol}: 일봉이 {}개뿐이라 {slow}일 이동평균 교차를 계산할 수 없습니다", cs.len()))?;
    println!("{}", signal_report(&symbol, fast, slow, &m, cs.last().expect("ma_cross가 봉을 확인함")));
    if !a.include_today {
        println!("  (오늘 봉은 장중에 바뀌므로 빼고 계산했습니다. 포함하려면 --include-today)");
    }
    Ok((symbol, m))
}

/// 볼린저 하단을 호가 단위로 내린 지정가
fn bol_limit(b: &Band, kr: bool) -> Result<String> {
    let p = floor_price(b.lower, kr);
    if p <= 0.0 {
        bail!("밴드 하단({:.4})이 호가 단위보다 작아 지정가를 낼 수 없습니다", b.lower);
    }
    Ok(fmt_price(p, kr))
}

/// 마지막 끝난 봉까지의 밴드 하단으로 지정가 매수가 계산 + 출력. (종목, 지정가)
async fn compute_bol(api: &mut Api, a: &Args, period: usize, k: f64) -> Result<(String, String)> {
    let symbol = normalize_code(&a.positional[0]);
    let cs = signal_candles(api, &symbol, period, a.include_today).await?;
    let closes: Vec<f64> = cs.iter().map(|c| c.c).collect();
    if closes.len() < period {
        bail!("{symbol}: 일봉이 {}개뿐이라 {period}일 볼린저 밴드를 계산할 수 없습니다", cs.len());
    }
    let b = bol_band(&closes, period, k)
        .ok_or_else(|| anyhow!("{symbol}: {period}일 {k}σ 밴드의 하단이 0 이하라 매수가로 쓸 수 없습니다"))?;
    let limit = bol_limit(&b, is_kr(&symbol))?;
    println!("{}", bol_report(&symbol, period, k, &b, &limit, cs.last().expect("위에서 개수를 확인함")));
    if !a.include_today {
        println!("  (오늘 봉은 장중에 바뀌므로 빼고 계산했습니다. 포함하려면 --include-today)");
    }
    Ok((symbol, limit))
}

pub async fn signal(api: &mut Api, s: &Strat) -> Result<()> {
    let a = &s.args;
    if a.positional.len() > 1 {
        bail!("signal은 종목 하나만 받습니다: {:?}", &a.positional[1..]);
    }
    match s.kind {
        Kind::MaCross { fast, slow } => compute_signal(api, a, fast, slow).await.map(|_| ()),
        Kind::Bol { period, k } => compute_bol(api, a, period, k).await.map(|_| ()),
    }
}

pub async fn strategy(api: &mut Api, s: &Strat) -> Result<()> {
    match s.kind {
        Kind::MaCross { fast, slow } => strategy_ma_cross(api, &s.args, fast, slow).await,
        Kind::Bol { period, k } => strategy_bol(api, &s.args, period, k).await,
    }
}

/// 미체결 주문 목록에서 해당 종목의 매수 주문
fn open_buys<'a>(orders: &'a Value, symbol: &str) -> Result<Vec<&'a Value>> {
    let list = orders["orders"].as_array().ok_or_else(|| anyhow!("미체결 주문 응답 형식이 예상과 다릅니다"))?;
    Ok(list
        .iter()
        .filter(|o| o["side"] == "BUY" && o["symbol"].as_str().map(normalize_code).as_deref() == Some(symbol))
        .collect())
}

/// 미보유면 밴드 하단 가격에 지정가 매수, 보유 중이면 그대로 홀딩. 매도 주문은 내지 않는다
async fn strategy_bol(api: &mut Api, a: &Args, period: usize, k: f64) -> Result<()> {
    let (symbol, limit) = compute_bol(api, a, period, k).await?;
    let account = api.account(a.account).await?;
    let held = api
        .get("/api/v1/holdings", &[("symbol", &symbol)], Some(account))
        .await
        .context("보유수량을 조회하지 못해 중단합니다 (중복 매수를 막기 위해)")?;
    let held = held_quantity(&held, &symbol).unwrap_or_else(|| "0".into());
    if held.replace(',', "").parse::<f64>().unwrap_or(0.0) > 0.0 {
        println!("\n이미 {held}주 보유 중이라 홀딩합니다 (추가 매수·매도 없음).");
        return Ok(());
    }
    // 하루에 두 번 실행해도 매수 주문이 겹치지 않게 한다
    let open = api
        .get("/api/v1/orders", &[("status", "OPEN"), ("symbol", &symbol), ("limit", "100")], Some(account))
        .await
        .context("미체결 주문을 조회하지 못해 중단합니다 (중복 매수를 막기 위해)")?;
    let open = open_buys(&open, &symbol)?;
    if !open.is_empty() {
        println!("\n이미 걸려 있는 매수 주문이 있어 새로 주문하지 않습니다.");
        for o in open {
            println!("  {}", order_line(o));
        }
        println!("  새 하단 가격으로 바꾸려면 `toss-order cancel <주문ID>` 후 다시 실행하세요.");
        return Ok(());
    }
    println!("\n밴드 하단 지정가 매수입니다. 당일 안에 체결되지 않으면 다음 거래일에 다시 실행하세요.");
    let buy = Args { account: Some(account), ..bol_buy_args(a, &limit)? };
    let (body, summary) = build_order("BUY", &buy, &client_order_id())?;
    place(api, "BUY", &buy, body, summary).await
}

/// 신호를 보고, 매수 신호면 미보유일 때만 매수, 매도 신호면 보유분 전량 시장가 매도
async fn strategy_ma_cross(api: &mut Api, a: &Args, fast: usize, slow: usize) -> Result<()> {
    let (symbol, m) = compute_signal(api, a, fast, slow).await?;
    if m.signal == Signal::Hold {
        println!("\n신호가 없어 주문하지 않습니다.");
        return Ok(());
    }
    let account = api.account(a.account).await?;
    let held = api
        .get("/api/v1/holdings", &[("symbol", &symbol)], Some(account))
        .await
        .context("보유수량을 조회하지 못해 중단합니다 (중복 매수·없는 주식 매도를 막기 위해)")?;
    let held = held_quantity(&held, &symbol).unwrap_or_else(|| "0".into());
    let held_n: f64 = held.replace(',', "").parse().unwrap_or(0.0);

    if m.signal == Signal::Buy {
        if held_n > 0.0 {
            println!("\n이미 {held}주 보유 중이라 매수하지 않습니다.");
            return Ok(());
        }
        println!("\n매수 신호에 따른 주문입니다.");
        return if a.take_profit.is_some() {
            let (body, summary) = resolve_oto(api, a, &client_order_id()).await?;
            place_oto(api, a, body, summary).await
        } else {
            let (body, summary) = build_strategy_buy(a)?;
            place(api, "BUY", a, body, summary).await
        };
    }

    if held_n <= 0.0 {
        println!("\n보유하지 않아 매도할 주식이 없습니다.");
        return Ok(());
    }
    println!("\n매도 신호에 따른 주문입니다 (보유수량 전부 시장가).");
    let sell = Args {
        positional: vec![symbol],
        amount: Some("all".into()),
        account: Some(account),
        dry_run: a.dry_run,
        ..Default::default()
    };
    let (body, summary) = build_order("SELL", &sell, &client_order_id())?;
    place(api, "SELL", &sell, body, summary).await
}

pub async fn backtest(api: &mut Api, s: &Strat) -> Result<()> {
    let a = &s.args;
    if a.positional.len() > 1 {
        bail!("backtest는 종목 하나만 받습니다: {:?}", &a.positional[1..]);
    }
    let symbol = normalize_code(&a.positional[0]);
    let fee = fee_rate(a)?;
    let days = a.days.unwrap_or(DEFAULT_BACKTEST_DAYS);
    if days > MAX_DAYS {
        bail!("--days는 {MAX_DAYS} 이하");
    }
    let min = match s.kind {
        Kind::MaCross { slow, .. } => slow + 2,
        Kind::Bol { period, .. } => period + 1,
    };
    if days < min {
        bail!("이 기간 설정에서 --days는 {min} 이상이어야 합니다");
    }
    let cs = signal_candles(api, &symbol, days, a.include_today).await?;
    let bt = match s.kind {
        Kind::MaCross { fast, slow } => backtest_ma_cross(&cs, fast, slow, fee),
        Kind::Bol { period, k } => backtest_bol_hold(&cs, period, k, fee),
    }
    .ok_or_else(|| anyhow!("{symbol}: 일봉이 {}개뿐이라 백테스트할 수 없습니다 ({min}개 이상 필요)", cs.len()))?;
    println!("{}", backtest_report(&symbol, s.kind, fee, cs.len(), &bt));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{report::tests::candle, *};
    use crate::cli::tests::args;

    #[test]
    fn bol_buy_is_a_limit_order_at_the_lower_band() {
        let s = |x: &str| strategy_args(&args(x)).unwrap();
        assert!(s("bol 30 005930 10").check_buy().is_ok());
        // 수량이 없거나, 전략이 정하는 가격·홀딩과 어긋나는 옵션은 거부
        for bad in
            ["bol aapl", "bol aapl 0.5", "bol aapl 3 -p 190", "bol aapl --amount 100", "bol aapl 3 --take-profit 5%"]
        {
            assert!(s(bad).check_buy().is_err(), "{bad}");
        }
        let b = Band { upper: 80_000.0, mid: 75_000.0, lower: 71_290.0 };
        let limit = bol_limit(&b, true).unwrap();
        let (body, _) = build_order("BUY", &bol_buy_args(&s("bol 005930 10").args, &limit).unwrap(), "cid").unwrap();
        assert_eq!(
            (body["orderType"].as_str(), body["price"].as_str(), body["quantity"].as_str()),
            (Some("LIMIT"), Some("71200"), Some("10"))
        );
        assert!(bol_limit(&Band { lower: 0.4, ..b }, true).is_err());
        let r = bol_report("005930", 30, 2.0, &b, &limit, &candle("2026-12-22T00:00:00+09:00", 80_000.0));
        assert!(r.contains("기준 2026-12-22 종가 80000") && r.contains("71200") && r.contains("-11.0%"), "{r}");
    }

    #[test]
    fn open_buys_only_match_same_symbol_buy_orders() {
        let v = serde_json::json!({"orders": [
            {"symbol": "AAPL", "side": "SELL"}, {"symbol": "NVDA", "side": "BUY"}, {"symbol": "AAPL", "side": "BUY"}
        ]});
        assert_eq!(open_buys(&v, "AAPL").unwrap().len(), 1);
        assert!(open_buys(&v, "TSLA").unwrap().is_empty());
        assert!(open_buys(&serde_json::json!({}), "AAPL").is_err()); // 모르는 응답이면 주문하지 않는다
    }
}
