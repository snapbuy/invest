//! 국고채 만기별 지표금리: 네이버 증권 (레피니티브 기준). 휴장일에는 마지막 거래일의 값이 온다
//!
//!   GET https://api.stock.naver.com/marketindex/bond/nation/KOR

use anyhow::{bail, Result};
use serde_json::Value;
use tossinvest_core::bond::TreasuryYield;
use tossinvest_core::http::{get_public, Provider, Retry};
use tossinvest_core::value::num;

const URL: &str = "https://api.stock.naver.com/marketindex/bond/nation/KOR";

/// `KR10YT=RR` → 10
fn tenor(code: &str) -> Option<u32> {
    code.strip_prefix("KR")?.strip_suffix("YT=RR")?.parse().ok()
}

/// 만기가 짧은 순
pub fn parse(v: &Value) -> Vec<TreasuryYield> {
    let one = |b: &Value| {
        Some(TreasuryYield {
            tenor: tenor(b["reutersCode"].as_str()?)?,
            yld: num(&b["closePrice"])?,
            change: num(&b["fluctuations"]),
            time: b["localTradedAt"].as_str().unwrap_or("").into(),
        })
    };
    let mut out: Vec<TreasuryYield> = v.as_array().into_iter().flatten().filter_map(one).collect();
    out.sort_by_key(|p| p.tenor);
    out
}

pub async fn fetch_treasury_yields(http: &reqwest::Client) -> Result<Vec<TreasuryYield>> {
    let out = parse(&get_public(http, Provider::Naver, URL, &[], Retry::READ).await?);
    if out.len() < 2 {
        bail!("네이버에서 국고채 금리를 받지 못했습니다");
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_and_sorts_tenors() {
        let got = parse(&json!([
            {"reutersCode": "KR10YT=RR", "closePrice": "3.6650", "fluctuations": "-0.0160",
             "localTradedAt": "2026-12-31T18:41:36+09:00"},
            {"reutersCode": "KR2YT=RR", "closePrice": "3.6130"},
            {"reutersCode": "KR3YT=RR", "closePrice": null},
            {"reutersCode": "KRCD91D", "closePrice": "2.9"},
        ]));
        assert_eq!(got.iter().map(|p| (p.tenor, p.yld)).collect::<Vec<_>>(), [(2, 3.613), (10, 3.665)]);
        assert_eq!((got[1].change, got[0].change), (Some(-0.016), None));
        assert!(parse(&json!({"error": "x"})).is_empty());
    }
}
