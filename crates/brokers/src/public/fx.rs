//! 원/달러 환율 일별 종가: 네이버 증권 (하나은행 고시, 한국 날짜)
//!
//!   GET https://api.stock.naver.com/marketindex/exchange/FX_USDKRW/prices?page=1&pageSize=60 (최신이 먼저)

use anyhow::{anyhow, Result};
use futures_util::{StreamExt, TryStreamExt};
use serde_json::Value;
use tossinvest_core::candle::Candle;
use tossinvest_core::http::{get_public, Provider, Retry};
use tossinvest_core::value::num;

const URL: &str = "https://api.stock.naver.com/marketindex/exchange/FX_USDKRW/prices";
/// 한 번에 받을 수 있는 최대 일수
const PAGE: usize = 60;
const CONCURRENCY: usize = 4;

/// 응답 한 쪽 → 봉 (응답 순서 그대로). 종가뿐이라 시가·고가·저가도 종가로 채운다
pub fn parse_page(v: &Value) -> Vec<Candle> {
    let day = |d: &Value| {
        let c = num(&d["closePrice"]).filter(|c| *c > 0.0)?;
        Some(Candle { ts: d["localTradedAt"].as_str()?.to_string(), o: c, h: c, l: c, c, v: 0.0 })
    };
    v.as_array().into_iter().flatten().filter_map(day).collect()
}

/// 최근 `days`일(고시가 있는 날 기준) 이상 (오래된 날이 먼저)
pub async fn fetch_daily(http: &reqwest::Client, days: usize) -> Result<Vec<Candle>> {
    let size = PAGE.to_string();
    let page = |n: usize| {
        let size = &size;
        async move {
            let n = n.to_string();
            let query = [("page", n.as_str()), ("pageSize", size.as_str())];
            get_public(http, Provider::Naver, URL, &query, Retry::READ).await.map(|v| parse_page(&v))
        }
    };
    let pages: Vec<Vec<Candle>> =
        futures_util::stream::iter((1..=days.div_ceil(PAGE)).map(page)).buffered(CONCURRENCY).try_collect().await?;
    let mut cs = pages.concat();
    if cs.is_empty() {
        return Err(anyhow!("네이버에 원/달러 일별 환율이 없음"));
    }
    cs.reverse();
    Ok(cs)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_page() {
        let cs = parse_page(&json!([
            {"localTradedAt": "2026-12-28", "closePrice": "1,341.40", "fluctuations": "1.40"},
            {"localTradedAt": "2026-12-25", "closePrice": null},
            {"localTradedAt": "2026-12-24", "closePrice": "1,340.00"},
        ]));
        assert_eq!(
            cs.iter().map(|c| (c.ts.as_str(), c.c)).collect::<Vec<_>>(),
            [("2026-12-28", 1341.4), ("2026-12-24", 1340.0)]
        );
        assert!(parse_page(&json!({"error": "x"})).is_empty());
    }
}
