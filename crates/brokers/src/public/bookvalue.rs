//! 주당 순이익·순자산 묶음 조회와 지난 결산의 ROE·PBR (`sc`)
//!
//!   국내 지금: GET https://polling.finance.naver.com/api/realtime?query=SERVICE_ITEM:{코드,...} (`industry`와 공용)
//!   국내 결산: GET https://m.stock.naver.com/api/stock/{코드}/finance/annual
//!   미국 지금: GET https://query1.finance.yahoo.com/v7/finance/quote?symbols=... (`float`과 같은 쿠키·crumb 필요)
//!   미국 결산: 야후 fundamentals-timeseries (`yahoo`)

use std::collections::HashMap;

use anyhow::{Context, Result};
use serde_json::Value;
use tossinvest_core::finance::{PastValue, PerShare};
use tossinvest_core::http::is_unauthorized;
use tossinvest_core::symbol::is_kr;

use super::float::Session;
use super::industry::kr_quotes;
use super::naver::{get_json, parse_points};
use super::yahoo::{class_ratio, fetch_series, parse_items, series_types};

const INCOME: &str = "DilutedNIAvailtoComStockholders";
const EQUITY: &str = "CommonStockEquity";
const PBR: &str = "PbRatio";

/// 같은 시장 종목들(100개까지)의 EPS·BPS. 자료가 없는 종목은 빠진다
pub async fn fetch(http: &reqwest::Client, codes: &[String]) -> Result<HashMap<String, PerShare>> {
    if codes.first().is_none_or(|c| is_kr(c)) {
        return Ok(parse_kr(&kr_quotes(http, &codes.join(",")).await?));
    }
    match fetch_us(http, codes).await {
        // 야후가 새로 받은 쿠키를 가끔 거절한다 → 한 번만 새로 받아 본다
        Err(e) if is_unauthorized(&e) => fetch_us(http, codes).await,
        r => r,
    }
}

async fn fetch_us(http: &reqwest::Client, codes: &[String]) -> Result<HashMap<String, PerShare>> {
    let symbols = codes.iter().map(|c| c.replace('.', "-")).collect::<Vec<_>>().join(",");
    let query = [("symbols", symbols.as_str()), ("fields", "epsTrailingTwelveMonths,bookValue,financialCurrency")];
    let v = Session::open(http).await?.get(http, "/v7/finance/quote", &query).await?;
    Ok(parse_us(&v, codes))
}

fn parse_kr(v: &Value) -> HashMap<String, PerShare> {
    let list = v["result"]["areas"][0]["datas"].as_array();
    list.into_iter()
        .flatten()
        .filter_map(|d| {
            Some((d["cd"].as_str()?.to_string(), PerShare { eps: d["eps"].as_f64()?, bps: d["bps"].as_f64()? }))
        })
        .collect()
}

fn parse_us(v: &Value, codes: &[String]) -> HashMap<String, PerShare> {
    let list = v["quoteResponse"]["result"].as_array();
    list.into_iter()
        .flatten()
        .filter_map(|q| {
            // 순자산은 재무제표 통화라 달러가 아니면 주가와 견줄 수 없다
            if q["financialCurrency"].as_str() != Some("USD") {
                return None;
            }
            let symbol = q["symbol"].as_str()?;
            let code = codes.iter().find(|c| c.replace('.', "-") == symbol)?;
            let (eps, bps) = (q["epsTrailingTwelveMonths"].as_f64()?, q["bookValue"].as_f64()?);
            Some((code.clone(), PerShare { eps, bps: bps / class_ratio(code) }))
        })
        .collect()
}

/// 지난 결산들의 ROE·PBR (오래된 순, 3~4년). ROE는 지금 값과 같이 순이익 ÷ 기말 순자산
pub async fn fetch_past(http: &reqwest::Client, code: &str) -> Result<Vec<PastValue>> {
    if is_kr(code) {
        let v = get_json(http, &format!("https://m.stock.naver.com/api/stock/{code}/finance/annual")).await?;
        return Ok(past_kr(&v));
    }
    let types = series_types(&["annual"], [INCOME, EQUITY, PBR].into_iter());
    fetch_series(http, code, false, &types, past_us).await.context("지난 결산 자료를 받지 못함")
}

fn past_kr(v: &Value) -> Vec<PastValue> {
    let [eps, bps, pbr] = ["EPS", "BPS", "PBR"].map(|t| parse_points(v, t));
    bps.iter()
        .filter(|b| !b.estimate && b.value > 0.0)
        .filter_map(|b| {
            let at =
                |list: &[tossinvest_core::finance::Point]| list.iter().find(|p| p.month == b.month).map(|p| p.value);
            Some(PastValue { month: b.month.clone(), roe: at(&eps)? / b.value * 100.0, pbr: at(&pbr)? })
        })
        .collect()
}

fn past_us(v: &Value) -> Option<Vec<PastValue>> {
    let items = parse_items(v, EQUITY)?;
    let past = items.annual.iter().filter_map(|p| {
        let equity = p.get(EQUITY).filter(|e| *e > 0.0)?;
        Some(PastValue { month: p.label.clone(), roe: p.get(INCOME)? / equity * 100.0, pbr: p.get(PBR)? })
    });
    Some(past.collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reads_per_share_values() {
        let v = json!({"result": {"areas": [{"datas": [
            {"cd": "005930", "eps": 31809, "bps": 92902.55}, {"cd": "000001", "eps": null, "bps": 10.0},
        ]}]}});
        let m = parse_kr(&v);
        assert_eq!((m.len(), m["005930"]), (1, PerShare { eps: 31809.0, bps: 92902.55 }));
        let q = |s: &str, bps: f64, cur: &str| json!({"symbol": s, "epsTrailingTwelveMonths": 10.0, "bookValue": bps, "financialCurrency": cur});
        let v = json!({"quoteResponse": {"result": [q("NVDA", 9.0, "USD"), q("BRK-B", 450000.0, "USD"), q("TSM", 5.2, "TWD")]}});
        let m = parse_us(&v, &["NVDA".into(), "BRK.B".into(), "TSM".into()]);
        assert_eq!((m.len(), m["BRK.B"].bps, m["NVDA"].bps), (2, 300.0, 9.0));
    }

    #[test]
    fn past_years_leave_out_estimates() {
        let row = |t: &str, a: &str, b: &str| json!({"title": t, "columns": {"202412": {"value": a}, "202612": {"value": b}}});
        let v = json!({"financeInfo": {
            "trTitleList": [{"key": "202412", "isConsensus": "N"}, {"key": "202612", "isConsensus": "Y"}],
            "rowList": [row("EPS", "4,950", "45,093"), row("BPS", "57,981", "106,778"), row("PBR", "0.92", "1.65")],
        }});
        let p = past_kr(&v);
        assert_eq!((p.len(), p[0].month.as_str(), p[0].pbr), (1, "2024-12", 0.92));
        assert!((p[0].roe - 8.537).abs() < 0.001);
    }

    #[test]
    fn past_us_years() {
        let s = |t: &str, x: f64| json!({"meta": {"type": [t]}, t: [{"asOfDate": "2026-01-31", "reportedValue": {"raw": x}}]});
        let v = json!({"timeseries": {"result": [
            s("annualDilutedNIAvailtoComStockholders", 120.0), s("annualCommonStockEquity", 157.3), s("annualPbRatio", 29.4),
        ]}});
        let p = past_us(&v).unwrap();
        assert_eq!((p[0].month.as_str(), p[0].pbr), ("2026-01", 29.4));
        assert!((p[0].roe - 76.29).abs() < 0.01);
    }
}
