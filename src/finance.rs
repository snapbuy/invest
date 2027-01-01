//! 재무 명령(`cash`·`cpx`·`np`·`rev`·`inc`·`bal`·`fds`와 각각의 `chart`, `div`·`div chart`, `per chart`·`eps chart`) 실행: 야후·네이버에서 받아 종목마다 표를 출력. 토스 자격증명은 필요 없다
//!
//! 옵션과 표는 `tossinvest-tui`의 `finance`, 조회는 `tossinvest-brokers`의 `public`에 있다.

use std::{future::Future, io::IsTerminal};

use anyhow::{anyhow, bail, Context, Result};
use futures_util::{stream, StreamExt};
use serde_json::Value;
use tossinvest_brokers::public::adjusted::fetch_unadjusted;
use tossinvest_brokers::public::disclosure::fetch_dividend_decisions;
use tossinvest_brokers::public::dividend::fetch_dividends;
use tossinvest_brokers::public::float::Session;
use tossinvest_brokers::public::naver::{add_estimates, fetch_history, fetch_info};
use tossinvest_brokers::public::yahoo::{
    class_ratio, fetch_series, flow_types, newest_quarter, parse_eps_history, parse_items, parse_per_history,
    parse_statement, series_types, yahoo_symbols, EPS_FIELDS, PER_FIELDS,
};
use tossinvest_core::date::{day_number, ymd};
use tossinvest_core::dividend::{Decision, Prices};
use tossinvest_core::finance::{Info, Statement};
use tossinvest_core::symbol::is_kr;
use tossinvest_tui::finance::{balance, capex, cashflow, chart, income, netprofit, overview, revenue};
use tossinvest_tui::valuation::Kind;
use tossinvest_tui::valuation_chart;
use tossinvest_tui::{beta, dividend, exdiv};

const CONCURRENCY: usize = 4;
/// `div ex`가 받는 기간(달력 기준): 10년과, 첫 배당락 전에 베타를 재고 작년 배당을 찾을 1년 남짓
const EX_DAYS: i64 = 3653 + 420;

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

/// `div`·`div chart`·`div ex`: 배당 내역과 일정은 야후
pub async fn dividend(o: dividend::Opts) -> Result<()> {
    let http = &tossinvest_core::http::client(tossinvest_core::http::READ_TIMEOUT)?;
    if o.view == dividend::View::Ex {
        let markets = &Markets::fetch(http, &o.symbols).await;
        let fetch = |code: String, info: Info| async move {
            let found = ex_data(http, &code, &info).await;
            (info, found)
        };
        return show_fetched(http, &o.symbols, fetch, |code, info, ex, color| {
            Ok(exdiv::render(code, &markets.input(code, info, ex)?, color))
        })
        .await;
    }
    let chart = o.view == dividend::View::Chart;
    // 일정과 배당성향은 곁들이는 자료라 세션을 못 열어도 내역은 보여 준다
    let session = async { Session::open(http).await.ok() };
    let markets = async {
        if chart {
            None
        } else {
            Some(Markets::fetch(http, &o.symbols).await)
        }
    };
    let (session, markets) = &tokio::join!(session, markets);
    let fetch = |code: String, info: Info| async move {
        let ex = async {
            if chart {
                Err(anyhow!("그래프에는 쓰지 않음"))
            } else {
                ex_data(http, &code, &info).await
            }
        };
        let (d, ex) = tokio::join!(fetch_dividends(http, session.as_ref(), &code, info.kosdaq), ex);
        (info, d.map(|d| (d, ex)))
    };
    let none = Ok(Vec::new());
    show_fetched(http, &o.symbols, fetch, |code, info, (d, ex), color| {
        let notices = ex.as_ref().map_or(&none, |ex| &ex.notices);
        let mut out = dividend::render(code, info, d, notices, chart, color);
        if let (Some(markets), false) = (markets, d.payments.is_empty()) {
            // 배당락 분석도 곁들이는 자료라 실패하면 까닭만 적는다
            let input = ex.as_ref().map_err(|e| anyhow!("{e:#}")).and_then(|ex| markets.input(code, info, ex));
            out += &match input {
                Ok(input) => exdiv::brief(code, &input, color),
                Err(e) => format!("배당락 오차율은 계산하지 못했습니다: {e:#}\n"),
            };
        }
        Ok(out)
    })
    .await
}

/// 배당락 오차율에 쓰는 한 종목의 자료
struct ExData {
    prices: Prices,
    notices: Result<Vec<Decision>, String>,
}

/// 배당을 되돌리지 않은 일봉과 배당은 야후, 국내 배당 공시는 네이버
async fn ex_data(http: &reqwest::Client, code: &str, info: &Info) -> Result<ExData> {
    let mut found = Err(anyhow!("야후에 없는 종목코드"));
    for symbol in yahoo_symbols(code, info.kosdaq) {
        found = fetch_unadjusted(http, &symbol, EX_DAYS).await;
        if found.is_ok() {
            break;
        }
    }
    let prices = found?;
    // 첫 배당보다 먼저 나온 사전공시까지 담는다
    let from = prices.payments.first().and_then(|p| day_number(&p.date));
    let from = from.map(|d| ymd((d - dividend::NOTICE_LEAD) * 86_400));
    // 우선주의 배당은 보통주 이름으로 공시한다
    let issuer = match code.get(..5) {
        Some(head) if info.name.contains('우') && !code.ends_with('0') => format!("{head}0"),
        _ => code.to_string(),
    };
    let notices = match from.filter(|_| is_kr(code)) {
        // 곁들이는 자료라 실패는 글로 바꿔 화면에 적는다
        Some(from) => {
            let found = fetch_dividend_decisions(http, &issuer, &from, issuer == code).await;
            found.map_err(|e| format!("{e:#}"))
        }
        None => Ok(Vec::new()),
    };
    Ok(ExData { prices, notices })
}

/// 시장 몫을 뺄 기준 ETF의 일봉. 물어본 종목이 없는 시장은 받지 않는다
struct Markets {
    kr: Result<Prices>,
    us: Result<Prices>,
    today: String,
}

impl Markets {
    async fn fetch(http: &reqwest::Client, symbols: &[String]) -> Self {
        let one = |kr: bool| async move {
            if !symbols.iter().any(|s| is_kr(s) == kr) {
                return Ok(Prices::default());
            }
            let base = market_of(kr);
            let found = fetch_unadjusted(http, &base.symbol(base.base), EX_DAYS).await;
            found.with_context(|| format!("시장 기준({}) 일봉을 받지 못함", base.base_name))
        };
        let (kr, us) = tokio::join!(one(true), one(false));
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
        Markets { kr, us, today: ymd(now) }
    }

    fn input<'a>(&'a self, code: &str, info: &'a Info, ex: &'a ExData) -> Result<exdiv::Input<'a>> {
        let base = market_of(is_kr(code));
        let prices = if is_kr(code) { &self.kr } else { &self.us };
        let prices = prices.as_ref().map_err(|e| anyhow!("{e:#}"))?;
        // 시장 기준 ETF 자신에게서 시장 몫을 빼면 아무것도 남지 않는다
        let market = (code != base.base).then_some((base.base_name, prices));
        Ok(exdiv::Input { info, prices: &ex.prices, market, decisions: &ex.notices, today: &self.today })
    }
}

fn market_of(kr: bool) -> &'static beta::Market {
    if kr {
        &beta::KR
    } else {
        &beta::US
    }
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
