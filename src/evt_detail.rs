//! `toss-ticker evt detail` 실행: 크게 움직인 날의 공시·증권사 리포트·수급·뉴스를 네이버에서, 주가를 야후에서 받아 출력.
//! 토스 자격증명은 필요 없다. 옵션과 화면은 `tossinvest-tui`의 `evt_detail`

use std::io::IsTerminal;
use std::path::PathBuf;

use anyhow::{anyhow, bail, Result};
use futures_util::{stream, StreamExt};
use serde_json::{json, Value};
use tossinvest_analytics::evt::{align, Aligned, ESTIMATION, GAP};
use tossinvest_brokers::public::adjusted::{fetch_daily, fetch_first};
use tossinvest_brokers::public::article::{fetch_news, fetch_reports};
use tossinvest_brokers::public::disclosure::fetch_disclosures;
use tossinvest_brokers::public::flow::fetch_stock_before;
use tossinvest_brokers::public::naver::fetch_info;
use tossinvest_brokers::public::yahoo::yahoo_symbols;
use tossinvest_core::date::{day_number, kst_ymd, ymd};
use tossinvest_core::disclosure::Disclosure;
use tossinvest_core::file::{atomic_write, Kind};
use tossinvest_core::symbol::is_kr;
use tossinvest_tui::evt_detail::{index_of, market_of, rank_news, render, Day, Input, Opts};

use crate::beta::calendar_days;
use crate::evt::fetch_peers;

/// 날짜마다 요청이 열 번쯤 나가므로 한꺼번에 많이 보내지 않는다
const CONCURRENCY: usize = 2;
/// 리포트는 이슈가 난 뒤에 나온다
const REPORT_DAYS: i64 = 7;

/// 마지막으로 본 `evt` 화면의 종목과 크게 움직인 날
struct Last {
    code: String,
    dates: Vec<String>,
}

fn last_path() -> Option<PathBuf> {
    tossinvest_core::home::home_dir().map(|h| h.join(".cache/tossinvest/evt.json"))
}

/// 저장하지 못해도 `evt`는 그대로 쓸 수 있으므로 넘어간다
pub(crate) fn remember(code: &str, dates: &[String]) {
    let Some(path) = last_path() else { return };
    if path.parent().is_some_and(|d| std::fs::create_dir_all(d).is_ok()) {
        let _ = atomic_write(&path, json!({"code": code, "dates": dates}).to_string(), Kind::Cache);
    }
}

fn recall() -> Option<Last> {
    let v: Value = serde_json::from_slice(&std::fs::read(last_path()?).ok()?).ok()?;
    let dates = v["dates"].as_array()?.iter().filter_map(|d| d.as_str().map(String::from)).collect();
    Some(Last { code: v["code"].as_str()?.to_string(), dates })
}

/// 종목과 날짜를 정한다. 적지 않은 것은 마지막 화면에서 가져온다
fn target(o: Opts, last: Option<Last>) -> Result<(String, Vec<String>)> {
    let code = match (o.code, &last) {
        (Some(c), _) => c,
        (None, Some(l)) => l.code.clone(),
        (None, None) => bail!("종목을 적거나 먼저 toss-ticker evt 005930처럼 종목을 봐 주세요"),
    };
    if !o.dates.is_empty() {
        return Ok((code, o.dates));
    }
    let dates = last.filter(|l| l.code == code).map(|l| l.dates).unwrap_or_default();
    if dates.is_empty() {
        bail!("날짜를 적거나 (예: toss-ticker evt detail {code} 2026-04-30) 먼저 toss-ticker evt {code}를 봐 주세요");
    }
    Ok((code, dates))
}

/// `date`에서 `n`일 뒤 (달력 기준)
fn shift(date: &str, n: i64) -> String {
    day_number(date).map_or_else(|| date.to_string(), |d| ymd((d + n) * 86_400))
}

async fn day(http: &reqwest::Client, code: &str, name: &str, data: &Aligned, index: usize, all: &Disclosures) -> Day {
    let date = data.dates[index].as_str();
    let before = match index {
        0 => shift(date, -1),
        i => data.dates[i - 1].clone(),
    };
    let kr = is_kr(code);
    let text = |e: anyhow::Error| format!("{e:#}");
    // 직전 장 마감부터 그날 장이 끝나고 몇 시간 뒤까지 (한국 시간). 미국 장은 한국의 다음 날 새벽에 끝난다
    let (from, to) = if kr {
        (format!("{before}T15:30"), format!("{date}T20:00"))
    } else {
        (format!("{}T05:00", shift(&before, 1)), format!("{}T12:00", shift(date, 1)))
    };
    let news = async { Ok(rank_news(fetch_news(http, code, &from, &to).await.map_err(text)?, name, code)) };
    if !kr {
        return Day { index, disclosures: None, reports: None, flow: None, news: news.await };
    }
    let (until, next) = (shift(date, REPORT_DAYS), shift(date, 1).replace('-', ""));
    let (news, reports, flow) =
        tokio::join!(news, fetch_reports(http, code, date, &until), fetch_stock_before(http, code, &next));
    let reports = reports.map_err(text).map(|mut v| {
        v.reverse(); // 먼저 나온 리포트부터
        v
    });
    // 공시 시각은 믿을 수 없어 날짜로만 묶는다
    let near = |d: &&Disclosure| d.at.get(..10).is_some_and(|x| x >= before.as_str() && x <= date);
    let disclosures = all.as_ref().map(|v| v.iter().filter(near).cloned().collect()).map_err(String::clone);
    let flow = flow.ok().flatten().filter(|f| f.date == date);
    Day { index, disclosures: Some(disclosures), reports: Some(reports), flow, news }
}

type Disclosures = Result<Vec<Disclosure>, String>;

pub async fn run(o: Opts) -> Result<()> {
    let last = if o.code.is_none() || o.dates.is_empty() { recall() } else { None };
    let (code, dates) = target(o, last)?;
    let market = market_of(&code);
    let http = &tossinvest_core::http::client(tossinvest_core::http::READ_TIMEOUT)?;
    let color = std::io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none();
    let info = fetch_info(http, &code).await;

    let first = dates.iter().min().ok_or_else(|| anyhow!("날짜가 없습니다"))?;
    let today = kst_ymd(0);
    let today = format!("{}-{}-{}", &today[..4], &today[4..6], &today[6..]);
    let back = day_number(&today).zip(day_number(first)).map_or(0, |(a, b)| a - b).max(0);
    let span = back + calendar_days(ESTIMATION + GAP);
    let (symbols, base) = (yahoo_symbols(&code, info.kosdaq), market.symbol(market.base));
    // 직전 거래일의 공시까지 본다. 긴 연휴도 2주를 넘지 않는다
    let since = shift(first, -14);
    let disclosures = async {
        if is_kr(&code) {
            fetch_disclosures(http, &code, &since).await.map_err(|e| format!("{e:#}"))
        } else {
            Ok(Vec::new())
        }
    };
    let (stock, base, disclosures) =
        tokio::join!(fetch_first(http, &symbols, span), fetch_daily(http, &base, span), disclosures);
    let stock = stock.map_err(|e| anyhow!("{code} 일봉 조회 실패: {e:#}"))?;
    let base = base.map_err(|e| anyhow!("시장 기준({}) 일봉 조회 실패: {e:#}", market.base_name))?;
    let peers = fetch_peers(http, &code, (market.base_name, &base), span).await;
    let data = &align(&stock, &base, &peers).ok_or_else(|| anyhow!("{code} 일봉이 모자랍니다"))?;

    let mut indexes = Vec::new();
    for d in &dates {
        let i = index_of(data, d)?;
        if data.dates[i] != *d {
            eprintln!("{d} 휴장, 다음 거래일 {}로 봅니다", data.dates[i]);
        }
        if !indexes.contains(&i) {
            indexes.push(i);
        }
    }
    let (code, name, disclosures) = (code.as_str(), info.name.as_str(), &disclosures);
    let days: Vec<Day> = stream::iter(indexes)
        .map(|i| day(http, code, name, data, i, disclosures))
        .buffered(CONCURRENCY)
        .collect()
        .await;
    print!("{}", render(&Input { name, code, data, days }, color));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fills_in_from_the_last_screen() {
        let last = || Some(Last { code: "NVDA".into(), dates: vec!["2024-02-05".into()] });
        let opts = |code: Option<&str>, dates: &[&str]| Opts {
            code: code.map(String::from),
            dates: dates.iter().map(|d| d.to_string()).collect(),
        };
        let got = |o, l| target(o, l).map(|(c, d)| format!("{c} {}", d.join(",")));
        assert_eq!(got(opts(None, &["2024-02-22"]), last()).unwrap(), "NVDA 2024-02-22");
        assert_eq!(got(opts(None, &[]), last()).unwrap(), "NVDA 2024-02-05");
        assert_eq!(got(opts(Some("NVDA"), &[]), last()).unwrap(), "NVDA 2024-02-05");
        assert!(got(opts(Some("AMD"), &[]), last()).is_err());
        assert!(got(opts(None, &["2024-02-22"]), None).is_err());
        assert_eq!(shift("2024-02-28", 2), "2024-03-01");
    }
}
