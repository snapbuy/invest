//! 배당 내역 조회: 야후 파이낸스
//!
//!   내역·월별 종가: GET https://query1.finance.yahoo.com/v8/finance/chart/{심볼}?interval=1mo&events=div
//!   일정·배당성향:   quoteSummary의 calendarEvents, summaryDetail (`float`과 같은 쿠키·crumb 필요)

use anyhow::{anyhow, Result};
use serde_json::Value;
use tossinvest_core::date::{civil, days_from_civil, market_offset, ymd};
use tossinvest_core::dividend::{Dividends, Payment, Schedule};
use tossinvest_core::http::{get_public, is_not_found, Provider, Retry};
use tossinvest_core::symbol::is_kr;

use super::float::Session;
use super::yahoo::yahoo_symbols;

const CHART: &str = "https://query1.finance.yahoo.com/v8/finance/chart";
/// 올해 말고 받아 올 햇수
const YEARS: i64 = 11;

/// 야후 차트 응답 → 배당 내역과 연도별 마지막 종가. 없는 종목이면 None
fn parse_chart(v: &Value, kr: bool, now: i64) -> Option<Dividends> {
    let r = &v["chart"]["result"][0];
    let local = |t: i64| ymd(t + market_offset(kr, t));
    let currency = r["meta"]["currency"].as_str()?.to_string();
    let mut payments: Vec<Payment> = r["events"]["dividends"]
        .as_object()
        .into_iter()
        .flat_map(|m| m.values())
        .filter_map(|p| Some(Payment { date: local(p["date"].as_i64()?), amount: p["amount"].as_f64()? }))
        .filter(|p| p.amount > 0.0)
        .collect();
    payments.sort_by(|a, b| a.date.cmp(&b.date));
    let mut closes: Vec<(i32, f64)> = Vec::new();
    let prices = r["indicators"]["quote"][0]["close"].as_array();
    for (t, close) in r["timestamp"].as_array().into_iter().flatten().zip(prices.into_iter().flatten()) {
        let (Some(t), Some(close)) = (t.as_i64(), close.as_f64()) else { continue };
        let Some(year) = local(t).get(..4).and_then(|y| y.parse().ok()) else { continue };
        match closes.last_mut() {
            Some(last) if last.0 == year => last.1 = close,
            _ => closes.push((year, close)),
        }
    }
    let price = r["meta"]["regularMarketPrice"].as_f64().filter(|p| *p > 0.0);
    Some(Dividends { currency, price, today: local(now), payments, closes, schedule: None })
}

/// 야후 quoteSummary 응답 → 일정과 배당성향. 날짜는 UTC 0시로 온다
fn parse_schedule(v: &Value) -> Schedule {
    let r = &v["quoteSummary"]["result"][0];
    let date = |k: &str| r["calendarEvents"][k]["raw"].as_i64().map(ymd);
    Schedule {
        ex_date: date("exDividendDate"),
        pay_date: date("dividendDate"),
        payout_ratio: r["summaryDetail"]["payoutRatio"]["raw"].as_f64().filter(|p| *p > 0.0),
    }
}

/// 한 종목의 배당. 일정은 못 받으면 비워 둔다
pub async fn fetch_dividends(
    http: &reqwest::Client,
    session: Option<&Session>,
    code: &str,
    kosdaq: bool,
) -> Result<Dividends> {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
    fetch_at(http, CHART, session, code, kosdaq, now).await
}

async fn fetch_at(
    http: &reqwest::Client,
    base: &str,
    session: Option<&Session>,
    code: &str,
    kosdaq: bool,
    now: i64,
) -> Result<Dividends> {
    // 그해 첫 달이 빠지지 않게 하루 앞에서 시작하면 앞 해가 섞이므로 현지 1월 1일에 맞춘다
    let from = days_from_civil(civil(now.div_euclid(86_400)).0 - YEARS, 1, 1) * 86_400;
    let from = (from - market_offset(is_kr(code), from)).to_string();
    let until = now.to_string();
    for sym in yahoo_symbols(code, kosdaq) {
        let query = [("interval", "1mo"), ("events", "div"), ("period1", &from), ("period2", &until)];
        let v = match get_public(http, Provider::Yahoo, &format!("{base}/{sym}"), &query, Retry::READ).await {
            Ok(v) => v,
            Err(e) if is_not_found(&e) => continue,
            Err(e) => return Err(e),
        };
        let Some(mut d) = parse_chart(&v, is_kr(code), now) else { continue };
        if let Some(s) = session {
            if let Ok(v) = s.summary(http, &sym, "calendarEvents,summaryDetail").await {
                d.schedule = Some(parse_schedule(&v));
            }
        }
        return Ok(d);
    }
    Err(anyhow!("야후에 없는 종목코드"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mock_http::{MockServer, Reply};
    use serde_json::json;

    // 2026-12-27 12:00 UTC
    const NOW: i64 = 1_798_372_800;

    fn chart() -> Value {
        json!({"chart": {"result": [{
            "meta": {"currency": "KRW", "regularMarketPrice": 183700.0},
            // 2025-12-01, 2026-01-01, 2026-12-01 (모두 0시 KST), 값이 없는 달 하나
            "timestamp": [1764514800, 1767193200, 1796050800, 1796050801],
            "indicators": {"quote": [{"close": [119900.0, 160000.0, 183700.0, null]}]},
            "events": {"dividends": {
                "1790640000": {"amount": 4601.0, "date": 1790640000},
                "1766966400": {"amount": 566.0, "date": 1766966400}}}
        }], "error": null}})
    }

    #[test]
    fn chart_gives_payments_and_year_end_closes() {
        let d = parse_chart(&chart(), true, NOW).unwrap();
        assert_eq!(d.today, "2026-12-27");
        let dates: Vec<_> = d.payments.iter().map(|p| (p.date.as_str(), p.amount)).collect();
        assert_eq!(dates, [("2025-12-29", 566.0), ("2026-09-29", 4601.0)]);
        assert_eq!(d.closes, [(2025, 119900.0), (2026, 183700.0)]);
        assert!(parse_chart(&json!({"chart": {"result": null}}), true, NOW).is_none());
    }

    #[test]
    fn schedule_skips_empty_values() {
        let v = json!({"quoteSummary": {"result": [{
            "calendarEvents": {"exDividendDate": {"raw": 1804723200, "fmt": "2027-03-11"}, "dividendDate": {}},
            "summaryDetail": {"payoutRatio": {"raw": 0.0}}}]}});
        let s = parse_schedule(&v);
        assert_eq!(s, Schedule { ex_date: Some("2027-03-11".into()), pay_date: None, payout_ratio: None });
    }

    #[tokio::test]
    async fn other_exchange_is_tried_and_missing_code_is_an_error() {
        let m = MockServer::start().await;
        let missing = || Reply::json(404, json!({"chart": {"result": null}}));
        m.on("GET /247540.KS", [missing()]);
        m.on("GET /247540.KQ", [Reply::json(200, chart())]);
        m.on("GET /ZZZZ", [missing()]);
        let http = reqwest::Client::new();
        let d = fetch_at(&http, &m.base, None, "247540", false, NOW).await.unwrap();
        assert_eq!(d.payments.len(), 2);
        assert!(m.requests("GET /247540.KQ")[0].query.contains("events=div"));
        assert!(fetch_at(&http, &m.base, None, "ZZZZ", false, NOW).await.is_err());
    }
}
