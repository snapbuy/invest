//! 재무 명령(`cash`·`cpx`·`np`·`rev`·`inc`·`bal`·`fds`와 각각의 `chart`, `div`·`div chart`, `per chart`·`eps chart`) 실행: 야후·네이버에서 받아 종목마다 표를 출력. 토스 자격증명은 필요 없다
//!
//! 옵션과 표는 `tossinvest-tui`의 `finance`, 조회는 `tossinvest-brokers`의 `public`에 있다.

use std::{future::Future, io::IsTerminal};

use anyhow::{bail, Context, Result};
use futures_util::{stream, StreamExt};
use serde_json::Value;
use tossinvest_brokers::public::dividend::fetch_dividends;
use tossinvest_brokers::public::float::Session;
use tossinvest_brokers::public::naver::{add_estimates, fetch_history, fetch_info};
use tossinvest_brokers::public::yahoo::{
    class_ratio, fetch_series, flow_types, newest_quarter, parse_eps_history, parse_items, parse_per_history,
    parse_statement, series_types, EPS_FIELDS, PER_FIELDS,
};
use tossinvest_core::finance::{Info, Statement};
use tossinvest_core::symbol::is_kr;
use tossinvest_tui::dividend;
use tossinvest_tui::finance::{balance, capex, cashflow, chart, income, netprofit, overview, revenue};
use tossinvest_tui::valuation::Kind;
use tossinvest_tui::valuation_chart;

const CONCURRENCY: usize = 4;

pub async fn cashflow(o: cashflow::Opts) -> Result<()> {
    show(&o.symbols, |code, info, s, color| cashflow::render(code, info, s, o.quarter, color)).await
}

/// 종목마다 현금흐름·손익 자료를 받아 `render` 결과를 출력 (`cpx`·`np`·`rev`도 같이 씀)
async fn show(symbols: &[String], render: impl Fn(&str, &Info, &Statement, bool) -> Result<String>) -> Result<()> {
    show_with(symbols, &flow_types(), parse_statement, render).await
}

/// 종목마다 야후 `types` 항목을 받아 `render` 결과를 입력 순서대로 출력
async fn show_with<T>(
    symbols: &[String],
    types: &str,
    parse: impl Fn(&Value) -> Option<T> + Copy,
    render: impl Fn(&str, &Info, &T, bool) -> Result<String>,
) -> Result<()> {
    let http = tossinvest_core::http::client(tossinvest_core::http::READ_TIMEOUT)?;
    let http = &http;
    let fetch = |code: String, info: Info| async move {
        let s = fetch_series(http, &code, info.kosdaq, types, parse).await;
        (info, s)
    };
    show_fetched(http, symbols, fetch, render).await
}

/// 종목마다 `fetch`로 자료를 받아 `render` 결과를 입력 순서대로 출력. 하나라도 나오면 성공
async fn show_fetched<T, F>(
    http: &reqwest::Client,
    symbols: &[String],
    fetch: impl Fn(String, Info) -> F,
    render: impl Fn(&str, &Info, &T, bool) -> Result<String>,
) -> Result<()>
where
    F: Future<Output = (Info, Result<T>)>,
{
    let fetch = &fetch;
    let color = std::io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none();
    let mut results = stream::iter(symbols.iter())
        .map(|c| async move {
            let info = fetch_info(http, c).await;
            let (info, s) = fetch(c.clone(), info).await;
            (c, info, s)
        })
        .buffered(CONCURRENCY);
    let (mut shown, mut failed) = (0, Vec::new());
    while let Some((code, info, s)) = results.next().await {
        match s.and_then(|s| render(code, &info, &s, color)) {
            Ok(text) => {
                if shown > 0 {
                    println!("\n{}\n", "═".repeat(77));
                }
                shown += 1;
                print!("{text}");
            }
            Err(e) => failed.push(format!("{code}: {e:#}")),
        }
    }
    if shown == 0 {
        bail!("{}", failed.join("\n"));
    }
    for f in failed {
        eprintln!("{f}");
    }
    Ok(())
}

pub async fn capex(symbols: Vec<String>) -> Result<()> {
    show(&symbols, capex::render).await
}

pub async fn netprofit(symbols: Vec<String>) -> Result<()> {
    show(&symbols, netprofit::render).await
}

pub async fn revenue(symbols: Vec<String>) -> Result<()> {
    show(&symbols, revenue::render).await
}

pub async fn income(symbols: Vec<String>) -> Result<()> {
    let types = series_types(&["annual", "quarterly", "trailing"], income::FIELDS.iter().copied());
    show_with(&symbols, &types, |v| parse_items(v, income::REVENUE), income::render).await
}

pub async fn balance(symbols: Vec<String>) -> Result<()> {
    // 대차대조표는 시점 값이라 4분기 합(trailing)이 없다
    let types = series_types(&["annual", "quarterly"], balance::FIELDS.iter().copied());
    show_with(&symbols, &types, |v| parse_items(v, balance::ASSETS), balance::render).await
}

pub async fn overview(symbols: Vec<String>) -> Result<()> {
    let fields = overview::FLOWS.iter().chain(&balance::FIELDS).copied();
    let types = series_types(&["annual", "quarterly", "trailing"], fields);
    show_with(&symbols, &types, |v| parse_items(v, income::REVENUE), overview::render).await
}

/// `rev chart` 등 재무 명령의 그래프. 야후 실적에 막 발표한 분기와 국내 추정치를 이어 붙인다
pub async fn chart(o: chart::Opts) -> Result<()> {
    let http = tossinvest_core::http::client(tossinvest_core::http::READ_TIMEOUT)?;
    let http = &http;
    let fields = o.kind.fields();
    let key = fields[0];
    let types = series_types(&["annual", "quarterly", "trailing"], fields.iter().copied());
    let types = types.as_str();
    let fetch = |code: String, info: Info| async move {
        let mut items = fetch_series(http, &code, info.kosdaq, types, |v| parse_items(v, key)).await;
        if let Ok(items) = &mut items {
            items.quarterly.extend(newest_quarter(items));
            if o.kind.has_estimates() && is_kr(&code) {
                add_estimates(http, &code, items).await;
            }
        }
        (info, items)
    };
    show_fetched(http, &o.symbols, fetch, |code, info, s, color| chart::render(o.kind, code, info, s, color)).await
}

/// `div`·`div chart`: 배당 내역과 일정은 야후
pub async fn dividend(o: dividend::Opts) -> Result<()> {
    let http = &tossinvest_core::http::client(tossinvest_core::http::READ_TIMEOUT)?;
    // 일정과 배당성향은 곁들이는 자료라 세션을 못 열어도 내역은 보여 준다
    let session = &Session::open(http).await.ok();
    let fetch = |code: String, info: Info| async move {
        let d = fetch_dividends(http, session.as_ref(), &code, info.kosdaq).await;
        (info, d)
    };
    show_fetched(http, &o.symbols, fetch, |code, info, d, color| Ok(dividend::render(code, info, d, o.chart, color)))
        .await
}

/// `eps chart`·`per chart`: 국내는 네이버(추정 포함), 해외는 야후
pub async fn valuation_chart(kind: Kind, symbols: Vec<String>) -> Result<()> {
    let http = tossinvest_core::http::client(tossinvest_core::http::READ_TIMEOUT)?;
    let http = &http;
    let (title, types) = match kind {
        Kind::Eps => ("EPS", series_types(&["annual", "quarterly", "trailing"], EPS_FIELDS.into_iter())),
        Kind::Per => ("PER", series_types(&["annual", "quarterly"], PER_FIELDS.into_iter())),
    };
    let types = types.as_str();
    let fetch = |code: String, info: Info| async move {
        let history = if is_kr(&code) {
            fetch_history(http, &code, title).await
        } else {
            let parse = |v: &Value| match kind {
                Kind::Eps => parse_eps_history(v, class_ratio(&code)),
                Kind::Per => parse_per_history(v),
            };
            let found = fetch_series(http, &code, info.kosdaq, types, parse).await;
            found.with_context(|| match kind {
                Kind::Eps => "EPS를 받지 못함",
                Kind::Per => "PER을 받지 못함 (계속 적자인 회사는 PER이 없음)",
            })
        };
        (info, history)
    };
    show_fetched(http, &symbols, fetch, |code, info, h, color| valuation_chart::render(kind, code, info, h, color))
        .await
}
