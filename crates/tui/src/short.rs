//! `toss-ticker short <종목...>`: 종목별 공매도. 국내는 일별 거래, 미국은 공매도 잔고

use std::collections::HashMap;

use anyhow::{bail, Context, Result};
use tossinvest_core::short::{average_rate, ShortDay, ShortInterest};
use tossinvest_core::symbol::{fmt_price, is_kr, with_commas};

use crate::finance::cashflow::{parse_symbols, BOLD, DIM, RST};
use crate::finance::netprofit::paint;
use crate::text::{pad, rpad, short};
use crate::valuation_chart::arrow;

const DAYS: usize = 20;
const MAX_DAYS: usize = 100;
/// 비중 막대의 가장 긴 길이
const BAR: usize = 16;

pub const USAGE: &str = "\
사용법: toss-ticker short <종목...> [-d 거래일]

  종목별 공매도를 보여 줍니다. 나라마다 공개되는 자료가 달라 보여 주는 값도 다릅니다.

  국내: 날마다 공매도로 팔린 수량·금액과 비중(그날 거래량 가운데 공매도). 토스 키가 필요합니다.
        그날 값은 저녁에 나옵니다. 기본 20거래일, -d로 1~100거래일.
  미국: 공매도 잔고(빌려 팔고 아직 갚지 않은 주식). 한 달에 두 번만 나오고 1~2주 늦습니다.
        유통 대비 = 잔고 ÷ 유통주식수, 상환일수 = 잔고 ÷ 하루 평균 거래량.
        자료는 야후 파이낸스이고 토스 키가 없어도 됩니다. ETF는 자료가 없습니다.

  국내 비중과 미국 유통 대비 비율은 서로 다른 값이라 견줄 수 없습니다.

  종목: 국내 6자리 코드(005930) 또는 미국 티커(AAPL). 쉼표나 공백으로 여러 개.

  예: toss-ticker short 005930
      toss-ticker short 005930 000660 -d 60
      toss-ticker short GME,TSLA";

#[derive(Debug, PartialEq)]
pub struct Opts {
    pub kr: Vec<String>,
    pub us: Vec<String>,
    pub days: usize,
}

/// "short" 뒤의 인자. 도움말이거나 종목이 없으면 Ok(None)
pub fn parse_args(args: &[String]) -> Result<Option<Opts>> {
    let (mut days, mut rest) = (DAYS, Vec::new());
    let mut it = args.iter();
    while let Some(a) = it.next() {
        if a == "-d" || a == "--days" {
            days = it
                .next()
                .and_then(|v| v.parse().ok())
                .filter(|n| (1..=MAX_DAYS).contains(n))
                .with_context(|| format!("-d에는 1~{MAX_DAYS} 사이의 거래일 수를 적어 주세요"))?;
        } else {
            rest.push(a.clone());
        }
    }
    let Some(symbols) = parse_symbols(&rest, USAGE)? else { return Ok(None) };
    let (kr, us) = symbols.into_iter().partition(|c| is_kr(c));
    Ok(Some(Opts { kr, us, days }))
}

fn commas(s: String) -> String {
    with_commas(&s).unwrap_or(s)
}

/// 원 → 억원. 작은 금액은 소수 한 자리까지
fn eok(v: f64) -> String {
    let v = v / 1e8;
    commas(if v >= 10.0 { format!("{v:.0}") } else { format!("{v:.1}") }) + "억"
}

fn percent(v: Option<f64>) -> String {
    v.map_or("-".into(), |r| format!("{:.2}%", r * 100.0))
}

/// 국내 한 종목의 일별 공매도. `days`는 최신이 먼저, `closes`는 (날짜, 종가)로 오래된 것이 먼저
pub fn render_kr(
    code: &str,
    name: &str,
    days: &[ShortDay],
    closes: &[(String, f64)],
    show: usize,
    color: bool,
) -> Result<String> {
    let Some(last) = days.first() else { bail!("공매도 자료 없음") };
    let (bold, dim, rst) = if color { (BOLD, DIM, RST) } else { ("", "", "") };
    let mut out =
        format!("{bold}{}({code}) 공매도{rst}\n", if name.is_empty() { "".into() } else { format!("{name} ") });
    out += &format!("{}  공매도 비중 {bold}{}{rst}", last.date, percent(last.rate));
    // 받은 날이 모자라면 5일과 20일 평균이 같은 값이 되므로 한 번만 적는다
    let mut used = 1;
    for n in [5, 20] {
        if let Some((avg, len)) = average_rate(days, n).filter(|(_, len)| *len > used) {
            out += &format!("  {len}일 평균 {}", percent(Some(avg)));
            used = len;
        }
    }
    out += "\n\n";
    // 날짜 → (종가, 바로 앞 거래일 종가)
    let price: HashMap<&str, (f64, Option<f64>)> = closes
        .iter()
        .enumerate()
        .map(|(i, (d, c))| (d.as_str(), (*c, i.checked_sub(1).map(|j| closes[j].1))))
        .collect();
    let widths = [11, 10, 14, 11, 9];
    out += &pad("날짜", 10);
    for (h, w) in ["종가", "등락", "공매도량(주)", "거래대금", "비중"].iter().zip(widths) {
        out += &rpad(h, w);
    }
    out += &format!("\n{}\n", "-".repeat(10 + widths.iter().sum::<usize>() + 2 + BAR));
    let shown = &days[..show.min(days.len())];
    let top = shown.iter().filter_map(|d| d.rate).fold(0.0, f64::max);
    for d in shown {
        let p = price.get(d.date.as_str());
        let change = match p.and_then(|(c, prev)| Some((*c, (*prev)?))) {
            Some((c, prev)) => {
                let (text, up) = arrow(prev, c);
                let text = rpad(&text, widths[1]);
                up.map_or(text.clone(), |up| paint(&text, up, color))
            }
            None => rpad("-", widths[1]),
        };
        out += &pad(&d.date, 10);
        out += &rpad(&p.map_or("-".into(), |(c, _)| fmt_price(*c, true)), widths[0]);
        out += &change;
        out += &rpad(&commas(format!("{:.0}", d.volume)), widths[2]);
        out += &rpad(&d.amount.map_or("-".into(), eok), widths[3]);
        out += &rpad(&percent(d.rate), widths[4]);
        if let Some(r) = d.rate.filter(|r| *r > 0.0) {
            out += &format!("  {}", "█".repeat(((r / top * BAR as f64).round() as usize).max(1)));
        }
        out += "\n";
    }
    out +=
        &format!("\n{dim}비중 = 그날 거래량 가운데 공매도로 팔린 수량. 그날 값은 저녁에 나옴. 자료: 토스증권{rst}\n");
    Ok(out)
}

pub struct UsLine {
    pub code: String,
    pub name: String,
    pub data: std::result::Result<ShortInterest, String>,
    /// 자료가 오래되어 지금 잔고로 볼 수 없음
    pub stale: bool,
}

pub fn render_us(lines: &[UsLine], color: bool) -> String {
    let (bold, dim, rst) = if color { (BOLD, DIM, RST) } else { ("", "", "") };
    let mut out = format!("{bold}미국 공매도 잔고{rst}\n\n{}{}", pad("종목", 8), pad("종목명", 19));
    let widths = [15, 11, 10, 10, 12];
    for (h, w) in ["잔고(주)", "직전 대비", "유통 대비", "상환일수", "기준일"].iter().zip(widths) {
        out += &rpad(h, w);
    }
    out += &format!("\n{}\n", "-".repeat(27 + widths.iter().sum::<usize>()));
    for l in lines {
        out += &format!("{}{}", pad(&l.code, 8), pad(&short(&l.name, 18), 19));
        let s = match &l.data {
            Ok(s) => s,
            Err(e) => {
                out += &format!("  ({e})\n");
                continue;
            }
        };
        out += &rpad(&commas(format!("{:.0}", s.shares)), widths[0]);
        out += &match s.prior {
            Some(p) => {
                let (text, up) = arrow(p, s.shares);
                let text = rpad(&text, widths[1]);
                up.map_or(text.clone(), |up| paint(&text, up, color))
            }
            None => rpad("-", widths[1]),
        };
        out += &rpad(&percent(s.of_float), widths[2]);
        out += &rpad(&s.days_to_cover.map_or("-".into(), |d| format!("{d:.1}일")), widths[3]);
        out += &rpad(&s.date, widths[4]);
        out += if l.stale { "  (오래된 자료)\n" } else { "\n" };
    }
    out += &format!("\n{dim}잔고 = 빌려 팔고 아직 갚지 않은 주식. 상환일수 = 잔고 ÷ 하루 평균 거래량{rst}\n");
    out += &format!("{dim}직전 대비는 야후가 함께 주는 약 한 달 전 잔고와 비교. 자료: 야후 파이낸스{rst}\n");
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text::vis_w;

    fn a(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    fn day(date: &str, volume: f64, rate: Option<f64>) -> ShortDay {
        ShortDay { date: date.into(), volume, amount: Some(volume * 80_000.0), rate }
    }

    fn words(t: &str, label: &str) -> Vec<String> {
        a(&t.lines().find(|l| l.starts_with(label)).unwrap().split_whitespace().collect::<Vec<_>>())
    }

    #[test]
    fn args_split_markets() {
        let o = parse_args(&a(&["005930,gme", "-d", "60", "000660"])).unwrap().unwrap();
        assert_eq!(o, Opts { kr: a(&["005930", "000660"]), us: a(&["GME"]), days: 60 });
        assert_eq!(parse_args(&a(&["GME"])).unwrap().unwrap().days, DAYS);
        assert!(parse_args(&[]).unwrap().is_none() && parse_args(&a(&["GME", "--help"])).unwrap().is_none());
        for bad in [&["GME", "-d"][..], &["GME", "-d", "0"], &["GME", "-d", "101"], &["GME", "-x"]] {
            assert!(parse_args(&a(bad)).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn kr_days_join_closes_by_date() {
        let days = [day("2026-07-16", 512_300.0, Some(0.04)), day("2026-07-15", 1_000.0, None)];
        // 공매도가 아직 안 나온 17일 종가는 쓰지 않는다
        let closes = [("2026-07-15".into(), 80_000.0), ("2026-07-16".into(), 84_000.0), ("2026-07-17".into(), 1.0)];
        let t = render_kr("005930", "삼성전자", &days, &closes, 20, false).unwrap();
        assert!(t.starts_with("삼성전자 (005930) 공매도\n2026-07-16  공매도 비중 4.00%\n"), "{t}");
        let bar = "█".repeat(BAR);
        let row = t.lines().filter(|l| l.starts_with("2026-07-16")).nth(1).unwrap();
        let row: Vec<_> = row.split_whitespace().collect();
        assert_eq!(row, ["2026-07-16", "84,000", "▲5.0%", "512,300", "410억", "4.00%", &bar]);
        assert_eq!(words(&t, "2026-07-15"), ["2026-07-15", "80,000", "-", "1,000", "0.8억", "-"]);
        assert!(t.lines().all(|l| vis_w(l) <= 90), "{t}");
        let one = render_kr("005930", "", &days, &[], 1, false).unwrap();
        assert!(!one.contains("2026-07-15"), "{one}");
        assert!(render_kr("005930", "", &[], &closes, 20, false).is_err());
    }

    #[test]
    fn us_rows_and_failures() {
        let s = ShortInterest {
            date: "2026-12-15".into(),
            shares: 45_308_791.0,
            prior: Some(41_054_446.0),
            of_float: Some(0.0973),
            days_to_cover: Some(5.05),
        };
        let line = |code: &str, data, stale| UsLine { code: code.into(), name: "게임스탑".into(), data, stale };
        let t = render_us(&[line("GME", Ok(s.clone()), false), line("SPY", Err("없음".into()), false)], false);
        assert_eq!(words(&t, "GME"), ["GME", "게임스탑", "45,308,791", "▲10.4%", "9.73%", "5.0일", "2026-12-15"]);
        assert!(t.contains("(없음)") && !t.contains('\x1b') && !t.contains("오래된"), "{t}");
        assert!(render_us(&[line("BRK.B", Ok(s), true)], true).contains("오래된 자료"));
    }
}
