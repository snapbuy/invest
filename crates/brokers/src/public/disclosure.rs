//! 국내 기업 공시: 네이버 증권
//!
//!   GET https://m.stock.naver.com/api/stock/{코드}/disclosure?pageSize=100&page=N (최신이 먼저, 2011년 무렵부터)

use anyhow::{bail, Result};
use serde_json::Value;
use tossinvest_core::disclosure::Disclosure;

use super::naver::get_json;

const PAGE: usize = 100;
/// 공시가 많은 금융지주도 10년이면 20쪽 안팎이다
const MAX_PAGES: usize = 80;

/// "삼성전자(주) 현금ㆍ현물 배당 결정" → "현금ㆍ현물 배당 결정". 회사 이름이 없으면 그대로
fn strip_company(title: &str) -> &str {
    let t = title.trim();
    let first_word = t.find(' ').unwrap_or(t.len());
    match t.find("(주)") {
        // "(주)신한금융지주회사 기업설명회…"
        Some(0) => t[first_word..].trim_start(),
        Some(i) if i < first_word => t[i + "(주)".len()..].trim_start(),
        _ => t,
    }
}

fn parse(v: &Value) -> Vec<Disclosure> {
    let one = |r: &Value| {
        let at = r["datetime"].as_str().filter(|d| d.len() >= 16)?;
        Some(Disclosure { at: at.to_string(), title: strip_company(r["title"].as_str()?).to_string() })
    };
    v.as_array().into_iter().flatten().filter_map(one).collect()
}

/// `from`("YYYY-MM-DD")부터 지금까지의 공시. 최신이 먼저
pub async fn fetch_disclosures(http: &reqwest::Client, code: &str, from: &str) -> Result<Vec<Disclosure>> {
    let mut out: Vec<Disclosure> = Vec::new();
    for page in 1..=MAX_PAGES {
        let url = format!("https://m.stock.naver.com/api/stock/{code}/disclosure?pageSize={PAGE}&page={page}");
        let v = get_json(http, &url).await?;
        let Some(raw) = v.as_array() else { bail!("네이버 공시 응답 형식이 다름") };
        let got = parse(&v);
        let done = raw.len() < PAGE || got.last().is_none_or(|d| d.at.as_str() < from);
        out.extend(got);
        if done {
            break;
        }
    }
    out.retain(|d| d.at.as_str() >= from);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reads_time_and_title() {
        let v = json!([
            {"itemCode": "005930", "title": "삼성전자(주) 현금ㆍ현물 배당 결정", "datetime": "2026-12-09T07:55:37"},
            {"title": "제목만"},
            {"title": "(주)신한금융지주회사 기업설명회(IR) 개최(안내공시)", "datetime": "2026-12-08T07:55:37"}
        ]);
        let got = parse(&v);
        assert_eq!(got.len(), 2);
        assert_eq!((got[0].at.as_str(), got[0].title.as_str()), ("2026-12-09T07:55:37", "현금ㆍ현물 배당 결정"));
        assert_eq!(got[1].title, "기업설명회(IR) 개최(안내공시)");
        assert_eq!(strip_company("유상증자결정(종속회사의 주요경영사항)"), "유상증자결정(종속회사의 주요경영사항)");
        assert!(parse(&json!({"code": "StockConflict"})).is_empty());
    }
}
