//! 한 종목의 수익률이 유난했던 구간 찾기와 이벤트 스터디
//!
//! 구간을 많이 뒤지면 아무 일이 없어도 유의해 보이는 구간이 나온다. 그래서 날마다 수익률의 부호를 무작위로 뒤집은
//! 가짜 주가에서도 똑같이 뒤져, 실제 구간만큼 강한 구간이 얼마나 자주 나오는지를 p값으로 쓴다. 부호만 바꾸므로
//! 변동성이 몰리는 모양은 그대로 남는다. 수익률은 모두 로그 수익률이고, 난수는 시드로 정해져 결과가 늘 같다.

use std::collections::HashMap;

use tossinvest_core::candle::Candle;

use crate::montecarlo::Rng;

/// 찾는 구간의 가장 짧은 길이 (거래일)
pub const MIN_WINDOW: usize = 20;
/// 시장모형을 맞추는 사건 전 기간과, 사건과의 간격 (거래일)
pub const ESTIMATION: usize = 250;
pub const GAP: usize = 10;
/// 사건일을 포함한 사건 창의 길이: 그날과 다음 거래일
pub const SPAN: usize = 2;

/// 한 번에 나란히 계산하는 가짜 주가 수
const LANES: usize = 8;
const BATCHES: usize = 250;
const SEED: u64 = 20_270_101;

/// 같은 날짜로 맞춘 로그 수익률
#[derive(Debug, PartialEq)]
pub struct Aligned {
    /// 수익률이 난 날 "YYYY-MM-DD" (오래된 날이 먼저)
    pub dates: Vec<String>,
    pub stock: Vec<f64>,
    pub market: Vec<f64>,
}

/// 두 종목이 모두 거래된 날만 남긴다. 수익률이 하나도 안 나오면 None
pub fn align(stock: &[Candle], market: &[Candle]) -> Option<Aligned> {
    let day = |c: &Candle| c.ts.get(..10).unwrap_or(&c.ts).to_string();
    let base: HashMap<String, f64> = market.iter().filter(|c| c.c > 0.0).map(|c| (day(c), c.c)).collect();
    let mut both: Vec<(String, f64, f64)> = stock
        .iter()
        .filter(|c| c.c > 0.0)
        .filter_map(|c| {
            let d = day(c);
            base.get(&d).map(|m| (d.clone(), c.c, *m))
        })
        .collect();
    both.sort_by(|a, b| a.0.cmp(&b.0));
    both.dedup_by(|a, b| a.0 == b.0);
    (both.len() > 1).then(|| Aligned {
        dates: both[1..].iter().map(|x| x.0.clone()).collect(),
        stock: both.windows(2).map(|w| (w[1].1 / w[0].1).ln()).collect(),
        market: both.windows(2).map(|w| (w[1].2 / w[0].2).ln()).collect(),
    })
}

/// 로그 수익률 → %
pub fn percent(log: f64) -> f64 {
    log.exp_m1() * 100.0
}

/// 가장 강한 구간. 수익률의 `from..to`번째 날
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Window {
    pub from: usize,
    pub to: usize,
    /// 누적 로그 수익률
    pub total: f64,
    /// 누적 수익률 ÷ √(날마다의 수익률² 합)
    pub z: f64,
    /// 아무 추세가 없을 때 이만큼 강한 구간이 하나라도 나올 확률
    pub p: f64,
}

/// 누적합. `out[i]`는 앞 i개의 합
fn prefix(x: impl Iterator<Item = f64>) -> Vec<f64> {
    let mut sum = 0.0;
    std::iter::once(0.0)
        .chain(x.map(|v| {
            sum += v;
            sum
        }))
        .collect()
}

/// 부호를 무작위로 뒤집은 주가 [`LANES`]개마다 가장 강한 구간의 z²
fn null_batch(x: &[f64], squares: &[f64], seed: u64) -> [f64; LANES] {
    let mut rng = Rng(seed);
    let mut rows = Vec::with_capacity(x.len() + 1);
    let mut sum = [0.0; LANES];
    rows.push(sum);
    for &v in x {
        let bits = rng.next();
        for (k, s) in sum.iter_mut().enumerate() {
            // 아래쪽보다 고른 위쪽 비트를 쓴다
            *s += if bits >> (63 - k) & 1 == 1 { v } else { -v };
        }
        rows.push(sum);
    }
    let mut best = [0.0; LANES];
    for len in MIN_WINDOW..=x.len() {
        for ((a, b), (qa, qb)) in rows.iter().zip(&rows[len..]).zip(squares.iter().zip(&squares[len..])) {
            let q = qb - qa;
            if q <= 0.0 {
                continue; // 거래 정지로 값이 그대로인 구간
            }
            let inv = 1.0 / q;
            for k in 0..LANES {
                let d = b[k] - a[k];
                let z2 = d * d * inv;
                if z2 > best[k] {
                    best[k] = z2;
                }
            }
        }
    }
    best
}

/// 모든 시작일과 길이([`MIN_WINDOW`]일 이상)에서 가장 강한 구간. 자료가 짧거나 움직임이 없으면 None
pub fn strongest(x: &[f64]) -> Option<Window> {
    strongest_with(x, BATCHES, SEED)
}

fn strongest_with(x: &[f64], batches: usize, seed: u64) -> Option<Window> {
    let sums = prefix(x.iter().copied());
    let squares = prefix(x.iter().map(|v| v * v));
    let mut best: Option<Window> = None;
    for len in MIN_WINDOW..=x.len() {
        for from in 0..=x.len() - len {
            let (total, q) = (sums[from + len] - sums[from], squares[from + len] - squares[from]);
            let z = total / q.sqrt();
            if q > 0.0 && best.is_none_or(|b| z.abs() > b.z.abs()) {
                best = Some(Window { from, to: from + len, total, z, p: 1.0 });
            }
        }
    }
    let mut best = best?;
    let limit = best.z * best.z;
    let workers = std::thread::available_parallelism().map_or(1, |n| n.get()).min(batches.max(1));
    let squares = &squares;
    let beaten: usize = std::thread::scope(|s| {
        let work = |w: usize| {
            let batch = move |b: usize| null_batch(x, squares, seed.wrapping_add((b as u64) << 32));
            move || (w..batches).step_by(workers).flat_map(batch).filter(|z2| *z2 >= limit).count()
        };
        let handles: Vec<_> = (0..workers).map(|w| s.spawn(work(w))).collect();
        handles.into_iter().map(|h| h.join().expect("구간 계산")).sum()
    });
    best.p = (beaten + 1) as f64 / (batches * LANES + 1) as f64;
    Some(best)
}

/// 시장과의 관계
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Relation {
    pub beta: f64,
    pub corr: f64,
    /// 상관계수의 95% 범위
    pub low: f64,
    pub high: f64,
}

fn mean(x: &[f64]) -> f64 {
    x.iter().sum::<f64>() / x.len() as f64
}

/// 두 수익률의 상관과 베타. 표본이 너무 적거나 한쪽이 움직이지 않았으면 None
pub fn relation(stock: &[f64], market: &[f64]) -> Option<Relation> {
    if stock.len() < 5 || stock.len() != market.len() {
        return None;
    }
    let (ms, mm) = (mean(stock), mean(market));
    let (mut ss, mut mm2, mut sm) = (0.0, 0.0, 0.0);
    for (s, m) in stock.iter().zip(market) {
        ss += (s - ms) * (s - ms);
        mm2 += (m - mm) * (m - mm);
        sm += (s - ms) * (m - mm);
    }
    if ss <= 0.0 || mm2 <= 0.0 {
        return None;
    }
    let corr = (sm / (ss * mm2).sqrt()).clamp(-1.0, 1.0);
    let half = 1.96 / (stock.len() as f64 - 3.0).sqrt();
    let edge = |d: f64| (corr.atanh() + d).tanh();
    Some(Relation { beta: sm / mm2, corr, low: edge(-half), high: edge(half) })
}

/// 사건 창의 초과수익: 시장을 따라 움직인 몫과 평소 추세를 뺀 누적 로그 수익률
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Abnormal {
    pub total: f64,
    /// 평소의 흔들림(표준편차)으로 나눈 값
    pub z: f64,
    /// 사건 전 250일에서 같은 길이의 초과수익이 이만큼 컸던 비율
    pub p: f64,
}

/// `day`번째 날부터 `span`일의 초과수익. 앞뒤 자료가 모자라면 None
pub fn abnormal(stock: &[f64], market: &[f64], day: usize, span: usize) -> Option<Abnormal> {
    let end = day.checked_sub(GAP)?;
    let start = end.checked_sub(ESTIMATION)?;
    if span == 0 || day + span > stock.len() {
        return None;
    }
    let (s, m) = (&stock[start..end], &market[start..end]);
    let beta = relation(s, m)?.beta;
    let alpha = mean(s) - beta * mean(m);
    let rest = |i: usize| stock[i] - alpha - beta * market[i];
    let usual: Vec<f64> = (start..end).map(rest).collect();
    let sd = (usual.iter().map(|r| r * r).sum::<f64>() / (ESTIMATION - 2) as f64).sqrt();
    let total: f64 = (day..day + span).map(rest).sum();
    let bigger = usual.windows(span).filter(|w| w.iter().sum::<f64>().abs() >= total.abs()).count();
    let p = (bigger + 1) as f64 / (ESTIMATION - span + 2) as f64;
    (sd > 0.0).then(|| Abnormal { total, z: total / (sd * (span as f64).sqrt()), p })
}

/// 같은 종류의 사건 여럿(분기 실적 등)에서 평소보다 크게 움직였는지
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pooled {
    pub count: usize,
    /// 초과수익의 평균 크기(방향 무시, 로그)와 사건이 없던 날의 평균 크기
    pub size: f64,
    pub usual: f64,
    /// 오른 횟수
    pub ups: usize,
    /// 사건이 없던 날을 같은 수만큼 뽑아도 이만큼 크게 움직일 확률
    pub p: f64,
}

/// 사건이 이보다 적으면 모아서 판정하지 않는다
pub const MIN_POOLED: usize = 5;

/// `from`번째 날 뒤의 사건만 쓴다. 크기는 그때의 평소 흔들림으로 나눠 비교한다
pub fn pooled(stock: &[f64], market: &[f64], days: &[usize], from: usize) -> Option<Pooled> {
    let at = |d: usize| abnormal(stock, market, d, SPAN);
    let hits: Vec<Abnormal> = days.iter().filter(|d| **d >= from).filter_map(|d| at(*d)).collect();
    let near = |d: usize| days.iter().any(|e| e.abs_diff(d) <= 3);
    let quiet: Vec<Abnormal> = (from..stock.len()).step_by(SPAN).filter(|d| !near(*d)).filter_map(at).collect();
    if hits.len() < MIN_POOLED || quiet.len() < 2 * hits.len() {
        return None;
    }
    let size = |v: &[Abnormal], f: fn(&Abnormal) -> f64| v.iter().map(|a| f(a).abs()).sum::<f64>() / v.len() as f64;
    let actual = size(&hits, |a| a.z);
    let mut rng = Rng(SEED);
    const DRAWS: usize = 2000;
    let bigger = (0..DRAWS)
        .filter(|_| {
            let sum: f64 = (0..hits.len()).map(|_| quiet[rng.index(quiet.len())].z.abs()).sum();
            sum / hits.len() as f64 >= actual
        })
        .count();
    Some(Pooled {
        count: hits.len(),
        size: size(&hits, |a| a.total),
        usual: size(&quiet, |a| a.total),
        ups: hits.iter().filter(|a| a.total > 0.0).count(),
        p: (bigger + 1) as f64 / (DRAWS + 1) as f64,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn noise(n: usize, sd: f64, seed: u64) -> Vec<f64> {
        let mut r = Rng(seed);
        (0..n).map(|_| r.normal() * sd).collect()
    }

    #[test]
    fn finds_planted_window() {
        let mut x = noise(400, 0.01, 1);
        x[150..210].iter_mut().for_each(|v| *v += 0.01);
        let w = strongest_with(&x, 25, 1).unwrap();
        assert!(w.from.abs_diff(150) <= 20 && w.to.abs_diff(210) <= 20, "{w:?}");
        assert!(w.z > 5.0 && w.p < 0.01 && w.total > 0.4, "{w:?}");
        assert_eq!(strongest_with(&x, 25, 1), Some(w));
        let down: Vec<f64> = x.iter().map(|v| -v).collect();
        assert!((strongest_with(&down, 1, 1).unwrap().z + w.z).abs() < 1e-9);
    }

    /// 아무 일이 없는 주가에서 p < 0.05가 나오는 비율. 200번이면 5% 수준에서 10번 안팎이다
    #[test]
    fn false_alarms_stay_near_five_percent() {
        let mut naive = 0;
        let hits = (0..200)
            .filter(|i| {
                let w = strongest_with(&noise(120, 0.02, 1000 + i), 25, *i).unwrap();
                naive += usize::from(w.z.abs() > 1.96);
                w.p < 0.05
            })
            .count();
        assert!((2..=20).contains(&hits), "{hits}");
        assert!(naive > 100, "{naive}"); // 보정하지 않으면 절반이 넘는다
    }

    #[test]
    fn short_or_flat_series_have_no_window() {
        assert!(strongest_with(&noise(19, 0.01, 1), 1, 1).is_none());
        assert!(strongest_with(&[0.0; 100], 1, 1).is_none());
    }

    #[test]
    fn beta_and_correlation() {
        let m = noise(500, 0.01, 3);
        let e = noise(500, 0.01, 4);
        let s: Vec<f64> = m.iter().zip(&e).map(|(m, e)| 2.0 * m + e).collect();
        let r = relation(&s, &m).unwrap();
        assert!((r.beta - 2.0).abs() < 0.15 && (r.corr - 0.894).abs() < 0.03, "{r:?}");
        assert!(r.low < r.corr && r.corr < r.high && r.high - r.low < 0.05);
        assert!(relation(&s, &vec![0.0; 500]).is_none());
    }

    #[test]
    fn event_return_excludes_market_move() {
        let m = noise(400, 0.01, 5);
        let e = noise(400, 0.005, 6);
        let mut s: Vec<f64> = m.iter().zip(&e).map(|(m, e)| 1.5 * m + e).collect();
        s[300] += 0.1;
        let a = abnormal(&s, &m, 300, SPAN).unwrap();
        assert!((a.total - 0.1).abs() < 0.03 && a.z > 8.0, "{a:?}");
        assert!((a.p - 1.0 / 250.0).abs() < 1e-12);
        assert!(abnormal(&s, &m, 259, SPAN).is_none() && abnormal(&s, &m, 260, SPAN).is_some());
        assert!(abnormal(&s, &m, 399, SPAN).is_none() && abnormal(&s, &m, 399, 1).is_some());
    }

    #[test]
    fn pooled_events_move_more_than_usual() {
        let m = noise(900, 0.01, 7);
        let mut s = noise(900, 0.01, 8);
        let days: Vec<usize> = (0..10).map(|i| 300 + i * 60).collect();
        let calm = pooled(&s, &m, &days, 270).unwrap();
        assert!(calm.p > 0.05 && calm.count == 10, "{calm:?}");
        for (i, d) in days.iter().enumerate() {
            s[*d] += if i % 2 == 0 { 0.05 } else { -0.05 };
        }
        let p = pooled(&s, &m, &days, 270).unwrap();
        assert!(p.p < 0.01 && p.size > 2.0 * p.usual && p.ups == 5, "{p:?}");
        assert!(pooled(&s, &m, &days[..4], 270).is_none());
    }

    #[test]
    fn aligns_common_days() {
        let c = |d: u32, v: f64| Candle { ts: format!("2026-12-{d:02}"), o: v, h: v, l: v, c: v, v: 0.0 };
        let a = align(&[c(1, 10.0), c(2, 11.0), c(4, 12.0)], &[c(1, 5.0), c(3, 9.0), c(4, 6.0)]).unwrap();
        assert_eq!(a.dates, ["2026-12-04"]);
        assert!((percent(a.stock[0]) - 20.0).abs() < 1e-9 && (percent(a.market[0]) - 20.0).abs() < 1e-9);
        assert!(align(&[c(1, 1.0)], &[c(1, 1.0)]).is_none());
    }
}
