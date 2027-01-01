//! 투자자별 순매수: 네이버 증권 (국내 종목과 시장 전체)
//!
//!   종목: GET https://m.stock.naver.com/api/stock/{코드}/trend?pageSize=…&bizdate=YYYYMMDD (주, 끝난 날만, bizdate 전날부터)
//!   시장: GET https://m.stock.naver.com/api/index/{KOSPI|KOSDAQ}/trend?bizdate=YYYYMMDD (억원, 하루씩, 장중에도 나옴)
//!   지수: GET https://m.stock.naver.com/api/index/{KOSPI|KOSDAQ}/price?pageSize=… (거래일과 종가)

use anyhow::{bail, Result};
use futures_util::{stream, StreamExt, TryStreamExt};
use serde_json::Value;
use tossinvest_core::flow::FlowDay;
use tossinvest_core::http::{get_public, Provider, Retry};
use tossinvest_core::value::num;

const BASE: &str = "https://m.stock.naver.com/api";
/// 한 번에 받을 수 있는 최대 일수. 넘기면 본문이 비어 온다
const PAGE: usize = 60;
const CONCURRENCY: usize = 6;

/// (날짜, 종가)
type Close = (String, f64);

/// "20261229" → "2026-12-29"
fn dashed(d: &str) -> Option<String> {
    Some(format!("{}-{}-{}", d.get(..4)?, d.get(4..6)?, d.get(6..8)?))
}

fn parse_stock(v: &Value) -> Vec<(FlowDay, Option<f64>)> {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(|r| {
            let rate = r["foreignerHoldRatio"].as_str().and_then(|s| num(&Value::from(s.trim_end_matches('%'))));
            let day = FlowDay {
                date: dashed(r["bizdate"].as_str()?)?,
                foreigner: num(&r["foreignerPureBuyQuant"])?,
                institution: num(&r["organPureBuyQuant"])?,
                individual: num(&r["individualPureBuyQuant"]),
                foreign_rate: rate.map(|r| r / 100.0),
                ..Default::default()
            };
            Some((day, num(&r["closePrice"])))
        })
        .collect()
}

/// 종목의 최근 `count`거래일 순매수(최신이 먼저)와 종가(오래된 것이 먼저)
pub async fn fetch_stock(http: &reqwest::Client, code: &str, count: usize) -> Result<(Vec<FlowDay>, Vec<Close>)> {
    stock_at(http, BASE, code, count).await
}

/// `next`("YYYYMMDD") 전 마지막 거래일의 순매수. 지난 날짜를 볼 때 쓴다
pub async fn fetch_stock_before(http: &reqwest::Client, code: &str, next: &str) -> Result<Option<FlowDay>> {
    let url = format!("{BASE}/stock/{code}/trend");
    let v = get_public(http, Provider::Naver, &url, &[("pageSize", "1"), ("bizdate", next)], Retry::READ).await?;
    Ok(parse_stock(&v).into_iter().next().map(|d| d.0))
}

async fn stock_at(http: &reqwest::Client, base: &str, code: &str, count: usize) -> Result<(Vec<FlowDay>, Vec<Close>)> {
    let url = format!("{base}/stock/{code}/trend");
    let (mut days, mut closes): (Vec<FlowDay>, Vec<Close>) = (Vec::new(), Vec::new());
    while days.len() < count {
        let want = (count - days.len()).min(PAGE);
        let size = want.to_string();
        let before = days.last().map(|d| d.date.replace('-', ""));
        let mut query = vec![("pageSize", size.as_str())];
        query.extend(before.as_deref().map(|b| ("bizdate", b)));
        let page = parse_stock(&get_public(http, Provider::Naver, &url, &query, Retry::READ).await?);
        let got = page.len();
        for (day, close) in page {
            // 같은 쪽이 되풀이돼도 끝없이 돌지 않게 더 오래된 날만 받는다
            if days.last().is_none_or(|last| day.date < last.date) {
                closes.extend(close.map(|c| (day.date.clone(), c)));
                days.push(day);
            }
        }
        if got < want || before == days.last().map(|d| d.date.replace('-', "")) {
            break;
        }
    }
    closes.reverse();
    Ok((days, closes))
}

/// 시장 하루. 아직 집계 전이면 모두 0으로 오므로 None
fn parse_market(v: &Value, today: &str) -> Option<FlowDay> {
    let date = dashed(v["bizdate"].as_str()?)?;
    let (foreigner, institution) = (num(&v["foreignValue"])?, num(&v["institutionalValue"])?);
    let individual = num(&v["personalValue"]);
    let empty = foreigner == 0.0 && institution == 0.0 && individual.unwrap_or(0.0) == 0.0;
    let interim = date == today;
    (!empty).then(|| FlowDay { date, foreigner, institution, individual, interim, ..Default::default() })
}

/// 시장(`KOSPI`, `KOSDAQ`)의 최근 `count`거래일 순매수(억원, 최신이 먼저)와 지수 종가(오래된 것이 먼저).
/// `today`는 한국 날짜 "2026-12-30"이고 그날 값은 잠정으로 표시한다
pub async fn fetch_market(
    http: &reqwest::Client,
    market: &str,
    count: usize,
    today: &str,
) -> Result<(Vec<FlowDay>, Vec<Close>)> {
    market_at(http, BASE, market, count, today).await
}

async fn market_at(
    http: &reqwest::Client,
    base: &str,
    market: &str,
    count: usize,
    today: &str,
) -> Result<(Vec<FlowDay>, Vec<Close>)> {
    let get = |path: &str| format!("{base}/index/{market}/{path}");
    let (price, trend) = (&get("price"), &get("trend"));
    let mut closes: Vec<Close> = Vec::new();
    for page in 1..=count.div_ceil(PAGE) {
        let query = [("pageSize", &*PAGE.to_string()), ("page", &*page.to_string())];
        let v = get_public(http, Provider::Naver, price, &query, Retry::READ).await?;
        let rows = v.as_array().into_iter().flatten();
        closes.extend(rows.filter_map(|r| Some((r["localTradedAt"].as_str()?.to_string(), num(&r["closePrice"])?))));
    }
    if closes.is_empty() {
        bail!("네이버에 지수 자료가 없음");
    }
    let days: Vec<Option<FlowDay>> = stream::iter(closes.iter().take(count).map(|(d, _)| d.replace('-', "")))
        .map(|d| async move {
            let v = get_public(http, Provider::Naver, trend, &[("bizdate", d.as_str())], Retry::READ).await?;
            anyhow::Ok(parse_market(&v, today))
        })
        .buffered(CONCURRENCY)
        .try_collect()
        .await?;
    closes.reverse();
    Ok((days.into_iter().flatten().collect(), closes))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mock_http::{MockServer, Reply};
    use serde_json::json;

    fn row(date: &str) -> Value {
        json!({"bizdate": date, "foreignerPureBuyQuant": "-2,039,941", "foreignerHoldRatio": "45.50%",
               "organPureBuyQuant": "+141,619", "individualPureBuyQuant": "+2,022,634", "closePrice": "180,400"})
    }

    #[tokio::test]
    async fn stock_pages_backwards_and_stops_on_a_repeat() {
        let m = MockServer::start().await;
        let first: Vec<Value> =
            (1..=60).rev().map(|i| row(&format!("2026{:02}{:02}", 10 + i / 29, 1 + i % 29))).collect();
        let last = first.last().unwrap()["bizdate"].as_str().unwrap().to_string();
        m.on("GET /stock/005930/trend", [Reply::json(200, json!(first)), Reply::json(200, json!(first))]);
        let (days, closes) = stock_at(&reqwest::Client::new(), &m.base, "005930", 100).await.unwrap();
        assert_eq!((days.len(), closes.len()), (60, 60));
        assert!(days[0].date > days[59].date && closes[0].0 == days[59].date);
        let d = &days[0];
        assert_eq!((d.foreigner, d.institution, d.individual), (-2039941.0, 141619.0, Some(2022634.0)));
        assert!((d.foreign_rate.unwrap() - 0.455).abs() < 1e-12 && closes[0].1 == 180400.0);
        let r = m.requests("GET /stock/005930/trend");
        assert_eq!(r.len(), 2);
        assert!(r[0].query.contains("pageSize=60") && !r[0].query.contains("bizdate"));
        assert!(r[1].query.contains("pageSize=40") && r[1].query.contains(&format!("bizdate={last}")));
    }

    #[test]
    fn market_day_without_trades_is_dropped() {
        let v = |p: &str, f: &str, i: &str| json!({"bizdate": "20261230", "personalValue": p, "foreignValue": f, "institutionalValue": i});
        let d = parse_market(&v("+10,403", "-3,220", "-7,301"), "2026-12-30").unwrap();
        assert_eq!((d.foreigner, d.institution, d.individual, d.interim), (-3220.0, -7301.0, Some(10403.0), true));
        assert!(!parse_market(&v("1", "2", "3"), "2026-12-31").unwrap().interim);
        assert!(parse_market(&v("0", "0", "0"), "2026-12-30").is_none());
    }
}
