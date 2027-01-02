//! 사건이 없었다면 주가가 어땠을지: 비슷하게 움직이는 종목 몇 개로 평소 움직임을 잡고, 실제와의 차이(초과수익)를 구한다
//!
//! 비교할 종목은 후보 중에서 라쏘([`crate::lasso`])로 고른다. 시장 ETF 하나와 비교하는 것보다 예상이 덜 빗나가 작은 효과도
//! 찾아낸다. BSTS(베이즈 구조 시계열)로 고르는 방법과 견줬을 때 정확도가 같아, 이미 있는 라쏘를 쓴다.
//! 사건에 묻은 자료로 고르지 않게 사건보다 [`GAP`]거래일 넘게 앞선 자료만 쓰고, 고르기는 [`REFIT`]거래일마다 다시 한다.

use crate::evt::{relation, Abnormal, Aligned, ESTIMATION, GAP};
use crate::lasso::{corr, fit};

/// 비교할 종목을 다시 고르는 간격 (거래일)
const REFIT: usize = 21;
/// 초과수익을 계산할 수 있는 첫날
const FIRST: usize = ESTIMATION + GAP;
/// 사건 창의 가장 긴 길이 (거래일)
pub const MAX_SPAN: usize = 10;
/// 이보다 똑같이 움직이는 후보(상관계수)는 같은 회사의 다른 주식이나 그 종목을 따라가는 ETF라, 빼지 않으면 사건의 효과까지 지운다
const TWIN: f64 = 0.95;
/// 라쏘가 푸는 수익률 단위 (%)
const PERCENT: f64 = 100.0;

/// `REFIT`거래일 동안 쓰는 평소 움직임
struct Block {
    /// 고른 후보 번호. 비어 있으면 시장 ETF 하나로 구했다
    picked: Vec<usize>,
    /// 맞춘 기간의 초과수익과 그 표준편차
    usual: Vec<f64>,
    sd: f64,
    /// 이 기간 첫날부터의 초과수익. 마지막 날의 사건 창까지 담는다
    rest: Vec<f64>,
}

/// 날마다의 초과수익
pub struct Expected {
    blocks: Vec<Option<Block>>,
}

impl Expected {
    pub fn new(data: &Aligned) -> Expected {
        let count = data.stock.len().saturating_sub(FIRST).div_ceil(REFIT);
        let mut blocks: Vec<Option<Block>> = (0..count).map(|_| None).collect();
        let workers = std::thread::available_parallelism().map_or(1, usize::from);
        let share = count.div_ceil(workers).max(1);
        std::thread::scope(|s| {
            for (w, part) in blocks.chunks_mut(share).enumerate() {
                s.spawn(move || {
                    for (i, b) in part.iter_mut().enumerate() {
                        *b = block(data, FIRST + (w * share + i) * REFIT);
                    }
                });
            }
        });
        Expected { blocks }
    }

    fn at(&self, day: usize) -> Option<(&Block, usize)> {
        let d = day.checked_sub(FIRST)?;
        Some((self.blocks.get(d / REFIT)?.as_ref()?, d % REFIT))
    }

    /// `day`번째 날부터 `span`일의 초과수익. 앞뒤 자료가 모자라면 None
    pub fn abnormal(&self, day: usize, span: usize) -> Option<Abnormal> {
        if !(1..=MAX_SPAN).contains(&span) {
            return None;
        }
        let (b, from) = self.at(day)?;
        let total: f64 = b.rest.get(from..from + span)?.iter().sum();
        let bigger = b.usual.windows(span).filter(|w| w.iter().sum::<f64>().abs() >= total.abs()).count();
        let p = (bigger + 1) as f64 / (ESTIMATION - span + 2) as f64;
        Some(Abnormal { total, z: total / (b.sd * (span as f64).sqrt()), p })
    }

    /// `from..to`번째 날에 비교한 후보 번호. 오래 쓴 순서
    pub fn compared(&self, from: usize, to: usize) -> Vec<usize> {
        let mut days: Vec<(usize, usize)> = Vec::new();
        for c in (from..to).filter_map(|d| self.at(d)).flat_map(|(b, _)| &b.picked) {
            match days.iter_mut().find(|x| x.0 == *c) {
                Some(x) => x.1 += 1,
                None => days.push((*c, 1)),
            }
        }
        days.sort_by_key(|x| std::cmp::Reverse(x.1));
        days.into_iter().map(|x| x.0).collect()
    }
}

/// `first`번째 날부터 쓸 평소 움직임. 주가가 움직이지 않았으면 None
fn block(data: &Aligned, first: usize) -> Option<Block> {
    let (end, last) = (first - GAP, (first + REFIT + MAX_SPAN - 1).min(data.stock.len()));
    let start = end - ESTIMATION;
    let y = &data.stock[start..end];
    let usable: Vec<usize> = (0..data.peers.len())
        .filter(|&i| {
            let r = &data.peers[i].returns;
            r[start..last].iter().all(|v| v.is_finite()) && corr(&r[start..end], y) < TWIN
        })
        .collect();
    let scaled = |v: &[f64]| v.iter().map(|x| x * PERCENT).collect::<Vec<f64>>();
    let mut picked: Vec<(usize, f64)> = Vec::new();
    let mut base = 0.0;
    if !usable.is_empty() {
        let xs: Vec<Vec<f64>> = usable.iter().map(|&i| scaled(&data.peers[i].returns[start..end])).collect();
        let m = fit(&xs, &scaled(y)).model;
        base = m.a / PERCENT;
        picked = usable.into_iter().zip(m.b).filter(|x| x.1 != 0.0).collect();
    }
    let rest: Box<dyn Fn(usize) -> f64> = if picked.is_empty() {
        let m = &data.market;
        let beta = relation(y, &m[start..end])?.beta;
        let mean = |v: &[f64]| v.iter().sum::<f64>() / v.len() as f64;
        let alpha = mean(y) - beta * mean(&m[start..end]);
        Box::new(move |t| data.stock[t] - alpha - beta * m[t])
    } else {
        let used = picked.clone();
        Box::new(move |t| data.stock[t] - base - used.iter().map(|(i, b)| b * data.peers[*i].returns[t]).sum::<f64>())
    };
    let usual: Vec<f64> = (start..end).map(&rest).collect();
    let free = ESTIMATION - 1 - picked.len().max(1);
    let sd = (usual.iter().map(|r| r * r).sum::<f64>() / free as f64).sqrt();
    (sd > 0.0).then(|| Block {
        picked: picked.iter().map(|x| x.0).collect(),
        usual,
        sd,
        rest: (first..last).map(&rest).collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::evt::{Peer, SPAN};
    use crate::montecarlo::Rng;

    fn noise(n: usize, sd: f64, seed: u64) -> Vec<f64> {
        let mut r = Rng(seed);
        (0..n).map(|_| r.normal() * sd).collect()
    }

    fn data(stock: Vec<f64>, market: Vec<f64>, peers: Vec<Vec<f64>>) -> Aligned {
        let peers = peers.into_iter().enumerate().map(|(i, returns)| Peer { name: i.to_string(), returns }).collect();
        Aligned { dates: vec![String::new(); stock.len()], stock, market, peers }
    }

    #[test]
    fn without_peers_only_the_market_move_is_excluded() {
        let m = noise(400, 0.01, 5);
        let e = noise(400, 0.005, 6);
        let mut s: Vec<f64> = m.iter().zip(&e).map(|(m, e)| 1.5 * m + e).collect();
        s[300] += 0.1;
        let x = Expected::new(&data(s, m, vec![]));
        let a = x.abnormal(300, SPAN).unwrap();
        assert!((a.total - 0.1).abs() < 0.03 && a.z > 8.0, "{a:?}");
        assert!((a.p - 1.0 / 250.0).abs() < 1e-12);
        assert!(x.abnormal(259, SPAN).is_none() && x.abnormal(260, SPAN).is_some());
        assert!(x.abnormal(399, SPAN).is_none() && x.abnormal(399, 1).is_some());
        assert!(x.abnormal(300, 0).is_none() && x.abnormal(300, MAX_SPAN + 1).is_none());
        assert!(x.compared(260, 400).is_empty());
    }

    /// 업종이 함께 움직인 몫은 시장만 빼면 남지만, 같은 업종 종목과 비교하면 빠진다
    #[test]
    fn similar_stocks_sharpen_the_estimate() {
        let n = 400;
        let (m, sector) = (noise(n, 0.01, 1), noise(n, 0.02, 2));
        let mix = |seed| -> Vec<f64> {
            let e = noise(n, 0.008, seed);
            (0..n).map(|t| m[t] + sector[t] + e[t]).collect()
        };
        let mut s = mix(3);
        s[300] += 0.06;
        let twin: Vec<f64> = s.iter().zip(noise(n, 0.0001, 9)).map(|(a, b)| a + b).collect();
        let mut halted = mix(4);
        halted[290] = f64::NAN;
        let market_only = Expected::new(&data(s.clone(), m.clone(), vec![])).abnormal(300, 1).unwrap();
        let peers = vec![noise(n, 0.02, 7), mix(5), twin, halted];
        let d = data(s, m, peers);
        let x = Expected::new(&d);
        let a = x.abnormal(300, 1).unwrap();
        assert!(
            (a.total - 0.06).abs() < 0.03 && a.p < 0.01 && a.z > 1.4 * market_only.z.abs(),
            "{a:?} {market_only:?}"
        );
        // 같은 회사나 다름없는 후보(2)와 자료가 빠진 후보(3)는 쓰지 않는다
        assert_eq!(x.compared(300, 301), [1]);
    }

    #[test]
    fn stock_that_never_moves_has_no_estimate() {
        let x = Expected::new(&data(vec![0.0; 300], noise(300, 0.01, 1), vec![]));
        assert!(x.abnormal(280, 1).is_none());
        assert!(Expected::new(&data(vec![0.0; 10], vec![0.0; 10], vec![])).abnormal(5, 1).is_none());
    }
}
