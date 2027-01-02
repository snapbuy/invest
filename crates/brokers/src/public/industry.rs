//! 업종의 PER·EPS 평균: 네이버 업종 분류로 종목을 모으고, 종목들의 EPS를 묶음으로 받아 셈한다
//!
//!   국내 종목: GET https://m.stock.naver.com/api/stocks/industry/{업종}?page=&pageSize=100
//!   국내 EPS:  GET https://polling.finance.naver.com/api/realtime?query=SERVICE_ITEM:{코드,...} (EUC-KR)
//!   미국 종목: GET https://api.stock.naver.com/stock/nation/USA/industry/{업종}?page=&pageSize=100
//!   미국 EPS:  GET https://query1.finance.yahoo.com/v7/finance/quote?symbols=... (`float`과 같은 쿠키·crumb 필요)
//!
//! 네이버의 미국 묶음 시세에는 EPS가 없어서 야후를 쓴다. 야후 EPS는 ADR도 주가와 같은 통화다.

use std::collections::HashMap;

use anyhow::{anyhow, bail, Context, Result};
use futures_util::{stream, StreamExt, TryStreamExt};
use serde_json::Value;
use tossinvest_core::finance::{Industry, Peer};
use tossinvest_core::http::{is_unauthorized, strip_control, with_retry, ApiError, Provider, Retry};

use super::float::Session;
use super::naver::get_json;

/// 네이버 목록 한 쪽의 최대 크기이자 EPS를 한 번에 묻는 종목 수
const PAGE: usize = 100;
const CONCURRENCY: usize = 4;

/// 업종 하나: (국내 여부, 네이버 업종 코드)
pub type Key = (bool, String);

/// 업종마다 평균을 낸다. 한 업종이 실패해도 나머지는 나온다
pub async fn fetch_all(http: &reqwest::Client, keys: Vec<Key>) -> HashMap<Key, Result<Industry>> {
    // 업종마다 쿠키를 새로 받으면 야후 요청 한도에 걸린다 → 하나를 같이 쓴다
    let session = if keys.iter().any(|(kr, _)| !kr) { Some(Session::open(http).await) } else { None };
    let mut out = fetch_with(http, session, keys).await;
    // 야후가 새로 받은 쿠키를 가끔 통째로 거절한다 → 한 번만 새로 받아 본다
    let denied: Vec<Key> =
        out.iter().filter(|(_, r)| r.as_ref().is_err_and(is_unauthorized)).map(|(k, _)| k.clone()).collect();
    if !denied.is_empty() {
        out.extend(fetch_with(http, Some(Session::open(http).await), denied).await);
    }
    out
}

async fn fetch_with(
    http: &reqwest::Client,
    session: Option<Result<Session>>,
    keys: Vec<Key>,
) -> HashMap<Key, Result<Industry>> {
    let session = &session;
    stream::iter(keys)
        .map(|(kr, code)| async move {
            let r = match session {
                _ if kr => fetch_kr(http, &code).await,
                Some(Ok(s)) => fetch_us(http, s, &code).await,
                Some(Err(e)) => Err(anyhow!("{e:#}")),
                None => Err(anyhow!("야후 연결 없음")),
            };
            ((kr, code), r)
        })
        .buffer_unordered(2)
        .collect()
        .await
}

async fn fetch_kr(http: &reqwest::Client, code: &str) -> Result<Industry> {
    let pages = fetch_pages(http, &format!("https://m.stock.naver.com/api/stocks/industry/{code}")).await?;
    let name = pages[0]["groupInfo"]["name"].as_str().unwrap_or_default().to_string();
    let codes: Vec<&str> = pages.iter().flat_map(kr_codes).collect();
    let peers: Vec<Vec<Peer>> = stream::iter(codes.chunks(PAGE).map(|c| c.join(",")))
        .map(|list| async move { Ok::<_, anyhow::Error>(kr_peers(&kr_quotes(http, &list).await?)) })
        .buffer_unordered(CONCURRENCY)
        .try_collect()
        .await?;
    finish(name, peers.concat())
}

async fn fetch_us(http: &reqwest::Client, session: &Session, code: &str) -> Result<Industry> {
    let pages = fetch_pages(http, &format!("https://api.stock.naver.com/stock/nation/USA/industry/{code}")).await?;
    let name = pages[0]["stocks"][0]["industryCodeType"]["industryGroupKor"].as_str().unwrap_or_default().to_string();
    let caps: HashMap<String, f64> = pages.iter().flat_map(us_caps).collect();
    let symbols: Vec<&str> = caps.keys().map(String::as_str).collect();
    let lists: Vec<String> = symbols.chunks(PAGE).map(|c| c.join(",")).collect();
    let quotes = us_quotes(http, session, &lists).await?;
    finish(name, quotes.iter().flat_map(|v| us_peers(v, &caps)).collect())
}

fn finish(name: String, peers: Vec<Peer>) -> Result<Industry> {
    if peers.is_empty() {
        bail!("{name} 업종 종목들의 EPS가 없음");
    }
    Ok(Industry::of(name, &peers))
}

/// 업종 종목 목록의 모든 쪽. 첫 쪽은 늘 있다
async fn fetch_pages(http: &reqwest::Client, base: &str) -> Result<Vec<Value>> {
    let page = |n: usize| async move { get_json(http, &format!("{base}?page={n}&pageSize={PAGE}")).await };
    let first = page(1).await?;
    let total = first["totalCount"].as_u64().unwrap_or(0) as usize;
    let mut pages = vec![first];
    let rest: Vec<Value> = stream::iter(2..=total.div_ceil(PAGE)).map(page).buffered(CONCURRENCY).try_collect().await?;
    pages.extend(rest);
    Ok(pages)
}

/// 보통주 코드만. 우선주(끝자리가 0이 아님)는 보통주와 같은 회사라 뺀다
fn kr_codes(page: &Value) -> impl Iterator<Item = &str> {
    page["stocks"].as_array().into_iter().flatten().filter_map(|s| s["itemCode"].as_str()).filter(|c| c.ends_with('0'))
}

/// 종목명이 EUC-KR이라 [`get_json`]으로는 읽지 못한다
pub(super) async fn kr_quotes(http: &reqwest::Client, codes: &str) -> Result<Value> {
    let url = "https://polling.finance.naver.com/api/realtime";
    with_retry(Retry::READ, || async {
        let resp = http
            .get(url)
            .query(&[("query", format!("SERVICE_ITEM:{codes}"))])
            .header(reqwest::header::USER_AGENT, "Mozilla/5.0")
            .send()
            .await
            .context("네이버 요청 실패")?;
        if !resp.status().is_success() {
            return Err(ApiError::from_response(Provider::Naver, url, resp).await.into());
        }
        let bytes = resp.bytes().await.context("네이버 응답 읽기 실패")?;
        let v = serde_json::from_str(&encoding_rs::EUC_KR.decode(&bytes).0).context("네이버 응답 해석 실패")?;
        Ok(strip_control(v))
    })
    .await
}

fn kr_peers(v: &Value) -> Vec<Peer> {
    let list = v["result"]["areas"][0]["datas"].as_array();
    list.into_iter()
        .flatten()
        .filter_map(|d| {
            let price = d["nv"].as_f64()?;
            Some(Peer { price, cap: price * d["countOfListedStock"].as_f64()?, eps: d["eps"].as_f64()? })
        })
        .collect()
}

/// 야후 심볼 → 이 종목의 시가총액(달러). 야후는 클래스주에 회사 전체 시가총액을 주므로 네이버 값을 쓴다.
/// 우선주("JPM PRC")와 권리("CELG RT")는 빼고 클래스주("BRK B")만 남긴다.
/// BRK.A는 EPS가 BRK.B의 1,500배라 평균을 혼자 정해 버려 뺀다
fn us_caps(page: &Value) -> impl Iterator<Item = (String, f64)> + '_ {
    page["stocks"].as_array().into_iter().flatten().filter_map(|s| {
        let symbol = s["symbolCode"].as_str()?;
        let class = symbol.split_once([' ', '.']).map(|(_, c)| c);
        if class.is_some_and(|c| c.len() != 1) || (symbol.starts_with("BRK") && class == Some("A")) {
            return None;
        }
        Some((symbol.replace([' ', '.'], "-"), s["marketValueRaw"].as_str()?.parse().ok()?))
    })
}

async fn us_quotes(http: &reqwest::Client, session: &Session, lists: &[String]) -> Result<Vec<Value>> {
    stream::iter(lists)
        .map(|symbols| async move {
            let query = [("symbols", symbols.as_str()), ("fields", "regularMarketPrice,epsTrailingTwelveMonths")];
            session.get(http, "/v7/finance/quote", &query).await
        })
        .buffer_unordered(CONCURRENCY)
        .try_collect()
        .await
}

fn us_peers(v: &Value, caps: &HashMap<String, f64>) -> Vec<Peer> {
    let list = v["quoteResponse"]["result"].as_array();
    list.into_iter()
        .flatten()
        .filter_map(|q| {
            Some(Peer {
                price: q["regularMarketPrice"].as_f64()?,
                cap: *caps.get(q["symbol"].as_str()?)?,
                eps: q["epsTrailingTwelveMonths"].as_f64()?,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn kr_common_shares_with_eps() {
        let page = json!({"stocks": [{"itemCode": "005930"}, {"itemCode": "005935"}, {"itemCode": "000660"}]});
        assert_eq!(kr_codes(&page).collect::<Vec<_>>(), ["005930", "000660"]);
        let v = json!({"result": {"areas": [{"datas": [
            {"cd": "005930", "nv": 176500, "eps": 31809, "countOfListedStock": 5846278608u64},
            {"cd": "000001", "nv": 1000, "eps": null, "countOfListedStock": 10}
        ]}]}});
        assert_eq!(kr_peers(&v), [Peer { price: 176500.0, cap: 176500.0 * 5846278608.0, eps: 31809.0 }]);
    }

    #[test]
    fn us_symbols_and_quotes() {
        let s = |code: &str, cap: &str| json!({"symbolCode": code, "marketValueRaw": cap});
        let page = json!({"stocks": [s("BRK B", "800"), s("BRK A", "400"), s("JPM PRC", "9"), s("CELG RT", "1"),
            s("TSM", "1758")]});
        let caps: HashMap<_, _> = us_caps(&page).collect();
        assert_eq!(caps, [("BRK-B".to_string(), 800.0), ("TSM".to_string(), 1758.0)].into());
        let v = json!({"quoteResponse": {"result": [
            {"symbol": "TSM", "regularMarketPrice": 339.09, "epsTrailingTwelveMonths": 15.43},
            {"symbol": "BRK-B", "regularMarketPrice": 587.01}
        ]}});
        assert_eq!(us_peers(&v, &caps), [Peer { price: 339.09, cap: 1758.0, eps: 15.43 }]);
    }
}
