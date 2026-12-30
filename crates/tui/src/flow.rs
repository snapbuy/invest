//! `toss-ticker flow [종목...]`: 외국인·기관·개인 순매수. 종목이 없으면 코스피와 코스닥 전체

use std::collections::HashMap;

use anyhow::{bail, Context, Result};
use tossinvest_core::flow::{detail_sums, streak, FlowDay};
use tossinvest_core::symbol::{fmt_price, is_kr, with_commas};

use crate::finance::cashflow::{parse_symbols, BOLD, DIM, RST};
use crate::finance::netprofit::paint;
use crate::text::{pad, rpad};
use crate::valuation_chart::arrow;

const DAYS: usize = 20;
const MAX_DAYS: usize = 100;

pub const USAGE: &str = "\
사용법: toss-ticker flow [종목...] [-d 거래일]

  외국인·기관·개인이 하루 동안 산 것에서 판 것을 뺀 순매수를 보여 줍니다. 국내만 됩니다.
  +(빨강)는 순매수, -(파랑)는 순매도입니다. 기본 20거래일, -d로 1~100거래일.

  종목 없이: 코스피와 코스닥 전체 (억원). 장중에는 그때까지의 값이 나옵니다. 토스 키가 없어도 됩니다.
  종목:      그 종목의 순매수 수량 (주)과 외국인 보유율.
             토스 키가 있으면 장중 잠정치와 기관 내역(연기금, 투신 등)이 함께 나오고,
             없으면 네이버 증권에서 끝난 날의 값만 받습니다.

  '잠정'이 붙은 날은 아직 값이 바뀔 수 있어 합계와 연속 일수에서 뺍니다.

  종목: 국내 6자리 코드(005930). 쉼표나 공백으로 여러 개.

  예: toss-ticker flow
      toss-ticker flow 005930
      toss-ticker flow 005930 000660 -d 60";

#[derive(Debug, PartialEq)]
pub struct Opts {
    /// 비었으면 시장 전체
    pub symbols: Vec<String>,
    pub days: usize,
}

/// "flow" 뒤의 인자. 도움말이면 Ok(None)
pub fn parse_args(args: &[String]) -> Result<Option<Opts>> {
    if args.iter().any(|a| a == "-h" || a == "--help") {
        return Ok(None);
    }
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
    let symbols = parse_symbols(&rest, USAGE)?.unwrap_or_default();
    if let Some(us) = symbols.iter().find(|c| !is_kr(c)) {
        bail!("{us}: 외국인·기관 수급은 국내 종목만 나옵니다 (예: toss-ticker flow 005930)");
    }
    Ok(Some(Opts { symbols, days }))
}

/// 부호를 붙인 정수. 0은 부호 없이
fn signed(v: f64) -> String {
    let s = format!("{:.0}", v.abs());
    let s = with_commas(&s).unwrap_or(s);
    match s.as_str() {
        "0" => s,
        _ if v > 0.0 => format!("+{s}"),
        _ => format!("-{s}"),
    }
}

/// 색을 입힌 순매수 칸
fn cell(v: Option<f64>, w: usize, color: bool) -> String {
    let Some(v) = v else { return rpad("-", w) };
    let text = rpad(&signed(v), w);
    if v == 0.0 {
        text
    } else {
        paint(&text, v > 0.0, color)
    }
}

fn streak_text(values: impl Iterator<Item = f64>, color: bool) -> String {
    match streak(values) {
        0 => "보합".into(),
        n => {
            let side = if n > 0 { "순매수" } else { "순매도" };
            let days = if n.abs() == 1 { String::new() } else { format!("{}일 연속 ", n.abs()) };
            paint(&format!("{days}{side}"), n > 0, color)
        }
    }
}

/// 표 하나에 그릴 자료
pub struct Table<'a> {
    /// "삼성전자 (005930)", "코스피"
    pub title: &'a str,
    /// 최신이 먼저
    pub days: &'a [FlowDay],
    /// (날짜, 종가), 오래된 것이 먼저
    pub closes: &'a [(String, f64)],
    /// 시장 전체(억원)면 true, 종목(주)이면 false
    pub market: bool,
    pub source: &'a str,
}

/// `show`: 표에 적을 거래일
pub fn render(t: &Table, show: usize, color: bool) -> Result<String> {
    if t.days.is_empty() {
        bail!("수급 자료 없음");
    }
    let (bold, dim, rst) = if color { (BOLD, DIM, RST) } else { ("", "", "") };
    let unit = if t.market { "억원" } else { "주" };
    let mut out = format!("{bold}{} 외국인·기관 수급{rst}  (순매수, {unit})\n", t.title);
    // 잠정치는 저녁에 바뀌므로 합계와 연속 일수는 확정된 날만으로 낸다
    let done: Vec<&FlowDay> = t.days.iter().filter(|d| !d.interim).collect();
    if let Some(last) = done.first() {
        let foreigner = streak_text(done.iter().map(|d| d.foreigner), color);
        let institution = streak_text(done.iter().map(|d| d.institution), color);
        out += &format!("{}까지  외국인 {foreigner}  기관 {institution}\n", last.date);
    }

    // 날짜 → (종가, 바로 앞 거래일 종가)
    let price: HashMap<&str, (f64, Option<f64>)> = t
        .closes
        .iter()
        .enumerate()
        .map(|(i, (d, c))| (d.as_str(), (*c, i.checked_sub(1).map(|j| t.closes[j].1))))
        .collect();
    let rates = t.days.iter().any(|d| d.foreign_rate.is_some());
    let (first, prices, net) = (16, [10, 9], 14);
    let head = |label: &str, cols: [&str; 2]| {
        let mut s = pad(label, first) + &rpad(cols[0], prices[0]) + &rpad(cols[1], prices[1]);
        for h in ["외국인", "기관", "개인"] {
            s += &rpad(h, net);
        }
        s
    };
    let width = first + prices.iter().sum::<usize>() + net * 3 + if rates { 12 } else { 0 };
    let line = "-".repeat(width);
    out += &format!(
        "\n{}{}\n{line}\n",
        head("날짜", ["종가", "등락"]),
        if rates { rpad("외국인보유", 12) } else { "".into() }
    );
    for d in &t.days[..show.min(t.days.len())] {
        let p = price.get(d.date.as_str());
        out += &pad(&format!("{}{}", d.date, if d.interim { " 잠정" } else { "" }), first);
        let close = |c: f64| if t.market { with_commas(&format!("{c:.2}")) } else { Some(fmt_price(c, true)) };
        out += &rpad(&p.and_then(|(c, _)| close(*c)).unwrap_or("-".into()), prices[0]);
        out += &match p.and_then(|(c, prev)| Some((*c, (*prev)?))) {
            Some((c, prev)) => {
                let (text, up) = arrow(prev, c);
                let text = rpad(&text, prices[1]);
                up.map_or(text.clone(), |up| paint(&text, up, color))
            }
            None => rpad("-", prices[1]),
        };
        for v in [Some(d.foreigner), Some(d.institution), d.individual] {
            out += &cell(v, net, color);
        }
        if rates {
            out += &rpad(&d.foreign_rate.map_or("-".into(), |r| format!("{:.2}%", r * 100.0)), 12);
        }
        out += "\n";
    }

    // 5일·20일과 보고 있는 기간의 합계. 받은 날이 모자라면 같은 줄이 되풀이되므로 한 번만 적는다
    out += &format!("{line}\n");
    let mut spans = vec![5, 20, show];
    spans.sort_unstable();
    let mut used = 1;
    for n in spans {
        let part = &done[..n.min(done.len())];
        if part.len() <= used {
            continue;
        }
        used = part.len();
        out += &pad(&format!("{used}일 합계"), first + prices.iter().sum::<usize>());
        let individual = part.iter().map(|d| d.individual).sum::<Option<f64>>();
        for v in
            [Some(part.iter().map(|d| d.foreigner).sum()), Some(part.iter().map(|d| d.institution).sum()), individual]
        {
            out += &cell(v, net, color);
        }
        out += "\n";
    }

    let final_days: Vec<FlowDay> = done.iter().take(show).map(|d| (*d).clone()).collect();
    let details = detail_sums(&final_days);
    if !details.is_empty() {
        let latest = &final_days[0];
        out += &format!("\n{bold}기관 내역{rst}\n{}{}", pad("", first), rpad(latest.date.get(5..).unwrap_or(""), net));
        out += &format!("{}\n", rpad(&format!("{}일 합계", final_days.len()), net));
        for (name, sum) in details {
            let today = latest.detail.iter().find(|(n, _)| *n == name).map(|(_, v)| *v);
            out += &format!("{}{}{}\n", pad(name, first), cell(today, net, color), cell(Some(sum), net, color));
        }
    }
    let interim = if t.days.iter().take(show).any(|d| d.interim) {
        "잠정 = 아직 바뀔 수 있어 합계에서 뺌. "
    } else {
        ""
    };
    out += &format!("\n{dim}{interim}자료: {}{rst}\n", t.source);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text::vis_w;

    fn a(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    fn day(date: &str, foreigner: f64, institution: f64) -> FlowDay {
        let individual = Some(-foreigner - institution);
        FlowDay {
            date: date.into(),
            foreigner,
            institution,
            individual,
            foreign_rate: Some(0.455),
            ..Default::default()
        }
    }

    fn words(t: &str, label: &str) -> Vec<String> {
        a(&t.lines().find(|l| l.starts_with(label)).unwrap().split_whitespace().collect::<Vec<_>>())
    }

    #[test]
    fn args() {
        assert_eq!(parse_args(&[]).unwrap(), Some(Opts { symbols: vec![], days: DAYS }));
        let o = parse_args(&a(&["005930,000660", "-d", "60"])).unwrap().unwrap();
        assert_eq!(o, Opts { symbols: a(&["005930", "000660"]), days: 60 });
        assert!(parse_args(&a(&["005930", "--help"])).unwrap().is_none());
        for bad in [&["-d"][..], &["-d", "0"], &["-d", "101"], &["-x"], &["005930", "NVDA"]] {
            assert!(parse_args(&a(bad)).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn interim_day_is_shown_but_not_summed() {
        let mut days = vec![day("2026-07-17", 900.0, -900.0)];
        days[0] = FlowDay { interim: true, individual: None, foreign_rate: None, ..days[0].clone() };
        days.push(FlowDay { detail: vec![("연기금", 30.0)], ..day("2026-07-16", -1_234_567.0, 100.0) });
        days.push(FlowDay { detail: vec![("연기금", -50.0)], ..day("2026-07-15", -1_000.0, -300.0) });
        let closes = [("2026-07-15".into(), 80_000.0), ("2026-07-16".into(), 84_000.0)];
        let table =
            Table {
                title: "삼성전자 (005930)", days: &days, closes: &closes, market: false, source: "토스증권"
            };
        let t = render(&table, 20, false).unwrap();
        assert!(t.contains("2026-07-16까지  외국인 2일 연속 순매도  기관 순매수\n"), "{t}");
        assert_eq!(words(&t, "2026-07-17 "), ["2026-07-17", "잠정", "-", "-", "+900", "-900", "-", "-"]);
        let row = ["2026-07-16", "84,000", "▲5.0%", "-1,234,567", "+100", "+1,234,467", "45.50%"];
        assert_eq!(words(&t, "2026-07-16 "), row);
        assert_eq!(words(&t, "2일 합계"), ["2일", "합계", "-1,235,567", "-200", "+1,235,767"]);
        assert_eq!(t.matches("2일 합계  ").count(), 1, "{t}");
        assert_eq!(words(&t, "연기금"), ["연기금", "+30", "-20"]);
        assert!(t.contains("잠정 = ") && t.lines().all(|l| vis_w(l) <= 90), "{t}");
        assert!(render(&Table { days: &[], ..table }, 20, false).is_err());
    }

    #[test]
    fn market_in_eok_without_holding_rate() {
        let days: Vec<_> = (0..25)
            .map(|i| FlowDay { foreign_rate: None, ..day(&format!("2026-07-{:02}", 28 - i), 10.0, 0.0) })
            .collect();
        let closes = [("2026-07-27".into(), 5000.0), ("2026-07-28".into(), 5144.42)];
        let table =
            Table { title: "코스피", days: &days, closes: &closes, market: true, source: "네이버 증권" };
        let t = render(&table, 3, false).unwrap();
        assert!(t.contains("억원") && !t.contains("보유") && !t.contains("기관 내역") && !t.contains("잠정"), "{t}");
        assert_eq!(words(&t, "2026-07-28 "), ["2026-07-28", "5,144.42", "▲2.9%", "+10", "0", "-10"]);
        assert!(!t.contains("2026-07-25"), "{t}");
        for (label, sum) in [("3일 합계", "+30"), ("5일 합계", "+50"), ("20일 합계", "+200")] {
            assert_eq!(words(&t, label)[2], sum);
        }
    }
}
