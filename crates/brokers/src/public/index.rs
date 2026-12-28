//! 지수 일봉과 현재값: 네이버 증권
//!
//!   GET https://api.stock.naver.com/chart/{domestic|foreign}/index/{코드}/day?startDateTime=…&endDateTime=…
//!   GET https://polling.finance.naver.com/api/realtime/{domestic|worldstock}/index/{코드} (현재값, VIX만 15분 지연)

use anyhow::{anyhow, Result};
use serde_json::Value;
use tossinvest_core::candle::Candle;
use tossinvest_core::date::kst_ymd;
use tossinvest_core::http::{get_public, Provider, Retry};
use tossinvest_core::quotes::Quote;

use super::quotes::parse;

/// 네이버 주소에 들어가는 경로. 같은 지수도 일봉과 현재값의 경로가 다르다
#[derive(Clone, Copy, Debug)]
pub struct Index {
    daily: &'static str,
    now: &'static str,
}

pub const VIX: Index = Index { daily: "foreign/index/.VIX", now: "worldstock/index/.VIX" };
pub const KOSPI: Index = Index { daily: "domestic/index/KOSPI", now: "domestic/index/KOSPI" };
pub const NASDAQ: Index = Index { daily: "foreign/index/.IXIC", now: "worldstock/index/.IXIC" };

/// 일봉 응답 → 오래된 날이 먼저인 봉. 날짜는 현지 기준 YYYY-MM-DD
pub fn parse_daily(v: &Value) -> Vec<Candle> {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(|d| {
            let date = d["localDate"].as_str()?;
            let ts = format!("{}-{}-{}", date.get(..4)?, date.get(4..6)?, date.get(6..8)?);
            let f = |k: &str| d[k].as_f64();
            let c = f("closePrice").filter(|c| *c > 0.0)?;
            let or = |k: &str| f(k).unwrap_or(c);
            Some(Candle { ts, o: or("openPrice"), h: or("highPrice"), l: or("lowPrice"), c, v: 0.0 })
        })
        .collect()
}

/// 최근 `days`일(달력 기준) 일봉
pub async fn fetch_daily(http: &reqwest::Client, index: Index, days: i64) -> Result<Vec<Candle>> {
    let url = format!("https://api.stock.naver.com/chart/{}/day", index.daily);
    let (from, to) = (format!("{}0000", kst_ymd(days)), format!("{}2359", kst_ymd(0)));
    let query = [("startDateTime", from.as_str()), ("endDateTime", to.as_str())];
    let cs = parse_daily(&get_public(http, Provider::Naver, &url, &query, Retry::READ).await?);
    if cs.is_empty() {
        return Err(anyhow!("네이버에 지수 일봉이 없음"));
    }
    Ok(cs)
}

/// 현재값
pub async fn fetch_now(http: &reqwest::Client, index: Index) -> Result<Quote> {
    let url = format!("https://polling.finance.naver.com/api/realtime/{}", index.now);
    let v = get_public(http, Provider::Naver, &url, &[], Retry::READ).await?;
    parse(&v).ok_or_else(|| anyhow!("네이버 지수 응답에 가격이 없음"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_daily() {
        let cs = parse_daily(&json!([
            {"localDate": "20261223", "closePrice": 15.68, "openPrice": 17.26, "highPrice": 17.5, "lowPrice": 15.68},
            {"localDate": "20261224", "closePrice": null},
            {"localDate": "20261225", "closePrice": 14.82},
        ]));
        assert_eq!(cs.iter().map(|c| c.ts.as_str()).collect::<Vec<_>>(), ["2026-12-23", "2026-12-25"]);
        assert_eq!((cs[0].o, cs[0].h, cs[1].h), (17.26, 17.5, 14.82));
        // 없는 지수는 빈 배열
        assert!(parse_daily(&json!([])).is_empty());
    }
}
