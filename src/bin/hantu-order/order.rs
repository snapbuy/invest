//! 매수·매도·취소: 여기에는 순서만 둔다. 조회 → 안전 확인 → 확인 화면 → `y` → 전송
//!
//! 나눈 방식: order/args.rs 인자 검증, order/send.rs 요청 본문과 전송, order/screen.rs 확인 화면.

mod args;
mod screen;
mod send;

use anyhow::{anyhow, bail, ensure, Context, Result};
use serde_json::Value;
use tossinvest_brokers::kis::account::rows;
use tossinvest_core::order_safety::{confirm, Action, Journal};
use tossinvest_core::value::num;

use self::screen::{how, print_cancel, print_order, Shown};
use crate::{text, Broker};

pub use self::{
    args::{parse, parse_cancel, CancelReq, Qty, Req, Side},
    send::{cancel_call, order_call, print_dry_run, send},
};

/// 매도가능수량. 대출로 산 몫은 현금 매도로 팔 수 없어 뺀다. 보유하지 않으면 0, 읽지 못하면 오류
fn sellable(balance: &Value, symbol: &str) -> Result<f64> {
    rows(balance, "output1")?
        .iter()
        .filter(|r| text(r, "pdno") == symbol && num(&r["loan_amt"]).unwrap_or(0.0) == 0.0)
        .map(|r| num(&r["ord_psbl_qty"]).context("응답에 매도가능수량이 없습니다"))
        .sum()
}

pub async fn order(b: &mut Broker, j: &Journal, r: &Req) -> Result<()> {
    order_with(b, j, r, confirm).await
}

/// `ask`는 확인을 받는 방법. 실제 명령은 항상 터미널 [`confirm`]이고 테스트만 바꾼다
pub async fn order_with(b: &mut Broker, j: &Journal, r: &Req, ask: impl Fn(&str) -> Result<bool>) -> Result<()> {
    let (action, symbol) = (r.side.action(), r.symbol.as_str());
    if !r.dry_run {
        j.check(Some(b.account.id()), symbol, &[action])?;
    }
    let last = b.kis.stock_price(symbol).await?;
    let name = b.kis.stock_name(symbol).await;
    let available = match r.side {
        Side::Buy => b.kis.buying_power(&b.account, symbol, r.price.as_deref().unwrap_or(""), r.ord_dvsn()).await,
        Side::Sell => b.kis.balance(&b.account).await.and_then(|v| sellable(&v, symbol)),
    };
    let qty = match r.qty {
        Qty::Shares(n) => n,
        Qty::All => {
            let held = *available.as_ref().map_err(|e| anyhow!("매도가능수량 조회 실패: {e:#}"))?;
            ensure!(held >= 1.0, "{symbol}: 매도가능수량이 없습니다");
            held as u64
        }
    };
    let how = how(r);
    let name = name.ok();
    print_order(r, &Shown { name: name.as_deref(), how: &how, qty, last, available: available.ok() });

    let call = order_call(r, &b.account, qty);
    if r.dry_run {
        return print_dry_run(&call, &b.account);
    }
    if !ask(&format!("실계좌로 {} 주문을 전송할까요?", r.side.ko()))? {
        println!("취소했습니다. 주문을 보내지 않았습니다.");
        return Ok(());
    }
    let no = send(b, j, action, symbol, format!("{how} × {qty}주"), &call).await?;
    println!("\n주문 접수됨: 주문번호 {no}");
    println!("미체결·잔고는 `hantu-order status`, 취소는 `hantu-order cancel {no}`");
    Ok(())
}

pub fn same_no(a: &str, b: &str) -> bool {
    a.trim_start_matches('0') == b.trim_start_matches('0')
}

pub async fn cancel(b: &mut Broker, j: &Journal, r: &CancelReq) -> Result<()> {
    cancel_with(b, j, r, confirm).await
}

pub async fn cancel_with(b: &mut Broker, j: &Journal, r: &CancelReq, ask: impl Fn(&str) -> Result<bool>) -> Result<()> {
    let open = b.kis.open_orders(&b.account).await.context("미체결 조회 실패")?;
    let found: Vec<&Value> = rows(&open, "output")?
        .iter()
        .filter(|o| same_no(text(o, "odno"), &r.ord_no) && num(&o["psbl_qty"]) != Some(0.0))
        .collect();
    let o = match found[..] {
        [o] => o,
        [] => bail!("미체결 주문에서 {}번을 찾지 못했습니다. `hantu-order status`로 확인하세요", r.ord_no),
        _ => bail!("{}번 미체결 주문이 여러 건이라 고를 수 없습니다. 한국투자증권 앱에서 취소하세요", r.ord_no),
    };
    let call = cancel_call(o, &b.account);
    print_cancel(o);
    if r.dry_run {
        return print_dry_run(&call, &b.account);
    }
    if !ask("이 주문을 취소할까요?")? {
        println!("그대로 두었습니다.");
        return Ok(());
    }
    let summary = format!("주문 {}", text(o, "odno"));
    let no = send(b, j, Action::Cancel, text(o, "pdno"), summary, &call).await?;
    println!("\n취소 요청 접수됨 (새 주문번호 {no}). `hantu-order status`로 확인하세요.");
    Ok(())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn sellable_only_counts_that_symbol_and_cash_shares() {
        let h = json!({"output1": [
            {"pdno": "000660", "ord_psbl_qty": "99", "loan_amt": "0"},
            {"pdno": "005930", "ord_psbl_qty": "3", "loan_amt": "0"},
            {"pdno": "005930", "ord_psbl_qty": "8", "loan_amt": "500000"}
        ]});
        assert_eq!(sellable(&h, "005930").unwrap(), 3.0);
        assert_eq!(sellable(&h, "035720").unwrap(), 0.0);
        // 읽지 못한 것을 0주로 보면 안 된다
        assert!(sellable(&json!({}), "005930").is_err());
        assert!(sellable(&json!({"output1": [{"pdno": "005930"}]}), "005930").is_err());
    }
}
