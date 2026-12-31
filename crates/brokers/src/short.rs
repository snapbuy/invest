//! 국내 종목의 일별 공매도 거래: 토스 REST GET /api/v1/stocks/{symbol}/short-selling
//!
//! 그날 확정치는 저녁에 나온다. 미국 종목은 400 `unsupported-market`이라 야후 잔고([`crate::public::float`])를 쓴다.

use anyhow::Result;
use serde_json::Value;
use tossinvest_core::short::ShortDay;
use tossinvest_core::value::num;

use crate::toss::api_get_token;

/// 한 번에 받을 수 있는 최대 일수
pub const MAX_DAYS: usize = 100;

/// 응답 `result.records` → 날짜별 공매도 (최신이 먼저). 날짜나 수량이 없는 줄은 건너뜀
pub(crate) fn parse_days(result: &Value) -> Vec<ShortDay> {
    let mut days: Vec<ShortDay> = result["records"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|r| {
            Some(ShortDay {
                date: r["date"].as_str()?.to_string(),
                volume: num(&r["shortSellingVolume"])?,
                amount: num(&r["shortSellingAmount"]),
                rate: num(&r["shortSellingVolumeRate"]),
            })
        })
        .collect();
    days.sort_by(|a, b| b.date.cmp(&a.date));
    days
}

/// 최근 `count`거래일의 공매도 (최신이 먼저, 최대 [`MAX_DAYS`])
pub async fn fetch_days(http: &reqwest::Client, token: &str, symbol: &str, count: usize) -> Result<Vec<ShortDay>> {
    let count = count.clamp(1, MAX_DAYS).to_string();
    let path = format!("/api/v1/stocks/{symbol}/short-selling");
    Ok(parse_days(&api_get_token(http, token, &path, &[("count", &count)]).await?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn records_from_the_api_document() {
        let v = json!({"nextUntil": "2026-07-14", "records": [
            {"date": "2026-07-15", "updatedAt": "2026-07-15T17:26:02+09:00", "shortSellingVolume": "423100",
             "shortSellingAmount": "33980000000", "shortSellingVolumeRate": null, "shortSellingAmountRate": null},
            {"date": "2026-07-16", "updatedAt": "2026-07-16T17:25:43+09:00", "shortSellingVolume": "512300",
             "shortSellingAmount": "41250000000", "shortSellingVolumeRate": "0.03215", "shortSellingAmountRate": "0.0318"},
            {"date": "2026-07-14"}
        ]});
        let d = parse_days(&v);
        assert_eq!(d.iter().map(|d| d.date.as_str()).collect::<Vec<_>>(), ["2026-07-16", "2026-07-15"]);
        assert_eq!((d[0].volume, d[0].amount, d[0].rate), (512300.0, Some(4.125e10), Some(0.03215)));
        assert_eq!(d[1].rate, None);
        assert!(parse_days(&Value::Null).is_empty());
    }
}
