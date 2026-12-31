//! 국내 종목의 투자자별 순매수: 토스 REST GET /api/v1/stocks/{symbol}/investor-trading
//!
//! 장중에는 외국인과 기관 합계만 잠정치로 오고, 개인·기관 구분·외국인 보유율은 저녁에 채워진다.
//! 토스 키가 없을 때와 시장 전체는 [`crate::public::flow`]가 맡는다.

use anyhow::Result;
use serde_json::Value;
use tossinvest_core::flow::FlowDay;
use tossinvest_core::value::num;

use crate::toss::api_get_token;

/// 한 번에 받을 수 있는 최대 일수
pub const MAX_DAYS: usize = 100;

const DETAIL: [(&str, &str); 7] = [
    ("pensionFund", "연기금"),
    ("financialInvestment", "금융투자"),
    ("trust", "투신"),
    ("privateEquityFund", "사모"),
    ("insurance", "보험"),
    ("bank", "은행"),
    ("otherFinancialInstitution", "기타금융"),
];

/// 응답 `result.records` → 날짜별 순매수 (최신이 먼저). 날짜나 외국인·기관 값이 없는 줄은 건너뜀
pub(crate) fn parse_days(result: &Value) -> Vec<FlowDay> {
    let net = |v: &Value| num(&v["netBuyVolume"]);
    let mut days: Vec<FlowDay> = result["records"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|r| {
            let individual = net(&r["individual"]);
            let breakdown = &r["institution"]["breakdown"];
            Some(FlowDay {
                date: r["date"].as_str()?.to_string(),
                foreigner: net(&r["foreigner"])?,
                institution: net(&r["institution"])?,
                individual,
                foreign_rate: num(&r["foreignerHolding"]["holdingRate"]),
                detail: DETAIL.iter().filter_map(|(key, name)| Some((*name, net(&breakdown[*key])?))).collect(),
                interim: individual.is_none(),
            })
        })
        .collect();
    days.sort_by(|a, b| b.date.cmp(&a.date));
    days
}

/// 최근 `count`거래일 (최신이 먼저, 최대 [`MAX_DAYS`])
pub async fn fetch_days(http: &reqwest::Client, token: &str, symbol: &str, count: usize) -> Result<Vec<FlowDay>> {
    let count = count.clamp(1, MAX_DAYS).to_string();
    let path = format!("/api/v1/stocks/{symbol}/investor-trading");
    Ok(parse_days(&api_get_token(http, token, &path, &[("count", &count)]).await?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn intraday_record_is_interim_and_the_rest_is_final() {
        let net = |v: &str| json!({"buyVolume": "1", "sellVolume": "1", "netBuyVolume": v});
        let mut institution = net("-113200");
        institution["breakdown"] = Value::Null;
        let mut done = net("300");
        done["breakdown"] = json!({"insurance": net("-100"), "pensionFund": net("400"), "bank": null});
        let v = json!({"nextUntil": null, "records": [
            {"date": "2026-07-16", "individual": net("-500"), "foreigner": net("200"), "institution": done,
             "foreignerHolding": {"holdingQuantity": "3012456789", "limitQuantity": "5919637922", "holdingRate": "0.5089"}},
            {"date": "2026-07-17", "individual": null, "foreigner": net("119900"), "institution": institution,
             "otherCorporation": null, "foreignerHolding": null, "cfd": null},
            {"date": "2026-07-15", "foreigner": null}
        ]});
        let d = parse_days(&v);
        assert_eq!(d.len(), 2);
        assert_eq!((d[0].date.as_str(), d[0].foreigner, d[0].institution), ("2026-07-17", 119900.0, -113200.0));
        assert!(d[0].interim && d[0].individual.is_none() && d[0].detail.is_empty() && d[0].foreign_rate.is_none());
        assert_eq!((d[1].interim, d[1].individual, d[1].foreign_rate), (false, Some(-500.0), Some(0.5089)));
        assert_eq!(d[1].detail, [("연기금", 400.0), ("보험", -100.0)]);
        assert!(parse_days(&Value::Null).is_empty());
    }
}
