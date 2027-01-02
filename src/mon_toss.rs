//! `toss-ticker mon` 실행: 일봉을 받아 몬테카를로 시뮬레이션을 출력. 옵션과 그리기는 `tossinvest-tui`의 `montecarlo`

use std::io::IsTerminal;

use anyhow::{anyhow, Result};
use tossinvest_analytics::montecarlo::{simulate, Model, Params, GARCH_DAYS, MIN_SAMPLES};
use tossinvest_analytics::prob::{default_fee, multiple};
use tossinvest_brokers::auth::TokenCache;
use tossinvest_brokers::candles::fetch_daily_many;
use tossinvest_core::symbol::is_kr;
use tossinvest_tui::montecarlo::{render, Opts, View};

use crate::chart::term_size;

const FETCH_CONCURRENCY: usize = 8;

pub async fn run(o: Opts, mut auth: TokenCache) -> Result<()> {
    let http = tossinvest_core::http::client(tossinvest_core::http::READ_TIMEOUT)?;
    let color = std::io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none();
    let (width, rows) = term_size();
    // 그림 아래의 표와 요약까지 한 화면에 들어오게
    let height = rows.saturating_sub(27).clamp(10, 16);
    // 변동성 예상에는 등락을 뽑는 기간보다 긴 과거가 필요하다
    let want = if o.model == Model::Garch { o.days.max(GARCH_DAYS) } else { o.days } + 1;
    // 이름은 한 번에, 일봉은 종목별로, 둘은 서로 기다리지 않게 동시에 받는다
    let _ = auth.get().await;
    let mut auth_names = auth.fork();
    let (names, daily) = tokio::join!(
        tossinvest_brokers::toss::fetch_names(&http, &mut auth_names, &o.symbols),
        fetch_daily_many(&http, &mut auth, &o.symbols, want, FETCH_CONCURRENCY),
    );
    for (i, (sym, result)) in daily.into_iter().enumerate() {
        let cs = result.map_err(|e| anyhow!("{sym} 일봉 조회 실패: {e}"))?;
        let krw = is_kr(&sym);
        let fee = o.fee.unwrap_or(default_fee(krw));
        let title = format!("{}{sym}", names.get(&sym).map(|n| format!("{n} ")).unwrap_or_default());
        let params = Params {
            days: o.hold,
            paths: o.paths,
            past: o.days,
            model: o.model,
            drift: o.drift,
            target: o.target.map(|t| multiple(t, fee)),
            stop: o.stop.map(|s| multiple(-s, fee)),
            seed: o.seed,
        };
        if i > 0 {
            println!();
        }
        match simulate(&cs, &params) {
            Some(sim) => print!("{}", render(&title, &cs, &sim, &o, &View { width, height, krw, color, fee })),
            None => println!(
                "{title}\n일봉이 {}개뿐이라 시뮬레이션할 수 없습니다 ({}개 이상 필요)",
                cs.len(),
                MIN_SAMPLES + 1
            ),
        }
    }
    Ok(())
}
