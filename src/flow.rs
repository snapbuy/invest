//! `toss-ticker flow` 실행: 종목은 토스(키가 없거나 실패하면 네이버), 시장 전체는 네이버에서 투자자별 순매수를 받아 출력.
//! 옵션과 표는 `tossinvest-tui`의 `flow`

use std::collections::HashMap;
use std::io::IsTerminal;

use anyhow::{bail, Result};
use futures_util::{stream, StreamExt};
use tossinvest_brokers::auth::TokenCache;
use tossinvest_brokers::candles::fetch_daily_cached;
use tossinvest_brokers::public::flow::{fetch_market, fetch_stock};
use tossinvest_brokers::public::naver::fetch_info;
use tossinvest_brokers::toss::{fetch_all, fetch_names};
use tossinvest_core::date::{market_offset, ymd};
use tossinvest_core::flow::FlowDay;
use tossinvest_tui::flow::{render, Opts, Table};

const CONCURRENCY: usize = 4;
/// 20일 합계를 내는 데 필요한 거래일. 오늘 잠정치 하루를 더한다
const MIN_DAYS: usize = 21;
const MARKETS: [(&str, &str); 2] = [("KOSPI", "코스피"), ("KOSDAQ", "코스닥")];

type Data = (Vec<FlowDay>, Vec<(String, f64)>);

/// `auth`가 없으면 네이버만 쓴다
pub async fn run(o: Opts, auth: Option<TokenCache>) -> Result<()> {
    let http = &tossinvest_core::http::client(tossinvest_core::http::READ_TIMEOUT)?;
    let color = std::io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none();
    let count = (o.days + 1).max(MIN_DAYS);
    let (mut blocks, mut failed) = (Vec::new(), Vec::new());
    let mut add = |label: &str, data: Result<Data>, market: bool, title: &str, source: &str| {
        let text = data.and_then(|(days, closes)| {
            render(&Table { title, days: &days, closes: &closes, market, source }, o.days, color)
        });
        match text {
            Ok(t) => blocks.push(t),
            Err(e) => failed.push(format!("{label}: {e:#}")),
        }
    };
    if o.symbols.is_empty() {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
        let today = &ymd(now + market_offset(true, now));
        let get = |i: usize| fetch_market(http, MARKETS[i].0, count, today);
        let (kospi, kosdaq) = tokio::join!(get(0), get(1));
        for ((_, name), data) in MARKETS.iter().zip([kospi, kosdaq]) {
            add(name, data, true, name, "네이버 증권");
        }
    } else {
        let (mut toss, names) = match auth {
            Some(auth) => from_toss(http, auth, &o.symbols, count).await,
            None => Default::default(),
        };
        // 토스에서 못 받은 종목만 네이버에서 받는다
        let missing: Vec<&String> = o.symbols.iter().filter(|c| !toss.contains_key(*c)).collect();
        let mut naver: HashMap<&String, _> = stream::iter(missing)
            .map(|code| async move {
                let (info, data) = tokio::join!(fetch_info(http, code), fetch_stock(http, code, count));
                (code, (info.name, data))
            })
            .buffered(CONCURRENCY)
            .collect()
            .await;
        for code in &o.symbols {
            let (name, data, source) = match (toss.remove(code), naver.remove(code)) {
                (Some(data), _) => (names.get(code).cloned().unwrap_or_default(), Ok(data), "토스증권"),
                (None, Some((name, data))) => (name, data, "네이버 증권 (끝난 날만)"),
                (None, None) => continue,
            };
            let title = if name.is_empty() { code.clone() } else { format!("{name} ({code})") };
            add(code, data, false, &title, source);
        }
    }
    if blocks.is_empty() {
        bail!("{}", failed.join("\n"));
    }
    print!("{}", blocks.join(&format!("\n{}\n\n", "═".repeat(77))));
    for f in failed {
        eprintln!("{f}");
    }
    Ok(())
}

/// 토스에서 받은 종목별 자료와 종목명. 실패한 종목은 까닭을 알리고 뺀다
async fn from_toss(
    http: &reqwest::Client,
    mut auth: TokenCache,
    symbols: &[String],
    count: usize,
) -> (HashMap<String, Data>, HashMap<String, String>) {
    let list = fetch_all(&mut auth, symbols.to_vec(), CONCURRENCY, |code, token| async move {
        let days = tossinvest_brokers::flow::fetch_days(http, &token, &code, count).await?;
        // 종가는 곁들이는 자료라 못 받아도 수급은 보여 준다. 전일 대비를 위해 하루 더 받는다
        let closes = fetch_daily_cached(http, &token, &code, count + 1).await.unwrap_or_default();
        let closes = closes.iter().map(|c| (c.ts.get(..10).unwrap_or(&c.ts).to_string(), c.c)).collect();
        Ok((days, closes))
    })
    .await;
    let mut got = HashMap::new();
    for (code, r) in list {
        match r {
            Ok((days, _)) if days.is_empty() => {}
            Ok(data) => _ = got.insert(code, data),
            Err(e) => eprintln!("{code}: 토스에서 받지 못해 네이버 자료로 보여 줍니다 ({e:#})"),
        }
    }
    let names = if got.is_empty() { HashMap::new() } else { fetch_names(http, &mut auth, symbols).await };
    (got, names)
}
