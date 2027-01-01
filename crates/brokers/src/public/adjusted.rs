//! 배당과 분할을 반영한 수정 종가 일봉, 배당을 되돌리지 않은 일봉과 배당: 야후 파이낸스
//!
//!   GET https://query1.finance.yahoo.com/v8/finance/chart/{심볼}?interval=1d&period1=…&period2=…

use anyhow::{anyhow, Result};
use serde_json::Value;
use tossinvest_core::candle::Candle;
use tossinvest_core::date::ymd;
use tossinvest_core::dividend::{Payment, Prices};
use tossinvest_core::http::{get_public, Provider, Retry};

const CHART: &str = "https://query1.finance.yahoo.com/v8/finance/chart";
/// 정규장이 끝나고 종가가 굳을 때까지(초). 야후는 15~20분 늦고, 국내 마감을 15:30이 아닌 15:00으로 준다
const SETTLE: i64 = 3600;

/// 야후 차트 응답의 끝난 봉을 오래된 순으로. 날짜는 거래소 현지 기준 YYYY-MM-DD,
/// `prices`는 몇 번째 칸인지를 받아 그날 봉의 (시가, 종가)를 준다
fn bars(v: &Value, now: i64, prices: impl Fn(&Value, usize) -> Option<(f64, f64)>) -> Vec<Candle> {
    let r = &v["chart"]["result"][0];
    let offset = r["meta"]["gmtoffset"].as_i64().unwrap_or(0);
    let session = &r["meta"]["currentTradingPeriod"]["regular"];
    // 장중이면 그날 봉은 아직 끝나지 않았다
    let running = session["start"]
        .as_i64()
        .zip(session["end"].as_i64())
        .filter(|(start, end)| (*start..end + SETTLE).contains(&now))
        .map(|(start, _)| ymd(start + offset));
    let mut out: Vec<Candle> = Vec::new();
    for (i, t) in r["timestamp"].as_array().into_iter().flatten().enumerate() {
        let (Some(t), Some((o, c))) = (t.as_i64(), prices(&r["indicators"], i)) else { continue };
        if o <= 0.0 || c <= 0.0 {
            continue;
        }
        let ts = ymd(t + offset);
        if running.as_deref() == Some(ts.as_str()) {
            continue;
        }
        // 마지막 날이 두 번 오기도 한다
        if out.last().is_some_and(|l| l.ts == ts) {
            out.pop();
        }
        out.push(Candle { ts, o, h: o.max(c), l: o.min(c), c, v: 0.0 });
    }
    out
}

/// 모든 값이 수정 종가인 봉
fn parse(v: &Value, now: i64) -> Vec<Candle> {
    bars(v, now, |x, i| x["adjclose"][0]["adjclose"][i].as_f64().map(|c| (c, c)))
}

/// 배당을 되돌리지 않은 시가·종가와 배당. 고가와 저가는 시가와 종가 중 큰 값과 작은 값이다
fn parse_unadjusted(v: &Value, now: i64) -> Prices {
    let r = &v["chart"]["result"][0];
    let offset = r["meta"]["gmtoffset"].as_i64().unwrap_or(0);
    let candles = bars(v, now, |x, i| {
        let q = &x["quote"][0];
        q["open"][i].as_f64().zip(q["close"][i].as_f64())
    });
    let paid = r["events"]["dividends"].as_object().into_iter().flat_map(|m| m.values());
    let mut payments: Vec<Payment> = paid
        .filter_map(|d| Some((d["date"].as_i64()?, d["amount"].as_f64().filter(|a| *a > 0.0)?)))
        .map(|(t, amount)| Payment { date: ymd(t + offset), amount })
        .collect();
    payments.sort_by(|a, b| a.date.cmp(&b.date));
    Prices { candles, payments }
}

/// 최근 `days`일(달력 기준)의 야후 일봉 응답과 받은 시각
async fn fetch_chart(http: &reqwest::Client, symbol: &str, days: i64) -> Result<(Value, i64)> {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
    let (from, to) = ((now - days * 86_400).to_string(), now.to_string());
    let query = [("interval", "1d"), ("events", "div"), ("period1", from.as_str()), ("period2", to.as_str())];
    Ok((get_public(http, Provider::Yahoo, &format!("{CHART}/{symbol}"), &query, Retry::READ).await?, now))
}

/// 최근 `days`일(달력 기준)의 수정 종가. `symbol`은 야후 심볼(국내는 `069500.KS`)
pub async fn fetch_daily(http: &reqwest::Client, symbol: &str, days: i64) -> Result<Vec<Candle>> {
    let (v, now) = fetch_chart(http, symbol, days).await?;
    let cs = parse(&v, now);
    if cs.is_empty() {
        return Err(anyhow!("야후에 {symbol} 일봉이 없음"));
    }
    Ok(cs)
}

/// 최근 `days`일(달력 기준)의 배당을 되돌리지 않은 시가·종가와 배당
pub async fn fetch_unadjusted(http: &reqwest::Client, symbol: &str, days: i64) -> Result<Prices> {
    let (v, now) = fetch_chart(http, symbol, days).await?;
    let p = parse_unadjusted(&v, now);
    if p.candles.is_empty() {
        return Err(anyhow!("야후에 {symbol} 일봉이 없음"));
    }
    Ok(p)
}

/// 첫 심볼에서 받지 못하면 다음 심볼로. 모두 실패하면 첫 오류
pub async fn fetch_first(http: &reqwest::Client, symbols: &[String], span: i64) -> Result<Vec<Candle>> {
    let mut first = None;
    for s in symbols {
        match fetch_daily(http, s, span).await {
            Ok(cs) => return Ok(cs),
            Err(e) => first = first.or(Some(e)),
        }
    }
    Err(first.unwrap_or_else(|| anyhow!("조회할 심볼이 없음")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// 2026-12-24, 28, 29일 봉. 정규장은 29일 09:00~15:00 KST
    fn chart(timestamps: Value, closes: Value) -> Value {
        json!({"chart": {"result": [{
            "meta": {"gmtoffset": 32400,
                "currentTradingPeriod": {"regular": {"start": 1798502400, "end": 1798524000}}},
            "timestamp": timestamps,
            "indicators": {"quote": [{"close": [1.0, 1.0, 1.0]}], "adjclose": [{"adjclose": closes}]}
        }]}})
    }

    fn dates(cs: &[Candle]) -> Vec<(&str, f64)> {
        cs.iter().map(|c| (c.ts.as_str(), c.c)).collect()
    }

    #[test]
    fn running_day_is_left_out_until_the_close_settles() {
        let v = chart(json!([1798070400, 1798416000, 1798510000]), json!([10.0, 11.0, 12.0]));
        let old = [("2026-12-24", 10.0), ("2026-12-28", 11.0)];
        let all = [old[0], old[1], ("2026-12-29", 12.0)];
        assert_eq!(dates(&parse(&v, 1798510000)), old);
        assert_eq!(dates(&parse(&v, 1798524000 + 1800)), old); // 15:30 KST
        assert_eq!(dates(&parse(&v, 1798524000 + SETTLE)), all);
    }

    #[test]
    fn skips_empty_values_and_repeated_day() {
        let v = chart(json!([1798070400, 1798416000, 1798420000]), json!([null, 11.0, 12.0]));
        assert_eq!(dates(&parse(&v, 1798600000)), [("2026-12-28", 12.0)]);
        assert!(parse(&json!({"chart": {"result": null}}), 0).is_empty());
    }

    #[test]
    fn unadjusted_keeps_open_close_and_dividends() {
        let v = json!({"chart": {"result": [{
            "meta": {"gmtoffset": 32400},
            "timestamp": [1798070400, 1798416000, 1798502400],
            "indicators": {"quote": [{"open": [100.0, 0.0, 97.0], "close": [101.0, 100.0, 98.0]}],
                "adjclose": [{"adjclose": [98.0, 97.0, 98.0]}]},
            "events": {"dividends": {"1798502400": {"amount": 3.0, "date": 1798502400}}}
        }]}});
        let p = parse_unadjusted(&v, 1798600000);
        let rows: Vec<_> = p.candles.iter().map(|c| (c.ts.as_str(), c.o, c.c)).collect();
        // 시가가 0으로 온 날은 쓰지 않는다
        assert_eq!(rows, [("2026-12-24", 100.0, 101.0), ("2026-12-29", 97.0, 98.0)]);
        assert_eq!(p.payments, [Payment { date: "2026-12-29".into(), amount: 3.0 }]);
    }
}
