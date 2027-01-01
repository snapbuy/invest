//! `hantu-ticker bond [종목...] yc` 실행: 국고채 지표금리는 네이버에서, 적은 종목의 수익률은 한국투자증권에서
//! 받아 곡선을 몇 초마다 다시 그린다. 그리기는 `tossinvest-tui`의 `yield_curve`

use std::io::IsTerminal;
use std::time::Duration;

use anyhow::Result;
use tokio::time::{interval, Instant, MissedTickBehavior};
use tossinvest_brokers::kis::{fetch_bonds, load_keys, Kis};
use tossinvest_brokers::public::bond::fetch_treasury_yields;
use tossinvest_core::bond::{index_treasuries, treasury_yield, years_between, BondLevel};
use tossinvest_core::date::kst_ymd;
use tossinvest_tui::bond::Opts;
use tossinvest_tui::book_box;
use tossinvest_tui::yield_curve::{render, Mark, Source};

/// 공개 사이트인 네이버에는 이보다 자주 묻지 않는다
const CURVE_EVERY: Duration = Duration::from_secs(10);

/// 종목을 적지 않으면 한국투자증권 키가 없어도 된다
pub async fn run(o: Opts) -> Result<()> {
    let http = tossinvest_core::http::client(tossinvest_core::http::READ_TIMEOUT)?;
    let mut marks: Vec<Mark> = Vec::new();
    let mut kis = None;
    if !o.words.is_empty() {
        let keys = load_keys()?;
        let (all, today) = (fetch_bonds(&http).await?, kst_ymd(0));
        let index = index_treasuries(&all, &today);
        let tenor = |code: &str| index.iter().find(|(_, b)| b.code == code).map(|(t, _)| *t);
        marks = super::bond::choose(&all, &o.words, &today)?
            .into_iter()
            .map(|bond| Mark { index: tenor(&bond.code), bond, ..Default::default() })
            .collect();
        kis = Some(Kis::new(http.clone(), keys));
    }
    let mut curve = fetch_treasury_yields(&http).await?;
    let mut asked = Instant::now();
    refresh(&mut kis, &mut marks).await;

    if !super::bond::is_live(&o) {
        let text = render(&curve, &marks, &kst_ymd(0), None, book_box::term_size());
        let color = std::io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none();
        print!("{}", if color { text } else { super::plain(&text) });
        return Ok(());
    }

    // 종목이 없으면 바뀔 것이 곡선뿐이다
    let every = Duration::from_secs(o.every);
    let every = if marks.is_empty() { every.max(CURVE_EVERY) } else { every };
    let mut tick = interval(every);
    tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
    tick.tick().await;
    print!("\x1b[2J\x1b[?25l");
    let mut failed = false;
    loop {
        let size = book_box::term_size();
        let note = if failed { " · 곡선 갱신 실패, 앞서 받은 값" } else { "" };
        let status = format!("{} 확인{note} · {}초마다 갱신 · Ctrl-C 종료", book_box::now_hms(), every.as_secs());
        book_box::draw(&render(&curve, &marks, &kst_ymd(0), Some(&status), size), size);
        tick.tick().await;
        let new_curve = async {
            // 틱이 조금 이르게 와도 한 번을 거르지 않게 여유를 둔다
            if asked.elapsed() + Duration::from_millis(500) < CURVE_EVERY {
                return None;
            }
            asked = Instant::now();
            Some(fetch_treasury_yields(&http).await)
        };
        match tokio::join!(new_curve, refresh(&mut kis, &mut marks)).0 {
            Some(Ok(c)) => (curve, failed) = (c, false),
            Some(Err(_)) => failed = true,
            None => {}
        }
    }
}

/// 조회에 실패한 종목은 앞서 받은 값을 그대로 두고 이유만 적는다
async fn refresh(kis: &mut Option<Kis>, marks: &mut [Mark]) {
    let Some(kis) = kis else { return };
    let today = kst_ymd(0);
    for m in marks {
        m.years = years_between(&today, &m.bond.matures).filter(|_| !m.bond.matures.starts_with("9999"));
        m.error = update(kis, m, &today).await.err().map(|e| format!("{e:#}"));
    }
}

/// 수익률은 체결, 매도·매수 1호가의 가운데, 마지막 가격으로 계산한 값(국고채만) 순으로 찾는다
async fn update(kis: &mut Kis, m: &mut Mark, today: &str) -> Result<()> {
    let price = kis.price(&m.bond.code).await?;
    if m.bond.name.is_empty() {
        m.bond.name = price.name;
    }
    m.yld = match price.yld {
        Some(y) => Some((y, Source::Trade)),
        None => {
            let book = kis.book(&m.bond.code).await?;
            let best = |side: &[BondLevel]| side.first().and_then(|l| l.yld);
            let mid = best(&book.asks).zip(best(&book.bids)).map(|(a, b)| ((a + b) / 2.0, Source::Quote));
            let last = || treasury_yield(&m.bond, price.price.or(price.prev_close)?, today);
            mid.or_else(|| Some((last()?, Source::LastPrice)))
        }
    };
    Ok(())
}
