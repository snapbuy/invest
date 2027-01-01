//! 예상 배당금으로 계산한 배당락과 실제 하락의 오차
//!
//! 예상 배당금은 배당락 전에 이미 알려진 지난 배당에서만 고른다. 실제 하락에서는 그날 시장이 움직인 몫을
//! 배당락 전 [`ESTIMATION`]거래일의 베타로 뺀다. 시장 수익률에는 시장 ETF 자신의 분배금을 더해 둔다.

use std::collections::HashMap;

use tossinvest_core::candle::Candle;
use tossinvest_core::date::{day_number as day, ymd};
use tossinvest_core::dividend::{decision_of, Decision, Kind, Payment, Prices};

use crate::evt::{ESTIMATION, GAP};

/// 작년 같은 때로 보는 날짜 차이
const NEAR: i64 = 45;
/// 95% 구간을 내는 가장 적은 배당락 횟수
pub const MIN_EVENTS: usize = 5;

/// 예상 배당금을 고르는 법
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Rule {
    /// 작년 같은 때의 배당. 없으면 직전 배당. 결산 배당이 유난히 큰 국내 종목에 맞는다
    LastYear,
    /// 직전 배당. 분기마다 같은 금액을 주는 해외 종목에 맞는다
    Previous,
}

/// `date`의 배당락을 앞두고 `past`(그 전 배당, 오래된 순)만 보고 짚은 배당금
fn expect(past: &[Payment], date: &str, rule: Rule) -> Option<f64> {
    let previous = past.last()?.amount;
    if rule == Rule::Previous {
        return Some(previous);
    }
    let target = day(date)? - 365;
    let near = past.iter().filter_map(|p| Some(((day(&p.date)? - target).abs(), p.amount)));
    let same = near.filter(|(gap, _)| *gap <= NEAR).min_by_key(|(gap, _)| *gap);
    Some(same.map_or(previous, |(_, amount)| amount))
}

/// 배당락 한 번. 하락은 모두 전날 종가에 대한 비율이고 시장 몫을 뺀 값
#[derive(Debug, Clone, PartialEq)]
pub struct Event {
    pub date: String,
    pub expected: f64,
    pub actual: f64,
    /// 공시를 찾은 배당만
    pub kind: Option<Kind>,
    /// 사전공시면 true, 사후공시면 false
    pub announced_before: Option<bool>,
    /// 예상 배당금 ÷ 전날 종가
    pub theory: f64,
    /// 전날 종가 → 시가
    pub open: f64,
    /// 전날 종가 → 종가
    pub close: f64,
}

/// 오차율. 0이면 이론대로, -0.4면 이론의 60%만 내렸다
pub fn error(drop: f64, theory: f64) -> f64 {
    drop / theory - 1.0
}

/// 거래일마다 (날짜, 종목 봉, 시장의 전날 종가 대비 시가·종가 수익률). 첫날의 시장 수익률은 0
fn days<'a>(stock: &'a Prices, market: Option<&Prices>) -> Vec<(&'a Candle, f64, f64)> {
    let Some(market) = market else { return stock.candles.iter().map(|c| (c, 0.0, 0.0)).collect() };
    let base: HashMap<&str, &Candle> = market.candles.iter().map(|c| (c.ts.as_str(), c)).collect();
    let paid: HashMap<&str, f64> = market.payments.iter().map(|p| (p.date.as_str(), p.amount)).collect();
    let mut before = None;
    let both = stock.candles.iter().filter_map(|c| Some((c, *base.get(c.ts.as_str())?)));
    both.map(|(c, m)| {
        let back = paid.get(c.ts.as_str()).copied().unwrap_or(0.0);
        let change = |v: f64| before.map_or(0.0, |b: f64| (v + back) / b - 1.0);
        let row = (c, change(m.o), change(m.c));
        before = Some(m.c);
        row
    })
    .collect()
}

fn beta(pairs: &[(f64, f64)]) -> f64 {
    let n = pairs.len() as f64;
    let (x, y) = pairs.iter().fold((0.0, 0.0), |(x, y), p| (x + p.0 / n, y + p.1 / n));
    let (cov, var) = pairs.iter().fold((0.0, 0.0), |(c, v), p| (c + (p.0 - x) * (p.1 - y), v + (p.1 - y).powi(2)));
    if var > 0.0 {
        cov / var
    } else {
        0.0
    }
}

/// 배당락마다 이론과 실제. 베타를 잴 자료가 앞에 없는 때와 예상할 지난 배당이 없는 때는 뺀다.
/// 배당락 전에 공시한 배당은 그 금액을 예상 배당금으로 쓴다. `market`이 None이면 시장 몫을 빼지 않는다
pub fn events(stock: &Prices, market: Option<&Prices>, decisions: &[Decision], rule: Rule) -> Vec<Event> {
    let rows = days(stock, market);
    let index: HashMap<&str, usize> = rows.iter().enumerate().map(|(i, r)| (r.0.ts.as_str(), i)).collect();
    let event = |(i, p): (usize, &Payment)| {
        let at = *index.get(p.date.as_str())?;
        let first = at.checked_sub(GAP + ESTIMATION)?;
        let decision = decision_of(decisions, p);
        let announced_before = decision.map(|d| d.before(&p.date));
        let expected = match announced_before {
            Some(true) => p.amount,
            _ => {
                let past = &stock.payments[..i];
                // 결산배당은 지난 결산배당에서, 분기·중간배당은 지난 분기·중간배당에서 짚는다
                let last = |p: &Payment| decision_of(decisions, p).is_some_and(|d| d.kind == Kind::Final);
                let same = decision
                    .map(|d| d.kind == Kind::Final)
                    .map(|is_last| past.iter().filter(|p| last(p) == is_last).cloned().collect::<Vec<_>>());
                let past = same.as_deref().filter(|s| !s.is_empty()).unwrap_or(past);
                expect(past, &p.date, rule)?
            }
        };
        let before = rows[at.checked_sub(1)?].0.c;
        let past: Vec<_> = (first.max(1)..at - GAP).map(|k| (rows[k].0.c / rows[k - 1].0.c - 1.0, rows[k].2)).collect();
        let b = beta(&past);
        let (today, market_open, market_close) = rows[at];
        Some(Event {
            date: p.date.clone(),
            expected,
            actual: p.amount,
            kind: decision.map(|d| d.kind),
            announced_before,
            theory: expected / before,
            open: 1.0 - today.o / before + b * market_open,
            close: 1.0 - today.c / before + b * market_close,
        })
    };
    stock.payments.iter().enumerate().filter_map(event).collect()
}

/// 여러 배당락을 합친 오차율과 95% 구간
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Overall {
    pub error: f64,
    /// [`MIN_EVENTS`]번 이상일 때만
    pub range: Option<(f64, f64)>,
}

/// 이론 하락의 합과 실제 하락의 합을 비교한다. 건별 오차율을 평균하면 배당이 작은 날이 결과를 흔든다
pub fn overall(events: &[&Event], drop: impl Fn(&Event) -> f64) -> Option<Overall> {
    let total: f64 = events.iter().map(|e| e.theory).sum();
    if total <= 0.0 {
        return None;
    }
    let ratio = events.iter().map(|e| drop(e)).sum::<f64>() / total;
    let n = events.len() as f64;
    let range = (events.len() >= MIN_EVENTS).then(|| {
        let left: f64 = events.iter().map(|e| (drop(e) - ratio * e.theory).powi(2)).sum();
        let half = t95(n - 1.0) * (left * n / (n - 1.0)).sqrt() / total;
        (ratio - half - 1.0, ratio + half - 1.0)
    });
    Some(Overall { error: ratio - 1.0, range })
}

/// 자유도 `df`인 t 분포의 양쪽 5% 지점 (정규분포에서 펼친 근사, 자유도 4에서 1.6% 작다)
fn t95(df: f64) -> f64 {
    let z: f64 = 1.959_964;
    let (z3, z5) = (z.powi(3), z.powi(5));
    z + (z3 + z) / (4.0 * df) + (5.0 * z5 + 16.0 * z3 + 3.0 * z) / (96.0 * df * df)
}

/// 확정 배당과 예상 배당의 차이(|예상 ÷ 확정 - 1|)의 중앙값. 금액을 이미 알았던 사전공시는 뺀다
pub fn forecast_error(events: &[Event]) -> Option<f64> {
    let mut gaps: Vec<f64> = events
        .iter()
        .filter(|e| e.announced_before != Some(true))
        .map(|e| (e.expected / e.actual - 1.0).abs())
        .collect();
    gaps.sort_by(f64::total_cmp);
    let mid = gaps.len() / 2;
    match gaps.len() {
        0 => None,
        n if n % 2 == 1 => Some(gaps[mid]),
        _ => Some((gaps[mid - 1] + gaps[mid]) / 2.0),
    }
}

/// 아직 자료에 없는 다음 배당락: 작년 배당에서 1년 뒤를 짚은 날짜와 예상 배당금.
/// 얼마 전에 지났지만 금액이 아직 올라오지 않은 것도 포함한다
pub fn next(payments: &[Payment], today: &str, rule: Rule) -> Option<Payment> {
    let today = day(today)?;
    let days: Vec<i64> = payments.iter().filter_map(|p| day(&p.date)).collect();
    let recent = &days[days.len().saturating_sub(12)..];
    let mut gaps: Vec<i64> = recent.windows(2).map(|w| w[1] - w[0]).collect();
    gaps.sort_unstable();
    // 달마다 주는 종목에서 앞뒤 달을 같은 배당으로 보지 않는다
    let near = gaps.get(gaps.len() / 2).map_or(NEAR, |g| (g / 2).min(NEAR));
    let due = days.iter().map(|d| d + 365).filter(|d| (today - NEAR..=today + 365).contains(d));
    let date = ymd(due.filter(|d| days.iter().all(|x| (x - d).abs() > near)).min()? * 86_400);
    let amount = expect(payments, &date, rule)?;
    Some(Payment { date, amount })
}

/// 금액을 공시했지만 배당 자료에는 아직 없는 가장 이른 배당. 기준일이 오래 지난 것은 뺀다
pub fn announced<'a>(payments: &[Payment], decisions: &'a [Decision], today: &str) -> Option<&'a Decision> {
    let since = ymd((day(today)? - NEAR) * 86_400);
    let waiting = decisions.iter().filter(|d| d.amount.is_some_and(|a| a > 0.0));
    let waiting = waiting.filter(|d| d.record.as_ref().is_some_and(|r| *r >= since));
    let paid = |d: &Decision| payments.iter().any(|p| decision_of(std::slice::from_ref(d), p).is_some());
    waiting.filter(|d| !paid(d)).min_by(|a, b| a.record.cmp(&b.record))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pay(date: &str, amount: f64) -> Payment {
        Payment { date: date.into(), amount }
    }

    fn near(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    #[test]
    fn expected_uses_only_the_past() {
        let all = [pay("2025-03-28", 365.0), pay("2025-12-29", 566.0), pay("2026-03-30", 372.0)];
        assert_eq!(expect(&all, "2026-12-29", Rule::LastYear), Some(566.0));
        assert_eq!(expect(&all, "2026-12-29", Rule::Previous), Some(372.0));
        // 작년 같은 때 배당이 없으면 직전 배당
        assert_eq!(expect(&all, "2026-08-20", Rule::LastYear), Some(372.0));
        assert_eq!(expect(&[], "2026-08-20", Rule::Previous), None);
    }

    fn d_final(p: &Payment) -> Decision {
        let record = Some(p.date.clone());
        Decision { announced: p.date.clone(), kind: Kind::Final, amount: None, record }
    }

    /// 시장은 하루 걸러 ±1%, 종목은 그 2배로 움직이고 마지막 날만 배당락
    fn sample(open: f64, close: f64, market_last: f64) -> (Prices, Prices) {
        let n = ESTIMATION + GAP + 1;
        let (mut s, mut m) = (100.0, 50.0);
        let (mut stock, mut market) = (Prices::default(), Prices::default());
        let bar = |i: usize, o, c| Candle { ts: ymd(i as i64 * 86_400), o, h: o, l: c, c, v: 0.0 };
        for i in 0..n {
            let r = if i % 2 == 0 { 0.01 } else { -0.01 };
            (s, m) = (s * (1.0 + 2.0 * r), m * (1.0 + r));
            stock.candles.push(bar(i, s, s));
            market.candles.push(bar(i, m, m));
        }
        stock.candles.push(bar(n, s * open, s * close));
        // 시장 ETF도 같은 날 분배금 1%를 준다
        market.candles.push(bar(n, m * (market_last - 0.01), m * (market_last - 0.01)));
        market.payments = vec![Payment { date: ymd(n as i64 * 86_400), amount: m * 0.01 }];
        stock.payments = vec![
            Payment { date: ymd((n as i64 - 90) * 86_400), amount: s * 0.02 },
            Payment { date: ymd(n as i64 * 86_400), amount: s * 0.03 },
        ];
        (stock, market)
    }

    #[test]
    fn market_share_is_removed_from_the_drop() {
        // 시장이 1% 올라 베타 2인 종목은 2% 올랐어야 한다. 시가는 그대로, 종가는 1% 상승
        let (stock, market) = sample(1.0, 1.01, 1.01);
        let list = events(&stock, Some(&market), &[], Rule::Previous);
        assert_eq!(list.len(), 1, "베타를 잴 자료가 없는 첫 배당은 빠진다");
        let e = &list[0];
        assert!(near(e.theory, 0.02) && near(e.open, 0.02) && near(e.close, 0.01), "{e:?}");
        assert!(near(error(e.close, e.theory), -0.5));
        assert!(near(forecast_error(&list).unwrap(), 1.0 / 3.0));
        // 배당락 전에 공시했으면 그 금액이 예상 배당금이다
        let ex = stock.payments[1].clone();
        let mut d =
            Decision { announced: "1970-06-01".into(), kind: Kind::Quarterly, amount: None, record: Some(ex.date) };
        let known = events(&stock, Some(&market), &[d.clone()], Rule::Previous);
        assert!(near(known[0].theory, 0.03) && known[0].kind == Some(Kind::Quarterly), "{known:?}");
        assert_eq!((known[0].announced_before, forecast_error(&known)), (Some(true), None));
        d.announced = "1971-01-01".into();
        let late = &events(&stock, Some(&market), &[d], Rule::Previous)[0];
        assert!(near(late.theory, 0.02) && late.announced_before == Some(false));
        // 직전 배당이 결산배당이면 분기배당의 예상에 쓰지 않는다. 지난 분기배당이 없을 때만 쓴다
        let quarterly = Decision { record: Some(stock.payments[1].date.clone()), ..d_final(&stock.payments[1]) };
        let quarterly = Decision { kind: Kind::Quarterly, announced: "1971-01-01".into(), ..quarterly };
        let mut more = stock.clone();
        let old = Payment { date: ymd((day(&stock.payments[0].date).unwrap() - 90) * 86_400), amount: 1.0 };
        let list = [d_final(&stock.payments[0]), quarterly];
        let only_final = events(&stock, None, &list, Rule::Previous)[0].expected;
        more.payments.insert(0, old);
        assert!(near(only_final, stock.payments[0].amount));
        assert!(near(events(&more, None, &list, Rule::Previous)[0].expected, 1.0));
        let raw = &events(&stock, None, &[], Rule::Previous)[0];
        assert!(near(raw.open, 0.0) && near(raw.close, -0.01), "{raw:?}");
    }

    #[test]
    fn overall_compares_sums() {
        let e = |theory: f64, close: f64| Event {
            date: String::new(),
            expected: 1.0,
            actual: 1.0,
            kind: None,
            announced_before: None,
            theory,
            open: theory,
            close,
        };
        let list = [e(0.04, 0.02), e(0.01, 0.01), e(0.01, 0.0), e(0.02, 0.02), e(0.02, 0.0)];
        let list: Vec<&Event> = list.iter().collect();
        let all = overall(&list, |e| e.close).unwrap();
        let (low, high) = all.range.unwrap();
        // 잔차 제곱합 0.00025, t(4) 근사 2.73
        assert!(near(all.error, -0.5) && near((low + high) / 2.0, -0.5), "{all:?}");
        assert!((high - low - 2.0 * 2.7317 * (0.00025f64 * 1.25).sqrt() / 0.1).abs() < 1e-3, "{all:?}");
        assert_eq!(overall(&list[..4], |e| e.close).unwrap().range, None);
        assert_eq!(overall(&list, |e| e.open).unwrap().range, Some((0.0, 0.0)));
        assert!(overall(&[], |e| e.close).is_none());
    }

    #[test]
    fn announced_but_not_paid_yet() {
        let d = |record: &str| Decision {
            announced: "2027-02-04".into(),
            kind: Kind::Final,
            amount: Some(700.0),
            record: Some(record.into()),
        };
        let list = [d("2026-02-28"), d("2027-02-28"), d("2027-05-10")];
        let found = |paid: &[Payment]| announced(paid, &list, "2027-02-10").map(|d| d.record.clone().unwrap());
        assert_eq!(found(&[]).unwrap(), "2027-02-28");
        assert_eq!(found(&[pay("2027-02-25", 700.0)]).unwrap(), "2027-05-10");
    }

    #[test]
    fn next_is_one_year_after_a_payment_without_a_match() {
        let quarterly = [
            pay("2025-09-29", 370.0),
            pay("2025-12-29", 566.0),
            pay("2026-03-30", 372.0),
            pay("2026-06-29", 374.0),
            pay("2026-09-29", 4601.0),
        ];
        // 지났지만 금액이 아직 없는 12월 배당
        assert_eq!(next(&quarterly, "2027-01-01", Rule::LastYear), Some(pay("2026-12-29", 566.0)));
        assert_eq!(next(&quarterly, "2027-02-20", Rule::LastYear), Some(pay("2027-03-30", 372.0)));
        let monthly: Vec<Payment> = (0..14).map(|i| pay(&ymd((20_000 + i * 30) * 86_400), 1.0)).collect();
        let today = ymd((20_000 + 13 * 30 + 5) * 86_400);
        let date = next(&monthly, &today, Rule::Previous).unwrap().date;
        assert!((10..=45).contains(&(day(&date).unwrap() - day(&today).unwrap())), "{date}");
        assert_eq!(next(&quarterly[..1], "2030-01-01", Rule::LastYear), None);
    }
}
