//! `toss-ticker gap` 실행: 야후에서 미국 지수와 국내 종목의 일봉을 받아 한국 시가 갭 예상을 출력. 토스 자격증명은 필요 없다
//!
//! 계산은 `tossinvest-analytics`의 `gap`, 옵션과 표는 `tossinvest-tui`의 `gap`에 있다.

use std::io::IsTerminal;

use anyhow::{anyhow, bail, Result};
use futures_util::StreamExt;
use tossinvest_analytics::gap::{forecast, UsDays, TEST, TRAIN};
use tossinvest_brokers::public::adjusted::{fetch_live, fetch_live_unadjusted};
use tossinvest_brokers::public::marketcap;
use tossinvest_brokers::public::naver::fetch_info;
use tossinvest_brokers::public::yahoo::yahoo_symbols;
use tossinvest_core::candle::Candle;
use tossinvest_core::watchlist::Market;
use tossinvest_tui::gap::{chart, render, Line, Opts, Screen, Target};
use tossinvest_tui::tty;

use crate::beta::{calendar_days, CONCURRENCY};

/// 미국 변수의 야후 심볼. 순서는 `analytics::gap`과 같다
const US: [&str; 4] = ["^GSPC", "^SOX", "^VIX", "EWY"];
const KODEX200: &str = "069500";
/// 터미널이 아닐 때의 그림 폭
const DEFAULT_WIDTH: usize = 110;

struct Stock {
    name: String,
    code: String,
    candles: Result<Vec<Candle>>,
}

async fn fetch_stock(http: &reqwest::Client, code: String, span: i64) -> Stock {
    let info = fetch_info(http, &code).await;
    let candles = fetch_live_unadjusted(http, &yahoo_symbols(&code, info.kosdaq), span).await;
    Stock { name: if info.name.is_empty() { code.clone() } else { info.name }, code, candles }
}

/// 받은 자료 → 화면. 한국의 마지막 봉 날짜에 미국장이 열렸으면 다음 시가를 예상하고, 아니면 그 봉의 시가를 예상과 견준다
fn build(stocks: Vec<Stock>, us: &UsDays, running: bool) -> Result<Screen> {
    let mut skipped = Vec::new();
    let mut got = Vec::new();
    for s in stocks {
        match s.candles {
            Ok(cs) => got.push((s.name, s.code, cs)),
            Err(e) => skipped.push((s.code, format!("조회 실패: {e:#}"))),
        }
    }
    let last = got.iter().filter_map(|(_, _, cs)| cs.last()).map(|c| c.ts.clone()).max();
    let why =
        |skipped: &[(String, String)]| skipped.iter().map(|(c, w)| format!("{c}: {w}")).collect::<Vec<_>>().join("\n");
    let Some(last) = last else { bail!("{}", why(&skipped)) };
    let next = us.last().is_some_and(|d| d >= last.as_str());
    // 직전 거래일: 이미 열린 날을 볼 때는 그 앞의 봉
    let before = |cs: &[Candle]| cs.iter().rev().find(|c| c.ts < last).map(|c| c.ts.clone());
    let prev = if next { Some(last.clone()) } else { got.iter().filter_map(|(_, _, cs)| before(cs)).max() };
    let prev_date = prev.ok_or_else(|| anyhow!("국내 일봉이 모자랍니다"))?;
    let night = us
        .between(&prev_date, (!next).then_some(last.as_str()))
        .ok_or_else(|| anyhow!("미국 지수 일봉이 모자랍니다"))?;
    let mut lines = Vec::new();
    for (name, code, cs) in got {
        // 직전 거래일의 봉이 빠졌으면 예상의 기준이 다른 종목과 달라진다
        let Some(at) = cs.iter().rposition(|c| c.ts == prev_date) else {
            skipped.push((code, format!("{prev_date} 일봉이 없음")));
            continue;
        };
        // 마지막 봉이 아직 오지 않은 종목은 다음 시가를 예상하듯 계산한다. 그 사이 미국장은 같다
        match forecast(&cs, at + 1, us) {
            Some(forecast) => {
                let open = cs.get(at + 1).map(|c| c.o);
                lines.push(Line { name, code, prev: cs[at].c, open, forecast });
            }
            None => skipped.push((code, "상장한 지 얼마 안 돼 일봉이 모자람".into())),
        }
    }
    if lines.is_empty() {
        bail!("예상할 수 있는 종목이 없습니다\n{}", why(&skipped));
    }
    Ok(Screen { opened: (!next).then_some(last), prev_date, night, running: next && running, lines, skipped })
}

pub async fn run(o: Opts) -> Result<()> {
    let http = &tossinvest_core::http::client(tossinvest_core::http::READ_TIMEOUT)?;
    let codes = match o.target {
        Target::Codes(codes) => codes,
        Target::Top(n) => {
            let mut codes = vec![KODEX200.to_string()];
            codes.extend(marketcap::top(http, Market::Kr, n).await?);
            codes
        }
    };
    let span = calendar_days(TRAIN + TEST);
    let us = futures_util::future::join_all(US.iter().map(|s| fetch_live(http, s, span)));
    let stocks = futures_util::stream::iter(codes).map(|c| fetch_stock(http, c, span)).buffered(CONCURRENCY);
    let (us, stocks) = tokio::join!(us, stocks.collect::<Vec<_>>());
    let us = us
        .into_iter()
        .zip(US)
        .map(|(r, s)| r.map_err(|e| anyhow!("미국 지표({s}) 조회 실패: {e:#}")))
        .collect::<Result<Vec<_>>>()?;
    let days = UsDays::new(std::array::from_fn(|i| us[i].candles.as_slice()));
    let color = std::io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none();
    let screen = build(stocks, &days, us[0].running)?;
    let text = match o.chart {
        true => chart::render(&screen, color, tty::size().map_or(DEFAULT_WIDTH, |(w, _)| w)),
        false => render(&screen, color),
    };
    print!("{text}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tossinvest_core::date::ymd;

    /// `from`일부터 `to`일 전까지 날마다 조금씩 움직이는 봉
    fn bars(seed: usize, from: usize, to: usize) -> Vec<Candle> {
        let wave = |i: usize| 100.0 + ((i * (seed * 2 + 7)) % 23) as f64 / 10.0 + ((i * i + seed) % 17) as f64 / 20.0;
        (from..to)
            .map(|i| {
                let (o, c) = (wave(i * 2), wave(i * 2 + 1));
                Candle { ts: ymd(i as i64 * 86_400), o, h: o.max(c), l: o.min(c), c, v: 0.0 }
            })
            .collect()
    }

    fn us(to: usize) -> UsDays {
        let s: Vec<_> = (0..4).map(|k| bars(k + 1, 0, to)).collect();
        UsDays::new([&s[0], &s[1], &s[2], &s[3]])
    }

    fn stock(code: &str, candles: Result<Vec<Candle>>) -> Stock {
        Stock { name: code.into(), code: code.into(), candles }
    }

    #[test]
    fn picks_next_open_or_opened_day() {
        let day = |i: i64| ymd(i * 86_400);
        // 한국 499일 마감, 미국 499일 장까지 있음 → 다음 시가
        let s = build(vec![stock("A", Ok(bars(9, 0, 500)))], &us(500), true).unwrap();
        assert_eq!((s.opened, s.prev_date, s.running), (None, day(499), true));
        assert_eq!((s.night.dates, s.lines[0].open), (vec![day(499)], None));
        // 미국은 498일까지 → 499일 시가를 예상과 견줌. B는 499일 봉이 아직 없고, C는 직전 거래일이 빠졌다
        let list = vec![
            stock("A", Ok(bars(9, 0, 500))),
            stock("B", Ok(bars(9, 0, 499))),
            stock("C", Ok(bars(9, 0, 450))),
            stock("D", Ok(bars(9, 300, 500))),
            stock("E", Err(anyhow!("끊김"))),
        ];
        let s = build(list, &us(499), false).unwrap();
        assert_eq!((s.opened, s.prev_date), (Some(day(499)), day(498)));
        assert_eq!(s.night.dates, [day(498)]);
        let (a, b) = (&s.lines[0], &s.lines[1]);
        assert!(a.open.is_some() && b.open.is_none() && a.forecast.gap == b.forecast.gap);
        let skipped: Vec<&str> = s.skipped.iter().map(|x| x.0.as_str()).collect();
        assert_eq!(skipped, ["E", "C", "D"]);
        assert!(build(vec![stock("E", Err(anyhow!("끊김")))], &us(499), false).is_err());
    }
}
