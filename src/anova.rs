//! `toss-ticker anova`·`ancova` 실행: 야후에서 수정 종가를 받아 평균 수익률 비교를 출력. 토스 자격증명은 필요 없다
//!
//! 계산은 `tossinvest-analytics`의 `anova`, 옵션과 표는 `tossinvest-tui`의 `anova`에 있다.

use std::collections::HashMap;
use std::io::IsTerminal;

use anyhow::{anyhow, bail, Result};
use futures_util::StreamExt;
use tossinvest_brokers::public::adjusted::fetch_daily;
use tossinvest_brokers::public::naver::fetch_info;
use tossinvest_brokers::public::yahoo::yahoo_symbols;
use tossinvest_core::candle::Candle;
use tossinvest_tui::anova::{footer, render, Input, Kind, Opts, Target};
use tossinvest_tui::beta::Market;

use crate::beta::{calendar_days, CONCURRENCY};

/// 종목 하나: 화면에 쓸 이름과 코드, 차례로 시도할 야후 심볼
struct Item {
    name: String,
    code: String,
    symbols: Vec<String>,
}

/// 첫 심볼에서 받지 못하면 다음 심볼로. 모두 실패하면 첫 오류
async fn fetch_first(http: &reqwest::Client, symbols: &[String], span: i64) -> Result<Vec<Candle>> {
    let mut first = None;
    for s in symbols {
        match fetch_daily(http, s, span).await {
            Ok(cs) => return Ok(cs),
            Err(e) => first = first.or(Some(e)),
        }
    }
    Err(first.unwrap_or_else(|| anyhow!("조회할 심볼이 없음")))
}

async fn items(http: &reqwest::Client, m: &'static Market, codes: Option<Vec<String>>) -> Vec<Item> {
    let Some(codes) = codes else {
        let sector = |&(name, code): &(&str, &str)| Item {
            name: name.to_string(),
            code: code.to_string(),
            symbols: vec![m.symbol(code)],
        };
        return m.sectors.iter().map(sector).collect();
    };
    futures_util::stream::iter(codes)
        .map(|code| async move {
            let info = fetch_info(http, &code).await;
            let name = if info.name.is_empty() { code.clone() } else { info.name };
            Item { name, symbols: yahoo_symbols(&code, info.kosdaq), code }
        })
        .buffered(CONCURRENCY)
        .collect()
        .await
}

async fn report(
    http: &reqwest::Client,
    kind: Kind,
    m: &'static Market,
    codes: Option<Vec<String>>,
    days: usize,
    color: bool,
) -> Result<String> {
    let noun = if codes.is_some() { "종목" } else { "업종" };
    let items = items(http, m, codes).await;
    let mut wanted: Vec<Vec<String>> = items.iter().map(|i| i.symbols.clone()).collect();
    if kind == Kind::Ancova {
        wanted.push(vec![m.symbol(m.base)]);
    }
    let span = calendar_days(days);
    let mut got: HashMap<usize, Result<Vec<Candle>>> = futures_util::stream::iter(wanted.into_iter().enumerate())
        .map(|(i, symbols)| async move { (i, fetch_first(http, &symbols, span).await) })
        .buffer_unordered(CONCURRENCY)
        .collect()
        .await;
    let base = got.remove(&items.len()).transpose();
    let base = base.map_err(|e| anyhow!("{} 시장 기준({}) 조회 실패: {e:#}", m.name, m.base_name))?;
    let (mut found, mut skipped) = (Vec::new(), Vec::new());
    for (i, item) in items.into_iter().enumerate() {
        match got.get(&i) {
            Some(Ok(cs)) => found.push((item.name, item.code, cs.as_slice())),
            Some(Err(e)) => skipped.push((item.code, format!("조회 실패: {e:#}"))),
            None => {}
        }
    }
    render(Input { kind, market: m, noun, items: found, base: base.as_deref(), days, skipped }, color)
}

pub async fn run(o: Opts) -> Result<()> {
    let http = tossinvest_core::http::client(tossinvest_core::http::READ_TIMEOUT)?;
    let color = std::io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none();
    let jobs: Vec<(&'static Market, Option<Vec<String>>)> = match o.target {
        Target::Sectors(ms) => ms.into_iter().map(|m| (m, None)).collect(),
        Target::Codes(m, codes) => vec![(m, Some(codes))],
    };
    let (mut shown, mut errors) = (Vec::new(), Vec::new());
    for (m, codes) in jobs {
        match report(&http, o.kind, m, codes, o.days, color).await {
            Ok(t) => shown.push(t),
            Err(e) => errors.push(format!("{e:#}")),
        }
    }
    if shown.is_empty() {
        bail!("{}", errors.join("\n"));
    }
    print!("{}\n{}", shown.join("\n"), footer(color));
    for e in errors {
        eprintln!("{e}");
    }
    Ok(())
}
