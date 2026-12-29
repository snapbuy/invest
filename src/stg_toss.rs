//! `toss-ticker stg` 실행: 일봉을 받아 매매 전략의 신호나 백테스트 표를 출력. 주문은 하지 않는다
//!
//! 전략은 `tossinvest-analytics`의 `rules`, 옵션과 표는 `tossinvest-tui`의 `strategy`에 있다.

use std::io::IsTerminal;

use anyhow::Result;
use tossinvest_analytics::strategy::completed;
use tossinvest_brokers::auth::TokenCache;
use tossinvest_brokers::candles::fetch_daily_many;
use tossinvest_tui::strategy::{render_backtest, render_list, render_signals, Body, Mode, Opts, Report};

const FETCH_CONCURRENCY: usize = 8;

fn color() -> bool {
    std::io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none()
}

pub fn list(o: &Opts) {
    print!("{}", render_list(&o.picks, color()));
}

pub async fn run(o: Opts, mut auth: TokenCache) -> Result<()> {
    let http = tossinvest_core::http::client(tossinvest_core::http::READ_TIMEOUT)?;
    let _ = auth.get().await;
    let mut auth_names = auth.fork();
    // 오늘 봉이 섞여 있으면 하나 빠지므로 하나 더 받는다
    let (names, daily) = tokio::join!(
        tossinvest_brokers::toss::fetch_names(&http, &mut auth_names, &o.symbols),
        fetch_daily_many(&http, &mut auth, &o.symbols, o.candles() + 1, FETCH_CONCURRENCY),
    );
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
    let reports: Vec<Report> = daily
        .into_iter()
        .map(|(code, result)| {
            let body =
                result.map_err(|e| format!("일봉 조회 실패: {e:#}")).and_then(|cs| Body::new(&completed(cs, now), &o));
            Report { name: names.get(&code).cloned().unwrap_or_default(), code, body }
        })
        .collect();
    let render = if o.mode == Mode::Backtest { render_backtest } else { render_signals };
    print!("{}", render(&reports, &o, color()));
    Ok(())
}
