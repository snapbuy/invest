//! `toss-ticker beta` 실행: 야후에서 업종 ETF의 수정 종가를 받아 베타 표나 히트맵을 출력. 토스 자격증명은 필요 없다
//!
//! 계산은 `tossinvest-analytics`의 `sml`, 업종 목록과 옵션·표는 `tossinvest-tui`의 `beta`에 있다.

use std::collections::HashMap;
use std::io::IsTerminal;

use anyhow::{anyhow, bail, Result};
use futures_util::StreamExt;
use tossinvest_analytics::sml::recent_beta;
use tossinvest_brokers::public::adjusted::fetch_daily;
use tossinvest_core::candle::Candle;
use tossinvest_tui::beta::{footer, map_footer, render, render_map, Line, Market, Opts, Row};

pub(crate) const CONCURRENCY: usize = 8;

/// 수익률 `days`개에 넉넉한 달력 날짜 수. 휴장이 많은 한국도 1거래일이 달력 1.55일을 넘지 않는다
pub(crate) fn calendar_days(days: usize) -> i64 {
    (days as f64 * 1.55) as i64 + 15
}

type Fetched = HashMap<String, Result<Vec<Candle>>>;

fn draw(m: &Market, got: &Fetched, o: &Opts, color: bool) -> Result<String> {
    let days = o.days;
    let series = |code: &str| match got.get(&m.symbol(code)) {
        Some(Ok(cs)) => Ok(cs),
        Some(Err(e)) => Err(format!("조회 실패: {e:#}")),
        None => Err("조회하지 않음".to_string()),
    };
    let market = series(m.base).map_err(|e| anyhow!("{} 시장 기준({}) {e}", m.name, m.base_name))?;
    if let Some(columns) = &o.map {
        let row = |&(sector, code): &(&'static str, &'static str)| {
            // 기간을 다 채운 베타만. 짧은 자료로 구한 값을 3년 칸에 넣지 않는다
            let betas = series(code).map(|cs| {
                let full = |n| recent_beta(cs, market, n).filter(|b| b.days == n).map(|b| b.beta);
                columns.periods.iter().map(|p| full(p.1)).collect()
            });
            Row { sector, code, betas }
        };
        let date = market.last().map_or("", |c| c.ts.as_str());
        return Ok(render_map(m, columns, m.sectors.iter().map(row).collect(), date, color));
    }
    let line = |&(sector, code): &(&'static str, &'static str)| {
        let beta =
            series(code).and_then(|cs| recent_beta(cs, market, days).ok_or_else(|| "거래일이 모자람".to_string()));
        Line { sector, code, beta }
    };
    let used = &market[market.len().saturating_sub(days)..];
    let period = used.first().zip(used.last()).map_or(("", ""), |(a, b)| (a.ts.as_str(), b.ts.as_str()));
    Ok(render(m, m.sectors.iter().map(line).collect(), days, period, color))
}

pub async fn run(o: Opts) -> Result<()> {
    let http = tossinvest_core::http::client(tossinvest_core::http::READ_TIMEOUT)?;
    let span = calendar_days(o.days);
    let symbols: Vec<String> = o
        .markets
        .iter()
        .flat_map(|m| std::iter::once(m.base).chain(m.sectors.iter().map(|s| s.1)).map(|c| m.symbol(c)))
        .collect();
    let http = &http;
    let got: Fetched = futures_util::stream::iter(symbols)
        .map(|s| async move {
            let r = fetch_daily(http, &s, span).await;
            (s, r)
        })
        .buffer_unordered(CONCURRENCY)
        .collect()
        .await;
    let color = std::io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none();
    let (mut shown, mut errors) = (Vec::new(), Vec::new());
    for m in &o.markets {
        match draw(m, &got, &o, color) {
            Ok(t) => shown.push(t),
            Err(e) => errors.push(format!("{e:#}")),
        }
    }
    if shown.is_empty() {
        bail!("{}", errors.join("\n"));
    }
    print!("{}\n{}", shown.join("\n"), if o.map.is_some() { map_footer(color) } else { footer(color) });
    for e in errors {
        eprintln!("{e}");
    }
    Ok(())
}
