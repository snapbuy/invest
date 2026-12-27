//! `toss-ticker rev|inc|np|cash|cpx|bal|fds chart <종목...>`: 재무 항목의 변화를 세로 막대와 증감률로 그린다
//!
//! 한 기간에 항목들을 나란히 세우고, 금액·증감률은 막대 아래 줄에 적는다. `rev`처럼 항목이 하나면 금액이 막대 끝에 온다.

use std::cmp::Ordering;

use anyhow::{bail, Result};
use tossinvest_core::date::months_apart;
use tossinvest_core::finance::{Info, Items, Period};

use crate::columns::{center, columns, Bar, COL_W, LABEL_W};
use crate::finance::balance::{self, current_ratio, debt_ratio, liabilities, net_cash, ASSETS, EQUITY};
use crate::finance::cashflow::{self, Unit, BLUE, BOLD, DIM, RED, RST};
use crate::finance::income::{self, margin, REVENUE};
use crate::finance::netprofit::{self, paint};
use crate::finance::overview::{self, capex as spent};
use crate::finance::statement::percent;
use crate::finance::{capex, revenue};
use crate::text::pad;
use crate::valuation_chart::arrow;

/// 분기·연간 그래프와, 세 그래프를 잇는 `fds`의 막대 높이
const HEIGHT: usize = 10;
const HEIGHT_FDS: usize = 7;
/// 나란히 선 항목의 색(노랑·청록·보라·초록)과, 색이 없을 때의 무늬. 빨강·파랑은 증감에 쓴다
const COLORS: [&str; 4] = ["\x1b[33m", "\x1b[36m", "\x1b[35m", "\x1b[32m"];
const FILLS: [char; 4] = ['█', '▓', '▒', '░'];
const TRAILING: &str = "최근4분기";

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Kind {
    Revenue,
    Income,
    NetProfit,
    Cash,
    Capex,
    Balance,
    Overview,
}

impl Kind {
    fn of(cmd: &str) -> Option<Kind> {
        type IsCmd = fn(&str) -> bool;
        let table: [(IsCmd, Kind); 7] = [
            (revenue::is_cmd, Kind::Revenue),
            (income::is_cmd, Kind::Income),
            (netprofit::is_cmd, Kind::NetProfit),
            (cashflow::is_cmd, Kind::Cash),
            (capex::is_cmd, Kind::Capex),
            (balance::is_cmd, Kind::Balance),
            (overview::is_cmd, Kind::Overview),
        ];
        table.into_iter().find(|(is_cmd, _)| is_cmd(cmd)).map(|(_, k)| k)
    }

    pub fn usage(self) -> &'static str {
        match self {
            Kind::Revenue => revenue::USAGE,
            Kind::Income => income::USAGE,
            Kind::NetProfit => netprofit::USAGE,
            Kind::Cash => cashflow::USAGE,
            Kind::Capex => capex::USAGE,
            Kind::Balance => balance::USAGE,
            Kind::Overview => overview::USAGE,
        }
    }

    fn title(self) -> &'static str {
        match self {
            Kind::Revenue => "매출 변화",
            Kind::Income => "손익 변화",
            Kind::NetProfit => "순이익 변화",
            Kind::Cash => "현금흐름 변화",
            Kind::Capex => "설비투자 변화",
            Kind::Balance => "재무상태 변화",
            Kind::Overview => "재무 변화",
        }
    }

    /// 받을 야후 항목들. 첫 항목이 없는 기간은 뺀다
    pub fn fields(self) -> Vec<&'static str> {
        match self {
            Kind::Revenue => vec![REVENUE],
            Kind::Income => vec![REVENUE, "OperatingIncome", "NetIncome"],
            Kind::NetProfit => vec!["NetIncome", "OperatingIncome", REVENUE],
            Kind::Cash => vec!["OperatingCashFlow", "InvestingCashFlow", "FinancingCashFlow", "FreeCashFlow"],
            Kind::Capex => vec!["CapitalExpenditure", "ReconciledDepreciation", REVENUE, "OperatingCashFlow"],
            Kind::Balance => balance::FIELDS.to_vec(),
            Kind::Overview => overview::FLOWS.iter().chain(&balance::FIELDS).copied().collect(),
        }
    }

    /// 네이버에 추정치가 있는 매출·영업이익·순이익을 그리는지
    pub fn has_estimates(self) -> bool {
        matches!(self, Kind::Revenue | Kind::Income | Kind::NetProfit | Kind::Overview)
    }

    fn panels(self, financial: bool) -> Vec<Panel> {
        let revenue = series("매출", Change::Rate, |p| p.get(REVENUE));
        let operating = series("영업이익", Change::Profit, |p| p.get("OperatingIncome"));
        let net = series("순이익", Change::Profit, |p| p.get("NetIncome"));
        let operating_margin: Ratio = ("영업이익률", |p| margin(p, "OperatingIncome"));
        let net_margin: Ratio = ("순이익률", |p| margin(p, "NetIncome"));
        let cash = series("영업현금", Change::Rate, |p| p.get("OperatingCashFlow"));
        let capex = series("설비투자", Change::Rate, spent);
        let free = series("FCF", Change::Rate, |p| p.get("FreeCashFlow"));
        let balance = || {
            let mut list = vec![
                series("자산", Change::Rate, |p| p.get(ASSETS)),
                series("부채", Change::Rate, liabilities),
                series("자본", Change::Rate, |p| p.get(EQUITY)),
            ];
            // 은행의 차입금은 영업 자금이라 순현금에 뜻이 없다
            if !financial {
                list.push(series("순현금", Change::Rate, net_cash));
            }
            panel("재무상태", list, vec![("부채비율", debt_ratio), ("유동비율", current_ratio)])
        };
        match self {
            Kind::Revenue => vec![panel("", vec![revenue], vec![])],
            Kind::Income => vec![panel("", vec![revenue, operating, net], vec![operating_margin, net_margin])],
            Kind::NetProfit => vec![panel("", vec![net, operating], vec![net_margin])],
            Kind::Cash => {
                let investing = series("투자", Change::Rate, |p| p.get("InvestingCashFlow"));
                let financing = series("재무", Change::Rate, |p| p.get("FinancingCashFlow"));
                vec![panel("", vec![cash, investing, financing, free], vec![])]
            }
            Kind::Capex => {
                let depreciation = series("감가상각", Change::Rate, |p| p.get("ReconciledDepreciation"));
                let ratios: Vec<Ratio> = vec![
                    ("매출대비", |p| percent(spent(p), p.get(REVENUE))),
                    ("영업현금대비", |p| percent(spent(p), p.get("OperatingCashFlow"))),
                ];
                vec![panel("", vec![capex, depreciation], ratios)]
            }
            Kind::Balance => vec![balance()],
            Kind::Overview => {
                let mut out =
                    vec![panel("성장·이익", vec![revenue, operating, net], vec![operating_margin, net_margin])];
                if !financial {
                    out.push(panel("현금흐름", vec![cash, capex, free], vec![]));
                }
                out.push(balance());
                out
            }
        }
    }
}

#[derive(Debug, PartialEq)]
pub struct Opts {
    pub kind: Kind,
    pub symbols: Vec<String>,
}

/// `rev chart ...`처럼 재무 명령 뒤에 chart가 오는지. 소문자만 하위 명령이고 CHART는 종목으로 본다
pub fn command(args: &[String]) -> Option<Kind> {
    let [cmd, sub, ..] = args else { return None };
    Kind::of(cmd).filter(|_| sub == "chart")
}

/// 도움말이거나 종목이 없으면 Ok(None)
pub fn parse_args(kind: Kind, args: &[String]) -> Result<Option<Opts>> {
    Ok(cashflow::parse_symbols(&args[2..], kind.usage())?.map(|symbols| Opts { kind, symbols }))
}

// ───────────────────────── 그리기 ─────────────────────────

/// 앞 기간과 비교한 줄에 무엇을 적을지
#[derive(Clone, Copy, PartialEq)]
enum Change {
    /// 증감률. 음수가 될 수 있는 항목(투자 현금흐름, 순현금 등)도 있어 앞 기간 크기에 대한 비율로 셈한다
    Rate,
    /// 증감률, 적자가 끼면 흑자전환·적자전환 등
    Profit,
}

type Value = fn(&Period) -> Option<f64>;
type Ratio = (&'static str, Value);

struct Series {
    label: &'static str,
    change: Change,
    value: Value,
}

fn series(label: &'static str, change: Change, value: Value) -> Series {
    Series { label, change, value }
}

struct Panel {
    title: &'static str,
    series: Vec<Series>,
    ratios: Vec<Ratio>,
}

fn panel(title: &'static str, series: Vec<Series>, ratios: Vec<Ratio>) -> Panel {
    Panel { title, series, ratios }
}

/// 비교할 앞 기간. 최근4분기는 마지막 연도, 나머지는 `gap`개월 앞
fn before<'a>(list: &[&'a Period], i: usize, gap: i32) -> Option<&'a Period> {
    if list[i].label == TRAILING {
        return Some(*list.get(i.checked_sub(1)?)?);
    }
    list.iter().find(|q| q.label != TRAILING && months_apart(&q.date, &list[i].date) == Some(gap)).copied()
}

/// `label`은 LABEL_W폭으로 맞춰 넘긴다
fn row(label: &str, cells: impl Iterator<Item = String>) -> String {
    format!("{label}{}\n", cells.collect::<String>().trim_end())
}

/// 앞 기간의 크기에 대한 증감률과 늘었는지. 늘면 ▲, 줄면 ▼라서 나간 돈(음수)이 커지면 ▼다. 앞 기간이 0이면 None
fn rate(prev: f64, cur: f64) -> Option<(String, Option<bool>)> {
    if prev == 0.0 {
        return None;
    }
    let text = format!("{:.1}%", ((cur - prev) / prev).abs() * 100.0);
    Some(match cur.partial_cmp(&prev)? {
        Ordering::Greater => (format!("▲{text}"), Some(true)),
        Ordering::Less => (format!("▼{text}"), Some(false)),
        Ordering::Equal => (text, None),
    })
}

/// 증감률 줄. 비교할 기간이 하나도 없으면 빈 문자열
fn change_row(label: &str, list: &[&Period], s: &Series, gap: i32, color: bool) -> String {
    let cells: Vec<Option<String>> = (0..list.len())
        .map(|i| {
            let (a, b) = ((s.value)(before(list, i, gap)?)?, (s.value)(list[i])?);
            let (text, up) = match s.change {
                Change::Profit => arrow(a, b),
                Change::Rate => rate(a, b)?,
            };
            let text = center(&text, COL_W);
            Some(up.map_or(text.clone(), |up| paint(&text, up, color)))
        })
        .collect();
    if cells.iter().all(Option::is_none) {
        return String::new();
    }
    row(&pad(label, LABEL_W), cells.into_iter().map(|c| c.unwrap_or_else(|| center("-", COL_W))))
}

/// 그래프 하나와 그 아래 숫자 줄들. 그릴 값이 없으면 None
fn draw(
    p: &Panel,
    title: &str,
    all: &[Period],
    gaps: &[(&str, i32)],
    h: usize,
    cur: &str,
    color: bool,
) -> Option<String> {
    // 추정치는 일부 항목만 있고, 은행은 영업이익이 없다
    let list: Vec<&Period> = all.iter().filter(|q| p.series.iter().any(|s| (s.value)(q).is_some())).collect();
    let shown: Vec<&Series> = p.series.iter().filter(|s| list.iter().any(|q| (s.value)(q).is_some())).collect();
    let max = shown.iter().flat_map(|s| list.iter().filter_map(|q| (s.value)(q))).fold(0.0, |m: f64, v| m.max(v.abs()));
    if list.is_empty() {
        return None;
    }
    let u = Unit::of(cur, max);
    let single = shown.len() == 1;
    let groups: Vec<Vec<Option<Bar>>> = list
        .iter()
        .map(|q| {
            let bar = |(i, s): (usize, &&Series)| {
                let value = (s.value)(q)?;
                let ink = match (single, value >= 0.0) {
                    (true, true) => RED,
                    (true, false) => BLUE,
                    _ => COLORS[i],
                };
                // 색이 없으면 무늬가 항목을 나타내므로, 여럿일 때 추정은 기간 이름의 (E)로만 알린다
                let fill = if q.estimate && (single || color) {
                    '░'
                } else if color {
                    '█'
                } else {
                    FILLS[i]
                };
                Some(Bar { value, fill, color: if color { ink } else { "" }, tip: single.then(|| u.num(value)) })
            };
            shown.iter().enumerate().map(bar).collect()
        })
        .collect();

    let (bold, rst) = if color { (BOLD, RST) } else { ("", "") };
    let mut out = format!("\n{bold}{title}{rst}  단위: {}\n{}", u.label, columns(&groups, h));
    out += &row(
        &pad("", LABEL_W),
        list.iter().map(|q| center(&format!("{}{}", q.label, if q.estimate { "(E)" } else { "" }), COL_W)),
    );
    for (i, s) in shown.iter().enumerate() {
        if !single {
            let mark = if color { format!("{}█{RST}", COLORS[i]) } else { FILLS[i].to_string() };
            let label = format!("{mark} {}", pad(s.label, LABEL_W - 2));
            let cells = list.iter().map(|q| center(&(s.value)(q).map_or("-".into(), |v| u.num(v)), COL_W));
            out += &row(&label, cells);
        }
        for (name, gap) in gaps {
            let label = if single { name.to_string() } else { format!("  {name}") };
            out += &change_row(&label, &list, s, *gap, color);
        }
    }
    for (label, value) in &p.ratios {
        let vals: Vec<Option<f64>> = list.iter().map(|q| value(q)).collect();
        if vals.iter().any(Option::is_some) {
            out += &row(
                &pad(label, LABEL_W),
                vals.iter().map(|v| center(&v.map_or("-".into(), |x| format!("{x:.1}%")), COL_W)),
            );
        }
    }
    Some(out)
}

/// 추정치를 최근4분기 뒤로 보낸 연간 열
fn years(s: &Items) -> Vec<Period> {
    let mut out: Vec<Period> = s.annual.iter().chain(&s.trailing).cloned().collect();
    out.sort_by_key(|p| p.estimate);
    out
}

pub fn render(kind: Kind, code: &str, info: &Info, s: &Items, color: bool) -> Result<String> {
    let (bold, dim, rst) = if color { (BOLD, DIM, RST) } else { ("", "", "") };
    let name = if info.name.is_empty() { String::new() } else { format!("{} ", info.name) };
    let panels = kind.panels(info.financial);
    let mut charts = Vec::new();
    let mut state = None;
    if kind == Kind::Overview {
        let (mut cols, quarter) = overview::columns(s);
        cols.sort_by_key(|p| p.estimate);
        state = quarter;
        let gaps = if s.annual.is_empty() { [("전기 대비", 3)] } else { [("전년 대비", 12)] };
        charts.extend(panels.iter().filter_map(|p| draw(p, p.title, &cols, &gaps, HEIGHT_FDS, &s.currency, color)));
    } else {
        let quarter = [("전기 대비", 3), ("1년 전 대비", 12)];
        charts.extend(draw(&panels[0], "분기", &s.quarterly, &quarter, HEIGHT, &s.currency, color));
        charts.extend(draw(&panels[0], "연간", &years(s), &[("전년 대비", 12)], HEIGHT, &s.currency, color));
    }
    if charts.is_empty() {
        bail!("그래프로 그릴 자료가 없음");
    }
    let mut out = format!("{bold}{name}({code}) {}{rst}\n", kind.title());
    out += &charts.concat();

    let mut notes = Vec::new();
    if let Some(t) = &s.trailing {
        let mut line = format!("최근4분기 = {}까지 1년, 마지막 연도와 비교", t.date.get(..7).unwrap_or(&t.date));
        if let Some(q) = state {
            line += &format!(" (재무상태는 {q} 말)");
        }
        notes.push(line);
    }
    if info.financial && kind == Kind::Cash {
        notes.push("금융회사는 예금·대출이 영업현금에 섞여 있어 일반 기업처럼 읽으면 안 됨".into());
    }
    if matches!(kind, Kind::Cash | Kind::Balance | Kind::Overview) {
        // fds의 설비투자는 쓴 돈을 양수로 보여 주므로 방향 설명은 cash에만 붙인다
        let outflow = if kind == Kind::Cash { ". 나간 돈이 늘면 ▼" } else { "" };
        notes.push(format!("음수가 있는 항목의 증감률은 앞 기간의 크기 대비{outflow}"));
    }
    let estimate = s.quarterly.iter().chain(&s.annual).any(|p| p.estimate);
    let source = if estimate { ", 추정(E)은 네이버 증권 컨센서스" } else { "" };
    notes.push(format!("자료: 야후 파이낸스{source}"));
    out += "\n";
    for n in notes {
        out += &format!("{dim}{n}{rst}\n");
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::finance::statement::tests::response;
    use tossinvest_brokers::public::yahoo::parse_items;

    fn items(kind: Kind, series: &[(&str, &[(&str, f64)])]) -> Items {
        parse_items(&response("KRW", series), kind.fields()[0]).unwrap()
    }

    fn words<'a>(t: &'a str, label: &str, nth: usize) -> Vec<&'a str> {
        t.lines().filter_map(|l| l.strip_prefix(label)).nth(nth).unwrap().split_whitespace().collect()
    }

    fn args(s: &str) -> Vec<String> {
        s.split(' ').map(String::from).collect()
    }

    #[test]
    fn chart_subcommand() {
        for (cmd, kind) in [("rev", Kind::Revenue), ("--fds", Kind::Overview), ("cash", Kind::Cash)] {
            let a = args(&format!("{cmd} chart 005930,NVDA"));
            assert_eq!(command(&a), Some(kind));
            assert_eq!(parse_args(kind, &a).unwrap().unwrap().symbols, ["005930", "NVDA"]);
        }
        // 대문자는 종목, chart가 없으면 표
        for a in ["rev CHART", "REV chart", "rev 005930", "rev", "eps chart"] {
            assert_eq!(command(&args(a)), None, "{a}");
        }
        assert_eq!(parse_args(Kind::Revenue, &args("rev chart")).unwrap(), None);
        assert_eq!(parse_args(Kind::Revenue, &args("rev chart NVDA --help")).unwrap(), None);
        assert!(parse_args(Kind::Cash, &args("cash chart NVDA -q")).is_err());
        for (cmd, kind) in
            [("inc", Kind::Income), ("np", Kind::NetProfit), ("cpx", Kind::Capex), ("bal", Kind::Balance)]
        {
            assert!(kind.usage().contains(&format!("toss-ticker {cmd} chart")));
        }
    }

    #[test]
    fn single_series_with_trailing_and_estimate() {
        let mut s = items(
            Kind::Revenue,
            &[
                ("annualOperatingRevenue", &[("2024-12-31", 300.0e12), ("2025-12-31", 330.0e12)]),
                (
                    "quarterlyOperatingRevenue",
                    &[("2025-09-30", 80.0e12), ("2026-06-30", 160.0e12), ("2026-09-30", 200.0e12)],
                ),
                ("trailingOperatingRevenue", &[("2026-09-30", 660.0e12)]),
            ],
        );
        let next = Period { date: "2026-12".into(), label: "2026-12".into(), estimate: true, ..Default::default() };
        let value = |v: f64| [(REVENUE.to_string(), v)].into();
        s.annual.push(Period { values: value(495.0e12), ..next });
        let t = render(Kind::Revenue, "005930", &Info::default(), &s, false).unwrap();
        assert!(!t.contains('\x1b') && t.contains("단위: 조원") && t.contains("추정(E)"), "{t}");
        // 빠진 분기(2025-12, 2026-03) 너머로는 비교하지 않는다
        assert_eq!(words(&t, "전기 대비", 0), ["-", "-", "▲25.0%"]);
        assert_eq!(words(&t, "1년 전 대비", 0), ["-", "-", "▲150.0%"]);
        // 최근4분기와 추정 연도는 둘 다 마지막 실적 연도와 비교
        assert!(t.contains("최근4분기 2026-12(E)"), "{t}");
        assert_eq!(words(&t, "전년 대비", 0), ["-", "▲10.0%", "▲100.0%", "▲50.0%"]);
        assert!(t.contains("660.0") && t.contains('░'), "{t}");
        assert!(render(Kind::Revenue, "005930", &Info::default(), &s, true).unwrap().contains(RED));
    }

    #[test]
    fn grouped_series_below_zero_and_missing() {
        let s = items(
            Kind::Income,
            &[
                ("annualOperatingRevenue", &[("2024-12-31", 100.0e12), ("2025-12-31", 200.0e12)]),
                ("annualNetIncome", &[("2024-12-31", -50.0e12), ("2025-12-31", 20.0e12)]),
            ],
        );
        let t = render(Kind::Income, "X", &Info::default(), &s, false).unwrap();
        // 은행처럼 영업이익이 없으면 그 항목과 이익률이 빠진다
        assert!(!t.contains("영업이익") && !t.contains("분기"), "{t}");
        assert_eq!(words(&t, "█ 매출", 0), ["100.0", "200.0"]);
        assert_eq!(words(&t, "▓ 순이익", 0), ["-50.0", "20.0"]);
        assert_eq!(words(&t, "  전년 대비", 1), ["-", "▲흑자전환"]);
        assert_eq!(words(&t, "순이익률", 0), ["-50.0%", "10.0%"]);
        let zero = t.lines().position(|l| l.contains("───")).unwrap();
        assert!(t.lines().nth(zero + 1).unwrap().contains("▓▓▓▓"), "{t}");
    }

    #[test]
    fn cash_and_overview_panels() {
        let flows: &[(&str, &[(&str, f64)])] = &[
            ("annualOperatingRevenue", &[("2024-12-31", 90.0e12), ("2025-12-31", 99.0e12)]),
            ("annualOperatingCashFlow", &[("2024-12-31", 50.0e12), ("2025-12-31", 60.0e12)]),
            ("annualInvestingCashFlow", &[("2024-12-31", -20.0e12), ("2025-12-31", -30.0e12)]),
            ("annualCapitalExpenditure", &[("2024-12-31", -10.0e12), ("2025-12-31", -15.0e12)]),
            ("annualFreeCashFlow", &[("2024-12-31", -40.0e12), ("2025-12-31", 45.0e12)]),
            ("annualTotalAssets", &[("2024-12-31", 500.0e12), ("2025-12-31", 550.0e12)]),
        ];
        let t = render(Kind::Cash, "X", &Info::default(), &items(Kind::Cash, flows), false).unwrap();
        // 음수인 항목도 모두 증감률이 있다. 나간 돈이 커지면 ▼, 음수에서 양수가 되면 ▲
        assert_eq!(words(&t, "  전년 대비", 0), ["-", "▲20.0%"]);
        assert_eq!(words(&t, "  전년 대비", 1), ["-", "▼50.0%"]);
        assert_eq!(words(&t, "  전년 대비", 2), ["-", "▲212.5%"]);
        assert_eq!((rate(0.0, 5.0), rate(3.0, 3.0)), (None, Some(("0.0%".into(), None))));
        assert_eq!(words(&t, "▓ 투자", 0), ["-20.0", "-30.0"]);

        let s = items(Kind::Overview, flows);
        let t = render(Kind::Overview, "X", &Info::default(), &s, false).unwrap();
        assert!(t.contains("성장·이익") && t.contains("현금흐름") && t.contains("재무상태"), "{t}");
        assert_eq!(words(&t, "▓ 설비투자", 0), ["10.0", "15.0"]);
        let bank = Info { financial: true, ..Default::default() };
        assert!(!render(Kind::Overview, "X", &bank, &s, false).unwrap().contains("현금흐름"));
        assert!(render(Kind::Overview, "X", &bank, &Items::default(), false).is_err());
    }
}
