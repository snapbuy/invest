//! 매수·매도·취소: 인자 검증, 확인 화면, 전송
//!
//! TR: 국내 `/api/dostk/ordr` `kt10000` 매수 · `kt10001` 매도 · `kt10003` 취소,
//!     미국 `/api/us/ordr` `ust20000` 매수 · `ust20001` 매도 · `ust20003` 취소.
//!
//! 나눈 방식: order/args.rs 인자 검증, order/send.rs 요청 본문과 전송, order/screen.rs 확인 화면.
//! 여기에는 순서만 둔다: 조회 → 안전 확인 → 확인 화면 → `y` → 전송.

mod args;
mod screen;
mod send;

use anyhow::{anyhow, bail, Result};
use serde_json::Value;
use tossinvest_brokers::kiwoom::{is_kr_code, split_us, TokenManager};
use tossinvest_brokers::kiwoom_rest::quote;
use tossinvest_core::order_safety::{confirm, Action, Journal};

use self::{
    screen::{how, print_cancel, print_order, Shown},
    send::us_cancel_call,
};
use crate::api::{
    holding_rows, kr_cash, kr_code, kr_holdings, kr_open, num, rows, text, us_cash, us_holdings, us_open,
};

pub use self::{
    args::{check_exchange, check_symbol, parse, parse_cancel, CancelReq, Qty, Req, Side},
    send::{kr_cancel_call, order_call, print_dry_run, send},
};

/// 매도가능수량. 신용 보유분은 현금 매도 주문으로 팔 수 없어 뺀다. 보유하지 않으면 0, 목록을 읽지 못하면 에러
fn sellable(holdings: &Value, us: bool, symbol: &str) -> Result<f64> {
    let col = if us { "sell_alowq" } else { "trde_able_qty" };
    Ok(holding_rows(holdings, us)?
        .iter()
        .filter(|r| if us { text(r, "stk_cd") == symbol } else { kr_code(text(r, "stk_cd")) == symbol })
        .filter(|r| us || matches!(text(r, "crd_tp"), "" | "00"))
        .filter_map(|r| num(&r[col]))
        .sum())
}

fn buying_power(v: &Value, us: bool) -> Option<f64> {
    if !us {
        return num(&v["ord_alow_amt"]);
    }
    let usd = v["result_list"].as_array()?.iter().find(|r| text(r, "crnc_code") == "USD")?;
    num(&usd["fc_ord_alowa"])
}

pub async fn order(t: &TokenManager, j: &Journal, r: &Req) -> Result<()> {
    order_with(t, j, r, confirm).await
}

/// `ask`는 확인을 받는 방법. 실제 명령은 항상 터미널 [`confirm`]이고 테스트만 바꾼다
pub async fn order_with(t: &TokenManager, j: &Journal, r: &Req, ask: impl Fn(&str) -> Result<bool>) -> Result<()> {
    let q = quote(t, &r.symbol).await?;
    let us = q.us.as_ref().map(|(x, s)| (x.as_str(), s.as_str()));
    let usd = us.is_some();
    let symbol = us.map_or(r.symbol.as_str(), |(_, s)| s);
    let action = r.side.action();
    if !r.dry_run {
        j.check(None, symbol, &[action])?;
    }

    let available = match (r.side, usd) {
        (Side::Buy, false) => kr_cash(t).await.map(|v| buying_power(&v, false)),
        (Side::Buy, true) => us_cash(t).await.map(|v| buying_power(&v, true)),
        (Side::Sell, false) => kr_holdings(t).await.and_then(|v| sellable(&v, false, symbol).map(Some)),
        (Side::Sell, true) => us_holdings(t).await.and_then(|v| sellable(&v, true, symbol).map(Some)),
    };
    let qty = match r.qty {
        Qty::Shares(n) => n,
        Qty::All => {
            let held = available.as_ref().map_err(|e| anyhow!("매도가능수량 조회 실패: {e:#}"))?.unwrap_or(0.0);
            if held < 1.0 {
                bail!("{} {symbol}: 매도가능수량이 없습니다", q.name);
            }
            held as u64
        }
    };
    let available = available.ok().flatten();
    let how = how(r, usd);
    let shown =
        Shown { symbol, name: &q.name, us_exchange: us.map(|(x, _)| x), how: &how, qty, last: q.last, available };
    print_order(r, &shown);

    let call = order_call(r, us, qty);
    if r.dry_run {
        return print_dry_run(&call);
    }
    if !ask(&format!("실계좌로 {} 주문을 전송할까요?", r.side.ko()))? {
        println!("취소했습니다. 주문을 보내지 않았습니다.");
        return Ok(());
    }
    let no = send(t, j, action, symbol, format!("{how} × {qty}주"), &call).await?;
    println!("\n주문 접수됨: 주문번호 {no}");
    println!("미체결·잔고는 `kiwoom-order status`, 취소는 `kiwoom-order cancel {no}`");
    Ok(())
}

pub fn same_no(a: &str, b: &str) -> bool {
    a.trim_start_matches('0') == b.trim_start_matches('0')
}

/// 미체결 목록에서 주문번호(와 종목)가 맞고 잔량이 남은 줄
fn find_open<'a>(v: &'a Value, us: bool, r: &CancelReq) -> Vec<&'a Value> {
    let (list, left) = if us { ("result_list", "ord_remnq") } else { ("oso", "oso_qty") };
    let want = r.symbol.as_deref().map(|s| split_us(s).map_or(s, |(_, sym)| sym));
    v[list]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|o| same_no(text(o, "ord_no"), &r.ord_no) && num(&o[left]) != Some(0.0))
        .filter(|o| want.is_none_or(|w| kr_code(text(o, "stk_cd")) == w))
        .collect()
}

pub async fn cancel(t: &TokenManager, j: &Journal, r: &CancelReq) -> Result<()> {
    cancel_with(t, j, r, confirm).await
}

pub async fn cancel_with(
    t: &TokenManager,
    j: &Journal,
    r: &CancelReq,
    ask: impl Fn(&str) -> Result<bool>,
) -> Result<()> {
    // 종목을 적었으면 그 시장만 조회
    let kr_wanted = r.symbol.as_deref().map(is_kr_code);
    let empty = || Ok(Value::Null);
    // 목록이 없는 응답은 '주문 없음'이 아니라 조회 실패로 본다
    let listed = |r: Result<Value>, list: &str| -> Result<Value> {
        let v = r?;
        rows(&v, list)?;
        Ok(v)
    };
    let kr = if kr_wanted != Some(false) { listed(kr_open(t).await, "oso") } else { empty() };
    let us = if kr_wanted != Some(true) { listed(us_open(t).await, "result_list") } else { empty() };
    let kr_hits = kr.as_ref().map(|v| find_open(v, false, r)).unwrap_or_default();
    let us_hits = us.as_ref().map(|v| find_open(v, true, r)).unwrap_or_default();

    let (o, is_us) = match (&kr_hits[..], &us_hits[..]) {
        ([o], []) => (*o, false),
        ([], [o]) => (*o, true),
        ([], []) => {
            let failed: Vec<String> = [("국내", &kr), ("미국", &us)]
                .iter()
                .filter_map(|(m, r)| r.as_ref().err().map(|e| format!("{m} 미체결 조회 실패: {e:#}")))
                .collect();
            bail!("미체결 주문에서 {}번을 찾지 못했습니다. {}", r.ord_no, failed.join(" / "));
        }
        _ => bail!("{}번 미체결 주문이 여러 건입니다. 종목을 붙여 주세요: cancel {} <종목>", r.ord_no, r.ord_no),
    };
    let call = if is_us {
        let sym = r.symbol.as_deref().filter(|s| s.contains(':')).unwrap_or(text(o, "stk_cd"));
        let (x, _) = quote(t, sym).await?.us.ok_or_else(|| anyhow!("거래소를 찾지 못했습니다: {sym}"))?;
        us_cancel_call(o, &x)
    } else {
        kr_cancel_call(o)
    };

    print_cancel(o, is_us);
    if r.dry_run {
        return print_dry_run(&call);
    }
    if !ask("이 주문을 취소할까요?")? {
        println!("그대로 두었습니다.");
        return Ok(());
    }
    let summary = format!("주문 {}", text(o, "ord_no"));
    let no = send(t, j, Action::Cancel, kr_code(text(o, "stk_cd")), summary, &call).await?;
    println!("\n취소 요청 접수됨 (새 주문번호 {no}). `kiwoom-order status`로 확인하세요.");
    Ok(())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{args::tests::v, *};

    #[test]
    fn sellable_only_counts_that_symbol_and_cash_shares() {
        let h = json!({"acnt_evlt_remn_indv_tot": [
            {"stk_cd": "A000660", "trde_able_qty": "000000000000099", "crd_tp": "00"},
            {"stk_cd": "A005930", "trde_able_qty": "000000000000003", "crd_tp": "00"},
            {"stk_cd": "A005930", "trde_able_qty": "000000000000008", "crd_tp": "03"}
        ]});
        assert_eq!(sellable(&h, false, "005930").unwrap(), 3.0);
        assert_eq!(sellable(&h, false, "035720").unwrap(), 0.0);
        assert!(sellable(&json!({}), false, "005930").is_err(), "0주로 보면 안 됨");
        assert_eq!(sellable(&json!({"tot_evlt_amt": "000"}), false, "005930").unwrap(), 0.0);
    }

    #[test]
    fn cancel_finds_the_right_order() {
        let kr = json!({"oso": [
            {"ord_no": "0000069", "stk_cd": "005930", "oso_qty": "2", "stex_tp": "2", "sor_yn": "N"},
            {"ord_no": "0000070", "stk_cd": "005930", "oso_qty": "0"}
        ]});
        let r = |s: &str| parse_cancel(&v(s)).unwrap();
        assert_eq!(find_open(&kr, false, &r("69")).len(), 1);
        assert_eq!(find_open(&kr, false, &r("0000069 005930")).len(), 1);
        assert!(find_open(&kr, false, &r("69 000660")).is_empty(), "종목이 다르면 취소하지 않음");
        assert!(find_open(&kr, false, &r("70")).is_empty(), "잔량 없음");
        assert_eq!(
            kr_cancel_call(&kr["oso"][0]).body,
            json!({"dmst_stex_tp": "NXT", "orig_ord_no": "0000069", "stk_cd": "005930", "cncl_qty": "0"})
        );
    }
}
