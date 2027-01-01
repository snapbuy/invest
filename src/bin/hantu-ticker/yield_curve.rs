//! `hantu-ticker bond [종목...] yc` 실행: 국고채와 적은 종목의 수익률을 받아 곡선을 한 번 그린다.
//! 그리기는 `tossinvest-tui`의 `yield_curve`

use std::io::IsTerminal;

use anyhow::{bail, Result};
use tossinvest_brokers::kis::{fetch_bonds, Kis};
use tossinvest_core::bond::{latest_treasuries, one_year_treasury, years_between, Bond};
use tossinvest_core::date::kst_ymd;
use tossinvest_tui::bond::Opts;
use tossinvest_tui::book_box;
use tossinvest_tui::yield_curve::{render, Point};

/// 새로 발행하는 국고채의 만기 (년). 1년은 만기가 1년쯤 남은 옛 국고채로 채운다
const TENORS: [u32; 7] = [2, 3, 5, 10, 20, 30, 50];

pub async fn run(o: Opts, keys: (String, String)) -> Result<()> {
    let http = tossinvest_core::http::client(tossinvest_core::http::READ_TIMEOUT)?;
    let today = kst_ymd(0);
    let all = fetch_bonds(&http).await?;
    let picked = if o.words.is_empty() { Vec::new() } else { super::bond::choose(&all, &o.words, &today)? };
    let mut kis = Kis::new(http, keys);

    let mut curve: Vec<Point> = Vec::new();
    for (tenor, bond) in curve_bonds(&all, &today) {
        let got = point(&mut kis, bond, tenor, &today).await;
        // 첫 종목부터 안 되면 키나 네트워크 문제라 나머지를 묻지 않는다
        if let (true, Some(e)) = (curve.is_empty(), &got.error) {
            bail!("{e}");
        }
        curve.push(got);
    }
    let mut marks: Vec<Point> = Vec::new();
    for bond in picked {
        // 곡선에 이미 있는 국고채는 다시 묻지 않는다
        marks.push(match curve.iter().find(|p| p.bond.code == bond.code) {
            Some(p) => p.clone(),
            None => point(&mut kis, bond, 0, &today).await,
        });
    }
    curve.sort_by(|a, b| a.years.total_cmp(&b.years));

    let color = std::io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none();
    let text = render(&curve, &marks, &today, &book_box::now_hms(), book_box::term_size())?;
    print!("{}", if color { text } else { super::plain(&text) });
    Ok(())
}

fn curve_bonds(all: &[Bond], today: &str) -> Vec<(u32, Bond)> {
    let newest = TENORS.iter().filter_map(|t| Some((*t, latest_treasuries(all, &[*t], today).pop()?)));
    let mut out: Vec<(u32, Bond)> = one_year_treasury(all, today).map(|b| (1, b)).into_iter().collect();
    for (tenor, bond) in newest {
        if !out.iter().any(|(_, b)| *b == bond) {
            out.push((tenor, bond));
        }
    }
    out
}

/// 현재가의 수익률. 없으면 매도·매수 1호가 수익률의 가운데
async fn point(kis: &mut Kis, bond: Bond, tenor: u32, today: &str) -> Point {
    let years = years_between(today, &bond.matures).filter(|_| !bond.matures.starts_with("9999")).unwrap_or(0.0);
    let mut p = Point { bond, tenor, years, ..Default::default() };
    let got = async {
        let price = kis.price(&p.bond.code).await?;
        if p.bond.name.is_empty() {
            p.bond.name = price.name;
        }
        p.yld = price.yld;
        if p.yld.is_none() {
            let book = kis.book(&p.bond.code).await?;
            let best = |side: &[tossinvest_core::bond::BondLevel]| side.first().and_then(|l| l.yld);
            p.yld = best(&book.asks).zip(best(&book.bids)).map(|(a, b)| (a + b) / 2.0);
            p.quoted = p.yld.is_some();
        }
        anyhow::Ok(())
    }
    .await;
    p.error = got.err().map(|e| format!("{e:#}"));
    p
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn curve_has_an_old_one_year_bond_and_the_newest_of_each_tenor() {
        let bond = |name: &str, issued: &str, matures: &str| Bond {
            name: name.into(),
            listed: issued.into(),
            issued: issued.into(),
            matures: matures.into(),
            ..Default::default()
        };
        let all = [
            bond("국고03250-3606(26-5)", "20260610", "20360610"),
            bond("국고03000-3512(25-11)", "20251210", "20351210"),
            bond("국고01500-2712(22-13)", "20221210", "20271210"),
            bond("국고03000-7609(26-9)", "20260910", "20760910"),
        ];
        let got = curve_bonds(&all, "20270101");
        assert_eq!(got.iter().map(|(t, _)| *t).collect::<Vec<_>>(), [1, 10, 50]);
        assert_eq!(got[1].1, all[0]);
    }
}
