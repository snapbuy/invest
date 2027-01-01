//! 종목의 업종 이름: 네이버 증권의 업종 분류
//!
//!   국내: GET https://m.stock.naver.com/api/stock/{코드}/integration → stockEndType, industryCode
//!         GET https://m.stock.naver.com/api/stocks/industry → 업종 코드와 이름 전체
//!   미국: GET https://api.stock.naver.com/stock/{로이터코드}/basic → stockEndType, industryCodeType
//!
//! 국내와 미국은 분류가 달라 같은 업종도 이름이 다르다. 뜻이 분명히 같은 것만 국내 이름으로 맞춘다.

use std::collections::HashMap;

use anyhow::{anyhow, Result};
use futures_util::{stream, StreamExt};
use serde_json::Value;
use tossinvest_core::finance::Sector;
use tossinvest_core::symbol::is_kr;

use super::naver::{get_json, us_candidates, KR_ETC};

const CONCURRENCY: usize = 8;

/// 미국 업종 코드의 앞자리 → 국내 업종 이름
const US_TO_KR: [(&str, &str); 9] = [
    ("571010", "반도체와반도체장비"),
    ("57201020", "소프트웨어"),
    ("57201010", "IT서비스"),
    ("57401020", "무선통신서비스"),
    ("551010", "은행"),
    ("56201040", "제약"),
    ("53101010", "자동차"),
    ("52101010", "우주항공과국방"),
    ("59101010", "전기유틸리티"),
];

/// 종목마다의 업종. 조회하지 못한 종목은 Err
pub async fn fetch(http: &reqwest::Client, symbols: &[String]) -> HashMap<String, Result<Sector>> {
    let names = async {
        if !symbols.iter().any(|s| is_kr(s)) {
            return Ok(HashMap::new());
        }
        get_json(http, "https://m.stock.naver.com/api/stocks/industry?page=1&pageSize=100").await.map(|v| kr_names(&v))
    };
    let infos = stream::iter(symbols.iter().cloned())
        .map(|s| async move {
            let r = fetch_info(http, &s).await;
            (s, r)
        })
        .buffer_unordered(CONCURRENCY)
        .collect::<Vec<_>>();
    let (names, infos) = tokio::join!(names, infos);
    let one = |s: &str, r: Result<Value>| match (r?, &names) {
        (v, Ok(names)) => Ok(parse(&v, names)),
        // 이름 목록이 없어도 ETF인지와 미국 업종은 안다
        (v, Err(e)) => match parse(&v, &HashMap::new()) {
            Sector::Unknown if is_kr(s) => Err(anyhow!("업종 이름 조회 실패: {e:#}")),
            x => Ok(x),
        },
    };
    infos.into_iter().map(|(s, r)| (s.clone(), one(&s, r))).collect()
}

async fn fetch_info(http: &reqwest::Client, code: &str) -> Result<Value> {
    if is_kr(code) {
        return get_json(http, &format!("https://m.stock.naver.com/api/stock/{code}/integration")).await;
    }
    let mut last_err = anyhow!("네이버에서 {code}를 찾지 못함");
    for c in us_candidates(code) {
        match get_json(http, &format!("https://api.stock.naver.com/stock/{c}/basic")).await {
            Ok(v) if v["reutersCode"].is_string() => return Ok(v),
            Ok(_) => {}
            Err(e) => last_err = e,
        }
    }
    Err(last_err)
}

fn kr_names(v: &Value) -> HashMap<String, String> {
    let code = |g: &Value| g["no"].as_u64().map(|n| n.to_string()).or_else(|| g["no"].as_str().map(String::from));
    let groups = v["groups"].as_array().into_iter().flatten();
    groups.filter_map(|g| Some((code(g)?, g["name"].as_str()?.to_string()))).collect()
}

fn parse(v: &Value, kr: &HashMap<String, String>) -> Sector {
    // QQQ처럼 업종 코드가 붙은 ETF도 있어 종류를 먼저 본다
    if matches!(v["stockEndType"].as_str(), Some("etf" | "etn")) {
        return Sector::Fund;
    }
    let name = match (v["industryCode"].as_str(), v["industryCodeType"]["code"].as_str()) {
        (Some(KR_ETC), _) => None,
        (Some(c), _) => kr.get(c).cloned(),
        (None, Some(c)) => US_TO_KR
            .iter()
            .find(|(prefix, _)| c.starts_with(prefix))
            .map(|(_, name)| *name)
            .or(v["industryCodeType"]["industryGroupKor"].as_str())
            .map(String::from),
        (None, None) => None,
    };
    name.filter(|n| !n.is_empty()).map_or(Sector::Unknown, Sector::Industry)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn korean_and_us_industries_share_a_name() {
        let names =
            kr_names(&json!({"groups": [{"no": 278, "name": "반도체와반도체장비"}, {"no": 25, "name": "기타"}]}));
        let kr = |kind: &str, code: &str| parse(&json!({"stockEndType": kind, "industryCode": code}), &names);
        let us = |kind: &str, code: &str, name: &str| {
            let v = json!({"stockEndType": kind, "industryCodeType": {"code": code, "industryGroupKor": name}});
            parse(&v, &names)
        };
        let chips = Sector::Industry("반도체와반도체장비".into());
        assert_eq!(kr("stock", "278"), chips);
        assert_eq!(us("stock", "57101010", "반도체"), chips);
        assert_eq!(us("stock", "57101020", "반도체 장비 및 테스트"), chips);
        assert_eq!(us("stock", "57201030", "온라인 서비스"), Sector::Industry("온라인 서비스".into()));
        assert_eq!(kr("etf", "25"), Sector::Fund);
        assert_eq!(us("etf", "55102020", "투자 관리 및 펀드 운영"), Sector::Fund);
        // 스팩, 이름 목록에 없는 코드, 업종이 비어 있는 미국 종목
        assert_eq!(kr("stock", "25"), Sector::Unknown);
        assert_eq!(kr("stock", "999"), Sector::Unknown);
        assert_eq!(parse(&json!({"stockEndType": "stock", "industryCodeType": null}), &names), Sector::Unknown);
    }
}
