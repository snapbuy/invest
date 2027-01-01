//! `toss-ticker evt` 실행: 야후에서 수정 종가를, 네이버에서 국내 공시를 받아 유난했던 구간과 이벤트 스터디를 출력.
//! 토스 자격증명은 필요 없다
//!
//! 계산은 `tossinvest-analytics`의 `evt`, 옵션과 화면은 `tossinvest-tui`의 `evt`에 있다.

use std::io::{IsTerminal, Write};

use anyhow::{anyhow, Result};
use tossinvest_analytics::evt::{align, ESTIMATION, GAP};
use tossinvest_brokers::public::adjusted::{fetch_daily, fetch_first};
use tossinvest_brokers::public::disclosure::fetch_disclosures;
use tossinvest_brokers::public::naver::fetch_info;
use tossinvest_brokers::public::yahoo::yahoo_symbols;
use tossinvest_core::symbol::is_kr;
use tossinvest_tui::evt::{footer, pick, prompt, screen, Input, Opts, Pick};
use tossinvest_tui::evt_detail::Opts as DetailOpts;

use crate::beta::calendar_days;

pub async fn run(o: Opts) -> Result<()> {
    let http = &tossinvest_core::http::client(tossinvest_core::http::READ_TIMEOUT)?;
    let color = std::io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none();
    let info = fetch_info(http, &o.code).await;
    // 기간 첫날의 사건도 검정할 수 있게 그 앞의 자료까지 받는다
    let span = calendar_days(o.days + ESTIMATION + GAP);
    let (symbols, base) = (yahoo_symbols(&o.code, info.kosdaq), o.market.symbol(o.market.base));
    let (stock, market) = tokio::join!(fetch_first(http, &symbols, span), fetch_daily(http, &base, span));
    let stock = stock.map_err(|e| anyhow!("{} 일봉 조회 실패: {e:#}", o.code))?;
    let market = market.map_err(|e| anyhow!("시장 기준({}) 일봉 조회 실패: {e:#}", o.market.base_name))?;
    let data = align(&stock, &market).ok_or_else(|| anyhow!("{} 일봉이 모자랍니다", o.code))?;
    let from = &data.dates[data.dates.len().saturating_sub(o.days)];
    let disclosures = if is_kr(&o.code) {
        Some(fetch_disclosures(http, &o.code, from).await.map_err(|e| format!("{e:#}")))
    } else {
        None
    };
    let hint = disclosures.is_none() && o.events.is_empty();
    let (text, jumps) = screen(&Input { name: &info.name, opts: &o, data: &data, disclosures }, color)?;
    print!("{text}{}", footer(hint, color));
    crate::evt_detail::remember(&o.code, &jumps);
    // 파이프나 파일로 내보낼 때는 묻지 않는다
    if !jumps.is_empty() && std::io::stdin().is_terminal() && std::io::stdout().is_terminal() {
        browse(&o.code, &jumps).await?;
    }
    Ok(())
}

/// "크게 움직인 날"의 번호를 받아 그날의 `evt detail` 화면을 보여 준다. 그냥 Enter를 누르면 끝난다
async fn browse(code: &str, jumps: &[String]) -> Result<()> {
    let mut again = false;
    loop {
        print!("{}", prompt(jumps, again));
        std::io::stdout().flush()?;
        let Some(answer) = read_line().await? else {
            println!();
            return Ok(());
        };
        match pick(&answer, jumps) {
            Pick::Quit => return Ok(()),
            Pick::Unknown => println!("목록에 있는 번호를 적어 주세요."),
            Pick::Dates(dates) => {
                println!();
                // 한 날을 받지 못해도 다른 날은 볼 수 있게 이어 간다
                if let Err(e) = crate::evt_detail::run(DetailOpts { code: Some(code.to_string()), dates }).await {
                    eprintln!("오류: {e:#}");
                }
                again = true;
            }
        }
    }
}

/// 한 줄 입력. 입력이 끝났으면(Ctrl-D) `None`.
/// tokio의 표준입력은 Ctrl-C를 눌러도 Enter를 칠 때까지 프로그램이 끝나지 않아 따로 스레드를 쓴다
async fn read_line() -> Result<Option<String>> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    std::thread::spawn(move || {
        let mut line = String::new();
        let read = std::io::stdin().read_line(&mut line);
        let _ = tx.send(read.map(|n| (n > 0).then_some(line)));
    });
    Ok(rx.await??)
}
