//! 신호·σ 계산에 쓸 일봉 조회 (strategy.rs와 sigma.rs가 같이 쓴다)

use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::Result;
use tossinvest_analytics::strategy::completed;
use tossinvest_brokers::candles::{fetch_daily, Candle};

use crate::api::Api;

fn now_secs() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or_default()
}

/// 신호 계산용 일봉 (오래된 봉이 먼저). 기본은 오늘(진행 중일 수 있는) 봉을 뺀다
pub async fn signal_candles(api: &mut Api, symbol: &str, count: usize, include_today: bool) -> Result<Vec<Candle>> {
    let cs = fetch_daily(&api.http, &mut api.auth, symbol, count + 1).await?;
    Ok(if include_today { cs } else { completed(cs, now_secs()) })
}
