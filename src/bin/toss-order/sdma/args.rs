//! sdma 인자 해석과 매수 방법(수량·금액) 정하기 (네트워크 없음)

use anyhow::{anyhow, bail, Result};
use serde_json::{json, Value};
use tossinvest_analytics::sigma::{all_in_qty, SDMA_BUFFER_PCT};
use tossinvest_core::symbol::{is_kr, normalize_code};

use super::account::Before;
use crate::{
    api::client_order_id,
    cli::{decimal, expire_date, is_all, today_kst, Args, USAGE},
    price::fmt_price,
    sigma::{fee_pct, parse_tp, TpSpec},
};

/// 검증을 마친 sdma 입력
#[derive(Debug)]
pub struct SdmaReq {
    pub symbol: String,
    pub kr: bool,
    pub currency: &'static str,
    /// σ 배수
    pub k: f64,
    /// 왕복 비용 %
    pub fee: f64,
    /// 매도 조건주문 만료일
    pub expire: String,
    /// 수량 (없거나 all이면 None)
    pub want: Option<String>,
    /// 금액 (없거나 all이면 None)
    pub amount: Option<String>,
    pub high_value: bool,
}

pub fn parse(a: &Args) -> Result<SdmaReq> {
    let symbol = normalize_code(a.positional.first().ok_or_else(|| anyhow!("종목이 필요합니다\n\n{USAGE}"))?);
    if a.positional.len() > 2 {
        bail!("인자가 너무 많습니다: {:?} (sdma <종목> [수량|all] [--amount 금액])", &a.positional[2..]);
    }
    if a.price.is_some() || a.tif.is_some() || a.market || a.base.is_some() {
        bail!("sdma는 시장가 매수 전용이라 -p·--tif·--market·--base를 받지 않습니다 (지정가는 `sd`)");
    }
    let k = match a.take_profit.as_deref().map(parse_tp).transpose()? {
        None => 1.0,
        Some(TpSpec::Sigma(k)) => k,
        Some(TpSpec::Pct(_)) => bail!("sdma의 --take-profit은 σ 배수만 받습니다 (예: 1.5sigma)"),
    };
    let kr = is_kr(&symbol);
    let want = a.positional.get(1).filter(|s| !is_all(s)).map(|q| decimal(q, "수량")).transpose()?;
    let amount = a.amount.as_deref().filter(|s| !is_all(s)).map(|m| decimal(m, "금액")).transpose()?;
    if want.is_some() && a.amount.is_some() {
        bail!("수량과 --amount는 함께 쓸 수 없습니다");
    }
    if kr && (a.amount.is_some() || want.as_deref().is_some_and(|q| q.contains('.'))) {
        bail!("국내 주식은 소수점·금액 주문이 안 됩니다 (정수 수량만)");
    }
    let currency = if kr { "KRW" } else { "USD" };
    let fee = fee_pct(a.fee.as_deref(), kr)?;
    let expire = expire_date(a.expire.as_deref(), today_kst())?;
    Ok(SdmaReq { symbol, kr, currency, k, fee, expire, want, amount, high_value: a.high_value })
}

/// 매수 방법
pub enum BuyAs {
    /// 정수 수량
    Qty(String),
    /// 금액 (미국 소수점), 확인 화면 설명
    Amount(String, String),
}

/// 매수 방법: 국내는 정수 수량, 미국은 정수 수량 또는 금액(소수점 주식)
pub fn buy_as(r: &SdmaReq, before: &Before) -> Result<BuyAs> {
    let (symbol, kr, currency, fee) = (&r.symbol, r.kr, r.currency, r.fee);
    let last = before.last;
    Ok(match (&r.want, &r.amount) {
        (Some(q), _) if !q.contains('.') => BuyAs::Qty(q.clone()),
        // 미국 소수점 수량: 토스는 소수점 매수를 금액 주문으로만 받으므로 현재가로 금액을 환산
        (Some(q), _) => BuyAs::Amount(floor_cents(q.parse::<f64>()? * last), format!("약 {q}주어치")),
        (None, Some(m)) => BuyAs::Amount(m.clone(), String::new()),
        (None, None) => {
            let cash =
                before.cash().ok_or_else(|| anyhow!("매수가능 금액을 조회하지 못했습니다. 수량을 지정하세요"))?;
            if kr {
                let q = all_in_qty(cash, last, fee);
                if q == 0 {
                    bail!(
                        "매수가능 {} {currency}로는 {symbol}을(를) 1주도 살 수 없습니다 (현재가 {})",
                        before.cash.as_deref().unwrap_or("-"),
                        fmt_price(last, kr)
                    );
                }
                BuyAs::Qty(q.to_string())
            } else {
                let m = floor_cents(all_in_amount(cash, fee));
                if m.parse::<f64>().unwrap_or(0.0) < 1.0 {
                    bail!("매수가능 금액이 부족합니다 ({} USD)", before.cash.as_deref().unwrap_or("-"));
                }
                BuyAs::Amount(m, "매수가능 금액 전부, 소수점 주식".to_string())
            }
        }
    })
}

/// 매수 요청 본문, 화면용 설명, 예상금액
pub fn buy_body(r: &SdmaReq, order: &BuyAs, last: f64) -> (Value, String, f64) {
    let symbol = &r.symbol;
    let mut buy = json!({ "clientOrderId": client_order_id(), "symbol": symbol, "side": "BUY", "orderType": "MARKET" });
    let (what, est) = match order {
        BuyAs::Qty(q) => {
            buy["quantity"] = json!(q);
            let note = if r.want.is_none() {
                format!(" (매수가능 금액 전부, 여유 {SDMA_BUFFER_PCT}%+비용 남김)")
            } else {
                String::new()
            };
            (format!("시장가 {q}주{note}"), last * q.parse::<f64>().unwrap_or(0.0))
        }
        BuyAs::Amount(m, note) => {
            buy["orderAmount"] = json!(m);
            let note = if note.is_empty() { String::new() } else { format!(" ({note})") };
            (format!("시장가 ${m}어치{note}"), m.parse().unwrap_or(0.0))
        }
    };
    if r.high_value {
        buy["confirmHighValueOrder"] = json!(true);
    }
    (buy, what, est)
}

/// 미국 전액 매수 금액: 매수가능 금액에서 매수 쪽 비용(왕복 비용의 절반)을 남긴다
fn all_in_amount(cash: f64, fee_pct: f64) -> f64 {
    cash / (1.0 + fee_pct / 2.0 / 100.0)
}

/// 달러 금액을 센트 단위로 내림한 문자열 ("123.45", "100")
fn floor_cents(x: f64) -> String {
    let c = (x * 100.0 + 1e-6).floor() as i64;
    if c % 100 == 0 {
        format!("{}", c / 100)
    } else {
        format!("{}.{:02}", c / 100, c % 100)
    }
}

/// 보유수량 → (정수 부분, 소수 부분) 문자열. 없는 쪽은 None. 소수는 6자리에서 내림
pub fn split_qty(held: f64) -> (Option<String>, Option<String>) {
    let whole = held.floor();
    let frac = ((held - whole) * 1e6 + 1e-6).floor() / 1e6;
    let w = (whole >= 1.0).then(|| format!("{whole}"));
    let f = (frac > 0.0).then(|| {
        let s = format!("{frac:.6}");
        s.trim_end_matches('0').to_string()
    });
    (w, f)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_in_quantity_leaves_buffer() {
        // 1,000,000원 / (70,000 × 1.0123) = 14.11 → 14주
        assert_eq!(all_in_qty(1_000_000.0, 70_000.0, 0.23), 14);
        assert_eq!(all_in_qty(70_000.0, 70_000.0, 0.23), 0); // 딱 1주 값이면 여유가 없어 0
        assert_eq!(all_in_qty(0.0, 100.0, 0.2), 0);
        assert_eq!(all_in_qty(1000.0, 0.0, 0.2), 0);
    }

    #[test]
    fn fractional_helpers() {
        assert_eq!(floor_cents(123.456), "123.45");
        assert_eq!(floor_cents(100.0), "100");
        assert_eq!(floor_cents(0.999), "0.99");
        assert_eq!(floor_cents(10.1), "10.10");
        assert!((all_in_amount(1000.0, 0.2) - 1000.0 / 1.001).abs() < 1e-9);
        assert_eq!(split_qty(3.25), (Some("3".into()), Some("0.25".into())));
        assert_eq!(split_qty(5.0), (Some("5".into()), None));
        assert_eq!(split_qty(0.123456789), (None, Some("0.123456".into())));
        assert_eq!(split_qty(0.0), (None, None));
    }
}
