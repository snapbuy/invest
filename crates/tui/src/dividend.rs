//! `toss-ticker div [chart] <종목...>`: 배당 내역·연도별 합계 표와 막대그래프. 모든 기간에 전기 대비 증감률을 붙인다

use anyhow::Result;
use tossinvest_core::dividend::{decision_of, growth_streak, yearly_growth, Decision, Dividends, Kind, Payment, Year};
use tossinvest_core::finance::Info;
use tossinvest_core::symbol::fmt_price;

use crate::columns::{center, columns, Bar, COL_W, LABEL_W};
use crate::finance::cashflow::{parse_symbols, BOLD, DIM, RED, RST};
use crate::finance::netprofit::paint;
use crate::text::{pad, rpad};
use crate::valuation_chart::arrow;

/// 표에 넣을 최근 지급 횟수와 햇수
const PAYMENTS: usize = 12;
const YEARS: usize = 10;
/// 80칸 화면에 들어가는 막대 수
const BARS: usize = 6;
const HEIGHT: usize = 10;
/// 사전공시가 배당락일보다 앞서는 가장 긴 날수로 보는 값
pub const NOTICE_LEAD: i64 = 120;
pub(crate) const NOTICE_NOTE: &str =
    "사전 = 배당락 전날까지 배당금 공시, 사후 = 배당락일이나 그 뒤에 공시. 자료: 네이버 증권";

pub(crate) fn notice_failed(e: &str) -> String {
    format!("배당 공시를 받지 못해 결산·분기 구분과 사전·사후 공시는 비웁니다: {e}")
}

pub const USAGE: &str = "\
사용법: toss-ticker div <종목...>
        toss-ticker div chart <종목...>
        toss-ticker div ex <종목...>

  div: 배당수익률과 최근 배당 내역, 연도별 합계, 배당락 오차율의 요약을 보여 줍니다.
  div chart: 연도별 합계와 최근 지급액을 막대그래프로 보여 줍니다.

  div ex: 배당락 하나하나의 오차율. 배당락 전에 알 수 있던 예상 배당금으로 계산한 하락 폭과 실제 하락을 비교합니다.

  내역에는 전기(바로 앞 배당) 대비, 연도별 합계에는 전년 대비 증감률이 붙습니다.
  끝나지 않은 올해(░)는 작년의 같은 횟수까지와 비교합니다. 올해 2번 줬으면 작년 첫 2번의 합과 견줍니다.
  국내 종목은 결산·분기·중간배당 구분과, 배당금 공시가 배당락 전에 나왔는지(사전) 뒤에 나왔는지(사후)도 적습니다.
  연도는 배당락일 기준이라 회사의 사업연도와 다를 수 있습니다.
  금액은 1주당 세전 배당금이고, 액면분할을 반영해 지금 주식 수에 맞춘 값입니다.
  배당수익률 = 최근 1년 배당 합계 ÷ 현재가. 자료는 야후 파이낸스이고 토스 키가 없어도 됩니다.

  배당락 오차율 = (실제 하락 ÷ 이론 하락 - 1). 이론 하락 = 예상 배당금 ÷ 배당락 전날 종가입니다.
  예상 배당금은 배당락 전에 공시한 금액이 있으면 그 금액이고, 없으면 국내는 작년 같은 때의 배당, 해외는 직전 배당입니다.
  국내 종목은 결산배당과 분기·중간배당, 사전공시와 사후공시로 나눈 오차율도 보여 줍니다.
  실제 하락에서는 그날 시장이 움직인 몫을 뺍니다. 최근 10년을 봅니다.

  종목: 국내 6자리 코드(005930) 또는 해외 티커(AAPL). ETF도 됩니다. 쉼표나 공백으로 여러 개.

  예: toss-ticker div 005930 KO
      toss-ticker div chart SCHD
      toss-ticker div ex 005930 KO";

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum View {
    Table,
    Chart,
    /// 배당락 오차율
    Ex,
}

#[derive(Debug, PartialEq)]
pub struct Opts {
    pub view: View,
    pub symbols: Vec<String>,
}

/// "div" 뒤의 인자. 도움말이거나 종목이 없으면 Ok(None)
pub fn parse_args(args: &[String]) -> Result<Option<Opts>> {
    // 소문자만 하위 명령. CHART와 EX는 종목으로 본다
    let view = match args.first().map(String::as_str) {
        Some("chart") => View::Chart,
        Some("ex") => View::Ex,
        _ => View::Table,
    };
    let skip = usize::from(view != View::Table);
    Ok(parse_symbols(&args[skip..], USAGE)?.map(|symbols| Opts { view, symbols }))
}

fn last<T>(list: &[T], n: usize) -> &[T] {
    &list[list.len().saturating_sub(n)..]
}

/// 1주당 금액. 달러 배당은 1센트 미만까지 있어 소수 넷째 자리까지 적고 끝의 0은 뗀다
pub(crate) fn money(v: f64, currency: &str) -> String {
    if currency == "KRW" {
        return fmt_price(v, true);
    }
    let mut s = format!("{v:.4}");
    while s.ends_with('0') && s.split_once('.').is_some_and(|(_, f)| f.len() > 2) {
        s.pop();
    }
    format!("{}{s}", if currency == "USD" { "$" } else { "" })
}

/// `base` 대비 증감률 칸. 비교할 값이 없으면 "-"
fn change(base: Option<f64>, cur: f64, fit: impl Fn(&str) -> String, color: bool) -> String {
    match base.filter(|b| *b > 0.0) {
        // 배당이 끊긴 해
        Some(_) if cur <= 0.0 => paint(&fit("▼100.0%"), false, color),
        Some(b) => {
            let (text, up) = arrow(b, cur);
            up.map_or(fit(&text), |up| paint(&fit(&text), up, color))
        }
        None => fit("-"),
    }
}

/// 직전 배당 금액
fn before(all: &[Payment], i: usize) -> Option<f64> {
    i.checked_sub(1).map(|j| all[j].amount)
}

fn summary(d: &Dividends, years: &[Year], bold: &str, rst: &str) -> String {
    let cur = d.currency.as_str();
    let mut out = String::new();
    let (sum, count) = d.last_year();
    if let Some(p) = d.price {
        out += &format!("현재가 {}  ", money(p, cur));
    }
    if count == 0 {
        out += "최근 1년 배당 없음\n";
    } else {
        out += &format!("최근 1년 배당 {} ({count}회)", money(sum, cur));
        if let Some(p) = d.price {
            out += &format!("  배당수익률 {bold}{:.2}%{rst}", sum / p * 100.0);
        }
        out += "\n";
    }
    let s = d.schedule.clone().unwrap_or_default();
    let mut line = Vec::new();
    if let Some(ex) = s.ex_date.as_ref().filter(|e| **e > d.today) {
        line.push(format!("다음 배당락일 {bold}{ex}{rst}"));
    }
    if let Some(pay) = s.pay_date.as_ref().filter(|p| **p >= d.today) {
        line.push(format!("지급일 {pay}"));
    }
    if let Some(r) = s.payout_ratio {
        line.push(format!("배당성향 {:.1}%", r * 100.0));
    }
    let streak = growth_streak(years);
    if streak >= 2 {
        // 받아 온 햇수를 다 채웠으면 그보다 길 수 있다
        let more = if streak >= YEARS { " 이상" } else { "" };
        line.push(format!("{streak}년{more} 연속 증가"));
    }
    if let Some(g) = yearly_growth(years, 5) {
        line.push(format!("5년 연평균 {g:+.1}%"));
    }
    if !line.is_empty() {
        out += &format!("{}\n", line.join("  "));
    }
    out
}

/// 배당 구분과 공시 시점 칸. 공시를 찾지 못했으면 "-"
fn notice(decisions: &[Decision], p: &Payment) -> String {
    let (kind, when) = match decision_of(decisions, p) {
        Some(d) => (d.kind.label(), format!("{} {}", timing(d.before(&p.date)), d.announced)),
        None => ("-", "-".into()),
    };
    format!("{}{}", rpad(kind, 7), rpad(&when, 18))
}

/// 배당락 전에 나온 공시인지
pub(crate) fn timing(before: bool) -> &'static str {
    if before {
        "사전"
    } else {
        "사후"
    }
}

/// 분기배당을 하는 종목인지와 구분별 횟수. `list`는 표에 나온 배당
fn kinds(decisions: &[Decision], list: &[Payment]) -> Option<String> {
    let count = |kind| list.iter().filter(|p| decision_of(decisions, p).is_some_and(|d| d.kind == kind)).count();
    let each = [Kind::Final, Kind::Quarterly, Kind::Interim].map(|k| (k, count(k)));
    let verdict = match each.map(|e| e.1 > 0) {
        [_, true, _] => "분기배당 있음",
        [_, _, true] => "중간배당 있음",
        [true, ..] => "결산배당만 있음",
        _ => return None,
    };
    let counts: Vec<_> = each.iter().filter(|e| e.1 > 0).map(|(k, n)| format!("{} {n}번", k.label())).collect();
    Some(format!("{verdict} (최근 {}번 중 {})", list.len(), counts.join(", ")))
}

fn table(d: &Dividends, years: &[Year], decisions: &[Decision], bold: &str, rst: &str, color: bool) -> String {
    let cur = d.currency.as_str();
    let right = |s: &str| rpad(s, 13);
    let skip = d.payments.len().saturating_sub(PAYMENTS);
    let kinds = kinds(decisions, &d.payments[skip..]);
    let mut out = format!("\n{bold}최근 배당{rst}{}\n", kinds.as_ref().map_or(String::new(), |k| format!("  {k}")));
    out += &format!("{}{}{}", pad("배당락일", 12), right("1주당"), right("전기 대비"));
    if kinds.is_some() {
        out += &format!("{}{}", rpad("구분", 7), rpad("공시", 18));
    }
    out += &format!("\n{}\n", "-".repeat(if kinds.is_some() { 63 } else { 38 }));
    for (i, p) in d.payments.iter().enumerate().skip(skip).rev() {
        out += &pad(&p.date, 12);
        out += &right(&money(p.amount, cur));
        out += &change(before(&d.payments, i), p.amount, right, color);
        if kinds.is_some() {
            out += &notice(decisions, p);
        }
        out += "\n";
    }
    let count = |s: &str| rpad(s, 7);
    out += &format!(
        "\n{bold}연도별{rst}\n{}{}{}{}{}\n",
        pad("연도", 12),
        right("1주당 합계"),
        right("전년 대비"),
        count("횟수"),
        right("연말 수익률")
    );
    out += &format!("{}\n", "-".repeat(58));
    for y in last(years, YEARS).iter().rev() {
        out += &pad(&format!("{}{}", y.year, if y.partial { "(진행)" } else { "" }), 12);
        out += &right(&money(y.total, cur));
        out += &change(y.base, y.total, right, color);
        out += &count(&format!("{}회", y.count));
        out += &format!("{}\n", right(&y.yield_pct.map_or("-".into(), |v| format!("{v:.2}%"))));
    }
    out
}

fn row(label: &str, cells: impl Iterator<Item = String>) -> String {
    let cells: String = cells.collect();
    format!("{}{}\n", pad(label, LABEL_W), cells.trim_end())
}

fn chart(d: &Dividends, years: &[Year], bold: &str, rst: &str, color: bool) -> String {
    let bar = |value: f64, fill: char| {
        let color = if color { RED } else { "" };
        vec![Some(Bar { value, fill, color, tip: Some(money(value, &d.currency)) })]
    };
    let mid = |s: &str| center(s, COL_W);
    let years = last(years, BARS);
    let bars: Vec<_> = years.iter().map(|y| bar(y.total, if y.partial { '░' } else { '█' })).collect();
    let mut out = format!("\n{bold}연도별 합계{rst}\n{}", columns(&bars, HEIGHT));
    out += &row("", years.iter().map(|y| mid(&format!("{}{}", y.year, if y.partial { "(진행)" } else { "" }))));
    out += &row("전년 대비", years.iter().map(|y| change(y.base, y.total, mid, color)));
    out += &row("연말 수익률", years.iter().map(|y| mid(&y.yield_pct.map_or("-".into(), |v| format!("{v:.2}%")))));

    let skip = d.payments.len().saturating_sub(BARS);
    let recent = || d.payments.iter().enumerate().skip(skip);
    let bars: Vec<_> = recent().map(|(_, p)| bar(p.amount, '█')).collect();
    out += &format!("\n{bold}최근 배당{rst} (배당락일)\n{}", columns(&bars, HEIGHT));
    out += &row("", recent().map(|(_, p)| mid(p.date.get(2..).unwrap_or(&p.date))));
    out += &row("전기 대비", recent().map(|(i, p)| change(before(&d.payments, i), p.amount, mid, color)));
    out
}

/// `decisions`는 국내 배당 공시. 받지 못했으면 Err, 구분하지 않는 종목은 빈 목록
pub fn render(
    code: &str,
    info: &Info,
    d: &Dividends,
    decisions: &Result<Vec<Decision>, String>,
    with_chart: bool,
    color: bool,
) -> String {
    let (bold, dim, rst) = if color { (BOLD, DIM, RST) } else { ("", "", "") };
    let name = if info.name.is_empty() { String::new() } else { format!("{} ", info.name) };
    let unit = match d.currency.as_str() {
        "KRW" => "원",
        "USD" => "달러",
        c => c,
    };
    let mut out = format!("{bold}{name}({code}) 배당{rst}  단위: {unit}\n");
    if d.payments.is_empty() {
        let since = d.closes.first().map_or(String::new(), |c| format!("{}년 이후 ", c.0));
        return out + &format!("{since}배당 기록이 없습니다. 자료: 야후 파이낸스\n");
    }
    let years = &d.years();
    out += &summary(d, years, bold, rst);
    out += &if with_chart {
        chart(d, years, bold, rst, color)
    } else {
        table(d, years, decisions.as_deref().unwrap_or_default(), bold, rst, color)
    };
    out += &format!("\n{dim}1주당 세전 금액, 연도는 배당락일 기준. 자료: 야후 파이낸스{rst}\n");
    if !with_chart && decisions.as_ref().is_ok_and(|l| !l.is_empty()) {
        out += &format!("{dim}{NOTICE_NOTE}{rst}\n");
    }
    if let Err(e) = decisions {
        out += &format!("{dim}{}{rst}\n", notice_failed(e));
    }
    if d.schedule.is_none() {
        out += &format!("{dim}다음 배당 일정과 배당성향은 야후에서 받지 못했습니다{rst}\n");
    }
    if years.last().is_some_and(|y| y.partial) {
        out += &format!("{dim}올해(진행)의 전년 대비는 작년 같은 횟수까지의 합과 비교{rst}\n");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use tossinvest_core::dividend::Schedule;

    fn a(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    fn samsung() -> Dividends {
        let list = [
            ("2024-03-28", 361.0),
            ("2024-12-27", 363.0),
            ("2025-03-28", 365.0),
            ("2025-12-29", 566.0),
            ("2026-03-30", 372.0),
            ("2026-09-29", 4601.0),
        ];
        Dividends {
            currency: "KRW".into(),
            price: Some(183700.0),
            today: "2026-12-27".into(),
            payments: list.iter().map(|(d, a)| Payment { date: d.to_string(), amount: *a }).collect(),
            closes: vec![(2022, 55300.0), (2023, 78500.0), (2024, 53200.0), (2025, 119900.0), (2026, 183700.0)],
            schedule: Some(Schedule {
                ex_date: Some("2026-09-29".into()),
                pay_date: Some("2027-01-15".into()),
                payout_ratio: Some(0.1854),
            }),
        }
    }

    fn words<'a>(t: &'a str, label: &str) -> Vec<&'a str> {
        t.lines().find_map(|l| l.strip_prefix(label)).unwrap().split_whitespace().collect()
    }

    #[test]
    fn args() {
        let o = parse_args(&a(&["chart", "005930,ko"])).unwrap().unwrap();
        assert_eq!(o, Opts { view: View::Chart, symbols: a(&["005930", "KO"]) });
        let view = |v: &[&str]| parse_args(&a(v)).unwrap().unwrap().view;
        assert_eq!([view(&["CHART"]), view(&["EX"]), view(&["ex", "KO"])], [View::Table, View::Table, View::Ex]);
        assert!(parse_args(&a(&["chart"])).unwrap().is_none() && parse_args(&[]).unwrap().is_none());
        assert!(parse_args(&a(&["-x"])).is_err());
    }

    #[test]
    fn table_has_a_change_on_every_period() {
        let info = Info { name: "삼성전자".into(), ..Default::default() };
        let t = render("005930", &info, &samsung(), &Ok(vec![]), false, false);
        assert!(!t.contains('\x1b') && t.contains("최근 1년 배당 5,539 (3회)  배당수익률 3.02%"), "{t}");
        // 지난 배당락일은 다음 일정으로 적지 않는다
        assert!(!t.contains("다음 배당락일") && t.contains("지급일 2027-01-15  배당성향 18.5%"), "{t}");
        assert_eq!(words(&t, "2026-09-29"), ["4,601", "▲1136.8%"]);
        assert_eq!(words(&t, "2024-03-28"), ["361", "-"]);
        assert_eq!(words(&t, "2026(진행)"), ["4,973", "▲434.2%", "2회", "2.71%"]);
        assert_eq!(words(&t, "2025 "), ["931", "▲28.6%", "2회", "0.78%"]);
        assert!(render("005930", &info, &samsung(), &Ok(vec![]), false, true).contains(RST));
        assert!(!t.contains("받지 못했습니다"));
        let failed = Dividends { schedule: None, ..samsung() };
        assert!(
            render("005930", &info, &failed, &Ok(vec![]), false, false).contains("배당성향은 야후에서 받지 못했습니다")
        );
    }

    #[test]
    fn chart_marks_the_running_year() {
        let t = render("005930", &Info::default(), &samsung(), &Ok(vec![]), true, false);
        assert_eq!(words(&t, "전년 대비"), ["-", "▲28.6%", "▲434.2%"]);
        assert_eq!(words(&t, "전기 대비"), ["-", "▲0.6%", "▲0.6%", "▲55.1%", "▼34.3%", "▲1136.8%"]);
        assert!(t.contains('░') && t.contains("26-09-29"), "{t}");
        assert!(t.lines().all(|l| crate::text::vis_w(l) <= 80), "{t}");
    }

    #[test]
    fn dollars_keep_fractions_of_a_cent() {
        let t: Vec<_> = [0.27, 1.03, 0.004, 0.221667, 30.0].iter().map(|v| money(*v, "USD")).collect();
        assert_eq!(t, ["$0.27", "$1.03", "$0.004", "$0.2217", "$30.00"]);
    }

    #[test]
    fn cut_and_missing_dividends() {
        let mut d = samsung();
        d.payments.retain(|p| p.date.starts_with("2024"));
        let t = render("X", &Info::default(), &d, &Ok(vec![]), false, false);
        assert!(t.contains("최근 1년 배당 없음"), "{t}");
        assert_eq!(words(&t, "2025 "), ["0", "▼100.0%", "0회", "-"]);
        d.payments.clear();
        assert!(
            render("X", &Info::default(), &d, &Ok(vec![]), true, false).contains("2022년 이후 배당 기록이 없습니다")
        );
    }

    #[test]
    fn notices_split_kind_and_timing() {
        let d = |announced: &str, kind, record: &str| Decision {
            announced: announced.into(),
            kind,
            amount: None,
            record: Some(record.into()),
        };
        let list = Ok(vec![
            d("2026-01-29", Kind::Final, "2025-12-31"),
            d("2026-03-10", Kind::Quarterly, "2026-03-31"),
            d("2026-10-29", Kind::Quarterly, "2026-09-30"),
        ]);
        let t = render("005930", &Info::default(), &samsung(), &list, false, false);
        assert!(t.contains("최근 배당  분기배당 있음 (최근 6번 중 결산 1번, 분기 2번)"), "{t}");
        assert_eq!(words(&t, "2025-12-29")[2..], ["결산", "사후", "2026-01-29"]);
        assert_eq!(words(&t, "2026-03-30")[2..], ["분기", "사전", "2026-03-10"]);
        assert_eq!(words(&t, "2024-12-27")[2..], ["-", "-"]);
        assert!(t.contains("사전 = 배당락 전날까지"));
        let failed = render("005930", &Info::default(), &samsung(), &Err("시간 초과".into()), false, false);
        assert!(failed.contains("비웁니다: 시간 초과") && !failed.contains("구분  "), "{failed}");
    }
}
