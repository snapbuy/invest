//! 몬테카를로 시뮬레이션: 과거 하루 등락으로 앞으로의 가격 경로를 많이 만들어 분포를 본다
//!
//! 가격은 모두 지금 가격을 1로 본 배수로 다룬다. 난수는 시드로 정해져 입력이 같으면 결과가 같다.

use tossinvest_core::candle::Candle;

use crate::garch::{self, Garch};

pub mod account;
pub mod intraday;

/// 하루 등락 표본이 이보다 적으면 시뮬레이션하지 않음
pub const MIN_SAMPLES: usize = 30;
/// [`Model::Garch`]가 모형을 맞추는 최근 거래일 수. 1500일과 견줘 적중률이 비슷하고 500일보다 오차가 작다
pub const GARCH_DAYS: usize = 750;
const TRADING_DAYS: f64 = 252.0;
/// [`Band`]가 담는 백분위
pub const QUANTILES: [f64; 5] = [0.05, 0.25, 0.5, 0.75, 0.95];

/// 하루 등락을 만드는 방법
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Model {
    /// 과거 하루(고가·저가·종가)를 통째로 무작위로 다시 뽑는다. 급등락의 빈도가 그대로 남는다
    Bootstrap,
    /// 같은 변동성의 정규분포 (기하 브라운 운동)
    Normal,
    /// 과거 하루를 다시 뽑되, 그날의 변동성으로 나눠 크기를 고르게 한 뒤 GARCH로 예상한 앞으로의 변동성을 곱한다.
    /// 모형을 맞출 수 없으면 [`Model::Bootstrap`]과 같다
    Garch,
}

/// 추세: 하루 로그수익률의 평균
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Drift {
    /// 과거 기간의 평균 그대로
    History,
    /// 1년에 이만큼(%) 오르는 추세. 0이면 추세 없음
    Annual(f64),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Params {
    /// 앞으로 며칠(거래일)
    pub days: usize,
    pub paths: usize,
    /// 최근 며칠의 등락을 쓸지. 봉이 더 많아도 [`Model::Garch`]의 추정에만 쓴다
    pub past: usize,
    pub model: Model,
    pub drift: Drift,
    /// 목표가·손절가 (지금 가격의 배수)
    pub target: Option<f64>,
    pub stop: Option<f64>,
    pub seed: u64,
}

/// 하루 뒤 가격 배수의 5·25·50·75·95 백분위
pub type Band = [f64; 5];

/// 목표가·손절가 중 먼저 닿은 쪽의 경로 수. 하루에 둘 다 닿으면 순서를 알 수 없어 손절로 센다
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Touch {
    pub target: usize,
    pub stop: usize,
    pub neither: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Sim {
    /// 0일(지금)부터 days일까지의 백분위
    pub bands: Vec<Band>,
    /// 마지막 날 가격 배수 (오름차순)
    pub finals: Vec<f64>,
    /// 경로마다의 최대 낙폭 (종가 기준 0~1, 오름차순)
    pub drawdowns: Vec<f64>,
    pub touch: Touch,
    /// 과거 하루 등락 표본 수, 로그수익률 표준편차, 시뮬레이션에 쓴 하루 추세
    pub samples: usize,
    pub sigma: f64,
    pub mu: f64,
    /// GARCH로 예상한 앞으로 days일의 하루 변동성. 쓰지 않았으면 None
    pub ahead: Option<f64>,
}

/// 전일 종가 대비 하루의 로그 고가·저가·종가
#[derive(Clone, Copy)]
struct Day {
    h: f64,
    l: f64,
    c: f64,
}

fn history(cs: &[Candle]) -> Vec<Day> {
    cs.windows(2)
        .filter(|w| w[0].c > 0.0 && w[1].c > 0.0)
        .map(|w| {
            let c = (w[1].c / w[0].c).ln();
            // 거래가 없던 날은 고가·저가가 0으로 오기도 한다
            let or_close = |p: f64| if p > 0.0 { (p / w[0].c).ln() } else { c };
            Day { h: or_close(w[1].h).max(c), l: or_close(w[1].l).min(c), c }
        })
        .collect()
}

/// SplitMix64
pub(crate) struct Rng(pub(crate) u64);

impl Rng {
    pub(crate) fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// (0, 1) 균등분포 (0은 나오지 않아 로그를 취할 수 있음)
    pub(crate) fn uniform(&mut self) -> f64 {
        ((self.next() >> 12) as f64 + 0.5) / (1u64 << 52) as f64
    }

    pub(crate) fn index(&mut self, n: usize) -> usize {
        ((self.uniform() * n as f64) as usize).min(n - 1)
    }

    /// 표준정규분포 (박스–뮬러)
    pub(crate) fn normal(&mut self) -> f64 {
        (-2.0 * self.uniform().ln()).sqrt() * (std::f64::consts::TAU * self.uniform()).cos()
    }
}

/// 오름차순 값의 백분위 (사이는 직선으로 이음). 비어 있으면 안 됨
pub fn quantile(sorted: &[f64], q: f64) -> f64 {
    let at = q * (sorted.len() - 1) as f64;
    let (i, t) = (at.floor() as usize, at.fract());
    let hi = sorted[(i + 1).min(sorted.len() - 1)];
    sorted[i] + (hi - sorted[i]) * t
}

/// 하위 q 구간의 평균 (기대 손실, CVaR 계산용)
pub fn tail_mean(sorted: &[f64], q: f64) -> f64 {
    let n = ((sorted.len() as f64 * q).ceil() as usize).clamp(1, sorted.len());
    sorted[..n].iter().sum::<f64>() / n as f64
}

/// 과거 하루들을 그날의 변동성으로 나눠 평균 0, 표준편차 1로 맞춘 것. `vars`는 `past`와 같은 날들의 분산
fn standardized(past: &[Day], vars: &[f64]) -> Option<Vec<Day>> {
    let scale = |d: &Day, m: f64, s: f64| Day { h: (d.h - m) / s, l: (d.l - m) / s, c: (d.c - m) / s };
    let z: Vec<Day> = past.iter().zip(vars).map(|(d, v)| scale(d, 0.0, v.sqrt())).collect();
    let n = z.len() as f64;
    let mean = z.iter().map(|d| d.c).sum::<f64>() / n;
    let sd = (z.iter().map(|d| (d.c - mean).powi(2)).sum::<f64>() / n).sqrt();
    (sd > 0.0 && sd.is_finite()).then(|| z.iter().map(|d| scale(d, mean, sd)).collect())
}

/// 일봉(오래된 봉이 먼저)으로 시뮬레이션. 하루 등락 표본이 [`MIN_SAMPLES`]보다 적으면 None
pub fn simulate(cs: &[Candle], p: &Params) -> Option<Sim> {
    let all = history(cs);
    let past = &all[all.len().saturating_sub(p.past)..];
    if past.len() < MIN_SAMPLES || p.paths == 0 {
        return None;
    }
    let n = past.len() as f64;
    let mean = past.iter().map(|d| d.c).sum::<f64>() / n;
    let sigma = (past.iter().map(|d| (d.c - mean).powi(2)).sum::<f64>() / (n - 1.0)).sqrt();
    let mu = match p.drift {
        Drift::History => mean,
        Drift::Annual(pct) => (1.0 + pct / 100.0).ln() / TRADING_DAYS,
    };
    let shift = mu - mean;
    let mut rng = Rng(p.seed);
    if let Some((g, z)) = (p.model == Model::Garch).then(|| fitted(&all, past)).flatten() {
        // 경로마다의 오늘 분산. run_paths는 걸음마다 모든 경로를 차례로 부른다
        let mut vars = vec![g.next; p.paths];
        let mut turn = (0..p.paths).cycle();
        let draw = |_: usize| {
            let var = &mut vars[turn.next().unwrap_or(0)];
            let (d, sd) = (z[rng.index(z.len())], var.sqrt());
            *var = g.step(*var, d.c * sd);
            Day { h: d.h * sd + mu, l: d.l * sd + mu, c: d.c * sd + mu }
        };
        let r = run_paths(p.days, p.paths, p.target, p.stop, draw);
        return Some(r.into_sim(past.len(), sigma, mu, Some(g.ahead(p.days))));
    }
    let draw = |_: usize| match p.model {
        Model::Bootstrap | Model::Garch => {
            let d = past[rng.index(past.len())];
            Day { h: d.h + shift, l: d.l + shift, c: d.c + shift }
        }
        Model::Normal => {
            let c = mu + sigma * rng.normal();
            // 시작과 끝이 정해진 브라운 운동의 장중 최고·최저 (브라운 다리)
            let mut reach = || (c * c - 2.0 * sigma * sigma * rng.uniform().ln()).sqrt();
            Day { h: (c + reach()) / 2.0, l: (c - reach()) / 2.0, c }
        }
    };
    let r = run_paths(p.days, p.paths, p.target, p.stop, draw);
    Some(r.into_sim(past.len(), sigma, mu, None))
}

/// 최근 [`GARCH_DAYS`]일에 맞춘 모형과, `past`(끝의 며칠)를 그날의 변동성으로 나눈 것
fn fitted(all: &[Day], past: &[Day]) -> Option<(Garch, Vec<Day>)> {
    let days = &all[all.len().saturating_sub(GARCH_DAYS.max(past.len()))..];
    let g = garch::fit(&days.iter().map(|d| d.c).collect::<Vec<_>>())?;
    let z = standardized(past, &g.vars[days.len() - past.len()..])?;
    Some((g, z))
}

struct Paths {
    bands: Vec<Band>,
    finals: Vec<f64>,
    drawdowns: Vec<f64>,
    touch: Touch,
}

impl Paths {
    fn into_sim(self, samples: usize, sigma: f64, mu: f64, ahead: Option<f64>) -> Sim {
        let Paths { bands, finals, drawdowns, touch } = self;
        Sim { bands, finals, drawdowns, touch, samples, sigma, mu, ahead }
    }
}

/// 경로를 한 걸음씩 함께 나아가게 하며 분포를 모은다. `draw(k)`는 k번째 걸음의 등락 하나
fn run_paths(
    steps: usize,
    paths: usize,
    target: Option<f64>,
    stop: Option<f64>,
    mut draw: impl FnMut(usize) -> Day,
) -> Paths {
    #[derive(Clone, Copy, PartialEq)]
    enum Hit {
        No,
        Target,
        Stop,
    }
    let (target, stop) = (target.map(f64::ln), stop.map(f64::ln));
    let mut closes = vec![1.0; paths];
    // 경로마다의 현재 로그가격, 지금까지의 최고 로그가격, 최대 낙폭(로그), 먼저 닿은 쪽
    let mut paths = vec![(0.0f64, 0.0f64, 0.0f64, Hit::No); paths];
    let mut bands = vec![[1.0; 5]];
    for step in 0..steps {
        for ((x, peak, dd, hit), close) in paths.iter_mut().zip(closes.iter_mut()) {
            let d = draw(step);
            if *hit == Hit::No {
                if stop.is_some_and(|s| *x + d.l <= s) {
                    *hit = Hit::Stop;
                } else if target.is_some_and(|t| *x + d.h >= t) {
                    *hit = Hit::Target;
                }
            }
            *x += d.c;
            *peak = peak.max(*x);
            *dd = dd.max(*peak - *x);
            *close = x.exp();
        }
        closes.sort_unstable_by(f64::total_cmp);
        bands.push(QUANTILES.map(|q| quantile(&closes, q)));
    }
    let mut drawdowns: Vec<f64> = paths.iter().map(|s| 1.0 - (-s.2).exp()).collect();
    drawdowns.sort_unstable_by(f64::total_cmp);
    let count = |h: Hit| paths.iter().filter(|s| s.3 == h).count();
    let touch = Touch { target: count(Hit::Target), stop: count(Hit::Stop), neither: count(Hit::No) };
    Paths { bands, finals: closes, drawdowns, touch }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::prob::{model_touch, norm_cdf};

    /// 하루 등락이 ±2%를 오가는 일봉 (평균은 0이 아님: 세 번 오르고 두 번 내림)
    fn candles(n: usize) -> Vec<Candle> {
        let mut c = 100.0;
        (0..n)
            .map(|i| {
                let o = c;
                c *= if i % 5 < 3 { 1.02 } else { 0.98 };
                Candle { ts: format!("d{i}"), o, h: o.max(c) * 1.005, l: o.min(c) * 0.995, c, v: 1.0 }
            })
            .collect()
    }

    fn params() -> Params {
        Params {
            days: 20,
            paths: 20_000,
            past: 250,
            model: Model::Bootstrap,
            drift: Drift::Annual(0.0),
            target: None,
            stop: None,
            seed: 1,
        }
    }

    #[test]
    fn same_seed_same_result() {
        let cs = candles(251);
        let a = simulate(&cs, &params()).unwrap();
        assert_eq!(a, simulate(&cs, &params()).unwrap());
        assert_ne!(a.finals, simulate(&cs, &Params { seed: 2, ..params() }).unwrap().finals);
        assert_eq!((a.bands.len(), a.finals.len(), a.samples), (21, 20_000, 250));
        assert_eq!(a.bands[0], [1.0; 5]);
    }

    #[test]
    fn needs_enough_history() {
        assert!(simulate(&candles(MIN_SAMPLES), &params()).is_none());
        assert!(simulate(&candles(MIN_SAMPLES + 1), &params()).is_some());
    }

    #[test]
    fn both_models_match_theory_at_horizon() {
        let cs = candles(251);
        for model in [Model::Bootstrap, Model::Normal] {
            let s = simulate(&cs, &Params { model, ..params() }).unwrap();
            let logs: Vec<f64> = s.finals.iter().map(|x| x.ln()).collect();
            let m = logs.iter().sum::<f64>() / logs.len() as f64;
            let sd = (logs.iter().map(|x| (x - m).powi(2)).sum::<f64>() / logs.len() as f64).sqrt();
            let want = s.sigma * 20f64.sqrt();
            assert!(m.abs() < want * 0.03, "추세 0: {m}");
            assert!((sd / want - 1.0).abs() < 0.03, "σ√h: {sd} {want}");
            // 95 백분위 = exp(1.645σ√h). 이 표본은 등락이 두 값뿐이라 다시 뽑기의 백분위는 띄엄띄엄해서 비교하지 않음
            if model == Model::Normal {
                assert!((s.bands[20][4].ln() / want - 1.645).abs() < 0.06, "{}", s.bands[20][4]);
            }
        }
    }

    /// 평소 하루 1%로 흔들리다가 250일마다 끝의 `wild`일은 3%로 흔들리는 일봉. `n`이 250의 배수면 요동친 채로 끝난다
    fn restless(n: usize, wild: usize) -> Vec<Candle> {
        let mut rng = Rng(11);
        let mut c = 100.0;
        (0..n)
            .map(|i| {
                let o = c;
                c *= (rng.normal() * if i % 250 + wild >= 250 { 0.03 } else { 0.01 }).exp();
                Candle { ts: format!("d{i}"), o, h: o.max(c) * 1.002, l: o.min(c) * 0.998, c, v: 1.0 }
            })
            .collect()
    }

    #[test]
    fn garch_widens_after_turbulence_only() {
        let p = Params { model: Model::Garch, ..params() };
        let width = |cs: &[Candle], p: &Params| {
            let b = simulate(cs, p).unwrap().bands[20];
            (b[4] / b[0]).ln()
        };
        let calm = restless(750, 0);
        let ratio = width(&calm, &p) / width(&calm, &params());
        assert!((ratio - 1.0).abs() < 0.15, "{ratio}");
        let wild = restless(750, 60);
        let ratio = width(&wild, &p) / width(&wild, &params());
        assert!(ratio > 1.15, "{ratio}");
        // 끝 분포의 폭이 예상 변동성과 맞고, 추세 0이면 가운데는 제자리
        let s = simulate(&calm, &p).unwrap();
        let sd = (s.finals.iter().map(|x| x.ln().powi(2)).sum::<f64>() / s.finals.len() as f64).sqrt();
        assert!((sd / (s.ahead.unwrap() * 20f64.sqrt()) - 1.0).abs() < 0.05, "{sd} {:?}", s.ahead);
        assert!((s.bands[20][2] - 1.0).abs() < 0.01);
        assert_eq!(s, simulate(&calm, &p).unwrap());
    }

    #[test]
    fn garch_without_enough_history_is_bootstrap() {
        let cs = candles(300);
        let s = simulate(&cs, &Params { model: Model::Garch, ..params() }).unwrap();
        assert_eq!((s.ahead, s.samples), (None, 250));
        assert_eq!(s, simulate(&cs, &params()).unwrap());
        // 봉이 더 있어도 다시 뽑기는 최근 `past`일만
        assert_eq!(s, simulate(&cs[49..], &params()).unwrap());
    }

    #[test]
    fn drift_moves_the_median() {
        let cs = candles(251);
        let median = |drift| simulate(&cs, &Params { drift, days: 252, ..params() }).unwrap().bands[252][2];
        assert!((median(Drift::Annual(0.0)) - 1.0).abs() < 0.02);
        assert!((median(Drift::Annual(50.0)) - 1.5).abs() < 0.03);
        let s = simulate(&cs, &Params { drift: Drift::History, ..params() }).unwrap();
        assert!((s.mu - (3.0 * 1.02f64.ln() + 2.0 * 0.98f64.ln()) / 5.0).abs() < 1e-9);
    }

    #[test]
    fn normal_touch_matches_reflection_principle() {
        let cs = candles(251);
        for m in [1.1, 1.0 / 1.1] {
            let (target, stop) = if m > 1.0 { (Some(m), None) } else { (None, Some(m)) };
            let s = simulate(&cs, &Params { model: Model::Normal, target, stop, ..params() }).unwrap();
            let got = (s.touch.target + s.touch.stop) as f64 / 20_000.0 * 100.0;
            let want = model_touch(s.sigma, 20, m);
            assert!((got - want).abs() < 1.2, "{m}: {got} {want}");
        }
    }

    #[test]
    fn first_touch_splits_all_paths_and_stop_wins_ties() {
        let cs = candles(251);
        let s = simulate(&cs, &Params { target: Some(1.05), stop: Some(0.95), ..params() }).unwrap();
        assert_eq!(s.touch.target + s.touch.stop + s.touch.neither, 20_000);
        // 비슷한 거리면 비슷하게 닿음
        assert!((s.touch.target as f64 / s.touch.stop as f64 - 1.0).abs() < 0.15, "{:?}", s.touch);
        // 매일 고가·저가가 둘 다 닿는 거리면 전부 손절
        let s = simulate(&cs, &Params { target: Some(1.0001), stop: Some(0.9999), ..params() }).unwrap();
        assert_eq!((s.touch.target, s.touch.neither), (0, 0));
    }

    #[test]
    fn quantiles_and_tail() {
        let v = [1.0, 2.0, 3.0, 4.0, 5.0];
        assert_eq!((quantile(&v, 0.0), quantile(&v, 0.5), quantile(&v, 1.0)), (1.0, 3.0, 5.0));
        assert_eq!(quantile(&v, 0.125), 1.5);
        assert_eq!((tail_mean(&v, 0.4), tail_mean(&v, 0.01)), (1.5, 1.0));
        let mut r = Rng(7);
        let mut z: Vec<f64> = (0..50_000).map(|_| r.normal()).collect();
        z.sort_unstable_by(f64::total_cmp);
        assert!((norm_cdf(quantile(&z, 0.9)) - 0.9).abs() < 0.01);
    }

    #[test]
    fn halted_day_without_high_low_is_flat() {
        let mut cs = candles(100);
        cs[50] = Candle { o: 0.0, h: 0.0, l: 0.0, c: cs[49].c, ..cs[50].clone() };
        let s = simulate(&cs, &Params { stop: Some(0.5), days: 5, ..params() }).unwrap();
        assert_eq!(s.touch.stop, 0);
        assert!(s.drawdowns.iter().all(|d| (0.0..1.0).contains(d)));
    }
}
