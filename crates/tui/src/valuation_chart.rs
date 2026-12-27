//! `toss-ticker eps chart`·`per chart <종목...>`: 분기·연간 EPS·PER 변화를 세로 막대와 상승·하락률로 그린다

use anyhow::{bail, Result};
use tossinvest_core::date::months_apart;
use tossinvest_core::finance::{History, Info, Point};
use tossinvest_core::symbol::{fmt_price, is_kr};

use crate::columns::{center, columns, Bar, COL_W, LABEL_W};
use crate::finance::cashflow::{BLUE, BOLD, DIM, RED, RST};
use crate::finance::netprofit::{change, paint};
use crate::text::pad;
use crate::valuation::Kind;

/// 가장 큰 값과 가장 작은 값(0 포함) 사이의 줄 수
const HEIGHT: usize = 10;

/// 값의 종류와 통화: 막대 길이와 글자를 정한다
struct Scale<'a> {
    kind: Kind,
    currency: &'a str,
}

impl Scale<'_> {
    /// 막대로 그릴 값. 적자 PER은 뜻이 없어 막대가 없다
    fn height(&self, v: f64) -> f64 {
        match self.kind {
            Kind::Eps => v,
            Kind::Per => v.max(0.0),
        }
    }

    fn text(&self, v: f64) -> String {
        match self.kind {
            Kind::Eps => money(v, self.currency),
            Kind::Per if v <= 0.0 => "적자".into(),
            Kind::Per => format!("{v:.1}배"),
        }
    }

    fn comparable(&self, v: f64) -> bool {
        self.kind == Kind::Eps || v > 0.0
    }
}

fn money(v: f64, currency: &str) -> String {
    let sign = if v < 0.0 { "-" } else { "" };
    let mark = if currency == "USD" { "$" } else { "" };
    format!("{sign}{mark}{}", fmt_price(v.abs(), currency == "KRW"))
}

/// "▲12.3%"와 올랐는지. 기호가 방향을 나타내므로 비율의 부호는 뗀다
pub(crate) fn arrow(prev: f64, cur: f64) -> (String, Option<bool>) {
    let c = change(prev, cur);
    let text = c.text.trim_start_matches(['+', '-']);
    if prev == cur {
        return (text.to_string(), None);
    }
    (format!("{}{text}", if c.better { "▲" } else { "▼" }), Some(c.better))
}

/// `gap`개월 앞 기간과 비교한 줄. 비교할 기간이 하나도 없으면 None
fn change_row(label: &str, list: &[Point], gap: i32, u: &Scale, color: bool) -> Option<String> {
    let mut out = pad(label, LABEL_W);
    let mut any = false;
    for p in list {
        let prev = list.iter().find(|q| months_apart(&q.month, &p.month) == Some(gap));
        let prev = prev.filter(|q| u.comparable(q.value) && u.comparable(p.value));
        out += &match prev {
            Some(q) => {
                any = true;
                let (text, up) = arrow(q.value, p.value);
                let text = center(&text, COL_W);
                match up {
                    Some(up) => paint(&text, up, color),
                    None => text,
                }
            }
            None => center("-", COL_W),
        };
    }
    any.then(|| out.trim_end().to_string() + "\n")
}

/// 막대. 흑자는 0선 위로, 적자는 아래로 뻗고 값은 막대 끝에 적는다
fn bars(list: &[Point], u: &Scale, color: bool) -> String {
    let bar = |p: &Point| Bar {
        value: u.height(p.value),
        fill: if p.estimate { '░' } else { '█' },
        color: match (color, p.value >= 0.0) {
            (false, _) => "",
            (true, true) => RED,
            (true, false) => BLUE,
        },
        tip: Some(u.text(p.value)),
    };
    columns(&list.iter().map(|p| vec![Some(bar(p))]).collect::<Vec<_>>(), HEIGHT)
}

fn section(title: &str, list: &[Point], u: &Scale, rows: &[(&str, i32)], color: bool) -> String {
    let (bold, rst) = if color { (BOLD, RST) } else { ("", "") };
    let mut out = format!("\n{bold}{title}{rst}\n{}", bars(list, u, color));
    let months: String =
        list.iter().map(|p| center(&format!("{}{}", p.month, if p.estimate { "(E)" } else { "" }), COL_W)).collect();
    out += &format!("{}{}\n", " ".repeat(LABEL_W), months.trim_end());
    for (label, gap) in rows {
        out += &change_row(label, list, *gap, u, color).unwrap_or_default();
    }
    out
}

pub fn render(kind: Kind, code: &str, info: &Info, h: &History, color: bool) -> Result<String> {
    let title = match kind {
        Kind::Eps => "EPS",
        Kind::Per => "PER",
    };
    if h.quarterly.is_empty() && h.annual.is_empty() {
        bail!("{title} 자료가 없음");
    }
    let u = &Scale { kind, currency: &h.currency };
    let (bold, dim, rst) = if color { (BOLD, DIM, RST) } else { ("", "", "") };
    let name = if info.name.is_empty() { String::new() } else { format!("{} ", info.name) };
    let unit = match (kind, h.currency.as_str()) {
        (Kind::Per, _) => "배",
        (_, "KRW") => "원",
        (_, "USD") => "달러",
        (_, c) => c,
    };
    let mut out = format!("{bold}{name}({code}) {title} 변화{rst}  단위: {unit}\n");
    // 기간 끝 주가로 셈한 값이라 그 뒤 주가 변화는 막대에 없다
    if let (Kind::Per, Some(now)) = (kind, info.per.filter(|v| *v > 0.0)) {
        out += &format!("지금 PER {bold}{now:.1}배{rst}");
        if let Some(q) = h.quarterly.iter().rfind(|p| !p.estimate && p.value > 0.0) {
            let (text, up) = arrow(q.value, now);
            let text = up.map_or(text.clone(), |up| paint(&text, up, color));
            out += &format!(", {} {:.1}배 대비 {text}", q.month, q.value);
        }
        out += "\n";
    }
    if h.quarterly.iter().chain(&h.annual).any(|p| p.estimate) {
        out += "막대: █ 실적  ░ 추정(E)\n";
    }
    if !h.quarterly.is_empty() {
        let rows = [("직전 분기 대비", 3), ("1년 전 대비", 12)];
        out += &section("분기", &h.quarterly, u, &rows, color);
    }
    if !h.annual.is_empty() {
        out += &section("연간", &h.annual, u, &[("전년 대비", 12)], color);
    }
    let source = match (kind, is_kr(code)) {
        (Kind::Eps, true) => "자료: 네이버 증권, 추정은 증권사 컨센서스",
        (Kind::Per, true) => "PER = 기간 끝 주가 ÷ 그때까지 4분기 EPS. 추정은 현재가 ÷ 추정 EPS. 자료: 네이버 증권",
        (Kind::Per, false) => {
            "PER = 기간 끝 주가 ÷ 그때까지 4분기 EPS, 적자인 기간은 빠짐. 자료: 야후 파이낸스, 지금 PER은 네이버 증권"
        }
        (Kind::Eps, false) => {
            "EPS = 순이익 ÷ 기말 주식수로 계산해 회사 발표치와 조금 다를 수 있음. 자료: 야후 파이낸스"
        }
    };
    out += &format!("\n{dim}{source}{rst}\n");
    if kind == Kind::Eps && !is_kr(code) && h.currency != "USD" {
        out += &format!("{dim}{unit} 재무제표의 본국 보통주 1주 기준이라 미국에 상장된 ADR 1주와 다름{rst}\n");
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn points(list: &[(&str, f64)]) -> Vec<Point> {
        list.iter().map(|(m, e)| Point { month: m.to_string(), value: *e, estimate: false }).collect()
    }

    fn words<'a>(t: &'a str, label: &str) -> Vec<&'a str> {
        t.lines().find_map(|l| l.strip_prefix(label)).unwrap().split_whitespace().collect()
    }

    #[test]
    fn renders_changes_and_estimate() {
        let mut quarterly =
            points(&[("2025-12", 2864.0), ("2026-03", 6993.0), ("2026-06", 10718.0), ("2026-09", 10000.0)]);
        quarterly.push(Point { month: "2026-12".into(), value: 15146.0, estimate: true });
        let annual = points(&[("2024-12", 4950.0), ("2025-12", 6564.0)]);
        let h = History { currency: "KRW".into(), quarterly, annual };
        let info = Info { name: "삼성전자".into(), ..Default::default() };
        let t = render(Kind::Eps, "005930", &info, &h, false).unwrap();
        assert!(!t.contains('\x1b') && t.contains("15,146") && t.contains("2026-12(E)") && t.contains('░'), "{t}");
        assert_eq!(words(&t, "직전 분기 대비"), ["-", "▲144.2%", "▲53.3%", "▼6.7%", "▲51.5%"]);
        assert_eq!(words(&t, "1년 전 대비"), ["-", "-", "-", "-", "▲428.8%"]);
        assert_eq!(words(&t, "전년 대비"), ["-", "▲32.6%"]);
        // 가장 큰 막대가 HEIGHT줄을 다 쓴다
        assert_eq!(t.lines().filter(|l| l.contains("░░░░░")).count(), HEIGHT, "{t}");
        assert!(render(Kind::Eps, "005930", &info, &h, true).unwrap().contains(RST));
    }

    #[test]
    fn losses_go_below_zero() {
        let h = History {
            currency: "USD".into(),
            annual: points(&[("2023-12", -3.0), ("2024-12", -1.5), ("2025-12", 1.0)]),
            ..Default::default()
        };
        let t = render(Kind::Eps, "X", &Info::default(), &h, false).unwrap();
        assert_eq!(words(&t, "전년 대비"), ["-", "▲적자축소", "▲흑자전환"]);
        let at = |s: &str| t.lines().position(|l| l.contains(s)).unwrap();
        assert!(at("$1.00") < at("───") && at("───") < at("-$1.50") && at("-$1.50") < at("-$3.00"), "{t}");
        assert!(render(Kind::Eps, "X", &Info::default(), &History::default(), false).is_err());
        let zero = History { annual: points(&[("2025-12", 0.0)]), ..Default::default() };
        assert!(render(Kind::Eps, "X", &Info::default(), &zero, false).is_ok());
    }

    #[test]
    fn missing_quarter_is_not_compared() {
        let h = History {
            currency: "TWD".into(),
            quarterly: points(&[("2025-06", 1.0), ("2025-12", 2.0), ("2026-03", 2.0)]),
            ..Default::default()
        };
        let t = render(Kind::Eps, "TSM", &Info::default(), &h, false).unwrap();
        assert_eq!(words(&t, "직전 분기 대비"), ["-", "-", "0.0%"]);
        assert!(!t.contains("1년 전 대비") && t.contains("ADR 1주와 다름"), "{t}");
    }

    #[test]
    fn per_marks_losses_and_now() {
        let h = History {
            currency: "KRW".into(),
            quarterly: points(&[("2026-06", 20.0), ("2026-09", 10.0)]),
            annual: points(&[("2023-12", -23.9), ("2024-12", 40.0), ("2025-12", 50.0)]),
        };
        let info = Info { per: Some(5.0), ..Default::default() };
        let t = render(Kind::Per, "035720", &info, &h, false).unwrap();
        assert!(t.contains("지금 PER 5.0배, 2026-09 10.0배 대비 ▼50.0%") && t.contains("적자"), "{t}");
        assert_eq!(words(&t, "직전 분기 대비"), ["-", "▼50.0%"]);
        assert_eq!(words(&t, "전년 대비"), ["-", "-", "▲25.0%"]);
        // 적자 PER은 0선 아래로 그리지 않는다
        assert!(!t.contains("-23") && t.lines().filter(|l| l.contains("───")).count() == 2, "{t}");
    }
}
