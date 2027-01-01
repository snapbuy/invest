//! 국내 기업 공시: 네이버 증권
//!
//!   GET https://m.stock.naver.com/api/stock/{코드}/disclosure?pageSize=100&page=N (최신이 먼저, 2011년 무렵부터)
//!   GET https://m.stock.naver.com/api/stock/{코드}/disclosure/{번호} (본문 HTML)

use anyhow::{bail, Result};
use futures_util::{stream, StreamExt, TryStreamExt};
use serde_json::Value;
use tossinvest_core::date::day_number;
use tossinvest_core::disclosure::Disclosure;
use tossinvest_core::dividend::{merge_corrections, Decision, Kind};
use tossinvest_core::value::parse_num;

use super::naver::get_json;

const BASE: &str = "https://m.stock.naver.com/api/stock";
/// 공시 본문을 한 번에 받는 수
const CONCURRENCY: usize = 6;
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

fn parse(v: &Value) -> Vec<(u64, Disclosure)> {
    let one = |r: &Value| {
        let at = r["datetime"].as_str().filter(|d| d.len() >= 16)?;
        let d = Disclosure { at: at.to_string(), title: strip_company(r["title"].as_str()?).to_string() };
        Some((r["disclosureId"].as_u64().unwrap_or(0), d))
    };
    v.as_array().into_iter().flatten().filter_map(one).collect()
}

/// `from`("YYYY-MM-DD")부터 지금까지의 공시와 그 번호. 최신이 먼저
async fn fetch_list(http: &reqwest::Client, code: &str, from: &str) -> Result<Vec<(u64, Disclosure)>> {
    let mut out: Vec<(u64, Disclosure)> = Vec::new();
    for page in 1..=MAX_PAGES {
        let url = format!("{BASE}/{code}/disclosure?pageSize={PAGE}&page={page}");
        let v = get_json(http, &url).await?;
        let Some(raw) = v.as_array() else { bail!("네이버 공시 응답 형식이 다름") };
        let got = parse(&v);
        let done = raw.len() < PAGE || got.last().is_none_or(|d| d.1.at.as_str() < from);
        out.extend(got);
        if done {
            break;
        }
    }
    out.retain(|d| d.1.at.as_str() >= from);
    Ok(out)
}

/// `from`("YYYY-MM-DD")부터 지금까지의 공시. 최신이 먼저
pub async fn fetch_disclosures(http: &reqwest::Client, code: &str, from: &str) -> Result<Vec<Disclosure>> {
    Ok(fetch_list(http, code, from).await?.into_iter().map(|d| d.1).collect())
}

/// "현금ㆍ현물 배당 결정"과 그 정정. 자회사가 낸 것과 "배당을 위한 주주명부폐쇄 결정"은 아니다
fn is_dividend_decision(title: &str) -> bool {
    let t: String = title.chars().filter(|c| !c.is_whitespace()).collect();
    t.contains("배당결정") && !t.contains("자회사") && !t.contains("종속회사")
}

/// 공시 본문(HTML 표)의 칸 글자. 빈칸은 버린다
fn cells(html: &str) -> Vec<String> {
    let text = |part: &str| {
        let t = part.split_once('>').map_or(part, |(_, t)| t);
        t.replace("&nbsp;", " ").replace("&amp;", "&").trim().to_string()
    };
    html.split('<').map(text).filter(|t| !t.is_empty()).collect()
}

/// 배당 결정 공시의 본문 → 배당 구분·금액·기준일. `common`이 아니면(우선주) 금액은 비워 둔다
fn parse_decision(v: &Value, common: bool) -> Option<Decision> {
    let d = &v["disclosure"];
    let cells = cells(d["contents"].as_str()?);
    // 정정 공시는 앞에 고친 항목 표가 있어 마지막에 나오는 본문을 읽는다
    let body = &cells[cells.iter().rposition(|c| c.ends_with("배당구분"))?..];
    let after = |name: &str| body.iter().position(|c| c.contains(name)).map(|i| &body[i + 1..]);
    let kind = match body.get(1)?.as_str() {
        k if k.contains("결산") => Kind::Final,
        k if k.contains("분기") => Kind::Quarterly,
        k if k.contains("중간") => Kind::Interim,
        _ => return None,
    };
    let amount = after("1주당").filter(|_| common).and_then(|r| r.get(1)).and_then(|a| parse_num(a));
    let record = after("배당기준일").and_then(|r| r.first()).filter(|r| day_number(r).is_some());
    Some(Decision { announced: d["datetime"].as_str()?.get(..10)?.to_string(), kind, amount, record: record.cloned() })
}

/// `from`("YYYY-MM-DD")부터 지금까지 배당금을 정한 공시. 오래된 순. `common`이 아니면(우선주) 금액은 비워 둔다
pub async fn fetch_dividend_decisions(
    http: &reqwest::Client,
    code: &str,
    from: &str,
    common: bool,
) -> Result<Vec<Decision>> {
    let list = fetch_list(http, code, from).await?;
    let ids = list.into_iter().rev().filter(|d| is_dividend_decision(&d.1.title)).map(|d| d.0);
    let bodies: Vec<Option<Decision>> = stream::iter(ids)
        .map(|id| async move {
            let v = get_json(http, &format!("{BASE}/{code}/disclosure/{id}")).await?;
            anyhow::Ok(parse_decision(&v, common))
        })
        .buffered(CONCURRENCY)
        .try_collect()
        .await?;
    Ok(merge_corrections(bodies.into_iter().flatten().collect()))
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
        let got: Vec<Disclosure> = parse(&v).into_iter().map(|d| d.1).collect();
        assert_eq!(got.len(), 2);
        assert_eq!((got[0].at.as_str(), got[0].title.as_str()), ("2026-12-09T07:55:37", "현금ㆍ현물 배당 결정"));
        assert_eq!(got[1].title, "기업설명회(IR) 개최(안내공시)");
        assert_eq!(strip_company("유상증자결정(종속회사의 주요경영사항)"), "유상증자결정(종속회사의 주요경영사항)");
        assert!(parse(&json!({"code": "StockConflict"})).is_empty());
    }

    #[test]
    fn dividend_decision_titles() {
        assert!(is_dividend_decision("현금ㆍ현물 배당 결정") && is_dividend_decision("(정정)현금ㆍ현물 배당 결정"));
        assert!(!is_dividend_decision("현금ㆍ현물 배당 결정(자회사의 주요경영사항)"));
        assert!(!is_dividend_decision("현금ㆍ현물배당을 위한 주주명부폐쇄(기준일) 결정"));
    }

    #[test]
    fn decision_body_is_read_after_the_correction_table() {
        let row = |a: &str, b: &str| format!("<tr><td><span>{a}</span></td><td>&nbsp;{b}</td></tr>");
        let form = |kind: &str, record: &str| {
            let price = "<tr><td rowspan=\"2\">3. 1주당 배당금(원)</td><td>보통주식</td><td>1,400</td></tr>";
            [&row("1. 배당구분", kind), price, &row("종류주식", "-"), &row("6. 배당기준일", record)].concat()
        };
        let fixed = "<table><tr><td>6. 배당기준일</td><td>2025-08-20</td><td>2025-08-22</td></tr></table>";
        let body = |html: String| json!({"disclosure": {"datetime": "2025-08-22T06:50:45", "contents": html}});
        let v = body(format!("{fixed}<table>{}</table>", form("중간배당", "2025-08-22")));
        let want = Decision {
            announced: "2025-08-22".into(),
            kind: Kind::Interim,
            amount: Some(1400.0),
            record: Some("2025-08-22".into()),
        };
        assert_eq!(parse_decision(&v, true), Some(want.clone()));
        assert_eq!(parse_decision(&v, false), Some(Decision { amount: None, ..want }));
        let undated = parse_decision(&body(form("결산배당", "-")), true).unwrap();
        assert_eq!((undated.kind, undated.record), (Kind::Final, None));
        assert_eq!(parse_decision(&body("<p>다른 공시</p>".into()), true), None);
    }
}
