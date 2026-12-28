//! `toss-ticker wt` 실행: 일봉을 받아 변동성 목표 비중 표를 출력. 주문은 하지 않는다
//!
//! 계산은 `tossinvest-analytics`의 `weight`, 옵션과 표는 `tossinvest-tui`의 `weight`에 있다.

use std::io::IsTerminal;

use anyhow::Result;
use tossinvest_analytics::strategy::completed;
use tossinvest_analytics::volatility::WINDOW;
use tossinvest_analytics::weight::from_candles;
use tossinvest_brokers::auth::TokenCache;
use tossinvest_brokers::candles::fetch_daily_many;
use tossinvest_tui::weight::{render, Line, Opts};

const FETCH_CONCURRENCY: usize = 8;

pub async fn run(o: Opts, mut auth: TokenCache) -> Result<()> {
    let http = tossinvest_core::http::client(tossinvest_core::http::READ_TIMEOUT)?;
    let _ = auth.get().await;
    let mut auth_names = auth.fork();
    // 끝난 봉 21개가 필요하고, 오늘 봉이 섞여 있으면 하나 빠지므로 하나 더 받는다
    let (names, daily) = tokio::join!(
        tossinvest_brokers::toss::fetch_names(&http, &mut auth_names, &o.symbols),
        fetch_daily_many(&http, &mut auth, &o.symbols, WINDOW + 2, FETCH_CONCURRENCY),
    );
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
    let mut lines = Vec::new();
    for (code, result) in daily {
        let weight = result.map_err(|e| format!("일봉 조회 실패: {e:#}")).and_then(|cs| {
            let cs = completed(cs, now);
            from_candles(&cs, o.limit).ok_or_else(|| format!("끝난 일봉 {}개로는 변동성 계산 불가", cs.len()))
        });
        lines.push(Line { name: names.get(&code).cloned().unwrap_or_default(), code, weight });
    }
    let color = std::io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none();
    print!("{}", render(&lines, o.limit, color));
    Ok(())
}
