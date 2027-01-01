//! EPS(주당순이익) 조회 — 토스 Open API에는 재무 지표가 없어서 네이버 증권에서 받는다.
//!
//! 국내: GET https://m.stock.naver.com/api/stock/{코드}/integration → totalInfos[code=eps]
//! 미국: GET https://api.stock.naver.com/stock/{로이터코드}/basic → stockItemTotalInfos[code=eps]
//!   로이터코드는 거래소마다 접미사가 달라서(NYSE는 없음, 나스닥 .O, 아멕스 .K) 차례로 시도한다.
//!   BRK.B 같은 클래스주는 네이버에서 BRKb로 쓴다.

use anyhow::{anyhow, Result};
use futures_util::{stream, StreamExt};
use serde_json::Value;
use tossinvest_core::finance::{per, History, Info, Items, Period, Point, ShareCount, Snapshot};
use tossinvest_core::http::{get_public, Provider, Retry};
use tossinvest_core::symbol::is_kr;

const CONCURRENCY: usize = 8;

/// 지표 값 문자열 → 숫자. "31,809원", "8.97", "-1,234원" 등. "N/A"·빈 값이면 None
pub fn parse_value(s: &str) -> Option<f64> {
    let t: String = s.chars().filter(|c| c.is_ascii_digit() || *c == '.' || *c == '-').collect();
    if !t.chars().any(|c| c.is_ascii_digit()) {
        return None;
    }
    t.parse().ok()
}

/// 지표 목록([{code, key, value}, ...])에서 code가 같은 항목의 값 문자열
pub fn find_info_str<'a>(list: &'a Value, code: &str) -> Option<&'a str> {
    list.as_array()?.iter().find(|x| x["code"].as_str() == Some(code))?["value"].as_str()
}

/// 위와 같은데 숫자로
pub fn find_info(list: &Value, code: &str) -> Option<f64> {
    parse_value(find_info_str(list, code)?)
}

/// 응답에서 EPS (국내는 totalInfos, 해외는 stockItemTotalInfos)
pub fn parse_eps(v: &Value) -> Option<f64> {
    find_info(&v["totalInfos"], "eps").or_else(|| us_eps(v))
}

/// 해외 종목의 EPS를 주가와 같은 통화·1주 기준으로 맞춘 값.
///
/// 네이버는 ADR 등의 EPS를 재무제표 통화(TSM은 대만 달러)로, BRK.B의 EPS를 클래스 A 기준으로 준다.
/// PER은 통화를 맞춘 값이라, 주가 ÷ EPS와 어긋나면 주가 ÷ PER로 되돌린다.
/// 적자면 PER이 없어 통화를 확인할 수 없으니 받은 값 그대로 둔다.
fn us_eps(v: &Value) -> Option<f64> {
    let list = &v["stockItemTotalInfos"];
    let eps = find_info(list, "eps")?;
    if v["reutersCode"] == "BRKb" {
        return Some(eps / BRK_A_TO_B); // PER도 A 기준 EPS로 나눠 0.01배로 온다
    }
    let price = v["closePrice"].as_str().and_then(parse_value);
    let (Some(price), Some(per)) = (price, find_info(list, "per").filter(|p| *p > 0.0)) else { return Some(eps) };
    if eps <= 0.0 {
        return Some(eps);
    }
    // EPS와 PER은 소수 둘째 자리까지라 작은 값일수록 반올림 오차가 크다
    let rounding = 0.01 + 0.005 / eps + 0.005 / per;
    Some(if (price / eps / per - 1.0).abs() > rounding { price / per } else { eps })
}

/// 버크셔 클래스 A 1주 = 클래스 B 1,500주
pub const BRK_A_TO_B: f64 = 1500.0;

/// 토스 해외 티커 → 네이버에서 시도할 로이터코드 후보
pub fn us_candidates(code: &str) -> Vec<String> {
    let base = match code.split_once(['.', '-']) {
        Some((a, b)) if !a.is_empty() && !b.is_empty() => format!("{a}{}", b.to_lowercase()),
        _ => code.to_string(),
    };
    vec![base.clone(), format!("{base}.O"), format!("{base}.K")]
}

/// 네이버 증권 JSON
pub async fn get_json(http: &reqwest::Client, url: &str) -> Result<Value> {
    get_public(http, Provider::Naver, url, &[], Retry::READ).await
}

/// 한 종목의 EPS. Ok(None)이면 네이버에 종목은 있으나 EPS가 없음(ETF·적자 표시 없음 등)
pub async fn fetch_eps(http: &reqwest::Client, code: &str) -> Result<Option<f64>> {
    if is_kr(code) {
        let v = get_json(http, &format!("https://m.stock.naver.com/api/stock/{code}/integration")).await?;
        return Ok(parse_eps(&v));
    }
    let mut last_err = anyhow!("네이버에서 {code}를 찾지 못함");
    for c in us_candidates(code) {
        match get_json(http, &format!("https://api.stock.naver.com/stock/{c}/basic")).await {
            // 없는 코드면 {"code":"StockConflict"}
            Ok(v) if v["reutersCode"].is_string() => return Ok(parse_eps(&v)),
            Ok(_) => {}
            Err(e) => last_err = e,
        }
    }
    Err(last_err)
}

/// 응답 JSON → Snapshot. 국내는 integration + basic(현재가) 두 응답, 해외는 basic 하나
pub fn parse_snapshot(info: &Value, basic: &Value) -> Snapshot {
    let list = if info["totalInfos"].is_array() { &info["totalInfos"] } else { &info["stockItemTotalInfos"] };
    Snapshot {
        name: info["stockName"].as_str().or(basic["stockName"].as_str()).unwrap_or_default().to_string(),
        price: basic["closePrice"].as_str().and_then(parse_value),
        eps: parse_eps(info),
        cns_eps: find_info(list, "cnsEps"),
        industry: industry_code(info),
    }
}

/// 국내 업종 코드 "기타". ETF와 스팩 등 1,500여 종목이 섞여 있어 업종으로 보지 않는다
pub(super) const KR_ETC: &str = "25";

fn industry_code(info: &Value) -> Option<String> {
    let code = info["industryCode"].as_str().or(info["industryCodeType"]["code"].as_str())?;
    (!code.is_empty() && code != KR_ETC).then(|| code.to_string())
}

/// 한 종목의 이름·현재가·EPS·추정EPS·업종
pub async fn fetch_snapshot(http: &reqwest::Client, code: &str) -> Result<Snapshot> {
    if is_kr(code) {
        let (info_url, basic_url) = (
            format!("https://m.stock.naver.com/api/stock/{code}/integration"),
            format!("https://m.stock.naver.com/api/stock/{code}/basic"),
        );
        let (info, basic) = tokio::join!(get_json(http, &info_url), get_json(http, &basic_url));
        return Ok(parse_snapshot(&info?, &basic.unwrap_or(Value::Null)));
    }
    let mut last_err = anyhow!("네이버에서 {code}를 찾지 못함");
    for c in us_candidates(code) {
        match get_json(http, &format!("https://api.stock.naver.com/stock/{c}/basic")).await {
            Ok(v) if v["reutersCode"].is_string() => return Ok(parse_snapshot(&v, &v)),
            Ok(_) => {}
            Err(e) => last_err = e,
        }
    }
    Err(last_err)
}

/// 국내 재무 응답(finance/quarter·annual) → 기간별 `title`(EPS·PER) 값. 값이 "-"인 기간은 뺀다
pub fn parse_points(v: &Value, title: &str) -> Vec<Point> {
    let info = &v["financeInfo"];
    let Some(row) = info["rowList"].as_array().and_then(|l| l.iter().find(|r| r["title"] == title)) else {
        return Vec::new();
    };
    let mut out: Vec<Point> = info["trTitleList"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|t| {
            let key = t["key"].as_str()?; // "202609"
            Some(Point {
                month: format!("{}-{}", key.get(..4)?, key.get(4..6)?),
                value: parse_value(row["columns"][key]["value"].as_str()?)?,
                estimate: t["isConsensus"] == "Y",
            })
        })
        .collect();
    out.sort_by(|a, b| a.month.cmp(&b.month));
    out
}

/// 네이버 재무 항목(억원) → 야후 항목 이름
const ESTIMATES: [(&str, &str); 3] =
    [("매출액", "OperatingRevenue"), ("영업이익", "OperatingIncome"), ("당기순이익", "NetIncome")];

/// 야후 실적(`list`, 오래된 순) 다음 기간의 네이버 컨센서스.
/// 은행 매출처럼 두 곳의 기준이 다르면 실적과 이어 볼 수 없어, 최근 실적이 3% 넘게 다른 항목은 뺀다
pub fn parse_estimate(v: &Value, list: &[Period]) -> Option<Period> {
    let newest = &list.last()?.label;
    let mut out = Period { estimate: true, ..Default::default() };
    for (title, name) in ESTIMATES {
        let points = parse_points(v, title);
        let Some(next) = points.iter().find(|p| p.estimate && p.month > *newest) else { continue };
        let same_basis = points.iter().rfind(|p| !p.estimate).is_some_and(|actual| {
            let known = list.iter().find(|p| p.label == actual.month).and_then(|p| p.get(name));
            known.is_some_and(|k| (actual.value * 1e8 - k).abs() <= k.abs() * 0.03)
        });
        if same_basis {
            out.date = next.month.clone();
            out.label = next.month.clone();
            out.values.insert(name.into(), next.value * 1e8);
        }
    }
    (!out.values.is_empty()).then_some(out)
}

/// 국내 종목의 야후 실적 뒤에 다음 분기·연도 추정치를 붙인다. 네이버에서 못 받으면 실적만 남는다
pub async fn add_estimates(http: &reqwest::Client, code: &str, items: &mut Items) {
    let base = format!("https://m.stock.naver.com/api/stock/{code}/finance");
    let (q_url, a_url) = (format!("{base}/quarter"), format!("{base}/annual"));
    let (q, a) = tokio::join!(get_json(http, &q_url), get_json(http, &a_url));
    for (v, list) in [(q, &mut items.quarterly), (a, &mut items.annual)] {
        let next = v.ok().and_then(|v| parse_estimate(&v, list));
        list.extend(next);
    }
}

/// 국내 종목의 분기·연간 `title`(EPS·PER)과 다음 추정치
pub async fn fetch_history(http: &reqwest::Client, code: &str, title: &str) -> Result<History> {
    let base = format!("https://m.stock.naver.com/api/stock/{code}/finance");
    let (q_url, a_url) = (format!("{base}/quarter"), format!("{base}/annual"));
    let (q, a) = tokio::try_join!(get_json(http, &q_url), get_json(http, &a_url))?;
    let (quarterly, annual) = (parse_points(&q, title), parse_points(&a, title));
    if quarterly.is_empty() && annual.is_empty() {
        return Err(anyhow!("네이버에 {title} 자료가 없음 (ETF이거나 없는 종목코드)"));
    }
    Ok(History { currency: "KRW".into(), quarterly, annual })
}

/// "1,075조 1,306억", "3조 4,039억 USD" → 숫자
pub fn parse_korean_amount(s: &str) -> Option<f64> {
    let (mut total, mut digits) = (0.0, String::new());
    for c in s.chars() {
        let unit = match c {
            '0'..='9' | '.' => {
                digits.push(c);
                continue;
            }
            '조' => 1e12,
            '억' => 1e8,
            '만' => 1e4,
            _ => continue,
        };
        total += digits.parse::<f64>().ok()? * unit;
        digits.clear();
    }
    (total > 0.0).then_some(total)
}

/// 네이버 국내 업종 코드 중 은행·증권·손해보험·생명보험·카드
const KR_FINANCIAL: [&str; 5] = ["301", "321", "315", "330", "337"];

/// 국내는 integration + basic, 해외는 basic을 둘 다 넘긴다
pub fn parse_info(info: &Value, basic: &Value) -> Info {
    let kr = info["totalInfos"].is_array();
    let list = if kr { &info["totalInfos"] } else { &info["stockItemTotalInfos"] };
    let currency = if kr { Some("KRW") } else { info["currencyType"]["code"].as_str() };
    let cap = find_info_str(list, "marketValue").and_then(parse_korean_amount);
    let financial = match info["industryCode"].as_str() {
        Some(c) => KR_FINANCIAL.contains(&c),
        None => info["industryCodeType"]["industryGroupKor"]
            .as_str()
            .is_some_and(|g| ["은행", "보험", "증권", "투자", "대출"].iter().any(|k| g.contains(k))),
    };
    Info {
        name: info["stockName"].as_str().or(basic["stockName"].as_str()).unwrap_or_default().to_string(),
        cap: cap.zip(currency.map(String::from)),
        financial,
        per: per(basic["closePrice"].as_str().and_then(parse_value), parse_eps(info)),
        kosdaq: basic["stockExchangeType"]["code"].as_str() == Some("KQ"),
    }
}

/// 한 종목의 이름·시가총액·업종. 못 받으면 빈 값
pub async fn fetch_info(http: &reqwest::Client, code: &str) -> Info {
    if is_kr(code) {
        let base = format!("https://m.stock.naver.com/api/stock/{code}");
        let (info_url, basic_url) = (format!("{base}/integration"), format!("{base}/basic"));
        let (info, basic) = tokio::join!(get_json(http, &info_url), get_json(http, &basic_url));
        return parse_info(&info.unwrap_or(Value::Null), &basic.unwrap_or(Value::Null));
    }
    for c in us_candidates(code) {
        if let Ok(v) = get_json(http, &format!("https://api.stock.naver.com/stock/{c}/basic")).await {
            if v["reutersCode"].is_string() {
                return parse_info(&v, &v);
            }
        }
    }
    Info::default()
}

/// 국내 시세 응답의 시가총액 ÷ 현재가 = 상장주식수. 네이버가 주식 수에 현재가를 곱해 만든 값이라 나누어떨어지고,
/// 나머지가 남으면 두 값의 시점이 어긋난 것이므로 쓰지 않는다
fn kr_issued(quote: &Value) -> Option<f64> {
    let raw = |k: &str| quote["datas"][0][k].as_str()?.parse::<u64>().ok();
    let (cap, price) = (raw("marketValueFullRaw")?, raw("closePriceRaw")?);
    (cap > 0 && price > 0 && cap % price == 0).then(|| (cap / price) as f64)
}

/// 한 종목의 이름·발행주식수와 코스닥 여부. 유통주식수는 네이버에 없어 비워 둔다
pub async fn fetch_issued(http: &reqwest::Client, code: &str) -> Result<(ShareCount, bool)> {
    if is_kr(code) {
        let quote =
            get_json(http, &format!("https://polling.finance.naver.com/api/realtime/domestic/stock/{code}")).await?;
        let d = &quote["datas"][0];
        let name = d["stockName"].as_str().ok_or_else(|| anyhow!("네이버에서 {code}를 찾지 못함"))?.to_string();
        let kosdaq = d["stockExchangeType"]["code"].as_str() == Some("KQ");
        return Ok((ShareCount { name, issued: kr_issued(&quote), float: None }, kosdaq));
    }
    let mut last_err = anyhow!("네이버에서 {code}를 찾지 못함");
    for c in us_candidates(code) {
        match get_json(http, &format!("https://api.stock.naver.com/stock/{c}/basic")).await {
            Ok(v) if v["reutersCode"].is_string() => {
                let name = v["stockName"].as_str().unwrap_or_default().to_string();
                let issued = v["countOfListedStock"].as_f64().filter(|n| *n > 0.0);
                return Ok((ShareCount { name, issued, float: None }, false));
            }
            Ok(_) => {}
            Err(e) => last_err = e,
        }
    }
    Err(last_err)
}

/// 여러 종목 EPS를 동시에 조회. 조회에 성공한 종목만 (코드, EPS) 돌려줌
pub async fn fetch_many(http: &reqwest::Client, codes: &[String]) -> Vec<(String, Option<f64>)> {
    stream::iter(codes.iter().cloned())
        .map(|c| async move {
            let r = fetch_eps(http, &c).await;
            (c, r)
        })
        .buffer_unordered(CONCURRENCY)
        .filter_map(|(c, r)| async move { r.ok().map(|e| (c, e)) })
        .collect()
        .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn estimate_follows_matching_actuals() {
        let row = |title: &str, actual: &str, next: &str| json!({"title": title, "columns": {"202609": {"value": actual}, "202612": {"value": next}}});
        let v = json!({"financeInfo": {
            "trTitleList": [{"key": "202609", "isConsensus": "N"}, {"key": "202612", "isConsensus": "Y"}],
            "rowList": [
                row("매출액", "1,952,532", "2,178,605"),
                row("영업이익", "1,074,405", "-"),
                row("당기순이익", "751,361", "969,668"),
            ]
        }});
        let known = |month: &str, income: f64| Period {
            label: month.into(),
            values: [("OperatingRevenue".to_string(), 195.25e12), ("NetIncome".to_string(), income)].into(),
            ..Default::default()
        };
        let e = parse_estimate(&v, &[known("2026-09", 75.2e12)]).unwrap();
        assert!(e.estimate && e.date == "2026-12");
        assert_eq!((e.get("OperatingRevenue"), e.get("OperatingIncome")), (Some(217.8605e12), None));
        assert_eq!(e.get("NetIncome"), Some(96.9668e12));
        // 야후와 기준이 다른 항목은 빼고, 이미 발표한 기간의 추정은 쓰지 않는다
        assert_eq!(parse_estimate(&v, &[known("2026-09", 60.0e12)]).unwrap().get("NetIncome"), None);
        assert_eq!(parse_estimate(&v, &[known("2026-09", 75.2e12), known("2026-12", 90.0e12)]), None);
        assert_eq!(parse_estimate(&v, &[]), None);
    }

    #[test]
    fn parses_kr_and_us_responses() {
        let kr = json!({"totalInfos": [
            {"code": "per", "key": "PER", "value": "5.50배"},
            {"code": "eps", "key": "EPS", "value": "31,809원", "valueDesc": "2026.09."},
            {"code": "cnsEps", "key": "추정EPS", "value": "45,394원"}
        ]});
        assert_eq!(parse_eps(&kr), Some(31809.0));
        let us = json!({"reutersCode": "AAPL.O", "stockItemTotalInfos": [
            {"code": "eps", "key": "EPS", "value": "8.97"}
        ]});
        assert_eq!(parse_eps(&us), Some(8.97));
        assert_eq!(parse_eps(&json!({"totalInfos": [{"code": "eps", "value": "N/A"}]})), None);
        assert_eq!(parse_value("-1,234원"), Some(-1234.0));
        assert_eq!(parse_value("56,209.28"), Some(56209.28));
    }

    #[test]
    fn snapshot_from_kr_and_us() {
        let info = json!({"stockName": "삼성전자", "industryCode": "278", "totalInfos": [
            {"code": "eps", "value": "31,809원"}, {"code": "cnsEps", "value": "45,308원"}
        ]});
        let basic = json!({"closePrice": "177,800"});
        let s = parse_snapshot(&info, &basic);
        assert_eq!(
            s,
            Snapshot {
                name: "삼성전자".into(),
                price: Some(177800.0),
                eps: Some(31809.0),
                cns_eps: Some(45308.0),
                industry: Some("278".into())
            }
        );
        assert_eq!(parse_snapshot(&json!({"industryCode": "25", "totalInfos": []}), &basic).industry, None); // ETF
        let us = json!({"reutersCode": "NVDA.O", "stockName": "엔비디아", "closePrice": "137.91",
            "industryCodeType": {"code": "57101010", "industryGroupKor": "반도체"},
            "stockItemTotalInfos": [{"code": "eps", "value": "9.38"}]});
        let s = parse_snapshot(&us, &us);
        assert_eq!((s.price, s.eps, s.cns_eps), (Some(137.91), Some(9.38), None));
        assert_eq!(s.industry.as_deref(), Some("57101010"));
        assert_eq!(parse_snapshot(&info, &Value::Null).price, None);
    }

    #[test]
    fn eps_points_by_period() {
        let title = |k: &str, c: &str| json!({"key": k, "isConsensus": c});
        let v = json!({"financeInfo": {
            "trTitleList": [title("202606", "N"), title("202609", "N"), title("202612", "Y"), title("202703", "Y")],
            "rowList": [{"title": "매출액", "columns": {}}, {"title": "EPS", "columns": {
                "202612": {"value": "15,146"}, "202609": {"value": "11,312"},
                "202606": {"value": "-37"}, "202703": {"value": "-"}}}]
        }});
        let got: Vec<_> = parse_points(&v, "EPS").into_iter().map(|p| (p.month, p.value, p.estimate)).collect();
        let want = [("2026-06", -37.0, false), ("2026-09", 11312.0, false), ("2026-12", 15146.0, true)];
        assert_eq!(got, want.map(|(m, e, c)| (m.to_string(), e, c)));
        // ETF
        assert!(parse_points(&json!({"financeInfo": null}), "PER").is_empty());
    }

    #[test]
    fn kr_issued_from_market_value() {
        let q = |cap: &str| json!({"datas": [{"closePriceRaw": "183900", "marketValueFullRaw": cap}]});
        assert_eq!(kr_issued(&q("1075130636011200")), Some(5846278608.0));
        assert_eq!(kr_issued(&q("1075130636011201")), None);
        assert_eq!(kr_issued(&json!({"datas": []})), None);
    }

    #[test]
    fn us_eps_in_price_currency() {
        let basic = |code: &str, price: &str, eps: &str, per: &str| {
            json!({"reutersCode": code, "closePrice": price, "stockItemTotalInfos": [
                {"code": "eps", "value": eps}, {"code": "per", "value": per}]})
        };
        let eps = |v: Value| parse_eps(&v).unwrap();
        // 대만 달러 EPS → 달러
        assert!((eps(basic("TSM", "348.11", "491.09", "23.38배")) - 14.889).abs() < 0.001);
        assert!((eps(basic("ASML.O", "1,344.54", "35.02", "35.89배")) - 37.463).abs() < 0.001);
        // 클래스 A → B
        assert!((eps(basic("BRKb", "587.84", "56,209.28", "0.01배")) - 37.473).abs() < 0.001);
        // 맞는 값과 반올림 오차, 적자는 그대로
        assert_eq!(eps(basic("NVDA.O", "141.83", "9.38", "15.12배")), 9.38);
        assert_eq!(eps(basic("X", "10.00", "0.05", "217.39배")), 0.05);
        assert_eq!(eps(basic("RIVN.O", "13.15", "-2.25", "N/A")), -2.25);
        let v = basic("TSM", "348.11", "491.09", "23.38배");
        assert!((parse_info(&v, &v).per.unwrap() - 23.38).abs() < 0.001);
    }

    #[test]
    fn us_ticker_candidates() {
        assert_eq!(us_candidates("JPM"), ["JPM", "JPM.O", "JPM.K"]);
        assert_eq!(us_candidates("BRK.B")[0], "BRKb");
    }

    #[test]
    fn parses_naver_info() {
        assert_eq!(parse_korean_amount("1,075조 1,306억"), Some(1075.1306e12));
        assert_eq!(parse_korean_amount("3조 4,039억 USD"), Some(3.4039e12));
        assert_eq!(parse_korean_amount("-"), None);
        let kr = json!({"stockName": "KB금융", "industryCode": "301",
            "totalInfos": [{"code": "marketValue", "value": "50조 9,686억"}]});
        let i = parse_info(&kr, &json!({"stockExchangeType": {"code": "KS"}}));
        assert_eq!((i.name.as_str(), i.financial, i.kosdaq), ("KB금융", true, false));
        assert_eq!(i.cap, Some((50.9686e12, "KRW".into())));
        let us = json!({"stockName": "엔비디아", "currencyType": {"code": "USD"},
            "industryCodeType": {"industryGroupKor": "반도체"},
            "stockItemTotalInfos": [{"code": "marketValue", "value": "3조 4,039억 USD"}]});
        let i = parse_info(&us, &us);
        assert_eq!((i.financial, i.cap), (false, Some((3.4039e12, "USD".into()))));
    }
}
