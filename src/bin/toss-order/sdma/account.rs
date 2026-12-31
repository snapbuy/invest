//! 매수 전 시세·잔고 조회와, 매수 뒤 체결·보유 확인 (조회만)

use std::time::{Duration, Instant};

use anyhow::{anyhow, Context, Result};
use serde_json::Value;
use tossinvest_core::symbol::normalize_code;
use tossinvest_core::value::num;

use crate::{
    api::{rows, Api},
    cli::check_id,
    order::held_quantity,
};

/// 매수 전에 본 시세와 계좌
pub struct Before {
    /// 현재가
    pub last: f64,
    /// 매수가능 금액 (응답 그대로, 조회 실패면 None)
    pub cash: Option<String>,
    /// 보유수량
    pub held: f64,
}

impl Before {
    pub fn cash(&self) -> Option<f64> {
        self.cash.as_deref().and_then(|c| c.replace(',', "").parse::<f64>().ok())
    }
}

pub async fn before_buy(api: &mut Api, account: i64, symbol: &str, currency: &str) -> Result<Before> {
    let last = api
        .get("/api/v1/prices", &[("symbols", symbol)], None)
        .await
        .ok()
        .and_then(|v| num(&v[0]["lastPrice"]))
        .filter(|p| *p > 0.0)
        .ok_or_else(|| anyhow!("{symbol} 현재가를 받지 못했습니다"))?;
    let cash = api
        .get("/api/v1/buying-power", &[("currency", currency)], Some(account))
        .await
        .ok()
        .and_then(|v| v["cashBuyingPower"].as_str().map(String::from));
    let held: f64 = api
        .get("/api/v1/holdings", &[("symbol", symbol)], Some(account))
        .await
        .and_then(|v| held_quantity(&v, symbol))
        .and_then(|q| q.replace(',', "").parse().map_err(|_| anyhow!("수량이 숫자가 아닙니다: {q}")))
        // 체결 뒤 보유수량이 늘었는지로 확인하므로, 지금 수량을 모르면 주문하지 않는다
        .context("보유수량 조회 실패")?;
    Ok(Before { last, cash, held })
}

/// 주문 조회 응답 → (체결수량, 끝난 주문인지)
fn fill_state(o: &Value) -> (f64, bool) {
    let n = |v: &Value| v.as_str().and_then(|s| s.replace(',', "").parse::<f64>().ok()).unwrap_or(0.0);
    let filled = n(&o["execution"]["filledQuantity"]);
    let qty = n(&o["quantity"]);
    let status = o["status"].as_str().unwrap_or_default().to_uppercase();
    let done = (qty > 0.0 && filled >= qty)
        || ["CANCEL", "REJECT", "EXPIRE", "FAIL", "CLOSED"].iter().any(|w| status.contains(w))
        || (status.contains("FILLED") && !status.contains("PARTIAL"));
    (filled, done)
}

/// 주문이 끝날 때까지(체결·취소·거부) 최대 `wait` 동안 `gap` 간격으로 조회한다. 조회 실패는 넘어간다
pub async fn wait_done(api: &mut Api, account: i64, order_id: &str, wait: Duration, gap: Duration) {
    let Ok(id) = check_id(order_id) else { return };
    let path = format!("/api/v1/orders/{id}");
    let started = Instant::now();
    while started.elapsed() < wait {
        tokio::time::sleep(gap).await;
        if let Ok(o) = api.get(&path, &[], Some(account)).await {
            if fill_state(&o).1 {
                break;
            }
        }
    }
}

/// 지금 (보유수량, 평균단가)
pub async fn position(api: &mut Api, account: i64, symbol: &str) -> Result<(f64, Option<f64>)> {
    let h = api.get("/api/v1/holdings", &[("symbol", symbol)], Some(account)).await?;
    let item = rows(&h, "items")?
        .iter()
        .find(|i| i["symbol"].as_str().map(normalize_code).as_deref() == Some(symbol))
        .cloned()
        .unwrap_or(Value::Null);
    let held = num(&item["quantity"]).unwrap_or(0.0);
    let avg = num(&item["averagePurchasePrice"]).filter(|p| *p > 0.0);
    Ok((held, avg))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn fill_state_detects_done() {
        let o = |q: &str, f: &str, st: &str| json!({"quantity": q, "status": st, "execution": {"filledQuantity": f}});
        assert_eq!(fill_state(&o("10", "10", "OPEN")), (10.0, true));
        assert_eq!(fill_state(&o("10", "3", "PARTIALLY_FILLED")), (3.0, false));
        assert_eq!(fill_state(&o("10", "0", "OPEN")), (0.0, false));
        assert_eq!(fill_state(&o("10", "0", "REJECTED")), (0.0, true));
        assert_eq!(fill_state(&o("10", "0", "FILLED")), (0.0, true));
        assert_eq!(fill_state(&json!({})), (0.0, false));
    }
}
