//! `toss-ticker short` 실행: 국내는 토스에서 일별 공매도와 종가를, 미국은 야후에서 공매도 잔고를 받아 출력.
//! 옵션과 표는 `tossinvest-tui`의 `short`

use std::io::IsTerminal;

use anyhow::{bail, Result};
use futures_util::{stream, StreamExt};
use tossinvest_brokers::auth::TokenCache;
use tossinvest_brokers::candles::fetch_daily_cached;
use tossinvest_brokers::public::float::Session;
use tossinvest_brokers::public::naver::fetch_info;
use tossinvest_brokers::short::fetch_days;
use tossinvest_brokers::toss::{fetch_all, fetch_names};
use tossinvest_core::date::ymd;
use tossinvest_tui::short::{render_kr, render_us, Opts, UsLine};

const CONCURRENCY: usize = 4;
/// 평균을 내는 데 필요한 최소 거래일
const MIN_DAYS: usize = 20;
/// 잔고는 보름마다 나오고 1~2주 늦으니, 이보다 오래되면 갱신이 끊긴 것
const STALE_DAYS: i64 = 45;

/// `auth`는 국내 종목이 있을 때만 필요하다
pub async fn run(o: Opts, auth: Option<TokenCache>) -> Result<()> {
    let http = &tossinvest_core::http::client(tossinvest_core::http::READ_TIMEOUT)?;
    let color = std::io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none();
    let (mut blocks, mut failed) = (Vec::new(), Vec::new());
    if let Some(mut auth) = auth {
        let names = fetch_names(http, &mut auth, &o.kr).await;
        let count = o.days.max(MIN_DAYS);
        let list = fetch_all(&mut auth, o.kr.clone(), CONCURRENCY, |code, token| async move {
            let days = fetch_days(http, &token, &code, count).await?;
            // 종가는 곁들이는 자료라 못 받아도 공매도는 보여 준다.
            // 전일 대비를 위해 하루, 공매도가 아직 안 나온 날을 위해 며칠 더 받는다
            let closes = fetch_daily_cached(http, &token, &code, count + 5).await.unwrap_or_default();
            Ok((days, closes))
        })
        .await;
        for (code, r) in list {
            let name = names.get(&code).map_or("", String::as_str);
            let text = r.and_then(|(days, candles)| {
                let closes: Vec<_> =
                    candles.iter().map(|c| (c.ts.get(..10).unwrap_or(&c.ts).to_string(), c.c)).collect();
                render_kr(&code, name, &days, &closes, o.days, color)
            });
            match text {
                Ok(t) => blocks.push(t),
                Err(e) => failed.push(format!("{code}: {e:#}")),
            }
        }
    }
    if !o.us.is_empty() {
        let lines = us_lines(http, &o.us).await;
        if lines.iter().all(|l| l.data.is_err()) {
            failed.extend(lines.iter().filter_map(|l| Some(format!("{}: {}", l.code, l.data.as_ref().err()?))));
        } else {
            blocks.push(render_us(&lines, color));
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

async fn us_lines(http: &reqwest::Client, codes: &[String]) -> Vec<UsLine> {
    let session = &Session::open(http).await.map_err(|e| format!("{e:#}"));
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
    let oldest = &ymd(now - STALE_DAYS * 86_400);
    stream::iter(codes)
        .map(|code| async move {
            let data = async {
                match session {
                    Ok(s) => s.short_interest(http, code).await.map_err(|e| format!("{e:#}")),
                    Err(e) => Err(e.clone()),
                }
            };
            let (info, data) = tokio::join!(fetch_info(http, code), data);
            let stale = data.as_ref().is_ok_and(|s| s.date < *oldest);
            UsLine { code: code.clone(), name: info.name, data, stale }
        })
        .buffered(CONCURRENCY)
        .collect()
        .await
}
