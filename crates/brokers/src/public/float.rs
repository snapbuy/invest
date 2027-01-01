//! 유통주식수와 미국 공매도 잔고 조회: 야후 파이낸스 quoteSummary의 defaultKeyStatistics
//!
//! 재무제표 주소와 달리 쿠키와 crumb(쿠키에 묶인 확인 값)이 있어야 한다.
//!   1. GET https://fc.yahoo.com → 상태는 404여도 Set-Cookie로 쿠키를 준다
//!   2. GET https://query1.finance.yahoo.com/v1/test/getcrumb → crumb 문자열
//!   3. GET https://query1.finance.yahoo.com/v10/finance/quoteSummary/{심볼}?modules=defaultKeyStatistics&crumb=...

use anyhow::{anyhow, bail, Context, Result};
use reqwest::header::{COOKIE, SET_COOKIE, USER_AGENT};
use serde_json::Value;
use tossinvest_core::date::ymd;
use tossinvest_core::finance::FloatShares;
use tossinvest_core::http::{is_not_found, with_retry, ApiError, Provider, Retry};
use tossinvest_core::short::ShortInterest;

use super::yahoo::yahoo_symbols;

const COOKIE_URL: &str = "https://fc.yahoo.com";
const API: &str = "https://query1.finance.yahoo.com";
const UA: &str = "Mozilla/5.0";

/// 쿠키와 crumb. 한 번 받아 여러 종목에 쓴다
pub struct Session {
    api: String,
    cookie: String,
    crumb: String,
}

impl Session {
    pub async fn open(http: &reqwest::Client) -> Result<Self> {
        Self::open_at(http, COOKIE_URL, API).await
    }

    pub(super) async fn open_at(http: &reqwest::Client, cookie_url: &str, api: &str) -> Result<Self> {
        let resp = http.get(cookie_url).header(USER_AGENT, UA).send().await.context("야후 쿠키 요청 실패")?;
        let cookies: Vec<&str> = resp
            .headers()
            .get_all(SET_COOKIE)
            .iter()
            .filter_map(|v| v.to_str().ok()?.split(';').next())
            .filter(|c| c.contains('='))
            .collect();
        let cookie = cookies.join("; ");
        if cookie.is_empty() {
            bail!("야후가 쿠키를 주지 않음 (HTTP {})", resp.status().as_u16());
        }
        let crumb = with_retry(Retry::READ, || async {
            let path = "/v1/test/getcrumb";
            let resp = http
                .get(format!("{api}{path}"))
                .header(USER_AGENT, UA)
                .header(COOKIE, &cookie)
                .send()
                .await
                .context("야후 crumb 요청 실패")?;
            if !resp.status().is_success() {
                return Err(ApiError::from_response(Provider::Yahoo, path, resp).await.into());
            }
            resp.text().await.context("야후 crumb 응답 해석 실패")
        })
        .await?;
        // 실패하면 200으로 오류 JSON이나 HTML을 주기도 한다
        if crumb.is_empty() || crumb.len() > 64 || crumb.contains(['{', '<', ' ']) {
            bail!("야후 crumb을 받지 못함");
        }
        Ok(Self { api: api.to_string(), cookie, crumb })
    }

    /// 한 종목의 유통주식수. 국내는 첫 거래소 심볼에 없으면 다른 쪽도 시도
    pub async fn floating(&self, http: &reqwest::Client, code: &str, kosdaq: bool) -> Result<FloatShares> {
        for sym in yahoo_symbols(code, kosdaq) {
            match self.summary(http, &sym, "defaultKeyStatistics").await {
                Ok(v) => {
                    if let Some((floating, outstanding, total)) = parse_counts(&v) {
                        return FloatShares::new(floating, outstanding, total)
                            .ok_or_else(|| anyhow!("야후의 유통·전체 주식수 단위가 달라 쓸 수 없음"));
                    }
                }
                Err(e) if is_not_found(&e) => {}
                Err(e) => return Err(e),
            }
        }
        Err(anyhow!("야후에 유통주식수 없음"))
    }

    /// 미국 종목의 공매도 잔고. 국내 종목과 ETF는 야후에 없다
    pub async fn short_interest(&self, http: &reqwest::Client, code: &str) -> Result<ShortInterest> {
        for sym in yahoo_symbols(code, false) {
            match self.summary(http, &sym, "defaultKeyStatistics").await {
                Ok(v) => return parse_short(&v).ok_or_else(|| anyhow!("야후에 공매도 잔고 없음")),
                Err(e) if is_not_found(&e) => {}
                Err(e) => return Err(e),
            }
        }
        Err(anyhow!("야후에 없는 종목"))
    }

    /// quoteSummary 응답. `modules`는 쉼표로 이은 항목 묶음 이름
    pub(super) async fn summary(&self, http: &reqwest::Client, sym: &str, modules: &str) -> Result<Value> {
        self.get(http, &format!("/v10/finance/quoteSummary/{sym}"), &[("modules", modules)]).await
    }

    /// 쿠키와 crumb을 붙인 조회
    pub(super) async fn get(&self, http: &reqwest::Client, path: &str, query: &[(&str, &str)]) -> Result<Value> {
        with_retry(Retry::READ, || async {
            let resp = http
                .get(format!("{}{path}", self.api))
                .query(query)
                .query(&[("crumb", &self.crumb)])
                .header(USER_AGENT, UA)
                .header(COOKIE, &self.cookie)
                .send()
                .await
                .context("야후 요청 실패")?;
            if !resp.status().is_success() {
                return Err(ApiError::from_response(Provider::Yahoo, path, resp).await.into());
            }
            resp.json().await.context("야후 응답 해석 실패")
        })
        .await
    }
}

/// (유통주식수, 이 종목 주식수, 회사 전체 주식수). ETF는 유통주식수가 없어 None
fn parse_counts(v: &Value) -> Option<(f64, f64, f64)> {
    let stats = &v["quoteSummary"]["result"][0]["defaultKeyStatistics"];
    let raw = |k: &str| stats[k]["raw"].as_f64().filter(|n| *n > 0.0);
    let outstanding = raw("sharesOutstanding")?;
    Some((raw("floatShares")?, outstanding, raw("impliedSharesOutstanding").unwrap_or(outstanding)))
}

/// 공매도 잔고. 날짜는 UTC 0시로 온다. 유통 대비 비율은 야후 값을 그대로 쓴다:
/// floatShares는 ADR·클래스주에서 단위가 달라 직접 나누면 틀린다
fn parse_short(v: &Value) -> Option<ShortInterest> {
    let stats = &v["quoteSummary"]["result"][0]["defaultKeyStatistics"];
    let raw = |k: &str| stats[k]["raw"].as_f64().filter(|n| *n > 0.0);
    Some(ShortInterest {
        date: ymd(stats["dateShortInterest"]["raw"].as_i64()?),
        shares: raw("sharesShort")?,
        prior: raw("sharesShortPriorMonth"),
        of_float: raw("shortPercentOfFloat"),
        days_to_cover: raw("shortRatio"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mock_http::{MockServer, Reply};
    use serde_json::json;

    const CRUMB: &str = "GET /v1/test/getcrumb";

    fn stats(raw: Value) -> Reply {
        Reply::json(
            200,
            json!({"quoteSummary": {"result": [{"defaultKeyStatistics": {
            "floatShares": raw, "sharesOutstanding": {"raw": 7e7}}}]}}),
        )
    }

    async fn open(m: &MockServer) -> Result<Session> {
        Session::open_at(&reqwest::Client::new(), &format!("{}/cookie", m.base), &m.base).await
    }

    #[tokio::test]
    async fn cookie_and_crumb_are_sent_and_kosdaq_symbol_falls_back() {
        let m = MockServer::start().await;
        // 야후 쿠키 주소는 404로 답하면서 쿠키를 준다
        m.on("GET /cookie", [Reply::text(404, "").header("set-cookie", "A3=abc; Domain=.yahoo.com; Path=/")]);
        m.on(CRUMB, [Reply::text(200, "x/y.z")]);
        m.on("GET /v10/finance/quoteSummary/196170.KS", [Reply::json(404, json!({}))]);
        m.on("GET /v10/finance/quoteSummary/196170.KQ", [stats(json!({"raw": 5.5e7}))]);
        let http = reqwest::Client::new();
        let s = open(&m).await.unwrap();
        assert_eq!(s.floating(&http, "196170", false).await.unwrap().floating, 5.5e7);
        assert_eq!(m.requests(CRUMB)[0].header("cookie"), "A3=abc");
        let r = &m.requests("GET /v10/finance/quoteSummary/196170.KQ")[0];
        assert_eq!(r.header("cookie"), "A3=abc");
        assert!(r.query.contains("crumb=x%2Fy.z"), "{}", r.query);
    }

    #[test]
    fn short_interest_and_etf_without_it() {
        // 2026-12-29 GME 응답
        let v = |s: Value| json!({"quoteSummary": {"result": [{"defaultKeyStatistics": s}]}});
        let s = parse_short(&v(json!({
            "sharesShort": {"raw": 45308791}, "sharesShortPriorMonth": {"raw": 41054446},
            "dateShortInterest": {"raw": 1797292800}, "shortRatio": {"raw": 5.05},
            "shortPercentOfFloat": {"raw": 0.09729999}})))
        .unwrap();
        assert_eq!((s.date.as_str(), s.shares, s.prior), ("2026-12-15", 45308791.0, Some(41054446.0)));
        assert_eq!((s.of_float, s.days_to_cover), (Some(0.09729999), Some(5.05)));
        assert_eq!(parse_short(&v(json!({"sharesShort": {}, "dateShortInterest": {}}))), None);
    }

    #[tokio::test]
    async fn missing_float_and_bad_crumb_are_errors() {
        let m = MockServer::start().await;
        m.on("GET /cookie", [Reply::text(404, "").header("set-cookie", "A3=abc")]);
        m.on(CRUMB, [Reply::text(200, "abc"), Reply::text(200, "<html>Too Many Requests</html>")]);
        // ETF는 floatShares가 빈 객체로 온다
        m.on("GET /v10/finance/quoteSummary/SPY", [stats(json!({}))]);
        let s = open(&m).await.unwrap();
        assert!(s.floating(&reqwest::Client::new(), "SPY", false).await.is_err());
        // ADR: 유통이 전체보다 많음
        m.on("GET /v10/finance/quoteSummary/TSM", [stats(json!({"raw": 3e8}))]);
        assert!(s.floating(&reqwest::Client::new(), "TSM", false).await.unwrap_err().to_string().contains("단위"));
        assert!(open(&m).await.is_err());
        m.on("GET /cookie", [Reply::text(200, "")]);
        assert!(open(&m).await.is_err());
    }
}
