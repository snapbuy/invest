//! `toss-ticker vol` 실행: 네이버에서 VIX·코스피·나스닥을 받아 변동성 화면을 출력. 토스 자격증명은 필요 없다
//!
//! 계산은 `tossinvest-analytics`의 `volatility`, 옵션과 그리기는 `tossinvest-tui`의 `volatility`에 있다.

use std::io::IsTerminal;

use anyhow::{bail, Result};
use tossinvest_analytics::volatility::{rolling, HISTORY, YEAR};
use tossinvest_brokers::public::index::{fetch_daily, fetch_vix, KOSPI, NASDAQ, VIX};
use tossinvest_core::candle::Candle;
use tossinvest_core::quotes::Quote;
use tossinvest_tui::volatility::{footer, render_index, render_vix, Opts, View, Vix};

use crate::chart::term_size;

/// 3년치 변동성에 첫 `window`거래일을 더한 기간의 달력 날짜 수. 휴장이 많은 한국도 1거래일이 달력 1.55일을 넘지 않는다
fn calendar_days(window: usize) -> i64 {
    ((HISTORY + window + 1) as f64 * 1.55) as i64
}

/// 일봉에 현재값을 얹는다. 현재값을 못 받았으면 마지막 종가를 쓴다
fn vix(cs: &[Candle], live: Option<Quote>) -> Option<Vix> {
    let mut days: Vec<(&str, f64)> = cs.iter().map(|c| (c.ts.as_str(), c.c)).collect();
    let mut at = format!("{} 종가", days.last()?.0);
    // 시각은 현지 기준이라 앞 10자리가 일봉 날짜와 같은 날짜다
    if let Some((q, date)) = live.as_ref().and_then(|q| Some((q, q.at.get(..10)?))) {
        if days.last().is_some_and(|d| d.0 <= date) {
            days.retain(|d| d.0 != date);
            days.push((date, q.price));
            at =
                if q.open_now { format!("{date} 장중, {}분 지연", q.delay_min) } else { format!("{date} 종가") };
        }
    }
    let year: Vec<f64> = days[days.len().saturating_sub(YEAR)..].iter().map(|d| d.1).collect();
    let now = *year.last()?;
    Some(Vix { now, prev: year.len().checked_sub(2).map(|i| year[i]), year, at })
}

pub async fn run(o: Opts) -> Result<()> {
    let http = tossinvest_core::http::client(tossinvest_core::http::READ_TIMEOUT)?;
    let color = std::io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none();
    let (width, rows) = term_size();
    // 그림 둘과 나머지 줄(14줄)이 한 화면에 들어오게
    let height = (rows.saturating_sub(16) / 2).clamp(6, 12);
    let view = View { width, height, color };
    let days = calendar_days(o.window);
    let (vix_days, vix_now, kospi, nasdaq) = tokio::join!(
        fetch_daily(&http, VIX, 2 * YEAR as i64),
        fetch_vix(&http),
        fetch_daily(&http, KOSPI, days),
        fetch_daily(&http, NASDAQ, days),
    );
    let (mut blocks, mut failed) = (Vec::new(), Vec::new());
    match vix_days {
        Ok(cs) => blocks.extend(vix(&cs, vix_now.ok()).map(|x| render_vix(&x, &view))),
        Err(e) => failed.push(format!("VIX 조회 실패: {e:#}")),
    }
    for (name, cs) in [("코스피", kospi), ("나스닥", nasdaq)] {
        match cs.and_then(|cs| render_index(name, &rolling(&cs, o.window), &o, &view)) {
            Ok(text) => blocks.push(text),
            Err(e) => failed.push(format!("{name} 조회 실패: {e:#}")),
        }
    }
    if blocks.is_empty() {
        bail!("{}", failed.join("\n"));
    }
    print!("{}\n{}", blocks.join("\n"), footer(color));
    for f in failed {
        eprintln!("{f}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn day(ts: &str, c: f64) -> Candle {
        Candle { ts: ts.into(), o: c, h: c, l: c, c, v: 0.0 }
    }

    fn live(at: &str, price: f64, open_now: bool) -> Option<Quote> {
        let v = serde_json::json!({
            "closePrice": price.to_string(), "localTradedAt": at,
            "marketStatus": if open_now { "OPEN" } else { "CLOSE" }, "stockExchangeType": {"delayTime": 15}
        });
        tossinvest_brokers::public::quotes::parse_basic(&v)
    }

    #[test]
    fn live_value_joins_daily_closes() {
        let cs = [day("2026-12-23", 15.7), day("2026-12-24", 14.8)];
        let get = |q| {
            let x = vix(&cs, q).unwrap();
            (x.now, x.prev, x.year.len(), x.at)
        };
        assert_eq!(get(None), (14.8, Some(15.7), 2, "2026-12-24 종가".into()));
        // 같은 날이면 바꾸고, 다음 날이면 더하고, 일봉보다 오래된 값은 버린다
        let same = get(live("2026-12-24T12:00:00-05:00", 16.0, true));
        assert_eq!(same, (16.0, Some(15.7), 2, "2026-12-24 장중, 15분 지연".into()));
        let next = get(live("2026-12-28T16:15:00-05:00", 17.0, false));
        assert_eq!(next, (17.0, Some(14.8), 3, "2026-12-28 종가".into()));
        assert_eq!(get(live("2026-12-22T16:15:00-05:00", 20.0, false)).0, 14.8);
        assert!(vix(&[], None).is_none());
    }
}
