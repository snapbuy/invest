//! 계좌 전체 몬테카를로: 보유 종목을 같은 날의 등락끼리 함께 뽑아 계좌 가치의 분포를 본다
//!
//! 과거 하루를 모든 종목과 환율에 한꺼번에 적용하므로 같이 떨어지는 날이 그대로 남는다. 종목마다 따로 뽑으면
//! 90% 범위가 너무 좁다 (국내·미국 계좌 구성 5가지의 2016년 이후 일봉으로 20거래일 뒤를 견줘 보니 실제 가치가
//! 범위에 든 비율이 함께 뽑으면 85~92%, 따로 뽑으면 71~84%).

use std::collections::{BTreeSet, HashMap};

use tossinvest_core::candle::Candle;

use crate::returns::{correlation, covariance};

use super::{quantile, Band, Drift, Rng, MIN_SAMPLES, QUANTILES, TRADING_DAYS};

/// 따로 움직이는 경우는 경계 하나만 비교용으로 보므로 경로 수를 묶는다 (종목 수만큼 더 뽑아 느림)
const UNRELATED_PATHS: usize = 10_000;
/// 나쁜 쪽 몇 %를 "나쁜 경우"로 볼지
pub const TAIL: f64 = 0.05;

/// 보유 종목 하나. `value`는 지금 평가금액(원)
#[derive(Clone, Debug, PartialEq)]
pub struct Holding {
    pub value: f64,
    /// 달러 종목 (환율이 함께 움직이고, 한국 날짜로는 다음 날 새벽에 끝남)
    pub usd: bool,
    /// 일봉 (오래된 봉이 먼저)
    pub candles: Vec<Candle>,
}

/// 과거 하루마다의 원화 기준 로그수익률
#[derive(Clone, Debug, PartialEq)]
pub struct History {
    /// `days[날][열]`. 열은 보유 종목 순서이고, 달러 현금이 있으면 마지막 열
    days: Vec<Vec<f64>>,
    /// 열마다의 지금 금액(원)
    values: Vec<f64>,
    /// 보유 종목 수 (이 뒤의 열은 달러 현금)
    stocks: usize,
    /// 원화 현금
    krw: f64,
    /// 첫·마지막 등락의 날짜
    pub from: String,
    pub to: String,
}

fn by_date(cs: &[Candle]) -> HashMap<&str, f64> {
    cs.iter().filter(|c| c.c > 0.0).map(|c| (c.ts.get(..10).unwrap_or(&c.ts), c.c)).collect()
}

impl History {
    /// 모두 거래한 날의 최근 `days`개 등락. `fx`는 원/달러 일봉(한국 날짜)이고 None이면 환율이 그대로라고 본다.
    /// 등락이 [`MIN_SAMPLES`]개보다 적으면 None
    ///
    /// 한국 날짜 하루에는 그날의 국내 등락·환율과 그날 새벽에 끝난(전날) 미국 등락을 묶는다. 국내 종목은 간밤의 미국장을
    /// 따라 움직이므로, 같은 날짜끼리 묶으면 함께 움직이는 정도가 실제보다 작게 나온다.
    pub fn new(holdings: &[Holding], krw: f64, usd_cash: f64, fx: Option<&[Candle]>, days: usize) -> Option<History> {
        let maps: Vec<HashMap<&str, f64>> = holdings.iter().map(|h| by_date(&h.candles)).collect();
        let has_usd = usd_cash != 0.0 || holdings.iter().any(|h| h.usd);
        let fx = fx.filter(|_| has_usd).map(by_date);
        let all = || maps.iter().chain(&fx);
        let dates: BTreeSet<&str> =
            maps.first()?.keys().copied().filter(|d| all().all(|m| m.contains_key(d))).collect();
        let dates: Vec<&str> = dates.into_iter().collect();
        let change = |m: &HashMap<&str, f64>, i: usize| (m[dates[i]] / m[dates[i - 1]]).ln();
        let first = 2.max(dates.len().saturating_sub(days));
        let rows: Vec<Vec<f64>> = (first..dates.len())
            .map(|i| {
                let won = fx.as_ref().map_or(0.0, |m| change(m, i));
                let stock = |(h, m): (&Holding, &HashMap<&str, f64>)| {
                    if h.usd {
                        change(m, i - 1) + won
                    } else {
                        change(m, i)
                    }
                };
                holdings.iter().zip(&maps).map(stock).chain((usd_cash != 0.0).then_some(won)).collect()
            })
            .collect();
        if rows.len() < MIN_SAMPLES {
            return None;
        }
        Some(History {
            days: rows,
            values: holdings.iter().map(|h| h.value).chain((usd_cash != 0.0).then_some(usd_cash)).collect(),
            stocks: holdings.len(),
            krw,
            from: dates[first].to_string(),
            to: dates[dates.len() - 1].to_string(),
        })
    }

    pub fn samples(&self) -> usize {
        self.days.len()
    }

    /// 보유 종목끼리의 하루 등락 상관계수. 변동이 없는 종목은 None
    pub fn correlation(&self) -> Vec<Vec<Option<f64>>> {
        let series: Vec<Vec<f64>> = (0..self.stocks).map(|k| self.days.iter().map(|d| d[k]).collect()).collect();
        correlation(&covariance(&series))
    }

    /// 보유 종목마다의 지금 금액(원)
    pub fn stock_values(&self) -> Vec<f64> {
        self.values[..self.stocks].to_vec()
    }

    /// 지금 계좌 금액(원)
    pub fn total(&self) -> f64 {
        self.krw + self.values.iter().sum::<f64>()
    }

    /// 지금 가진 수량을 그대로 들고 있었다면 과거 계좌 금액이 얼마였는지 (오래된 날이 먼저, 마지막이 지금)
    pub fn past_totals(&self) -> Vec<f64> {
        let mut now = self.values.clone();
        let mut out = vec![self.total()];
        for day in self.days.iter().rev() {
            now.iter_mut().zip(day).for_each(|(v, r)| *v /= r.exp());
            out.push(self.krw + now.iter().sum::<f64>());
        }
        out.reverse();
        out
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Params {
    /// 앞으로 며칠(거래일)
    pub days: usize,
    pub paths: usize,
    /// 종목마다의 추세. 달러 현금(환율)에는 [`Drift::History`]일 때만 넣는다
    pub drift: Drift,
    /// 확률을 셀 계좌 금액 (지금의 배수). 1보다 작으면 이하로 줄어드는, 크면 이상으로 느는 확률
    pub levels: Vec<f64>,
    pub seed: u64,
}

/// 어떤 금액에 닿은 경로 수
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Reach {
    /// 마지막 날에
    pub end: usize,
    /// 도중 하루라도 (종가 기준)
    pub ever: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Sim {
    /// 0일(지금)부터 days일까지 계좌 금액 배수의 백분위
    pub bands: Vec<Band>,
    /// 마지막 날 계좌 금액 배수 (오름차순)
    pub finals: Vec<f64>,
    /// 경로마다의 최대 낙폭 (종가 기준 0~1, 오름차순)
    pub drawdowns: Vec<f64>,
    /// [`Params::levels`] 순서
    pub reach: Vec<Reach>,
    /// 마지막 날이 가장 나쁜 [`TAIL`]의 경로들에서 열마다의 평균 손익(원)
    pub tail_change: Vec<f64>,
    /// 종목이 서로 상관없이 움직인다면 마지막 날 하위 [`TAIL`]의 경계. 종목이 하나면 None
    pub unrelated: Option<f64>,
}

/// 과거 하루를 통째로 다시 뽑아 시뮬레이션. 금액이나 경로가 0이면 None
pub fn simulate(h: &History, p: &Params) -> Option<Sim> {
    let total = h.total();
    if total <= 0.0 || p.paths == 0 {
        return None;
    }
    let cols = h.values.len();
    let n = h.days.len();
    // 하루 등락의 배수. 평균을 빼고 원하는 추세를 더한다
    let shift: Vec<f64> = (0..cols)
        .map(|c| match p.drift {
            Drift::History => 0.0,
            Drift::Annual(pct) => {
                let mean = h.days.iter().map(|d| d[c]).sum::<f64>() / n as f64;
                let mu = if c < h.stocks { (1.0 + pct / 100.0).ln() / TRADING_DAYS } else { 0.0 };
                mu - mean
            }
        })
        .collect();
    let growth: Vec<Vec<f64>> =
        h.days.iter().map(|d| d.iter().zip(&shift).map(|(r, s)| (r + s).exp()).collect()).collect();

    let mut rng = Rng(p.seed);
    let start: Vec<f64> = h.values.iter().map(|v| v / total).collect();
    let cash = h.krw / total;
    // 경로마다 열별 금액을 이어 붙인 것
    let mut parts: Vec<f64> = start.iter().copied().cycle().take(cols * p.paths).collect();
    let mut totals = vec![1.0f64; p.paths];
    // 경로마다의 지금까지 최고·최저 금액, 최대 낙폭
    let mut seen = vec![(1.0f64, 1.0f64, 0.0f64); p.paths];
    let mut bands = vec![[1.0; 5]];
    let mut sorted = Vec::new();
    for _ in 0..p.days {
        for ((part, now), (peak, low, dd)) in parts.chunks_exact_mut(cols).zip(&mut totals).zip(&mut seen) {
            let day = &growth[rng.index(n)];
            *now = cash;
            for (v, g) in part.iter_mut().zip(day) {
                *v *= g;
                *now += *v;
            }
            *peak = peak.max(*now);
            *low = low.min(*now);
            *dd = dd.max(1.0 - *now / *peak);
        }
        sorted.clone_from(&totals);
        sorted.sort_unstable_by(f64::total_cmp);
        bands.push(QUANTILES.map(|q| quantile(&sorted, q)));
    }

    let count = |f: &dyn Fn(usize) -> bool| (0..p.paths).filter(|&i| f(i)).count();
    let reach = p
        .levels
        .iter()
        .map(|&l| {
            if l < 1.0 {
                Reach { end: count(&|i| totals[i] <= l), ever: count(&|i| seen[i].1 <= l) }
            } else {
                Reach { end: count(&|i| totals[i] >= l), ever: count(&|i| seen[i].0 >= l) }
            }
        })
        .collect();

    let mut order: Vec<usize> = (0..p.paths).collect();
    order.sort_unstable_by(|&a, &b| totals[a].total_cmp(&totals[b]));
    let worst = &order[..((p.paths as f64 * TAIL).ceil() as usize).clamp(1, p.paths)];
    let tail_change = (0..cols)
        .map(|c| {
            let end = worst.iter().map(|&i| parts[i * cols + c]).sum::<f64>() / worst.len() as f64;
            (end - start[c]) * total
        })
        .collect();

    let mut drawdowns: Vec<f64> = seen.iter().map(|s| s.2).collect();
    drawdowns.sort_unstable_by(f64::total_cmp);
    let unrelated = (h.stocks > 1).then(|| {
        totals.truncate(UNRELATED_PATHS);
        for (i, now) in totals.iter_mut().enumerate() {
            let part = &mut parts[i * cols..(i + 1) * cols];
            part.copy_from_slice(&start);
            for (c, v) in part.iter_mut().enumerate() {
                *v *= (0..p.days).map(|_| growth[rng.index(n)][c]).product::<f64>();
            }
            *now = cash + part.iter().sum::<f64>();
        }
        totals.sort_unstable_by(f64::total_cmp);
        quantile(&totals, TAIL)
    });
    Some(Sim { bands, finals: sorted, drawdowns, reach, tail_change, unrelated })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 날마다의 등락(%)으로 만든 일봉
    fn candles(changes: impl IntoIterator<Item = f64>) -> Vec<Candle> {
        let mut c = 100.0;
        std::iter::once(0.0)
            .chain(changes)
            .enumerate()
            .map(|(i, r)| {
                c *= 1.0 + r / 100.0;
                let ts = format!("2026-{:02}-{:02}T00:00:00+09:00", i / 28 + 1, i % 28 + 1);
                Candle { ts, o: c, h: c, l: c, c, v: 1.0 }
            })
            .collect()
    }

    /// 시드마다 서로 상관없는 하루 2%짜리 등락
    fn wave(n: usize, seed: u64) -> Vec<f64> {
        let mut r = Rng(seed);
        (0..n).map(|_| 2.0 * r.normal()).collect()
    }

    fn kr(value: f64, changes: Vec<f64>) -> Holding {
        Holding { value, usd: false, candles: candles(changes) }
    }

    fn params() -> Params {
        Params { days: 20, paths: 20_000, drift: Drift::Annual(0.0), levels: vec![0.95, 0.9, 1.05], seed: 1 }
    }

    fn run(hs: &[Holding], krw: f64) -> Sim {
        simulate(&History::new(hs, krw, 0.0, None, 250).unwrap(), &params()).unwrap()
    }

    #[test]
    fn one_stock_matches_the_single_stock_simulation() {
        let cs = candles(wave(250, 3));
        let single = super::super::simulate(
            &cs[1..],
            &super::super::Params {
                days: 20,
                paths: 20_000,
                past: 250,
                model: super::super::Model::Bootstrap,
                drift: Drift::Annual(0.0),
                target: None,
                stop: None,
                seed: 1,
            },
        )
        .unwrap();
        let s = run(&[Holding { value: 5e6, usd: false, candles: cs }], 0.0);
        for (a, b) in s.finals.iter().zip(&single.finals) {
            assert!((a - b).abs() < 1e-9, "{a} {b}");
        }
        assert_eq!((s.bands.len(), s.unrelated), (21, None));
        assert!((s.drawdowns[10_000] - single.drawdowns[10_000]).abs() < 1e-9);
    }

    #[test]
    fn stocks_that_move_together_do_not_diversify() {
        let (a, b) = (wave(250, 3), wave(250, 4));
        let same = run(&[kr(1e6, a.clone()), kr(1e6, a.clone())], 0.0);
        let alone = run(&[kr(2e6, a.clone())], 0.0);
        assert!((same.finals[1000] - alone.finals[1000]).abs() < 1e-9);
        // 서로 상관없다면 √2배만큼 덜 흔들린다
        let ratio = same.unrelated.unwrap().ln() / quantile(&same.finals, TAIL).ln();
        assert!((ratio - 0.707).abs() < 0.05, "{ratio}");
        // 반대로 움직이면 거의 흔들리지 않는다
        let hedge = run(&[kr(1e6, a.clone()), kr(1e6, a.iter().map(|x| -x).collect())], 0.0);
        assert!(hedge.finals[1000] > 0.97, "{}", hedge.finals[1000]);
        let mixed = run(&[kr(1e6, a), kr(1e6, b)], 0.0);
        assert!(mixed.finals[1000] > alone.finals[1000]);
    }

    #[test]
    fn us_stock_leads_the_next_korean_day() {
        let a = wave(250, 3);
        // 국내 종목은 전날 미국 종목의 등락을 하루 늦게 따라간다
        let late: Vec<f64> = std::iter::once(0.0).chain(a.iter().copied()).take(a.len()).collect();
        let us = Holding { usd: true, ..kr(1e6, a) };
        // 달러 현금의 환율 열은 종목이 아니라서 들어가지 않는다
        let c = History::new(&[us, kr(1e6, late)], 0.0, 1e6, None, 250).unwrap().correlation();
        assert_eq!((c.len(), c[0].len()), (2, 2));
        assert!(c[0][1].unwrap() > 0.999, "{c:?}");
    }

    #[test]
    fn cash_softens_the_account_and_losses_add_up() {
        let a = wave(250, 3);
        let full = run(&[kr(1e6, a.clone())], 0.0);
        let h = [kr(3e5, a), kr(2e5, wave(250, 9))];
        let s = run(&h[..1], 3e5);
        assert!((1.0 - s.finals[1000] - (1.0 - full.finals[1000]) / 2.0).abs() < 1e-9);
        // 종목별 손익의 합 = 나쁜 5% 경로의 평균 손익
        let s = run(&h, 5e5);
        let want = (super::super::tail_mean(&s.finals, TAIL) - 1.0) * 1e6;
        assert!((s.tail_change.iter().sum::<f64>() - want).abs() < 1.0, "{:?} {want}", s.tail_change);
    }

    #[test]
    fn counts_reaching_each_level() {
        let s = run(&[kr(1e6, wave(250, 3))], 0.0);
        let below = |l: f64| s.finals.iter().filter(|&&x| x <= l).count();
        assert_eq!((s.reach[0].end, s.reach[1].end), (below(0.95), below(0.9)));
        assert_eq!(s.reach[2].end, s.finals.iter().filter(|&&x| x >= 1.05).count());
        assert!(s.reach.iter().all(|r| r.ever > r.end && r.end > 0), "{:?}", s.reach);
    }

    #[test]
    fn us_day_is_paired_with_the_next_korean_day() {
        // 미국이 움직인 다음 날 국내가 똑같이 움직이는 경우: 한 묶음으로 봐야 함께 움직인다
        let us = wave(250, 3);
        let mut korea = us.clone();
        korea.rotate_right(1);
        let hs = [kr(1e6, korea), Holding { value: 1e6, usd: true, candles: candles(us) }];
        let h = History::new(&hs, 0.0, 0.0, None, 200).unwrap();
        assert_eq!(h.samples(), 200);
        assert!(h.days.iter().all(|d| (d[0] - d[1]).abs() < 1e-9));
    }

    #[test]
    fn exchange_rate_moves_dollar_assets_only() {
        let flat = || vec![0.0; 100];
        let fx = candles((0..100).map(|i| if i % 2 == 0 { 1.0 } else { -1.0 }));
        let hs = [kr(1e6, flat()), Holding { value: 1e6, usd: true, candles: candles(flat()) }];
        let h = History::new(&hs, 0.0, 5e5, Some(&fx), 250).unwrap();
        assert_eq!((h.samples(), h.total()), (99, 2.5e6));
        assert!(h.days.iter().all(|d| d[0] == 0.0 && d[1].abs() > 0.009 && d[1] == d[2]));
        // 추세를 넣어도 환율에는 넣지 않는다
        let s = simulate(&h, &Params { drift: Drift::Annual(100.0), days: 252, ..params() }).unwrap();
        let want = (2e6 * 2.0 + 5e5) / 2.5e6;
        assert!((s.bands[252][2] - want).abs() < 0.1, "{} {want}", s.bands[252][2]);
        // 국내 종목뿐이면 환율이 빠진 날 때문에 표본이 줄지 않는다
        let h = History::new(&hs[..1], 0.0, 0.0, Some(&fx[..50]), 250).unwrap();
        assert_eq!(h.samples(), 99);
    }

    #[test]
    fn past_totals_replay_todays_holdings() {
        let hs = [kr(1.1e6, [vec![0.0; 60], vec![10.0]].concat())];
        let past = History::new(&hs, 1e6, 0.0, None, 250).unwrap().past_totals();
        assert_eq!(past.len(), 61);
        assert!((past[60] - 2.1e6).abs() < 1e-3 && (past[59] - 2e6).abs() < 1e-3, "{past:?}");
    }

    #[test]
    fn needs_enough_common_days() {
        let short = |n| kr(1e6, wave(n, 3));
        assert!(History::new(&[short(250), short(30)], 0.0, 0.0, None, 250).is_none());
        assert_eq!(History::new(&[short(250), short(31)], 0.0, 0.0, None, 250).unwrap().samples(), 30);
        assert!(History::new(&[], 1e6, 0.0, None, 250).is_none());
    }
}
