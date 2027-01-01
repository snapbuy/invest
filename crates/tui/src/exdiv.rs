//! `toss-ticker div ex <종목...>`: 예상 배당금으로 계산한 배당락과 실제 하락의 오차율 표

use tossinvest_analytics::exdiv::{
    announced, error, events, forecast_error, next, overall, Event, Overall, Rule, MIN_EVENTS,
};
use tossinvest_core::dividend::{Decision, Kind, Prices};
use tossinvest_core::finance::Info;
use tossinvest_core::symbol::is_kr;

use crate::dividend::{money, notice_failed, timing, NOTICE_NOTE};
use crate::finance::cashflow::{BOLD, DIM, RST};
use crate::text::{pad, rpad};

/// 표에 넣을 최근 배당락 횟수
const ROWS: usize = 12;

fn percent(v: f64) -> String {
    format!("{:+.0}%", v * 100.0)
}

fn line(label: &str, all: Overall) -> String {
    let move_ = all.error + 1.0;
    let fell = if move_ >= 0.0 {
        format!("이론의 {:.0}%만큼 하락", move_ * 100.0)
    } else {
        "이론과 달리 상승".to_string()
    };
    let mut out = format!("  {}{}  {fell}", pad(label, 10), rpad(&percent(all.error), 7));
    if let Some((low, high)) = all.range {
        let verdict = if low > 0.0 {
            "이론보다 더 내립니다"
        } else if high < 0.0 {
            "이론보다 덜 내립니다"
        } else {
            "이론과 다르다고 보기 어렵습니다"
        };
        out += &format!("  (95% 구간 {} ~ {})  {verdict}", percent(low), percent(high));
    }
    out + "\n"
}

fn table(list: &[Event], currency: &str) -> String {
    let noticed = list.iter().any(|e| e.kind.is_some());
    let cells = |date: &str, notice: [&str; 2], c: [&str; 7]| {
        let mut out = pad(date, 11);
        if noticed {
            out += &notice.map(|n| rpad(n, 5)).concat();
        }
        for (text, width) in c.iter().zip([10, 10, 8, 8, 7, 8, 7]) {
            out += &rpad(text, width);
        }
        out + "\n"
    };
    let titles = ["예상 배당", "확정 배당", "이론", "시가", "오차율", "종가", "오차율"];
    let mut out = cells("배당락일", ["구분", "공시"], titles);
    out += &format!("{}\n", "-".repeat(if noticed { 79 } else { 69 }));
    // 하락을 음수로 적는다
    let drop = |v: f64| format!("{:+.2}%", -v * 100.0);
    for e in list.iter().rev().take(ROWS) {
        out += &cells(
            &e.date,
            [e.kind.map_or("-", Kind::label), e.announced_before.map_or("-", timing)],
            [
                &money(e.expected, currency),
                &money(e.actual, currency),
                &drop(e.theory),
                &drop(e.open),
                &percent(error(e.open, e.theory)),
                &drop(e.close),
                &percent(error(e.close, e.theory)),
            ],
        );
    }
    out
}

/// 구분과 공시 시점으로 나눈 오차율. 나눌 것이 없으면 빈 글
fn groups(list: &[Event], bold: &str, rst: &str) -> String {
    type Pick = fn(&Event) -> bool;
    let picks: [(&str, Pick); 4] = [
        ("결산배당", |e| e.kind == Some(Kind::Final)),
        ("분기·중간배당", |e| e.kind.is_some_and(|k| k != Kind::Final)),
        ("사전공시", |e| e.announced_before == Some(true)),
        ("사후공시", |e| e.announced_before == Some(false)),
    ];
    let cell = |all: Option<Overall>| {
        let Some(all) = all else { return pad("-", 27) };
        let range =
            all.range.map_or("적어서 판단 안 함".into(), |(l, h)| format!("({} ~ {})", percent(l), percent(h)));
        pad(&format!("{} {range}", rpad(&percent(all.error), 6)), 27)
    };
    let mut out = String::new();
    for (label, pick) in picks {
        let part: Vec<&Event> = list.iter().filter(|e| pick(e)).collect();
        if !part.is_empty() {
            let (open, close) = (overall(&part, |e| e.open), overall(&part, |e| e.close));
            let row = format!(
                "  {}{}   {}{}",
                pad(label, 14),
                rpad(&format!("{}번", part.len()), 5),
                cell(open),
                cell(close)
            );
            out += &format!("{}\n", row.trim_end());
        }
    }
    if out.is_empty() {
        return out;
    }
    let head = format!(
        "  {}{}   {}{}",
        pad("", 14),
        rpad("횟수", 5),
        pad("시가 오차율 (95% 구간)", 27),
        "종가 오차율 (95% 구간)"
    );
    format!("\n{bold}나눠 보기{rst}\n{head}\n{out}")
}

/// `today`는 "YYYY-MM-DD"
pub struct Input<'a> {
    pub info: &'a Info,
    pub prices: &'a Prices,
    /// (이름, 일봉). None이면 시장 몫을 빼지 않는다
    pub market: Option<(&'a str, &'a Prices)>,
    /// 국내 배당 공시. 받지 못했으면 Err, 구분하지 않는 종목은 빈 목록
    pub decisions: &'a Result<Vec<Decision>, String>,
    pub today: &'a str,
}

/// 다음 배당락: 공시한 금액이 있으면 그것, 없으면 작년 배당에서 짚은 것
fn upcoming(i: &Input, decisions: &[Decision], rule: Rule, currency: &str, bold: &str, rst: &str) -> Option<String> {
    let last = i.prices.candles.last()?.c;
    let theory = |amount: f64| format!("{}  이론 하락 {:.2}%\n", money(amount, currency), amount / last * 100.0);
    if let Some(d) = announced(&i.prices.payments, decisions, i.today) {
        let (record, kind) = (d.record.as_deref()?, d.kind.label());
        let amount = theory(d.amount?);
        return Some(format!("다음 배당기준일 {bold}{record}{rst}  {}에 공시한 {kind}배당 {amount}", d.announced));
    }
    let n = next(&i.prices.payments, i.today, rule)?;
    let when = if n.date.as_str() > i.today { "" } else { " (지났다면 금액이 아직 자료에 없음)" };
    Some(format!("다음 배당락 {bold}{} 무렵{rst}{when}  예상 배당 {}", n.date, theory(n.amount)))
}

/// 화면 조각: 다음 배당락, 배당락별 표(`rows`일 때), 전체와 나눠 본 오차율, 읽는 법
fn body(code: &str, i: &Input, rows: bool, color: bool) -> String {
    let (bold, dim, rst) = if color { (BOLD, DIM, RST) } else { ("", "", "") };
    let (currency, rule, basis) = if is_kr(code) {
        ("KRW", Rule::LastYear, "작년 같은 때의 배당(없으면 직전 배당)")
    } else {
        ("USD", Rule::Previous, "직전 배당")
    };
    let decisions = i.decisions.as_deref().unwrap_or_default();
    let mut out = upcoming(i, decisions, rule, currency, bold, rst).unwrap_or_default();
    let list = events(i.prices, i.market.map(|m| m.1), decisions, rule);
    if list.is_empty() {
        return out + "견줄 배당락이 없습니다. 배당이 두 번 이상이고 그 앞에 1년 남짓의 일봉이 있어야 합니다\n";
    }
    if rows {
        out += &format!("\n{}", table(&list, currency));
    }
    out += &format!("\n{bold}전체{rst} {}부터 {}번\n", list[0].date, list.len());
    let all: Vec<&Event> = list.iter().collect();
    for (label, drop) in [("시가까지", (|e: &Event| e.open) as fn(&Event) -> f64), ("종가까지", |e| e.close)] {
        out += &overall(&all, drop).map_or(String::new(), |o| line(label, o));
    }
    if let Some(gap) = forecast_error(&list) {
        let which = if decisions.is_empty() { "" } else { "배당락 전에 금액을 몰랐던 때, " };
        out += &format!("  {which}예상 배당금과 확정 배당금의 차이는 중앙값 {:.1}%\n", gap * 100.0);
    }
    if list.len() < MIN_EVENTS {
        out += "  배당락이 적어 판단하지 않습니다\n";
    }
    out += &groups(&list, bold, rst);
    let removed = i.market.map_or(String::new(), |m| format!(". 하락은 {} 움직임을 뺀 값", m.0));
    let known = if decisions.is_empty() { "" } else { "사전공시면 그 금액, 아니면 " };
    out += &format!("\n{dim}예상 배당은 {known}{basis}{removed}\n");
    out += "오차율 = 실제 하락 ÷ 이론 하락 - 1, 이론 하락 = 예상 배당 ÷ 배당락 전날 종가\n";
    out += if rows {
        "한 번의 오차율은 그날 주가 움직임에 크게 흔들리니 전체를 보세요\n"
    } else {
        "배당락 하나하나는 div ex로 볼 수 있습니다\n"
    };
    out + rst
}

/// `div` 화면 끝에 붙는 요약
pub fn brief(code: &str, i: &Input, color: bool) -> String {
    let (bold, rst) = if color { (BOLD, RST) } else { ("", "") };
    format!("\n{bold}배당락 오차율{rst}\n{}", body(code, i, false, color))
}

/// `div ex` 화면
pub fn render(code: &str, i: &Input, color: bool) -> String {
    let (bold, dim, rst) = if color { (BOLD, DIM, RST) } else { ("", "", "") };
    let name = if i.info.name.is_empty() { String::new() } else { format!("{} ", i.info.name) };
    let mut out = format!("{bold}{name}({code}) 배당락 오차율{rst}\n{}{dim}", body(code, i, true, color));
    match i.decisions {
        Ok(list) if !list.is_empty() => out += &format!("{NOTICE_NOTE}\n"),
        Ok(_) => {}
        Err(e) => out += &format!("{}\n", notice_failed(e)),
    }
    out + &format!("자료: 야후 파이낸스{rst}\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text::vis_w;
    use tossinvest_core::candle::Candle;
    use tossinvest_core::date::ymd;
    use tossinvest_core::dividend::Payment;

    /// 90일마다 2%를 배당하고 배당락일마다 `drop`만큼 내리는 종목
    fn sample(count: i64, drop: f64) -> Prices {
        let date = |i: i64| ymd((20_000 + i) * 86_400);
        let paid = |i: i64| i > 200 && i % 90 == 0;
        let candle = |i| {
            let c = if paid(i) { 1000.0 * (1.0 - drop) } else { 1000.0 };
            Candle { ts: date(i), o: c, h: c, l: c, c, v: 0.0 }
        };
        Prices {
            candles: (0..count).map(candle).collect(),
            payments: (0..count).filter(|i| paid(*i)).map(|i| Payment { date: date(i), amount: 20.0 }).collect(),
        }
    }

    fn show(code: &str, info: &Info, prices: &Prices, list: Vec<Decision>, today: &str, color: bool) -> String {
        render(code, &Input { info, prices, market: None, decisions: &Ok(list), today }, color)
    }

    #[test]
    fn shows_rows_and_overall_error() {
        let info = Info { name: "가나다".into(), ..Default::default() };
        let t = show("000000", &info, &sample(1000, 0.012), vec![], "2027-06-01", false);
        assert!(!t.contains('\x1b') && t.starts_with("가나다 (000000) 배당락 오차율"), "{t}");
        assert!(t.contains("20        20  -2.00%  -1.20%   -40%  -1.20%   -40%"), "{t}");
        assert!(t.contains("이론의 60%만큼 하락  (95% 구간 -40% ~ -40%)  이론보다 덜 내립니다"), "{t}");
        assert!(t.contains("차이는 중앙값 0.0%") && !t.contains("움직임을 뺀"), "{t}");
        assert!(t.lines().take_while(|l| !l.contains("전체")).all(|l| vis_w(l) <= 80), "{t}");
        let up = show("000000", &info, &sample(500, -0.01), vec![], "2027-06-01", false);
        assert!(up.contains("-150%  이론과 달리 상승") && up.contains("판단하지 않습니다"), "{up}");
    }

    #[test]
    fn next_date_is_shown_even_without_history() {
        let p = Prices { payments: vec![Payment { date: "2026-02-02".into(), amount: 0.5 }], ..sample(100, 0.0) };
        let t = show("KO", &Info::default(), &p, vec![], "2027-01-01", true);
        assert!(t.contains("2027-02-02 무렵") && t.contains("예상 배당 $0.50  이론 하락 0.05%"), "{t}");
        assert!(t.contains("견줄 배당락이 없습니다"), "{t}");
        let passed = show("KO", &Info::default(), &p, vec![], "2027-02-10", false);
        assert!(passed.contains("지났다면 금액이 아직 자료에 없음"), "{passed}");
    }

    #[test]
    fn notices_split_the_overall_error() {
        let p = sample(1000, 0.012);
        let list = p.payments.iter().enumerate().map(|(i, x)| Decision {
            announced: if i % 2 == 0 { "2000-01-01".into() } else { "2090-01-01".into() },
            kind: if i % 4 == 0 { Kind::Final } else { Kind::Quarterly },
            amount: Some(20.0),
            record: Some(x.date.clone()),
        });
        let mut list: Vec<Decision> = list.collect();
        let t = show("000000", &Info::default(), &p, list.clone(), "2027-06-01", false);
        assert!(t.contains("구분 공시") && t.contains(" 분기 사후 ") && t.contains(" 결산 사전 "), "{t}");
        assert!(t.contains("나눠 보기") && t.contains("사전공시") && t.contains("적어서 판단 안 함"), "{t}");
        assert!(t.lines().take_while(|l| !l.contains("전체")).all(|l| vis_w(l) <= 80), "{t}");
        list.push(Decision { record: Some("2027-08-31".into()), announced: "2027-05-20".into(), ..list[0].clone() });
        let t = show("000000", &Info::default(), &p, list, "2027-06-01", false);
        assert!(t.contains("다음 배당기준일 2027-08-31  2027-05-20에 공시한 결산배당 20  이론 하락 2.00%"), "{t}");
        let failed = Input {
            info: &Info::default(),
            prices: &p,
            market: None,
            decisions: &Err("끊김".into()),
            today: "2027-06-01",
        };
        assert!(render("000000", &failed, false).contains("비웁니다: 끊김"));
        let short = brief("000000", &failed, false);
        assert!(short.contains("전체 ") && !short.contains("확정 배당 ") && short.contains("div ex로"), "{short}");
    }
}
