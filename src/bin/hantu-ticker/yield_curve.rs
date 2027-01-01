//! `hantu-ticker bond [종목...] yc` 실행: 국고채 지표금리는 네이버에서, 적은 종목의 수익률은 한국투자증권에서
//! 받아 곡선을 한 번 그린다. 그리기는 `tossinvest-tui`의 `yield_curve`

use std::io::IsTerminal;

use anyhow::Result;
use tossinvest_brokers::kis::{fetch_bonds, load_keys, Kis};
use tossinvest_brokers::public::bond::fetch_treasury_yields;
use tossinvest_core::bond::{treasury_yield, years_between, Bond, BondLevel};
use tossinvest_core::date::kst_ymd;
use tossinvest_tui::bond::Opts;
use tossinvest_tui::book_box;
use tossinvest_tui::yield_curve::{render, Mark, Source};

/// 종목을 적지 않으면 한국투자증권 키가 없어도 된다
pub async fn run(o: Opts) -> Result<()> {
    let http = tossinvest_core::http::client(tossinvest_core::http::READ_TIMEOUT)?;
    let today = kst_ymd(0);
    let mut marks: Vec<Mark> = Vec::new();
    if !o.words.is_empty() {
        let keys = load_keys()?;
        let picked = super::bond::choose(&fetch_bonds(&http).await?, &o.words, &today)?;
        let mut kis = Kis::new(http.clone(), keys);
        for bond in picked {
            marks.push(mark(&mut kis, bond, &today).await);
        }
    }
    let curve = fetch_treasury_yields(&http).await?;

    let color = std::io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none();
    let text = render(&curve, &marks, &today, book_box::term_size());
    print!("{}", if color { text } else { super::plain(&text) });
    Ok(())
}

/// 수익률은 체결, 매도·매수 1호가의 가운데, 마지막 가격으로 계산한 값(국고채만) 순으로 찾는다
async fn mark(kis: &mut Kis, bond: Bond, today: &str) -> Mark {
    let years = years_between(today, &bond.matures).filter(|_| !bond.matures.starts_with("9999"));
    let mut m = Mark { bond, years, ..Default::default() };
    let got = async {
        let price = kis.price(&m.bond.code).await?;
        if m.bond.name.is_empty() {
            m.bond.name = price.name;
        }
        m.yld = price.yld.map(|y| (y, Source::Trade));
        if m.yld.is_none() {
            let book = kis.book(&m.bond.code).await?;
            let best = |side: &[BondLevel]| side.first().and_then(|l| l.yld);
            let mid = best(&book.asks).zip(best(&book.bids)).map(|(a, b)| ((a + b) / 2.0, Source::Quote));
            let last = || treasury_yield(&m.bond, price.price.or(price.prev_close)?, today);
            m.yld = mid.or_else(|| Some((last()?, Source::LastPrice)));
        }
        anyhow::Ok(())
    }
    .await;
    m.error = got.err().map(|e| format!("{e:#}"));
    m
}
