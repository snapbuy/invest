//! 지난 날짜의 종목 뉴스와 증권사 리포트: 네이버 증권. 모두 최신이 먼저이고, 끝을 넘긴 쪽은 빈 목록이다
//!
//!   국내 리포트: GET https://m.stock.naver.com/api/research/stock/{코드}?page=N&pageSize=60 (10년 넘게 있음)
//!   국내 뉴스:   GET https://m.stock.naver.com/api/news/stock/{코드}?page=N&pageSize=20 (큰 종목은 며칠 치뿐)
//!   해외 뉴스:   GET https://api.stock.naver.com/news/worldStock/{로이터코드}?page=N&pageSize=60 (큰 종목은 2년 넘게, 그 밖은 몇 달 치)

use anyhow::Result;
use serde_json::Value;
use tossinvest_core::disclosure::Article;
use tossinvest_core::http::ApiError;
use tossinvest_core::symbol::is_kr;

use super::naver::{get_json, us_candidates};

/// 한 쪽의 기사 수. 해외 뉴스는 이보다 크게, 국내 뉴스는 20보다 크게 달라고 하면 빈 쪽이 섞여 온다
const PAGE: usize = 60;
const KR_NEWS_PAGE: usize = 20;
/// 찾은 쪽부터 이만큼만 읽는다
const MAX_READ: usize = 8;
const MAX_PAGE: usize = 1024;

/// "202701011641"이나 "20270101065227" → "2027-01-01T16:41"
fn stamp(s: &str) -> Option<String> {
    let part = |r: std::ops::Range<usize>| s.get(r).filter(|p| p.bytes().all(|b| b.is_ascii_digit()));
    Some(format!("{}-{}-{}T{}:{}", part(0..4)?, part(4..6)?, part(6..8)?, part(8..10)?, part(10..12)?))
}

/// HTML 기호를 글자로 바꾸고 공백을 하나로
fn plain(v: &Value) -> String {
    let mut s = v.as_str().unwrap_or_default().to_string();
    for (a, b) in [("&nbsp;", " "), ("&quot;", "\""), ("&#39;", "'"), ("&lt;", "<"), ("&gt;", ">"), ("&amp;", "&")] {
        s = s.replace(a, b);
    }
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn parse_report(r: &Value) -> Option<Article> {
    Some(Article {
        at: r["writeDate"].as_str()?.to_string(),
        source: plain(&r["brokerName"]),
        title: plain(&r["title"]),
        body: plain(&r["previewContent"]),
    })
}

/// 같은 일을 다룬 기사는 한 묶음으로 온다. 대표 기사만 쓴다
fn parse_kr_news(group: &Value) -> Option<Article> {
    let r = &group["items"][0];
    let full = plain(&r["titleFull"]);
    Some(Article {
        at: stamp(r["datetime"].as_str()?)?,
        source: plain(&r["officeName"]),
        title: if full.is_empty() { plain(&r["title"]) } else { full },
        body: plain(&r["body"]),
    })
}

fn parse_us_news(r: &Value) -> Option<Article> {
    Some(Article {
        at: stamp(r["dt"].as_str()?)?,
        source: plain(&r["ohnm"]),
        title: plain(&r["tit"]),
        body: plain(&r["subcontent"]),
    })
}

async fn page(
    http: &reqwest::Client,
    base: &str,
    size: usize,
    parse: fn(&Value) -> Option<Article>,
    n: usize,
) -> Result<Vec<Article>> {
    let v = match get_json(http, &format!("{base}?page={n}&pageSize={size}")).await {
        // 국내 뉴스는 끝을 많이 넘기면 빈 목록 대신 400을 준다
        Err(e) if n > 1 && e.downcast_ref::<ApiError>().is_some_and(|a| a.status == 400) => return Ok(Vec::new()),
        v => v?,
    };
    Ok(v.as_array().into_iter().flatten().filter_map(parse).collect())
}

/// `from..=to`("YYYY-MM-DD" 또는 시각까지)의 기사. 쪽을 건너뛰며 그 날짜가 있는 곳을 찾는다. 최신이 먼저
async fn between(
    http: &reqwest::Client,
    base: &str,
    size: usize,
    parse: fn(&Value) -> Option<Article>,
    from: &str,
    to: &str,
) -> Result<Vec<Article>> {
    // 그 쪽의 마지막 기사가 `to`보다 늦으면 더 뒤로 가야 한다
    let too_new = |v: &[Article]| v.last().is_some_and(|a| a.at.as_str() > to);
    let (mut lo, mut hi) = (0, 1);
    while hi < MAX_PAGE && too_new(&page(http, base, size, parse, hi).await?) {
        (lo, hi) = (hi, hi * 2);
    }
    while hi - lo > 1 {
        let mid = (lo + hi) / 2;
        if too_new(&page(http, base, size, parse, mid).await?) {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    let mut out = Vec::new();
    for n in hi..hi + MAX_READ {
        let got = page(http, base, size, parse, n).await?;
        let done = got.last().is_none_or(|a| a.at.as_str() < from);
        out.extend(got.into_iter().filter(|a| a.at.as_str() >= from && a.at.as_str() <= to));
        if done {
            break;
        }
    }
    Ok(out)
}

/// 국내 종목의 증권사 리포트. 날짜는 "YYYY-MM-DD"
pub async fn fetch_reports(http: &reqwest::Client, code: &str, from: &str, to: &str) -> Result<Vec<Article>> {
    between(http, &format!("https://m.stock.naver.com/api/research/stock/{code}"), PAGE, parse_report, from, to).await
}

/// 종목 뉴스. 오래된 날짜는 빠져 있을 수 있다. 시각은 한국 시간 "YYYY-MM-DDTHH:MM"
pub async fn fetch_news(http: &reqwest::Client, code: &str, from: &str, to: &str) -> Result<Vec<Article>> {
    if is_kr(code) {
        let base = format!("https://m.stock.naver.com/api/news/stock/{code}");
        return between(http, &base, KR_NEWS_PAGE, parse_kr_news, from, to).await;
    }
    for c in us_candidates(code) {
        // 거래소가 틀린 코드에도 옛 기사가 몇 개 있어, 실제 종목인지 먼저 확인한다
        let basic = get_json(http, &format!("https://api.stock.naver.com/stock/{c}/basic")).await;
        if basic.is_ok_and(|v| v["reutersCode"].is_string()) {
            let base = format!("https://api.stock.naver.com/news/worldStock/{c}");
            return between(http, &base, PAGE, parse_us_news, from, to).await;
        }
    }
    Ok(Vec::new())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reads_each_kind() {
        let r = parse_report(&json!({"writeDate": "2025-07-29", "brokerName": "가증권", "title": "수주 &amp; 실적",
            "previewContent": "-&nbsp;22.8조원\n 계약"}))
        .unwrap();
        assert_eq!(
            (r.at.as_str(), r.title.as_str(), r.body.as_str()),
            ("2025-07-29", "수주 & 실적", "- 22.8조원 계약")
        );
        let k = parse_kr_news(&json!({"total": 2, "items": [{"datetime": "202701011602", "officeName": "나일보",
            "title": "&quot;짧은 ...", "titleFull": "&quot;긴 제목&quot;", "body": "b"}, {"datetime": "202701011500"}]}))
        .unwrap();
        assert_eq!((k.at.as_str(), k.title.as_str()), ("2027-01-01T16:02", "\"긴 제목\""));
        let u =
            parse_us_news(&json!({"dt": "20270101065227", "ohnm": "로이터", "tit": "t", "subcontent": "s"})).unwrap();
        assert_eq!((u.at.as_str(), u.source.as_str()), ("2027-01-01T06:52", "로이터"));
        assert!(parse_us_news(&json!({"dt": "2027"})).is_none() && parse_kr_news(&json!({"items": []})).is_none());
    }
}
