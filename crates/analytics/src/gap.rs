//! 간밤 미국장으로 본 한국 시가 갭 (전날 종가 → 시가)
//!
//! 갭을 그 사이 끝난 미국장의 등락([`US`])과 그 종목의 전날 등락으로 회귀한 식이다(시차 변수만 쓰는 VAR의 한 줄).
//! 계수는 고정하지 않고 칼만 필터([`Filter`])로 하루가 지날 때마다 조금씩 고친다. 한국이 쉬는 동안 미국장이 여러 번 열렸으면 모두 더한다. 마지막 하루만 쓰면 연휴 뒤 설명력이 0.16에서 0.07로 준다.
//! 시가 이후의 방향은 같은 변수로 맞히지 못했다(설명력 약 0).
//!
//! 모든 등락은 로그 수익률(%)이다. 화면에 낼 때 [`pct`]로 바꾼다.

use tossinvest_core::candle::Candle;

use crate::frontier::solve;
use crate::lasso::std_dev;
use crate::prob::norm_cdf;

/// 미국 쪽 변수의 수: S&P 500, 반도체지수, VIX, 한국 ETF(EWY)
pub const US: usize = 4;
/// 상수항, 미국 변수, 그 종목의 전날 등락
const K: usize = US + 2;

/// 시험 기간([`TEST`]) 전에 계수를 맞춰 두는 데 쓰는 거래일 수
pub const TRAIN: usize = 1000;
/// 변수의 크기를 재고 계수를 처음 맞추는 거래일 수
const MIN_TRAIN: usize = 250;
/// 설명력과 예상 범위를 재는 최근 거래일 수. 그날 전 자료로만 구한 식의 예상과 실제를 견준다
pub const TEST: usize = 500;
const MIN_TEST: usize = 100;
/// 계수가 하루에 변하는 정도 (표준화한 변수 기준, 하루 분산 ÷ 오차 분산).
/// 2016~2019년 자료로 골랐고 2020~2026년에도 1000일 회귀보다 나았다
const DRIFT: f64 = 1e-5;
/// 첫 계수(0)의 불확실한 정도 (분산 ÷ 갭 분산)
const PRIOR: f64 = 0.02;
/// 계수의 변화 폭을 정하는 장기 오차 분산의 지수이동평균 비율
const LONG: f64 = 0.002;
/// 오차 크기의 지수이동평균 반감기(거래일)
const HALF_LIFE: f64 = 20.0;
/// 예상 범위가 담는 비율
pub const BAND: f64 = 0.8;
/// 국내 가격제한폭(±30%)을 넘는 갭은 자료 오류나 거래 재개라 쓰지 않는다
const LIMIT: f64 = 36.0;

/// 로그 수익률(%) → 보통 수익률(%)
pub fn pct(log: f64) -> f64 {
    ((log / 100.0).exp() - 1.0) * 100.0
}

/// 미국 변수들을 같은 거래일로 맞춘 로그 가격(×100)
pub struct UsDays {
    dates: Vec<String>,
    logs: Vec<[f64; US]>,
}

impl UsDays {
    /// 네 변수의 봉이 모두 있는 날만 남긴다
    pub fn new(series: [&[Candle]; US]) -> Self {
        let (mut dates, mut logs) = (Vec::new(), Vec::new());
        for c in series[0] {
            let at = series.map(|s| s.binary_search_by(|x| x.ts.as_str().cmp(&c.ts)).ok().map(|i| s[i].c));
            if let [Some(a), Some(b), Some(v), Some(e)] = at {
                dates.push(c.ts.clone());
                logs.push([a, b, v, e].map(|x| 100.0 * x.ln()));
            }
        }
        Self { dates, logs }
    }

    pub fn last(&self) -> Option<&str> {
        self.dates.last().map(String::as_str)
    }

    /// `day`보다 앞선 미국장의 수. 한국 아침에 그 날짜의 미국장은 아직 열리지 않았다
    fn before(&self, day: &str) -> usize {
        self.dates.partition_point(|d| d.as_str() < day)
    }

    /// 한국 거래일 `prev`의 마감 뒤부터 `day`의 시가 전까지 열린 미국장. `day`가 None이면 지금까지
    pub fn between(&self, prev: &str, day: Option<&str>) -> Option<Night> {
        let from = self.before(prev).checked_sub(1)?;
        let to = day.map_or(self.dates.len(), |d| self.before(d)).checked_sub(1)?;
        let moves = std::array::from_fn(|i| self.logs[to][i] - self.logs[from][i]);
        Some(Night { dates: self.dates[from + 1..=to].to_vec(), moves })
    }
}

/// 한국 장이 닫힌 사이의 미국장
#[derive(Clone, Debug, PartialEq)]
pub struct Night {
    /// 그 사이 열린 미국장 (현지 날짜)
    pub dates: Vec<String>,
    /// 변수마다 합친 등락
    pub moves: [f64; US],
}

/// 날 하나의 설명 변수와 갭
struct Row {
    x: [f64; K],
    gap: f64,
}

/// i번째 봉이 시가일 때의 변수. i가 봉 수와 같으면 다음 시가
fn inputs(kr: &[Candle], i: usize, us: &UsDays) -> Option<[f64; K]> {
    let (prev, before) = (&kr[i.checked_sub(1)?], &kr[i.checked_sub(2)?]);
    let m = us.between(&prev.ts, kr.get(i).map(|c| c.ts.as_str()))?.moves;
    Some([1.0, m[0], m[1], m[2], m[3], 100.0 * (prev.c / before.c).ln()])
}

fn dot(a: &[f64], b: &[f64]) -> f64 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

/// 최소제곱 계수
fn ols<const N: usize>(rows: impl Iterator<Item = ([f64; N], f64)>) -> Option<[f64; N]> {
    let (mut a, mut b) = (vec![vec![0.0; N]; N], vec![[0.0; 2]; N]);
    for (x, y) in rows {
        for i in 0..N {
            b[i][0] += x[i] * y;
            for j in 0..N {
                a[i][j] += x[i] * x[j];
            }
        }
    }
    let s = solve(a, b)?;
    Some(std::array::from_fn(|i| s[i][0]))
}

/// 계수가 날마다 조금씩 변한다고 보는 회귀(칼만 필터). 하루의 오차를 보고 계수를 그만큼 고친다.
/// 요즘 오차가 크면 그날의 오차를 덜 믿는다
struct Filter {
    /// 상수항을 뺀 변수마다 처음 [`MIN_TRAIN`]일의 평균과 표준편차. 상수항은 (0, 1)
    scale: [(f64, f64); K],
    b: [f64; K],
    /// 계수의 공분산
    p: [[f64; K]; K],
    /// 오차 분산: 장기, 요즘
    long: f64,
    recent: f64,
}

impl Filter {
    /// 변수의 크기만 잰 처음 상태. 갭이나 어떤 변수가 전혀 움직이지 않으면 None
    fn new(first: &[Row]) -> Option<Self> {
        let spread = |v: Vec<f64>| {
            let sd = std_dev(&v);
            (sd > 0.0).then(|| (v.iter().sum::<f64>() / v.len() as f64, sd))
        };
        let mut scale = [(0.0, 1.0); K];
        for (i, s) in scale.iter_mut().enumerate().skip(1) {
            *s = spread(first.iter().map(|r| r.x[i]).collect())?;
        }
        let var = spread(first.iter().map(|r| r.gap).collect())?.1.powi(2);
        let p = std::array::from_fn(|i| std::array::from_fn(|j| if i == j { PRIOR * var } else { 0.0 }));
        Some(Self { scale, b: [0.0; K], p, long: var, recent: var })
    }

    fn scaled(&self, x: &[f64; K]) -> [f64; K] {
        std::array::from_fn(|i| (x[i] - self.scale[i].0) / self.scale[i].1)
    }

    fn predict(&self, x: &[f64; K]) -> f64 {
        dot(&self.b, &self.scaled(x))
    }

    /// 하루의 실제 갭으로 계수를 고친다
    fn learn(&mut self, r: &Row) {
        let x = self.scaled(&r.x);
        let e = r.gap - dot(&self.b, &x);
        for (i, row) in self.p.iter_mut().enumerate() {
            row[i] += DRIFT * self.long;
        }
        let px: [f64; K] = std::array::from_fn(|i| dot(&self.p[i], &x));
        let total = dot(&px, &x) + self.recent;
        for i in 0..K {
            self.b[i] += px[i] / total * e;
            for j in 0..K {
                self.p[i][j] -= px[i] * px[j] / total;
            }
        }
        let keep = 0.5_f64.powf(1.0 / HALF_LIFE);
        self.long += LONG * (e * e - self.long);
        self.recent = keep * self.recent + (1.0 - keep) * e * e;
    }
}

fn quantile(sorted: &[f64], q: f64) -> f64 {
    let at = q * (sorted.len() - 1) as f64;
    let (i, f) = (at as usize, at.fract());
    sorted[i] + f * (sorted[(i + 1).min(sorted.len() - 1)] - sorted[i])
}

#[derive(Clone, Debug)]
pub struct Forecast {
    /// 예상 갭과 80% 범위
    pub gap: f64,
    pub low: f64,
    pub high: f64,
    /// 최근 [`TEST`]일 갭의 변동 중 예상이 설명한 비율. 평균 갭만 쓰는 것보다 나쁘면 음수
    pub r2: f64,
    /// 그 기간에 예상과 실제의 방향이 같았던 비율 (갭이 0인 날 제외)
    pub hit: f64,
    /// 그 기간의 거래일 수
    pub tested: usize,
    /// 갭의 확률 분포
    pub dist: Dist,
}

/// 시가 갭의 확률 분포. 예상에 그 기간의 오차를 오늘 크기로([`outcomes`]) 맞춰 더한 값들을 정규 커널로 매끄럽게 이었다
#[derive(Clone, Debug)]
pub struct Dist {
    /// 나올 수 있는 갭들 (오름차순)
    gaps: Vec<f64>,
    /// 커널의 폭
    width: f64,
}

impl Dist {
    pub fn new(mut gaps: Vec<f64>) -> Self {
        gaps.sort_by(f64::total_cmp);
        // 실버만의 폭. 꼬리가 두꺼우므로 표준편차 대신 사분위 범위도 본다
        let spread = match gaps.len() {
            0 => 0.0,
            _ => std_dev(&gaps).min((quantile(&gaps, 0.75) - quantile(&gaps, 0.25)) / 1.34),
        };
        let width = (0.9 * spread * (gaps.len() as f64).powf(-0.2)).max(1e-6);
        Self { gaps, width }
    }

    /// 갭이 `log`보다 작을 확률
    pub fn below(&self, log: f64) -> f64 {
        self.gaps.iter().map(|g| norm_cdf((log - g) / self.width)).sum::<f64>() / self.gaps.len() as f64
    }

    /// 전날 종가보다 높게 시작할 확률
    pub fn up(&self) -> f64 {
        1.0 - self.below(0.0)
    }
}

/// 마지막 `target`번째 봉의 시가 갭 예상 (`target`이 봉 수와 같으면 다음 시가). 그 봉과 그 뒤의 값은 쓰지 않는다.
/// 자료가 모자라면 None
pub fn forecast(kr: &[Candle], target: usize, us: &UsDays) -> Option<Forecast> {
    let x = inputs(kr, target, us)?;
    let rows: Vec<Row> = (2..target)
        .filter_map(|i| Some(Row { x: inputs(kr, i, us)?, gap: 100.0 * (kr[i].o / kr[i - 1].c).ln() }))
        .filter(|r| r.gap.abs() < LIMIT)
        .collect();
    let n = rows.len();
    let tested = n.saturating_sub(MIN_TRAIN).min(TEST);
    if tested < MIN_TEST {
        return None;
    }
    let mut filter = Filter::new(&rows[..MIN_TRAIN])?;
    // 지난 날마다 그 전 자료로만 예상해 본 뒤 그날의 실제로 계수를 고친다
    let (mut preds, mut errs, mut base, mut sum) = (Vec::new(), Vec::new(), 0.0, 0.0);
    for (i, r) in rows.iter().enumerate() {
        if i >= n - tested {
            let p = filter.predict(&r.x);
            preds.push(p);
            errs.push(r.gap - p);
            base += (r.gap - sum / i as f64).powi(2);
        }
        filter.learn(r);
        sum += r.gap;
    }
    if std_dev(&errs) <= 0.0 || base <= 0.0 {
        return None;
    }
    let gap = filter.predict(&x);
    let dist = Dist::new(outcomes(&preds, &errs, gap)?);
    let tail = (1.0 - BAND) / 2.0;
    let moved: Vec<bool> = preds
        .iter()
        .zip(&rows[n - tested..])
        .filter(|(_, r)| r.gap != 0.0)
        .map(|(p, r)| (*p > 0.0) == (r.gap > 0.0))
        .collect();
    Some(Forecast {
        gap,
        low: quantile(&dist.gaps, tail),
        high: quantile(&dist.gaps, 1.0 - tail),
        r2: 1.0 - dot(&errs, &errs) / base,
        hit: moved.iter().filter(|h| **h).count() as f64 / moved.len().max(1) as f64,
        tested,
        dist,
    })
}

/// 예상이 `gap`일 때 나올 수 있는 갭들: 예상 + 지난 오차. 오차는 요즘 오차가 클수록, 예상 갭이 클수록 커지므로 그 크기에 맞춰 늘리고 줄인다.
/// 지난 오차의 분위수를 그대로 쓰면 예상이 큰 날 범위가 좁아 80%가 아니라 62%만 들어갔다
fn outcomes(preds: &[f64], errs: &[f64], gap: f64) -> Option<Vec<f64>> {
    let n = errs.len();
    let keep = 0.5_f64.powf(1.0 / HALF_LIFE);
    let avg = errs.iter().map(|e| e.abs()).sum::<f64>() / n as f64;
    let mut recent = avg;
    let mut xs = Vec::with_capacity(n);
    for (p, e) in preds.iter().zip(errs) {
        xs.push([1.0, recent, p.abs()]);
        recent = keep * recent + (1.0 - keep) * e.abs();
    }
    let b = ols(xs.iter().zip(errs).map(|(x, e)| (*x, e.abs())))?;
    let size = |x: &[f64]| dot(&b, x).max(0.2 * avg);
    let s = size(&[1.0, recent, gap.abs()]);
    Some(xs.iter().zip(errs).map(|(x, e)| gap + s * e / size(x)).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tossinvest_core::date::ymd;

    fn day(i: usize) -> String {
        ymd(i as i64 * 86_400)
    }

    fn bar(ts: String, o: f64, c: f64) -> Candle {
        Candle { ts, o, h: o.max(c), l: o.min(c), c, v: 0.0 }
    }

    /// 재현되는 의사 난수 (-1~1)
    fn noise() -> impl FnMut() -> f64 {
        let mut x = 12345u64;
        move || {
            x = x.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (x >> 33) as f64 / (1u64 << 30) as f64 - 1.0
        }
    }

    /// 갭 = 0.5 × 그 사이 S&P + 잡음. 한국은 `closed`일에 쉰다
    fn market(n: usize, noisy: f64, closed: impl Fn(usize) -> bool) -> (Vec<Candle>, [Vec<Candle>; US]) {
        let mut r = noise();
        let mut level = [460.0; US];
        let mut us: [Vec<Candle>; US] = Default::default();
        let (mut kr, mut c, mut pending) = (Vec::new(), 1000.0_f64, 0.0);
        for i in 0..n {
            if !closed(i) {
                let o = c * ((0.5 * pending + noisy * r()) / 100.0).exp();
                c = o * (r() / 100.0).exp();
                kr.push(bar(day(i), o, c));
                pending = 0.0;
            }
            for k in 0..US {
                let m = r();
                level[k] += m;
                pending += if k == 0 { m } else { 0.0 };
                let p = (level[k] / 100.0).exp();
                us[k].push(bar(day(i), p, p));
            }
        }
        (kr, us)
    }

    fn days(us: &[Vec<Candle>; US]) -> UsDays {
        UsDays::new([&us[0], &us[1], &us[2], &us[3]])
    }

    #[test]
    fn night_sums_sessions_while_korea_was_closed() {
        let (_, mut us) = market(10, 0.0, |_| false);
        us[2].remove(5); // VIX가 없는 날은 그 다음 날에 합쳐진다
        let d = days(&us);
        assert_eq!((d.dates.len(), d.last()), (9, Some(day(9).as_str())));
        // 한국 3일 마감 ~ 7일 시가: 3, 4, 6일 미국장 (7일 미국장은 아직)
        let n = d.between(&day(3), Some(&day(7))).unwrap();
        assert_eq!(n.dates, [day(3), day(4), day(6)]);
        assert!((n.moves[0] - 100.0 * (us[0][6].c / us[0][2].c).ln()).abs() < 1e-9);
        assert_eq!(d.between(&day(8), None).unwrap().dates, [day(8), day(9)]);
        // 그 사이 미국도 쉬었으면 등락 0
        let none = d.between(&day(5), Some(&day(6))).unwrap();
        assert_eq!((none.dates.len(), none.moves), (0, [0.0; US]));
        assert!(d.between(&day(0), None).is_none());
    }

    #[test]
    fn recovers_a_known_relation() {
        let (kr, us) = market(1500, 0.3, |i| i % 7 > 4);
        let us = days(&us);
        let f = forecast(&kr, kr.len(), &us).unwrap();
        let want = 0.5 * us.between(&kr[kr.len() - 1].ts, None).unwrap().moves[0];
        assert!((f.gap - want).abs() < 0.1, "{f:?} {want}");
        assert!(f.r2 > 0.6 && f.hit > 0.8 && f.tested == TEST, "{f:?}");
        // 잡음은 ±0.3에 고르게 퍼져 있으므로 80% 범위는 ±0.24쯤
        assert!((f.high - f.low - 0.48).abs() < 0.1, "{f:?}");
    }

    /// 미국장과의 관계가 중간에 바뀌면 계수가 따라간다
    #[test]
    fn follows_a_changing_relation() {
        let mut r = noise();
        let rows: Vec<Row> = (0..1500)
            .map(|i| {
                let x = [1.0, r(), r(), r(), r(), r()];
                Row { x, gap: if i < 750 { 0.2 } else { 0.8 } * x[1] + 0.3 * r() }
            })
            .collect();
        let mut f = Filter::new(&rows[..MIN_TRAIN]).unwrap();
        let slope = |f: &Filter| f.b[1] / f.scale[1].1;
        rows[..750].iter().for_each(|r| f.learn(r));
        assert!((slope(&f) - 0.2).abs() < 0.05, "{}", slope(&f));
        rows[750..].iter().for_each(|r| f.learn(r));
        // 1500일 전체 회귀라면 0.5쯤
        assert!((slope(&f) - 0.8).abs() < 0.1, "{}", slope(&f));
    }

    #[test]
    fn distribution_matches_the_band_and_direction() {
        let d = Dist::new((-50..=150).map(|i| i as f64 / 50.0).collect());
        // -1~3에 고르게 퍼진 갭
        assert!((d.up() - 0.75).abs() < 0.01 && (d.below(1.0) - 0.5).abs() < 0.01, "{}", d.up());
        assert!(d.below(-5.0) < 1e-6 && d.below(7.0) > 1.0 - 1e-6);
        let (kr, us) = market(900, 0.3, |_| false);
        let f = forecast(&kr, kr.len(), &days(&us)).unwrap();
        let inside = f.dist.below(f.high) - f.dist.below(f.low);
        assert!((inside - BAND).abs() < 0.05, "{inside}");
    }

    #[test]
    fn later_days_do_not_change_a_forecast() {
        let (kr, us) = market(700, 0.3, |_| false);
        let us = days(&us);
        let a = forecast(&kr, 600, &us).unwrap();
        // 그날의 시가를 바꾸거나 뒤를 잘라도 예상은 같다
        let mut cut = kr[..601].to_vec();
        cut[600].o *= 1.2;
        let b = forecast(&cut, 600, &us).unwrap();
        assert_eq!((a.gap, a.low, a.high, a.r2), (b.gap, b.low, b.high, b.r2));
    }

    #[test]
    fn short_history_has_no_forecast() {
        let (kr, us) = market(MIN_TRAIN + MIN_TEST, 0.3, |_| false);
        assert!(forecast(&kr, kr.len(), &days(&us)).is_none());
        assert!((pct(100.0 * 1.1_f64.ln()) - 10.0).abs() < 1e-9);
    }
}
