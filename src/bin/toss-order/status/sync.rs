//! REST로 미체결 주문·보유종목·매수가능 금액을 받아 [`Board`]에 채우기 (조회만)

use anyhow::Result;
use serde_json::Value;
use tossinvest_core::value::num;
use tossinvest_tui::book_box::now_hms;

use super::board::{is_terminal_status, Board};
use crate::api::Api;

pub async fn sync_orders(api: &mut Api, b: &mut Board) -> Result<()> {
    let mut q = vec![("status", "OPEN"), ("limit", "100")];
    let sym = b.symbol.clone();
    if let Some(s) = &sym {
        q.push(("symbol", s));
    }
    let r = api.get("/api/v1/orders", &q, Some(b.account)).await?;
    b.open_unread = !r["orders"].is_array();
    if b.open_unread {
        return Ok(()); // 앞서 받은 주문은 남겨 두고 화면에 읽지 못했다고 표시한다
    }
    b.open = r["orders"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|o| Some((o["orderId"].as_str()?.to_string(), o.clone())))
        .filter(|(_, o)| !is_terminal_status(o["status"].as_str().unwrap_or_default()))
        .collect();
    b.more_open = r["hasNext"].as_bool() == Some(true);
    Ok(())
}

pub async fn sync_balance(api: &mut Api, b: &mut Board) -> Result<()> {
    let acct = Some(b.account);
    b.holdings = api.get("/api/v1/holdings", &[], acct).await?;
    let cash = |v: Result<Value>| v.ok().and_then(|v| num(&v["cashBuyingPower"]).map(|_| v["cashBuyingPower"].clone()));
    let to_s = |v: Value| v.as_str().map(String::from).or_else(|| v.as_f64().map(|x| x.to_string()));
    b.cash_krw = cash(api.get("/api/v1/buying-power", &[("currency", "KRW")], acct).await).and_then(to_s);
    b.cash_usd = cash(api.get("/api/v1/buying-power", &[("currency", "USD")], acct).await).and_then(to_s);
    b.synced_at = now_hms();
    Ok(())
}

pub async fn sync_all(api: &mut Api, b: &mut Board) {
    let r1 = sync_orders(api, b).await;
    let r2 = sync_balance(api, b).await;
    if let Err(e) = r1.and(r2) {
        b.notice = format!("REST 조회 실패: {e:#}");
    }
}
